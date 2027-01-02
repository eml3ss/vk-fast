//! The VK Music API client: every request after sign-in, paced and held
//! back by VK's anti-bot checks, and its replies parsed into the app's data.

use std::{
    collections::{HashMap, HashSet},
    io::Read,
    sync::{
        Arc, Mutex, RwLock, TryLockError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::vk::http::{Client, Response};
use reqwest::header::CONTENT_TYPE;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::{
    i18n::Language,
    model::{
        AlbumRef, ArtistRef, AudioPage, Profile, Track, album_from_object, artists_from_object,
        audio_unavailable_from_fields, audio_unavailable_from_object, cover_from_object,
        library_liked_from_object, parse_release_key, profile_avatar_from_object,
        release_key_from_object, subtitle_from_value, valid_artist_id, valid_cover_url,
    },
    vk::tokens::{self, TokenSession},
};

mod artist_follow;
mod audio_upload;
mod catalog;
mod explore;
mod hold;
mod home_catalog;
mod library;
mod library_search;
mod listening;
mod mix;
mod owner_page;
mod parse;
mod playlist_follow;
mod playlist_manage;
mod search;
mod session;
mod streams;
#[cfg(test)]
mod tests;
mod tracks;
mod types;
use self::{catalog::*, mix::*, parse::*, search::*, streams::*};
pub use artist_follow::{ArtistPicks, FollowedArtist};
pub use explore::{
    Curator, EDITORIAL_ID, ExploreBlock, ExploreCard, ExploreItems, ExploreLink, ExploreLook,
    ExplorePage, ExploreSource, ExploreTabs, ExploreTarget, LibraryList, SIMILAR_ID, tile_title,
};
pub use hold::*;
pub use home_catalog::MixTile;
pub use home_catalog::{ArtistMix, CatalogMix, FriendPlaylist, HomeCatalog, order_collections};
pub use library_search::{LibraryFound, LibraryMore};
pub use listening::{ListeningEvent, Reason};
pub use owner_page::{OWNER_TRACKS, OwnerClosed, OwnerPage, OwnerTracks};
pub use playlist_follow::PlaylistFollowChange;
pub use playlist_manage::{
    PLAYLIST_DESCRIPTION_MAX_CHARS, PlaylistCoverChange, PlaylistEditDetails, PlaylistEditUpdate,
};
pub use streams::AudioLink;
pub use types::*;

const MAX_RESPONSE: u64 = 16 * 1024 * 1024;

const LOGICAL_PAGE_SIZE: usize = 100;
const MAX_QUEUED_TRACKS: usize = 50_000;
pub const PLAYLIST_TITLE_MAX_CHARS: usize = 100;
const LOOKUP_BUDGET: Duration = Duration::from_secs(60);
pub(crate) const USER_AGENT: &str = crate::vk::client_platform::USER_AGENT;

/// Sends a request to VK in its turn (`pace`) and logs it.
trait SendVk {
    type Answer;
    fn send_vk(self, what: &str) -> Self::Answer;
}

impl SendVk for crate::vk::http::RequestBuilder {
    type Answer = crate::vk::http::Result<Response>;
    fn send_vk(self, what: &str) -> Self::Answer {
        // While VK limits the app, nothing goes out: each request would only
        // start VK's wait again.
        if vk_hold_left().is_some() {
            return Err(crate::vk::http::Error::held());
        }
        crate::vk::pace::wait();
        // The pause may have begun while this request waited its turn.
        if vk_hold_left().is_some() {
            return Err(crate::vk::http::Error::held());
        }
        self.send_logged("vk-http", what)
    }
}

/// Uploads of the user's own MP3s stream from the file with progress, on
/// their own client.
impl SendVk for reqwest::blocking::RequestBuilder {
    type Answer = reqwest::Result<reqwest::blocking::Response>;
    fn send_vk(self, what: &str) -> Self::Answer {
        crate::vk::pace::wait();
        self.send_logged("vk-http", what)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    NoSession,
    Expired,
    TokenExpired,
    /// VK refused this one method as called too often (codes 6, 9 and 29).
    /// It answers everything else.
    TooOften,
    /// VK's anti-bot check: nothing is asked of it until the pause is over.
    Limited,
    /// Any other failure that may pass by itself. The sign-in is kept.
    Temporary,
    WrongAccount,
    Unverified,
    Network,
    Timeout,
    Http(u16),
    Rejected,
    Format,
    TooLarge,
    Pagination,
    NoStream,
    NoAlbum,
    Canceled,
}

impl ApiError {
    /// Whether the same request may well succeed a little later.
    pub fn passes(&self) -> bool {
        matches!(self, Self::TooOften | Self::Limited | Self::Temporary)
    }

    /// The heading of a notice about VK's own limits, told apart from the
    /// app's failures.
    pub fn limit_title(&self, language: Language) -> Option<&'static str> {
        match self {
            Self::TooOften => Some(language.text("VK просит помедленнее", "VK asks to slow down")),
            Self::Limited => Some(language.text(
                "VK временно ограничил запросы",
                "VK is limiting requests for now",
            )),
            _ => None,
        }
    }

    pub fn localized(&self, language: Language) -> String {
        let text = match self {
            Self::Canceled => language.text("Загрузка трека отменена.", "Track loading was canceled."),
            Self::NoSession => language.text(
                "Сессия VK не найдена. Войдите в аккаунт.",
                "No VK session was found. Sign in to your account.",
            ),
            Self::Expired => language.text(
                "Вы вышли из аккаунта VK или сессия была завершена. Войдите заново.",
                "You were signed out of VK or the session ended. Sign in again.",
            ),
            Self::TokenExpired => language.text(
                "Не удалось обновить ключ музыки VK. Повторите попытку.",
                "Could not refresh the VK music key. Try again.",
            ),
            Self::TooOften => language.text(
                "Слишком часто: VK временно ограничил это. Остальное работает, попробуйте чуть позже.",
                "Too often: VK has limited this for a while. Everything else works; try again a bit later.",
            ),
            Self::Limited => language.text(
                "С вашей сети было слишком много запросов. Обычно VK сам снимает ограничение через несколько минут.",
                "Your network sent too many requests. VK usually lifts the limit by itself in a few minutes.",
            ),
            Self::Temporary => language.text(
                "VK не выполнил запрос. Попробуйте ещё раз чуть позже.",
                "VK did not complete the request. Try again a bit later.",
            ),
            Self::WrongAccount => language.text(
                "Сессия VK не соответствует подтверждённому аккаунту. Войдите заново.",
                "The VK session does not match the approved account. Sign in again.",
            ),
            Self::Unverified => language.text(
                "Не удалось подтвердить аккаунт сессии сайта VK. Повторите подключение музыки.",
                "Could not verify the VK website account. Reconnect your music session.",
            ),
            Self::Network => language.text("Не удалось связаться с сайтом VK.", "Could not connect to the VK website."),
            Self::Timeout => language.text("Сайт VK не ответил вовремя. Повторите попытку.", "The VK website timed out. Try again."),
            Self::Http(code) => return format!("{} {code}.", language.text("Сайт VK вернул HTTP", "The VK website returned HTTP")),
            Self::Rejected => language.text(
                "Сайт VK отклонил запрос к музыке. Проверьте, доступна ли музыка в обычном браузере.",
                "The VK website rejected the music request. Check that music is available in your normal browser.",
            ),
            Self::Format => language.text(
                "VK прислал неожиданный ответ. Повторите попытку.",
                "VK sent an unexpected response. Try again.",
            ),
            Self::TooLarge => language.text("Ответ сайта VK слишком большой.", "The VK website response is too large."),
            Self::Pagination => language.text(
                "VK вернул некорректное продолжение списка. Обновите музыку.",
                "VK returned an invalid continuation of the list. Refresh your music.",
            ),
            Self::NoStream => language.text(
                "Не удалось получить аудиопоток VK. Попробуйте ещё раз.",
                "Could not resolve the VK audio stream. Try again.",
            ),
            Self::NoAlbum => language.text(
                "VK не указал альбом или сингл для этого трека.",
                "VK did not specify an album or single for this track.",
            ),
        };
        text.into()
    }
}

// No Debug: the client holds session credentials.
#[derive(Clone)]
pub struct ApiClient {
    http: Client,
    /// Direct VK API token session.
    token_session: Arc<RwLock<TokenSession>>,
    /// Bumped when `auth.refreshTokens` renews the token session.
    token_revision: Arc<AtomicU64>,
    token_saved: Arc<AtomicU64>,
    state: Arc<Mutex<State>>,
    mix_gate: Arc<Mutex<()>>,
    /// Parallel requests refresh an expired music key once, not each.
    key_gate: Arc<Mutex<()>>,
    /// One renewal of the token at a time.
    renew_gate: Arc<Mutex<()>>,
}

#[derive(Default)]
struct State {
    verified_owner: Option<i64>,
    generation: u64,
    streams: HashMap<(i64, i64), StreamInfo>,
    mix: Option<MixSession>,
    /// Set when VK rejects the current token so the next fetch renews it.
    token_needs_refresh: bool,
    followed_playlists: playlist_follow::FollowState,
    followed_artists: artist_follow::FollowState,
}

struct CatalogLookup<'a> {
    canceled: &'a AtomicBool,
    deadline: Instant,
}

impl CatalogLookup<'_> {
    fn check(&self) -> Result<(), ApiError> {
        if self.canceled.load(Ordering::Acquire) {
            Err(ApiError::Canceled)
        } else if Instant::now() >= self.deadline {
            Err(ApiError::Timeout)
        } else {
            Ok(())
        }
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

use crate::diagnostics::SendLogged;

fn network(error: crate::vk::http::Error) -> ApiError {
    if error.is_held() {
        ApiError::Limited
    } else if error.is_timeout() {
        ApiError::Timeout
    } else {
        ApiError::Network
    }
}

fn token_error_to_web(error: crate::vk::qr_auth::Error) -> ApiError {
    match error {
        crate::vk::qr_auth::Error::Api(5 | 1114 | 1116 | 1117 | 3610) => ApiError::Expired,
        crate::vk::qr_auth::Error::Held | crate::vk::qr_auth::Error::Http(429) => ApiError::Limited,
        crate::vk::qr_auth::Error::Api(6 | 9 | 29) => ApiError::TooOften,
        crate::vk::qr_auth::Error::Api(10) => ApiError::Temporary,
        crate::vk::qr_auth::Error::Timeout => ApiError::Timeout,
        crate::vk::qr_auth::Error::Network => ApiError::Network,
        crate::vk::qr_auth::Error::Http(500..=599) => ApiError::Temporary,
        crate::vk::qr_auth::Error::Http(401) => ApiError::Expired,
        crate::vk::qr_auth::Error::Http(code) => ApiError::Http(code),
        crate::vk::qr_auth::Error::Canceled => ApiError::Canceled,
        _ => ApiError::Format,
    }
}

fn body(response: Response) -> Result<Zeroizing<String>, ApiError> {
    let status = response.status();
    if status.as_u16() == 401 {
        return Err(ApiError::Expired);
    }
    if !status.is_success() {
        return Err(ApiError::Http(status.as_u16()));
    }
    let windows_1251 = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("windows-1251"));
    let mut bytes = Zeroizing::new(Vec::new());
    response
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ApiError::Network)?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(ApiError::TooLarge);
    }
    if windows_1251 {
        let (text, _, errors) = encoding_rs::WINDOWS_1251.decode(&bytes);
        if errors {
            return Err(ApiError::Format);
        }
        Ok(Zeroizing::new(text.into_owned()))
    } else {
        let text = std::str::from_utf8(&bytes).map_err(|_| ApiError::Format)?;
        Ok(Zeroizing::new(text.to_owned()))
    }
}

