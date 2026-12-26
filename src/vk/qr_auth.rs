//! Fresh VK QR sign-in: the only way to sign in to VK Fast.
//! Issues a direct OAuth token session (`auth.getAnonymToken` ->
//! `auth.getAuthCode` -> `auth.checkAuthCode` with `web_auth=0`) plus an
//! optional offline `exchange_token` (`auth.getExchangeToken`).

use crate::vk::http::{Client, Redirects, Response};
use crate::{i18n::Language, model::Profile, vk::tokens};
use reqwest::Url;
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

const API: &str = "https://api.vk.ru/method/";
const MAX_BODY: u64 = 8 * 1024 * 1024;
const MAX_LIFETIME: u64 = 300;

#[derive(Clone, Default)]
pub struct Control {
    canceled: Arc<AtomicBool>,
    code: Arc<Mutex<Option<Zeroizing<String>>>>,
}
impl Control {
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
        if let Ok(mut code) = self.code.lock() {
            *code = None;
        }
    }
    /// A security code displayed by VK on the phone, never an account password.
    pub fn submit_code(&self, code: String) {
        let code = Zeroizing::new(code);
        if let Some(code) = normalize_code(&code)
            && let Ok(mut pending) = self.code.lock()
            && !self.canceled.load(Ordering::Acquire)
        {
            *pending = Some(code);
        }
    }
    fn check(&self) -> Result<(), Error> {
        if self.canceled.load(Ordering::Acquire) {
            Err(Error::Canceled)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Creating,
    Waiting,
    Scanned,
    Confirming,
    Finishing,
}
// No Debug: the URL can authorize the newly created session.
pub enum Event {
    Ready { url: String, expires_in: u64 },
    Status(Stage),
    CodeResult(Result<(), Error>),
}

/// Outcome of a direct token QR sign-in (`auth.checkAuthCode` with `web_auth=0`).
/// No `Debug`: carries live tokens.
pub struct SignedInTokens {
    pub profile: Profile,
    pub tokens: tokens::TokenSession,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Canceled,
    Expired,
    Declined,
    /// Not sent: the app leaves VK alone after its anti-bot check.
    Held,
    Network,
    Timeout,
    Http(u16),
    Api(i64),
    InvalidResponse,
    PhoneVerification,
    Finish,
    IncorrectCode,
}
impl Error {
    /// A failure the next request may not meet: a dropped connection, a
    /// server error, "too many requests per second".
    pub(crate) fn passing(&self) -> bool {
        matches!(
            self,
            Self::Network | Self::Timeout | Self::Http(500..=599) | Self::Api(6)
        )
    }

    pub fn localized(&self, language: Language) -> String {
        let text = match self {
            Self::Canceled => language.text("Вход по QR отменён.", "QR sign-in canceled."),
            Self::Expired => language.text(
                "QR-код истёк. Создайте новый код.",
                "The QR code expired. Generate a new code.",
            ),
            Self::Declined => language.text(
                "Вход отклонён на телефоне.",
                "Sign-in was declined on the phone.",
            ),
            Self::Held => language.text(
                "VK временно ограничил запросы. Попробуйте позже.",
                "VK is limiting requests for now. Try again later.",
            ),
            Self::Network => language.text(
                "Не удалось связаться с VK для входа по QR.",
                "Could not connect to VK for QR sign-in.",
            ),
            Self::Timeout => language.text(
                "VK не ответил вовремя. Повторите вход по QR.",
                "VK timed out. Try QR sign-in again.",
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
                        "VK отклонил запрос входа по QR",
                        "VK rejected the QR sign-in request"
                    )
                );
            }
            Self::InvalidResponse => language.text(
                "Формат входа по QR у VK изменился или не распознан.",
                "VK's QR sign-in format changed or was not recognized.",
            ),
            Self::PhoneVerification => language.text(
                "VK требует дополнительную проверку аккаунта. Завершите её в официальном приложении VK и повторите вход.",
                "VK requires additional account verification. Complete it in the official VK app and try again.",
            ),
            Self::Finish => language.text(
                "Вход подтверждён, но VK не выдал сессию для музыки. Повторите вход по QR.",
                "Sign-in was approved, but VK did not issue a music session. Try QR sign-in again.",
            ),
            Self::IncorrectCode => language.text(
                "Код не подошёл. Проверьте код на телефоне и попробуйте ещё раз.",
                "The code was incorrect. Check the code on your phone and try again.",
            ),
        };
        text.into()
    }
}

fn normalize_code(raw: &str) -> Option<Zeroizing<String>> {
    if raw.len() > 64 {
        return None;
    }
    let code = Zeroizing::new(
        raw.chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>(),
    );
    (code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit())).then_some(code)
}

