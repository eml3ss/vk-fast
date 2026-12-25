//! Native VK Android OAuth sign-in by login and password over HTTP/2.
//!
//! Uses the same `client_id=2274003` and `tokens::mobile_user_agent()` as QR
//! sign-in (`POST https://oauth.vk.ru/token` with `grant_type=password` and
//! `2fa_supported=1`), handles 2FA code challenges (`need_validation` and
//! `force_sms=1`), fetches the profile (`users.get`) and offline
//! `exchange_token` (`auth.getExchangeToken`), and returns the same
//! `qr_auth::SignedInTokens` session.
//!
//! Login, password, 2FA codes, and tokens live only in `Zeroizing` memory and
//! are never written to disk or diagnostics logs.
use crate::{
    i18n::Language,
    vk::http::{Client, Response},
    vk::qr_auth::{self, SignedInTokens},
    vk::tokens,
};
use serde_json::Value;
use std::{
    io::Read,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const OAUTH_TOKEN_URL: &str = "https://oauth.vk.ru/token";
const API_VERSION: &str = "5.199";
const MAX_BODY: u64 = 1024 * 1024;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_CODE_ATTEMPTS: usize = 5;

/// Login and password for one sign-in attempt. No `Debug`: secrets.
pub struct Credentials {
    pub login: Zeroizing<String>,
    pub password: Zeroizing<String>,
}

enum UserAction {
    Code(Zeroizing<String>),
    RequestSms,
}

/// Handle kept by the UI for an in-flight password sign-in. No `Debug`.
#[derive(Clone, Default)]
pub struct Control {
    canceled: Arc<AtomicBool>,
    action: Arc<Mutex<Option<UserAction>>>,
}

impl Control {
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
        if let Ok(mut pending) = self.action.lock() {
            *pending = None;
        }
    }

    pub fn submit_code(&self, code: String) {
        let code = Zeroizing::new(code);
        if let Some(code) = normalize_code(&code)
            && !self.canceled.load(Ordering::Acquire)
            && let Ok(mut pending) = self.action.lock()
        {
            *pending = Some(UserAction::Code(code));
        }
    }

    pub fn request_sms(&self) {
        if !self.canceled.load(Ordering::Acquire)
            && let Ok(mut pending) = self.action.lock()
        {
            *pending = Some(UserAction::RequestSms);
        }
    }

    fn check(&self) -> Result<(), Error> {
        if self.canceled.load(Ordering::Acquire) {
            Err(Error::Canceled)
        } else {
            Ok(())
        }
    }

    fn wait_action(&self) -> Result<UserAction, Error> {
        let deadline = Instant::now() + ANSWER_TIMEOUT;
        loop {
            self.check()?;
            if let Some(action) = self.action.lock().ok().and_then(|mut slot| slot.take()) {
                return Ok(action);
            }
            if Instant::now() >= deadline {
                return Err(Error::NoAnswer);
            }
            thread::sleep(Duration::from_millis(80));
        }
    }
}

