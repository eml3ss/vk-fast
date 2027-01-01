//! Direct VK API token session for VK Fast: QR sign-in issues an OAuth access
//! token directly via `auth.checkAuthCode`, `auth.getExchangeToken` fetches an
//! offline exchange token for renewal, and `auth.refreshTokens` renews the
//! access token without a password or website cookies.
use crate::{
    i18n::Language,
    model::{Profile, profile_avatar_from_object},
    vk::http::Client,
    vk::qr_auth::{self, Error},
};
use serde_json::Value;
#[cfg(not(any(test, feature = "testing")))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use zeroize::Zeroizing;

/// Public VK ID OAuth client parameters (`scope=all`).
pub const OAUTH_CLIENT_ID: &str = "2274003";
pub const OAUTH_CLIENT_SECRET: &str = "hHbZxrka2uZ6jB1inYsH";
pub const API_HOST: &str = "api.vk.ru";
/// Mobile User-Agent required by VK's `audio.*` and `catalog.*` API methods.
/// Build 8.190-70000 receives VK's current Home catalog with `recomms_slider`,
/// `genres`, `vibes`, `listenothers`, and `artist_mix` cards in one request.
const MOBILE_USER_AGENT_RU: &str =
    "VKAndroidApp/8.190-70000 (Android 15; SDK 35; arm64-v8a; VK; ru)";
const MOBILE_USER_AGENT_EN: &str =
    "VKAndroidApp/8.190-70000 (Android 15; SDK 35; arm64-v8a; VK; en)";
const API_VERSION: &str = "5.199";
const MAX_TOKEN: usize = 4096;

#[cfg(not(any(test, feature = "testing")))]
static API_ENGLISH: AtomicBool = AtomicBool::new(false);

// Tests run in parallel on separate threads; keep each test's VK API language isolated.
#[cfg(any(test, feature = "testing"))]
thread_local! {
    static API_ENGLISH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Sets the language sent in VK API `User-Agent` and `lang` parameters across all VK clients.
pub fn set_language(language: Language) {
    let english = matches!(language, Language::English);
    #[cfg(not(any(test, feature = "testing")))]
    API_ENGLISH.store(english, Ordering::Release);
    #[cfg(any(test, feature = "testing"))]
    API_ENGLISH.with(|cell| cell.set(english));
}

/// Returns the current language used for VK API requests.
pub fn language() -> Language {
    #[cfg(not(any(test, feature = "testing")))]
    let english = API_ENGLISH.load(Ordering::Acquire);
    #[cfg(any(test, feature = "testing"))]
    let english = API_ENGLISH.with(std::cell::Cell::get);
    if english {
        Language::English
    } else {
        Language::Russian
    }
}

/// Mobile User-Agent string matching `language` (`ru` or `en`).
pub fn mobile_user_agent_for(language: Language) -> &'static str {
    match language {
        Language::Russian => MOBILE_USER_AGENT_RU,
        Language::English => MOBILE_USER_AGENT_EN,
    }
}

/// Mobile User-Agent string for the active interface language.
pub fn mobile_user_agent() -> &'static str {
    mobile_user_agent_for(language())
}

/// VK API `lang` parameter value matching `language`.
pub fn api_lang_for(language: Language) -> &'static str {
    match language {
        Language::Russian => "ru",
        Language::English => "en",
    }
}

/// VK API `lang` parameter value for the active interface language.
pub fn api_lang() -> &'static str {
    api_lang_for(language())
}

/// OAuth token credentials for a signed-in account. No `Debug`: both tokens
/// grant access to the account.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenSession {
    pub access_token: Zeroizing<String>,
    pub exchange_token: Option<Zeroizing<String>>,
}

impl TokenSession {
    pub fn is_valid(&self) -> bool {
        valid_token(&self.access_token)
            && self
                .exchange_token
                .as_deref()
                .is_none_or(|token| valid_token(token))
    }
}