// Validation 0 accepts the code, 1 permits a retry, 2 expires the session.
// These are distinct from checkAuthCode's statuses.
fn validation_result(response: &Value) -> Result<(), Error> {
    match response.get("status").and_then(Value::as_u64) {
        Some(0) => Ok(()),
        Some(1) => Err(Error::IncorrectCode),
        Some(2) => Err(Error::Expired),
        _ => Err(Error::InvalidResponse),
    }
}

fn validation_feedback(
    events: &SyncSender<Event>,
    response: Result<Value, Error>,
) -> Result<(), Error> {
    let result = response.and_then(|response| validation_result(&response));
    if matches!(result, Err(Error::Expired | Error::Canceled)) {
        return result;
    }
    // A bad code or interrupted validation request leaves the same QR alive.
    // Polling still decides whether mobile approval actually completed.
    match events.try_send(Event::CodeResult(result)) {
        Ok(()) | Err(TrySendError::Full(_)) => Ok(()),
        Err(TrySendError::Disconnected(_)) => Err(Error::Canceled),
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn lifetime(expires: u64, current: u64) -> Result<u64, Error> {
    let seconds = if expires > current {
        expires - current
    } else if expires <= MAX_LIFETIME {
        expires
    } else {
        0
    };
    if seconds == 0 {
        Err(Error::Expired)
    } else {
        Ok(seconds.min(MAX_LIFETIME))
    }
}

fn allowed_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            matches!(
                host,
                "vk.ru"
                    | "id.vk.ru"
                    | "api.vk.ru"
                    | "login.vk.ru"
                    | "vk.com"
                    | "id.vk.com"
                    | "api.vk.com"
                    | "login.vk.com"
            )
        })
}

fn valid_qr_url(value: &str) -> bool {
    value.len() <= 16_384
        && Url::parse(value).is_ok_and(|url| {
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.port_or_known_default() == Some(443)
                && url.host_str().is_some_and(|host| {
                    matches!(
                        host,
                        "id.vk.ru" | "qr.vk.ru" | "vk.ru" | "id.vk.com" | "qr.vk.com" | "vk.com"
                    )
                })
        })
}

pub(crate) fn network(error: crate::vk::http::Error) -> Error {
    if error.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

pub(crate) fn read(response: Response) -> Result<Zeroizing<String>, Error> {
    if crate::vk::api::sent_to_check(&response) {
        return Err(Error::Held);
    }
    if !response.status().is_success() {
        return Err(Error::Http(response.status().as_u16()));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    response
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Network)?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(Error::InvalidResponse);
    }
    String::from_utf8(bytes.to_vec())
        .map(Zeroizing::new)
        .map_err(|_| Error::InvalidResponse)
}

fn decode_api(text: &str) -> Result<Value, Error> {
    let envelope: Value = serde_json::from_str(text).map_err(|_| Error::InvalidResponse)?;
    if let Some(code) = envelope
        .get("error")
        .and_then(|error| error.get("error_code"))
        .and_then(Value::as_i64)
    {
        return Err(Error::Api(code));
    }
    envelope
        .get("response")
        .filter(|value| value.is_object())
        .cloned()
        .ok_or(Error::InvalidResponse)
}

fn string<'a>(value: &'a Value, pointer: &str) -> Result<&'a str, Error> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|value| value.len() <= 16_384)
        .ok_or(Error::InvalidResponse)
}

fn send_ready(
    events: &SyncSender<Event>,
    mut event: Event,
    control: &Control,
    deadline: Instant,
) -> Result<(), Error> {
    loop {
        control.check()?;
        match events.try_send(event) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Disconnected(_)) => return Err(Error::Canceled),
            Err(TrySendError::Full(pending)) => event = pending,
        }
        if Instant::now() >= deadline {
            return Err(Error::Expired);
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn wait(control: &Control, deadline: Instant) -> Result<(), Error> {
    let next = (Instant::now() + Duration::from_secs(3)).min(deadline);
    while Instant::now() < next {
        control.check()?;
        thread::sleep(Duration::from_millis(100));
    }
    if Instant::now() >= deadline {
        Err(Error::Expired)
    } else {
        control.check()
    }
}

/// Parses an approved `auth.checkAuthCode` (`web_auth=0`) answer into its
/// `(user_id, access_token)` pair, rejecting partial or malformed answers.
fn parse_token_approval(response: &Value) -> Result<(i64, Zeroizing<String>), Error> {
    if response.get("need_password").and_then(Value::as_bool) == Some(true)
        || response.get("is_partial").and_then(Value::as_bool) == Some(true)
    {
        return Err(Error::PhoneVerification);
    }
    let user_id = response
        .get("user_id")
        .and_then(|id| id.as_i64().or_else(|| id.as_str()?.parse().ok()))
        .filter(|id| *id > 0)
        .ok_or(Error::Finish)?;
    let access_token = response
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|value| tokens::valid_token(value))
        .map(|value| Zeroizing::new(value.to_owned()))
        .ok_or(Error::Finish)?;
    Ok((user_id, access_token))
}

