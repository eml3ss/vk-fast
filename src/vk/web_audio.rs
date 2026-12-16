//! VK's private web music endpoint, isolated from VK ID credentials.
//! Parses website sections, opaque pagination cursors and audio reload replies.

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

use crate::vk::vk_http::{Client, Response};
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
    vk::vk_tokens::{self, TokenSession},
};

mod artist_follow;
mod audio_upload;
mod home_catalog;
mod owner_page;
mod playlist_follow;
mod playlist_manage;
pub use artist_follow::{ArtistPicks, FollowedArtist};
pub use home_catalog::MixTile;
pub use home_catalog::{ArtistMix, CatalogMix, FriendPlaylist, HomeCatalog};
pub use owner_page::{OwnerClosed, OwnerPage};
pub use playlist_follow::PlaylistFollowChange;
pub use playlist_manage::{
    PLAYLIST_DESCRIPTION_MAX_CHARS, PlaylistCoverChange, PlaylistEditDetails, PlaylistEditUpdate,
};

const MAX_RESPONSE: u64 = 16 * 1024 * 1024;
const LOGICAL_PAGE_SIZE: usize = 100;
const MAX_QUEUED_TRACKS: usize = 50_000;
pub const PLAYLIST_TITLE_MAX_CHARS: usize = 100;
const LOOKUP_BUDGET: Duration = Duration::from_secs(60);
/// How many times one mix continuation asks VK while it repeats the batch
/// it just sent, and the pause before asking again.
const MIX_ASKS: usize = 2;
#[cfg(not(test))]
const MIX_REPEAT_PAUSE: Duration = Duration::from_millis(1500);
#[cfg(test)]
const MIX_REPEAT_PAUSE: Duration = Duration::from_millis(1);
pub(crate) const USER_AGENT: &str = crate::vk::client_platform::USER_AGENT;

/// Sends a request to VK in its turn (`vk_pace`) and logs it.
trait SendVk {
    type Answer;
    fn send_vk(self, what: &str) -> Self::Answer;
}

impl SendVk for crate::vk::vk_http::RequestBuilder {
    type Answer = crate::vk::vk_http::Result<Response>;
    fn send_vk(self, what: &str) -> Self::Answer {
        // While VK limits the app, nothing goes out: each request would only
        // start VK's wait again.
        if vk_hold_left().is_some() {
            return Err(crate::vk::vk_http::Error::held());
        }
        crate::vk::vk_pace::wait();
        self.send_logged("vk-http", what)
    }
}

/// Uploads of the user's own MP3s stream from the file with progress, on
/// their own client.
impl SendVk for reqwest::blocking::RequestBuilder {
    type Answer = reqwest::Result<reqwest::blocking::Response>;
    fn send_vk(self, what: &str) -> Self::Answer {
        crate::vk::vk_pace::wait();
        self.send_logged("vk-http", what)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebAudioError {
    NoSession,
    Expired,
    TokenExpired,
    /// VK's anti-bot or rate-limit check, or a request that failed while the
    /// website session was confirmed alive. The sign-in is kept.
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

impl WebAudioError {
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
            Self::Temporary => language.text(
                "VK временно не выполнил запрос. Вход сохранён — повторите чуть позже.",
                "VK temporarily did not complete the request. You are still signed in; try again shortly.",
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

/// Server-provided Home playlist metadata. Access keys stay in memory only.
/// This deliberately does not label a regular playlist as VK Mix.
#[derive(Clone)]
pub struct HomeCollection {
    pub id: String,
    pub owner_id: i64,
    pub playlist_id: i64,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
    pub access_key: Option<Zeroizing<String>>,
    pub tracks: Vec<Track>,
}

struct ParsedHome {
    collections: Vec<HomeCollection>,
    streams: HashMap<(i64, i64), StreamInfo>,
}

type HomeTracks = (Vec<Track>, HashMap<(i64, i64), StreamInfo>);
type ParsedArtist = (ArtistPage, HashMap<(i64, i64), StreamInfo>);

/// VK Mix settings as VK's own "Configure VK Mix" dialog shows them:
/// categories such as mood, familiarity and language, each with options.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MixSettings {
    /// The stream these settings belong to; tuned batches use the same id.
    pub mix_id: String,
    pub title: String,
    pub subtitle: String,
    pub categories: Vec<MixCategory>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixCategory {
    pub id: String,
    pub title: String,
    /// True when VK marks the group as `pictured_button_horizontal_group`
    /// (moods), where each option has its own icon tile.
    pub pictured: bool,
    pub options: Vec<MixOption>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixOption {
    pub id: String,
    pub title: String,
    /// The option VK currently applies to this account's mix.
    pub selected: bool,
    /// Validated HTTPS URL of VK's option icon (Lottie JSON with embedded PNG
    /// or a direct image), populated only for pictured categories.
    pub icon_url: Option<String>,
}

/// One tuned VK Mix: like VK's player, a random 13-digit id for this set of
/// choices, sent with every batch, and one option per category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixTuning {
    pub mix_id: String,
    pub id: u64,
    pub choices: Vec<(String, String)>,
}

impl MixTuning {
    /// `{"id":<id>,"<category>":["<option>"],...}`, as VK's web player sends.
    fn options(&self) -> String {
        let mut object = serde_json::Map::new();
        object.insert("id".into(), Value::from(self.id));
        for (category, option) in &self.choices {
            object.insert(category.clone(), Value::from(vec![option.clone()]));
        }
        Value::Object(object).to_string()
    }
}

/// One fresh server-selected batch from the personalized VK Mix stream.
pub struct MixPage {
    pub tracks: Vec<Track>,
    pub has_more: bool,
}

/// Search is independent of the library and keeps temporary media links in memory.
#[derive(Clone, Default)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub artists: Vec<ArtistRef>,
    pub artist_images: HashMap<String, String>,
    pub albums: Vec<AlbumRef>,
    pub playlists: Vec<UserPlaylist>,
    pub has_more: bool,
    pub next_offset: usize,
    /// How far the artist, album and playlist tabs have gone through VK's
    /// "Show all" of this search.
    pub more: SearchMoreState,
    /// Which found albums VK marks as singles or EPs.
    pub album_kinds: HashMap<(i64, i64), crate::vk::artist_releases::Kind>,
}

/// A search tab VK continues past its first results, as its "Show all".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchKind {
    Artists,
    Albums,
    Playlists,
}

/// The "Show all" sections of one search, as VK's own search page has
/// them. Their ids are opaque and live only in memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchSections {
    artists: Option<String>,
    albums: Option<String>,
    playlists: Option<String>,
}

impl SearchSections {
    fn get(&self, kind: SearchKind) -> Option<&str> {
        match kind {
            SearchKind::Artists => self.artists.as_deref(),
            SearchKind::Albums => self.albums.as_deref(),
            SearchKind::Playlists => self.playlists.as_deref(),
        }
        .filter(|id| !id.is_empty())
    }

    fn slot(&mut self, kind: SearchKind) -> &mut Option<String> {
        match kind {
            SearchKind::Artists => &mut self.artists,
            SearchKind::Albums => &mut self.albums,
            SearchKind::Playlists => &mut self.playlists,
        }
    }
}

/// Where a tab's "Show all" goes on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SearchCursor {
    /// Not asked yet: the first page of the section comes next.
    #[default]
    Start,
    Next(String),
    Done,
}

#[derive(Clone, Debug, Default)]
pub struct SearchMoreState {
    pub sections: Option<SearchSections>,
    pub artists: SearchCursor,
    pub albums: SearchCursor,
    pub playlists: SearchCursor,
}

impl SearchMoreState {
    pub fn cursor(&self, kind: SearchKind) -> &SearchCursor {
        match kind {
            SearchKind::Artists => &self.artists,
            SearchKind::Albums => &self.albums,
            SearchKind::Playlists => &self.playlists,
        }
    }

    pub fn cursor_mut(&mut self, kind: SearchKind) -> &mut SearchCursor {
        match kind {
            SearchKind::Artists => &mut self.artists,
            SearchKind::Albums => &mut self.albums,
            SearchKind::Playlists => &mut self.playlists,
        }
    }
}

/// One more page of a search tab, from VK's "Show all" section.
#[derive(Clone, Default)]
pub struct SearchMore {
    pub sections: SearchSections,
    pub artists: Vec<ArtistRef>,
    pub artist_images: HashMap<String, String>,
    pub albums: Vec<AlbumRef>,
    pub playlists: Vec<UserPlaylist>,
    pub album_kinds: HashMap<(i64, i64), crate::vk::artist_releases::Kind>,
    /// Where the section goes on; `None` once VK has no more.
    pub next: Option<String>,
}

impl SearchResults {
    /// Adds a page of a tab, skipping what is already shown, and moves the
    /// tab's cursor on. A page that adds nothing ends the tab, so a section
    /// that repeats itself cannot keep asking.
    pub fn extend_with(&mut self, kind: SearchKind, page: SearchMore) -> usize {
        self.more.sections = Some(page.sections);
        let added = match kind {
            SearchKind::Artists => {
                let mut seen: HashSet<_> = self.artists.iter().map(|a| a.id.clone()).collect();
                let before = self.artists.len();
                for artist in page.artists {
                    if self.artists.len() < MAX_SEARCH_TAB && seen.insert(artist.id.clone()) {
                        self.artists.push(artist);
                    }
                }
                for (id, image) in page.artist_images {
                    self.artist_images.entry(id).or_insert(image);
                }
                self.artists.len() - before
            }
            SearchKind::Albums => {
                self.album_kinds.extend(page.album_kinds);
                let mut seen: HashSet<_> = self.albums.iter().map(|a| (a.owner_id, a.id)).collect();
                let before = self.albums.len();
                for album in page.albums {
                    if self.albums.len() < MAX_SEARCH_TAB && seen.insert((album.owner_id, album.id))
                    {
                        self.albums.push(album);
                    }
                }
                self.albums.len() - before
            }
            SearchKind::Playlists => {
                let mut seen: HashSet<_> = self
                    .playlists
                    .iter()
                    .map(|p| (p.album.owner_id, p.album.id))
                    .collect();
                let before = self.playlists.len();
                for playlist in page.playlists {
                    if self.playlists.len() < MAX_SEARCH_TAB
                        && seen.insert((playlist.album.owner_id, playlist.album.id))
                    {
                        self.playlists.push(playlist);
                    }
                }
                self.playlists.len() - before
            }
        };
        let full = match kind {
            SearchKind::Artists => self.artists.len(),
            SearchKind::Albums => self.albums.len(),
            SearchKind::Playlists => self.playlists.len(),
        } >= MAX_SEARCH_TAB;
        // The section's first page repeats what the search showed already:
        // only a later page that adds nothing ends the tab.
        let first = *self.more.cursor(kind) == SearchCursor::Start;
        *self.more.cursor_mut(kind) = match page.next {
            Some(next) if (added > 0 || first) && !full => SearchCursor::Next(next),
            _ => SearchCursor::Done,
        };
        added
    }
}

/// A search tab stops growing here, however much more VK has.
pub const MAX_SEARCH_TAB: usize = 1000;

/// Public artist data returned by VK's own catalog. No synthesized library page.
#[derive(Clone)]
pub struct ArtistPage {
    pub artist: ArtistRef,
    pub image_url: Option<String>,
    pub tracks: Vec<Track>,
    pub popular_source: crate::vk::artist_catalog::PopularTracksSource,
    pub latest_releases: Vec<crate::vk::artist_releases::Release>,
    pub discography: Vec<crate::vk::artist_releases::Release>,
    pub releases_error: Option<WebAudioError>,
    /// The banner, popular tracks and latest releases are shown while the
    /// full discography is still loading.
    pub releases_pending: bool,
    /// VK's "You may also like" artists, in VK's order.
    pub related: Vec<RelatedArtist>,
    /// Others' releases the artist appears on ("Appears on"), in VK's order.
    pub featuring: Vec<crate::vk::artist_releases::Release>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedArtist {
    pub artist: ArtistRef,
    pub image_url: Option<String>,
}

/// Where a moved audio goes: behind one audio or in front of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Neighbour {
    After((i64, i64)),
    Before((i64, i64)),
}

#[derive(Clone)]
pub struct AlbumPage {
    pub album: AlbumRef,
    pub artists: Vec<ArtistRef>,
    pub year: Option<u32>,
    pub description: Option<String>,
    pub creator: Option<PlaylistCreator>,
    pub tracks: Vec<Track>,
    /// VK's reported count, independent of the rows successfully returned.
    pub total_tracks: Option<usize>,
    pub stats: AlbumStats,
    /// Album, single or EP, as VK marks the release (`album.type`).
    pub kind: crate::vk::artist_releases::Kind,
}

impl AlbumPage {
    pub fn confirmed_empty(&self) -> bool {
        self.tracks.is_empty() && self.total_tracks == Some(0)
    }

    fn observe_track_count(&mut self, count: Option<usize>) {
        // An empty/incomplete items response does not erase a positive count
        // supplied by playlist metadata. Absence is established only by zero.
        if let Some(count) = count {
            self.total_tracks = Some(self.total_tracks.unwrap_or(0).max(count));
        }
        if !self.tracks.is_empty() {
            self.total_tracks = Some(self.total_tracks.unwrap_or(0).max(self.tracks.len()));
        }
    }
}

/// The person or community that owns the original playlist, independent of
/// musical artists and of a saved copy's local playback identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistCreator {
    pub owner_id: i64,
    pub name: String,
}