pub fn normalize_code(raw: &str) -> Option<Zeroizing<String>> {
    if raw.len() > 64 {
        return None;
    }
    let code = Zeroizing::new(
        raw.chars()
            .filter(|ch| !ch.is_whitespace() && *ch != '-')
            .collect::<String>(),
    );
    ((4..=8).contains(&code.len()) && code.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(code)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    SigningIn,
    AwaitingCode,
    Finishing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValidationMethod {
    App,
    Sms,
    Call,
    Push,
    Email,
}

/// Progress events sent to the UI. No `Debug`: may carry a masked phone.
pub enum Event {
    Status(Stage),
    NeedCode {
        method: ValidationMethod,
        mask: Option<String>,
        can_request_sms: bool,
    },
    CodeResult(Result<(), Error>),
    SmsResult(Result<(), Error>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Canceled,
    /// Not sent: the app leaves VK alone after its anti-bot check.
    Held,
    Network,
    Timeout,
    Http(u16),
    Api(i64),
    InvalidResponse,
    IncorrectCredentials,
    IncorrectCode,
    CaptchaRequired,
    PhoneVerification,
    TooManyAttempts,
    NoAnswer,
    Finish,
}

impl From<qr_auth::Error> for Error {
    fn from(error: qr_auth::Error) -> Self {
        match error {
            qr_auth::Error::Canceled => Self::Canceled,
            qr_auth::Error::Held => Self::Held,
            qr_auth::Error::Network => Self::Network,
            qr_auth::Error::Timeout => Self::Timeout,
            qr_auth::Error::Http(code) => Self::Http(code),
            qr_auth::Error::Api(code) => Self::Api(code),
            qr_auth::Error::PhoneVerification => Self::PhoneVerification,
            qr_auth::Error::Finish => Self::Finish,
            qr_auth::Error::IncorrectCode => Self::IncorrectCode,
            qr_auth::Error::Expired
            | qr_auth::Error::Declined
            | qr_auth::Error::InvalidResponse => Self::InvalidResponse,
        }
    }
}

impl Error {
    pub fn localized(&self, language: Language) -> String {
        let text = match self {
            Self::Canceled => language.text("Вход отменён.", "Sign-in canceled."),
            Self::Held => language.text(
                "VK временно ограничил запросы. Попробуйте позже.",
                "VK is limiting requests for now. Try again later.",
            ),
            Self::Network => {
                language.text("Не удалось связаться с VK.", "Could not connect to VK.")
            }
            Self::Timeout => language.text(
                "VK не ответил вовремя. Попробуйте ещё раз.",
                "VK timed out. Try again.",
            ),
            Self::Http(code) => {
                return format!(
                    "{} {code}.",
                    language.text("VK вернул HTTP", "VK returned HTTP")
                );
            }
            Self::Api(code) => {
                return format!(
                    "{} (VK {code}).",
                    language.text(
                        "VK отклонил запрос входа",
                        "VK rejected the sign-in request"
                    )
                );
            }
            Self::InvalidResponse => language.text(
                "Формат ответа VK не распознан. Попробуйте войти по QR-коду.",
                "VK's sign-in response was not recognized. Try signing in with a QR code.",
            ),
            Self::IncorrectCredentials => {
                language.text("Неверный логин или пароль.", "Wrong login or password.")
            }
            Self::IncorrectCode => language.text(
                "Код не подошёл. Проверьте его и попробуйте ещё раз.",
                "The code was incorrect. Check it and try again.",
            ),
            Self::CaptchaRequired => language.text(
                "VK запросил проверку «Я не робот». Войдите по QR-коду.",
                "VK requested human verification. Sign in with a QR code instead.",
            ),
            Self::PhoneVerification => language.text(
                "VK требует дополнительную проверку аккаунта. Войдите по QR-коду.",
                "VK requires additional account verification. Sign in with a QR code.",
            ),
            Self::TooManyAttempts => language.text(
                "Слишком много попыток входа. Подождите немного или войдите по QR-коду.",
                "Too many sign-in attempts. Wait a moment or sign in with a QR code.",
            ),
            Self::NoAnswer => language.text(
                "Время ожидания кода вышло. Повторите вход.",
                "Timed out waiting for the code. Try signing in again.",
            ),
            Self::Finish => language.text(
                "Вход принят, но VK не выдал сессию для музыки. Попробуйте ещё раз.",
                "Sign-in was accepted, but VK did not issue a music session. Try again.",
            ),
        };
        text.into()
    }
}

fn log(message: &str) {
    crate::diagnostics::event("password-login", message);
}

fn client() -> Result<Client, Error> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| Error::Network)
}

fn new_device_id() -> String {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = (seed >> ((index % 16) * 8)) as u8 ^ (index as u8);
        }
    }
    let mut id = String::with_capacity(16);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut id, "{byte:02x}");
    }
    id
}

fn read_body(response: Response) -> Result<(u16, Zeroizing<String>), Error> {
    let status = response.status().as_u16();
    let mut bytes = Zeroizing::new(Vec::new());
    response
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Network)?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(Error::InvalidResponse);
    }
    let text = String::from_utf8(bytes.to_vec())
        .map(Zeroizing::new)
        .map_err(|_| Error::InvalidResponse)?;
    Ok((status, text))
}

fn emit(events: &SyncSender<Event>, control: &Control, mut event: Event) -> Result<(), Error> {
    loop {
        control.check()?;
        match events.try_send(event) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Disconnected(_)) => return Err(Error::Canceled),
            Err(TrySendError::Full(pending)) => event = pending,
        }
        thread::sleep(Duration::from_millis(20));
    }
}

enum OAuthOutcome {
    Authorized {
        user_id: i64,
        access_token: Zeroizing<String>,
    },
    NeedValidation {
        method: ValidationMethod,
        sid: Option<Zeroizing<String>>,
        mask: Option<String>,
    },
    Rejected(Error),
}