fn token_body(response: Response) -> Result<Zeroizing<String>, ApiError> {
    body(response).map_err(|error| match error {
        ApiError::Expired => ApiError::TokenExpired,
        other => other,
    })
}

impl ApiClient {
    fn api_method_url(api_host: &str, method: &str, lang: &str) -> String {
        format!("https://{api_host}/method/{method}?v=5.289&lang={lang}")
    }

    fn post_api_method(
        &self,
        session: &MixSession,
        method: &str,
        form: &[(&str, &str)],
    ) -> Result<Response, ApiError> {
        if crate::vk::pace::in_background() && method_rests(method) {
            return Err(ApiError::TooOften);
        }
        let url = Self::api_method_url(session.api_host, method, tokens::api_lang());
        self.http
            .post(url)
            .header(reqwest::header::USER_AGENT, tokens::mobile_user_agent())
            .form(form)
            .send_vk(&format!("api {method}"))
            .map_err(network)
            .and_then(|response| {
                if sent_to_check(&response) {
                    Err(ApiError::Limited)
                } else {
                    Ok(response)
                }
            })
    }

    fn detail_request(
        &self,
        owner: i64,
        generation: u64,
        method: &'static str,
        params: Vec<(&'static str, String)>,
        canceled: &AtomicBool,
    ) -> Result<Value, ApiError> {
        self.detail_request_with(
            owner,
            generation,
            method,
            canceled,
            || self.fetch_mix_session(owner, canceled),
            |session| {
                let mut form: Vec<_> = params
                    .iter()
                    .map(|(key, value)| (*key, value.as_str()))
                    .collect();
                form.push(("access_token", session.token.as_str()));
                let response = self.post_api_method(session, method, &form)?;
                let value = detail_response(method, &token_body(response)?)?;
                clear_challenge();
                Ok(value)
            },
        )
    }

    fn detail_request_with(
        &self,
        owner: i64,
        generation: u64,
        method: &'static str,
        canceled: &AtomicBool,
        mut fetch: impl FnMut() -> Result<MixSession, ApiError>,
        mut request: impl FnMut(&MixSession) -> Result<Value, ApiError>,
    ) -> Result<Value, ApiError> {
        let mut retried = false;
        loop {
            self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
            let cached = || {
                self.state
                    .lock()
                    .map_err(|_| ApiError::Unverified)
                    .map(|state| {
                        state
                            .mix
                            .as_ref()
                            .filter(|session| session.expires > now() + 60)
                            .cloned()
                    })
            };
            let session = match cached()? {
                Some(session) => session,
                None => {
                    let _key = self.key_gate.lock().map_err(|_| ApiError::Unverified)?;
                    let session = match cached()? {
                        Some(session) => session,
                        None => fetch()?,
                    };
                    let mut state = self.state.lock().map_err(|_| ApiError::Unverified)?;
                    if canceled.load(Ordering::Acquire) {
                        return Err(ApiError::Canceled);
                    }
                    if state.verified_owner != Some(owner) || state.generation != generation {
                        return Err(ApiError::Unverified);
                    }
                    // Reuse credentials another request has already refreshed,
                    // preserving its continuous Mix position.
                    if let Some(cached) = state
                        .mix
                        .as_ref()
                        .filter(|cached| cached.expires > now() + 60)
                    {
                        cached.clone()
                    } else {
                        state.mix = Some(session.clone());
                        session
                    }
                }
            };
            self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
            let mut result = request(&session);
            // VK allows only a few API calls per second; artist pages and Home
            // can briefly exceed it. Read-only calls wait and try again.
            let mut pause = Duration::from_millis(350);
            while result.as_ref().is_err_and(ApiError::passes)
                && detail_method_is_readonly(method)
                && vk_hold_left().is_none()
                && !method_rests(method)
                && pause <= Duration::from_millis(1400)
            {
                let until = Instant::now() + pause;
                while Instant::now() < until {
                    if canceled.load(Ordering::Acquire) {
                        return Err(ApiError::Canceled);
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                pause *= 2;
                result = request(&session);
            }
            self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
            if result == Err(ApiError::TokenExpired) {
                self.forget_mix_session(owner, generation, &session);
                crate::diagnostics::event("session", "music_key_rejected; account_retained");
                if !retried && detail_method_is_readonly(method) {
                    retried = true;
                    crate::diagnostics::event("session", "music_key_refresh; retry_read");
                    continue;
                }
            }
            return result;
        }
    }
}

fn detail_method_is_readonly(method: &str) -> bool {
    matches!(
        method,
        "audio.get"
            | "audio.getById"
            | "audio.getFollowedArtists"
            | "audio.getLyrics"
            | "audio.getOnboardingArtists"
            | "audio.getPlaylistById"
            | "audio.getPlaylists"
            | "audio.getSearchSuggestions"
            | "audio.getUploadServer"
            | "audio.search"
            | "audio.searchAlbums"
            | "audio.searchArtists"
            | "audio.searchPlaylists"
            | "catalog.getAudio"
            | "catalog.getAudioArtist"
            | "catalog.getAudioCurator"
            | "catalog.getAudioSearch"
            | "catalog.getBlockItems"
            | "catalog.getSection"
            | "users.get"
            | "groups.getById"
    )
}

/// Logs the code of an error VK answered with (inside a 200 response, so
/// the HTTP status alone shows nothing): 6, 9 and 29 are VK asking to slow
/// down, 14 a captcha, 17 a check of the account.
fn log_api_error(error: &Value) {
    let code = error.get("error_code").and_then(number).unwrap_or(-1);
    let meaning = match code {
        6 => "too many requests per second",
        9 => "flood control",
        14 => "captcha",
        17 => "validation required",
        29 => "rate limit reached",
        5 | 27 | 28 => "token",
        _ => "other",
    };
    crate::diagnostics::event("vk-http", &format!("api error code={code} ({meaning})"));
}

/// What the error in `method`'s answer means for the app.
fn method_error(method: &str, error: &Value) -> ApiError {
    log_api_error(error);
    match error.get("error_code").and_then(number) {
        Some(5 | 27 | 28 | 1114 | 1116 | 1117 | 3610) => ApiError::TokenExpired,
        // "Too many requests per second": slow down pacer and pause briefly.
        Some(6) => {
            crate::vk::pace::cool_down();
            ApiError::TooOften
        }
        // The same thing asked too often (9) or the method's own limit (29):
        // VK answers everything else, so only background calls of this
        // method rest. It once
        // stopped the whole app for minutes after a few likes in a row.
        Some(9 | 29) => {
            rest_method(method);
            ApiError::TooOften
        }
        // A captcha is VK's anti-bot check: pause VK traffic before
        // background loops escalate it to `/challenge.html`.
        Some(14) => {
            note_challenge();
            ApiError::Limited
        }
        _ => ApiError::Rejected,
    }
}

fn detail_response(method: &str, text: &str) -> Result<Value, ApiError> {
    let mut value: Value = serde_json::from_str(text).map_err(|_| ApiError::Format)?;
    if let Some(error) = value.get("error") {
        return Err(method_error(method, error));
    }
    value
        .get_mut("response")
        .map(Value::take)
        .ok_or(ApiError::Format)
}