/// Playlists returned by the current account's library. References and access
/// keys remain in memory and are never substituted with Home recommendations.
#[derive(Clone)]
pub struct UserPlaylist {
    pub album: AlbumRef,
    pub kind: CollectionKind,
    pub byline: String,
    /// Server-provided source of a followed copy; never guessed from its title.
    pub original: Option<AlbumRef>,
    pub subtitle: String,
    pub track_count: Option<usize>,
    /// Native edit permission, never inferred from a followed copy's local ID.
    pub can_add_tracks: bool,
    /// An album's own kind (album, single or EP) when VK says it.
    pub release: crate::vk::artist_releases::Kind,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub enum CollectionKind {
    #[default]
    Playlist,
    Album,
}

fn collection_kind(value: &Value) -> CollectionKind {
    let album = value
        .get("is_album")
        .is_some_and(|value| value.as_bool() == Some(true) || value.as_u64() == Some(1))
        || value.get("type").is_some_and(|value| {
            value.as_u64() == Some(1)
                || value
                    .as_str()
                    .is_some_and(|kind| matches!(kind, "album" | "single" | "ep"))
        })
        || value
            .get("album_type")
            .and_then(Value::as_str)
            .is_some_and(|kind| matches!(kind, "main" | "album" | "single" | "ep"));
    if album {
        CollectionKind::Album
    } else {
        CollectionKind::Playlist
    }
}

/// Optional release statistics from VK's own playlist metadata. Missing values
/// stay absent: follower counts and the local fetch time are not substitutes.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct AlbumStats {
    pub plays: Option<u64>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum MixSource {
    #[default]
    Personal,
    Track((i64, i64)),
    Playlist((i64, i64)),
    /// A Home catalog tile; its parameters travel with the request.
    Catalog(u64),
    /// VK Mix with the user's settings; the id is the tuning's own.
    Tuned(u64),
}

impl MixSource {
    fn params(self) -> Vec<(&'static str, String)> {
        match self {
            Self::Personal => vec![("mix_id", "vk_mix".into())],
            Self::Track((owner, audio)) => vec![
                ("mix_id", "track_mix".into()),
                ("entity_id", format!("{owner}_{audio}")),
            ],
            Self::Playlist((owner, playlist)) => vec![
                ("mix_id", "playlist_mix".into()),
                ("entity_id", format!("{owner}_{playlist}")),
            ],
            Self::Catalog(_) | Self::Tuned(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod playlist_mix_tests;

// No Debug: web tokens are credentials and only live in this verified client.
#[derive(Clone)]
struct MixSession {
    token: Zeroizing<String>,
    expires: i64,
    api_host: &'static str,
    previous_batch: Vec<(i64, i64)>,
    previous_source: MixSource,
}

// No Debug: the client holds session credentials.
#[derive(Clone)]
pub struct WebAudioClient {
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

// Per-track URL hashes are credentials for the private reload endpoint.
#[derive(Clone, Default)]
struct StreamInfo {
    reload_id: Option<Zeroizing<String>>,
    original_url: Option<Zeroizing<String>>,
    access_key: Option<Zeroizing<String>>,
    track_code: Option<String>,
    /// VK's current delivery (`audio_streams`): the MP3 on its main server
    /// and a fallback one. VK's site plays these; the older link (row
    /// index 2, `original_url`/`reload_id`) can point at a media proxy that
    /// answers 504 for a track the site plays fine.
    servers: Option<MediaServers>,
}

#[derive(Clone)]
struct MediaServers {
    main: Zeroizing<String>,
    fallback: Option<Zeroizing<String>>,
}

/// Which link of a track to play.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Server {
    /// The first try: `audio_streams`' main server, else the older link.
    Main,
    /// One more try after the first failed: the fallback server, else the
    /// older link.
    Fallback,
}

#[derive(Clone, Copy)]
enum LibraryAction {
    Add,
    Remove,
    RemoveSource,
    Restore,
}

impl LibraryAction {
    fn method(self) -> &'static str {
        match self {
            Self::Add => "audio.add",
            Self::Remove | Self::RemoveSource => "audio.delete",
            Self::Restore => "audio.restore",
        }
    }
}

struct CatalogLookup<'a> {
    canceled: &'a AtomicBool,
    deadline: Instant,
}
impl CatalogLookup<'_> {
    fn check(&self) -> Result<(), WebAudioError> {
        if self.canceled.load(Ordering::Acquire) {
            Err(WebAudioError::Canceled)
        } else if Instant::now() >= self.deadline {
            Err(WebAudioError::Timeout)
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

fn network(error: crate::vk::vk_http::Error) -> WebAudioError {
    if error.is_held() {
        WebAudioError::Temporary
    } else if error.is_timeout() {
        WebAudioError::Timeout
    } else {
        WebAudioError::Network
    }
}

fn token_error_to_web(error: crate::vk::qr_auth::Error) -> WebAudioError {
    match error {
        crate::vk::qr_auth::Error::Api(5 | 1114 | 1116 | 1117 | 3610) => WebAudioError::Expired,
        crate::vk::qr_auth::Error::Api(6 | 9 | 10 | 29) => WebAudioError::Temporary,
        crate::vk::qr_auth::Error::Timeout => WebAudioError::Timeout,
        crate::vk::qr_auth::Error::Network => WebAudioError::Network,
        crate::vk::qr_auth::Error::Http(429 | 500..=599) => WebAudioError::Temporary,
        crate::vk::qr_auth::Error::Http(401) => WebAudioError::Expired,
        crate::vk::qr_auth::Error::Http(code) => WebAudioError::Http(code),
        crate::vk::qr_auth::Error::Canceled => WebAudioError::Canceled,
        _ => WebAudioError::Format,
    }
}

fn body(response: Response) -> Result<Zeroizing<String>, WebAudioError> {
    let status = response.status();
    if status.as_u16() == 401 {
        return Err(WebAudioError::Expired);
    }
    if !status.is_success() {
        return Err(WebAudioError::Http(status.as_u16()));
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
        .map_err(|_| WebAudioError::Network)?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(WebAudioError::TooLarge);
    }
    if windows_1251 {
        let (text, _, errors) = encoding_rs::WINDOWS_1251.decode(&bytes);
        if errors {
            return Err(WebAudioError::Format);
        }
        Ok(Zeroizing::new(text.into_owned()))
    } else {
        let text = std::str::from_utf8(&bytes).map_err(|_| WebAudioError::Format)?;
        Ok(Zeroizing::new(text.to_owned()))
    }
}

fn token_body(response: Response) -> Result<Zeroizing<String>, WebAudioError> {
    body(response).map_err(|error| match error {
        WebAudioError::Expired => WebAudioError::TokenExpired,
        other => other,
    })
}

/// VK lifts its limit by itself once a network stops sending it requests
/// for about five minutes (the check page's own mark lasts that long), and
/// every request in the meantime starts the wait again. So after a check
/// the app leaves VK alone: the first pause is a little longer than VK's,
/// and each check right after a pause doubles the next one.
const HOLD_FIRST: Duration = Duration::from_secs(6 * 60);
const HOLD_LONGEST: Duration = Duration::from_secs(30 * 60);

/// While VK limits the app's requests: until when, and how many checks in
/// a row have led here.
#[derive(Clone, Copy)]
struct Hold {
    until: Instant,
    strikes: u32,
}

#[cfg(not(test))]
static HOLD: Mutex<Option<Hold>> = Mutex::new(None);

#[cfg(not(test))]
fn with_hold<T>(f: impl FnOnce(&mut Option<Hold>) -> T) -> Option<T> {
    HOLD.lock().ok().map(|mut slot| f(&mut slot))
}

// Tests run side by side: each keeps its own pause.
#[cfg(test)]
thread_local! {
    static HOLD: std::cell::Cell<Option<Hold>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn with_hold<T>(f: impl FnOnce(&mut Option<Hold>) -> T) -> Option<T> {
    HOLD.with(|cell| {
        let mut slot = cell.get();
        let result = f(&mut slot);
        cell.set(slot);
        Some(result)
    })
}

fn hold_length(strikes: u32) -> Duration {
    HOLD_FIRST
        .saturating_mul(1 << strikes.saturating_sub(1).min(8))
        .min(HOLD_LONGEST)
}

/// VK sent a request to its check. Requests that were already on their
/// way when the pause began do not make it longer.
fn note_challenge() {
    let now = Instant::now();
    let started = with_hold(|slot| {
        if slot.is_some_and(|hold| hold.until > now) {
            return None;
        }
        let strikes = slot.map_or(1, |hold| hold.strikes.saturating_add(1));
        let length = hold_length(strikes);
        *slot = Some(Hold {
            until: now + length,
            strikes,
        });
        Some(length)
    })
    .flatten();
    if let Some(length) = started {
        crate::diagnostics::event(
            "session",
            &format!(
                "VK anti-bot check; no requests to VK for {} min",
                length.as_secs() / 60
            ),
        );
    }
}

fn clear_challenge() {
    if with_hold(|slot| slot.take().is_some()) == Some(true) {
        crate::diagnostics::event("session", "VK lets the app in again");
    }
}

/// How long the app still leaves VK alone after its anti-bot check.
pub fn vk_hold_left() -> Option<Duration> {
    let now = Instant::now();
    with_hold(|slot| *slot)
        .flatten()
        .map(|hold| hold.until.saturating_duration_since(now))
        .filter(|left| !left.is_zero())
}

#[cfg(any(test, feature = "screenshot"))]
pub fn hold_vk_for(length: Option<Duration>) {
    with_hold(|slot| {
        *slot = length.map(|length| Hold {
            until: Instant::now() + length,
            strikes: 1,
        })
    });
}

impl WebAudioClient {
    /// Creates a client authenticated with a direct VK API token session.
    pub fn new_token(tokens: TokenSession) -> Result<Self, WebAudioError> {
        if !tokens.is_valid() {
            return Err(WebAudioError::NoSession);
        }
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| WebAudioError::Network)?;
        Ok(Self {
            http,
            token_session: Arc::new(RwLock::new(tokens)),
            token_revision: Arc::new(AtomicU64::new(0)),
            token_saved: Arc::new(AtomicU64::new(0)),
            state: Arc::new(Mutex::new(State::default())),
            mix_gate: Arc::new(Mutex::new(())),
            key_gate: Arc::new(Mutex::new(())),
        })
    }

    #[cfg(test)]
    pub(crate) fn synthetic() -> Self {
        Self::new_token(TokenSession {
            access_token: Zeroizing::new("vk1.a.synthetic".into()),
            exchange_token: None,
        })
        .expect("synthetic token client")
    }

    #[cfg(test)]
    pub(crate) fn set_test_access_key(&self, key: (i64, i64), access_key: &str) {
        let mut state = self.state.lock().unwrap();
        state.streams.insert(
            key,
            StreamInfo {
                access_key: Some(Zeroizing::new(access_key.to_owned())),
                ..StreamInfo::default()
            },
        );
    }

    /// The token session when `auth.refreshTokens` renewed it since last asked.
    pub fn take_token_update(&self) -> Option<TokenSession> {
        let revision = self.token_revision.load(Ordering::Acquire);
        if self.token_saved.swap(revision, Ordering::AcqRel) == revision {
            return None;
        }
        self.token_session.read().ok().map(|tokens| tokens.clone())
    }

    fn current_token_session(&self) -> Result<TokenSession, WebAudioError> {
        self.token_session
            .read()
            .map(|tokens| tokens.clone())
            .map_err(|_| WebAudioError::NoSession)
    }

    fn apply_renewed_tokens(&self, renewed: TokenSession) -> Result<MixSession, WebAudioError> {
        let token = renewed.access_token.clone();
        if let Ok(mut guard) = self.token_session.write() {
            *guard = renewed;
        }
        self.token_revision.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut state) = self.state.lock() {
            state.token_needs_refresh = false;
        }
        crate::diagnostics::event("session", "token_renewed");
        Ok(MixSession {
            token,
            expires: now() + 3600,
            api_host: vk_tokens::API_HOST,
            previous_batch: Vec::new(),
            previous_source: MixSource::Personal,
        })
    }

    fn refresh_token_session(&self, owner: i64) -> Result<MixSession, WebAudioError> {
        let current = self.current_token_session()?;
        let Some(exchange) = current.exchange_token.as_deref() else {
            return Err(WebAudioError::Expired);
        };
        let renewed = vk_tokens::refresh_access_token(exchange, owner).map_err(|error| {
            let mapped = token_error_to_web(error);
            if mapped == WebAudioError::Expired
                && let Ok(mut guard) = self.token_session.write()
            {
                // Revoked/invalid exchange token cannot succeed on a recheck.
                guard.exchange_token = None;
            }
            mapped
        })?;
        self.apply_renewed_tokens(renewed)
    }

    fn fetch_token_profile(&self, expected_id: i64) -> Result<Profile, WebAudioError> {
        if expected_id <= 0 {
            return Err(WebAudioError::WrongAccount);
        }
        let current = self.current_token_session()?;
        match vk_tokens::fetch_profile(&current.access_token, expected_id) {
            Ok(profile) => Ok(profile),
            Err(crate::vk::qr_auth::Error::Api(5)) if current.exchange_token.is_some() => {
                let renewed = self.refresh_token_session(expected_id)?;
                vk_tokens::fetch_profile(&renewed.token, expected_id).map_err(token_error_to_web)
            }
            Err(error) => Err(token_error_to_web(error)),
        }
    }

    fn api_method_url(api_host: &str, method: &str, lang: &str) -> String {
        format!("https://{api_host}/method/{method}?v=5.289&lang={lang}")
    }

    fn post_api_method(
        &self,
        session: &MixSession,
        method: &str,
        form: &[(&str, &str)],
    ) -> Result<Response, WebAudioError> {
        let url = Self::api_method_url(session.api_host, method, vk_tokens::api_lang());
        self.http
            .post(url)
            .header(reqwest::header::USER_AGENT, vk_tokens::mobile_user_agent())
            .form(form)
            .send_vk(&format!("api {method}"))
            .map_err(network)
    }

    /// Verify the current viewer, not the owner of a requested playlist.
    pub fn verify_owner(&self, expected_id: i64) -> Result<(), WebAudioError> {
        self.reset_verification()?;
        if expected_id <= 0 {
            return Err(WebAudioError::WrongAccount);
        }
        let profile = self.fetch_token_profile(expected_id)?;
        if profile.id != expected_id {
            return Err(WebAudioError::WrongAccount);
        }
        let tokens = self.current_token_session()?;
        self.accept_profile(profile.id)?;
        if let Ok(mut state) = self.state.lock()
            && state.verified_owner == Some(profile.id)
        {
            state.mix = Some(MixSession {
                token: tokens.access_token,
                expires: now() + 3600,
                api_host: vk_tokens::API_HOST,
                previous_batch: Vec::new(),
                previous_source: MixSource::Personal,
            });
        }
        Ok(())
    }

    /// Recheck the viewer during a library refresh without discarding the
    /// current radio, prefetched audio, or another view's stream credentials.
    pub fn refresh_profile(&self, expected_owner: i64) -> Result<Profile, WebAudioError> {
        self.refresh_profile_request(expected_owner, || self.fetch_token_profile(expected_owner))
    }

    fn refresh_profile_request(
        &self,
        expected_owner: i64,
        fetch: impl FnOnce() -> Result<Profile, WebAudioError>,
    ) -> Result<Profile, WebAudioError> {
        let invalidate = |state: &mut State| {
            state.verified_owner = None;
            state.generation = state.generation.wrapping_add(1);
            state.streams.clear();
            state.mix = None;
        };
        let (generation, previous_owner) = {
            let mut state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
            if expected_owner <= 0
                || state
                    .verified_owner
                    .is_some_and(|owner| owner != expected_owner)
            {
                invalidate(&mut state);
                return Err(WebAudioError::WrongAccount);
            }
            (state.generation, state.verified_owner)
        };
        let response = fetch();
        let mut state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
        if state.generation != generation || state.verified_owner != previous_owner {
            return Err(WebAudioError::Unverified);
        }
        match response {
            Ok(profile) if profile.id == expected_owner => {
                if previous_owner.is_none() {
                    // Only an initial verification starts a new generation.
                    invalidate(&mut state);
                    state.verified_owner = Some(expected_owner);
                }
                Ok(profile)
            }
            Ok(_) => {
                invalidate(&mut state);
                Err(WebAudioError::WrongAccount)
            }
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount
                | WebAudioError::Unverified),
            ) => {
                invalidate(&mut state);
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    /// Before the app signs out on `Expired`, ask the website's own viewer page
    /// whether the session really ended. A redirect or relogin code from one
    /// music request is also how VK reports anti-bot checks and transient
    /// failures. Call it on a worker thread: it may perform one HTTP request.
    pub fn confirm_expired(&self, owner: i64, error: WebAudioError) -> WebAudioError {
        if error != WebAudioError::Expired {
            return error;
        }
        self.confirm_expired_request(owner, || self.fetch_token_profile(owner))
    }

    fn confirm_expired_request(
        &self,
        owner: i64,
        fetch: impl FnOnce() -> Result<Profile, WebAudioError>,
    ) -> WebAudioError {
        let result = fetch();
        let outcome = match &result {
            Ok(profile) if profile.id == owner && owner > 0 => {
                // A failed viewer refresh may have invalidated verification;
                // restore it only when nothing else verified meanwhile.
                let restored = self.state.lock().is_ok_and(|mut state| {
                    if state.verified_owner.is_none() {
                        state.verified_owner = Some(owner);
                        state.generation = state.generation.wrapping_add(1);
                        state.streams.clear();
                        state.mix = None;
                    }
                    state.verified_owner == Some(owner)
                });
                if restored {
                    WebAudioError::Temporary
                } else {
                    WebAudioError::WrongAccount
                }
            }
            Ok(_) => WebAudioError::WrongAccount,
            Err(error @ (WebAudioError::Expired | WebAudioError::NoSession)) => error.clone(),
            // Network failures, anti-bot checks or an unreadable page do not
            // prove a sign-out; keep the session and report the failure.
            Err(WebAudioError::Unverified | WebAudioError::Format) => WebAudioError::Temporary,
            Err(other) => other.clone(),
        };
        crate::diagnostics::event("session", &format!("expired_recheck result={outcome:?}"));
        outcome
    }

    fn reset_verification(&self) -> Result<(), WebAudioError> {
        let mut state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
        state.verified_owner = None;
        state.generation = state.generation.wrapping_add(1);
        state.streams.clear();
        state.mix = None;
        Ok(())
    }

    fn accept_profile(&self, id: i64) -> Result<(), WebAudioError> {
        if id <= 0 {
            return Err(WebAudioError::Expired);
        }
        let mut state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
        state.verified_owner = Some(id);
        state.generation = state.generation.wrapping_add(1);
        state.streams.clear();
        state.mix = None;
        Ok(())
    }

    /// Read one library page (the initial library normally contains 100).
    pub fn page(&self, owner_id: i64, offset: usize) -> Result<AudioPage, WebAudioError> {
        self.page_via_api(owner_id, offset, LOGICAL_PAGE_SIZE)
    }

    fn page_via_api(
        &self,
        owner_id: i64,
        offset: usize,
        limit: usize,
    ) -> Result<AudioPage, WebAudioError> {
        let canceled = AtomicBool::new(false);
        let generation = self.home_owner(owner_id, &canceled)?;
        let value = self.detail_request(
            owner_id,
            generation,
            "audio.get",
            vec![
                ("owner_id", owner_id.to_string()),
                ("offset", offset.to_string()),
                ("count", limit.to_string()),
            ],
            &canceled,
        )?;
        let (page, streams) = parse_audio_get_page(&value, offset)?;
        self.commit_home_streams(owner_id, generation, streams, &canceled)?;
        if offset == 0
            && !cfg!(test)
            && let Some(total) = page.count
        {
            let _ = crate::storage::library_cache::save_total(owner_id, total);
        }
        Ok(page)
    }

    /// Return one logical page of up to `LOGICAL_PAGE_SIZE` tracks.
    pub fn page_batch(
        &self,
        owner_id: i64,
        offset: usize,
        limit: usize,
    ) -> Result<AudioPage, WebAudioError> {
        if !(1..=LOGICAL_PAGE_SIZE).contains(&limit) {
            return Err(WebAudioError::Pagination);
        }
        self.page_via_api(owner_id, offset, limit)
    }

    /// Up to 100 library tracks just before `before` (the library's end when
    /// `None`), with where they start. Reversed lists read the library from
    /// its end this way, independent of the website continuation.
    pub fn library_tail(
        &self,
        owner_id: i64,
        before: Option<usize>,
        canceled: &AtomicBool,
    ) -> Result<(usize, Vec<Track>), WebAudioError> {
        let end = match before {
            Some(end) => end,
            None => self.library_count(owner_id, canceled)?,
        };
        let start = end.saturating_sub(100);
        if start == end {
            return Ok((start, Vec::new()));
        }
        let generation = self.home_owner(owner_id, canceled)?;
        let value = self.detail_request(
            owner_id,
            generation,
            "audio.get",
            vec![
                ("owner_id", owner_id.to_string()),
                ("offset", start.to_string()),
                ("count", (end - start).to_string()),
            ],
            canceled,
        )?;
        let rows = value
            .get("items")
            .and_then(Value::as_array)
            .ok_or(WebAudioError::Format)?;
        let (mut tracks, streams) = home_tracks(rows)?;
        self.commit_home_streams(owner_id, generation, streams, canceled)?;
        for track in &mut tracks {
            track.url = None;
        }
        Ok((start, tracks))
    }

    /// Read the account's catalog total without downloading its track list or
    /// consuming the UI's opaque website continuation.
    pub fn library_count(
        &self,
        owner_id: i64,
        canceled: &AtomicBool,
    ) -> Result<usize, WebAudioError> {
        self.library_count_request(owner_id, canceled, |generation, params| {
            self.detail_request(owner_id, generation, "audio.get", params, canceled)
        })
    }

    fn library_count_request(
        &self,
        owner_id: i64,
        canceled: &AtomicBool,
        request: impl FnOnce(u64, Vec<(&'static str, String)>) -> Result<Value, WebAudioError>,
    ) -> Result<usize, WebAudioError> {
        let generation = self.home_owner(owner_id, canceled)?;
        let response = request(
            generation,
            vec![
                ("owner_id", owner_id.to_string()),
                ("count", "1".into()),
                ("offset", "0".into()),
            ],
        )?;
        let count = response
            .get("count")
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or(WebAudioError::Format)?;
        self.commit_home_streams(owner_id, generation, HashMap::new(), canceled)?;
        Ok(count)
    }

    /// Fetch Home collections from `catalog.getAudio`, prepending VK's
    /// personal «Для вас» playlist (`playlist_id=-21`) when modern Android
    /// `recomms_slider` omits it.
    pub fn home(
        &self,
        expected_owner: i64,
        canceled: &AtomicBool,
    ) -> Result<Vec<HomeCollection>, WebAudioError> {
        const FOR_YOU_PLAYLIST_ID: i64 = -21;
        let generation = self.home_owner(expected_owner, canceled)?;
        let value = self.detail_request(
            expected_owner,
            generation,
            "catalog.getAudio",
            vec![("need_blocks", "1".into())],
            canceled,
        )?;
        let mut parsed = home_catalog::parse_home_collections(&value)?;
        let has_for_you = parsed
            .collections
            .iter()
            .any(|item| item.owner_id == expected_owner && item.playlist_id == FOR_YOU_PLAYLIST_ID);
        if !has_for_you
            && !canceled.load(Ordering::Acquire)
            && let Ok(playlist) = self.detail_request(
                expected_owner,
                generation,
                "audio.getPlaylistById",
                vec![
                    ("owner_id", expected_owner.to_string()),
                    ("playlist_id", FOR_YOU_PLAYLIST_ID.to_string()),
                ],
                canceled,
            )
            && let Some(collection) = home_catalog::parse_home_collection(&playlist)
            && collection.owner_id == expected_owner
            && collection.playlist_id == FOR_YOU_PLAYLIST_ID
        {
            parsed.collections.insert(0, collection);
        }
        self.commit_home_streams(expected_owner, generation, parsed.streams, canceled)?;
        Ok(parsed.collections)
    }

    /// VK's real continuous personalized stream. Its current browser client
    /// repeats getStreamMixAudios(mix_id="vk_mix") without a remote cursor;
    /// each call appends the server's next batch. This has no library fallback.
    /// Sources: current VK web chunks c7995f35.54855bb3.js (fetchNext),
    /// common.1151d726.js (AudioApi/API_VERSION), and core_spa_vk.c13d3121.js
    /// (webToken and the official web_token transport).
    pub fn vk_mix(
        &self,
        expected_owner: i64,
        canceled: &AtomicBool,
    ) -> Result<MixPage, WebAudioError> {
        self.stream_mix_request(
            expected_owner,
            MixSource::Personal,
            canceled,
            |session, params| self.request_stream_mix(session, params),
        )
    }

    /// VK Mix with the choices from its settings dialog. VK's web player sends
    /// them as `options` with every batch of the same tuned stream.
    pub fn vk_mix_tuned(
        &self,
        expected_owner: i64,
        tuning: &MixTuning,
        canceled: &AtomicBool,
    ) -> Result<MixPage, WebAudioError> {
        let options = tuning.options();
        self.stream_mix_request(
            expected_owner,
            MixSource::Tuned(tuning.id),
            canceled,
            |session, _| {
                self.request_stream_mix(
                    session,
                    vec![
                        ("mix_id", tuning.mix_id.clone()),
                        ("options", options.clone()),
                    ],
                )
            },
        )
    }

    /// The categories and options of VK Mix's settings dialog. VK's web
    /// player asks `audio.getStreamMixSettings` with its catalog mix id; the
    /// tunable VK Mix is `common` (Home's genre mixes tune the same stream),
    /// with `vk_mix` as the fallback.
    pub fn vk_mix_settings(
        &self,
        expected_owner: i64,
        canceled: &AtomicBool,
    ) -> Result<MixSettings, WebAudioError> {
        let mut last = MixSettings::default();
        for mix_id in ["common", "vk_mix"] {
            let settings = self.stream_mix_settings(expected_owner, mix_id, canceled)?;
            crate::diagnostics::event(
                "vk-mix",
                &format!(
                    "settings mix_id={mix_id} categories={}",
                    settings.categories.len()
                ),
            );
            if !settings.categories.is_empty() {
                return Ok(settings);
            }
            last = settings;
        }
        Ok(last)
    }

    fn stream_mix_settings(
        &self,
        expected_owner: i64,
        mix_id: &str,
        canceled: &AtomicBool,
    ) -> Result<MixSettings, WebAudioError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let cached = {
            let state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
            if state.verified_owner != Some(expected_owner) || state.generation != generation {
                return Err(WebAudioError::Unverified);
            }
            state
                .mix
                .as_ref()
                .filter(|mix| mix.expires > now() + 60)
                .cloned()
        };
        let session = match cached {
            Some(session) => session,
            None => self.fetch_mix_session(expected_owner, canceled)?,
        };
        if canceled.load(Ordering::Acquire) {
            return Err(WebAudioError::Canceled);
        }
        let response = self.post_api_method(
            &session,
            "audio.getStreamMixSettings",
            &[("mix_id", mix_id), ("access_token", session.token.as_str())],
        )?;
        if response.status().is_redirection() {
            self.forget_mix_session(expected_owner, generation, &session);
            return Err(WebAudioError::TokenExpired);
        }
        let text = token_body(response)?;
        let mut settings = parse_mix_settings(&text).inspect_err(|error| {
            if *error == WebAudioError::TokenExpired {
                self.forget_mix_session(expected_owner, generation, &session);
            }
        })?;
        settings.mix_id = mix_id.to_owned();
        Ok(settings)
    }

    /// Current first-party Track mix identity sends its source type separately
    /// from OwnedIdentity.rawId: mix_id=track_mix, entity_id=owner_id_audio_id.
    pub fn track_mix(
        &self,
        expected_owner: i64,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<MixPage, WebAudioError> {
        if source.0 == 0 || source.0.checked_abs().is_none() || source.1 <= 0 {
            return Err(WebAudioError::Format);
        }
        self.stream_mix_request(
            expected_owner,
            MixSource::Track(source),
            canceled,
            |session, params| self.request_stream_mix(session, params),
        )
    }

    /// VK's native continuous playlist radio. The first-party playlist source
    /// uses its displayed data identity, not an access key or an audio ID:
    /// mix_id=playlist_mix, entity_id=owner_id_playlist_id.
    pub fn playlist_mix(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<MixPage, WebAudioError> {
        if playlist.owner_id == 0 || playlist.owner_id.checked_abs().is_none() || playlist.id <= 0 {
            return Err(WebAudioError::Format);
        }
        self.stream_mix_request(
            expected_owner,
            MixSource::Playlist((playlist.owner_id, playlist.id)),
            canceled,
            |session, params| self.request_stream_mix(session, params),
        )
    }

    /// Genre, mood and artist mixes advertised by VK's catalog Home. `session`
    /// is the first-party player's random mix id, reused for every batch.
    pub fn catalog_mix(
        &self,
        expected_owner: i64,
        mix: &CatalogMix,
        session: u64,
        canceled: &AtomicBool,
    ) -> Result<MixPage, WebAudioError> {
        self.stream_mix_request(
            expected_owner,
            MixSource::Catalog(session),
            canceled,
            |token, _| self.request_stream_mix(token, mix.params(session)),
        )
    }

    /// VK's catalog Home (`catalog.getAudio`), read for genres, moods, friends
    /// and artist mixes. Preview tracks become playable like Home rows.
    pub fn home_catalog(
        &self,
        expected_owner: i64,
        canceled: &AtomicBool,
    ) -> Result<HomeCatalog, WebAudioError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let value = self.detail_request(
            expected_owner,
            generation,
            "catalog.getAudio",
            vec![("need_blocks", "1".into())],
            canceled,
        )?;
        let (catalog, streams) = home_catalog::parse_home_catalog(&value)?;
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        Ok(catalog)
    }

    fn request_stream_mix(
        &self,
        session: &MixSession,
        params: Vec<(&'static str, String)>,
    ) -> Result<Zeroizing<String>, WebAudioError> {
        let mut form: Vec<_> = params
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        form.push(("access_token", session.token.as_str()));
        let response = self.post_api_method(session, "audio.getStreamMixAudios", &form)?;
        if response.status().is_redirection() {
            return Err(WebAudioError::TokenExpired);
        }
        token_body(response)
    }

    fn stream_mix_request(
        &self,
        expected_owner: i64,
        source: MixSource,
        canceled: &AtomicBool,
        request: impl Fn(
            &MixSession,
            Vec<(&'static str, String)>,
        ) -> Result<Zeroizing<String>, WebAudioError>,
    ) -> Result<MixPage, WebAudioError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        let _mix = loop {
            if canceled.load(Ordering::Acquire) {
                return Err(WebAudioError::Canceled);
            }
            match self.mix_gate.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::Poisoned(_)) => return Err(WebAudioError::Pagination),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => return Err(WebAudioError::Timeout),
            }
        };
        let cached = {
            let state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
            if state.verified_owner != Some(expected_owner) || state.generation != generation {
                return Err(WebAudioError::Unverified);
            }
            state
                .mix
                .as_ref()
                .filter(|mix| mix.expires > now() + 60)
                .cloned()
        };
        let mut session = match cached {
            Some(session) => session,
            None => self.fetch_mix_session(expected_owner, canceled)?,
        };
        if canceled.load(Ordering::Acquire) {
            return Err(WebAudioError::Canceled);
        }
        if session.previous_source != source {
            session.previous_batch.clear();
        }
        // VK now and then answers a continuation with the batch it just sent;
        // its own player simply asks again, so one more request follows.
        let mut asked = 0;
        let (mut tracks, streams, keys) = loop {
            asked += 1;
            let text = request(&session, source.params()).inspect_err(|error| {
                if *error == WebAudioError::TokenExpired {
                    self.forget_mix_session(expected_owner, generation, &session);
                }
            })?;
            if canceled.load(Ordering::Acquire) {
                return Err(WebAudioError::Canceled);
            }
            let (tracks, streams) = parse_mix_page(&text).inspect_err(|error| {
                if *error == WebAudioError::TokenExpired {
                    self.forget_mix_session(expected_owner, generation, &session);
                }
            })?;
            let keys: Vec<_> = tracks.iter().map(Track::key).collect();
            if keys.is_empty() || keys != session.previous_batch {
                break (tracks, streams, keys);
            }
            crate::diagnostics::event("mix", &format!("repeated batch attempt={asked}"));
            if asked >= MIX_ASKS {
                return Err(WebAudioError::Pagination);
            }
            thread::sleep(MIX_REPEAT_PAUSE);
            if canceled.load(Ordering::Acquire) {
                return Err(WebAudioError::Canceled);
            }
        };
        // Only reload credentials and media URLs in `state.streams` are used for
        // playback. Public queue rows do not carry a short-lived media URL.
        for track in &mut tracks {
            track.url = None;
        }
        session.previous_batch = keys;
        session.previous_source = source;
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        let mut state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
        if canceled.load(Ordering::Acquire) {
            return Err(WebAudioError::Canceled);
        }
        if state.verified_owner != Some(expected_owner) || state.generation != generation {
            return Err(WebAudioError::Unverified);
        }
        state.mix = Some(session);
        Ok(MixPage {
            has_more: !tracks.is_empty(),
            tracks,
        })
    }

    /// Suggestions from VK's explicit popular-search block, never local history.
    pub fn search_popular(
        &self,
        owner: i64,
        canceled: &AtomicBool,
    ) -> Result<Vec<String>, WebAudioError> {
        let generation = self.home_owner(owner, canceled)?;
        let response = self.detail_request(
            owner,
            generation,
            "catalog.getAudioSearch",
            vec![("query", String::new()), ("need_blocks", "1".into())],
            canceled,
        )?;
        parse_popular_queries(&response)
    }

    pub fn search_hints(
        &self,
        owner: i64,
        query: &str,
        canceled: &AtomicBool,
    ) -> Result<Vec<String>, WebAudioError> {
        let generation = self.home_owner(owner, canceled)?;
        let query = search_query(query)?;
        // The current native method rejects count=100; its website limit is 10.
        let response = self.detail_request(
            owner,
            generation,
            "audio.getSearchSuggestions",
            vec![("query", query.into()), ("count", "10".into())],
            canceled,
        )?;
        parse_query_hints(&response)
    }

    pub fn search(
        &self,
        owner: i64,
        query: &str,
        offset: usize,
        canceled: &AtomicBool,
    ) -> Result<SearchResults, WebAudioError> {
        self.search_with_preview(owner, query, offset, canceled, &|_| {})
    }

    /// The same search, handing the found tracks and artists to `preview`
    /// as soon as both are back, before albums and playlists are asked for.
    pub fn search_with_preview(
        &self,
        owner: i64,
        query: &str,
        offset: usize,
        canceled: &AtomicBool,
        preview: &(dyn Fn(SearchResults) + Sync),
    ) -> Result<SearchResults, WebAudioError> {
        self.search_request(
            owner,
            query,
            offset,
            canceled,
            preview,
            |generation, method, params| {
                self.detail_request(owner, generation, method, params, canceled)
            },
        )
    }

    fn search_request(
        &self,
        owner: i64,
        query: &str,
        offset: usize,
        canceled: &AtomicBool,
        preview: &(dyn Fn(SearchResults) + Sync),
        request: impl Fn(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, WebAudioError>
        + Sync,
    ) -> Result<SearchResults, WebAudioError> {
        let generation = self.home_owner(owner, canceled)?;
        let query = search_query(query)?;
        if offset >= MAX_QUEUED_TRACKS {
            return Err(WebAudioError::TooLarge);
        }
        let section = |method: &'static str, count: &str, offset: usize| {
            request(
                generation,
                method,
                vec![
                    ("q", query.into()),
                    ("count", count.into()),
                    ("offset", offset.to_string()),
                ],
            )
        };
        if offset > 0 {
            let (page, streams) =
                parse_search_tracks(&section("audio.search", "100", offset)?, offset)?;
            self.commit_home_streams(owner, generation, streams, canceled)?;
            return Ok(page);
        }
        let join = |handle: thread::ScopedJoinHandle<'_, Result<Value, WebAudioError>>| {
            handle.join().unwrap_or(Err(WebAudioError::Network))
        };
        // Tracks and artists go out first, together; albums and playlists
        // follow once they are back. VK takes three requests a second
        // (`vk_pace`), so the later two would wait for their turn anyway,
        // and the first results (the popup under the search field shows
        // them while albums and playlists load) are not held up by them.
        let (tracks, artists) = thread::scope(|scope| {
            let artists = scope.spawn(|| section("audio.searchArtists", "12", 0));
            let tracks = section("audio.search", "100", 0);
            (tracks, join(artists))
        });
        let (mut page, streams) = parse_search_tracks(&tracks?, 0)?;
        // Artists, albums and playlists only add to the found tracks: one of
        // them failing or carrying an unexpected row must not hide the rest.
        if let Some(artists) = search_section(artists, parse_search_artists)? {
            (page.artists, page.artist_images) = artists;
        }
        // The tracks are playable from the preview already.
        self.commit_home_streams(owner, generation, streams, canceled)?;
        preview(page.clone());
        if canceled.load(Ordering::Acquire) {
            return Err(WebAudioError::Canceled);
        }
        let (albums, playlists) = thread::scope(|scope| {
            let albums = scope.spawn(|| section("audio.searchAlbums", "12", 0));
            let playlists = section("audio.searchPlaylists", "20", 0);
            (join(albums), playlists)
        });
        if let Some((albums, kinds)) = search_section(albums, parse_search_albums)? {
            page.albums = albums;
            page.album_kinds = kinds;
        }
        if let Some(playlists) = search_section(playlists, parse_search_playlists)? {
            page.playlists = playlists;
        }
        // Still the same account and session as when the search began.
        self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
        Ok(page)
    }

    /// The next page of a search tab, the way VK's search page shows more
    /// after "Show all": the search's own catalog names the tab's section
    /// (asked once per search, then kept in `sections`), and the section
    /// pages on by its cursor.
    pub fn search_more(
        &self,
        owner: i64,
        query: &str,
        kind: SearchKind,
        sections: Option<SearchSections>,
        cursor: Option<&str>,
        canceled: &AtomicBool,
    ) -> Result<SearchMore, WebAudioError> {
        self.search_more_request(
            owner,
            query,
            kind,
            sections,
            cursor,
            canceled,
            |generation, method, params| {
                self.detail_request(owner, generation, method, params, canceled)
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn search_more_request(
        &self,
        owner: i64,
        query: &str,
        kind: SearchKind,
        sections: Option<SearchSections>,
        cursor: Option<&str>,
        canceled: &AtomicBool,
        request: impl Fn(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, WebAudioError>,
    ) -> Result<SearchMore, WebAudioError> {
        let generation = self.home_owner(owner, canceled)?;
        let query = search_query(query)?;
        let sections = match sections {
            Some(sections) => sections,
            None => parse_search_sections(&request(
                generation,
                "catalog.getAudioSearch",
                vec![("query", query.into()), ("need_blocks", "1".into())],
            )?),
        };
        let Some(section) = sections.get(kind).map(str::to_owned) else {
            crate::diagnostics::event("search", &format!("no_show_all kind={kind:?}"));
            return Ok(SearchMore {
                sections,
                ..SearchMore::default()
            });
        };
        let mut params = vec![
            ("section_id", section),
            ("need_blocks", "1".into()),
            ("extended", "1".into()),
        ];
        if let Some(cursor) = cursor {
            params.push(("start_from", cursor.into()));
        }
        let mut page =
            parse_search_section(&request(generation, "catalog.getSection", params)?, kind)?;
        page.sections = sections;
        // Still the same account and session as when the search began.
        self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
        Ok(page)
    }

    /// Resolve canonical artist/album references for an older cached track.
    /// The returned row never exposes its temporary playback URL to the UI.
    pub fn track_metadata(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<Track, WebAudioError> {
        self.tracks_metadata(expected_owner, &[key], canceled)?
            .pop()
            .ok_or(WebAudioError::Format)
    }

    /// Show the playing track on the account's page ("broadcast to status"),
    /// or clear it with `None`. Only sent while the user has it enabled.
    pub fn set_broadcast(
        &self,
        expected_owner: i64,
        key: Option<(i64, i64)>,
        canceled: &AtomicBool,
    ) -> Result<(), WebAudioError> {
        let mut params = Vec::new();
        if let Some(key) = key {
            if key.0 == 0 || key.1 <= 0 {
                return Err(WebAudioError::Format);
            }
            params.push(("audio", format!("{}_{}", key.0, key.1)));
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        self.detail_request(
            expected_owner,
            generation,
            "audio.setBroadcast",
            params,
            canceled,
        )?;
        Ok(())
    }

    /// Lyrics use the exact audio identity and the existing verified web session.
    pub fn track_lyrics(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<Value, WebAudioError> {
        if key.0 == 0 || key.0.checked_abs().is_none() || key.1 <= 0 {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        self.detail_request(
            expected_owner,
            generation,
            "audio.getLyrics",
            vec![("audio_id", format!("{}_{}", key.0, key.1))],
            canceled,
        )
    }

    /// Bounded metadata hydration for older cache rows. It preserves requested
    /// identities/order and never advances the library's delivery cursor.
    pub fn tracks_metadata(
        &self,
        expected_owner: i64,
        keys: &[(i64, i64)],
        canceled: &AtomicBool,
    ) -> Result<Vec<Track>, WebAudioError> {
        self.tracks_metadata_request(
            expected_owner,
            keys,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    /// A track opened by its link. VK gives a track of a closed profile
    /// only with the hash the link carries (as its site does), so the hash
    /// is kept as the track's access key: it then goes with the metadata
    /// request and with every later request for the track's audio.
    pub fn linked_track(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        access_key: Option<&str>,
        canceled: &AtomicBool,
    ) -> Result<Track, WebAudioError> {
        self.linked_track_request(
            expected_owner,
            key,
            access_key,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn linked_track_request(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        access_key: Option<&str>,
        canceled: &AtomicBool,
        request: impl FnOnce(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<Track, WebAudioError> {
        if let Some(access_key) = access_key {
            if access_key.is_empty()
                || access_key.len() > 64
                || !access_key.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                return Err(WebAudioError::Format);
            }
            let generation = self.home_owner(expected_owner, canceled)?;
            let info = StreamInfo {
                access_key: Some(Zeroizing::new(access_key.to_owned())),
                ..StreamInfo::default()
            };
            self.commit_home_streams(
                expected_owner,
                generation,
                HashMap::from([(key, info)]),
                canceled,
            )?;
        }
        self.tracks_metadata_request(expected_owner, &[key], canceled, request)?
            .into_iter()
            .next()
            .ok_or(WebAudioError::NoStream)
    }

    fn tracks_metadata_request(
        &self,
        expected_owner: i64,
        keys: &[(i64, i64)],
        canceled: &AtomicBool,
        request: impl FnOnce(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<Vec<Track>, WebAudioError> {
        if keys.is_empty() || keys.len() > 100 || keys.iter().any(|key| key.0 == 0 || key.1 <= 0) {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        // With each row's access key: without it VK withholds many tracks
        // the account can still see, such as ones from others' playlists.
        let mut audios = Vec::with_capacity(keys.len());
        for key in keys {
            audios.push(
                match self.playlist_audio_id(expected_owner, generation, *key, canceled) {
                    Err(WebAudioError::Format) => format!("{}_{}", key.0, key.1),
                    other => other?,
                },
            );
        }
        let value = request(
            generation,
            "audio.getById",
            vec![("audios", audios.join(","))],
        )?;
        let list = value.as_array().ok_or(WebAudioError::Format)?;
        let requested: HashSet<_> = keys.iter().copied().collect();
        let rows: Vec<_> = list
            .iter()
            .filter(|row| {
                row.get("owner_id")
                    .and_then(number)
                    .zip(row.get("id").and_then(number))
                    .is_some_and(|key| requested.contains(&key))
            })
            .cloned()
            .collect();
        let (tracks, streams) = home_tracks(&rows)?;
        let mut pool: HashMap<_, _> = tracks
            .into_iter()
            .map(|mut track| {
                track.url = None;
                (track.key(), track)
            })
            .collect();
        let tracks = keys.iter().filter_map(|key| pool.remove(key)).collect();
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        Ok(tracks)
    }

    /// Confirm the exact public link identity without resolving an audio URL.
    /// Only a successful empty response establishes absence; errors stay unknown.
    pub fn verify_track_page(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<bool, WebAudioError> {
        self.verify_track_page_request(
            expected_owner,
            key,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn verify_track_page_request(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        canceled: &AtomicBool,
        request: impl FnOnce(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<bool, WebAudioError> {
        if key.0 == 0 || key.1 <= 0 {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let value = request(
            generation,
            "audio.getById",
            vec![("audios", format!("{}_{}", key.0, key.1))],
        )?;
        // This validates account/generation/cancellation without adding streams.
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let rows = value.as_array().ok_or(WebAudioError::Format)?;
        if rows.is_empty() {
            return Ok(false);
        }
        if rows.len() != 1 || parse_track(&rows[0])?.key() != key {
            return Err(WebAudioError::Format);
        }
        Ok(true)
    }

    /// Read only the album's metadata, without private access keys, track pages
    /// or creator lookups. A matching response confirms this link's identity.
    pub fn verify_album_page(
        &self,
        expected_owner: i64,
        album_owner: i64,
        album_id: i64,
        canceled: &AtomicBool,
    ) -> Result<bool, WebAudioError> {
        self.verify_album_page_request(
            expected_owner,
            album_owner,
            album_id,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn verify_album_page_request(
        &self,
        expected_owner: i64,
        album_owner: i64,
        album_id: i64,
        canceled: &AtomicBool,
        request: impl FnOnce(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<bool, WebAudioError> {
        if album_owner == 0 || album_id <= 0 {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let value = request(
            generation,
            "audio.getPlaylistById",
            vec![
                ("owner_id", album_owner.to_string()),
                ("playlist_id", album_id.to_string()),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let source = value.get("playlist").unwrap_or(&value);
        if source.is_null()
            || source.as_object().is_some_and(|value| value.is_empty())
            || source.as_array().is_some_and(|value| value.is_empty())
        {
            return Ok(false);
        }
        let album = AlbumRef::from_value(source).ok_or(WebAudioError::Format)?;
        if (album.owner_id, album.id) != (album_owner, album_id) {
            return Err(WebAudioError::Format);
        }
        Ok(true)
    }

    /// Add a source audio to My Music. VK may allocate a different ID for the
    /// owned copy; callers must retain this exact source-to-owned association.
    pub fn add_to_library(
        &self,
        expected_owner: i64,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<(i64, i64), WebAudioError> {
        let response = self.library_action_request(
            expected_owner,
            source,
            LibraryAction::Add,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )?;
        parse_library_add(&response, expected_owner)
    }

    /// Create an empty playlist in the verified account. The native service
    /// takes title/description/audio_ids and has no verified privacy switch.
    /// This mutation is sent once; an ambiguous network result is not retried.
    pub fn create_playlist(
        &self,
        expected_owner: i64,
        title: &str,
        canceled: &AtomicBool,
    ) -> Result<UserPlaylist, WebAudioError> {
        self.create_playlist_request(
            expected_owner,
            title,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn create_playlist_request(
        &self,
        expected_owner: i64,
        title: &str,
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<UserPlaylist, WebAudioError> {
        let title = title.trim();
        if title.is_empty()
            || title.chars().count() > PLAYLIST_TITLE_MAX_CHARS
            || title.chars().any(char::is_control)
        {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        // Match first-party audio/playlists.createFx. New playlists are empty;
        // neither the current queue nor library is implicitly copied into one.
        let response = request(
            generation,
            "audio.createPlaylist",
            vec![
                ("owner_id", expected_owner.to_string()),
                ("title", title.into()),
                ("description", String::new()),
                ("audio_ids", String::new()),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let returned_owner = response.get("owner_id").and_then(number);
        if returned_owner.is_some_and(|owner| owner != expected_owner) {
            return Err(WebAudioError::WrongAccount);
        }
        if returned_owner != Some(expected_owner)
            || response.get("id").and_then(number).is_none_or(|id| id <= 0)
        {
            return Err(WebAudioError::Format);
        }
        // Parse the direct native response without inventing edit permission.
        // A subsequent sidebar refresh supplies it if creation omitted it.
        let mut parsed = parse_user_playlists(&serde_json::json!({"items": [response]}))?;
        parsed.items.pop().ok_or(WebAudioError::Format)
    }

    /// Append one audio using VK's own playlist-owning API. The returned ID
    /// belongs to the target playlist owner and can differ from the source.
    /// Permissions are read afresh before this non-retried mutation.
    pub fn add_to_playlist(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<(i64, i64), WebAudioError> {
        self.add_to_playlist_request(
            expected_owner,
            playlist,
            source,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn add_to_playlist_request(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        source: (i64, i64),
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<(i64, i64), WebAudioError> {
        if playlist.owner_id == 0
            || playlist.owner_id.checked_abs().is_none()
            || playlist.id <= 0
            || source.0 == 0
            || source.0.checked_abs().is_none()
            || source.1 <= 0
        {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        self.confirm_editable_playlist(
            expected_owner,
            generation,
            playlist,
            canceled,
            &mut request,
        )?;
        let access_raw_id = self.playlist_audio_id(expected_owner, generation, source, canceled)?;
        // Match MusicPlaylistAudiosOwningService.add exactly: source access ID
        // goes in audio_ids, not a separate access_key or an audio.add call.
        let response = request(
            generation,
            "audio.addToPlaylist",
            vec![
                ("owner_id", playlist.owner_id.to_string()),
                ("playlist_id", playlist.id.to_string()),
                ("audio_ids", access_raw_id),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let (owned, track_code) = parse_playlist_add(&response, playlist.owner_id)?;
        if let Some(track_code) = track_code {
            let mut info = self
                .state
                .lock()
                .map_err(|_| WebAudioError::Unverified)?
                .streams
                .get(&owned)
                .cloned()
                .unwrap_or_default();
            info.track_code = Some(track_code);
            self.commit_home_streams(
                expected_owner,
                generation,
                HashMap::from([(owned, info)]),
                canceled,
            )?;
        }
        Ok(owned)
    }

    /// Reads the playlist afresh: tracks change only where VK allows it now.
    fn confirm_editable_playlist(
        &self,
        expected_owner: i64,
        generation: u64,
        playlist: &AlbumRef,
        canceled: &AtomicBool,
        request: &mut impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<(), WebAudioError> {
        let mut identity = vec![
            ("owner_id", playlist.owner_id.to_string()),
            ("playlist_id", playlist.id.to_string()),
        ];
        if let Some(access_key) = &playlist.access_key {
            identity.push(("access_key", access_key.clone()));
        }
        let metadata = request(generation, "audio.getPlaylistById", identity)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let fresh = metadata.get("playlist").unwrap_or(&metadata);
        let returned = AlbumRef::from_value(fresh).ok_or(WebAudioError::Format)?;
        if returned.owner_id != playlist.owner_id || returned.id != playlist.id {
            return Err(WebAudioError::Format);
        }
        if !playlist_can_add_tracks(fresh) {
            return Err(WebAudioError::Rejected);
        }
        Ok(())
    }

    /// The native audio_ids value: raw ID plus the stream's access key.
    fn playlist_audio_id(
        &self,
        expected_owner: i64,
        generation: u64,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<String, WebAudioError> {
        let state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
        if canceled.load(Ordering::Acquire) {
            return Err(WebAudioError::Canceled);
        }
        if state.verified_owner != Some(expected_owner) || state.generation != generation {
            return Err(WebAudioError::Unverified);
        }
        let raw_id = format!("{}_{}", source.0, source.1);
        if let Some(key) = state
            .streams
            .get(&source)
            .and_then(|info| info.access_key.as_ref())
            .filter(|key| !key.is_empty())
        {
            // audio_ids is a comma-separated native API field. An opaque
            // access key must never introduce another audio identity.
            if key.len() > 16_384
                || key.chars().any(|character| {
                    character == ',' || character.is_whitespace() || character.is_control()
                })
            {
                return Err(WebAudioError::Format);
            }
            Ok(format!("{raw_id}_{}", key.as_str()))
        } else {
            Ok(raw_id)
        }
    }

    /// Remove one audio from an editable playlist, as VK's own playlist
    /// owning service does with the row's access ID.
    pub fn remove_from_playlist(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        audio: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<(), WebAudioError> {
        self.remove_from_playlist_request(
            expected_owner,
            playlist,
            audio,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn remove_from_playlist_request(
        &self,
        expected_owner: i64,
        playlist: &AlbumRef,
        audio: (i64, i64),
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<(), WebAudioError> {
        if playlist.owner_id == 0
            || playlist.owner_id.checked_abs().is_none()
            || playlist.id <= 0
            || audio.0 == 0
            || audio.0.checked_abs().is_none()
            || audio.1 <= 0
        {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        self.confirm_editable_playlist(
            expected_owner,
            generation,
            playlist,
            canceled,
            &mut request,
        )?;
        let audio_ids = self.playlist_audio_id(expected_owner, generation, audio, canceled)?;
        let response = request(
            generation,
            "audio.removeFromPlaylist",
            vec![
                ("owner_id", playlist.owner_id.to_string()),
                ("playlist_id", playlist.id.to_string()),
                ("audio_ids", audio_ids),
            ],
        )?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        // VK's own client ignores this reply; only an explicit refusal fails.
        if playlist_manage::native_bool(Some(&response)) == Some(false)
            || playlist_manage::native_bool(response.get("success")) == Some(false)
        {
            return Err(WebAudioError::Rejected);
        }
        Ok(())
    }

    /// Move one audio next to a neighbour, as VK's audio.reorder does: in
    /// My music, or with `playlist` inside the account's own playlist.
    /// `after` places it behind that audio, otherwise in front of `before`.
    pub fn reorder_audio(
        &self,
        expected_owner: i64,
        audio: (i64, i64),
        playlist: Option<&AlbumRef>,
        neighbour: Neighbour,
        canceled: &AtomicBool,
    ) -> Result<(), WebAudioError> {
        self.reorder_audio_request(
            expected_owner,
            audio,
            playlist,
            neighbour,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn reorder_audio_request(
        &self,
        expected_owner: i64,
        audio: (i64, i64),
        playlist: Option<&AlbumRef>,
        neighbour: Neighbour,
        canceled: &AtomicBool,
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<(), WebAudioError> {
        let (side, other) = match neighbour {
            Neighbour::After(key) => ("after", key),
            Neighbour::Before(key) => ("before", key),
        };
        if expected_owner <= 0
            || audio.0 == 0
            || audio.0.checked_abs().is_none()
            || audio.1 <= 0
            || other.1 <= 0
            || other == audio
        {
            return Err(WebAudioError::Format);
        }
        if let Some(playlist) = playlist {
            // Only the account's own playlists: VK takes no playlist owner.
            if playlist.owner_id != expected_owner || playlist.id <= 0 {
                return Err(WebAudioError::WrongAccount);
            }
        } else if audio.0 != expected_owner {
            return Err(WebAudioError::WrongAccount);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        if let Some(playlist) = playlist {
            self.confirm_editable_playlist(
                expected_owner,
                generation,
                playlist,
                canceled,
                &mut request,
            )?;
        }
        let mut params = vec![
            ("audio_id", audio.1.to_string()),
            ("owner_id", audio.0.to_string()),
        ];
        if let Some(playlist) = playlist {
            params.push(("playlist_id", playlist.id.to_string()));
        }
        params.push((side, other.1.to_string()));
        let response = request(generation, "audio.reorder", params)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        if playlist_manage::native_bool(Some(&response)) == Some(false)
            || playlist_manage::native_bool(response.get("success")) == Some(false)
        {
            return Err(WebAudioError::Rejected);
        }
        Ok(())
    }

    /// Remove an owned audio. The native API can return several deleted copies,
    /// so every confirmed identity is returned for local library reconciliation.
    pub fn remove_from_library(
        &self,
        expected_owner: i64,
        owned: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<Vec<(i64, i64)>, WebAudioError> {
        let response = self.library_action_request(
            expected_owner,
            owned,
            LibraryAction::Remove,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )?;
        parse_library_remove(&response, expected_owner, owned)
    }

    /// VK's own owning service also deletes by original source identity. This
    /// handles saved copies with no canonical release ID, after independently
    /// confirming membership in a fresh authenticated metadata response.
    pub fn remove_source_from_library(
        &self,
        expected_owner: i64,
        source: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<Vec<(i64, i64)>, WebAudioError> {
        self.remove_source_from_library_request(
            expected_owner,
            source,
            canceled,
            || self.track_metadata(expected_owner, source, canceled),
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn remove_source_from_library_request(
        &self,
        expected_owner: i64,
        source: (i64, i64),
        canceled: &AtomicBool,
        metadata: impl FnOnce() -> Result<Track, WebAudioError>,
        request: impl FnOnce(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<Vec<(i64, i64)>, WebAudioError> {
        if source.0 == 0 || source.1 <= 0 {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let fresh = metadata()?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        if fresh.key() != source || fresh.library_liked != Some(true) {
            return Err(WebAudioError::Rejected);
        }
        let response = self.library_action_request(
            expected_owner,
            source,
            LibraryAction::RemoveSource,
            canceled,
            request,
        )?;
        parse_library_source_remove(&response, expected_owner)
    }

    /// Re-add a just-removed owned track without duplicating it. VK's own
    /// owning service uses audio.restore before attempting audio.add again.
    pub fn restore_to_library(
        &self,
        expected_owner: i64,
        owned: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<(i64, i64), WebAudioError> {
        let response = self.library_action_request(
            expected_owner,
            owned,
            LibraryAction::Restore,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )?;
        parse_library_restore(&response, owned)
    }

    fn library_action_request(
        &self,
        expected_owner: i64,
        key: (i64, i64),
        action: LibraryAction,
        canceled: &AtomicBool,
        request: impl FnOnce(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<Value, WebAudioError> {
        if expected_owner <= 0 || key.0 == 0 || key.1 <= 0 {
            return Err(WebAudioError::Format);
        }
        if matches!(action, LibraryAction::Remove | LibraryAction::Restore)
            && key.0 != expected_owner
        {
            return Err(WebAudioError::WrongAccount);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let mut params = vec![
            ("audio_id", key.1.to_string()),
            ("owner_id", key.0.to_string()),
        ];
        {
            let state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
            if canceled.load(Ordering::Acquire) {
                return Err(WebAudioError::Canceled);
            }
            if state.verified_owner != Some(expected_owner) || state.generation != generation {
                return Err(WebAudioError::Unverified);
            }
            if let Some(info) = state.streams.get(&key) {
                if !matches!(action, LibraryAction::Restore)
                    && let Some(access_key) = &info.access_key
                {
                    params.push(("access_key", access_key.to_string()));
                }
                if matches!(action, LibraryAction::Add)
                    && let Some(track_code) = &info.track_code
                {
                    params.push(("track_code", track_code.clone()));
                }
            }
        }
        // No automatic retry: these requests change the account's library.
        let response = request(generation, action.method(), params)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        Ok(response)
    }

    /// Current first-party catalog.getAudioArtist returns the canonical banner,
    /// popular block and release references independently of library pagination.
    pub fn artist_page(
        &self,
        expected_owner: i64,
        reference: &ArtistRef,
        canceled: &AtomicBool,
    ) -> Result<ArtistPage, WebAudioError> {
        self.artist_page_progressive(expected_owner, reference, canceled, |_| {})
    }

    /// Like `artist_page`, but hands over the first response (banner, popular
    /// tracks, latest releases, related artists) before the discography's
    /// continuation requests, so the page can appear immediately, and then
    /// the page again as each discography reply adds to it.
    pub fn artist_page_progressive(
        &self,
        expected_owner: i64,
        reference: &ArtistRef,
        canceled: &AtomicBool,
        mut partial: impl FnMut(ArtistPage),
    ) -> Result<ArtistPage, WebAudioError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let reference = if reference.id.is_empty() {
            if reference.name.trim().is_empty() || reference.name.len() > 4096 {
                return Err(WebAudioError::Format);
            }
            let result = self.detail_request(
                expected_owner,
                generation,
                "audio.searchArtists",
                vec![("q", reference.name.clone()), ("count", "20".into())],
                canceled,
            )?;
            exact_artist(&result, &reference.name)?
        } else if valid_artist_id(&reference.id) {
            reference.clone()
        } else {
            return Err(WebAudioError::Format);
        };
        let value = self.detail_request(
            expected_owner,
            generation,
            "catalog.getAudioArtist",
            vec![
                ("artist_id", reference.id.clone()),
                ("need_blocks", "1".into()),
            ],
            canceled,
        )?;
        let (mut page, streams) = parse_artist_page(&value, &reference)?;
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        partial(ArtistPage {
            releases_pending: true,
            ..page.clone()
        });
        // The discography shows as its pages arrive, not after the last.
        let loaded = crate::vk::artist_catalog::load_progressive(
            &mut page,
            &value,
            canceled,
            |method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
            |so_far| {
                partial(ArtistPage {
                    releases_pending: true,
                    ..so_far.clone()
                })
            },
        );
        if let Err(error) = loaded {
            if matches!(
                error,
                WebAudioError::Canceled | WebAudioError::WrongAccount | WebAudioError::Unverified
            ) {
                return Err(error);
            }
            page.releases_error = Some(error);
        }
        // The rest of "Appears on"; what the first response held stays if
        // this fails. The full discography shows meanwhile.
        partial(ArtistPage {
            releases_pending: true,
            ..page.clone()
        });
        match crate::vk::artist_catalog::load_featuring(
            &mut page,
            &value,
            canceled,
            |method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        ) {
            Err(
                error @ (WebAudioError::Canceled
                | WebAudioError::WrongAccount
                | WebAudioError::Unverified),
            ) => return Err(error),
            Err(error) => crate::diagnostics::event(
                "artist",
                &format!("featuring releases incomplete: {error:?}"),
            ),
            Ok(()) => {}
        }
        Ok(page)
    }

    /// Loads the full list of an artist's popular tracks on demand, reusing
    /// any tracks and continuation references already parsed from the artist
    /// page unless `force_reload` is set.
    #[allow(clippy::too_many_arguments)]
    pub fn artist_popular_tracks_progressive(
        &self,
        expected_owner: i64,
        reference: &ArtistRef,
        source: &crate::vk::artist_catalog::PopularTracksSource,
        initial: Vec<Track>,
        force_reload: bool,
        canceled: &AtomicBool,
        mut partial: impl FnMut(Vec<Track>),
    ) -> Result<Vec<Track>, WebAudioError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        let artist_id = if reference.id.is_empty() {
            if reference.name.trim().is_empty() || reference.name.len() > 4096 {
                return Err(WebAudioError::Format);
            }
            let result = self.detail_request(
                expected_owner,
                generation,
                "audio.searchArtists",
                vec![("q", reference.name.clone()), ("count", "20".into())],
                canceled,
            )?;
            exact_artist(&result, &reference.name)?.id
        } else if valid_artist_id(&reference.id) {
            reference.id.clone()
        } else {
            return Err(WebAudioError::Format);
        };
        crate::vk::artist_catalog::load_popular_tracks_progressive(
            &artist_id,
            source,
            initial,
            force_reload,
            canceled,
            |method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
            |raw_batch| {
                let (tracks, streams) = home_tracks(raw_batch)?;
                self.commit_home_streams(expected_owner, generation, streams, canceled)?;
                Ok(tracks)
            },
            |so_far| partial(so_far.to_vec()),
        )
    }

    /// Read the current account's created and saved playlists. The default
    /// endpoint list deliberately has no `owned` filter: followed references
    /// may belong to a different owner while still being in this library.
    pub fn playlists(
        &self,
        expected_owner: i64,
        canceled: &AtomicBool,
    ) -> Result<Vec<UserPlaylist>, WebAudioError> {
        const MAX_PLAYLISTS: usize = 10_000;
        let generation = self.home_owner(expected_owner, canceled)?;
        let revision = self.playlist_follow_revision(expected_owner, generation, canceled)?;
        let mut playlists = Vec::new();
        let mut seen = HashSet::new();
        let mut offset = 0;
        loop {
            if offset >= MAX_PLAYLISTS {
                return Err(WebAudioError::TooLarge);
            }
            let response = self.detail_request(
                expected_owner,
                generation,
                "audio.getPlaylists",
                vec![
                    ("owner_id", expected_owner.to_string()),
                    ("count", "100".into()),
                    ("offset", offset.to_string()),
                    ("extended", "1".into()),
                ],
                canceled,
            )?;
            let page = parse_user_playlists(&response)?;
            let next_offset = page.next_offset(offset);
            let before = playlists.len();
            for playlist in page.items {
                if seen.insert((playlist.album.owner_id, playlist.album.id)) {
                    playlists.push(playlist);
                }
            }
            if page.received > 0 && playlists.len() == before {
                return Err(WebAudioError::Pagination);
            }
            let Some(next_offset) = next_offset else {
                self.cache_followed_playlists(
                    expected_owner,
                    generation,
                    revision,
                    &playlists,
                    canceled,
                )?;
                return Ok(playlists);
            };
            offset = next_offset;
        }
    }

    /// Fetch official album metadata plus every track, with a bounded cursor
    /// walk. Access keys stay in memory and are sent only to VK's own API host.
    pub fn album_page(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<AlbumPage, WebAudioError> {
        self.collection_page(expected_owner, reference, canceled)
            .map(|(page, _)| page)
    }

    /// Like `album_page`, plus whether VK calls the collection an album or
    /// single: a `/music/playlist/` link can point at either.
    /// Only a release's own title, as its page shows it. Track rows can
    /// name an EP or single "Unnamed" or after one of its versions.
    pub fn collection_title(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<Option<String>, WebAudioError> {
        self.collection_title_request(
            expected_owner,
            reference,
            canceled,
            |generation, method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn collection_title_request(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        canceled: &AtomicBool,
        request: impl FnOnce(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
        ) -> Result<Value, WebAudioError>,
    ) -> Result<Option<String>, WebAudioError> {
        if reference.owner_id == 0 || reference.id <= 0 {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let mut params = vec![
            ("owner_id", reference.owner_id.to_string()),
            ("playlist_id", reference.id.to_string()),
        ];
        if let Some(key) = reference.access_key.as_ref().filter(|key| !key.is_empty()) {
            params.push(("access_key", key.clone()));
        }
        let value = request(generation, "audio.getPlaylistById", params)?;
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let source = value.get("playlist").unwrap_or(&value);
        let returned = AlbumRef::from_value(source).ok_or(WebAudioError::Format)?;
        if returned.owner_id != reference.owner_id || returned.id != reference.id {
            return Err(WebAudioError::Format);
        }
        let decoded = html_escape::decode_html_entities(returned.title.trim());
        let title = crate::model::clean_album_title(&decoded).to_owned();
        Ok((!title.is_empty() && !title.eq_ignore_ascii_case("unnamed")).then_some(title))
    }

    pub fn collection_page(
        &self,
        expected_owner: i64,
        reference: &AlbumRef,
        canceled: &AtomicBool,
    ) -> Result<(AlbumPage, CollectionKind), WebAudioError> {
        if reference.owner_id == 0 || reference.id == 0 {
            return Err(WebAudioError::Format);
        }
        let generation = self.home_owner(expected_owner, canceled)?;
        let identity = |album: &AlbumRef| {
            vec![
                ("owner_id", album.owner_id.to_string()),
                ("playlist_id", album.id.to_string()),
                ("access_key", album.access_key.clone().unwrap_or_default()),
            ]
        };
        let mut metadata_params = identity(reference);
        // First-party getPlaylistByIdExtended asks for owner side tables using
        // extra_fields, not a different method or the public extended flag.
        metadata_params.push(("extra_fields", "owner,duration".into()));
        let value = self.detail_request(
            expected_owner,
            generation,
            "audio.getPlaylistById",
            metadata_params,
            canceled,
        )?;
        let mut page = parse_album_page(&value, reference)?;
        let source = value.get("playlist").unwrap_or(&value);
        let kind = collection_kind(source);
        if page.creator.is_none() && kind == CollectionKind::Playlist {
            page.creator = self.playlist_creator(expected_owner, generation, &value, canceled)?;
        }
        let mut offset = 0;
        let mut seen = HashSet::new();
        loop {
            if canceled.load(Ordering::Acquire) {
                return Err(WebAudioError::Canceled);
            }
            if offset >= MAX_QUEUED_TRACKS {
                return Err(WebAudioError::TooLarge);
            }
            let mut params = identity(&page.album);
            params.extend([("count", "100".into()), ("offset", offset.to_string())]);
            let response =
                self.detail_request(expected_owner, generation, "audio.get", params, canceled)?;
            let rows = response
                .get("items")
                .and_then(Value::as_array)
                .ok_or(WebAudioError::Format)?;
            let (tracks, streams) = home_tracks(rows)?;
            let before = page.tracks.len();
            for mut track in tracks {
                if seen.insert(track.key()) {
                    track.url = None;
                    page.tracks.push(track);
                }
            }
            self.commit_home_streams(expected_owner, generation, streams, canceled)?;
            offset += rows.len();
            let count = response.get("count").and_then(Value::as_u64);
            page.observe_track_count(count.and_then(|count| usize::try_from(count).ok()));
            if rows.is_empty()
                || count.is_some_and(|count| offset as u64 >= count)
                || (count.is_none() && rows.len() < 100)
            {
                return Ok((page, kind));
            }
            if page.tracks.len() == before {
                return Err(WebAudioError::Pagination);
            }
        }
    }

    fn playlist_creator(
        &self,
        expected_owner: i64,
        generation: u64,
        metadata: &Value,
        canceled: &AtomicBool,
    ) -> Result<Option<PlaylistCreator>, WebAudioError> {
        self.playlist_creator_request(
            expected_owner,
            generation,
            metadata,
            canceled,
            |method, params| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    fn playlist_creator_request(
        &self,
        expected_owner: i64,
        generation: u64,
        metadata: &Value,
        canceled: &AtomicBool,
        request: impl FnOnce(&'static str, Vec<(&'static str, String)>) -> Result<Value, WebAudioError>,
    ) -> Result<Option<PlaylistCreator>, WebAudioError> {
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        let Some(owner_id) = playlist_creator_id(metadata.get("playlist").unwrap_or(metadata))
        else {
            return Ok(None);
        };
        let (method, params) = if owner_id > 0 {
            ("users.get", vec![("user_ids", owner_id.to_string())])
        } else {
            let Some(group_id) = owner_id.checked_abs() else {
                return Ok(None);
            };
            ("groups.getById", vec![("group_ids", group_id.to_string())])
        };
        let result = request(method, params);
        self.commit_home_streams(expected_owner, generation, HashMap::new(), canceled)?;
        match result {
            Ok(value) => Ok(playlist_creator_from_lookup(&value, owner_id)),
            Err(
                error @ (WebAudioError::WrongAccount
                | WebAudioError::Canceled
                | WebAudioError::Unverified),
            ) => Err(error),
            // A missing optional owner name must not prevent playback.
            Err(_) => Ok(None),
        }
    }

    fn detail_request(
        &self,
        owner: i64,
        generation: u64,
        method: &'static str,
        params: Vec<(&'static str, String)>,
        canceled: &AtomicBool,
    ) -> Result<Value, WebAudioError> {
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
                let value = detail_response(&token_body(response)?)?;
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
        mut fetch: impl FnMut() -> Result<MixSession, WebAudioError>,
        mut request: impl FnMut(&MixSession) -> Result<Value, WebAudioError>,
    ) -> Result<Value, WebAudioError> {
        let mut retried = false;
        loop {
            self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
            let cached = || {
                self.state
                    .lock()
                    .map_err(|_| WebAudioError::Unverified)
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
                    let _key = self
                        .key_gate
                        .lock()
                        .map_err(|_| WebAudioError::Unverified)?;
                    let session = match cached()? {
                        Some(session) => session,
                        None => fetch()?,
                    };
                    let mut state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
                    if canceled.load(Ordering::Acquire) {
                        return Err(WebAudioError::Canceled);
                    }
                    if state.verified_owner != Some(owner) || state.generation != generation {
                        return Err(WebAudioError::Unverified);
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
            while result == Err(WebAudioError::Temporary)
                && detail_method_is_readonly(method)
                && vk_hold_left().is_none()
                && pause <= Duration::from_millis(1400)
            {
                let until = Instant::now() + pause;
                while Instant::now() < until {
                    if canceled.load(Ordering::Acquire) {
                        return Err(WebAudioError::Canceled);
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                pause *= 2;
                result = request(&session);
            }
            self.commit_home_streams(owner, generation, HashMap::new(), canceled)?;
            if result == Err(WebAudioError::TokenExpired) {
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

    fn forget_mix_session(&self, owner: i64, generation: u64, rejected: &MixSession) {
        if let Ok(mut state) = self.state.lock()
            && state.verified_owner == Some(owner)
            && state.generation == generation
            && state.mix.as_ref().is_some_and(|session| {
                session.token == rejected.token && session.api_host == rejected.api_host
            })
        {
            state.mix = None;
            state.token_needs_refresh = true;
        }
    }

    fn fetch_mix_session(
        &self,
        owner: i64,
        canceled: &AtomicBool,
    ) -> Result<MixSession, WebAudioError> {
        if canceled.load(Ordering::Acquire) {
            return Err(WebAudioError::Canceled);
        }
        let needs_refresh = self
            .state
            .lock()
            .ok()
            .is_some_and(|state| state.token_needs_refresh);
        if needs_refresh {
            return self.refresh_token_session(owner);
        }
        let tokens = self.current_token_session()?;
        Ok(MixSession {
            token: tokens.access_token,
            expires: now() + 3600,
            api_host: vk_tokens::API_HOST,
            previous_batch: Vec::new(),
            previous_source: MixSource::Personal,
        })
    }

    /// Load a finite playlist advertised by VK Home via `audio.get`.
    pub fn playlist_tracks(
        &self,
        expected_owner: i64,
        collection: &HomeCollection,
        canceled: &AtomicBool,
    ) -> Result<Vec<Track>, WebAudioError> {
        let generation = self.home_owner(expected_owner, canceled)?;
        if collection.owner_id == 0 || collection.playlist_id == 0 {
            return Err(WebAudioError::Format);
        }
        let mut params = vec![
            ("owner_id", collection.owner_id.to_string()),
            ("album_id", collection.playlist_id.to_string()),
            ("offset", "0".into()),
            ("count", "1000".into()),
        ];
        if let Some(key) = &collection.access_key {
            params.push(("access_key", key.to_string()));
        }
        let value =
            self.detail_request(expected_owner, generation, "audio.get", params, canceled)?;
        let rows = value
            .get("items")
            .and_then(Value::as_array)
            .ok_or(WebAudioError::Format)?;
        let (mut tracks, streams) = home_tracks(rows)?;
        for track in &mut tracks {
            track.url = None;
        }
        self.commit_home_streams(expected_owner, generation, streams, canceled)?;
        Ok(tracks)
    }

    fn home_owner(&self, expected_owner: i64, canceled: &AtomicBool) -> Result<u64, WebAudioError> {
        if expected_owner <= 0 {
            return Err(WebAudioError::WrongAccount);
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if canceled.load(Ordering::Acquire) {
                return Err(WebAudioError::Canceled);
            }
            {
                let state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
                if let Some(owner) = state.verified_owner {
                    return if owner == expected_owner {
                        Ok(state.generation)
                    } else {
                        Err(WebAudioError::WrongAccount)
                    };
                }
            }
            if Instant::now() >= deadline {
                return Err(WebAudioError::Unverified);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn commit_home_streams(
        &self,
        owner: i64,
        generation: u64,
        streams: HashMap<(i64, i64), StreamInfo>,
        canceled: &AtomicBool,
    ) -> Result<(), WebAudioError> {
        let mut state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
        if canceled.load(Ordering::Acquire) {
            return Err(WebAudioError::Canceled);
        }
        if state.verified_owner != Some(owner) || state.generation != generation {
            return Err(WebAudioError::Unverified);
        }
        for (key, info) in streams {
            if let Some(existing) = state.streams.get_mut(&key) {
                // Home can contain metadata-only previews. They must not erase
                // playable credentials already obtained from the library.
                if info.reload_id.is_some() {
                    existing.reload_id = info.reload_id;
                }
                if info.original_url.is_some() {
                    existing.original_url = info.original_url;
                }
                if info.access_key.is_some() {
                    existing.access_key = info.access_key;
                }
                if info.track_code.is_some() {
                    existing.track_code = info.track_code;
                }
                if info.servers.is_some() {
                    existing.servers = info.servers;
                }
            } else {
                state.streams.insert(key, info);
            }
        }
        Ok(())
    }

    /// Restore volatile playback information for a persisted metadata row.
    /// Current VK code uses the plural metadata reload before the hash-protected
    /// singular stream reload. No private hashes are read from or written to disk.
    pub fn resolve_cached(
        &self,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<String, WebAudioError> {
        self.resolve_with(key, canceled, false)
    }

    /// The link for one more try after the media server failed the first:
    /// `audio_streams`' fallback server. A track known without
    /// `audio_streams` is asked of VK again (`reload_audios` gives them),
    /// and its main server is tried. Without them, the older link once more.
    pub fn resolve_retry(
        &self,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<String, WebAudioError> {
        self.resolve_with(key, canceled, true)
    }

    fn resolve_with(
        &self,
        key: (i64, i64),
        canceled: &AtomicBool,
        retry: bool,
    ) -> Result<String, WebAudioError> {
        let lookup = CatalogLookup {
            canceled,
            deadline: Instant::now() + LOOKUP_BUDGET,
        };
        lookup.check()?;
        let verification_deadline = Instant::now() + Duration::from_secs(20);
        let (owner, generation, mut known) = loop {
            lookup.check()?;
            {
                let state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
                if let Some(owner) = state.verified_owner {
                    break (owner, state.generation, state.streams.contains_key(&key));
                }
            }
            if Instant::now() >= verification_deadline {
                return Err(WebAudioError::Unverified);
            }
            thread::sleep(Duration::from_millis(25));
        };
        if key.0 == 0 || key.1 <= 0 {
            return Err(WebAudioError::NoStream);
        }
        if known {
            let mut server = Server::Main;
            if retry {
                let has_servers = self
                    .state
                    .lock()
                    .map_err(|_| WebAudioError::Unverified)?
                    .streams
                    .get(&key)
                    .is_some_and(|info| info.servers.is_some());
                if has_servers {
                    server = Server::Fallback;
                } else if let Err(WebAudioError::Canceled) =
                    self.reload_metadata(owner, generation, key, &lookup)
                {
                    return Err(WebAudioError::Canceled);
                }
            }
            let result = self.resolve_on(key, server);
            lookup.check()?;
            match result {
                Ok(url) => return Ok(url),
                // Catalog placeholders and expired per-track metadata can be
                // refreshed without discarding the library's logical cursor.
                Err(WebAudioError::NoStream) => known = false,
                Err(error) => return Err(error),
            }
        }
        if !known {
            self.reload_metadata(owner, generation, key, &lookup)?;
        }
        lookup.check()?;
        let result = self.resolve(key);
        lookup.check()?;
        result
    }

    fn reload_metadata(
        &self,
        owner: i64,
        generation: u64,
        key: (i64, i64),
        lookup: &CatalogLookup<'_>,
    ) -> Result<(), WebAudioError> {
        lookup.check()?;
        let access_key = self
            .state
            .lock()
            .ok()
            .and_then(|state| state.streams.get(&key)?.access_key.clone());
        let audio_id = match access_key {
            Some(access_key) => format!("{}_{}_{}", key.0, key.1, access_key.as_str()),
            None => format!("{}_{}", key.0, key.1),
        };
        let value = self.detail_request(
            owner,
            generation,
            "audio.getById",
            vec![("audios", audio_id)],
            lookup.canceled,
        )?;
        let row = parse_audio_get_by_id_row(&value, key)?;
        lookup.check()?;
        self.commit_reload_metadata(owner, generation, key, row)
    }

    fn commit_reload_metadata(
        &self,
        owner: i64,
        generation: u64,
        key: (i64, i64),
        row: &Value,
    ) -> Result<(), WebAudioError> {
        let mut info = stream_info(row, key);
        if info.reload_id.is_none() && info.original_url.is_none() && info.servers.is_none() {
            return Err(WebAudioError::NoStream);
        }
        let mut state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
        if state.verified_owner != Some(owner) || state.generation != generation {
            return Err(WebAudioError::Unverified);
        }
        if info.access_key.is_none()
            && let Some(existing) = state.streams.get(&key)
        {
            info.access_key = existing.access_key.clone();
        }
        state.streams.insert(key, info);
        Ok(())
    }

    /// Resolve one track already returned by this verified session.
    /// The short-lived media URL is returned to the decoder, never logged.
    pub fn resolve(&self, key: (i64, i64)) -> Result<String, WebAudioError> {
        self.resolve_on(key, Server::Main)
    }

    /// Returns the track's VK `access_key` when known in this verified session,
    /// sanitized to the alphanumeric format accepted in `https://vk.ru/audio<owner>_<id>_<key>`
    /// links (`link_router`).
    pub fn track_access_key(&self, key: (i64, i64)) -> Option<String> {
        let state = self.state.lock().ok()?;
        let access = state.streams.get(&key)?.access_key.as_deref()?;
        (!access.is_empty()
            && access.len() <= 64
            && access.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| access.to_owned())
    }

    fn resolve_on(&self, key: (i64, i64), server: Server) -> Result<String, WebAudioError> {
        let (viewer, info) = {
            let state = self.state.lock().map_err(|_| WebAudioError::Unverified)?;
            let viewer = state.verified_owner.ok_or(WebAudioError::Unverified)?;
            let info = state
                .streams
                .get(&key)
                .cloned()
                .ok_or(WebAudioError::NoStream)?;
            (viewer, info)
        };
        let chosen = info.servers.as_ref().and_then(|servers| match server {
            Server::Main => Some(&servers.main),
            Server::Fallback => servers.fallback.as_ref(),
        });
        if let Some(url) = chosen {
            crate::diagnostics::event(
                "stream",
                match server {
                    Server::Main => "link: audio_streams main server",
                    Server::Fallback => "link: audio_streams fallback server",
                },
            );
            return validate_stream(url);
        }
        crate::diagnostics::event("stream", "link: older link");
        decode_stream(
            info.original_url
                .as_deref()
                .map(|s| s.as_str())
                .ok_or(WebAudioError::NoStream)?,
            viewer,
        )
    }
}

fn search_query(query: &str) -> Result<&str, WebAudioError> {
    let query = query.trim();
    if query.is_empty() || query.len() > 4096 || query.chars().any(char::is_control) {
        return Err(WebAudioError::Format);
    }
    Ok(query)
}

fn query_text(value: &Value) -> Result<Option<String>, WebAudioError> {
    let value = value.as_str().ok_or(WebAudioError::Format)?;
    if value.len() > 8192 || value.chars().any(char::is_control) {
        return Err(WebAudioError::Format);
    }
    let value = html_escape::decode_html_entities(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if value.len() > 4096 {
        return Err(WebAudioError::TooLarge);
    }
    Ok((!value.is_empty()).then_some(value))
}

fn search_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| number(value).map(|id| id.to_string()))
}

fn parse_popular_queries(value: &Value) -> Result<Vec<String>, WebAudioError> {
    let sections = value["catalog"]["sections"]
        .as_array()
        .ok_or(WebAudioError::Format)?;
    let default = value["catalog"]["default_section"].as_str();
    let section = sections
        .iter()
        .find(|section| section["id"].as_str() == default)
        .or_else(|| sections.first())
        .ok_or(WebAudioError::Format)?;
    let blocks = section["blocks"].as_array().ok_or(WebAudioError::Format)?;
    let block = blocks
        .iter()
        .find(|block| {
            block["data_type"] == "search_suggestions"
                && block["title"].as_str().is_some_and(|title| {
                    matches!(
                        title.trim().to_lowercase().as_str(),
                        "популярные запросы"
                            | "popular searches"
                            | "popular queries"
                            | "popular requests"
                            | "trending searches"
                    )
                })
        })
        .ok_or(WebAudioError::Format)?;
    let ids = block["suggestions_ids"]
        .as_array()
        .ok_or(WebAudioError::Format)?;
    if ids.len() > 100 {
        return Err(WebAudioError::TooLarge);
    }
    let suggestions = value["suggestions"]
        .as_array()
        .ok_or(WebAudioError::Format)?;
    if suggestions.len() > 1000 {
        return Err(WebAudioError::TooLarge);
    }
    let pool: HashMap<_, _> = suggestions
        .iter()
        .filter_map(|suggestion| search_id(&suggestion["id"]).map(|id| (id, suggestion)))
        .collect();
    let mut queries = Vec::new();
    let mut seen = HashSet::new();
    for id in ids.iter().take(20) {
        let id = search_id(id).ok_or(WebAudioError::Format)?;
        let suggestion = pool.get(&id).ok_or(WebAudioError::Format)?;
        if let Some(query) = query_text(&suggestion["title"])?
            && seen.insert(query.to_lowercase())
        {
            queries.push(query);
        }
    }
    Ok(queries)
}

fn parse_query_hints(value: &Value) -> Result<Vec<String>, WebAudioError> {
    let list = value["suggestions"]
        .as_array()
        .ok_or(WebAudioError::Format)?;
    if list.len() > 100 {
        return Err(WebAudioError::TooLarge);
    }
    let mut queries = Vec::new();
    let mut seen = HashSet::new();
    for item in list.iter().take(10) {
        if let Some(query) = query_text(item)?
            && seen.insert(query.to_lowercase())
        {
            queries.push(query);
        }
    }
    Ok(queries)
}

type ParsedSearch = (SearchResults, HashMap<(i64, i64), StreamInfo>);

fn parse_search_tracks(value: &Value, offset: usize) -> Result<ParsedSearch, WebAudioError> {
    let rows = value["items"].as_array().ok_or(WebAudioError::Format)?;
    if rows.len() > 100 {
        return Err(WebAudioError::TooLarge);
    }
    // A single row VK formats differently is skipped, not the whole search.
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    let mut streams = HashMap::new();
    for raw in rows {
        let Ok(mut track) = parse_track(raw) else {
            continue;
        };
        streams.insert(track.key(), stream_info(raw, track.key()));
        track.url = None;
        if seen.insert(track.key()) {
            tracks.push(track);
        }
    }
    let next_offset = offset
        .checked_add(rows.len())
        .ok_or(WebAudioError::TooLarge)?;
    let count = match value.get("count") {
        None => None,
        Some(value) => Some(value.as_u64().ok_or(WebAudioError::Format)?),
    };
    let has_more = !rows.is_empty()
        && next_offset < MAX_QUEUED_TRACKS
        && count.map_or(rows.len() == 100, |count| (next_offset as u64) < count);
    Ok((
        SearchResults {
            tracks,
            artists: Vec::new(),
            artist_images: HashMap::new(),
            albums: Vec::new(),
            playlists: Vec::new(),
            has_more,
            next_offset,
            more: SearchMoreState::default(),
            album_kinds: HashMap::new(),
        },
        streams,
    ))
}

fn parse_search_artists(
    value: &Value,
) -> Result<(Vec<ArtistRef>, HashMap<String, String>), WebAudioError> {
    let rows = value["items"].as_array().ok_or(WebAudioError::Format)?;
    if rows.len() > 100 {
        return Err(WebAudioError::TooLarge);
    }
    let artists: Vec<_> = artists_from_object(&serde_json::json!({"artists": rows}))
        .into_iter()
        .take(12)
        .collect();
    let mut images = HashMap::new();
    for row in rows {
        if let Some(id) = row.get("id").and_then(search_id)
            && artists.iter().any(|artist| artist.id == id)
            && let Some(image) = artist_image(row)
        {
            images.entry(id).or_insert(image);
        }
    }
    Ok((artists, images))
}

type AlbumKinds = HashMap<(i64, i64), crate::vk::artist_releases::Kind>;

/// Remembers a single or EP; albums and unmarked releases need no entry.
fn note_album_kind(kinds: &mut AlbumKinds, album: &AlbumRef, value: &Value) {
    let kind = crate::vk::artist_releases::kind_of(value);
    if kind != crate::vk::artist_releases::Kind::Unknown {
        kinds.insert((album.owner_id, album.id), kind);
    }
}

fn parse_search_albums(value: &Value) -> Result<(Vec<AlbumRef>, AlbumKinds), WebAudioError> {
    let rows = value["items"].as_array().ok_or(WebAudioError::Format)?;
    if rows.len() > 100 {
        return Err(WebAudioError::TooLarge);
    }
    let mut seen = HashSet::new();
    let mut kinds = HashMap::new();
    let albums = rows
        .iter()
        .filter_map(|row| Some((AlbumRef::from_value(row)?, row)))
        .filter(|(album, _)| seen.insert((album.owner_id, album.id)))
        .take(12)
        .map(|(album, row)| {
            note_album_kind(&mut kinds, &album, row);
            album
        })
        .collect();
    Ok((albums, kinds))
}

fn parse_search_playlists(value: &Value) -> Result<Vec<UserPlaylist>, WebAudioError> {
    // The native search returns the same playlist metadata as getPlaylists,
    // including the original owner/id and temporary access key for opening it.
    // Unlike the library, a found playlist VK describes oddly is just skipped.
    let rows = value["items"].as_array().ok_or(WebAudioError::Format)?;
    if rows.len() > 100 {
        return Err(WebAudioError::TooLarge);
    }
    let mut single = value.clone();
    let mut seen = HashSet::new();
    let mut playlists = Vec::new();
    for row in rows {
        single["items"] = Value::Array(vec![row.clone()]);
        let Ok(page) = parse_user_playlists(&single) else {
            continue;
        };
        for playlist in page.items {
            if playlists.len() < 20 && seen.insert((playlist.album.owner_id, playlist.album.id)) {
                playlists.push(playlist);
            }
        }
    }
    Ok(playlists)
}

/// An opaque catalog id or cursor, as VK sent it.
fn catalog_token(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| {
            !text.is_empty() && text.len() <= 4096 && !text.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

/// A playlist of a catalog answer by its id in a block (`owner_id` and
/// `id`, then possibly an access key).
fn catalog_playlist<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    let mut parts = id.splitn(3, '_');
    let owner: i64 = parts.next()?.parse().ok()?;
    let id: i64 = parts.next()?.parse().ok()?;
    value["playlists"].as_array()?.iter().find(|playlist| {
        number(&playlist["owner_id"]) == Some(owner) && number(&playlist["id"]) == Some(id)
    })
}

fn catalog_link<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    value["links"]
        .as_array()?
        .iter()
        .find(|link| link["id"].as_str() == Some(id))
}

fn block_ids<'a>(block: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    block[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(200)
}

/// Which tab a catalog block of a search holds: albums (singles and EPs
/// among them) and playlists are both playlist blocks, told apart by their
/// playlists; artists are links to artist pages (curators are links too).
fn search_block_kind(value: &Value, block: &Value) -> Option<SearchKind> {
    match block["data_type"].as_str()? {
        "music_playlists" => {
            let playlist =
                block_ids(block, "playlists_ids").find_map(|id| catalog_playlist(value, id))?;
            Some(match collection_kind(playlist) {
                CollectionKind::Album => SearchKind::Albums,
                CollectionKind::Playlist => SearchKind::Playlists,
            })
        }
        "links" => block_ids(block, "links_ids")
            .filter_map(|id| catalog_link(value, id))
            .any(|link| link["meta"]["content_type"] == "artist")
            .then_some(SearchKind::Artists),
        _ => None,
    }
}

/// The "Show all" section of each tab in VK's search catalog: a heading
/// whose action opens a section, then the block it heads.
fn parse_search_sections(value: &Value) -> SearchSections {
    let mut sections = SearchSections::default();
    let blocks = value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|section| section["blocks"].as_array())
        .flatten();
    let mut heading: Option<String> = None;
    for block in blocks {
        if block["layout"]["name"] == "header" {
            heading = block["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|action| action["action"]["type"] == "open_section")
                .find_map(|action| catalog_token(action.get("section_id")));
            continue;
        }
        if block["data_type"] == "none" {
            continue;
        }
        if let Some(id) = heading.take()
            && let Some(kind) = search_block_kind(value, block)
            && sections.get(kind).is_none()
        {
            *sections.slot(kind) = Some(id);
        }
    }
    sections
}

/// A page of a search tab's "Show all" section.
fn parse_search_section(value: &Value, kind: SearchKind) -> Result<SearchMore, WebAudioError> {
    let section = value.get("section").ok_or(WebAudioError::Format)?;
    let blocks = section["blocks"].as_array().ok_or(WebAudioError::Format)?;
    let mut page = SearchMore {
        next: catalog_token(section.get("next_from")),
        ..SearchMore::default()
    };
    for block in blocks {
        match (kind, block["data_type"].as_str()) {
            (SearchKind::Artists, Some("links")) => {
                for link in block_ids(block, "links_ids").filter_map(|id| catalog_link(value, id)) {
                    if let Some(found) = artist_link(link) {
                        if let Some(image) = found.image_url {
                            page.artist_images.insert(found.artist.id.clone(), image);
                        }
                        page.artists.push(found.artist);
                    }
                }
            }
            (SearchKind::Albums | SearchKind::Playlists, Some("music_playlists")) => {
                for playlist in
                    block_ids(block, "playlists_ids").filter_map(|id| catalog_playlist(value, id))
                {
                    let album = collection_kind(playlist) == CollectionKind::Album;
                    if kind == SearchKind::Albums && album {
                        if let Some(album) = AlbumRef::from_value(playlist) {
                            note_album_kind(&mut page.album_kinds, &album, playlist);
                            page.albums.push(album);
                        }
                    } else if kind == SearchKind::Playlists && !album {
                        let single = serde_json::json!({"items": [playlist]});
                        if let Ok(found) = parse_user_playlists(&single) {
                            page.playlists.extend(found.items);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(page)
}

/// An optional search section: account and cancellation errors still stop
/// the search, anything else leaves only that section empty.
fn search_section<T>(
    result: Result<Value, WebAudioError>,
    parse: impl FnOnce(&Value) -> Result<T, WebAudioError>,
) -> Result<Option<T>, WebAudioError> {
    match result.and_then(|value| parse(&value)) {
        Ok(section) => Ok(Some(section)),
        Err(
            error @ (WebAudioError::Canceled
            | WebAudioError::NoSession
            | WebAudioError::Expired
            | WebAudioError::TokenExpired
            | WebAudioError::WrongAccount
            | WebAudioError::Unverified),
        ) => Err(error),
        Err(_) => {
            crate::diagnostics::event("search", "optional_section_skipped");
            Ok(None)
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
            | "catalog.getAudioSearch"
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

fn detail_response(text: &str) -> Result<Value, WebAudioError> {
    let mut value: Value = serde_json::from_str(text).map_err(|_| WebAudioError::Format)?;
    if let Some(error) = value.get("error") {
        log_api_error(error);
        return Err(match error.get("error_code").and_then(number) {
            Some(5 | 27 | 28 | 1114 | 1116 | 1117 | 3610) => WebAudioError::TokenExpired,
            // "Too many requests per second": slow down pacer and pause briefly.
            Some(6) => {
                crate::vk::vk_pace::cool_down();
                WebAudioError::Temporary
            }
            // Flood control (9), captcha (14), rate limit reached (29): pause
            // VK traffic before background loops escalate it to `/challenge.html`.
            Some(9 | 14 | 29) => {
                note_challenge();
                WebAudioError::Temporary
            }
            _ => WebAudioError::Rejected,
        });
    }
    value
        .get_mut("response")
        .map(Value::take)
        .ok_or(WebAudioError::Format)
}

fn parse_library_add(value: &Value, owner: i64) -> Result<(i64, i64), WebAudioError> {
    // Current first-party API returns an items array; retain compatibility with
    // the older public method's integer response without accepting boolean 1.
    let id = value
        .get("items")
        .and_then(Value::as_array)
        .filter(|items| items.len() == 1)
        .and_then(|items| items[0].get("new_audio_id"))
        .and_then(number)
        .or_else(|| number(value))
        .filter(|id| *id > 0)
        .ok_or(WebAudioError::Format)?;
    if owner <= 0 {
        return Err(WebAudioError::WrongAccount);
    }
    Ok((owner, id))
}

fn parse_library_remove(
    value: &Value,
    owner: i64,
    requested: (i64, i64),
) -> Result<Vec<(i64, i64)>, WebAudioError> {
    if owner <= 0 || requested.0 != owner || requested.1 <= 0 {
        return Err(WebAudioError::WrongAccount);
    }
    if number(value) == Some(1) {
        return Ok(vec![requested]);
    }
    let removed = parse_library_source_remove(value, owner)?;
    if !removed.contains(&requested) {
        return Err(WebAudioError::Format);
    }
    Ok(removed)
}

fn parse_library_source_remove(
    value: &Value,
    owner: i64,
) -> Result<Vec<(i64, i64)>, WebAudioError> {
    if owner <= 0 {
        return Err(WebAudioError::WrongAccount);
    }
    let ids = value
        .get("audio_ids")
        .and_then(Value::as_array)
        .filter(|ids| ids.len() <= 100)
        .ok_or(WebAudioError::Format)?;
    let mut seen = HashSet::new();
    let mut removed = Vec::new();
    for value in ids {
        let key = value
            .as_str()
            .and_then(parse_release_key)
            .ok_or(WebAudioError::Format)?;
        if key.0 != owner {
            return Err(WebAudioError::WrongAccount);
        }
        if seen.insert(key) {
            removed.push(key);
        }
    }
    if removed.is_empty() {
        return Err(WebAudioError::Format);
    }
    Ok(removed)
}

fn parse_library_restore(value: &Value, owned: (i64, i64)) -> Result<(i64, i64), WebAudioError> {
    if number(value) == Some(1)
        || value == &Value::Bool(true)
        || (value.get("owner_id").and_then(number) == Some(owned.0)
            && value.get("id").and_then(number) == Some(owned.1))
    {
        Ok(owned)
    } else {
        Err(WebAudioError::Format)
    }
}

fn exact_artist(value: &Value, name: &str) -> Result<ArtistRef, WebAudioError> {
    let rows = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    // Only the very same name counts, letter case included.
    let name = name.trim();
    let mut matches = rows
        .iter()
        .filter_map(|value| artists_from_object(&serde_json::json!({"main_artists":[value]})).pop())
        .filter(|artist| artist.name.trim() == name);
    let artist = matches.next().ok_or(WebAudioError::NoStream)?;
    if matches.any(|other| other.id != artist.id) {
        return Err(WebAudioError::Format);
    }
    Ok(artist)
}

fn artist_image(value: &Value) -> Option<String> {
    value
        .get("photo")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|photo| {
            let url = photo
                .get("url")
                .and_then(Value::as_str)
                .and_then(valid_cover_url)?;
            let width = photo.get("width").and_then(Value::as_u64).unwrap_or(0);
            Some((width, url))
        })
        .max_by_key(|(width, _)| *width)
        .map(|(_, url)| url)
}

fn parse_artist_page(value: &Value, reference: &ArtistRef) -> Result<ParsedArtist, WebAudioError> {
    let sections = value
        .get("catalog")
        .and_then(|v| v.get("sections"))
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    let default = value["catalog"]["default_section"].as_str();
    let section = sections
        .iter()
        .find(|s| s["id"].as_str() == default)
        .or_else(|| sections.first())
        .ok_or(WebAudioError::Format)?;
    let blocks = section
        .get("blocks")
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    // The banner's explicit references identify the requested artist; related
    // artist cards and editorial playlists must not become this artist's data.
    let banner = blocks.iter().find(|block| block["data_type"] == "artist");
    let ids = banner
        .and_then(|b| b.get("artists_ids"))
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    let raw_artist = value
        .get("artists")
        .and_then(Value::as_array)
        .and_then(|artists| {
            artists.iter().find(|artist| {
                let Some(id) = artist.get("id") else {
                    return false;
                };
                let id_text = id
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| number(id).map(|id| id.to_string()));
                ids.iter().any(|candidate| candidate == id)
                    && (id_text.as_deref() == Some(reference.id.as_str())
                        || artist.get("domain").and_then(Value::as_str)
                            == Some(reference.id.as_str()))
            })
        })
        .ok_or(WebAudioError::Format)?;
    let artist = artists_from_object(&serde_json::json!({"main_artists":[raw_artist]}))
        .pop()
        .ok_or(WebAudioError::Format)?;
    let audio_block = blocks
        .iter()
        .find(|block| block["data_type"] == "music_audios");
    let order = audio_block
        .and_then(|block| block.get("audios_ids"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let audio_pool: HashMap<_, _> = value
        .get("audios")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|raw| {
            raw.get("owner_id")
                .and_then(number)
                .zip(raw.get("id").and_then(number))
                .map(|(owner, id)| (format!("{owner}_{id}"), raw))
        })
        .collect();
    let ordered: Vec<_> = order
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|id| audio_pool.get(id).copied().cloned())
        .collect();
    if ordered.len() != order.len() {
        return Err(WebAudioError::Format);
    }
    let (mut tracks, streams) = home_tracks(&ordered)?;
    for track in &mut tracks {
        track.url = None;
    }
    let release_block = blocks.iter().find(|block| {
        block["data_type"] == "music_playlists" && block["layout"]["style"] == "artist_releases"
    });
    let order = release_block
        .and_then(|block| block.get("playlists_ids"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let album_pool: HashMap<_, _> = value
        .get("playlists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(crate::vk::artist_releases::Release::from_value)
        .map(|release| {
            (
                format!("{}_{}", release.album.owner_id, release.album.id),
                release,
            )
        })
        .collect();
    let latest_releases: Vec<_> = order
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|id| album_pool.get(id).cloned())
        .collect();
    let related = related_artists(value, blocks, &artist);
    let featuring = crate::vk::artist_catalog::featuring_ids(blocks)
        .iter()
        .filter_map(|id| album_pool.get(id.as_str()).cloned())
        .collect();
    let popular_source = crate::vk::artist_catalog::popular_tracks_source(blocks, Some(raw_artist));
    Ok((
        ArtistPage {
            artist,
            image_url: artist_image(raw_artist),
            tracks,
            popular_source,
            discography: latest_releases.clone(),
            latest_releases,
            releases_error: None,
            releases_pending: false,
            related,
            featuring,
        },
        streams,
    ))
}

/// VK's related-artists block: a `links` block whose own URL ends in
/// `/related`, holding artist links (`vk.ru/artist/<id or domain>`). Official
/// community pages are separate `links` blocks and never become artists.
fn related_artists(value: &Value, blocks: &[Value], artist: &ArtistRef) -> Vec<RelatedArtist> {
    let Some(block) = blocks.iter().find(|block| {
        block["data_type"] == "links"
            && block["url"]
                .as_str()
                .and_then(|url| reqwest::Url::parse(url).ok())
                .is_some_and(|url| url.path().ends_with("/related"))
    }) else {
        return Vec::new();
    };
    let links = value["links"].as_array().map_or(&[][..], Vec::as_slice);
    let mut seen = HashSet::new();
    block["links_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|id| links.iter().find(|link| link["id"].as_str() == Some(id)))
        .filter_map(artist_link)
        .filter(|found| found.artist.id != artist.id && seen.insert(found.artist.id.clone()))
        .take(24)
        .collect()
}

/// A catalog link to an artist page (`vk.ru/artist/<id or domain>`).
fn artist_link(link: &Value) -> Option<RelatedArtist> {
    if link["meta"]["content_type"] != "artist" {
        return None;
    }
    let url = reqwest::Url::parse(link["url"].as_str()?).ok()?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("vk.ru" | "vk.com" | "m.vk.ru" | "m.vk.com")
        )
    {
        return None;
    }
    let mut path = url.path_segments()?;
    let id = (path.next() == Some("artist")).then(|| path.next())??;
    let name = link["title"].as_str()?.trim();
    if !valid_artist_id(id) || name.is_empty() {
        return None;
    }
    let image_url = link["image"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|image| {
            let width = number(&image["width"])?;
            Some((width, valid_cover_url(image["url"].as_str()?)?))
        })
        .min_by_key(|(width, _)| (width - 160).abs())
        .map(|(_, url)| url);
    Some(RelatedArtist {
        artist: ArtistRef {
            id: id.to_owned(),
            name: name.chars().take(256).collect(),
        },
        image_url,
    })
}

struct UserPlaylistPage {
    items: Vec<UserPlaylist>,
    received: usize,
    total: Option<usize>,
}

impl UserPlaylistPage {
    fn next_offset(&self, offset: usize) -> Option<usize> {
        // VK's count includes playlist slots that are no longer visible to
        // this account. Offset addresses requested slots, not surviving rows.
        let next = offset + 100;
        if self.received == 0
            || self.total.is_some_and(|total| next >= total)
            || (self.total.is_none() && self.received < 100)
        {
            None
        } else {
            Some(next)
        }
    }
}

fn parse_user_playlists(value: &Value) -> Result<UserPlaylistPage, WebAudioError> {
    let rows = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    if rows.len() > 100 {
        return Err(WebAudioError::TooLarge);
    }
    let total = match value.get("count") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|count| usize::try_from(count).ok())
                .ok_or(WebAudioError::Format)?,
        ),
    };
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for row in rows {
        let mut album = AlbumRef::from_value(row).ok_or(WebAudioError::Format)?;
        album.title = home_text(&album.title, 4096);
        if album.title.is_empty() {
            return Err(WebAudioError::Format);
        }
        if !seen.insert((album.owner_id, album.id)) {
            continue;
        }
        let subtitle = ["subtitle", "subTitle", "description"]
            .into_iter()
            .filter_map(|key| row.get(key).and_then(Value::as_str))
            .map(|text| home_text(text, 512))
            .find(|text| !text.is_empty())
            .unwrap_or_default();
        let track_count = row
            .get("count")
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok());
        items.push(UserPlaylist {
            kind: collection_kind(row),
            byline: if collection_kind(row) == CollectionKind::Album {
                artists_from_object(row)
                    .into_iter()
                    .map(|artist| artist.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                playlist_creator_id(row)
                    .and_then(|owner| {
                        playlist_creator_from_lookup(row, owner)
                            .or_else(|| playlist_creator_from_lookup(value, owner))
                    })
                    .map_or_else(String::new, |creator| creator.name)
            },
            original: playlist_follow::original_reference(row, &album)?,
            album,
            subtitle,
            track_count,
            can_add_tracks: playlist_can_add_tracks(row),
            release: crate::vk::artist_releases::kind_of(row),
        });
    }
    Ok(UserPlaylistPage {
        items,
        received: rows.len(),
        total,
    })
}

fn playlist_can_add_tracks(value: &Value) -> bool {
    let enabled = |value: Option<&Value>| {
        value.is_some_and(|value| value == &Value::Bool(true) || value.as_u64() == Some(1))
    };
    collection_kind(value) == CollectionKind::Playlist
        && value.get("id").and_then(number).is_some_and(|id| id > 0)
        && value
            .get("owner_id")
            .and_then(number)
            .is_some_and(|owner| owner != 0 && owner.checked_abs().is_some())
        && enabled(
            value
                .get("permissions")
                .and_then(|permissions| permissions.get("edit")),
        )
        && !enabled(value.get("is_following"))
        && !enabled(value.get("is_album"))
        && !matches!(
            value.get("type").and_then(Value::as_str),
            Some("album" | "single")
        )
        && value
            .get("type")
            .and_then(Value::as_u64)
            .is_none_or(|kind| kind == 0)
}

fn parse_playlist_add(
    value: &Value,
    owner: i64,
) -> Result<((i64, i64), Option<String>), WebAudioError> {
    let item = value
        .as_array()
        .filter(|rows| rows.len() == 1)
        .and_then(|rows| rows.first())
        .ok_or(WebAudioError::Format)?;
    let id = item
        .get("audio_id")
        .and_then(number)
        .filter(|id| *id > 0)
        .ok_or(WebAudioError::Format)?;
    if item
        .get("owner_id")
        .is_some_and(|returned| number(returned) != Some(owner))
    {
        return Err(WebAudioError::Format);
    }
    let track_code = item
        .get("track_code")
        .and_then(Value::as_str)
        .filter(|code| {
            !code.is_empty() && code.len() <= 16_384 && !code.chars().any(char::is_control)
        })
        .map(str::to_owned);
    Ok(((owner, id), track_code))
}

fn parse_album_page(value: &Value, reference: &AlbumRef) -> Result<AlbumPage, WebAudioError> {
    let source = match value.get("playlist") {
        Some(source) if source.is_object() => source,
        Some(_) => return Err(WebAudioError::Format),
        None => value,
    };
    let mut album = AlbumRef::from_value(source).ok_or(WebAudioError::Format)?;
    if album.id != reference.id || album.owner_id != reference.owner_id {
        return Err(WebAudioError::Format);
    }
    album.access_key = album.access_key.or_else(|| reference.access_key.clone());
    album.cover_url = album.cover_url.or_else(|| reference.cover_url.clone());
    Ok(AlbumPage {
        album,
        artists: artists_from_object(source),
        year: source
            .get("year")
            .and_then(Value::as_u64)
            .and_then(|year| u32::try_from(year).ok())
            .filter(|year| *year > 0),
        description: playlist_description(source.get("description")),
        creator: playlist_creator_id(source)
            .and_then(|owner_id| playlist_creator_from_lookup(value, owner_id)),
        tracks: Vec::new(),
        total_tracks: source
            .get("count")
            .and_then(Value::as_u64)
            .and_then(|count| usize::try_from(count).ok()),
        stats: album_stats(source),
        kind: crate::vk::artist_releases::kind_of(source),
    })
}

fn playlist_creator_id(playlist: &Value) -> Option<i64> {
    let valid = |owner_id: i64| owner_id != 0 && owner_id.checked_abs().is_some();
    playlist
        .get("original")
        .and_then(|original| original.get("owner_id"))
        .and_then(number)
        .filter(|owner_id| valid(*owner_id))
        .or_else(|| {
            playlist
                .get("owner_id")
                .and_then(number)
                .filter(|owner_id| valid(*owner_id))
        })
}

fn playlist_creator_from_lookup(value: &Value, owner_id: i64) -> Option<PlaylistCreator> {
    let creator = |record: &Value| {
        let id = record.get("id").and_then(number)?;
        if Some(id) != owner_id.checked_abs() {
            return None;
        }
        let name = if owner_id > 0 {
            ["first_name", "last_name"]
                .into_iter()
                .filter_map(|key| record.get(key).and_then(Value::as_str))
                .map(|name| home_text(name, 256))
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            home_text(record.get("name").and_then(Value::as_str)?, 512)
        };
        let name = name.chars().take(512).collect::<String>();
        (!name.is_empty()).then_some(PlaylistCreator { owner_id, name })
    };
    let side_tables: &[&str] = if owner_id > 0 {
        &["profiles", "users"]
    } else {
        &["groups"]
    };
    for key in side_tables {
        if let Some(found) = value
            .get(key)
            .and_then(Value::as_array)
            .and_then(|rows| rows.iter().find_map(creator))
        {
            return Some(found);
        }
    }
    if let Some(found) = value
        .as_array()
        .and_then(|rows| rows.iter().find_map(creator))
    {
        return Some(found);
    }
    value
        .get("owner")
        .or_else(|| {
            value
                .get("playlist")
                .and_then(|playlist| playlist.get("owner"))
        })
        .and_then(|owner| {
            owner
                .get(if owner_id > 0 { "user" } else { "group" })
                .or(Some(owner))
        })
        .and_then(creator)
}

/// Extract display text only. Native playlist descriptions can contain HTML;
/// keep their paragraphs without making links or page code executable in egui.
fn playlist_description(value: Option<&Value>) -> Option<String> {
    const INPUT_LIMIT: usize = 16_384;
    const OUTPUT_LIMIT: usize = 4096;
    let source = value?.as_str()?;
    let mut plain = String::new();
    let mut tag = String::new();
    let mut inside_tag = false;
    let mut quoted = None;
    let mut hidden = None;
    let mut characters = source.chars().take(INPUT_LIMIT).peekable();
    while let Some(character) = characters.next() {
        if inside_tag {
            if tag.starts_with("!--") {
                if character == '>' && tag.ends_with("--") {
                    tag.clear();
                    inside_tag = false;
                } else {
                    tag.push(character);
                }
                continue;
            }
            match character {
                '"' | '\'' if quoted == Some(character) => quoted = None,
                '"' | '\'' if quoted.is_none() => quoted = Some(character),
                '>' if quoted.is_none() && (!tag.starts_with("!--") || tag.ends_with("--")) => {
                    let name = tag.trim_start();
                    let closing = name.starts_with('/');
                    let name: String = name
                        .trim_start_matches('/')
                        .trim_start()
                        .chars()
                        .take_while(char::is_ascii_alphanumeric)
                        .collect::<String>()
                        .to_ascii_lowercase();
                    if matches!(name.as_str(), "script" | "style") {
                        if closing && hidden.as_deref() == Some(name.as_str()) {
                            hidden = None;
                        } else if !closing && hidden.is_none() {
                            hidden = Some(name.clone());
                        }
                    } else if hidden.is_none()
                        && matches!(
                            name.as_str(),
                            "br" | "p"
                                | "div"
                                | "li"
                                | "ul"
                                | "ol"
                                | "section"
                                | "blockquote"
                                | "pre"
                        )
                    {
                        let previous = plain
                            .chars()
                            .rev()
                            .find(|character| !matches!(character, ' ' | '\t'));
                        if name == "br" || previous.is_some_and(|character| character != '\n') {
                            plain.push('\n');
                        }
                    }
                    tag.clear();
                    inside_tag = false;
                    continue;
                }
                _ => (),
            }
            tag.push(character);
        } else if character == '<'
            && characters
                .peek()
                .is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, '/' | '!'))
        {
            inside_tag = true;
            quoted = None;
            tag.clear();
        } else if hidden.is_none()
            && (!character.is_control() || matches!(character, '\n' | '\r' | '\t'))
        {
            plain.push(character);
        }
    }
    let decoded = html_escape::decode_html_entities(&plain);
    let normalized = decoded.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<_> = normalized
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let description: String = lines.join("\n").trim().chars().take(OUTPUT_LIMIT).collect();
    (!description.is_empty()).then_some(description)
}

fn album_stats(value: &Value) -> AlbumStats {
    let timestamp = |key| {
        value
            .get(key)
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
            })
            .filter(|value| (1..=253_402_300_799).contains(value))
    };
    // The first-party playlist entity maps exactly plays/create_time/update_time
    // to playsCount/createdAt/updatedAt (683ba166.9b4ba9aa.js).
    AlbumStats {
        plays: value.get("plays").and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
        }),
        created_at: timestamp("create_time"),
        updated_at: timestamp("update_time"),
    }
}

fn parse_mix_settings(text: &str) -> Result<MixSettings, WebAudioError> {
    let value: Value = serde_json::from_str(text).map_err(|_| WebAudioError::Format)?;
    if let Some(error) = value.get("error") {
        log_api_error(error);
        return Err(match error.get("error_code").and_then(number) {
            Some(5 | 27 | 28 | 1114 | 1116 | 1117 | 3610) => WebAudioError::TokenExpired,
            _ => WebAudioError::Rejected,
        });
    }
    let settings = value
        .get("response")
        .ok_or(WebAudioError::Format)?
        .get("settings");
    let Some(settings) = settings.filter(|settings| !settings.is_null()) else {
        return Ok(MixSettings::default());
    };
    let text = |value: &Value, key: &str, limit: usize| {
        value
            .get(key)
            .and_then(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| number(value).map(|n| n.to_string()))
            })
            .map(|text| html_escape::decode_html_entities(text.trim()).into_owned())
            .filter(|text| {
                !text.is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
            })
    };
    let categories = settings
        .get("mix_categories")
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?
        .iter()
        .take(16)
        .filter_map(|category| {
            let pictured = category.get("type").and_then(Value::as_str)
                == Some("pictured_button_horizontal_group");
            let options: Vec<MixOption> = category
                .get("options")?
                .as_array()?
                .iter()
                .take(64)
                .filter_map(|option| {
                    let icon_url = if pictured {
                        option
                            .get("icon")
                            .and_then(Value::as_str)
                            .and_then(valid_cover_url)
                    } else {
                        None
                    };
                    Some(MixOption {
                        id: text(option, "id", 256)?,
                        title: text(option, "title", 256)?,
                        selected: option
                            .get("selected")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        icon_url,
                    })
                })
                .collect();
            // VK's app API also sends an untitled group (activities) that
            // VK's own settings dialog doesn't show; only titled groups count.
            (!options.is_empty()).then(|| {
                Some(MixCategory {
                    id: text(category, "id", 256)?,
                    title: text(category, "title", 256)?,
                    pictured,
                    options,
                })
            })?
        })
        .collect();
    Ok(MixSettings {
        mix_id: String::new(),
        title: text(settings, "title", 512).unwrap_or_default(),
        subtitle: text(settings, "subtitle", 1024).unwrap_or_default(),
        categories,
    })
}

fn parse_mix_page(text: &str) -> Result<HomeTracks, WebAudioError> {
    let value: Value = serde_json::from_str(text).map_err(|_| WebAudioError::Format)?;
    if let Some(error) = value.get("error") {
        log_api_error(error);
        return Err(match error.get("error_code").and_then(number) {
            Some(5 | 27 | 28 | 1114 | 1116 | 1117 | 3610) => WebAudioError::TokenExpired,
            _ => WebAudioError::Rejected,
        });
    }
    let audios = value
        .get("response")
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    home_tracks(audios)
}

fn home_text(value: &str, limit: usize) -> String {
    let mut plain = String::new();
    let mut inside = false;
    for character in value.chars().take(16_384) {
        match character {
            '<' => {
                inside = true;
                plain.push(' ');
            }
            '>' => inside = false,
            _ if !inside => plain.push(character),
            _ => (),
        }
    }
    html_escape::decode_html_entities(&plain)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn home_access(value: Option<&Value>) -> Option<Zeroizing<String>> {
    value
        .and_then(Value::as_str)
        .filter(|key| {
            !key.is_empty()
                && key.len() <= 1024
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        })
        .map(|key| Zeroizing::new(key.to_owned()))
}

fn home_tracks(list: &[Value]) -> Result<HomeTracks, WebAudioError> {
    if list.len() > MAX_QUEUED_TRACKS {
        return Err(WebAudioError::TooLarge);
    }
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    let mut streams = HashMap::new();
    for raw in list {
        let track = parse_track(raw)?;
        streams.insert(track.key(), stream_info(raw, track.key()));
        if seen.insert(track.key()) {
            tracks.push(track);
        }
    }
    Ok((tracks, streams))
}

fn parse_audio_get_page(
    value: &Value,
    offset: usize,
) -> Result<(AudioPage, home_catalog::StreamMap), WebAudioError> {
    let total = value
        .get("count")
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
        .ok_or(WebAudioError::Format)?;
    let rows = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    let raw_count = rows.len();
    let (mut tracks, streams) = home_tracks(rows)?;
    for track in &mut tracks {
        track.url = None;
    }
    let exhausted = raw_count == 0 || offset.saturating_add(raw_count) >= total;
    Ok((
        AudioPage {
            count: Some(total),
            items: tracks,
            exhausted: Some(exhausted),
        },
        streams,
    ))
}

fn parse_audio_get_by_id_row(value: &Value, key: (i64, i64)) -> Result<&Value, WebAudioError> {
    let items = value
        .as_array()
        .or_else(|| value.get("items").and_then(Value::as_array))
        .ok_or(WebAudioError::Format)?;
    items
        .iter()
        .find(|item| {
            item.get("owner_id").and_then(number) == Some(key.0)
                && item.get("id").and_then(number) == Some(key.1)
        })
        .ok_or(WebAudioError::NoStream)
}

fn number(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

/// The MP3 of VK's `audio_streams`: in a website row a JSON string (or
/// object) at index 12, in an object its own field or `extra`.
fn media_servers(raw: &Value) -> Option<MediaServers> {
    let extra = if let Some(row) = raw.as_array() {
        row.get(12)?
    } else if raw.get("audio_streams").is_some() {
        raw
    } else {
        raw.get("extra")?
    };
    let parsed;
    let extra = match extra {
        Value::String(text) if text.len() <= 65_536 => {
            parsed = serde_json::from_str::<Value>(text).ok()?;
            &parsed
        }
        other => other,
    };
    let mp3 = extra
        .get("audio_streams")?
        .as_array()?
        .iter()
        .find(|stream| stream.get("type").and_then(Value::as_str) == Some("mp3"))?;
    let link = |field| {
        mp3.get(field)
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty() && url.len() <= 32_768)
            .and_then(|url| validate_stream(url).ok())
            .map(Zeroizing::new)
    };
    Some(MediaServers {
        main: link("url")?,
        fallback: link("fallback_url"),
    })
}

fn stream_info(raw: &Value, key: (i64, i64)) -> StreamInfo {
    let (url, action_hash, url_hash) = if let Some(row) = raw.as_array() {
        let hashes: Vec<_> = row
            .get(13)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .split('/')
            .collect();
        (
            row.get(2).and_then(Value::as_str),
            hashes.get(2).copied(),
            hashes.get(5).copied(),
        )
    } else {
        (
            raw.get("url").and_then(Value::as_str),
            raw.get("actionHash").and_then(Value::as_str),
            raw.get("urlHash").and_then(Value::as_str),
        )
    };
    fn hash(value: Option<&str>) -> Option<&str> {
        value.filter(|s| {
            !s.is_empty()
                && s.len() <= 512
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
    }
    let reload_id = hash(action_hash)
        .zip(hash(url_hash))
        .map(|(a, u)| Zeroizing::new(format!("{}_{}_{}_{}", key.0, key.1, a, u)));
    let original_url = url
        .filter(|url| !url.is_empty() && url.len() <= 32_768)
        .map(|url| Zeroizing::new(url.to_owned()));
    StreamInfo {
        reload_id,
        original_url,
        servers: media_servers(raw),
        // These are request credentials/context, kept only in this verified
        // client's RAM. They are never serialized into Track or metadata caches.
        access_key: home_access(if let Some(row) = raw.as_array() {
            row.get(24)
        } else {
            raw.get("access_key").or_else(|| raw.get("accessKey"))
        })
        .or_else(|| hash(url_hash).map(|key| Zeroizing::new(key.to_owned()))),
        track_code: (if let Some(row) = raw.as_array() {
            row.get(20)
        } else {
            raw.get("track_code").or_else(|| raw.get("trackCode"))
        })
        .and_then(Value::as_str)
        .filter(|code| {
            !code.is_empty() && code.len() <= 8192 && !code.chars().any(char::is_control)
        })
        .map(str::to_owned),
    }
}

const VK_ALPHABET: &[u8; 65] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMN0PQRSTUVWXYZO123456789+/=";

/// Decode VK's masked stream URL with the account-specific web transformations.
/// The transformations run in Rust; no website JavaScript is evaluated.
fn decode_stream(url: &str, viewer: i64) -> Result<String, WebAudioError> {
    let result = decode_stream_inner(url, viewer);
    if result.is_err() {
        crate::diagnostics::event(
            "stream",
            if url.contains("audio_api_unavailable") {
                "decode_failed kind=masked"
            } else {
                "decode_failed kind=direct"
            },
        );
    }
    result
}

fn decode_stream_inner(url: &str, viewer: i64) -> Result<String, WebAudioError> {
    if url.is_empty() || url.len() > 32_768 {
        return Err(WebAudioError::NoStream);
    }
    let decoded = if url.contains("audio_api_unavailable") {
        let extra = url.split_once("?extra=").ok_or(WebAudioError::NoStream)?.1;
        let (data, operations) = extra.split_once('#').ok_or(WebAudioError::NoStream)?;
        let mut data = decode_vk_base64(data)?;
        let operations = decode_vk_base64(operations)?;
        let commands: Vec<_> = operations
            .split(|b| *b == b'\t')
            .filter(|cmd| !cmd.is_empty())
            .collect();
        if commands.len() > 32 {
            return Err(WebAudioError::NoStream);
        }
        for command in commands.into_iter().rev() {
            let mut parts = command.split(|b| *b == 11);
            let op = parts.next().ok_or(WebAudioError::NoStream)?;
            let arg = parts.next();
            if parts.next().is_some() {
                return Err(WebAudioError::NoStream);
            }
            let integer = || -> Result<i64, WebAudioError> {
                std::str::from_utf8(arg.ok_or(WebAudioError::NoStream)?)
                    .ok()
                    .and_then(|s| s.parse::<i64>().ok())
                    .ok_or(WebAudioError::NoStream)
            };
            match op {
                b"v" => data.reverse(),
                b"x" => {
                    let key = *arg.and_then(|a| a.first()).ok_or(WebAudioError::NoStream)?;
                    for byte in &mut data {
                        *byte ^= key;
                    }
                }
                b"r" => {
                    let shift = integer()?;
                    for byte in &mut data {
                        if let Some(index) = VK_ALPHABET.iter().position(|b| b == byte) {
                            *byte = VK_ALPHABET[(index as i64 - shift).rem_euclid(65) as usize];
                        }
                    }
                }
                b"s" => shuffle(&mut data, integer()?)?,
                b"i" => {
                    crate::diagnostics::event(
                        "stream",
                        if viewer > i64::from(i32::MAX) {
                            "decode_operation=i bigint=true viewer_large=true"
                        } else {
                            "decode_operation=i bigint=true viewer_large=false"
                        },
                    );
                    // Current first-party audioUnmaskSource converts both
                    // operands to BigInt, unlike the separate numeric `s`
                    // operation. Truncating a newer VK account ID to i32
                    // corrupts every masked URL using this operation.
                    // parseInt and vk.id are JS Numbers before BigInt, so keep
                    // their IEEE integer rounding for values above 2^53 too.
                    let argument = (integer()? as f64) as i128;
                    let viewer = (viewer as f64) as i128;
                    shuffle_bigint(&mut data, argument ^ viewer);
                }
                _ => return Err(WebAudioError::NoStream),
            }
        }
        String::from_utf8(data).map_err(|_| WebAudioError::NoStream)?
    } else {
        url.to_owned()
    };
    validate_stream(&decoded)
}

fn decode_vk_base64(input: &str) -> Result<Vec<u8>, WebAudioError> {
    if input.len() > 32_768 || input.len() % 4 == 1 {
        return Err(WebAudioError::NoStream);
    }
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0_u32;
    let mut count = 0;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        let value = VK_ALPHABET[..64]
            .iter()
            .position(|b| *b == byte)
            .ok_or(WebAudioError::NoStream)? as u32;
        buffer = (buffer << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            output.push(((buffer >> count) & 255) as u8);
        }
        buffer &= (1 << count) - 1;
    }
    Ok(output)
}

fn shuffle(data: &mut [u8], seed: i64) -> Result<(), WebAudioError> {
    let len = data.len();
    if len == 0 {
        return Ok(());
    }
    let mut seed = seed.checked_abs().ok_or(WebAudioError::NoStream)?;
    let mut indices = vec![0; len];
    for position in (0..len).rev() {
        // JS bitwise XOR first converts both operands to signed 32-bit values.
        let lhs = (len * (position + 1)) as i32;
        let rhs = seed.wrapping_add(position as i64) as i32;
        seed = i64::from(lhs ^ rhs) % len as i64;
        indices[position] = if seed < 0 {
            (len as i64 + seed) as usize
        } else {
            seed as usize
        };
    }
    for position in 1..len {
        data.swap(position, indices[len - 1 - position]);
    }
    Ok(())
}

/// The native BigInt branch of `s` uses arbitrary-width XOR/addition until the
/// first modulo, after which the seed is smaller than the bounded URL length.
/// The inputs are bounded 64-bit numbers; u128 covers every intermediate here.
fn shuffle_bigint(data: &mut [u8], seed: i128) {
    let len = data.len();
    if len == 0 {
        return;
    }
    let mut seed = seed.unsigned_abs();
    let mut indices = vec![0; len];
    for position in (0..len).rev() {
        seed = ((len as u128 * (position + 1) as u128) ^ (seed + position as u128)) % len as u128;
        indices[position] = seed as usize;
    }
    for position in 1..len {
        data.swap(position, indices[len - 1 - position]);
    }
}

fn validate_stream(value: &str) -> Result<String, WebAudioError> {
    if value
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(WebAudioError::NoStream);
    }
    let url = reqwest::Url::parse(value).map_err(|_| WebAudioError::NoStream)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
        || url.fragment().is_some()
        || url.host_str().is_none_or(|host| {
            host == "localhost"
                || host.ends_with(".localhost")
                || host.ends_with(".local")
                || !host.contains('.')
                || host.parse::<std::net::IpAddr>().is_ok()
        })
        || value.contains("audio_api_unavailable")
    {
        return Err(WebAudioError::NoStream);
    }
    Ok(url.into())
}
/// The addresses in a row's cover field, which VK joins with commas. An
/// address has commas of its own (`crop=8,0,1483,1483`), so the field is cut
/// only where the next address begins: cut at every comma, the row kept
/// `…&crop=8` without its signature, and VK answered 403.
fn cover_urls(urls: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(urls);
    std::iter::from_fn(move || {
        let text = rest?;
        let cut = text
            .match_indices(',')
            .map(|(at, _)| at)
            .find(|&at| text[at + 1..].trim_start().starts_with("https://"));
        match cut {
            Some(at) => {
                rest = Some(text[at + 1..].trim_start());
                Some(&text[..at])
            }
            None => {
                rest = None;
                Some(text)
            }
        }
    })
}

fn parse_track(value: &Value) -> Result<Track, WebAudioError> {
    let (id, owner, title, artist, duration, url) = if let Some(a) = value.as_array() {
        (a.first(), a.get(1), a.get(3), a.get(4), a.get(5), a.get(2))
    } else if value.is_object() {
        (
            value.get("id"),
            value.get("owner_id"),
            value.get("title"),
            value.get("artist").or_else(|| value.get("performer")),
            value.get("duration"),
            value.get("url"),
        )
    } else {
        return Err(WebAudioError::Format);
    };
    let id = id
        .and_then(number)
        .filter(|id| *id > 0)
        .ok_or(WebAudioError::Format)?;
    let owner_id = owner
        .and_then(number)
        .filter(|id| *id != 0)
        .ok_or(WebAudioError::Format)?;
    let duration = duration
        .and_then(number)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(WebAudioError::Format)?;
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| s.len() <= 16_384)
            .map(|s| html_escape::decode_html_entities(s).into_owned())
            .ok_or(WebAudioError::Format)
    };
    // The encoded placeholder requires a separate resolution request; do not
    // advertise it as a playable stream in the metadata-only library.
    let url = url
        .and_then(Value::as_str)
        .filter(|s| {
            s.starts_with("https://") && !s.contains("audio_api_unavailable") && s.len() <= 16_384
        })
        .map(str::to_owned);
    // The audio tuple's index 14 contains small and player cover URLs.
    // Prefer the player image so the same texture also works in now-playing.
    let cover_url = if let Some(row) = value.as_array() {
        row.get(14).and_then(Value::as_str).and_then(|urls| {
            let mut pair = cover_urls(urls);
            let small = pair.next();
            let player = pair.next();
            player
                .and_then(valid_cover_url)
                .or_else(|| small.and_then(valid_cover_url))
        })
    } else {
        cover_from_object(value)
    };
    // VK's current EAudioTupleIndex: MAIN_ARTISTS=17, FEAT_ARTISTS=18,
    // ALBUM=19. These are canonical independent references, never name splits.
    let references = value.as_array().map(|row| {
        let album = row.get(19).and_then(Value::as_array).map(|album| {
            serde_json::json!({
                "owner_id":album.first(), "id":album.get(1), "access_key":album.get(2), "title":"",
                "cover_url":cover_url,
            })
        });
        serde_json::json!({"main_artists":row.get(17),"featured_artists":row.get(18),"album":album,
            "extra":row.get(12),"release_audio_id":row.get(26)})
    });
    let metadata = references.as_ref().unwrap_or(value);
    let mut artists = artists_from_object(metadata);
    for artist in &mut artists {
        artist.name = html_escape::decode_html_entities(&artist.name).into_owned();
    }
    Ok(Track {
        added: value.get("date").and_then(number).filter(|date| *date > 0),
        id,
        owner_id,
        title: text(title)?,
        // First-party EAudioTupleIndex.SUBTITLE = 16; objectToApiAudio maps
        // website subTitle to the API's subtitle without changing TITLE.
        subtitle: subtitle_from_value(if let Some(row) = value.as_array() {
            row.get(16)
        } else {
            value.get("subtitle").or_else(|| value.get("subTitle"))
        }),
        artist: text(artist)?,
        duration,
        url,
        cover_url,
        artists,
        album: album_from_object(metadata),
        library_liked: library_liked_from_object(metadata),
        release_key: release_key_from_object(metadata),
        library_source_key: None,
        unavailable: if let Some(row) = value.as_array() {
            audio_unavailable_from_fields(row.get(21), None, row.get(10), None, None)
        } else {
            audio_unavailable_from_object(value)
        },
        explicit: if let Some(row) = value.as_array() {
            row.get(10)
                .and_then(Value::as_u64)
                .is_some_and(|flags| flags & crate::model::TUPLE_EXPLICIT_FLAG != 0)
        } else {
            crate::model::explicit_from_value(
                value.get("is_explicit").or_else(|| value.get("isExplicit")),
            )
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_track_artwork_from_raw_pair_and_web_object() {
        let mut row = json!([
            42,
            -7,
            "",
            "Title",
            "Artist",
            180,
            0,
            0,
            "",
            0,
            0,
            "",
            "",
            "",
            "https://images.example.test/small.jpg,https://images.example.test/player.jpg?a=1&amp;b=2"
        ]);
        let track = parse_track(&row).unwrap();
        assert_eq!(
            track.cover_url.as_deref(),
            Some("https://images.example.test/player.jpg?a=1&b=2")
        );
        row[14] = json!("https://images.example.test/only.jpg");
        assert_eq!(
            parse_track(&row).unwrap().cover_url.as_deref(),
            Some("https://images.example.test/only.jpg")
        );
        // Commas inside an address (a crop box) do not split it.
        let signed = |size: &str| {
            format!(
                "https://sun9-1.example.test/impg/a/b.jpg?size={size}&quality=95&crop=8,0,1483,1483&sign=0f&type=audio"
            )
        };
        row[14] = json!(format!("{},{}", signed("80x80"), signed("300x300")));
        assert_eq!(
            parse_track(&row).unwrap().cover_url,
            Some(signed("300x300"))
        );
        row[14] = json!(signed("80x80"));
        assert_eq!(parse_track(&row).unwrap().cover_url, Some(signed("80x80")));
        // An address cut before its signature, as older versions kept it, is
        // no cover once loaded: VK refuses it.
        let cut = "https://sun9-1.example.test/impg/a/b.jpg?size=300x300&quality=95&crop=8";
        assert!(crate::model::stored_cover_url(cut).is_none());
        assert_eq!(
            crate::model::stored_cover_url(&signed("80x80")),
            Some(signed("80x80"))
        );
        assert!(crate::model::stored_cover_url("https://images.example.test/a.jpg").is_some());
        row[14] = json!("");
        assert!(parse_track(&row).unwrap().cover_url.is_none());
        // The explicit mark: tuple flag bit 1024, or the object's field.
        assert!(!parse_track(&row).unwrap().explicit);
        row[10] = json!(1024 | 16);
        assert!(parse_track(&row).unwrap().explicit);
        row[10] = json!(16);
        assert!(!parse_track(&row).unwrap().explicit);
        for (field, value, explicit) in [
            ("is_explicit", json!(true), true),
            ("isExplicit", json!(1), true),
            ("is_explicit", json!(false), false),
        ] {
            let object = json!({"id":42,"owner_id":-7,"title":"Title","artist":"Artist","duration":180, field: value});
            assert_eq!(parse_track(&object).unwrap().explicit, explicit, "{field}");
            let api: Track = serde_json::from_value(object).unwrap();
            assert_eq!(api.explicit, explicit, "API {field}");
        }
        let object = json!({"id":42,"owner_id":-7,"title":"Title","artist":"Artist","duration":180,"coverUrl":"https://images.example.test/object.jpg"});
        assert_eq!(
            parse_track(&object).unwrap().cover_url.as_deref(),
            Some("https://images.example.test/object.jpg")
        );
        let object = json!({"id":42,"owner_id":-7,"title":"Title","artist":"Artist","duration":180,"album":{"thumb":{"photo_300":"https://images.example.test/album.jpg"}}});
        assert_eq!(
            parse_track(&object).unwrap().cover_url.as_deref(),
            Some("https://images.example.test/album.jpg")
        );
    }

    #[test]
    fn raw_and_object_audio_restrictions_keep_blocked_rows_without_guessing_from_the_url() {
        let base = serde_json::json!([7, 42, "", "Title", "Artist", 120]);
        assert_eq!(parse_track(&base).unwrap().unavailable, None);
        for (flags, restriction, expected) in [
            (0, 0, Some(false)),
            (4, 0, Some(true)),
            (8, 0, Some(false)),
            (0, 1, Some(true)),
            (8, 2, Some(true)),
        ] {
            let mut row = base.as_array().unwrap().clone();
            row.resize(22, Value::Null);
            row[10] = serde_json::json!(flags);
            row[21] = serde_json::json!(restriction);
            let raw = Value::Array(row);
            let (tracks, _) = home_tracks(&[raw]).unwrap();
            assert_eq!(tracks.len(), 1, "Unavailable audio must remain visible");
            assert_eq!(tracks[0].unavailable, expected);
        }
        for (extra, expected) in [
            (serde_json::json!({"dmca_blocked":true}), Some(true)),
            (serde_json::json!({"content_restricted":3}), Some(true)),
            (serde_json::json!({"content_restricted":0}), Some(false)),
            (
                serde_json::json!({"url":"https://vk.ru/mp3/audio_api_unavailable.mp3","legal_notices_type":4}),
                None,
            ),
        ] {
            let mut object = serde_json::json!({"id":7,"owner_id":42,"title":"Title","artist":"Artist","duration":120});
            object
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert_eq!(parse_track(&object).unwrap().unavailable, expected);
        }
    }

    #[test]
    fn keeps_reload_hashes_separate_from_track_metadata() {
        let row = json!([
            42,
            -7,
            "",
            "Title",
            "Artist",
            180,
            0,
            0,
            "",
            0,
            0,
            "",
            "",
            "/one/action/three/four/urlhash"
        ]);
        let info = stream_info(&row, (-7, 42));
        assert_eq!(
            info.reload_id.as_deref().map(|s| s.as_str()),
            Some("-7_42_action_urlhash")
        );
        assert!(info.original_url.is_none());
        let invalid = json!({"actionHash":"not,safe","urlHash":"other","url":""});
        assert!(stream_info(&invalid, (-7, 42)).reload_id.is_none());
    }

    #[test]
    fn decodes_url_operation_vectors_without_executing_javascript() {
        let expected = "https://audio.example.test/track/index.m3u8?token=synthetic";
        let prefix = "https://vk.ru/mp3/audio_api_unavailable.mp3?extra=";
        for (data, ops) in [
            (
                "AhrOChm6lY9HDwrPBY5LEgfTCgXLlNrLC3qVDhjHy2SVAw5KzxGUBtn1od9OB2TLBJ1ZEw5OAgvOAwm",
                "",
            ),
            (
                "y2LOzwHOBNLZpw5LA29OpZH1m2OUEgvKBMKVA2nHCNqVDhnLDc5LBhbTyxHLlM9PzhvHlY86C3bODgG",
                "DG",
            ),
            (
                "iZ8/oZHXzgqQpI8IjguUmY0MoYCUzt8Uod9KpZKQkcbKiIuVlJnLjNG+C3q/jcaUjxy4mIu/iY4/iIG",
                "EaTl",
            ),
            (
                "kci/lIm/jti4DIuUicq/Dhm+EczLmY4VjsjKicGQot9KpZGUp2uUjZSMkJmUzsqIlZ4QzgrXodS/pYm",
                "DGL4cOS",
            ),
        ] {
            assert_eq!(
                decode_stream(&format!("{prefix}{data}#{ops}"), 42).unwrap(),
                expected
            );
        }
        let mut data = b"abcdefghijklmnopqrstuvwxyz".to_vec();
        shuffle(&mut data, 37).unwrap();
        assert_eq!(&data, b"fycnwadlkjboutvxzerpgmishq");
        assert!(decode_stream(&format!("{prefix}not-valid#unknown"), 42).is_err());
    }

    #[test]
    fn account_bound_url_operations_use_native_bigint_math_without_truncating_new_vk_ids() {
        // Golden vectors generated by the first-party BigInt branch in
        // common.1151d726.js module238725, not by this Rust decoder. `s` still
        // uses the distinct JS Number/i32 branch covered by the preceding test.
        let expected = "https://audio.example.test/track/index.m3u8?token=synthetic";
        for (viewer, data, operations) in [
            (
                42,
                "ChbOzgvZp21HB3qUzweUAxH1Ahr0C3rRlMLLB3rUBc9LDc8Vl3nOBwvPywnUztHKExiZDt1REhrUyZ0=",
                "AqSZnW==",
            ),
            (
                3_000_000_001,
                "DgTLDgG4zhnUywLUCgvLCY5PCMf1Bc94Dc5TB3LWAs8VyZ9OmZP4DgvZDhrLy2qVBNvHps50zw1OA28=",
                "AqSXnW==",
            ),
            (
                4_294_967_301,
                "Ac8VBw1WC3HOzhrOC3j5Axn4zwfOlI9LDdnPogXLyw9OpZ1OAwnRBI46BMfWB3vOBNvLyY50zwrLl2S=",
                "AqS3mW==",
            ),
            (
                9_007_199_254_740_991,
                "AgvWl29Ol3rLlI9KDhHZpw55C2vHl2vZm29Oyw5TDwT1y3bOAwLOBI46BgLLlMrLCMnHp3H0Dg1OogS=",
                "AqSTmty=",
            ),
            (
                42,
                "AgvUDgvTEhbVy2rZy3i6Dgv5lI9Ol3nVCgLOptm4DhmVDwuVyw54DgfRBhq/zwqUAxvUys50zw1PA3q=",
                "AqS5mda3mtK5mJuOnZqWotKZ",
            ),
        ] {
            let data = data.trim_end_matches('=');
            let operations = operations.trim_end_matches('=');
            let url =
                format!("https://vk.ru/mp3/audio_api_unavailable.mp3?extra={data}#{operations}");
            assert_eq!(
                decode_stream(&url, viewer).unwrap(),
                expected,
                "viewer={viewer}"
            );
        }
        let mut legacy = decode_vk_base64(
            "DgTLDgG4zhnUywLUCgvLCY5PCMf1Bc94Dc5TB3LWAs8VyZ9OmZP4DgvZDhrLy2qVBNvHps50zw1OA28=",
        )
        .unwrap();
        shuffle(&mut legacy, i64::from(17_i32 ^ 3_000_000_001_u32 as i32)).unwrap();
        assert_ne!(
            String::from_utf8_lossy(&legacy),
            expected,
            "The old 32-bit path must expose the regression"
        );
    }

    #[test]
    fn cached_resolution_waits_for_initial_verification_and_can_be_canceled_without_http() {
        let client = WebAudioClient::synthetic();
        let worker_client = client.clone();
        let worker =
            thread::spawn(move || worker_client.resolve_cached((42, 7), &AtomicBool::new(false)));
        thread::sleep(Duration::from_millis(30));
        {
            let mut state = client.state.lock().unwrap();
            state.verified_owner = Some(42);
            state.generation = state.generation.wrapping_add(1);
            state.streams.insert(
                (42, 7),
                StreamInfo {
                    reload_id: None,
                    original_url: Some(Zeroizing::new("https://cdn.example.test/test.mp3".into())),
                    ..Default::default()
                },
            );
        }
        assert_eq!(
            worker.join().unwrap().unwrap(),
            "https://cdn.example.test/test.mp3"
        );
        client.reset_verification().unwrap();
        let worker_client = client.clone();
        let flag = Arc::new(AtomicBool::new(false));
        let worker_flag = flag.clone();
        let worker = thread::spawn(move || worker_client.resolve_cached((42, 7), &worker_flag));
        flag.store(true, Ordering::Release);
        assert_eq!(worker.join().unwrap(), Err(WebAudioError::Canceled));
    }

    #[test]
    fn vk_mix_settings_and_tuning_follow_the_web_player_format() {
        let settings = parse_mix_settings(
            &json!({"response":{"settings":{
            "title":"Настроить VK Микс","subtitle":"","multi_select":false,
            "mix_categories":[
                {"id":"mood","title":"Настроение","type":"pictured_button_horizontal_group","options":[
                    {"id":"happy","title":"Радостно","icon":"https://images.example.test/a.json"},
                    {"id":"sad","title":"Грустно","icon":"http://insecure.example.test/b.json","selected":true}]},
                {"id":"language","title":"Язык","type":"button_horizontal_group","options":[
                    {"id":"ru","title":"Русский","icon":"https://images.example.test/ignored.json"},
                    {"id":"","title":"Broken"}]},
                {"id":"empty","title":"Empty","options":[]},
                {"id":"activity","title":"","options":[{"id":"workout","title":"Workout"}]},
                {"id":"other","options":[{"id":"games","title":"Games"}]}
            ]}}})
            .to_string(),
        )
        .unwrap();
        assert_eq!(settings.title, "Настроить VK Микс");
        assert_eq!(
            settings
                .categories
                .iter()
                .map(|category| (
                    category.id.as_str(),
                    category.pictured,
                    category.options.len()
                ))
                .collect::<Vec<_>>(),
            [("mood", true, 2), ("language", false, 1)]
        );
        assert_eq!(
            settings.categories[0].options[0].icon_url.as_deref(),
            Some("https://images.example.test/a.json")
        );
        assert_eq!(settings.categories[0].options[1].icon_url, None);
        assert_eq!(settings.categories[1].options[0].icon_url, None);
        assert!(settings.categories[0].options[1].selected);
        assert!(!settings.categories[0].options[0].selected);
        assert_eq!(
            parse_mix_settings(r#"{"response":{"settings":null}}"#).unwrap(),
            MixSettings::default()
        );
        assert_eq!(
            parse_mix_settings(r#"{"error":{"error_code":5}}"#),
            Err(WebAudioError::TokenExpired)
        );
        let tuning = MixTuning {
            mix_id: "common".into(),
            id: 1_234_567_890_123,
            choices: vec![
                ("mood".into(), "sad".into()),
                ("language".into(), "ru".into()),
            ],
        };
        let options: Value = serde_json::from_str(&tuning.options()).unwrap();
        assert_eq!(
            options,
            json!({"id":1_234_567_890_123_u64,"mood":["sad"],"language":["ru"]})
        );
    }

    #[test]
    fn accepting_a_fresh_profile_discards_old_pagination_and_stream_credentials() {
        let client = WebAudioClient::synthetic();
        {
            let mut state = client.state.lock().unwrap();
            state.verified_owner = Some(99);
            state.streams.insert(
                (99, 1),
                StreamInfo {
                    reload_id: Some(Zeroizing::new("synthetic-hash".into())),
                    original_url: None,
                    ..Default::default()
                },
            );
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(99, 1)],
                previous_source: MixSource::Personal,
            });
        }
        client.reset_verification().unwrap();
        assert!(client.state.lock().unwrap().verified_owner.is_none());
        client.accept_profile(42).unwrap();
        let state = client.state.lock().unwrap();
        assert_eq!(state.verified_owner, Some(42));
        assert!(state.streams.is_empty());
        assert!(state.mix.is_none());
    }

    #[test]
    fn mix_parses_real_api_audio_batches_and_never_accepts_home_as_a_mix() {
        let track = json!({
            "id":1001,"owner_id":-7,"title":"A &amp; B","artist":"Performer","duration":180,
            "url":"https://audio.example.test/current.mp3",
            "album":{"thumb":{"photo_300":"https://images.example.test/album.jpg"}}
        });
        let response = json!({"response":[track.clone(),track]}).to_string();
        let (tracks, streams) = parse_mix_page(&response).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].key(), (-7, 1001));
        assert_eq!(tracks[0].title, "A & B");
        assert!(streams[&(-7, 1001)].original_url.is_some());
        assert!(parse_mix_page(r#"{"response":[]}"#).unwrap().0.is_empty());
        let home = json!({"payload":[0,["",{"playlist":{"type":"playlist","list":[[1001, -7, "", "Track"]]}}]]}).to_string();
        assert!(matches!(parse_mix_page(&home), Err(WebAudioError::Format)));
        assert!(matches!(
            parse_mix_page(r#"{"error":{"error_code":5}}"#),
            Err(WebAudioError::TokenExpired)
        ));
        assert!(matches!(
            parse_mix_page(r#"{"error":{"error_code":15}}"#),
            Err(WebAudioError::Rejected)
        ));
    }

    #[test]
    fn mix_rejects_another_account_or_cancellation_before_touching_library_state() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.streams.insert(
                (42, 1),
                StreamInfo {
                    reload_id: Some(Zeroizing::new("existing".into())),
                    original_url: None,
                    ..Default::default()
                },
            );
        }
        let canceled = AtomicBool::new(false);
        assert!(matches!(
            client.vk_mix(99, &canceled),
            Err(WebAudioError::WrongAccount)
        ));
        canceled.store(true, Ordering::Release);
        assert!(matches!(
            client.vk_mix(42, &canceled),
            Err(WebAudioError::Canceled)
        ));
        let state = client.state.lock().unwrap();
        assert!(state.streams.contains_key(&(42, 1)));
        assert!(state.mix.is_none());
    }
}

#[cfg(test)]
mod playlist_tests {
    use super::*;
    use serde_json::json;

    fn playlist(owner: i64, id: i64) -> Value {
        json!({
            "owner_id":owner,"id":id,"title":"Road &amp; Sea","count":0,
            "access_key":"synthetic-access-key",
            "description":"<b>Saved</b> &amp; followed",
            "photo":{"photo_300":"https://images.example.test/playlist.jpg"}
        })
    }

    #[test]
    fn own_library_playlists_keep_order_and_followed_reference_identity() {
        let response = json!({"count":3,"items":[
            playlist(42, 8), playlist(-99, 3), playlist(42, 8)
        ]});
        let page = parse_user_playlists(&response).unwrap();
        assert_eq!(page.total, Some(3));
        assert_eq!(page.received, 3);
        assert_eq!(
            page.items
                .iter()
                .map(|item| (item.album.owner_id, item.album.id))
                .collect::<Vec<_>>(),
            [(42, 8), (-99, 3)]
        );
        let followed = &page.items[1];
        assert_eq!(followed.album.title, "Road & Sea");
        assert_eq!(
            followed.album.access_key.as_deref(),
            Some("synthetic-access-key")
        );
        assert_eq!(
            followed.album.cover_url.as_deref(),
            Some("https://images.example.test/playlist.jpg")
        );
        assert_eq!(followed.subtitle, "Saved & followed");
        assert_eq!(followed.track_count, Some(0));
    }

    #[test]
    fn library_collection_types_and_creators_come_from_vk_metadata() {
        let value = serde_json::json!({"count":3,"items":[
            {"id":1,"owner_id":-20,"title":"Release","type":1,"permissions":{"edit":true},"main_artists":[{"id":"first","name":"First"},{"id":"second","name":"Second"}]},
            {"id":2,"owner_id":42,"title":"Mine","type":0,"album_type":0,"permissions":{"edit":true}},
            {"id":3,"owner_id":42,"title":"Saved copy","original":{"playlist_id":7,"owner_id":-99}}
        ],"profiles":[{"id":42,"first_name":"Current","last_name":"User"}],"groups":[{"id":99,"name":"Publisher"}]});
        let page = parse_user_playlists(&value).unwrap();
        assert_eq!(page.items[0].kind, CollectionKind::Album);
        assert_eq!(page.items[0].byline, "First, Second");
        assert!(!page.items[0].can_add_tracks);
        assert_eq!(page.items[1].kind, CollectionKind::Playlist);
        assert_eq!(page.items[1].byline, "Current User");
        assert!(page.items[1].can_add_tracks);
        assert_eq!(page.items[2].byline, "Publisher");
    }

    #[test]
    fn library_singles_and_eps_keep_their_release_kind() {
        let value = serde_json::json!({"count":3,"items":[
            {"id":1,"owner_id":-20,"title":"One","type":1,"album_type":"single"},
            {"id":2,"owner_id":-20,"title":"Few","type":1,"album_type":"ep"},
            {"id":3,"owner_id":-20,"title":"Long","type":1,"album_type":"main"}
        ]});
        let page = parse_user_playlists(&value).unwrap();
        let kinds: Vec<_> = page.items.iter().map(|item| item.release).collect();
        use crate::vk::artist_releases::Kind;
        assert_eq!(kinds, [Kind::Single, Kind::Ep, Kind::Album]);
        assert!(
            page.items
                .iter()
                .all(|item| item.kind == CollectionKind::Album)
        );
    }

    #[test]
    fn empty_library_is_valid_and_optional_fields_remain_optional() {
        let page = parse_user_playlists(&json!({"count":0,"items":[]})).unwrap();
        assert_eq!(page.total, Some(0));
        assert_eq!(page.received, 0);
        assert!(page.items.is_empty());
        let page = parse_user_playlists(&json!({"items":[{
            "owner_id":42,"id":1,"title":"A playlist"
        }]}))
        .unwrap();
        assert_eq!(page.total, None);
        assert_eq!(page.items[0].track_count, None);
        assert!(page.items[0].subtitle.is_empty());
    }

    #[test]
    fn pagination_addresses_requested_slots_when_vk_omits_hidden_playlists() {
        let items: Vec<_> = (1..=35).map(|id| playlist(42, id)).collect();
        let page = parse_user_playlists(&json!({"count":38,"items":items})).unwrap();
        assert_eq!(page.received, 35);
        assert_eq!(page.next_offset(0), None);
        let items: Vec<_> = (1..=98).map(|id| playlist(42, id)).collect();
        let page = parse_user_playlists(&json!({"count":206,"items":items})).unwrap();
        assert_eq!(page.next_offset(0), Some(100));
        assert_eq!(page.next_offset(100), Some(200));
        assert_eq!(page.next_offset(200), None);
    }

    #[test]
    fn invalid_library_shapes_and_references_fail_instead_of_becoming_recommendations() {
        for response in [
            json!({}),
            json!({"items":{}}),
            json!({"count":-1,"items":[]}),
            json!({"count":"3","items":[]}),
            json!({"items":[{"owner_id":0,"id":1,"title":"Invalid"}]}),
            json!({"items":[{"owner_id":42,"id":0,"title":"Invalid"}]}),
            json!({"items":[{"owner_id":42,"id":1,"title":""}]}),
            json!({"items":[{"owner_id":42,"id":1}]}),
        ] {
            assert!(matches!(
                parse_user_playlists(&response),
                Err(WebAudioError::Format)
            ));
        }
        assert!(matches!(
            parse_user_playlists(&json!({"items":vec![playlist(42, 1);101]})),
            Err(WebAudioError::TooLarge)
        ));
    }

    #[test]
    fn canceled_or_wrong_owner_playlist_requests_preserve_library_and_mix_state() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.streams.insert(
                (42, 7),
                StreamInfo {
                    reload_id: None,
                    original_url: Some(Zeroizing::new(
                        "https://audio.example.test/track.mp3".into(),
                    )),
                    ..Default::default()
                },
            );
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(42, 7)],
                previous_source: MixSource::Personal,
            });
        }
        assert!(matches!(
            client.playlists(42, &AtomicBool::new(true)),
            Err(WebAudioError::Canceled)
        ));
        assert!(matches!(
            client.playlists(99, &AtomicBool::new(false)),
            Err(WebAudioError::WrongAccount)
        ));
        let state = client.state.lock().unwrap();
        assert_eq!(state.streams.len(), 1);
        assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(42, 7)]);
    }
}

#[cfg(test)]
mod library_count_tests {
    use super::*;
    use serde_json::json;

    fn client() -> WebAudioClient {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        client
    }

    #[test]
    fn total_query_reads_one_native_row_without_advancing_library_or_mix() {
        let client = client();
        let canceled = AtomicBool::new(false);
        let count = client
            .library_count_request(42, &canceled, |_, params| {
                assert_eq!(
                    params,
                    vec![
                        ("owner_id", "42".into()),
                        ("count", "1".into()),
                        ("offset", "0".into())
                    ]
                );
                assert!(client.state.try_lock().is_ok());
                Ok(json!({"count":638,"items":[{"id":1}]}))
            })
            .unwrap();
        assert_eq!(count, 638);
        let state = client.state.lock().unwrap();
        assert!(state.streams.is_empty() && state.mix.is_none());
    }

    #[test]
    fn total_queries_reject_malformed_counts_cancellation_and_a_changed_account_generation() {
        let client = client();
        let canceled = AtomicBool::new(false);
        for value in [
            json!({}),
            json!({"count":null}),
            json!({"count":-1}),
            json!({"count":"638"}),
            json!({"count":1.5}),
        ] {
            assert!(matches!(
                client.library_count_request(42, &canceled, |_, _| Ok(value)),
                Err(WebAudioError::Format)
            ));
        }
        assert!(matches!(
            client.library_count_request(43, &canceled, |_, _| panic!(
                "Wrong account must stop before network"
            )),
            Err(WebAudioError::WrongAccount)
        ));
        canceled.store(true, Ordering::Release);
        assert!(matches!(
            client.library_count_request(42, &canceled, |_, _| panic!(
                "Canceled request must stop before network"
            )),
            Err(WebAudioError::Canceled)
        ));
        canceled.store(false, Ordering::Release);
        assert!(matches!(
            client.library_count_request(42, &canceled, |_, _| {
                client.state.lock().unwrap().generation += 1;
                Ok(json!({"count":638}))
            }),
            Err(WebAudioError::Unverified)
        ));
    }

    #[test]
    #[ignore = "requires a saved VK Fast session; reads count metadata only"]
    fn native_library_total_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .expect("saved VK session");
        let client = WebAudioClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let page = client.page(profile.id, 0).unwrap();
        let native = client
            .library_count(profile.id, &AtomicBool::new(false))
            .unwrap();
        println!(
            "library total: native={}, first_page_total={:?}, first_page_rows={}",
            native,
            page.count,
            page.items.len()
        );
        assert_eq!(page.count, Some(native));
        assert!(native >= page.items.len());
    }

    #[test]
    fn track_access_key_returns_valid_alphanumeric_keys_and_survives_reload() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let generation = client.state.lock().unwrap().generation;
        let canceled = AtomicBool::new(false);
        let raw = json!({
            "count": 2,
            "items": [
                {
                    "owner_id": 42,
                    "id": 101,
                    "title": "Uploaded",
                    "artist": "User",
                    "duration": 90,
                    "access_key": "0123456789abcdef12",
                    "url": "https://cdn.example.test/a.mp3"
                },
                {
                    "owner_id": 42,
                    "id": 102,
                    "title": "Bad key",
                    "artist": "User",
                    "duration": 90,
                    "access_key": "bad_key-with-punct",
                    "url": "https://cdn.example.test/b.mp3"
                }
            ]
        });
        let (_, streams) = parse_audio_get_page(&raw, 0).unwrap();
        client
            .commit_home_streams(42, generation, streams, &canceled)
            .unwrap();
        assert_eq!(
            client.track_access_key((42, 101)).as_deref(),
            Some("0123456789abcdef12")
        );
        assert_eq!(client.track_access_key((42, 102)), None);
        assert_eq!(client.track_access_key((42, 999)), None);

        // Reload metadata without access_key must preserve the known access_key.
        let reload_row = json!({
            "owner_id": 42,
            "id": 101,
            "url": "https://cdn.example.test/a-fresh.mp3"
        });
        client
            .commit_reload_metadata(42, generation, (42, 101), &reload_row)
            .unwrap();
        assert_eq!(
            client.track_access_key((42, 101)).as_deref(),
            Some("0123456789abcdef12")
        );
    }
}

#[cfg(test)]
mod track_mix_tests {
    use super::*;
    use serde_json::json;

    fn client() -> WebAudioClient {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let mut state = client.state.lock().unwrap();
        state.mix = Some(MixSession {
            token: Zeroizing::new("synthetic-token".into()),
            expires: now() + 3600,
            api_host: "web.api.vk.ru",
            previous_batch: Vec::new(),
            previous_source: MixSource::Personal,
        });
        drop(state);
        client
    }

    fn batch(ids: &[i64]) -> Zeroizing<String> {
        Zeroizing::new(
            json!({"response": ids.iter().map(|id| json!({
            "owner_id":-7,"id":id,"title":"Track","artist":"Artist","duration":180,
            "url":"https://audio.example.test/stream.mp3"
        })).collect::<Vec<_>>()})
            .to_string(),
        )
    }

    #[test]
    fn native_track_mix_uses_entity_identity_and_source_specific_continuations_without_changing_library()
     {
        let client = client();
        let canceled = AtomicBool::new(false);
        let seed = MixSource::Track((-9, 11));
        let page = client
            .stream_mix_request(42, seed, &canceled, |session, params| {
                assert!(session.previous_batch.is_empty());
                assert_eq!(
                    params,
                    vec![
                        ("mix_id", "track_mix".into()),
                        ("entity_id", "-9_11".into())
                    ]
                );
                Ok(batch(&[101]))
            })
            .unwrap();
        assert!(page.has_more);
        assert_eq!(page.tracks[0].key(), (-7, 101));
        assert!(page.tracks[0].url.is_none());
        client
            .stream_mix_request(42, seed, &canceled, |session, params| {
                assert_eq!(session.previous_batch, [(-7, 101)]);
                assert_eq!(params, seed.params());
                Ok(batch(&[102]))
            })
            .unwrap();
        // A new source may legitimately begin with the preceding source's last
        // batch; that must not be rejected as a stuck remote continuation.
        client
            .stream_mix_request(42, MixSource::Personal, &canceled, |session, params| {
                assert!(session.previous_batch.is_empty());
                assert_eq!(params, vec![("mix_id", "vk_mix".into())]);
                Ok(batch(&[102]))
            })
            .unwrap();
        client
            .stream_mix_request(42, MixSource::Track((42, 12)), &canceled, |session, _| {
                assert!(session.previous_batch.is_empty());
                Ok(batch(&[102]))
            })
            .unwrap();
        let state = client.state.lock().unwrap();

        assert!(state.streams[&(-7, 101)].original_url.is_some());
        assert!(state.mix.as_ref().unwrap().previous_source == MixSource::Track((42, 12)));
    }

    #[test]
    fn a_batch_vk_repeats_once_is_asked_again_and_the_next_one_plays() {
        let client = client();
        let canceled = AtomicBool::new(false);
        client
            .stream_mix_request(42, MixSource::Personal, &canceled, |_, _| Ok(batch(&[101])))
            .unwrap();
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let page = client
            .stream_mix_request(42, MixSource::Personal, &canceled, |_, _| {
                let first = asked.fetch_add(1, Ordering::Relaxed) == 0;
                Ok(batch(if first { &[101] } else { &[102] }))
            })
            .unwrap();
        assert_eq!(asked.load(Ordering::Relaxed), 2);
        assert_eq!(page.tracks[0].key(), (-7, 102));
        assert!(page.has_more);
    }

    #[test]
    fn repeated_same_mix_batch_fails_without_committing_it_and_empty_mix_is_not_a_library_fallback()
    {
        let client = client();
        let canceled = AtomicBool::new(false);
        let seed = MixSource::Track((-9, 11));
        client
            .stream_mix_request(42, seed, &canceled, |_, _| Ok(batch(&[101])))
            .unwrap();
        let asked = std::sync::atomic::AtomicUsize::new(0);
        assert!(matches!(
            client.stream_mix_request(42, seed, &canceled, |_, _| {
                asked.fetch_add(1, Ordering::Relaxed);
                Ok(batch(&[101]))
            }),
            Err(WebAudioError::Pagination)
        ));
        assert_eq!(asked.load(Ordering::Relaxed), MIX_ASKS);
        let empty = client
            .stream_mix_request(42, seed, &canceled, |_, _| Ok(batch(&[])))
            .unwrap();
        assert!(empty.tracks.is_empty() && !empty.has_more);
    }

    #[test]
    fn track_mix_rejects_bad_identities_cancellation_wrong_accounts_and_stale_generation() {
        let client = client();
        for seed in [(0, 1), (42, 0), (i64::MIN, 1), (-7, -1)] {
            assert!(matches!(
                client.track_mix(42, seed, &AtomicBool::new(false)),
                Err(WebAudioError::Format)
            ));
        }
        let seed = MixSource::Track((-9, 11));
        assert!(matches!(
            client.stream_mix_request(99, seed, &AtomicBool::new(false), |_, _| panic!(
                "wrong account reached network"
            )),
            Err(WebAudioError::WrongAccount)
        ));
        assert!(matches!(
            client.stream_mix_request(42, seed, &AtomicBool::new(true), |_, _| panic!(
                "canceled request reached network"
            )),
            Err(WebAudioError::Canceled)
        ));
        let canceled = AtomicBool::new(false);
        assert!(matches!(
            client.stream_mix_request(42, seed, &canceled, |_, _| {
                canceled.store(true, Ordering::Release);
                Ok(batch(&[101]))
            }),
            Err(WebAudioError::Canceled)
        ));
        assert!(client.state.lock().unwrap().streams.is_empty());
        assert!(
            client
                .state
                .lock()
                .unwrap()
                .mix
                .as_ref()
                .unwrap()
                .previous_batch
                .is_empty()
        );
        let fresh = super::track_mix_tests::client();
        assert!(matches!(
            fresh.stream_mix_request(42, seed, &AtomicBool::new(false), |_, _| {
                fresh.accept_profile(42).unwrap();
                Ok(batch(&[101]))
            }),
            Err(WebAudioError::Unverified)
        ));
        assert!(fresh.state.lock().unwrap().streams.is_empty());
        assert!(fresh.state.lock().unwrap().mix.is_none());
    }

    fn profile(id: i64) -> Profile {
        Profile {
            id,
            first_name: "Updated".into(),
            last_name: "Viewer".into(),
            avatar_url: None,
        }
    }

    #[test]
    fn refreshing_the_same_viewer_preserves_radio_and_prefetched_foreign_audio_through_library_rebase()
     {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        {
            let mut state = client.state.lock().unwrap();
            let mix = state.mix.as_mut().unwrap();
            mix.previous_source = MixSource::Track((-9, 11));
            mix.previous_batch = vec![(-7, 101)];
            state.streams.insert(
                (-7, 101),
                StreamInfo {
                    original_url: Some(Zeroizing::new(
                        "https://audio.example.test/radio.mp3".into(),
                    )),
                    ..Default::default()
                },
            );
        }
        let refreshed = client
            .refresh_profile_request(42, || Ok(profile(42)))
            .unwrap();
        assert_eq!(refreshed.display_name(), "Updated Viewer");
        {
            let state = client.state.lock().unwrap();
            assert_eq!(state.generation, generation);
            assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(-7, 101)]);
        }
        let canceled = AtomicBool::new(false);
        let (page, streams) = parse_audio_get_page(
            &json!({"count":1,"items":[{"id":9,"owner_id":42,"title":"Library track","artist":"Artist","duration":180,"url":"https://audio.example.test/library.mp3"}]}),
            0,
        )
        .unwrap();
        client
            .commit_home_streams(42, generation, streams, &canceled)
            .unwrap();
        assert_eq!(page.items.len(), 1);
        let state = client.state.lock().unwrap();
        assert_eq!(state.generation, generation);

        assert!(state.streams[&(-7, 101)].original_url.is_some());
        assert!(state.streams[&(42, 9)].original_url.is_some());
        assert!(state.mix.as_ref().unwrap().previous_source == MixSource::Track((-9, 11)));
        assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(-7, 101)]);
    }

    #[test]
    fn viewer_refresh_preserves_existing_music_on_network_error_and_verifies_an_initial_client() {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        assert!(matches!(
            client.refresh_profile_request(42, || Err(WebAudioError::Network)),
            Err(WebAudioError::Network)
        ));
        {
            let state = client.state.lock().unwrap();
            assert_eq!(state.generation, generation);
            assert_eq!(state.verified_owner, Some(42));
            assert!(state.mix.is_some());
        }
        client.reset_verification().unwrap();
        let generation = client.state.lock().unwrap().generation;
        assert_eq!(
            client
                .refresh_profile_request(42, || Ok(profile(42)))
                .unwrap()
                .id,
            42
        );
        let state = client.state.lock().unwrap();
        assert_eq!(state.verified_owner, Some(42));
        assert!(state.generation > generation);
        assert!(state.mix.is_none() && state.streams.is_empty());
    }

    #[test]
    fn checks_during_a_pause_keep_it_and_checks_right_after_one_double_it() {
        hold_vk_for(None);
        note_challenge();
        let first = with_hold(|slot| *slot).flatten().unwrap();
        assert_eq!(first.strikes, 1);
        // Requests already on their way when the pause began.
        note_challenge();
        let same = with_hold(|slot| *slot).flatten().unwrap();
        assert_eq!((same.strikes, same.until), (1, first.until));
        // The pause is over and VK still sends the app to its check.
        with_hold(|slot| {
            *slot = Some(Hold {
                until: Instant::now() - Duration::from_secs(1),
                strikes: 1,
            })
        });
        assert_eq!(vk_hold_left(), None);
        note_challenge();
        assert_eq!(with_hold(|slot| *slot).flatten().unwrap().strikes, 2);
        assert!(vk_hold_left().unwrap() > HOLD_FIRST);
        assert_eq!(hold_length(1), HOLD_FIRST);
        assert_eq!(hold_length(2), HOLD_FIRST * 2);
        assert_eq!(hold_length(40), HOLD_LONGEST);
        hold_vk_for(None);
    }

    #[test]
    fn requests_held_back_during_a_pause_report_a_temporary_failure() {
        assert_eq!(
            network(crate::vk::vk_http::Error::held()),
            WebAudioError::Temporary
        );
    }

    #[test]
    fn api_flood_and_captcha_codes_activate_vk_hold_and_stop_retries() {
        for code in [9, 14, 29] {
            hold_vk_for(None);
            let payload = format!(r#"{{"error":{{"error_code":{code}}}}}"#);
            assert_eq!(detail_response(&payload), Err(WebAudioError::Temporary));
            assert!(
                vk_hold_left().is_some(),
                "error_code={code} must start vk hold"
            );
        }
        // An active hold prevents detail_request_with from sleeping and retrying.
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let mut calls = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "audio.getById",
            &AtomicBool::new(false),
            || panic!("cached key stays valid"),
            |_| {
                calls += 1;
                Err(WebAudioError::Temporary)
            },
        );
        assert_eq!(result, Err(WebAudioError::Temporary));
        assert_eq!(calls, 1, "active vk_hold must stop read retry loop");
        hold_vk_for(None);
    }

    #[test]
    fn expired_music_requests_sign_out_only_after_the_viewer_page_confirms_it() {
        let client = client();
        assert_eq!(
            client.confirm_expired(42, WebAudioError::Network),
            WebAudioError::Network
        );
        // The session is alive: keep it and restore a verification that a
        // failed refresh invalidated.
        client.reset_verification().unwrap();
        assert_eq!(
            client.confirm_expired_request(42, || Ok(profile(42))),
            WebAudioError::Temporary
        );
        assert_eq!(client.state.lock().unwrap().verified_owner, Some(42));
        for (fetched, expected) in [
            (Err(WebAudioError::Unverified), WebAudioError::Temporary),
            (Err(WebAudioError::Temporary), WebAudioError::Temporary),
            (Err(WebAudioError::Timeout), WebAudioError::Timeout),
            (Err(WebAudioError::Expired), WebAudioError::Expired),
            (Err(WebAudioError::NoSession), WebAudioError::NoSession),
            (Ok(profile(99)), WebAudioError::WrongAccount),
        ] {
            assert_eq!(client.confirm_expired_request(42, || fetched), expected);
        }
        client.accept_profile(99).unwrap();
        assert_eq!(
            client.confirm_expired_request(42, || Ok(profile(42))),
            WebAudioError::WrongAccount
        );
    }

    #[test]
    fn viewer_refresh_invalidates_an_account_change_but_cannot_erase_a_fresh_generation() {
        for error in [None, Some(WebAudioError::Expired)] {
            let client = client();
            let generation = client.state.lock().unwrap().generation;
            let result = client.refresh_profile_request(42, || match error.clone() {
                Some(error) => Err(error),
                None => Ok(profile(99)),
            });
            assert_eq!(
                result.err(),
                Some(error.unwrap_or(WebAudioError::WrongAccount))
            );
            let state = client.state.lock().unwrap();
            assert!(
                state.verified_owner.is_none() && state.mix.is_none() && state.streams.is_empty()
            );
            assert!(state.generation > generation);
        }
        let mismatch = client();
        assert!(matches!(
            mismatch
                .refresh_profile_request(99, || panic!("mismatched caller must stop before HTTP")),
            Err(WebAudioError::WrongAccount)
        ));
        assert!(mismatch.state.lock().unwrap().verified_owner.is_none());
        let stale = client();
        let result = stale.refresh_profile_request(42, || {
            stale.accept_profile(99).unwrap();
            Ok(profile(42))
        });
        assert_eq!(result.err(), Some(WebAudioError::Unverified));
        assert_eq!(stale.state.lock().unwrap().verified_owner, Some(99));
    }

    #[test]
    #[ignore = "requires a saved VK Fast session; only fetches music recommendations"]
    fn native_track_mix_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .unwrap();
        let client = WebAudioClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let first = client.page(profile.id, 0).unwrap();
        let seed = first
            .items
            .iter()
            .find(|track| !track.artists.is_empty())
            .or_else(|| first.items.first())
            .unwrap();
        let canceled = AtomicBool::new(false);
        let mix = client.track_mix(profile.id, seed.key(), &canceled).unwrap();
        let next = client.track_mix(profile.id, seed.key(), &canceled).unwrap();
        println!(
            "track mix recommendations: first={}, next={}, has_more={}, next_has_more={}",
            mix.tracks.len(),
            next.tracks.len(),
            mix.has_more,
            next.has_more
        );
        assert!(!mix.tracks.is_empty());
        client.resolve(mix.tracks[0].key()).unwrap();
        println!("track mix first stream resolved without playback");
    }
}

#[cfg(test)]
mod library_action_tests {
    use super::*;
    use serde_json::json;

    fn client() -> WebAudioClient {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(42, 3)],
                previous_source: MixSource::Personal,
            });
        }
        client
    }

    #[test]
    fn rejected_music_key_refreshes_once_without_losing_the_verified_account_or_cursor() {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let mut replacement = client.state.lock().unwrap().mix.clone().unwrap();
        replacement.token = Zeroizing::new("replacement-key".into());
        let mut fetched = 0;
        let mut requested = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "audio.get",
            &AtomicBool::new(false),
            || {
                fetched += 1;
                Ok(replacement.clone())
            },
            |session| {
                requested += 1;
                if requested == 1 {
                    Err(WebAudioError::TokenExpired)
                } else {
                    assert_eq!(session.token.as_str(), "replacement-key");
                    Ok(json!({"items":[]}))
                }
            },
        );
        assert_eq!(result.unwrap(), json!({"items":[]}));
        assert_eq!((fetched, requested), (1, 2));
        let state = client.state.lock().unwrap();
        assert_eq!(state.verified_owner, Some(42));
        assert_eq!(state.generation, generation);
        assert_eq!(
            state.mix.as_ref().unwrap().token.as_str(),
            "replacement-key"
        );
    }

    #[test]
    fn too_many_requests_waits_and_retries_reads_but_never_writes() {
        assert_eq!(
            detail_response(r#"{"error":{"error_code":6}}"#),
            Err(WebAudioError::Temporary)
        );
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let mut requested = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "catalog.getAudioArtist",
            &AtomicBool::new(false),
            || panic!("the cached key stays valid"),
            |_| {
                requested += 1;
                if requested < 3 {
                    Err(WebAudioError::Temporary)
                } else {
                    Ok(json!({"items":[]}))
                }
            },
        );
        assert_eq!(result.unwrap(), json!({"items":[]}));
        assert_eq!(requested, 3);

        let mut writes = 0;
        let result = client.detail_request_with(
            42,
            generation,
            "audio.add",
            &AtomicBool::new(false),
            || panic!("the cached key stays valid"),
            |_| {
                writes += 1;
                Err(WebAudioError::Temporary)
            },
        );
        assert_eq!(result, Err(WebAudioError::Temporary));
        assert_eq!(writes, 1, "a write is never repeated");
    }

    #[test]
    fn late_key_rejection_cannot_erase_concurrently_refreshed_credentials() {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let mut requested = 0;
        client
            .detail_request_with(
                42,
                generation,
                "audio.getPlaylists",
                &AtomicBool::new(false),
                || panic!("The concurrent refresh must be reused"),
                |session| {
                    requested += 1;
                    if requested == 1 {
                        let mut replacement = session.clone();
                        replacement.token = Zeroizing::new("concurrent-key".into());
                        replacement.previous_batch = vec![(42, 19)];
                        client.state.lock().unwrap().mix = Some(replacement);
                        Err(WebAudioError::TokenExpired)
                    } else {
                        assert_eq!(session.token.as_str(), "concurrent-key");
                        assert_eq!(session.previous_batch, [(42, 19)]);
                        Ok(json!([]))
                    }
                },
            )
            .unwrap();
        assert_eq!(requested, 2);
    }

    #[test]
    fn key_refresh_is_bounded_and_never_repeats_a_mutation_or_network_failure() {
        for (method, error, attempts) in [
            ("audio.get", WebAudioError::TokenExpired, 2),
            ("audio.get", WebAudioError::Network, 1),
            ("audio.add", WebAudioError::TokenExpired, 1),
            ("audio.save", WebAudioError::TokenExpired, 1),
            ("audio.editPlaylist", WebAudioError::TokenExpired, 1),
            ("audio.futureMethod", WebAudioError::TokenExpired, 1),
        ] {
            let client = client();
            let generation = client.state.lock().unwrap().generation;
            let replacement = client.state.lock().unwrap().mix.clone().unwrap();
            let mut requested = 0;
            let result = client.detail_request_with(
                42,
                generation,
                method,
                &AtomicBool::new(false),
                || Ok(replacement.clone()),
                |_| {
                    requested += 1;
                    Err(error.clone())
                },
            );
            assert_eq!(result, Err(error));
            assert_eq!(requested, attempts, "{method}");
            let state = client.state.lock().unwrap();
            assert_eq!(state.verified_owner, Some(42));
            assert_eq!(state.generation, generation);
        }
    }

    #[test]
    fn canceled_or_replaced_account_cannot_retry_a_rejected_music_key() {
        for change_account in [false, true] {
            let client = client();
            let generation = client.state.lock().unwrap().generation;
            let canceled = AtomicBool::new(false);
            let result = client.detail_request_with(
                42,
                generation,
                "audio.get",
                &canceled,
                || panic!("A stale request must not refresh credentials"),
                |_| {
                    if change_account {
                        client.accept_profile(99).unwrap();
                    } else {
                        canceled.store(true, Ordering::Release);
                    }
                    Err(WebAudioError::TokenExpired)
                },
            );
            assert_eq!(
                result,
                Err(if change_account {
                    WebAudioError::Unverified
                } else {
                    WebAudioError::Canceled
                })
            );
            assert_eq!(
                client.state.lock().unwrap().verified_owner,
                Some(if change_account { 99 } else { 42 })
            );
        }
    }

    #[test]
    fn api_key_errors_are_distinct_from_website_session_expiration() {
        for code in [5, 27, 28] {
            let response = json!({"error":{"error_code":code}}).to_string();
            assert_eq!(detail_response(&response), Err(WebAudioError::TokenExpired));
            assert!(matches!(
                parse_mix_page(&response),
                Err(WebAudioError::TokenExpired)
            ));
        }
    }

    fn audio(owner: i64, id: i64, release: Option<&str>) -> Value {
        json!({"id":id,"owner_id":owner,"title":"Identical title","artist":"Identical artist",
            "duration":120,"release_audio_id":release})
    }

    /// Opt-in, read-only protocol diagnostic. Prints counts, never account IDs,
    /// track titles, private response bodies, credentials, or request URLs.
    #[test]
    #[ignore = "requires a saved VK Fast session and reads the current catalog"]
    fn native_library_like_counts_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .expect("saved session should be readable")
            .expect("this opt-in diagnostic requires a saved session");
        let client = WebAudioClient::new_token(tokens).expect("saved session should be valid");
        client
            .verify_owner(profile.id)
            .expect("saved account should match VK");
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(profile.id, &canceled).unwrap();
        let native = client
            .detail_request(
                profile.id,
                generation,
                "audio.get",
                vec![
                    ("owner_id", profile.id.to_string()),
                    ("count", "100".into()),
                    ("offset", "0".into()),
                ],
                &canceled,
            )
            .expect("read-only native library request should succeed");
        let (tracks, _) = home_tracks(native["items"].as_array().unwrap()).unwrap();
        let report = |label: &str, tracks: &[Track]| {
            println!(
                "{label}: total={}, own={}, like_true={}, like_false={}, like_missing={}, own_false={}, release_ids={}",
                tracks.len(),
                tracks
                    .iter()
                    .filter(|track| track.owner_id == profile.id)
                    .count(),
                tracks
                    .iter()
                    .filter(|track| track.library_liked == Some(true))
                    .count(),
                tracks
                    .iter()
                    .filter(|track| track.library_liked == Some(false))
                    .count(),
                tracks
                    .iter()
                    .filter(|track| track.library_liked.is_none())
                    .count(),
                tracks
                    .iter()
                    .filter(
                        |track| track.owner_id == profile.id && track.library_liked == Some(false)
                    )
                    .count(),
                tracks
                    .iter()
                    .filter(|track| track.release_key.is_some())
                    .count()
            );
        };
        report("native own library first100", &tracks);
        let legacy = client
            .page_batch(profile.id, 0, 100)
            .expect("read-only website library request should succeed");
        report("legacy own library first100", &legacy.items);
        if let Some(first) = tracks.first() {
            let search = client
                .search(profile.id, &first.title, 0, &canceled)
                .expect("read-only search should succeed");
            report("native search first page", &search.tracks);
            if let Some(liked) = search
                .tracks
                .iter()
                .find(|track| track.library_liked == Some(true))
            {
                let fresh = client
                    .track_metadata(profile.id, liked.key(), &canceled)
                    .expect("read-only original metadata should succeed");
                report("fresh getById saved search source", &[fresh]);
            }
        }
        if let Some(album) = tracks.iter().find_map(|track| track.album.as_ref()) {
            let response = client
                .detail_request(
                    profile.id,
                    generation,
                    "audio.get",
                    vec![
                        ("owner_id", album.owner_id.to_string()),
                        ("playlist_id", album.id.to_string()),
                        ("access_key", album.access_key.clone().unwrap_or_default()),
                        ("count", "100".into()),
                        ("offset", "0".into()),
                    ],
                    &canceled,
                )
                .expect("read-only album request should succeed");
            let (rows, _) = home_tracks(response["items"].as_array().unwrap()).unwrap();
            report("native album first100", &rows);
        }
    }

    #[test]
    fn native_add_returns_owned_identity_and_delete_validates_every_reported_copy() {
        assert_eq!(
            parse_library_add(&json!({"items":[{"new_audio_id":901}]}), 42),
            Ok((42, 901))
        );
        assert_eq!(parse_library_add(&json!(901), 42), Ok((42, 901)));
        for invalid in [
            json!({"items":[]}),
            json!({"items":[{"new_audio_id":0}]}),
            json!(true),
            json!({"items":[{"new_audio_id":3},{"new_audio_id":4}]}),
        ] {
            assert_eq!(parse_library_add(&invalid, 42), Err(WebAudioError::Format));
        }
        assert_eq!(
            parse_library_remove(
                &json!({"audio_ids":["42_901","42_902","42_901"]}),
                42,
                (42, 901)
            ),
            Ok(vec![(42, 901), (42, 902)])
        );
        assert_eq!(
            parse_library_remove(&json!(1), 42, (42, 901)),
            Ok(vec![(42, 901)])
        );
        assert_eq!(
            parse_library_remove(&json!({"audio_ids":["99_901"]}), 42, (42, 901)),
            Err(WebAudioError::WrongAccount)
        );
        for invalid in [
            json!({"audio_ids":[]}),
            json!({"audio_ids":["42_902"]}),
            json!({"audio_ids":["42_901_extra"]}),
            json!(0),
        ] {
            assert_eq!(
                parse_library_remove(&invalid, 42, (42, 901)),
                Err(WebAudioError::Format)
            );
        }
        assert_eq!(parse_library_restore(&json!(1), (42, 901)), Ok((42, 901)));
        assert_eq!(
            parse_library_restore(&json!({"owner_id":42,"id":901}), (42, 901)),
            Ok((42, 901))
        );
        assert_eq!(
            parse_library_restore(&json!({"owner_id":99,"id":901}), (42, 901)),
            Err(WebAudioError::Format)
        );
    }

    #[test]
    fn mutation_transport_uses_source_credentials_and_restores_without_duplicate_add() {
        let client = client();
        let info = stream_info(
            &json!({"access_key":"synthetic_access","track_code":"synthetic/tracking=code"}),
            (-200, 7),
        );
        client.state.lock().unwrap().streams.insert((-200, 7), info);
        let response = client
            .library_action_request(
                42,
                (-200, 7),
                LibraryAction::Add,
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.add");
                    assert_eq!(
                        params,
                        vec![
                            ("audio_id", "7".into()),
                            ("owner_id", "-200".into()),
                            ("access_key", "synthetic_access".into()),
                            ("track_code", "synthetic/tracking=code".into())
                        ]
                    );
                    Ok(json!({"items":[{"new_audio_id":901}]}))
                },
            )
            .unwrap();
        assert_eq!(parse_library_add(&response, 42), Ok((42, 901)));
        client
            .library_action_request(
                42,
                (42, 901),
                LibraryAction::Restore,
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.restore");
                    assert_eq!(
                        params,
                        vec![("audio_id", "901".into()), ("owner_id", "42".into())]
                    );
                    Ok(json!(1))
                },
            )
            .unwrap();
        client
            .library_action_request(
                42,
                (42, 901),
                LibraryAction::Remove,
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.delete");
                    assert_eq!(
                        params,
                        vec![("audio_id", "901".into()), ("owner_id", "42".into())]
                    );
                    Ok(json!({"audio_ids":["42_901"]}))
                },
            )
            .unwrap();
        let state = client.state.lock().unwrap();

        assert_eq!(state.mix.as_ref().unwrap().previous_batch, vec![(42, 3)]);
    }

    #[test]
    fn invalid_account_cancellation_and_stale_session_cannot_commit_library_actions() {
        let client = client();
        for (owner, key, action, canceled, expected) in [
            (
                99,
                (-200, 7),
                LibraryAction::Add,
                false,
                WebAudioError::WrongAccount,
            ),
            (
                42,
                (99, 7),
                LibraryAction::Remove,
                false,
                WebAudioError::WrongAccount,
            ),
            (
                42,
                (99, 7),
                LibraryAction::Restore,
                false,
                WebAudioError::WrongAccount,
            ),
            (
                42,
                (-200, 7),
                LibraryAction::Add,
                true,
                WebAudioError::Canceled,
            ),
            (
                42,
                (-200, 0),
                LibraryAction::Add,
                false,
                WebAudioError::Format,
            ),
        ] {
            assert_eq!(
                client.library_action_request(
                    owner,
                    key,
                    action,
                    &AtomicBool::new(canceled),
                    |_, _, _| panic!("invalid action must not reach HTTP")
                ),
                Err(expected)
            );
        }
        let mut requests = 0;
        assert_eq!(
            client.library_action_request(
                42,
                (-200, 7),
                LibraryAction::Add,
                &AtomicBool::new(false),
                |_, _, _| {
                    requests += 1;
                    Err(WebAudioError::Timeout)
                }
            ),
            Err(WebAudioError::Timeout)
        );
        assert_eq!(requests, 1);
        let canceled = AtomicBool::new(false);
        assert_eq!(
            client.library_action_request(
                42,
                (-200, 7),
                LibraryAction::Add,
                &canceled,
                |_, _, _| {
                    canceled.store(true, Ordering::Release);
                    Ok(json!({"items":[{"new_audio_id":901}]}))
                }
            ),
            Err(WebAudioError::Canceled)
        );
        assert_eq!(
            client.library_action_request(
                42,
                (-200, 7),
                LibraryAction::Add,
                &AtomicBool::new(false),
                |_, _, _| {
                    client.accept_profile(99).unwrap();
                    Ok(json!({"items":[{"new_audio_id":901}]}))
                }
            ),
            Err(WebAudioError::Unverified)
        );
    }

    #[test]
    fn source_delete_checks_fresh_membership_and_returns_only_exact_owned_copies() {
        let client = client();
        let read = std::cell::Cell::new(false);
        let result = client
            .remove_source_from_library_request(
                42,
                (-200, 7),
                &AtomicBool::new(false),
                || {
                    read.set(true);
                    let mut source = audio(-200, 7, None);
                    source["like"] = json!(true);
                    parse_track(&source)
                },
                |_, method, params| {
                    assert!(read.get());
                    assert_eq!(method, "audio.delete");
                    assert_eq!(
                        params,
                        vec![("audio_id", "7".into()), ("owner_id", "-200".into())]
                    );
                    Ok(json!({"audio_ids":["42_901","42_902"]}))
                },
            )
            .unwrap();
        assert_eq!(result, vec![(42, 901), (42, 902)]);
        let state = client.state.lock().unwrap();

        assert_eq!(state.mix.as_ref().unwrap().previous_batch, vec![(42, 3)]);
        assert_eq!(
            parse_library_source_remove(&json!({"audio_ids":["42_901","99_902"]}), 42),
            Err(WebAudioError::WrongAccount)
        );
        assert_eq!(
            parse_library_source_remove(&json!(1), 42),
            Err(WebAudioError::Format)
        );
        assert_eq!(
            parse_library_source_remove(&json!({"audio_ids":[]}), 42),
            Err(WebAudioError::Format)
        );
    }

    #[test]
    fn source_delete_rejects_unknown_or_stale_membership_before_mutation() {
        let client = client();
        let flag = AtomicBool::new(false);
        for like in [None, Some(false)] {
            let mut source = audio(-200, 7, None);
            source["like"] = json!(like);
            assert_eq!(
                client.remove_source_from_library_request(
                    42,
                    (-200, 7),
                    &flag,
                    || parse_track(&source),
                    |_, _, _| panic!("unknown membership cannot mutate")
                ),
                Err(WebAudioError::Rejected)
            );
        }
        assert_eq!(
            client.remove_source_from_library_request(
                99,
                (-200, 7),
                &flag,
                || panic!("wrong account cannot read"),
                |_, _, _| panic!("wrong account cannot mutate")
            ),
            Err(WebAudioError::WrongAccount)
        );
        assert_eq!(
            client.remove_source_from_library_request(
                42,
                (-200, 7),
                &AtomicBool::new(true),
                || panic!("canceled action cannot read"),
                |_, _, _| panic!("canceled action cannot mutate")
            ),
            Err(WebAudioError::Canceled)
        );
        assert_eq!(
            client.remove_source_from_library_request(
                42,
                (-200, 7),
                &flag,
                || {
                    let mut source = audio(-200, 7, None);
                    source["like"] = json!(true);
                    client.accept_profile(99).unwrap();
                    parse_track(&source)
                },
                |_, _, _| panic!("stale session cannot mutate")
            ),
            Err(WebAudioError::Unverified)
        );
    }

    #[test]
    fn legacy_tuple_retains_native_like_release_and_only_volatile_action_credentials() {
        let mut row = json!([7, -200, "", "Song", "Artist", 120]);
        row.as_array_mut().unwrap().resize(27, Value::Null);
        row[12] = json!("{\"like\":true}");
        row[20] = json!("tracking/context");
        row[24] = json!("synthetic_access");
        row[26] = json!("-200_777");
        let track = parse_track(&row).unwrap();
        assert_eq!(track.library_liked, Some(true));
        assert_eq!(track.release_key, Some((-200, 777)));
        let info = stream_info(&row, track.key());
        assert_eq!(
            info.access_key.as_ref().unwrap().as_str(),
            "synthetic_access"
        );
        assert_eq!(info.track_code.as_deref(), Some("tracking/context"));
        let native=parse_track(&json!({"id":7,"owner_id":-200,"title":"Song","artist":"Artist","duration":120,"like":false,"release_audio_id":"-200_777"})).unwrap();
        assert_eq!(native.library_liked, Some(false));
        assert_eq!(native.release_key, Some((-200, 777)));
    }
}

#[cfg(test)]
mod detail_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn related_artists_come_only_from_the_related_links_block() {
        let value = json!({
            "links": [
                {"id": "a", "title": "Related One", "url": "https://vk.ru/artist/related_one",
                 "meta": {"content_type": "artist"},
                 "image": [{"width": 143, "url": "https://images.example.test/143.jpg"},
                           {"width": 1184, "url": "https://images.example.test/1184.jpg"}]},
                {"id": "b", "title": "Self", "url": "https://vk.ru/artist/canonical-1",
                 "meta": {"content_type": "artist"}},
                {"id": "c", "title": "Official group", "url": "https://vk.ru/club1",
                 "meta": {"content_type": "group"}},
                {"id": "d", "title": "Elsewhere", "url": "https://evil.example.test/artist/x",
                 "meta": {"content_type": "artist"}},
                {"id": "e", "title": "Pages artist", "url": "https://vk.ru/artist/pages_only",
                 "meta": {"content_type": "artist"}}
            ]
        });
        let blocks = vec![
            json!({"data_type": "links", "url": "https://vk.ru/artist/canonical-1/pages",
                   "links_ids": ["e"]}),
            json!({"data_type": "links", "url": "https://vk.ru/artist/canonical-1/related",
                   "links_ids": ["a", "b", "c", "d", "a", "missing"]}),
        ];
        assert_eq!(
            related_artists(&value, &blocks, &artist()),
            [RelatedArtist {
                artist: ArtistRef {
                    id: "related_one".into(),
                    name: "Related One".into(),
                },
                image_url: Some("https://images.example.test/143.jpg".into()),
            }]
        );
        assert!(related_artists(&value, &blocks[..1], &artist()).is_empty());
    }

    fn artist() -> ArtistRef {
        ArtistRef {
            id: "canonical-1".into(),
            name: "Canonical".into(),
        }
    }

    fn album() -> AlbumRef {
        AlbumRef {
            owner_id: -200,
            id: 3,
            title: "Album".into(),
            access_key: None,
            cover_url: None,
        }
    }

    fn track(id: i64) -> Value {
        json!({"id":id,"owner_id":-200,"artist":"Canonical","title":"Song","duration":120,
            "main_artists":[{"id":"canonical-1","name":"Canonical"}],
            "url":"https://audio.example.test/file.mp3"})
    }

    fn catalog() -> Value {
        json!({"catalog":{"default_section":"main","sections":[{"id":"main","blocks":[
            {"data_type":"artist","artists_ids":["canonical-1"]},
            {"data_type":"music_audios","audios_ids":["-200_2","-200_1"]},
            {"data_type":"music_playlists","layout":{"style":"artist_releases"},"playlists_ids":["-200_3","-200_4"]},
            {"data_type":"music_playlists","playlists_ids":["-200_99"]}
        ]}]},"artists":[
            {"id":"related","name":"Other"},
            {"id":"canonical-1","name":"Canonical","photo":[
                {"width":40,"url":"https://images.example.test/small.jpg"},
                {"width":900,"url":"https://images.example.test/large.jpg"},
                {"width":1200,"url":"http://localhost/wrong.jpg"}]}
        ],"audios":[track(1),track(99),track(2)],"playlists":[
            {"id":4,"owner_id":-200,"title":"Older"},
            {"id":99,"owner_id":-200,"title":"Editorial"},
            {"id":3,"owner_id":-200,"title":"Latest","photo":{"photo_600":"https://images.example.test/album.jpg"}}
        ]})
    }

    #[test]
    fn artist_catalog_obeys_explicit_blocks_and_excludes_auxiliary_and_editorial_data() {
        let (page, streams) = parse_artist_page(&catalog(), &artist()).unwrap();
        assert_eq!(page.artist, artist());
        assert_eq!(
            page.tracks.iter().map(Track::key).collect::<Vec<_>>(),
            [(-200, 2), (-200, 1)]
        );
        assert_eq!(
            page.latest_releases
                .iter()
                .map(|release| release.album.id)
                .collect::<Vec<_>>(),
            [3, 4]
        );
        assert!(page.tracks.iter().all(|track| track.url.is_none()));
        assert_eq!(streams.len(), 2);
        assert_eq!(
            page.image_url.as_deref(),
            Some("https://images.example.test/large.jpg")
        );
        assert_eq!(
            page.latest_releases[0].album.cover_url.as_deref(),
            Some("https://images.example.test/album.jpg")
        );
        let mut missing = catalog();
        missing["audios"] = json!([track(1)]);
        assert!(matches!(
            parse_artist_page(&missing, &artist()),
            Err(WebAudioError::Format)
        ));
        let unrelated = ArtistRef {
            id: "related".into(),
            name: "Other".into(),
        };
        assert!(matches!(
            parse_artist_page(&catalog(), &unrelated),
            Err(WebAudioError::Format)
        ));
    }

    #[test]
    fn exact_name_fallback_rejects_partial_or_ambiguous_artist_search_results() {
        let results = json!({"items":[{"id":"partial","name":"Canonical Remix"},{"id":"upper","name":"CANONICAL"},{"id":"canonical-1","name":"Canonical"}]});
        assert_eq!(
            exact_artist(&results, " Canonical ").unwrap().id,
            "canonical-1"
        );
        assert_eq!(exact_artist(&results, "CANONICAL").unwrap().id, "upper");
        assert!(exact_artist(&results, "canonical").is_err());
        assert!(exact_artist(&results, "Canonical Remi").is_err());
        assert!(exact_artist(&results, "Unknown").is_err());
        let ambiguous = json!({"items":[{"id":"one","name":"Same"},{"id":"two","name":"Same"}]});
        assert!(exact_artist(&ambiguous, "Same").is_err());
        let duplicates = json!({"items":[{"id":"one","name":"Same"},{"id":"one","name":"Same"},{"id":"two","name":"Same"}]});
        assert!(exact_artist(&duplicates, "Same").is_err());
    }

    #[test]
    fn track_versions_come_from_vk_subtitle_fields_in_all_payload_shapes() {
        let mut row = json!([7, 42, "", "CICADATEKK", "Artist", 120]);
        row.as_array_mut().unwrap().resize(17, Value::Null);
        for subtitle in ["Slowed", "Sped Up", "Remix &amp; Reverb"] {
            row[16] = json!(subtitle);
            let parsed = parse_track(&row).unwrap();
            assert_eq!(parsed.title, "CICADATEKK");
            assert_eq!(
                parsed.subtitle.as_deref(),
                Some(html_escape::decode_html_entities(subtitle).as_ref())
            );
            assert!(
                parsed
                    .display_title()
                    .contains(parsed.subtitle.as_deref().unwrap())
            );
            for field in ["subtitle", "subTitle"] {
                let mut value = json!({"id":7,"owner_id":42,"title":"CICADATEKK","artist":"Artist","duration":120});
                value[field] = json!(subtitle);
                assert_eq!(
                    parse_track(&value).unwrap().display_title(),
                    parsed.display_title()
                );
            }
        }
        for missing in [
            Value::Null,
            json!(false),
            json!(""),
            json!({"unexpected":1}),
        ] {
            row[16] = missing;
            assert!(parse_track(&row).unwrap().subtitle.is_none());
        }
    }

    #[test]
    fn legacy_rows_keep_each_canonical_artist_and_album_without_guessing_name_separators() {
        let mut row = json!([7, 42, "", "Song", "A &amp; B, Guest", 120]);
        row.as_array_mut().unwrap().resize(20, Value::Null);
        row[17] = json!([{"id":"artist-a","name":"A &amp; B"}]);
        row[18] = json!([{"id":"artist-b","name":"Guest"}]);
        row[19] = json!([-200, 3, "private-album-key"]);
        let parsed = parse_track(&row).unwrap();
        assert_eq!(parsed.artists.len(), 2);
        assert_eq!(parsed.artists[0].name, "A & B");
        assert_eq!(parsed.artists[1].id, "artist-b");
        assert_eq!(parsed.album.as_ref().unwrap().id, 3);
        assert_eq!(
            parsed.album.unwrap().access_key.as_deref(),
            Some("private-album-key")
        );
        row[17] = Value::Null;
        row[18] = Value::Null;
        assert!(parse_track(&row).unwrap().artists.is_empty());
    }

    #[test]
    fn album_metadata_is_bound_to_requested_identity_and_keeps_new_access_key() {
        let reference = album();
        let response = json!({"id":3,"owner_id":-200,"title":"Official title","access_key":"fresh",
            "year":2026,"main_artists":[{"id":"canonical-1","name":"Canonical"}],
            "photo":{"photo_600":"https://images.example.test/album.jpg"}});
        let page = parse_album_page(&response, &reference).unwrap();
        assert_eq!(page.album.title, "Official title");
        assert_eq!(page.album.access_key.as_deref(), Some("fresh"));
        assert_eq!(page.artists, [artist()]);
        assert_eq!(page.year, Some(2026));
        let mut other = response.clone();
        other["owner_id"] = json!(-201);
        assert!(matches!(
            parse_album_page(&other, &reference),
            Err(WebAudioError::Format)
        ));
    }

    #[test]
    fn saved_playlists_keep_their_playback_identity_but_show_the_original_group_creator() {
        let reference = AlbumRef {
            owner_id: 42,
            id: 3,
            title: "Saved".into(),
            access_key: Some("saved-key".into()),
            cover_url: None,
        };
        let value = json!({"playlist":{"id":3,"owner_id":42,"title":"Saved","access_key":"fresh-saved-key",
            "original":{"owner_id":-200,"playlist_id":99},"description":"Description","plays":861,
            "main_artists":[{"id":"canonical-1","name":"Musical performer"}]},
            "profiles":[{"id":42,"first_name":"Local","last_name":"Viewer"},{"id":200,"name":"Wrong namespace"}],
            "groups":[{"id":200,"name":"Original &amp; creator"}]});
        let page = parse_album_page(&value, &reference).unwrap();
        assert_eq!((page.album.owner_id, page.album.id), (42, 3));
        assert_eq!(page.album.access_key.as_deref(), Some("fresh-saved-key"));
        assert_eq!(
            page.creator,
            Some(PlaylistCreator {
                owner_id: -200,
                name: "Original & creator".into()
            })
        );
        assert_eq!(page.artists[0].name, "Musical performer");
        assert_eq!(page.description.as_deref(), Some("Description"));
        assert_eq!(page.stats.plays, Some(861));
    }

    #[test]
    fn playlist_person_creators_are_exact_optional_plain_text_and_do_not_fall_back_to_the_viewer_or_artist()
     {
        let reference = album();
        let mut value = json!({"playlist":{"id":3,"owner_id":-200,"title":"Playlist",
            "original":{"owner_id":7,"playlist_id":91},"main_artists":[{"id":"canonical-1","name":"Artist"}]},
            "profiles":[{"id":7,"first_name":"<b>First</b>","last_name":"Last &amp; Guest"}],
            "groups":[{"id":7,"name":"Wrong group"},{"id":200,"name":"Local group"}]});
        assert_eq!(
            parse_album_page(&value, &reference).unwrap().creator,
            Some(PlaylistCreator {
                owner_id: 7,
                name: "First Last & Guest".into()
            })
        );
        value["profiles"] = json!([{"id":42,"first_name":"Viewer"}]);
        assert!(
            parse_album_page(&value, &reference)
                .unwrap()
                .creator
                .is_none()
        );
        value["profiles"] =
            json!([{"id":7,"first_name":"X".repeat(2000),"last_name":"Y".repeat(2000)}]);
        assert_eq!(
            parse_album_page(&value, &reference)
                .unwrap()
                .creator
                .unwrap()
                .name
                .chars()
                .count(),
            512
        );
        assert!(playlist_creator_id(&json!({"owner_id":0})).is_none());
        assert!(playlist_creator_id(&json!({"owner_id":i64::MIN})).is_none());
    }

    #[test]
    fn optional_creator_lookup_uses_the_original_person_or_group_and_failure_cannot_block_playback()
    {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(42, &canceled).unwrap();
        for (owner, expected_method, expected_key, response) in [
            (
                7_i64,
                "users.get",
                "user_ids",
                json!([{"id":7,"first_name":"First","last_name":"Last"}]),
            ),
            (
                -8_i64,
                "groups.getById",
                "group_ids",
                json!({"groups":[{"id":8,"name":"Community"}]}),
            ),
        ] {
            let metadata = json!({"owner_id":42,"original":{"owner_id":owner}});
            let creator = client
                .playlist_creator_request(42, generation, &metadata, &canceled, |method, params| {
                    assert_eq!(method, expected_method);
                    assert_eq!(params, vec![(expected_key, owner.abs().to_string())]);
                    Ok(response)
                })
                .unwrap()
                .unwrap();
            assert_eq!(creator.owner_id, owner);
        }
        assert!(
            client
                .playlist_creator_request(
                    42,
                    generation,
                    &json!({"owner_id":7}),
                    &canceled,
                    |_, _| Err(WebAudioError::Network)
                )
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            client.playlist_creator_request(
                42,
                generation,
                &json!({"owner_id":7}),
                &canceled,
                |_, _| Err(WebAudioError::WrongAccount)
            ),
            Err(WebAudioError::WrongAccount)
        ));
        canceled.store(true, Ordering::Release);
        assert!(matches!(
            client.playlist_creator_request(
                42,
                generation,
                &json!({"owner_id":7}),
                &canceled,
                |_, _| panic!("Canceled metadata lookup must not access the network")
            ),
            Err(WebAudioError::Canceled)
        ));
    }

    #[test]
    fn playlist_descriptions_preserve_multiline_text_and_strip_html_without_executing_it() {
        let reference = album();
        let value = json!({"id":3,"owner_id":-200,"title":"Playlist",
            "description":"<p>First &amp; second</p><p>Second<br/>third &#x2665;</p>Last &lt;3"});
        let page = parse_album_page(&value, &reference).unwrap();
        assert_eq!(
            page.description.as_deref(),
            Some("First & second\nSecond\nthird ♥\nLast <3")
        );
        let description = json!(
            "Before <b>bold</b> <a href=\"https://example.test/?q=>\">link</a><!-- don't show > this --><script>hidden()</script><style>hidden{}</style> after"
        );
        assert_eq!(
            playlist_description(Some(&description)).as_deref(),
            Some("Before bold link after")
        );
        assert_eq!(
            playlist_description(Some(&json!("One\rTwo\r\nThree\nFour"))).as_deref(),
            Some("One\nTwo\nThree\nFour")
        );
        assert_eq!(
            playlist_description(Some(&json!("I <3 music; 1 < 2"))).as_deref(),
            Some("I <3 music; 1 < 2")
        );
    }

    #[test]
    fn playlist_descriptions_are_optional_and_bounded_by_unicode_characters() {
        for value in [
            Value::Null,
            json!(true),
            json!(4),
            json!({}),
            json!([]),
            json!(" \n\t "),
            json!("<p></p>"),
            json!("<!-- only markup -->"),
        ] {
            assert!(playlist_description(Some(&value)).is_none());
        }
        assert!(playlist_description(None).is_none());
        let long = json!("я".repeat(20_000));
        let description = playlist_description(Some(&long)).unwrap();
        assert_eq!(description.chars().count(), 4096);
        let mut value = json!({"id":3,"owner_id":-200,"title":"Playlist"});
        assert!(
            parse_album_page(&value, &album())
                .unwrap()
                .description
                .is_none()
        );
        value["description"] = json!({"unexpected":"shape"});
        assert!(
            parse_album_page(&value, &album())
                .unwrap()
                .description
                .is_none()
        );
    }

    #[test]
    #[ignore = "requires a saved VK Fast session; prints metadata-presence flags only"]
    fn native_playlist_description_and_stats_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .expect("saved session");
        let client = WebAudioClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let canceled = AtomicBool::new(false);
        let playlists = client.playlists(profile.id, &canceled).unwrap();
        let reference = &playlists.first().expect("saved playlist").album;
        let page = client.album_page(profile.id, reference, &canceled).unwrap();
        println!(
            "playlist page metadata flags: description={}, plays={}, created={}, updated={}, creator={}, tracks={}",
            page.description.is_some(),
            page.stats.plays.is_some(),
            page.stats.created_at.is_some(),
            page.stats.updated_at.is_some(),
            page.creator.is_some(),
            page.tracks.len()
        );
        assert_eq!(
            (page.album.owner_id, page.album.id),
            (reference.owner_id, reference.id)
        );
        assert!(
            page.creator.as_ref().is_some_and(
                |creator| !creator.name.is_empty() && creator.name.chars().count() <= 512
            )
        );
    }

    #[test]
    fn release_statistics_preserve_real_values_without_inventing_missing_fields() {
        let reference = album();
        let mut response = json!({"id":3,"owner_id":-200,"title":"Release","plays":861,
            "create_time":1785430260,"update_time":1785433860,"followers":9999});
        let page = parse_album_page(&response, &reference).unwrap();
        assert_eq!(
            page.stats,
            AlbumStats {
                plays: Some(861),
                created_at: Some(1_785_430_260),
                updated_at: Some(1_785_433_860),
            }
        );
        response["plays"] = json!(0);
        assert_eq!(
            parse_album_page(&response, &reference).unwrap().stats.plays,
            Some(0)
        );
        response.as_object_mut().unwrap().remove("plays");
        response.as_object_mut().unwrap().remove("create_time");
        response.as_object_mut().unwrap().remove("update_time");
        assert_eq!(
            parse_album_page(&response, &reference).unwrap().stats,
            AlbumStats::default()
        );
        response["plays"] = json!("861");
        response["create_time"] = json!("1785430260");
        assert_eq!(
            parse_album_page(&response, &reference).unwrap().stats.plays,
            Some(861)
        );
        assert_eq!(
            parse_album_page(&response, &reference)
                .unwrap()
                .stats
                .created_at,
            Some(1_785_430_260)
        );
    }

    #[test]
    fn release_statistics_ignore_invalid_numbers_and_non_second_timestamps() {
        for invalid in [
            json!(-1),
            json!(1.5),
            json!(true),
            json!({}),
            json!("unknown"),
            Value::Null,
        ] {
            let stats =
                album_stats(&json!({"plays":invalid,"create_time":invalid,"update_time":invalid}));
            assert_eq!(stats, AlbumStats::default());
        }
        for invalid_timestamp in [0, -1, 1_785_430_260_000_i64, i64::MAX] {
            let stats = album_stats(
                &json!({"create_time":invalid_timestamp,"update_time":invalid_timestamp}),
            );
            assert!(stats.created_at.is_none() && stats.updated_at.is_none());
        }
    }

    #[test]
    fn canceled_or_wrong_account_detail_requests_stop_before_any_network_or_library_mutation() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(true);
        assert!(matches!(
            client.artist_page(42, &artist(), &canceled),
            Err(WebAudioError::Canceled)
        ));
        assert!(matches!(
            client.album_page(42, &album(), &canceled),
            Err(WebAudioError::Canceled)
        ));
        assert!(matches!(
            client.tracks_metadata(42, &[(42, 7)], &canceled),
            Err(WebAudioError::Canceled)
        ));
        canceled.store(false, Ordering::Release);
        assert!(matches!(
            client.artist_page(99, &artist(), &canceled),
            Err(WebAudioError::WrongAccount)
        ));
        assert!(matches!(
            client.album_page(99, &album(), &canceled),
            Err(WebAudioError::WrongAccount)
        ));
        let state = client.state.lock().unwrap();
        assert!(state.streams.is_empty());
    }
}

#[cfg(test)]
mod page_verification_tests {
    use super::*;
    use serde_json::json;

    fn client() -> WebAudioClient {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        client
    }

    fn row() -> Value {
        json!({"owner_id":-200,"id":7,"artist":"Synthetic Artist","title":"Track","duration":180,"dmca_blocked":true})
    }

    #[test]
    fn exact_track_metadata_proves_existence_without_a_stream_and_only_empty_success_proves_absence()
     {
        let client = client();
        let canceled = AtomicBool::new(false);
        for (value, expected) in [(json!([row()]), Ok(true)), (json!([]), Ok(false))] {
            let result =
                client.verify_track_page_request(42, (-200, 7), &canceled, |_, method, params| {
                    assert_eq!(method, "audio.getById");
                    assert_eq!(params, vec![("audios", "-200_7".into())]);
                    Ok(value)
                });
            assert_eq!(result, expected);
        }
        for value in [
            Value::Null,
            json!({}),
            json!([{"owner_id":42,"id":7,"artist":"Other","title":"Track","duration":180}]),
            json!([{"owner_id":-200,"id":7}]),
            json!([row(), row()]),
            json!([null]),
        ] {
            assert_eq!(
                client.verify_track_page_request(42, (-200, 7), &canceled, |_, _, _| Ok(value)),
                Err(WebAudioError::Format)
            );
        }
        assert!(client.state.lock().unwrap().streams.is_empty());
    }

    #[test]
    fn a_linked_track_is_asked_for_with_the_links_hash_and_keeps_it() {
        let client = client();
        let canceled = AtomicBool::new(false);
        let track = client
            .linked_track_request(
                42,
                (-200, 7),
                Some("0a1b2c"),
                &canceled,
                |_, method, params| {
                    assert_eq!(method, "audio.getById");
                    assert_eq!(params, vec![("audios", "-200_7_0a1b2c".into())]);
                    Ok(json!([{"owner_id":-200,"id":7,"artist":"A","title":"T","duration":180}]))
                },
            )
            .unwrap();
        assert_eq!(track.key(), (-200, 7));
        // Later audio requests for the track carry the hash too.
        let generation = client.state.lock().unwrap().generation;
        assert_eq!(
            client
                .playlist_audio_id(42, generation, (-200, 7), &canceled)
                .unwrap(),
            "-200_7_0a1b2c"
        );
        // Without a hash: as before. A malformed one is refused.
        client
            .linked_track_request(42, (5, 6), None, &canceled, |_, _, params| {
                assert_eq!(params, vec![("audios", "5_6".into())]);
                Ok(json!([]))
            })
            .unwrap_err();
        assert_eq!(
            client
                .linked_track_request(42, (5, 6), Some("a,b"), &canceled, |_, _, _| {
                    panic!("a malformed hash is never sent")
                })
                .unwrap_err(),
            WebAudioError::Format
        );
    }

    #[test]
    fn audio_streams_mp3_is_played_first_and_its_fallback_on_the_retry() {
        let streams = json!({"audio_streams": [
            {"type": "aac", "url": "https://vd1.okcdn.example/?type=1"},
            {"type": "mp3", "url": "https://vd1.okcdn.example/?type=2",
                "fallback_url": "https://vd2.okcdn.example/?type=2"},
        ]});
        // A website row carries them as a JSON string at index 12.
        let mut row = vec![Value::Null; 14];
        row[2] = json!("https://psv.example/old.mp3?siren=1");
        row[12] = json!(streams.to_string());
        let info = stream_info(&Value::Array(row), (-5, 7));
        let servers = info.servers.clone().expect("read from the row");
        assert_eq!(servers.main.as_str(), "https://vd1.okcdn.example/?type=2");
        assert_eq!(
            servers.fallback.as_deref().map(String::as_str),
            Some("https://vd2.okcdn.example/?type=2")
        );
        // An object: its own field or `extra`; no MP3 or a bad link: none.
        assert!(media_servers(&streams).is_some());
        assert!(media_servers(&json!({"extra": streams})).is_some());
        assert!(
            media_servers(
                &json!({"audio_streams": [{"type": "aac", "url": "https://a.example/"}]})
            )
            .is_none()
        );
        assert!(
            media_servers(&json!({"audio_streams": [{"type": "mp3", "url": "http://a.example/"}]}))
                .is_none()
        );

        let client = client();
        let generation = client.state.lock().unwrap().generation;
        let canceled = AtomicBool::new(false);
        client
            .commit_home_streams(42, generation, HashMap::from([((-5, 7), info)]), &canceled)
            .unwrap();
        assert_eq!(
            client.resolve((-5, 7)).unwrap(),
            "https://vd1.okcdn.example/?type=2",
            "the site's own delivery first, not the older link"
        );
        assert_eq!(
            client.resolve_retry((-5, 7), &canceled).unwrap(),
            "https://vd2.okcdn.example/?type=2"
        );
        // A later row without them keeps what was learned.
        client
            .commit_home_streams(
                42,
                generation,
                HashMap::from([(
                    (-5, 7),
                    StreamInfo {
                        original_url: Some("https://psv.example/new.mp3".to_owned().into()),
                        ..StreamInfo::default()
                    },
                )]),
                &canceled,
            )
            .unwrap();
        assert_eq!(
            client.resolve((-5, 7)).unwrap(),
            "https://vd1.okcdn.example/?type=2"
        );
        // No fallback server: the older link.
        let mut lone = vec![Value::Null; 14];
        lone[2] = json!("https://psv.example/old.mp3");
        lone[12] =
            json!({"audio_streams": [{"type": "mp3", "url": "https://vd1.okcdn.example/x"}]});
        client
            .commit_home_streams(
                42,
                generation,
                HashMap::from([((-5, 8), stream_info(&Value::Array(lone), (-5, 8)))]),
                &canceled,
            )
            .unwrap();
        assert_eq!(
            client.resolve_on((-5, 8), Server::Fallback).unwrap(),
            "https://psv.example/old.mp3"
        );
    }

    #[test]
    fn metadata_requests_carry_known_access_keys_and_return_album_titles() {
        let client = client();
        let generation = client.state.lock().unwrap().generation;
        client
            .commit_home_streams(
                42,
                generation,
                HashMap::from([(
                    (-200, 7),
                    StreamInfo {
                        access_key: Some(String::from("row-access").into()),
                        ..StreamInfo::default()
                    },
                )]),
                &AtomicBool::new(false),
            )
            .unwrap();
        let tracks = client
            .tracks_metadata_request(
                42,
                &[(-200, 7), (42, 3)],
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.getById");
                    assert_eq!(params, vec![("audios", "-200_7_row-access,42_3".into())]);
                    Ok(
                        json!([{"owner_id":-200,"id":7,"artist":"A","title":"T","duration":180,
                    "album":{"id":5,"owner_id":-9,"title":"Record","access_key":"k"}}]),
                    )
                },
            )
            .unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].album.as_ref().unwrap().title, "Record");
        assert!(tracks[0].url.is_none());
    }

    #[test]
    fn album_verification_only_reads_keyless_metadata_and_preserves_unknown_malformed_responses() {
        let client = client();
        let canceled = AtomicBool::new(false);
        let album = json!({"owner_id":-200,"id":9,"title":"Album","access_key":"synthetic-private-response-key"});
        for value in [album.clone(), json!({"playlist":album})] {
            assert_eq!(
                client.verify_album_page_request(42, -200, 9, &canceled, |_, method, params| {
                    assert_eq!(method, "audio.getPlaylistById");
                    // Exact parameters prohibit access_key, extra_fields,
                    // creator lookups and any count/offset or audio.get walk.
                    assert_eq!(
                        params,
                        vec![("owner_id", "-200".into()), ("playlist_id", "9".into())]
                    );
                    Ok(value)
                }),
                Ok(true)
            );
        }
        for value in [
            Value::Null,
            json!({}),
            json!([]),
            json!({"playlist":null}),
            json!({"playlist":{}}),
            json!({"playlist":[]}),
        ] {
            assert_eq!(
                client.verify_album_page_request(42, -200, 9, &canceled, |_, _, _| Ok(value)),
                Ok(false)
            );
        }
        for value in [
            json!(false),
            json!(""),
            json!({"items":[]}),
            json!({"playlist":{"owner_id":42,"id":9,"title":"Wrong owner"}}),
            json!({"owner_id":-200,"id":8,"title":"Wrong album"}),
            json!({"owner_id":-200,"title":"Missing identity"}),
            json!({"playlist":"unexpected"}),
        ] {
            assert_eq!(
                client.verify_album_page_request(42, -200, 9, &canceled, |_, _, _| Ok(value)),
                Err(WebAudioError::Format)
            );
        }
        assert!(client.state.lock().unwrap().streams.is_empty());
    }

    #[test]
    fn verification_errors_remain_unknown_and_preflight_rejects_invalid_scope_without_requests() {
        let client = client();
        let canceled = AtomicBool::new(false);
        for error in [
            WebAudioError::Network,
            WebAudioError::Timeout,
            WebAudioError::NoStream,
            WebAudioError::Rejected,
            WebAudioError::Http(404),
            WebAudioError::Format,
        ] {
            assert_eq!(
                client.verify_track_page_request(42, (-200, 7), &canceled, |_, _, _| Err(
                    error.clone()
                )),
                Err(error.clone())
            );
            assert_eq!(
                client.verify_album_page_request(42, -200, 9, &canceled, |_, _, _| Err(
                    error.clone()
                )),
                Err(error)
            );
        }
        for key in [(0, 7), (-200, 0), (-200, -1)] {
            assert_eq!(
                client.verify_track_page_request(42, key, &canceled, |_, _, _| panic!(
                    "invalid track requested metadata"
                )),
                Err(WebAudioError::Format)
            );
        }
        for key in [(0, 9), (-200, 0), (-200, -1)] {
            assert_eq!(
                client.verify_album_page_request(42, key.0, key.1, &canceled, |_, _, _| panic!(
                    "invalid album requested metadata"
                )),
                Err(WebAudioError::Format)
            );
        }
        canceled.store(true, Ordering::Release);
        assert_eq!(
            client.verify_track_page(42, (-200, 7), &canceled),
            Err(WebAudioError::Canceled)
        );
        assert_eq!(
            client.verify_album_page(42, -200, 9, &canceled),
            Err(WebAudioError::Canceled)
        );
        canceled.store(false, Ordering::Release);
        assert_eq!(
            client.verify_track_page(99, (-200, 7), &canceled),
            Err(WebAudioError::WrongAccount)
        );
        assert_eq!(
            client.verify_album_page(99, -200, 9, &canceled),
            Err(WebAudioError::WrongAccount)
        );
        assert!(client.state.lock().unwrap().streams.is_empty());
    }

    #[test]
    fn late_cancellation_and_account_generation_changes_cannot_confirm_or_remove_links() {
        for album in [false, true] {
            for change in 0..3 {
                let client = client();
                let canceled = AtomicBool::new(false);
                let request = |_, _, _| {
                    match change {
                        0 => canceled.store(true, Ordering::Release),
                        1 => client.accept_profile(99).unwrap(),
                        _ => client.state.lock().unwrap().generation += 1,
                    }
                    // Even successful absence must not overwrite a new scope.
                    Ok(if album { Value::Null } else { json!([]) })
                };
                let result = if album {
                    client.verify_album_page_request(42, -200, 9, &canceled, request)
                } else {
                    client.verify_track_page_request(42, (-200, 7), &canceled, request)
                };
                assert_eq!(
                    result,
                    Err(if change == 0 {
                        WebAudioError::Canceled
                    } else {
                        WebAudioError::Unverified
                    })
                );
                assert!(client.state.lock().unwrap().streams.is_empty());
            }
        }
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use serde_json::json;

    fn track(id: i64) -> Value {
        json!({"owner_id":42,"id":id,"artist":"Artist","title":"Song","duration":120,"url":"https://cdn.example.test/audio.mp3","subtitle":"Slowed"})
    }

    #[test]
    fn popular_queries_follow_only_the_explicit_popular_block_and_keep_vk_order() {
        let value = json!({"catalog":{"default_section":"search","sections":[{"id":"search","blocks":[
            {"data_type":"search_suggestions","title":"История поиска","suggestions_ids":["private-history"]},
            {"data_type":"search_suggestions","title":"Популярные запросы","suggestions_ids":["two","one","duplicate"]}
        ]}]},"suggestions":[
            {"id":"one","title":"Artist &amp; Guest"}, {"id":"two","title":"Second"},
            {"id":"duplicate","title":"SECOND"}, {"id":"private-history","title":"Never show as popular"},
            {"id":"auxiliary","title":"Never show unreferenced"}
        ]});
        assert_eq!(
            parse_popular_queries(&value).unwrap(),
            ["Second", "Artist & Guest"]
        );
        let mut missing = value.clone();
        missing["suggestions"] = json!([]);
        assert!(matches!(
            parse_popular_queries(&missing),
            Err(WebAudioError::Format)
        ));
        let mut only_history = value;
        only_history["catalog"]["sections"][0]["blocks"]
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(matches!(
            parse_popular_queries(&only_history),
            Err(WebAudioError::Format)
        ));
    }

    #[test]
    fn native_search_hints_are_bounded_deduplicated_and_do_not_invent_completions() {
        assert_eq!(
            parse_query_hints(&json!({"suggestions":["nort","NORT","  nort &amp; guest  ",""]}))
                .unwrap(),
            ["nort", "nort & guest"]
        );
        assert!(parse_query_hints(&json!({"suggestions":[{"unrecognized":"shape"}]})).is_err());
        assert!(parse_query_hints(&json!({"suggestions":["bad\nquery"]})).is_err());
        assert!(matches!(
            parse_query_hints(&json!({"suggestions":vec!["query";101]})),
            Err(WebAudioError::TooLarge)
        ));
        assert!(
            parse_query_hints(&json!({"suggestions":[]}))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn search_offsets_count_server_rows_while_tracks_deduplicate_and_urls_stay_private() {
        let value = json!({"count":150,"items":[track(2),track(2),track(1)]});
        let (page, streams) = parse_search_tracks(&value, 100).unwrap();
        assert_eq!(
            page.tracks.iter().map(Track::key).collect::<Vec<_>>(),
            [(42, 2), (42, 1)]
        );
        assert_eq!(page.next_offset, 103);
        assert!(page.has_more);
        assert_eq!(streams.len(), 2);
        assert!(page.tracks.iter().all(|track| track.url.is_none()));
        assert_eq!(page.tracks[0].subtitle.as_deref(), Some("Slowed"));
        let (empty, _) = parse_search_tracks(&json!({"count":150,"items":[]}), 100).unwrap();
        assert!(!empty.has_more);
        assert_eq!(empty.next_offset, 100);
        let (last, _) = parse_search_tracks(&json!({"count":101,"items":[track(1)]}), 100).unwrap();
        assert!(!last.has_more);
        assert!(matches!(
            parse_search_tracks(&json!({"count":1,"items":vec![track(1);101]}), 0),
            Err(WebAudioError::TooLarge)
        ));
    }

    #[test]
    fn search_artist_photos_are_available_without_opening_artist_pages() {
        let (artists, images) = parse_search_artists(&json!({"items":[
            {"id":"first","name":"First","photo":[{"width":100,"url":"https://images.example.test/small.jpg"},{"width":600,"url":"https://images.example.test/artist.jpg"},{"width":1200,"url":"http://localhost/private"}]},
            {"id":"second","name":"Second"},
            {"id":"first","name":"Duplicate","photo":[{"width":600,"url":"https://images.example.test/duplicate.jpg"}]}
        ]})).unwrap();
        assert_eq!(artists.len(), 2);
        assert_eq!(images.len(), 1);
        assert_eq!(
            images.get("first").map(String::as_str),
            Some("https://images.example.test/artist.jpg")
        );
    }

    #[test]
    fn search_metadata_preserves_canonical_artist_album_identity_and_server_order() {
        let (artists, _) = parse_search_artists(&json!({"items":[{"id":"duo","name":"A & B"},{"id":"solo","name":"Other"},{"id":"duo","name":"A & B"}]})).unwrap();
        assert_eq!(artists.len(), 2);
        assert_eq!(artists[0].name, "A & B");
        let (albums, _) = parse_search_albums(&json!({"items":[{"id":3,"owner_id":-42,"title":"Official","access_key":"synthetic"},{"id":3,"owner_id":-42,"title":"Duplicate"}]})).unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!((albums[0].owner_id, albums[0].id), (-42, 3));
        assert_eq!(albums[0].access_key.as_deref(), Some("synthetic"));
    }

    #[test]
    fn search_playlists_keep_server_order_original_identity_and_optional_metadata() {
        let value = json!({"count":3,"items":[
            {"owner_id":-42,"id":7,"title":"Mix &amp; guests","description":"  A &amp; B\ncollection ","count":53,"access_key":"synthetic-private-key",
             "original":{"owner_id":99,"playlist_id":100},"photo":{"photo_300":"https://cdn.example.test/cover.jpg"}},
            {"owner_id":-42,"id":7,"title":"Duplicate"},
            {"owner_id":99,"id":7,"title":"Same id, different owner"}
        ]});
        let playlists = parse_search_playlists(&value).unwrap();
        assert_eq!(
            playlists
                .iter()
                .map(|playlist| (playlist.album.owner_id, playlist.album.id))
                .collect::<Vec<_>>(),
            [(-42, 7), (99, 7)]
        );
        assert_eq!(playlists[0].album.title, "Mix & guests");
        assert_eq!(playlists[0].subtitle, "A & B collection");
        assert_eq!(playlists[0].track_count, Some(53));
        assert_eq!(
            playlists[0].album.access_key.as_deref(),
            Some("synthetic-private-key")
        );
        assert_eq!(
            playlists[0].album.cover_url.as_deref(),
            Some("https://cdn.example.test/cover.jpg")
        );
        assert!(playlists[1].subtitle.is_empty());
        assert_eq!(playlists[1].track_count, None);
        assert!(playlists[1].album.cover_url.is_none());
    }

    #[test]
    fn search_playlist_empty_results_and_invalid_rows_are_skipped_but_malformed_or_oversized_lists_fail()
     {
        assert!(
            parse_search_playlists(&json!({"count":0,"items":[]}))
                .unwrap()
                .is_empty()
        );
        for value in [json!({}), json!({"items":{}})] {
            assert!(matches!(
                parse_search_playlists(&value),
                Err(WebAudioError::Format)
            ));
        }
        for row in [
            json!({"owner_id":0,"id":7,"title":"Invalid"}),
            json!({"owner_id":-42,"id":0,"title":"Invalid"}),
            json!({"owner_id":-42,"id":7,"title":""}),
        ] {
            assert!(
                parse_search_playlists(&json!({"items":[row]}))
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(matches!(
            parse_search_playlists(
                &json!({"items":vec![json!({"owner_id":42,"id":1,"title":"Too many"});101]})
            ),
            Err(WebAudioError::TooLarge)
        ));
        let rows: Vec<_> = (1..=25)
            .map(|id| json!({"owner_id":-42,"id":id,"title":format!("Playlist {id}")}))
            .collect();
        let playlists = parse_search_playlists(&json!({"items":rows})).unwrap();
        assert_eq!(playlists.len(), 20);
        assert_eq!(playlists.last().unwrap().album.id, 20);
    }

    #[test]
    fn first_search_fetches_playlist_metadata_once_and_keeps_the_library_cursor() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let calls = Mutex::new(Vec::new());
        let first=client.search_request(42,"  query  ",0,&canceled,&|_|{},|_,method,params|{
            calls.lock().unwrap().push(method);
            assert!(params.contains(&("q","query".into())));
            assert!(params.contains(&("offset","0".into())));
            match method {
                "audio.search"=>Ok(json!({"count":101,"items":[track(1)]})),
                "audio.searchArtists"|"audio.searchAlbums"=>Ok(json!({"items":[]})),
                "audio.searchPlaylists"=>{
                    assert!(params.contains(&("count","20".into())));
                    Ok(json!({"items":[{"owner_id":-77,"id":9,"title":"Actual playlist","access_key":"synthetic"}]}))
                },
                _=>panic!("Unexpected search method"),
            }
        }).unwrap();
        let mut calls = calls.into_inner().unwrap();
        calls.sort_unstable();
        assert_eq!(
            calls,
            [
                "audio.search",
                "audio.searchAlbums",
                "audio.searchArtists",
                "audio.searchPlaylists"
            ]
        );
        assert_eq!(first.playlists.len(), 1);
        assert_eq!(
            (
                first.playlists[0].album.owner_id,
                first.playlists[0].album.id
            ),
            (-77, 9)
        );
        let next_calls = std::sync::atomic::AtomicUsize::new(0);
        let next = client
            .search_request(42, "query", 100, &canceled, &|_| {}, |_, method, params| {
                next_calls.fetch_add(1, Ordering::Relaxed);
                assert_eq!(method, "audio.search");
                assert!(params.contains(&("offset", "100".into())));
                Ok(json!({"count":101,"items":[track(2)]}))
            })
            .unwrap();
        assert_eq!(next_calls.into_inner(), 1);
        assert!(next.playlists.is_empty());
        let state = client.state.lock().unwrap();

        assert!(state.mix.is_none());
    }

    #[test]
    fn a_search_previews_tracks_and_artists_before_asking_for_albums_and_playlists() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let events = Mutex::new(Vec::new());
        let previews = Mutex::new(Vec::new());
        let found = client
            .search_request(
                42,
                "query",
                0,
                &canceled,
                &|page| {
                    events.lock().unwrap().push("preview");
                    previews.lock().unwrap().push(page);
                },
                |_, method, _| {
                    events.lock().unwrap().push(method);
                    match method {
                        "audio.search" => Ok(json!({"count":1,"items":[track(1)]})),
                        "audio.searchArtists" => {
                            Ok(json!({"items":[{"id":"artist-1","name":"Synthetic artist"}]}))
                        }
                        "audio.searchPlaylists" => Ok(json!({"items":[
                            {"owner_id":-77,"id":10,"title":"Synthetic playlist"}
                        ]})),
                        _ => Ok(json!({"items":[]})),
                    }
                },
            )
            .unwrap();
        let events = events.into_inner().unwrap();
        let preview_at = events.iter().position(|event| *event == "preview").unwrap();
        let mut first = events[..preview_at].to_vec();
        first.sort_unstable();
        assert_eq!(first, ["audio.search", "audio.searchArtists"]);
        let mut rest = events[preview_at + 1..].to_vec();
        rest.sort_unstable();
        assert_eq!(rest, ["audio.searchAlbums", "audio.searchPlaylists"]);
        let previews = previews.into_inner().unwrap();
        assert_eq!(previews.len(), 1);
        assert_eq!(previews[0].tracks.len(), 1);
        assert_eq!(previews[0].artists.len(), found.artists.len());
        assert!(previews[0].playlists.is_empty());
        assert_eq!(found.playlists.len(), 1);
        // The tracks are playable as soon as they are previewed.
        assert!(!client.state.lock().unwrap().streams.is_empty());

        // Later pages have only tracks and no preview.
        let paged = AtomicBool::new(false);
        client
            .search_request(
                42,
                "query",
                100,
                &canceled,
                &|_| paged.store(true, Ordering::Relaxed),
                |_, _, _| Ok(json!({"count":101,"items":[track(2)]})),
            )
            .unwrap();
        assert!(!paged.load(Ordering::Relaxed));
    }

    #[test]
    fn stale_search_cannot_commit_tracks_but_a_failed_extra_section_keeps_them() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let stale =
            client.search_request(
                42,
                "query",
                0,
                &canceled,
                &|_| {},
                |_, method, _| match method {
                    "audio.search" => Ok(json!({"count":1,"items":[track(1)]})),
                    // Before the tracks' links are kept.
                    "audio.searchArtists" => {
                        client.state.lock().unwrap().generation += 1;
                        Ok(json!({"items":[]}))
                    }
                    _ => Ok(json!({"items":[]})),
                },
            );
        assert!(matches!(stale, Err(WebAudioError::Unverified)));
        assert!(client.state.lock().unwrap().streams.is_empty());

        client.accept_profile(42).unwrap();
        let found = client
            .search_request(
                42,
                "query",
                0,
                &canceled,
                &|_| {},
                |_, method, _| match method {
                    // One malformed track and one odd playlist are skipped.
                    "audio.search" => Ok(json!({"count":2,"items":[track(1), {"id":"bad"}]})),
                    "audio.searchArtists" => Err(WebAudioError::Timeout),
                    "audio.searchAlbums" => Ok(json!({"unexpected":true})),
                    _ => Ok(json!({"items":[
                        {"owner_id":-77,"id":9,"title":""},
                        {"owner_id":-77,"id":10,"title":"Kept playlist"}
                    ]})),
                },
            )
            .unwrap();
        assert_eq!(found.tracks.len(), 1);
        assert_eq!(found.next_offset, 2);
        assert!(found.artists.is_empty() && found.albums.is_empty());
        assert_eq!(found.playlists.len(), 1);
        assert_eq!(found.playlists[0].album.id, 10);

        let expired =
            client.search_request(
                42,
                "query",
                0,
                &canceled,
                &|_| {},
                |_, method, _| match method {
                    "audio.searchAlbums" => Err(WebAudioError::TokenExpired),
                    _ => Ok(json!({"items":[]})),
                },
            );
        assert!(matches!(expired, Err(WebAudioError::TokenExpired)));
    }

    #[test]
    fn search_checks_cancellation_and_account_before_http_without_touching_library_cursor() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(true);
        assert!(matches!(
            client.search_popular(42, &canceled),
            Err(WebAudioError::Canceled)
        ));
        assert!(matches!(
            client.search_hints(42, "query", &canceled),
            Err(WebAudioError::Canceled)
        ));
        assert!(matches!(
            client.search(42, "query", 0, &canceled),
            Err(WebAudioError::Canceled)
        ));
        canceled.store(false, Ordering::Release);
        assert!(matches!(
            client.search_popular(99, &canceled),
            Err(WebAudioError::WrongAccount)
        ));
        assert!(matches!(
            client.search_hints(99, "query", &canceled),
            Err(WebAudioError::WrongAccount)
        ));
        assert!(matches!(
            client.search(99, "query", 0, &canceled),
            Err(WebAudioError::WrongAccount)
        ));
        assert!(matches!(
            client.search(42, "query", MAX_QUEUED_TRACKS, &canceled),
            Err(WebAudioError::TooLarge)
        ));
        assert!(matches!(
            client.search_hints(42, "\n", &canceled),
            Err(WebAudioError::Format)
        ));
        let state = client.state.lock().unwrap();
        assert!(state.streams.is_empty());
    }

    fn artist_link(id: &str, artist: &str) -> Value {
        json!({"id": id, "title": format!("Artist {artist}"), "url": format!("https://vk.ru/artist/{artist}"),
               "meta": {"content_type": "artist"},
               "image": [{"width": 160, "url": format!("https://sun1-1.userapi.com/{artist}.jpg")}]})
    }

    fn album(id: i64, count: u64) -> Value {
        json!({"owner_id": -2000, "id": id, "type": "album", "title": format!("Release {id}"), "count": count})
    }

    fn playlist(id: i64) -> Value {
        json!({"owner_id": 77, "id": id, "type": "ugc", "title": format!("Mix {id}"), "count": 40})
    }

    /// VK's search catalog, shaped like its search page: every tab heading
    /// opens its section, and the user's own playlists come first without one.
    fn search_catalog() -> Value {
        let header = |title: &str, section: Option<&str>| match section {
            Some(section) => {
                json!({"data_type": "none", "layout": {"name": "header", "title": title},
                "actions": [{"action": {"type": "open_section"}, "section_id": section, "title": "Show all"}]})
            }
            None => json!({"data_type": "none", "layout": {"name": "header", "title": title}}),
        };
        let separator = json!({"data_type": "none", "layout": {"name": "separator"}});
        json!({"catalog": {"sections": [{"id": "search", "blocks": [
            header("My playlists and albums", None),
            {"data_type": "music_playlists", "playlists_ids": ["-2000_1"]},
            separator.clone(),
            header("All tracks", Some("tracks-section")),
            {"data_type": "music_audios", "audios_ids": ["42_1"]},
            separator.clone(),
            header("Albums", Some("albums-section")),
            {"data_type": "music_playlists", "playlists_ids": ["-2000_1_key", "-2000_2"]},
            separator.clone(),
            header("Musicians", Some("artists-section")),
            {"data_type": "links", "links_ids": ["a"]},
            header("All playlists", Some("playlists-section")),
            {"data_type": "music_playlists", "playlists_ids": ["77_5"]},
            header("Curators", Some("curators-section")),
            {"data_type": "links", "links_ids": ["c"]}
        ]}]},
        "playlists": [album(1, 12), album(2, 1), playlist(5)],
        "links": [artist_link("a", "first"),
                  {"id": "c", "title": "Curator", "url": "https://vk.ru/curator/music", "meta": {"content_type": "curator"}}]})
    }

    #[test]
    fn show_all_sections_are_found_by_what_their_blocks_hold() {
        let sections = parse_search_sections(&search_catalog());
        assert_eq!(sections.get(SearchKind::Albums), Some("albums-section"));
        assert_eq!(sections.get(SearchKind::Artists), Some("artists-section"));
        assert_eq!(
            sections.get(SearchKind::Playlists),
            Some("playlists-section")
        );
        // A search without such blocks has no sections to page through.
        let empty = parse_search_sections(&json!({"catalog": {"sections": []}}));
        assert_eq!(empty, SearchSections::default());
    }

    #[test]
    fn a_show_all_page_keeps_vk_order_with_singles_and_eps_among_albums() {
        let page = json!({"section": {"id": "albums-section", "next_from": "page-2", "blocks": [
            {"data_type": "music_playlists", "playlists_ids": ["-2000_3", "-2000_4", "77_5", "-2000_6"]}
        ]}, "playlists": [album(3, 14), album(4, 1), playlist(5), album(6, 4)]});
        let albums = parse_search_section(&page, SearchKind::Albums).unwrap();
        // The single and the EP are albums too; a user playlist is not.
        assert_eq!(
            albums.albums.iter().map(|a| a.id).collect::<Vec<_>>(),
            [3, 4, 6]
        );
        assert_eq!(albums.next.as_deref(), Some("page-2"));
        let playlists = parse_search_section(&page, SearchKind::Playlists).unwrap();
        assert_eq!(
            playlists
                .playlists
                .iter()
                .map(|p| p.album.id)
                .collect::<Vec<_>>(),
            [5]
        );

        let artists = json!({"section": {"id": "artists-section", "blocks": [
            {"data_type": "links", "links_ids": ["b", "c", "x"]}
        ]}, "links": [artist_link("b", "second"), artist_link("x", "third"),
            {"id": "c", "title": "Curator", "url": "https://vk.ru/curator/music", "meta": {"content_type": "curator"}}]});
        let artists = parse_search_section(&artists, SearchKind::Artists).unwrap();
        assert_eq!(
            artists
                .artists
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            ["second", "third"]
        );
        assert!(artists.artist_images.contains_key("second"));
        // The last page has no cursor.
        assert_eq!(artists.next, None);
        assert!(parse_search_section(&json!({}), SearchKind::Albums).is_err());
    }

    #[test]
    fn found_singles_and_eps_keep_the_kind_vk_marks_them_with() {
        use crate::vk::artist_releases::Kind;
        let marked = |id: i64, kind: &str| {
            json!({"owner_id": -2000, "id": id, "type": "album", "title": format!("Release {id}"),
                   "album": {"type": kind, "view": "main_only"}})
        };
        let (albums, kinds) = parse_search_albums(&json!({"items": [
            marked(1, "album"), marked(2, "ep"), marked(3, "single")
        ]}))
        .unwrap();
        assert_eq!(albums.len(), 3);
        assert_eq!(kinds.get(&(-2000, 1)), Some(&Kind::Album));
        assert_eq!(kinds.get(&(-2000, 2)), Some(&Kind::Ep));
        assert_eq!(kinds.get(&(-2000, 3)), Some(&Kind::Single));
        let page = json!({"section": {"blocks": [
            {"data_type": "music_playlists", "playlists_ids": ["-2000_4"]}
        ]}, "playlists": [marked(4, "ep")]});
        let more = parse_search_section(&page, SearchKind::Albums).unwrap();
        assert_eq!(more.album_kinds.get(&(-2000, 4)), Some(&Kind::Ep));
        let mut results = SearchResults::default();
        results.extend_with(SearchKind::Albums, more);
        assert_eq!(results.album_kinds.get(&(-2000, 4)), Some(&Kind::Ep));
        // The album page itself carries the same mark.
        let reference = AlbumRef::from_value(&marked(5, "single")).unwrap();
        let album =
            parse_album_page(&json!({"playlist": marked(5, "single")}), &reference).unwrap();
        assert_eq!(album.kind, Kind::Single);
        let plain = json!({"playlist": {"owner_id": -2000, "id": 5, "title": "Release 5"}});
        assert_eq!(
            parse_album_page(&plain, &reference).unwrap().kind,
            Kind::Unknown
        );
    }

    #[test]
    fn tabs_grow_without_repeats_and_stop_when_vk_has_no_more() {
        let mut results = SearchResults {
            albums: vec![AlbumRef::from_value(&album(1, 12)).unwrap()],
            ..SearchResults::default()
        };
        let more = |ids: &[i64], next: Option<&str>| SearchMore {
            albums: ids
                .iter()
                .map(|id| AlbumRef::from_value(&album(*id, 10)).unwrap())
                .collect(),
            next: next.map(str::to_owned),
            ..SearchMore::default()
        };
        // The section's first page repeats the search's own albums.
        assert_eq!(
            results.extend_with(SearchKind::Albums, more(&[1], Some("2"))),
            0
        );
        assert_eq!(
            *results.more.cursor(SearchKind::Albums),
            SearchCursor::Next("2".into())
        );
        assert_eq!(
            results.extend_with(SearchKind::Albums, more(&[1, 2, 3], Some("3"))),
            2
        );
        assert_eq!(
            results.albums.iter().map(|a| a.id).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        // A later page that adds nothing ends the tab, cursor or not.
        assert_eq!(
            results.extend_with(SearchKind::Albums, more(&[2, 3], Some("4"))),
            0
        );
        assert_eq!(*results.more.cursor(SearchKind::Albums), SearchCursor::Done);
        // Other tabs are untouched.
        assert_eq!(
            *results.more.cursor(SearchKind::Artists),
            SearchCursor::Start
        );
        let mut ended = SearchResults::default();
        ended.extend_with(SearchKind::Albums, more(&[7], None));
        assert_eq!(*ended.more.cursor(SearchKind::Albums), SearchCursor::Done);
    }

    #[test]
    fn show_all_asks_the_search_catalog_once_then_pages_its_section() {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let calls = Mutex::new(Vec::new());
        let answer = |method: &str, params: &[(&str, String)]| -> Result<Value, WebAudioError> {
            calls.lock().unwrap().push((
                method.to_owned(),
                params
                    .iter()
                    .find(|(key, _)| *key == "start_from")
                    .map(|(_, v)| v.clone()),
            ));
            match method {
                "catalog.getAudioSearch" => {
                    assert!(params.contains(&("query", "query".into())));
                    Ok(search_catalog())
                }
                "catalog.getSection" => {
                    assert!(params.contains(&("section_id", "albums-section".into())));
                    Ok(json!({"section": {"next_from": "page-2", "blocks": [
                        {"data_type": "music_playlists", "playlists_ids": ["-2000_8"]}]},
                        "playlists": [album(8, 1)]}))
                }
                _ => panic!("Unexpected method"),
            }
        };
        let first = client
            .search_more_request(
                42,
                " query ",
                SearchKind::Albums,
                None,
                None,
                &canceled,
                |_, m, p| answer(m, &p),
            )
            .unwrap();
        assert_eq!(first.albums[0].id, 8);
        let next = client
            .search_more_request(
                42,
                "query",
                SearchKind::Albums,
                Some(first.sections.clone()),
                Some("page-2"),
                &canceled,
                |_, m, p| answer(m, &p),
            )
            .unwrap();
        assert_eq!(next.next.as_deref(), Some("page-2"));
        assert_eq!(
            calls.into_inner().unwrap(),
            [
                ("catalog.getAudioSearch".to_owned(), None),
                ("catalog.getSection".to_owned(), None),
                ("catalog.getSection".to_owned(), Some("page-2".to_owned())),
            ]
        );
        // A search without the tab's section has nothing more, and asks nothing.
        let none = client
            .search_more_request(
                42,
                "query",
                SearchKind::Albums,
                Some(SearchSections::default()),
                None,
                &canceled,
                |_, _, _| panic!("No request without a section"),
            )
            .unwrap();
        assert!(none.albums.is_empty() && none.next.is_none());
    }
}

#[cfg(test)]
mod playlist_action_tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[ignore = "requires a saved VK Fast session and only reads native playlist permissions"]
    fn native_playlist_edit_permissions_readonly() {
        let (profile, tokens) = crate::vk::music_session_store::restore_session()
            .unwrap()
            .unwrap();
        let client = WebAudioClient::new_token(tokens).unwrap();
        client.verify_owner(profile.id).unwrap();
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(profile.id, &canceled).unwrap();
        let response = client
            .detail_request(
                profile.id,
                generation,
                "audio.getPlaylists",
                vec![
                    ("owner_id", profile.id.to_string()),
                    ("count", "100".into()),
                    ("offset", "0".into()),
                ],
                &canceled,
            )
            .unwrap();
        let rows = response.get("items").and_then(Value::as_array).unwrap();
        println!(
            "playlist permissions: rows={}, permissions_present={}, edit_true={}, edit_false={}, following={}, original={}, own={}, albums={}",
            rows.len(),
            rows.iter()
                .filter(|row| row.get("permissions").is_some())
                .count(),
            rows.iter()
                .filter(|row| row["permissions"]["edit"] == true)
                .count(),
            rows.iter()
                .filter(|row| row["permissions"]["edit"] == false)
                .count(),
            rows.iter()
                .filter(|row| row["is_following"] == true)
                .count(),
            rows.iter()
                .filter(|row| row.get("original").is_some())
                .count(),
            rows.iter()
                .filter(|row| row["owner_id"].as_i64() == Some(profile.id))
                .count(),
            rows.iter().filter(|row| row["type"] == "album").count()
        );
    }

    fn client() -> WebAudioClient {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        {
            let mut state = client.state.lock().unwrap();
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-native-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(-200, 1)],
                previous_source: MixSource::Personal,
            });
            state.streams.insert(
                (-200, 7),
                StreamInfo {
                    access_key: Some(Zeroizing::new("source-access".into())),
                    original_url: Some(Zeroizing::new(
                        "https://audio.example.test/source.mp3".into(),
                    )),
                    ..Default::default()
                },
            );
        }
        client
    }

    fn playlist(owner: i64) -> AlbumRef {
        AlbumRef {
            owner_id: owner,
            id: 10,
            title: "Editable".into(),
            access_key: Some("playlist-access".into()),
            cover_url: None,
        }
    }

    fn editable(owner: i64) -> Value {
        json!({"owner_id":owner,"id":10,"title":"Editable","type":"playlist","permissions":{"edit":true}})
    }

    #[test]
    fn playlist_edit_permission_never_follows_local_owner_or_saved_copy_identity() {
        let cases = [
            (editable(42), true),
            (editable(-200), true),
            (
                json!({"owner_id":42,"id":10,"title":"Missing permission"}),
                false,
            ),
            (
                json!({"owner_id":42,"id":10,"title":"Following","permissions":{"edit":true},"is_following":true,
                "original":{"owner_id":-9,"playlist_id":2}}),
                false,
            ),
            (
                json!({"owner_id":42,"id":10,"title":"Album","type":"album","permissions":{"edit":true}}),
                false,
            ),
            (
                json!({"owner_id":42,"id":10,"title":"Album","type":1,"permissions":{"edit":true}}),
                false,
            ),
            (
                json!({"owner_id":42,"id":-10,"title":"Generated","permissions":{"edit":true}}),
                false,
            ),
            (
                json!({"owner_id":42,"id":10,"title":"String permission","permissions":{"edit":"true"}}),
                false,
            ),
        ];
        // Independent rows check the field while retaining read-only rows for
        // the sidebar/search rather than filtering those public lists away.
        for (row, expected) in cases {
            assert_eq!(playlist_can_add_tracks(&row), expected);
            let parsed = parse_user_playlists(&json!({"items":[row]})).unwrap();
            assert_eq!(parsed.items.len(), 1);
            assert_eq!(parsed.items[0].can_add_tracks, expected);
        }
    }

    #[test]
    fn playlist_add_confirms_permission_sends_source_access_identity_and_retains_new_owner() {
        for target_owner in [42, -50] {
            let client = client();
            let target = playlist(target_owner);
            let mut calls = Vec::new();
            let owned = client
                .add_to_playlist_request(
                    42,
                    &target,
                    (-200, 7),
                    &AtomicBool::new(false),
                    |_, method, params| {
                        calls.push(method);
                        if method == "audio.getPlaylistById" {
                            assert_eq!(
                                params,
                                vec![
                                    ("owner_id", target_owner.to_string()),
                                    ("playlist_id", "10".into()),
                                    ("access_key", "playlist-access".into())
                                ]
                            );
                            Ok(json!({"playlist":editable(target_owner)}))
                        } else {
                            assert_eq!(method, "audio.addToPlaylist");
                            assert_eq!(
                                params,
                                vec![
                                    ("owner_id", target_owner.to_string()),
                                    ("playlist_id", "10".into()),
                                    ("audio_ids", "-200_7_source-access".into())
                                ]
                            );
                            Ok(json!([{"audio_id":901,"track_code":"new-tracking"}]))
                        }
                    },
                )
                .unwrap();
            assert_eq!(calls, ["audio.getPlaylistById", "audio.addToPlaylist"]);
            assert_eq!(owned, (target_owner, 901));
            let state = client.state.lock().unwrap();

            assert_eq!(state.mix.as_ref().unwrap().previous_batch, vec![(-200, 1)]);
            let new = state.streams.get(&owned).unwrap();
            assert_eq!(new.track_code.as_deref(), Some("new-tracking"));
            assert!(
                new.original_url.is_none() && new.reload_id.is_none() && new.access_key.is_none(),
                "A new owned audio must not inherit the source's credentials or reload identity"
            );
        }
    }

    #[test]
    fn playlist_removal_confirms_permission_and_sends_the_row_access_identity() {
        let client = client();
        let target = playlist(42);
        let mut calls = Vec::new();
        client
            .remove_from_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, params| {
                    calls.push(method);
                    if method == "audio.getPlaylistById" {
                        Ok(json!({"playlist":editable(42)}))
                    } else {
                        assert_eq!(method, "audio.removeFromPlaylist");
                        assert_eq!(
                            params,
                            vec![
                                ("owner_id", "42".into()),
                                ("playlist_id", "10".into()),
                                ("audio_ids", "-200_7_source-access".into())
                            ]
                        );
                        Ok(json!(1))
                    }
                },
            )
            .unwrap();
        assert_eq!(calls, ["audio.getPlaylistById", "audio.removeFromPlaylist"]);
        // An explicit refusal fails; a read-only playlist is never written.
        for (metadata, reply, writes) in [
            (editable(42), json!(0), 1),
            (
                json!({"owner_id":42,"id":10,"title":"Saved","permissions":{"edit":false}}),
                json!(1),
                0,
            ),
        ] {
            let mut written = 0;
            let result = client.remove_from_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    if method == "audio.getPlaylistById" {
                        Ok(json!({"playlist":metadata.clone()}))
                    } else {
                        written += 1;
                        Ok(reply.clone())
                    }
                },
            );
            assert_eq!(result, Err(WebAudioError::Rejected));
            assert_eq!(written, writes);
        }
    }

    #[test]
    fn reorder_moves_next_to_a_neighbour_in_my_music_or_an_own_playlist() {
        let client = client();
        for (playlist, neighbour, expected) in [
            (
                None,
                Neighbour::After((42, 5)),
                vec![
                    ("audio_id", "7".to_string()),
                    ("owner_id", "42".into()),
                    ("after", "5".into()),
                ],
            ),
            (
                Some(playlist(42)),
                Neighbour::Before((-200, 9)),
                vec![
                    ("audio_id", "7".to_string()),
                    ("owner_id", "-200".into()),
                    ("playlist_id", "10".into()),
                    ("before", "9".into()),
                ],
            ),
        ] {
            let audio = if playlist.is_some() {
                (-200, 7)
            } else {
                (42, 7)
            };
            let mut calls = Vec::new();
            client
                .reorder_audio_request(
                    42,
                    audio,
                    playlist.as_ref(),
                    neighbour,
                    &AtomicBool::new(false),
                    |_, method, params| {
                        calls.push(method);
                        if method == "audio.getPlaylistById" {
                            Ok(json!({"playlist":editable(42)}))
                        } else {
                            assert_eq!(params, expected);
                            Ok(json!(1))
                        }
                    },
                )
                .unwrap();
            assert_eq!(calls.last(), Some(&"audio.reorder"));
            assert_eq!(calls.len(), if playlist.is_some() { 2 } else { 1 });
        }
        let never = |_: u64,
                     _: &'static str,
                     _: Vec<(&'static str, String)>|
         -> Result<Value, WebAudioError> { panic!("no request expected") };
        // Foreign rows in My music, foreign playlists and self-neighbours
        // are refused before any request.
        assert_eq!(
            client.reorder_audio_request(
                42,
                (-1, 7),
                None,
                Neighbour::After((42, 5)),
                &AtomicBool::new(false),
                never
            ),
            Err(WebAudioError::WrongAccount)
        );
        assert_eq!(
            client.reorder_audio_request(
                42,
                (42, 7),
                Some(&playlist(-50)),
                Neighbour::After((42, 5)),
                &AtomicBool::new(false),
                never
            ),
            Err(WebAudioError::WrongAccount)
        );
        assert_eq!(
            client.reorder_audio_request(
                42,
                (42, 7),
                None,
                Neighbour::Before((42, 7)),
                &AtomicBool::new(false),
                never
            ),
            Err(WebAudioError::Format)
        );
        let refused = client.reorder_audio_request(
            42,
            (42, 7),
            None,
            Neighbour::After((42, 5)),
            &AtomicBool::new(false),
            |_, _, _| Ok(json!(0)),
        );
        assert_eq!(refused, Err(WebAudioError::Rejected));
    }

    #[test]
    fn release_titles_come_from_the_release_itself() {
        let client = client();
        let mut ep = playlist(-2000);
        ep.access_key = Some("ep-access".into());
        for (reply, expected) in [
            (
                json!({"playlist":{"owner_id":-2000,"id":10,"title":"BANANATEKK - Versions"}}),
                Ok(Some("BANANATEKK - Versions".to_string())),
            ),
            (
                json!({"owner_id":-2000,"id":10,"title":"Unnamed"}),
                Ok(None),
            ),
            (
                json!({"owner_id":-2000,"id":11,"title":"Other"}),
                Err(WebAudioError::Format),
            ),
        ] {
            let title = client.collection_title_request(
                42,
                &ep,
                &AtomicBool::new(false),
                |_, method, params| {
                    assert_eq!(method, "audio.getPlaylistById");
                    assert_eq!(
                        params,
                        vec![
                            ("owner_id", "-2000".to_string()),
                            ("playlist_id", "10".into()),
                            ("access_key", "ep-access".into()),
                        ]
                    );
                    Ok(reply.clone())
                },
            );
            assert_eq!(title, expected);
        }
    }

    #[test]
    fn stale_or_read_only_playlist_metadata_is_rejected_before_any_write() {
        let client = client();
        let target = playlist(42);
        for metadata in [
            json!({"owner_id":42,"id":10,"title":"Saved","permissions":{"edit":false}}),
            json!({"owner_id":42,"id":10,"title":"Saved","permissions":{"edit":true},"is_following":true}),
            editable(99),
        ] {
            let mut calls = 0;
            let result = client.add_to_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    calls += 1;
                    assert_eq!(method, "audio.getPlaylistById");
                    Ok(metadata.clone())
                },
            );
            assert!(matches!(
                result,
                Err(WebAudioError::Rejected | WebAudioError::Format)
            ));
            assert_eq!(calls, 1);
        }
        assert!(
            !client
                .state
                .lock()
                .unwrap()
                .streams
                .contains_key(&(42, 901))
        );
    }

    #[test]
    fn playlist_add_rejects_invalid_account_cancel_or_generation_before_mutation() {
        let client = client();
        let target = playlist(42);
        assert!(matches!(
            client.add_to_playlist_request(
                99,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, _, _| panic!("wrong account reached request")
            ),
            Err(WebAudioError::WrongAccount)
        ));
        assert!(matches!(
            client.add_to_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(true),
                |_, _, _| panic!("canceled request reached API")
            ),
            Err(WebAudioError::Canceled)
        ));
        let canceled = AtomicBool::new(false);
        let mut calls = 0;
        assert!(matches!(
            client.add_to_playlist_request(42, &target, (-200, 7), &canceled, |_, method, _| {
                calls += 1;
                assert_eq!(method, "audio.getPlaylistById");
                canceled.store(true, Ordering::Release);
                Ok(editable(42))
            }),
            Err(WebAudioError::Canceled)
        ));
        assert_eq!(calls, 1);
        let stale = super::playlist_action_tests::client();
        let mut calls = 0;
        assert!(matches!(
            stale.add_to_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    calls += 1;
                    assert_eq!(method, "audio.getPlaylistById");
                    stale.accept_profile(42).unwrap();
                    Ok(editable(42))
                }
            ),
            Err(WebAudioError::Unverified)
        ));
        assert_eq!(calls, 1);
    }

    #[test]
    fn playlist_add_never_retries_failures_and_requires_a_confirmed_new_audio_id() {
        let client = client();
        let target = playlist(42);
        let mut calls = 0;
        assert!(matches!(
            client.add_to_playlist_request(
                42,
                &target,
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    calls += 1;
                    if method == "audio.getPlaylistById" {
                        Ok(editable(42))
                    } else {
                        Err(WebAudioError::Network)
                    }
                }
            ),
            Err(WebAudioError::Network)
        ));
        assert_eq!(calls, 2);
        for value in [
            json!(true),
            json!(1),
            json!([]),
            json!([{"audio_id":0}]),
            json!([{"audio_id":9},{"audio_id":10}]),
            json!([{"audio_id":9,"owner_id":99}]),
        ] {
            assert!(matches!(
                parse_playlist_add(&value, 42),
                Err(WebAudioError::Format)
            ));
        }
        assert_eq!(
            parse_playlist_add(&json!([{"audio_id":"901"}]), 42).unwrap(),
            ((42, 901), None)
        );
        assert!(
            !client
                .state
                .lock()
                .unwrap()
                .streams
                .contains_key(&(42, 901))
        );
    }

    #[test]
    fn playlist_add_cannot_append_multiple_audio_ids_through_an_access_key() {
        let client = client();
        client
            .state
            .lock()
            .unwrap()
            .streams
            .get_mut(&(-200, 7))
            .unwrap()
            .access_key = Some(Zeroizing::new("key,99_123".into()));
        let mut calls = 0;
        assert!(matches!(
            client.add_to_playlist_request(
                42,
                &playlist(42),
                (-200, 7),
                &AtomicBool::new(false),
                |_, method, _| {
                    calls += 1;
                    assert_eq!(method, "audio.getPlaylistById");
                    Ok(editable(42))
                }
            ),
            Err(WebAudioError::Format)
        ));
        assert_eq!(calls, 1);
    }
}

#[cfg(test)]
mod playlist_creation_tests {
    use super::*;
    use serde_json::json;

    fn client() -> WebAudioClient {
        let client = WebAudioClient::synthetic();
        client.accept_profile(42).unwrap();
        client
    }

    fn created() -> Value {
        json!({"owner_id":42,"id":71,"title":"My &amp; music","description":"","count":0,"permissions":{"edit":true}})
    }

    #[test]
    fn creation_sends_one_native_empty_playlist_request_and_keeps_library_and_radio_state() {
        let client = client();
        let generation = {
            let mut state = client.state.lock().unwrap();
            state.streams.insert(
                (-9, 7),
                StreamInfo {
                    original_url: Some(Zeroizing::new(
                        "https://audio.example.test/song.mp3".into(),
                    )),
                    ..Default::default()
                },
            );
            state.mix = Some(MixSession {
                token: Zeroizing::new("synthetic-radio-token".into()),
                expires: now() + 3600,
                api_host: "web.api.vk.ru",
                previous_batch: vec![(-9, 7)],
                previous_source: MixSource::Personal,
            });
            state.generation
        };
        let mut calls = 0;
        let playlist = client
            .create_playlist_request(
                42,
                "  My & music  ",
                &AtomicBool::new(false),
                |returned_generation, method, params| {
                    calls += 1;
                    assert_eq!(returned_generation, generation);
                    assert_eq!(method, "audio.createPlaylist");
                    assert_eq!(
                        params,
                        [
                            ("owner_id", "42".into()),
                            ("title", "My & music".into()),
                            ("description", String::new()),
                            ("audio_ids", String::new())
                        ]
                    );
                    Ok(created())
                },
            )
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!((playlist.album.owner_id, playlist.album.id), (42, 71));
        assert_eq!(playlist.album.title, "My & music");
        assert_eq!(playlist.track_count, Some(0));
        assert!(playlist.can_add_tracks);
        assert!(playlist.subtitle.is_empty());
        let state = client.state.lock().unwrap();
        assert_eq!(state.generation, generation);

        assert_eq!(state.streams.len(), 1);
        assert_eq!(state.mix.as_ref().unwrap().previous_batch, [(-9, 7)]);
    }

    #[test]
    fn creation_validates_names_before_dispatch_and_counts_unicode_characters() {
        let client = client();
        for title in [
            String::new(),
            " \t\n ".into(),
            "Name\ninside".into(),
            "nul\0name".into(),
            "a".repeat(PLAYLIST_TITLE_MAX_CHARS + 1),
        ] {
            assert!(matches!(
                client.create_playlist_request(
                    42,
                    &title,
                    &AtomicBool::new(false),
                    |_, _, _| panic!("Invalid name reached API")
                ),
                Err(WebAudioError::Format)
            ));
        }
        let title = "Я".repeat(PLAYLIST_TITLE_MAX_CHARS);
        let playlist = client
            .create_playlist_request(42, &title, &AtomicBool::new(false), |_, _, params| {
                assert_eq!(params[1].1, title);
                Ok(json!({"owner_id":42,"id":71,"title":title,"count":0}))
            })
            .unwrap();
        assert_eq!(
            playlist.album.title.chars().count(),
            PLAYLIST_TITLE_MAX_CHARS
        );
        assert!(
            !playlist.can_add_tracks,
            "Missing native permission must wait for the sidebar refresh"
        );
    }

    #[test]
    fn creation_rejects_wrong_owner_and_cancellation_without_dispatching() {
        let client = client();
        for owner in [0, -42, 43] {
            assert!(matches!(
                client.create_playlist_request(
                    owner,
                    "Playlist",
                    &AtomicBool::new(false),
                    |_, _, _| panic!("Wrong account reached API")
                ),
                Err(WebAudioError::WrongAccount)
            ));
        }
        assert!(matches!(
            client.create_playlist_request(
                42,
                "Playlist",
                &AtomicBool::new(true),
                |_, _, _| panic!("Canceled request reached API")
            ),
            Err(WebAudioError::Canceled)
        ));
    }

    #[test]
    fn creation_discards_canceled_or_stale_generation_replies() {
        let client = client();
        let canceled = AtomicBool::new(false);
        assert!(matches!(
            client.create_playlist_request(42, "Playlist", &canceled, |_, _, _| {
                canceled.store(true, Ordering::Release);
                Ok(created())
            }),
            Err(WebAudioError::Canceled)
        ));
        assert!(matches!(
            client.create_playlist_request(42, "Playlist", &AtomicBool::new(false), |_, _, _| {
                client.accept_profile(42).unwrap();
                Ok(created())
            }),
            Err(WebAudioError::Unverified)
        ));
    }

    #[test]
    fn creation_requires_direct_confirmed_account_playlist_metadata_and_native_permission() {
        let client = client();
        for response in [
            json!(1),
            json!(null),
            json!({"playlist":created()}),
            json!({"owner_id":42,"id":0,"title":"Invalid"}),
            json!({"owner_id":42,"id":-71,"title":"Generated"}),
            json!({"owner_id":42,"id":71}),
            json!({"owner_id":42,"id":71,"title":"   "}),
        ] {
            assert!(matches!(
                client.create_playlist_request(
                    42,
                    "Playlist",
                    &AtomicBool::new(false),
                    |_, _, _| Ok(response.clone())
                ),
                Err(WebAudioError::Format)
            ));
        }
        for owner in [0, -42, 43] {
            assert!(matches!(
                client.create_playlist_request(
                    42,
                    "Playlist",
                    &AtomicBool::new(false),
                    |_, _, _| Ok(json!({"owner_id":owner,"id":71,"title":"Other owner"}))
                ),
                Err(WebAudioError::WrongAccount)
            ));
        }
        let playlist = client
            .create_playlist_request(42, "Playlist", &AtomicBool::new(false), |_, _, _| {
                Ok(json!({"owner_id":42,"id":71,"title":"Playlist","permissions":{"edit":false}}))
            })
            .unwrap();
        assert!(!playlist.can_add_tracks);
    }

    #[test]
    fn creation_never_retries_an_ambiguous_or_rejected_mutation() {
        let client = client();
        for error in [
            WebAudioError::Network,
            WebAudioError::Timeout,
            WebAudioError::Rejected,
            WebAudioError::Expired,
        ] {
            let mut calls = 0;
            let returned = client.create_playlist_request(
                42,
                "Playlist",
                &AtomicBool::new(false),
                |_, _, _| {
                    calls += 1;
                    Err(error.clone())
                },
            );
            assert!(matches!(returned, Err(actual) if actual == error));
            assert_eq!(calls, 1);
        }
    }
}

#[cfg(test)]
mod reported_track_count_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_items_without_zero_count_do_not_establish_an_empty_playlist() {
        let reference = AlbumRef {
            id: 71,
            owner_id: 42,
            title: "Fixture".into(),
            access_key: None,
            cover_url: None,
        };
        for count in [Some(0), Some(7), None] {
            let mut source = json!({"id":71,"owner_id":42,"title":"Fixture"});
            if let Some(count) = count {
                source["count"] = json!(count);
            }
            let mut page = parse_album_page(&source, &reference).unwrap();
            assert_eq!(page.confirmed_empty(), count == Some(0));
            page.observe_track_count(Some(0));
            assert_eq!(page.confirmed_empty(), count != Some(7));
            if count == Some(7) {
                assert_eq!(page.total_tracks, Some(7));
            }
        }
    }
}

#[cfg(test)]
mod token_mode_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_token_rejects_invalid_tokens_and_tracks_renewals() {
        assert!(
            WebAudioClient::new_token(TokenSession {
                access_token: Zeroizing::new(String::new()),
                exchange_token: None,
            })
            .is_err()
        );
        assert!(
            WebAudioClient::new_token(TokenSession {
                access_token: Zeroizing::new("vk1.a.good".into()),
                exchange_token: Some(Zeroizing::new("bad exchange".into())),
            })
            .is_err()
        );

        let client = WebAudioClient::new_token(TokenSession {
            access_token: Zeroizing::new("vk1.a.synthetic-1".into()),
            exchange_token: Some(Zeroizing::new("synthetic-exchange-1".into())),
        })
        .expect("valid token client");
        assert!(client.take_token_update().is_none());

        let renewed = client
            .apply_renewed_tokens(TokenSession {
                access_token: Zeroizing::new("vk1.a.synthetic-2".into()),
                exchange_token: Some(Zeroizing::new("synthetic-exchange-2".into())),
            })
            .expect("apply renewal");
        assert_eq!(renewed.token.as_str(), "vk1.a.synthetic-2");
        assert_eq!(renewed.api_host, vk_tokens::API_HOST);

        let update = client.take_token_update().expect("pending token update");
        assert_eq!(update.access_token.as_str(), "vk1.a.synthetic-2");
        assert_eq!(
            update.exchange_token.as_deref().map(String::as_str),
            Some("synthetic-exchange-2")
        );
        assert!(client.take_token_update().is_none());
    }

    #[test]
    fn token_mode_marks_refresh_needed_on_token_expired_and_retries_read() {
        let client = WebAudioClient::new_token(TokenSession {
            access_token: Zeroizing::new("vk1.a.old".into()),
            exchange_token: Some(Zeroizing::new("synthetic-ex".into())),
        })
        .unwrap();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(42, &canceled).unwrap();
        let mut fetches = 0usize;
        let mut requests = 0usize;
        let result = client.detail_request_with(
            42,
            generation,
            "audio.get",
            &canceled,
            || {
                fetches += 1;
                let tok = if fetches == 1 {
                    "vk1.a.old"
                } else {
                    "vk1.a.refreshed"
                };
                Ok(MixSession {
                    token: Zeroizing::new(tok.into()),
                    expires: now() + 3600,
                    api_host: vk_tokens::API_HOST,
                    previous_batch: Vec::new(),
                    previous_source: MixSource::Personal,
                })
            },
            |session| {
                requests += 1;
                if session.token.as_str() == "vk1.a.old" {
                    Err(WebAudioError::TokenExpired)
                } else {
                    Ok(json!({"count": 1, "items": []}))
                }
            },
        );
        assert!(result.is_ok());
        assert_eq!(fetches, 2);
        assert_eq!(requests, 2);
        assert!(client.state.lock().unwrap().token_needs_refresh);
    }

    #[test]
    fn api_library_page_and_audio_get_by_id_populate_playable_streams_without_cookies() {
        let page_value = json!({
            "count": 2,
            "items": [{
                "owner_id": 42,
                "id": 101,
                "artist": "Synthetic Artist",
                "title": "Synthetic Track",
                "duration": 180,
                "url": "https://cs1-88v4.vkuseraudio.net/p1/synthetic.mp3",
                "access_key": "synthetic-key"
            }]
        });
        let (page, streams) = parse_audio_get_page(&page_value, 0).expect("parsed api page");
        assert_eq!(page.count, Some(2));
        assert_eq!(page.exhausted, Some(false));
        assert_eq!(page.items.len(), 1);
        assert!(page.items[0].url.is_none());
        assert!(streams.contains_key(&(42, 101)));

        let client = WebAudioClient::new_token(TokenSession {
            access_token: Zeroizing::new("vk1.a.synthetic".into()),
            exchange_token: None,
        })
        .unwrap();
        client.accept_profile(42).unwrap();
        let canceled = AtomicBool::new(false);
        let generation = client.home_owner(42, &canceled).unwrap();
        client
            .commit_home_streams(42, generation, streams, &canceled)
            .unwrap();
        let url = client.resolve((42, 101)).expect("direct url resolve");
        assert_eq!(url, "https://cs1-88v4.vkuseraudio.net/p1/synthetic.mp3");

        let by_id = json!([{
            "owner_id": 42,
            "id": 202,
            "artist": "Synthetic Artist",
            "title": "Reloaded",
            "duration": 200,
            "url": "https://cs1-88v4.vkuseraudio.net/p2/reloaded.mp3"
        }]);
        let row = parse_audio_get_by_id_row(&by_id, (42, 202)).expect("matching row");
        client
            .commit_reload_metadata(42, generation, (42, 202), row)
            .unwrap();
        assert_eq!(
            client.resolve((42, 202)).unwrap(),
            "https://cs1-88v4.vkuseraudio.net/p2/reloaded.mp3"
        );
        assert!(parse_audio_get_by_id_row(&by_id, (42, 999)).is_err());
    }

    #[test]
    fn api_method_url_includes_active_vk_language() {
        vk_tokens::set_language(crate::i18n::Language::Russian);
        assert_eq!(
            WebAudioClient::api_method_url(
                vk_tokens::API_HOST,
                "catalog.getAudio",
                vk_tokens::api_lang(),
            ),
            "https://api.vk.ru/method/catalog.getAudio?v=5.289&lang=ru"
        );
        vk_tokens::set_language(crate::i18n::Language::English);
        assert_eq!(
            WebAudioClient::api_method_url(
                vk_tokens::API_HOST,
                "catalog.getAudio",
                vk_tokens::api_lang(),
            ),
            "https://api.vk.ru/method/catalog.getAudio?v=5.289&lang=en"
        );
        vk_tokens::set_language(crate::i18n::Language::Russian);
    }
}