fn parse_validation_method(raw: &str) -> Option<ValidationMethod> {
    match raw {
        "2fa_app" | "codegen" => Some(ValidationMethod::App),
        "2fa_sms" | "sms" => Some(ValidationMethod::Sms),
        "2fa_callreset" | "callreset" => Some(ValidationMethod::Call),
        "2fa_push" | "push" => Some(ValidationMethod::Push),
        "2fa_email" | "email" => Some(ValidationMethod::Email),
        _ => None,
    }
}

fn parse_oauth_response(status: u16, text: &str, code_submitted: bool) -> OAuthOutcome {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return OAuthOutcome::Rejected(if status >= 400 {
            Error::Http(status)
        } else {
            Error::InvalidResponse
        });
    };
    if let Some(access_token) = value.get("access_token").and_then(Value::as_str) {
        let user_id = value
            .get("user_id")
            .and_then(|id| id.as_i64().or_else(|| id.as_str()?.parse().ok()))
            .filter(|id| *id > 0);
        if let Some(user_id) = user_id
            && tokens::valid_token(access_token)
        {
            return OAuthOutcome::Authorized {
                user_id,
                access_token: Zeroizing::new(access_token.to_owned()),
            };
        }
        return OAuthOutcome::Rejected(Error::Finish);
    }

    let error = value.get("error").and_then(Value::as_str).unwrap_or("");
    let error_type = value
        .get("error_type")
        .and_then(Value::as_str)
        .unwrap_or("");

    if error == "need_captcha" {
        return OAuthOutcome::Rejected(Error::CaptchaRequired);
    }

    if error == "need_validation" {
        if code_submitted {
            return OAuthOutcome::Rejected(Error::IncorrectCode);
        }
        let validation_type = value
            .get("validation_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(method) = parse_validation_method(validation_type) else {
            return OAuthOutcome::Rejected(Error::PhoneVerification);
        };
        let sid = value
            .get("validation_sid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 2048)
            .map(|s| Zeroizing::new(s.to_owned()));
        let mask = value
            .get("phone_mask")
            .or_else(|| value.get("email_mask"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .map(str::to_owned);
        return OAuthOutcome::NeedValidation { method, sid, mask };
    }

    if error_type == "wrong_otp"
        || (code_submitted && matches!(error, "invalid_request" | "invalid_grant"))
    {
        return OAuthOutcome::Rejected(Error::IncorrectCode);
    }

    if error == "invalid_client" || error_type == "username_or_password_is_incorrect" {
        return OAuthOutcome::Rejected(Error::IncorrectCredentials);
    }

    if status == 429
        || error.starts_with("9;")
        || error_type == "password_bruteforce_attempt"
        || error_type == "too_many_attempts"
    {
        return OAuthOutcome::Rejected(Error::TooManyAttempts);
    }

    if let Some(code) = error
        .split(';')
        .next()
        .and_then(|part| part.parse::<i64>().ok())
    {
        return OAuthOutcome::Rejected(Error::Api(code));
    }

    OAuthOutcome::Rejected(if status >= 400 {
        Error::Http(status)
    } else {
        Error::InvalidResponse
    })
}

fn post_oauth(
    client: &Client,
    device_id: &str,
    login: &str,
    password: &str,
    code: Option<&str>,
    force_sms: bool,
) -> Result<OAuthOutcome, Error> {
    // Music would not load after signing in either.
    if crate::vk::api::vk_hold_left().is_some() {
        return Err(Error::Held);
    }
    let mut form = vec![
        ("grant_type", "password"),
        ("client_id", tokens::OAUTH_CLIENT_ID),
        ("client_secret", tokens::OAUTH_CLIENT_SECRET),
        ("username", login),
        ("password", password),
        ("device_id", device_id),
        ("2fa_supported", "1"),
        ("lang", tokens::api_lang()),
        ("v", API_VERSION),
    ];
    if force_sms {
        form.push(("force_sms", "1"));
    }
    if let Some(code) = code {
        form.push(("code", code));
    }
    crate::vk::pace::wait();
    let response = client
        .post(OAUTH_TOKEN_URL)
        .header(reqwest::header::USER_AGENT, tokens::mobile_user_agent())
        .form(&form)
        .send_logged("password-login", "oauth token")
        .map_err(|error| Error::from(qr_auth::network(error)))?;
    let (status, text) = read_body(response)?;
    Ok(parse_oauth_response(status, &text, code.is_some()))
}

/// Runs native HTTP/2 password sign-in and returns a verified `SignedInTokens`
/// session (access token + optional offline exchange token + profile).
pub fn start_token(
    credentials: Credentials,
    control: Control,
    events: SyncSender<Event>,
) -> Result<SignedInTokens, Error> {
    let login = Zeroizing::new(credentials.login.trim().to_owned());
    let password = credentials.password;
    if login.is_empty() || password.is_empty() {
        return Err(Error::IncorrectCredentials);
    }

    let client = client()?;
    let device_id = new_device_id();
    emit(&events, &control, Event::Status(Stage::SigningIn))?;
    control.check()?;

    let (user_id, access_token) =
        match post_oauth(&client, &device_id, &login, &password, None, false)? {
            OAuthOutcome::Authorized {
                user_id,
                access_token,
            } => {
                log("oauth: authorized");
                (user_id, access_token)
            }
            OAuthOutcome::Rejected(error) => {
                log(&format!("oauth: rejected={error:?}"));
                return Err(error);
            }
            OAuthOutcome::NeedValidation { method, sid, mask } => {
                log(&format!("oauth: need_validation method={method:?}"));
                let can_request_sms = sid.is_some()
                    && !matches!(method, ValidationMethod::Sms | ValidationMethod::Call);
                emit(&events, &control, Event::Status(Stage::AwaitingCode))?;
                emit(
                    &events,
                    &control,
                    Event::NeedCode {
                        method,
                        mask,
                        can_request_sms,
                    },
                )?;

                let mut attempts = 0usize;
                loop {
                    match control.wait_action()? {
                        UserAction::RequestSms => {
                            log("oauth 2fa: force_sms");
                            match post_oauth(&client, &device_id, &login, &password, None, true) {
                                Ok(OAuthOutcome::Authorized {
                                    user_id,
                                    access_token,
                                }) => {
                                    log("oauth 2fa force_sms: authorized");
                                    break (user_id, access_token);
                                }
                                Ok(OAuthOutcome::NeedValidation { method, mask, .. }) => {
                                    log(&format!("oauth 2fa force_sms: method={method:?}"));
                                    emit(
                                        &events,
                                        &control,
                                        Event::NeedCode {
                                            method,
                                            mask,
                                            can_request_sms: false,
                                        },
                                    )?;
                                    emit(&events, &control, Event::SmsResult(Ok(())))?;
                                }
                                Ok(OAuthOutcome::Rejected(error)) | Err(error) => {
                                    log(&format!("oauth 2fa force_sms: rejected={error:?}"));
                                    emit(&events, &control, Event::SmsResult(Err(error)))?;
                                }
                            }
                        }
                        UserAction::Code(code) => {
                            attempts += 1;
                            emit(&events, &control, Event::Status(Stage::SigningIn))?;
                            match post_oauth(
                                &client,
                                &device_id,
                                &login,
                                &password,
                                Some(&code),
                                false,
                            )? {
                                OAuthOutcome::Authorized {
                                    user_id,
                                    access_token,
                                } => {
                                    log("oauth 2fa: authorized");
                                    break (user_id, access_token);
                                }
                                OAuthOutcome::Rejected(Error::IncorrectCode)
                                    if attempts < MAX_CODE_ATTEMPTS =>
                                {
                                    log("oauth 2fa: incorrect code");
                                    emit(&events, &control, Event::Status(Stage::AwaitingCode))?;
                                    emit(
                                        &events,
                                        &control,
                                        Event::CodeResult(Err(Error::IncorrectCode)),
                                    )?;
                                }
                                OAuthOutcome::Rejected(error) => {
                                    log(&format!("oauth 2fa: rejected={error:?}"));
                                    return Err(error);
                                }
                                OAuthOutcome::NeedValidation { .. } => {
                                    if attempts < MAX_CODE_ATTEMPTS {
                                        emit(
                                            &events,
                                            &control,
                                            Event::Status(Stage::AwaitingCode),
                                        )?;
                                        emit(
                                            &events,
                                            &control,
                                            Event::CodeResult(Err(Error::IncorrectCode)),
                                        )?;
                                    } else {
                                        return Err(Error::TooManyAttempts);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        };

    control.check()?;
    emit(&events, &control, Event::Status(Stage::Finishing))?;
    let profile = tokens::fetch_profile(&access_token, user_id)?;
    let exchange_token = tokens::fetch_exchange_token(&access_token, user_id)
        .ok()
        .flatten();
    log(&format!(
        "token session ready exchange={}",
        exchange_token.is_some()
    ));
    Ok(SignedInTokens {
        profile,
        tokens: tokens::TokenSession {
            access_token,
            exchange_token,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_2fa_codes_and_rejects_invalid_ones() {
        assert_eq!(
            normalize_code("123 456").as_deref().map(String::as_str),
            Some("123456")
        );
        assert_eq!(
            normalize_code("12-34-56").as_deref().map(String::as_str),
            Some("123456")
        );
        assert_eq!(
            normalize_code("1234").as_deref().map(String::as_str),
            Some("1234")
        );
        assert_eq!(
            normalize_code("12345678").as_deref().map(String::as_str),
            Some("12345678")
        );
        assert!(normalize_code("123").is_none());
        assert!(normalize_code("123456789").is_none());
        assert!(normalize_code("12ab56").is_none());
    }

    #[test]
    fn parses_oauth_success_2fa_and_errors() {
        match parse_oauth_response(
            200,
            r#"{"access_token":"vk1.a.test_token","user_id":42,"expires_in":259200}"#,
            false,
        ) {
            OAuthOutcome::Authorized {
                user_id,
                access_token,
            } => {
                assert_eq!(user_id, 42);
                assert_eq!(access_token.as_str(), "vk1.a.test_token");
            }
            _ => panic!("expected authorized"),
        }

        match parse_oauth_response(
            401,
            r#"{"error":"need_validation","validation_type":"2fa_app","validation_sid":"2fa_123","phone_mask":"+7 *** 12"}"#,
            false,
        ) {
            OAuthOutcome::NeedValidation { method, sid, mask } => {
                assert_eq!(method, ValidationMethod::App);
                assert_eq!(sid.as_deref().map(String::as_str), Some("2fa_123"));
                assert_eq!(mask.as_deref(), Some("+7 *** 12"));
            }
            _ => panic!("expected 2FA validation"),
        }

        assert!(matches!(
            parse_oauth_response(
                401,
                r#"{"error":"need_validation","validation_type":"2fa_app"}"#,
                true
            ),
            OAuthOutcome::Rejected(Error::IncorrectCode)
        ));
        assert!(matches!(
            parse_oauth_response(
                401,
                r#"{"error":"invalid_client","error_type":"username_or_password_is_incorrect"}"#,
                false
            ),
            OAuthOutcome::Rejected(Error::IncorrectCredentials)
        ));
        assert!(matches!(
            parse_oauth_response(401, r#"{"error":"need_captcha","captcha_sid":"1"}"#, false),
            OAuthOutcome::Rejected(Error::CaptchaRequired)
        ));
        assert!(matches!(
            parse_oauth_response(
                401,
                r#"{"error":"9;Flood control","error_type":"password_bruteforce_attempt"}"#,
                false
            ),
            OAuthOutcome::Rejected(Error::TooManyAttempts)
        ));
    }

    #[test]
    fn a_sign_in_during_the_anti_bot_pause_sends_no_password_and_says_so() {
        crate::vk::api::hold_vk_for(Some(Duration::from_secs(60)));
        let (sender, receiver) = std::sync::mpsc::sync_channel(4);
        let credentials = Credentials {
            login: Zeroizing::new("synthetic-login".into()),
            password: Zeroizing::new("synthetic-password".into()),
        };
        let result = start_token(credentials, Control::default(), sender);
        crate::vk::api::hold_vk_for(None);
        assert_eq!(result.err(), Some(Error::Held));
        assert!(
            receiver
                .try_iter()
                .all(|event| matches!(event, Event::Status(Stage::SigningIn)))
        );
    }

    #[test]
    fn control_cancel_clears_pending_action_and_errors() {
        let control = Control::default();
        control.submit_code("123456".into());
        control.cancel();
        assert_eq!(control.check(), Err(Error::Canceled));
        assert!(control.action.lock().unwrap().is_none());
    }

    #[test]
    #[ignore]
    fn live_oauth_token_negotiates_http2_without_fake_flood_control() {
        let client = client().unwrap();
        let outcome = post_oauth(
            &client,
            &new_device_id(),
            "nonexistent_vk_fast_h2_check@example.invalid",
            "SomePassword123!",
            None,
            false,
        )
        .unwrap();
        assert!(
            matches!(
                outcome,
                OAuthOutcome::Rejected(Error::IncorrectCredentials | Error::CaptchaRequired)
            ),
            "expected HTTP/2 credential check rather than HTTP/1.1 fake flood control"
        );
    }
}