/// Creates a fresh direct token QR session (`auth.getAnonymToken` ->
/// `auth.getAuthCode` -> `auth.checkAuthCode` with `web_auth=0`) without
/// website cookies. Only the user can scan/approve it on their phone.
pub fn start_token(control: Control, events: SyncSender<Event>) -> Result<SignedInTokens, Error> {
    control.check()?;
    let _ = events.try_send(Event::Status(Stage::Creating));
    let client = Client::builder()
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(5))
        .redirects(Redirects::Follow(allowed_url))
        .build()
        .map_err(|_| Error::Network)?;
    let api_call = |method: &str, version: &str, params: &[(&str, &str)]| -> Result<Value, Error> {
        // Music would not load after signing in either, so the user learns
        // it before approving anything on the phone.
        if crate::vk::api::vk_hold_left().is_some() {
            return Err(Error::Held);
        }
        let response = client
            .post(format!("{API}{method}"))
            .query(&[
                ("v", version),
                ("lang", tokens::api_lang()),
                ("client_id", tokens::OAUTH_CLIENT_ID),
            ])
            .header(reqwest::header::USER_AGENT, tokens::mobile_user_agent())
            .form(params)
            .send_logged("qr-tokens", &format!("api {method}"))
            .map_err(network)?;
        decode_api(&read(response)?)
    };
    let anonymous = api_call(
        "auth.getAnonymToken",
        "5.199",
        &[
            ("client_id", tokens::OAUTH_CLIENT_ID),
            ("client_secret", tokens::OAUTH_CLIENT_SECRET),
        ],
    )?;
    let anonymous = Zeroizing::new(string(&anonymous, "/token")?.to_owned());
    control.check()?;
    let qr = api_call(
        "auth.getAuthCode",
        "5.126",
        &[
            ("device_name", crate::vk::client_platform::DEVICE_NAME),
            ("auth_code_flow", "0"),
            ("force_regenerate", "1"),
            ("anonymous_token", &anonymous),
        ],
    )?;
    let url = string(&qr, "/auth_url")?.to_owned();
    if !valid_qr_url(&url) {
        return Err(Error::InvalidResponse);
    }
    let hash = Zeroizing::new(string(&qr, "/auth_hash")?.to_owned());
    let expires = qr
        .get("expires_in")
        .and_then(Value::as_u64)
        .ok_or(Error::InvalidResponse)?;
    let expires_in = lifetime(expires, now())?;
    let deadline = Instant::now() + Duration::from_secs(expires_in);
    send_ready(
        &events,
        Event::Ready { url, expires_in },
        &control,
        deadline,
    )?;
    let mut last_stage = None;
    loop {
        control.check()?;
        if Instant::now() >= deadline {
            return Err(Error::Expired);
        }
        let code = control.code.lock().ok().and_then(|mut code| code.take());
        if let Some(code) = code {
            let result = api_call(
                "auth.validateAuthCode",
                "5.126",
                &[
                    ("access_token", &anonymous),
                    ("auth_hash", &hash),
                    ("validation_code", &code),
                ],
            );
            control.check()?;
            validation_feedback(&events, result)?;
        }
        let response = match api_call(
            "auth.checkAuthCode",
            "5.126",
            &[
                ("auth_hash", &hash),
                ("web_auth", "0"),
                ("anonymous_token", &anonymous),
            ],
        ) {
            // The code is still good: asked again until it expires.
            Err(error) if error.passing() => {
                crate::diagnostics::event("qr", "check failed; asking again");
                wait(&control, deadline)?;
                continue;
            }
            other => other?,
        };
        control.check()?;
        let stage = match response.get("status").and_then(Value::as_i64) {
            Some(0) => Stage::Waiting,
            Some(1) => Stage::Scanned,
            Some(5) => Stage::Confirming,
            Some(2) => {
                let _ = events.try_send(Event::Status(Stage::Finishing));
                let (user_id, access_token) = parse_token_approval(&response)?;
                control.check()?;
                let profile = tokens::fetch_profile(&access_token, user_id)?;
                control.check()?;
                let exchange_token = tokens::exchange_token_at_sign_in(&access_token, user_id);
                crate::diagnostics::event(
                    "qr-tokens",
                    &format!("signed_in exchange={}", exchange_token.is_some()),
                );
                return Ok(SignedInTokens {
                    profile,
                    tokens: tokens::TokenSession {
                        access_token,
                        exchange_token,
                    },
                });
            }
            Some(3) => return Err(Error::Declined),
            Some(4) => return Err(Error::Expired),
            _ => return Err(Error::InvalidResponse),
        };
        if last_stage != Some(stage) {
            let _ = events.try_send(Event::Status(stage));
            last_stage = Some(stage);
        }
        wait(&control, deadline)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn confirmation_codes_preserve_zeroes_and_accept_phone_spacing() {
        let control = Control::default();
        control.submit_code(" 012\u{202f}345 ".into());
        assert_eq!(
            control.code.lock().unwrap().take().unwrap().as_str(),
            "012345"
        );
        assert!(control.code.lock().unwrap().is_none());
        for invalid in ["01234", "0123456", "abc012345", "０１２３４５"] {
            control.submit_code(invalid.into());
            assert!(control.code.lock().unwrap().is_none());
        }
        control.submit_code("012345".into());
        control.cancel();
        assert!(control.code.lock().unwrap().is_none());
        control.submit_code("012345".into());
        assert!(control.code.lock().unwrap().is_none());
    }

    #[test]
    fn incorrect_code_allows_a_second_attempt_without_expiring_the_session() {
        let (sender, receiver) = std::sync::mpsc::sync_channel(4);
        assert_eq!(
            validation_feedback(&sender, Ok(json!({"status":1}))),
            Ok(())
        );
        assert!(matches!(
            receiver.try_recv(),
            Ok(Event::CodeResult(Err(Error::IncorrectCode)))
        ));
        assert_eq!(
            validation_feedback(&sender, Ok(json!({"status":0}))),
            Ok(())
        );
        assert!(matches!(receiver.try_recv(), Ok(Event::CodeResult(Ok(())))));
        assert_eq!(validation_feedback(&sender, Err(Error::Timeout)), Ok(()));
        assert!(matches!(
            receiver.try_recv(),
            Ok(Event::CodeResult(Err(Error::Timeout)))
        ));
        assert_eq!(
            validation_feedback(&sender, Ok(json!({"status":2}))),
            Err(Error::Expired)
        );
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn a_sign_in_during_the_anti_bot_pause_says_so_before_asking_vk_for_a_code() {
        crate::vk::api::hold_vk_for(Some(Duration::from_secs(60)));
        let (sender, receiver) = std::sync::mpsc::sync_channel(4);
        let result = start_token(Control::default(), sender);
        crate::vk::api::hold_vk_for(None);
        assert_eq!(result.err(), Some(Error::Held));
        assert!(
            receiver
                .try_iter()
                .all(|event| matches!(event, Event::Status(Stage::Creating)))
        );
    }

    #[test]
    fn interprets_absolute_server_expiry_and_bounds_lifetime() {
        assert_eq!(lifetime(1_700_000_180, 1_700_000_000).unwrap(), 180);
        assert_eq!(lifetime(180, 1_700_000_000).unwrap(), 180);
        assert_eq!(lifetime(1_700_010_000, 1_700_000_000).unwrap(), 300);
        assert_eq!(lifetime(1_699_999_000, 1_700_000_000), Err(Error::Expired));
    }

    #[test]
    fn api_errors_do_not_echo_tokens_and_qr_urls_stay_on_vk() {
        assert_eq!(
            decode_api(r#"{"error":{"error_code":15,"error_msg":"synthetic-secret"}}"#)
                .unwrap_err(),
            Error::Api(15)
        );
        assert!(
            !Error::Api(15)
                .localized(Language::English)
                .contains("synthetic-secret")
        );
        assert!(valid_qr_url("https://qr.vk.ru/ca?q=synthetic-code"));
        assert!(!valid_qr_url("https://qr.vk.ru.example.com/ca"));
        assert!(!valid_qr_url("http://qr.vk.ru/ca"));
        assert!(!valid_qr_url("https://user:secret@qr.vk.ru/ca"));
    }

    #[test]
    fn token_approval_requires_full_session_and_valid_token() {
        let ok = json!({
            "status": 2,
            "user_id": 42,
            "is_partial": false,
            "access_token": "vk1.a.synthetic-token"
        });
        let (id, token) = parse_token_approval(&ok).expect("valid token approval");
        assert_eq!(id, 42);
        assert_eq!(token.as_str(), "vk1.a.synthetic-token");

        assert_eq!(
            parse_token_approval(&json!({
                "status": 2,
                "user_id": 42,
                "is_partial": true,
                "access_token": "vk1.a.synthetic-token"
            }))
            .unwrap_err(),
            Error::PhoneVerification
        );
        assert_eq!(
            parse_token_approval(&json!({
                "status": 2,
                "user_id": 42,
                "access_token": "bad token"
            }))
            .unwrap_err(),
            Error::Finish
        );
        assert_eq!(
            parse_token_approval(&json!({
                "status": 2,
                "user_id": 0,
                "access_token": "vk1.a.synthetic-token"
            }))
            .unwrap_err(),
            Error::Finish
        );
        let control = Control::default();
        control.cancel();
        assert_eq!(control.check(), Err(Error::Canceled));
    }
}