/// Checks that a token string is non-empty, bounded, and ASCII-graphic.
pub fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_TOKEN
        && token.bytes().all(|byte| byte.is_ascii_graphic())
}

fn client() -> Result<Client, Error> {
    Client::builder()
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| Error::Network)
}

/// Answers a test gives instead of VK, by method name.
#[cfg(test)]
pub(crate) type TestAnswers = Box<dyn FnMut(&str) -> Result<Value, Error>>;

#[cfg(test)]
thread_local! {
    static TEST_ANSWERS: std::cell::RefCell<Option<TestAnswers>> =
        const { std::cell::RefCell::new(None) };
}

/// Lets a test see every call that would go to VK and answer it itself.
#[cfg(test)]
pub(crate) fn answer_calls_with(answers: impl FnMut(&str) -> Result<Value, Error> + 'static) {
    TEST_ANSWERS.set(Some(Box::new(answers)));
}

/// Calls a VK API method with the mobile User-Agent and an optional access token.
fn call_raw(
    access_token: Option<&str>,
    method: &str,
    parameters: &[(&str, &str)],
) -> Result<Value, Error> {
    // As in `SendVk::send_vk`: any request would start VK's wait again.
    if crate::vk::api::vk_hold_left().is_some() {
        return Err(Error::Held);
    }
    #[cfg(test)]
    if let Some(answer) =
        TEST_ANSWERS.with_borrow_mut(|answers| answers.as_mut().map(|answers| answers(method)))
    {
        return answer;
    }
    let client = client()?;
    crate::vk::pace::wait();
    let mut form = Vec::with_capacity(parameters.len() + 3);
    if let Some(token) = access_token {
        form.push(("access_token", token));
    }
    form.push(("v", API_VERSION));
    form.push(("lang", api_lang()));
    form.extend_from_slice(parameters);
    let response = client
        .post(format!("https://{API_HOST}/method/{method}"))
        .header(reqwest::header::USER_AGENT, mobile_user_agent())
        .form(&form)
        .send_logged("vk-tokens", &format!("api {method}"))
        .map_err(qr_auth::network)?;
    let text = qr_auth::read(response)?;
    let value: Value = serde_json::from_str(&text).map_err(|_| Error::InvalidResponse)?;
    if let Some(code) = value.pointer("/error/error_code").and_then(Value::as_i64) {
        return Err(Error::Api(code));
    }
    value.get("response").cloned().ok_or(Error::InvalidResponse)
}

/// Calls a VK API method authenticated with `access_token` and the mobile UA.
pub fn call(access_token: &str, method: &str, parameters: &[(&str, &str)]) -> Result<Value, Error> {
    call_raw(Some(access_token), method, parameters)
}

/// Fetches the signed-in account's profile (`users.get`) and checks its ID.
pub fn fetch_profile(access_token: &str, expected_id: i64) -> Result<Profile, Error> {
    if expected_id <= 0 {
        return Err(Error::InvalidResponse);
    }
    let id_str = expected_id.to_string();
    let response = call(
        access_token,
        "users.get",
        &[
            ("user_ids", id_str.as_str()),
            ("fields", "photo_200,photo_100"),
        ],
    )?;
    parse_profile(&response, expected_id)
}

fn parse_profile(response: &Value, expected_id: i64) -> Result<Profile, Error> {
    let user = response
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("id").and_then(Value::as_i64) == Some(expected_id))
        })
        .ok_or(Error::InvalidResponse)?;
    let name = |key: &str| {
        user.get(key)
            .and_then(Value::as_str)
            .filter(|value| value.len() <= 1024)
            .unwrap_or_default()
            .to_owned()
    };
    Ok(Profile {
        id: expected_id,
        first_name: name("first_name"),
        last_name: name("last_name"),
        avatar_url: profile_avatar_from_object(user),
    })
}

/// Requests an offline exchange token for future renewal (`auth.getExchangeToken`).
pub fn fetch_exchange_token(
    access_token: &str,
    owner_id: i64,
) -> Result<Option<Zeroizing<String>>, Error> {
    let response = call(access_token, "auth.getExchangeToken", &[])?;
    Ok(parse_exchange_token(&response, owner_id))
}

