//! Signing in: with a login and a password, or approved in VK's own
//! application. Logins, passwords and codes live in memory only.
use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};

use vk_fast_core::{
    diagnostics,
    vk::{music_session_store as store, password_auth, qr_auth, tokens},
};
use zeroize::Zeroizing;

use crate::{Account, VkFast, say};

/// How a sign-in goes, told from any thread. It ends with `signed_in` or
/// `failed`, or silently once it is canceled.
#[uniffi::export(with_foreign)]
pub trait SignInEvents: Send + Sync {
    /// The address that approves the sign-in in VK's application, and how
    /// many seconds it lives. Whoever has it can approve it: it is shown on
    /// the screen only.
    fn approval_ready(&self, address: String, seconds: u64);
    /// A code is asked for; `hint` says where VK sent it.
    fn code_needed(&self, hint: String, can_request_sms: bool);
    /// The code, or asking for it by SMS, did not work.
    fn code_refused(&self, text: String);
    fn progress(&self, text: String);
    fn signed_in(&self, account: Account);
    fn failed(&self, text: String);
}

enum Control {
    Password(password_auth::Control),
    Approval(qr_auth::Control),
}

/// A sign-in under way.
#[derive(uniffi::Object)]
pub struct SignIn {
    control: Control,
}

#[uniffi::export]
impl SignIn {
    pub fn submit_code(&self, code: String) {
        match &self.control {
            Control::Password(control) => control.submit_code(code),
            Control::Approval(control) => control.submit_code(code),
        }
    }

    pub fn request_sms(&self) {
        if let Control::Password(control) = &self.control {
            control.request_sms();
        }
    }

    pub fn cancel(&self) {
        match &self.control {
            Control::Password(control) => control.cancel(),
            Control::Approval(control) => control.cancel(),
        }
    }
}

impl Drop for SignIn {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Runs a sign-in and tells how it went. `Ok(None)`: canceled.
fn run<E: Send + 'static>(
    app: Arc<VkFast>,
    events: Arc<dyn SignInEvents>,
    hear: impl Fn(&dyn SignInEvents, E) + Send + 'static,
    sign_in: impl FnOnce(mpsc::SyncSender<E>) -> Result<Option<qr_auth::SignedInTokens>, String>
    + Send
    + 'static,
) {
    let (sender, receiver): (_, Receiver<E>) = mpsc::sync_channel(8);
    let heard = events.clone();
    let listening = std::thread::Builder::new()
        .name("vk-sign-in-events".into())
        .spawn(move || {
            for event in receiver {
                hear(heard.as_ref(), event);
            }
        });
    let told = events.clone();
    let started = std::thread::Builder::new()
        .name("vk-sign-in".into())
        .spawn(move || {
            let result = sign_in(sender);
            // What was told before the end comes before it.
            if let Ok(listening) = listening {
                let _ = listening.join();
            }
            match result {
                Ok(Some(signed_in)) => finish(&app, told.as_ref(), signed_in),
                Ok(None) => {}
                Err(text) => told.failed(text),
            }
        });
    if started.is_err() {
        events.failed(say(
            "Не удалось начать вход.",
            "Could not start signing in.",
        ));
    }
}

fn finish(app: &VkFast, events: &dyn SignInEvents, signed_in: qr_auth::SignedInTokens) {
    let qr_auth::SignedInTokens { profile, tokens } = signed_in;
    if !vk_fast_core::TESTING {
        store::prepare_key();
        let saved = store::save_token_profile(&profile, &tokens).is_ok();
        diagnostics::event("session", &format!("sign_in_saved ok={saved}"));
    }
    match app.accept(&profile, tokens) {
        Ok(()) => events.signed_in(Account::from(&profile)),
        Err(error) => events.failed(error.to_string()),
    }
}

fn hear_password(events: &dyn SignInEvents, event: password_auth::Event) {
    use password_auth::{Event, Stage};
    let language = tokens::language();
    match event {
        Event::Status(Stage::SigningIn) => events.progress(say("Входим…", "Signing in…")),
        Event::Status(Stage::AwaitingCode) => {}
        Event::Status(Stage::Finishing) => events.progress(say("Почти готово…", "Almost done…")),
        Event::NeedCode {
            method,
            mask,
            can_request_sms,
        } => events.code_needed(code_hint(method, mask.as_deref()), can_request_sms),
        Event::CodeResult(Err(error)) | Event::SmsResult(Err(error)) => {
            events.code_refused(error.localized(language));
        }
        Event::CodeResult(Ok(())) | Event::SmsResult(Ok(())) => {}
    }
}

fn hear_approval(events: &dyn SignInEvents, event: qr_auth::Event) {
    use qr_auth::{Event, Stage};
    match event {
        Event::Ready { url, expires_in } => events.approval_ready(url, expires_in),
        Event::Status(Stage::Scanned | Stage::Confirming) => events.progress(say(
            "Подтвердите вход в приложении VK",
            "Approve the sign-in in the VK app",
        )),
        Event::Status(Stage::Finishing) => events.progress(say("Почти готово…", "Almost done…")),
        Event::Status(Stage::Creating | Stage::Waiting) | Event::CodeResult(Ok(())) => {}
        Event::CodeResult(Err(error)) => events.code_refused(error.localized(tokens::language())),
    }
}

fn code_hint(method: password_auth::ValidationMethod, mask: Option<&str>) -> String {
    use password_auth::ValidationMethod as Method;
    let hint = match method {
        Method::App => say(
            "Введите код из приложения для генерации кодов",
            "Enter the code from your authenticator app",
        ),
        Method::Sms => say("Введите код из SMS", "Enter the code from the SMS"),
        Method::Call => say(
            "Введите последние цифры номера, с которого вам позвонят",
            "Enter the last digits of the number that calls you",
        ),
        Method::Push => say(
            "Введите код из уведомления VK",
            "Enter the code from VK's notification",
        ),
        Method::Email => say("Введите код из письма", "Enter the code from the email"),
    };
    match mask {
        Some(mask) => format!("{hint}: {mask}"),
        None => hint,
    }
}

#[uniffi::export]
impl VkFast {
    pub fn sign_in_with_password(
        &self,
        login: String,
        password: String,
        events: Arc<dyn SignInEvents>,
    ) -> Arc<SignIn> {
        let control = password_auth::Control::default();
        let credentials = password_auth::Credentials {
            login: Zeroizing::new(login),
            password: Zeroizing::new(password),
        };
        if let Ok(app) = self.strong() {
            let control = control.clone();
            run(
                app,
                events,
                hear_password,
                move |sender| match password_auth::start_token(credentials, control, sender) {
                    Ok(signed_in) => Ok(Some(signed_in)),
                    Err(password_auth::Error::Canceled) => Ok(None),
                    Err(error) => Err(error.localized(tokens::language())),
                },
            );
        }
        Arc::new(SignIn {
            control: Control::Password(control),
        })
    }

    /// Approved in VK's application on this phone, or with its camera from
    /// another one.
    pub fn sign_in_with_approval(&self, events: Arc<dyn SignInEvents>) -> Arc<SignIn> {
        let control = qr_auth::Control::default();
        if let Ok(app) = self.strong() {
            let control = control.clone();
            run(
                app,
                events,
                hear_approval,
                move |sender| match qr_auth::start_token(control, sender) {
                    Ok(signed_in) => Ok(Some(signed_in)),
                    Err(qr_auth::Error::Canceled) => Ok(None),
                    Err(error) => Err(error.localized(tokens::language())),
                },
            );
        }
        Arc::new(SignIn {
            control: Control::Approval(control),
        })
    }
}