/// The exchange token of a session that has just begun. It is asked for only
/// now, and without it the session ends with its access token: a failure that
/// may pass is not the last word.
pub fn exchange_token_at_sign_in(access_token: &str, owner_id: i64) -> Option<Zeroizing<String>> {
    for attempt in 0..3 {
        if attempt > 0 && !crate::TESTING {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        match fetch_exchange_token(access_token, owner_id) {
            Err(error) if error.passing() => {}
            other => return other.ok().flatten(),
        }
    }
    None
}

fn parse_exchange_token(response: &Value, owner_id: i64) -> Option<Zeroizing<String>> {
    let direct = response.get("exchange_token").and_then(Value::as_str);
    let by_owner = response
        .get("users_exchange_tokens")
        .and_then(Value::as_object)
        .and_then(|map| {
            map.get(&owner_id.to_string())
                .or_else(|| map.values().next())
                .and_then(Value::as_str)
        });
    direct
        .or(by_owner)
        .filter(|token| valid_token(token))
        .map(|token| Zeroizing::new(token.to_owned()))
}

/// Renews an expired access token using its saved `exchange_token` (`auth.refreshTokens`).
pub fn refresh_access_token(
    exchange_token: &str,
    expected_owner: i64,
) -> Result<TokenSession, Error> {
    if expected_owner <= 0 || !valid_token(exchange_token) {
        return Err(Error::InvalidResponse);
    }
    let response = call_raw(
        None,
        "auth.refreshTokens",
        &[
            ("client_id", OAUTH_CLIENT_ID),
            ("client_secret", OAUTH_CLIENT_SECRET),
            ("exchange_tokens", exchange_token),
            ("scope", "all"),
            ("initiator", "expired_token"),
        ],
    )?;
    parse_refresh_response(&response, expected_owner, exchange_token)
}

fn parse_refresh_response(
    response: &Value,
    expected_owner: i64,
    previous_exchange: &str,
) -> Result<TokenSession, Error> {
    let entry = response
        .get("success")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find(|item| {
                item.get("user_id")
                    .and_then(|id| id.as_i64().or_else(|| id.as_str()?.parse().ok()))
                    == Some(expected_owner)
            })
        });
    let Some(entry) = entry else {
        // VK reports revoked/invalid exchange tokens inside `response.errors`
        // with HTTP 200 and an empty `success` list (e.g. `code: 5`).
        if let Some(errors) = response.get("errors").and_then(Value::as_array)
            && !errors.is_empty()
        {
            let code = errors
                .iter()
                .find_map(|item| {
                    item.get("code")
                        .or_else(|| item.get("error_code"))
                        .and_then(Value::as_i64)
                })
                .unwrap_or(5);
            return Err(Error::Api(code));
        }
        return Err(Error::InvalidResponse);
    };
    let access_token = entry
        .pointer("/access_token/token")
        .or_else(|| entry.get("access_token"))
        .and_then(Value::as_str)
        .filter(|token| valid_token(token))
        .map(|token| Zeroizing::new(token.to_owned()))
        .ok_or(Error::InvalidResponse)?;
    let next_exchange = entry
        .get("exchange_token")
        .and_then(Value::as_str)
        .filter(|token| valid_token(token))
        .map(|token| Zeroizing::new(token.to_owned()))
        .unwrap_or_else(|| Zeroizing::new(previous_exchange.to_owned()));
    Ok(TokenSession {
        access_token,
        exchange_token: Some(next_exchange),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn token_validation_rejects_empty_spaces_and_oversized_values() {
        assert!(valid_token("vk1.a.synthetic-token_123"));
        assert!(!valid_token(""));
        assert!(!valid_token("bad token"));
        assert!(!valid_token("line\nbreak"));
        assert!(!valid_token(&"a".repeat(MAX_TOKEN + 1)));
    }

    #[test]
    fn exchange_token_parser_accepts_both_direct_and_owner_map_shapes() {
        let map_shape = json!({
            "users_exchange_tokens": { "42": "synthetic-exchange-42" }
        });
        assert_eq!(
            parse_exchange_token(&map_shape, 42)
                .as_deref()
                .map(String::as_str),
            Some("synthetic-exchange-42")
        );
        let direct_shape = json!({ "exchange_token": "synthetic-direct" });
        assert_eq!(
            parse_exchange_token(&direct_shape, 42)
                .as_deref()
                .map(String::as_str),
            Some("synthetic-direct")
        );
        assert!(parse_exchange_token(&json!({ "exchange_token": "bad token" }), 42).is_none());
    }

    #[test]
    fn refresh_response_verifies_owner_and_preserves_exchange_token() {
        let nested = json!({
            "success": [{
                "user_id": 42,
                "access_token": { "token": "synthetic-new-access", "expires_in": 0 }
            }]
        });
        let renewed = parse_refresh_response(&nested, 42, "synthetic-old-exchange")
            .expect("valid nested refresh response");
        assert_eq!(renewed.access_token.as_str(), "synthetic-new-access");
        assert_eq!(
            renewed.exchange_token.as_deref().map(String::as_str),
            Some("synthetic-old-exchange")
        );
        // Different owner must be rejected.
        assert!(parse_refresh_response(&nested, 99, "synthetic-old-exchange").is_err());

        let rotated = json!({
            "success": [{
                "user_id": "42",
                "access_token": "synthetic-flat-access",
                "exchange_token": "synthetic-rotated-exchange"
            }]
        });
        let renewed = parse_refresh_response(&rotated, 42, "synthetic-old-exchange")
            .expect("valid flat refresh response");
        assert_eq!(renewed.access_token.as_str(), "synthetic-flat-access");
        assert_eq!(
            renewed.exchange_token.as_deref().map(String::as_str),
            Some("synthetic-rotated-exchange")
        );
    }

    #[test]
    fn refresh_response_reports_revoked_exchange_token_as_api_error() {
        let revoked = json!({
            "errors": [{
                "index": 0,
                "code": 5,
                "description": "Exchange token is invalid"
            }],
            "success": []
        });
        assert_eq!(
            parse_refresh_response(&revoked, 42, "synthetic-old-exchange").err(),
            Some(Error::Api(5))
        );

        let throttled = json!({
            "errors": [{ "index": 0, "code": 9 }],
            "success": []
        });
        assert_eq!(
            parse_refresh_response(&throttled, 42, "synthetic-old-exchange").err(),
            Some(Error::Api(9))
        );
    }

    #[test]
    fn profile_parser_checks_owner_id() {
        let value = json!([{
            "id": 42,
            "first_name": "Ada",
            "last_name": "Lovelace",
            "photo_200": "https://sun9-1.userapi.com/c1/avatar.jpg"
        }]);
        let profile = parse_profile(&value, 42).expect("matching profile");
        assert_eq!(profile.id, 42);
        assert_eq!(profile.first_name, "Ada");
        assert_eq!(profile.last_name, "Lovelace");
        assert!(profile.avatar_url.is_some());
        assert!(parse_profile(&value, 99).is_err());
    }

    #[test]
    fn mobile_user_agent_and_api_lang_follow_interface_language() {
        set_language(Language::Russian);
        assert_eq!(language(), Language::Russian);
        assert_eq!(api_lang(), "ru");
        assert!(mobile_user_agent().ends_with("; VK; ru)"));

        set_language(Language::English);
        assert_eq!(language(), Language::English);
        assert_eq!(api_lang(), "en");
        assert!(mobile_user_agent().ends_with("; VK; en)"));
        assert_eq!(
            mobile_user_agent().strip_suffix("; VK; en)"),
            mobile_user_agent_for(Language::Russian).strip_suffix("; VK; ru)")
        );

        set_language(Language::Russian);
    }
}
