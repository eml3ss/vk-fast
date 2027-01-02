use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{self, Align, Color32, Frame, Layout, RichText, Sense};
use zeroize::Zeroize;

/// Requests whose worker stops asking VK once nobody waits for the answer.
macro_rules! cancel_on_drop {
    ($($request:ident),+ $(,)?) => {$(
        impl Drop for $request {
            fn drop(&mut self) {
                self.canceled.store(true, Ordering::Release);
            }
        }
    )+};
}

mod album_titles;
mod app_diagnostics;
mod appearance_app;
mod audio_upload_app;
mod auth_app;
mod cache_app;
#[cfg(test)]
mod crossfade_tests;
#[cfg(test)]
mod current_settings_tests;
mod detail_app;
mod discography_app;
mod discord_rpc_app;
mod download_app;
mod elsewhere;
mod explore_app;
mod home_app;
mod left_panel_app;
mod library_app;
mod library_check;
#[cfg(test)]
mod library_membership_tests;
mod library_search;
mod links_app;
#[cfg(test)]
mod list_search_tests;
mod list_tail;
mod listening_app;
mod local_music_app;
mod lyrics_app;
mod mini_player_app;
mod mix_app;
mod mix_prepare;
mod nav_tabs;
mod notice_fade;
mod order_list;
#[cfg(test)]
mod owner_page_tests;
mod page_age;
mod playback_app;
mod playback_retry;
mod player_bar_app;
mod playlist_actions;
mod playlist_add_app;
mod playlist_removal;
mod quality_app;
mod queue_app;
mod recent_app;
mod recommendations_app;
mod remote_app;
#[cfg(test)]
mod reveal_tests;
mod right_panel_app;
mod row_drag;
mod row_moves;
mod screen_cache_app;
mod search_app;
mod search_popup_app;
mod settings_app;
mod settings_scroll;
mod sidebar_playlists_app;
mod sound_info_app;
mod system_media_app;
mod track_actions_app;
mod track_list_app;
mod track_reorder;
mod track_sort;
mod track_view_cache;
mod tray_app;
#[cfg(test)]
mod unavailable_library_tests;
mod unavailable_playback;
#[cfg(any(windows, target_os = "macos", test))]
mod update_app;

use crate::{
    audio::audio_cache::{AudioCache, CacheKey, CacheStats},
    audio::play_order::{PlaybackOrder, RepeatMode},
    audio::playback::{PlaybackError, PlaybackState, Player},
    audio::playback_resume,
    covers::avatar_cache::AvatarCache,
    covers::cover_art::{self, CoverCache},
    i18n::Language,
    model::{AlbumRef, ArtistRef, AudioPage, Profile, Track, demo_tracks},
    storage::library_cache,
    storage::preferences,
    storage::recent_cache,
    ui::detail_ui,
    ui::history_buttons,
    ui::home_ui,
    ui::icons::{self, Icon},
    ui::keybinds,
    ui::playlist_create_ui,
    ui::playlist_ui,
    ui::repaint_target::RepaintTarget,
    ui::scrolling::Scrolling,
    ui::search_ui,
    ui::seek_bar,
    ui::settings_search::{self, Query as SettingsQuery, Setting},
    ui::tab_swipe,
    ui::theme,
    ui::titlebar,
    ui::track_menu,
    vk::api::{ApiClient, ApiError},
    vk::music_session_store,
    vk::password_auth,
    vk::qr_auth,
    vk::release_info,
};

const PLAYER_PADDING_Y: i8 = 8;
/// Default outer widths of the left navigation and the right lyrics/queue panel.
pub(crate) const DEFAULT_PANEL_WIDTHS: [f32; 2] = [252.0, 340.0];
/// Allowed outer widths; the central page always keeps `MIN_CONTENT_WIDTH`.
/// The minimum keeps the Russian "Библиотека" heading clear of its buttons.
pub(crate) const LEFT_PANEL_WIDTHS: (f32, f32) = (238.0, 420.0);
/// Outer width of the left sidebar when collapsed to icons only.
pub(crate) const LEFT_PANEL_COLLAPSED_WIDTH: f32 = 72.0;
/// Dragging an expanded left sidebar past its minimum width snaps it to icons;
/// pulling back right during the same drag re-expands with hysteresis.
const LEFT_PANEL_COLLAPSE_THRESHOLD: f32 = 168.0;
const LEFT_PANEL_REEXPAND_THRESHOLD: f32 = 195.0;
/// Dragging a collapsed left sidebar outward expands it; pulling back left
/// during the same drag re-collapses with hysteresis.
const LEFT_PANEL_EXPAND_THRESHOLD: f32 = 125.0;
const LEFT_PANEL_RECOLLAPSE_THRESHOLD: f32 = 100.0;
pub(crate) const RIGHT_PANEL_WIDTHS: (f32, f32) = (260.0, 560.0);
const MIN_CONTENT_WIDTH: f32 = 380.0;
/// A save is several changes to the themes folder in a row: read it once
/// they settle.
const THEME_FILES_SETTLE: Duration = Duration::from_millis(300);
const LEFT_PANEL_ID: &str = "account";
pub(crate) const RIGHT_PANEL_ID: &str = "playback-queue-panel";
/// The moving pill of the sidebar's pages and playlists (`nav_pill`).
pub(crate) const SIDEBAR_PILL: &str = "sidebar-pill";
/// The moving pill of the settings sections.
const SETTINGS_PILL: &str = "settings-pill";
const PLAYER_TIME_GAP: f32 = 2.0;
const PLAYER_COLUMN_GAP: f32 = 16.0;
const PLAYER_SIDE_MIN_WIDTH: f32 = 224.0;
const PLAYER_TRANSPORT_WIDTH: f32 = 38.0 * 5.0 + 10.0 * 4.0;

fn write_profile_metadata(profile: &Profile) -> bool {
    cfg!(test) || music_session_store::update_profile(profile).is_ok()
}

/// The header's margins: the window's own buttons sit this far from the
/// window's top right corner, under fullscreen lyrics too.
pub(super) const HEADER_MARGIN: egui::Margin = egui::Margin::symmetric(8, 6);

fn player_seek_rect(body: egui::Rect, compact: bool, time_width: f32) -> egui::Rect {
    let width = if compact {
        let minimum = PLAYER_TRANSPORT_WIDTH.max(time_width * 2.0 + PLAYER_TIME_GAP * 2.0 + 80.0);
        (body.width() - 2.0 * (PLAYER_SIDE_MIN_WIDTH + PLAYER_COLUMN_GAP))
            .max(minimum)
            .min(520.0)
            .min(body.width())
    } else {
        body.width()
    };
    egui::Rect::from_center_size(
        egui::pos2(
            body.center().x,
            body.bottom() - seek_bar::CONTROL_HEIGHT * 0.5,
        ),
        egui::vec2(width, seek_bar::CONTROL_HEIGHT),
    )
}

fn save_seek_layout(compact: bool) -> bool {
    cfg!(test) || preferences::save_compact_seek_bar(compact).is_ok()
}

fn save_volume_value(volume: f32) -> bool {
    cfg!(test) || preferences::save_volume(volume).is_ok()
}

fn save_titlebar_choice(system: bool) -> bool {
    cfg!(test) || preferences::save_system_titlebar(system).is_ok()
}

fn save_click_behavior(double_click: bool) -> bool {
    cfg!(test) || preferences::save_double_click_to_play(double_click).is_ok()
}

fn save_tray_preference(enabled: bool) -> bool {
    cfg!(test) || preferences::save_minimize_to_tray(enabled).is_ok()
}

fn save_logging_preference(enabled: bool) -> bool {
    cfg!(test) || preferences::save_logging_enabled(enabled).is_ok()
}

fn configure_logging(enabled: bool) -> bool {
    cfg!(test) || crate::diagnostics::set_enabled(enabled).is_ok()
}

fn save_discord_preference(enabled: bool) -> bool {
    cfg!(test) || preferences::save_discord_rpc_enabled(enabled).is_ok()
}

fn track_double_click(ui: &egui::Ui, response: &egui::Response, eligible: bool) -> bool {
    if !ui.input(|input| input.pointer.button_clicked(egui::PointerButton::Primary)) {
        return false;
    }
    let state_id = egui::Id::new("track-row-click-pair");
    let now = ui.input(|input| input.time);
    let limits = ui.ctx().options(|options| {
        (
            options.input_options.max_double_click_delay,
            options.input_options.max_click_dist,
        )
    });
    ui.ctx().data_mut(|data| {
        let previous = data.get_temp::<(egui::Id, egui::Pos2, f64)>(state_id);
        if !eligible {
            if previous.is_some_and(|(id, _, _)| id == response.id) {
                data.remove::<(egui::Id, egui::Pos2, f64)>(state_id);
            }
            return false;
        }
        let Some(position) = response.interact_pointer_pos() else {
            return false;
        };
        let paired = previous.is_some_and(|(id, point, at)| {
            id == response.id
                && now >= at
                && now - at < limits.0
                && point.distance(position) < limits.1
        });
        if paired {
            data.remove::<(egui::Id, egui::Pos2, f64)>(state_id);
        } else {
            data.insert_temp(state_id, (response.id, position, now));
        }
        paired
    })
}

fn release_pointer_focus(response: &egui::Response) {
    if response
        .ctx
        .input(|input| input.pointer.button_released(egui::PointerButton::Primary))
        && (response.clicked_by(egui::PointerButton::Primary)
            || response.drag_stopped_by(egui::PointerButton::Primary))
    {
        response
            .ctx
            .memory_mut(|memory| memory.surrender_focus(response.id));
        let frame = response.ctx.cumulative_frame_nr();
        response.ctx.data_mut(|data| {
            data.insert_temp(egui::Id::new("player-pointer-release-frame"), frame)
        });
    }
}

#[derive(Clone, Copy)]
struct PlayerTimeSlots {
    key: Option<(i64, i64)>,
    duration: u32,
    width: f32,
}

fn write_library_snapshot(owner: i64, tracks: &[Track]) -> bool {
    // UI tests use synthetic accounts; filesystem behavior is covered by
    // library_cache's isolated temporary-directory tests.
    cfg!(test) || library_cache::save(owner, tracks).is_ok()
}

fn read_recent_snapshot(owner: i64) -> Vec<Track> {
    if cfg!(test) {
        Vec::new()
    } else {
        recent_cache::load(owner).unwrap_or_default()
    }
}

fn write_recent_snapshot(owner: i64, tracks: &[Track]) -> bool {
    cfg!(test) || recent_cache::save(owner, tracks).is_ok()
}

fn read_playback_resume(owner: i64) -> Option<playback_resume::Snapshot> {
    if cfg!(test) {
        None
    } else {
        playback_resume::load(owner).ok().flatten()
    }
}

fn write_playback_resume(owner: i64, snapshot: &playback_resume::Snapshot) -> bool {
    cfg!(test) || playback_resume::save(owner, snapshot).is_ok()
}

struct Session {
    profile: Profile,
    cache_warning: bool,
    music: Option<ApiClient>,
}

struct RefreshedProfile {
    profile: Profile,
    cache_warning: bool,
}

enum Reply {
    Connected(
        Box<Session>,
        Option<UiError>,
        bool,
        Vec<Track>,
        Vec<Track>,
        Option<Box<playback_resume::Snapshot>>,
        /// The saved Home and sidebar, with a saved sign-in.
        Option<Box<screen_cache_app::Snapshot>>,
    ),
    NoSavedSession,
    Audio(AudioPage, bool, Option<RefreshedProfile>),
}

/// Sizes and places of what VK Fast keeps on this computer, for Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StorageInfo {
    covers: Option<u64>,
    covers_path: Option<std::path::PathBuf>,
    audio_path: Option<std::path::PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StorageAction {
    Info,
    ClearCovers,
}

enum CacheAction {
    Info,
    Apply(u64),
    Clear,
    /// One-time startup maintenance (PCM cleanup, age sweep, limit prune).
    Startup(u16),
    /// Remove the tracks not played for these many days.
    Sweep(u16),
}

#[derive(Clone, Default, PartialEq, Eq)]
enum MusicPage {
    Home,
    Search(String),
    #[default]
    Library,
    Recent,
    /// VK's music catalog: its tabs, or a page opened from them.
    Explore(Option<crate::vk::api::ExploreLink>),
    Artist(ArtistRef),
    Album(AlbumRef),
    Playlist(AlbumRef),
    Owner(crate::vk::api::PlaylistCreator),
    TrackAlbum((i64, i64), String),
    /// An artist's tracks in My music, opened from the artist's page.
    ArtistLibrary(ArtistRef),
    /// An artist's full list of popular tracks, opened from the artist's page.
    ArtistPopular(ArtistRef),
    /// An artist's whole discography with every release laid open, opened
    /// by "Open list" beside the artist page's latest releases.
    ArtistDiscography(ArtistRef),
    /// Tracks from a folder on this computer, a playlist pinned first in
    /// the sidebar library.
    LocalFiles,
}

impl MusicPage {
    /// The page the window opens on, by the "Page at start" setting.
    fn start(page: preferences::StartPage) -> Self {
        match page {
            preferences::StartPage::Home => Self::Home,
            preferences::StartPage::Library => Self::Library,
        }
    }

    fn detail_key(&self) -> Option<String> {
        match self {
            Self::Artist(artist) => Some(if artist.id.is_empty() {
                format!("artist-name:{}", artist.name)
            } else {
                format!("artist:{}", artist.id)
            }),
            Self::Album(album) => Some(format!("album:{}_{}", album.owner_id, album.id)),
            Self::Playlist(playlist) => {
                Some(format!("playlist:{}_{}", playlist.owner_id, playlist.id))
            }
            Self::TrackAlbum(key, _) => Some(format!("track-album:{}_{}", key.0, key.1)),
            Self::Owner(creator) => Some(format!("owner:{}", creator.owner_id)),
            _ => None,
        }
    }

    /// The detail page whose data this page shows: a discography is drawn
    /// from its artist's page, so both share one load.
    fn data_page(&self) -> Option<Self> {
        match self {
            Self::ArtistDiscography(artist) => Some(Self::Artist(artist.clone())),
            page => page.detail_key().map(|_| page.clone()),
        }
    }

    fn data_key(&self) -> Option<String> {
        self.data_page().and_then(|page| page.detail_key())
    }
}

#[derive(Clone)]
enum DetailPage {
    Artist(crate::vk::api::ArtistPage),
    Album(crate::vk::api::AlbumPage),
    Playlist(crate::vk::api::AlbumPage),
    Owner(crate::vk::api::OwnerPage),
}

impl DetailPage {
    fn tracks(&self) -> &[Track] {
        match self {
            Self::Artist(page) => &page.tracks,
            Self::Album(page) | Self::Playlist(page) => &page.tracks,
            Self::Owner(page) => &page.tracks,
        }
    }

    /// A list with only its first tracks yet.
    fn list_unfinished(&self) -> bool {
        match self {
            Self::Album(page) | Self::Playlist(page) => {
                page.unfinished || page.next_track.is_some()
            }
            Self::Owner(page) => page.next_track.is_some(),
            Self::Artist(_) => false,
        }
    }

    /// Shown already, with more of it on the way by the same request.
    fn unfinished(&self) -> bool {
        match self {
            Self::Album(page) | Self::Playlist(page) => page.unfinished,
            Self::Artist(page) => page.releases_pending,
            Self::Owner(_) => false,
        }
    }
}

type LibraryTailReceiver = Receiver<Result<(usize, Vec<Track>), ApiError>>;

struct DetailRequest {
    owner: i64,
    key: String,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<DetailPage, ApiError>>,
}

cancel_on_drop!(
    ArtistPopularRequest,
    MetadataRequest,
    DetailRequest,
    PlaylistCreateRequest,
    PlaylistAddRequest,
    LikeRequest,
    CatalogRequest,
    PlaylistRequest,
    HomeRequest,
    MixRequest,
);

struct ArtistPopularRequest {
    owner: i64,
    key: String,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<(Vec<Track>, bool), ApiError>>,
}

struct ArtistPopularCache {
    tracks: Vec<Track>,
    complete: bool,
}

fn artist_popular_key(artist: &ArtistRef) -> String {
    if artist.id.is_empty() {
        format!("artist-name:{}", artist.name)
    } else {
        artist.id.clone()
    }
}

struct MetadataRequest {
    owner: i64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<Vec<Track>, ApiError>>,
}

struct SearchRequest<T> {
    owner: i64,
    query: String,
    offset: usize,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<T, ApiError>>,
}

impl<T> Drop for SearchRequest<T> {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
struct SearchState {
    input: String,
    popular: Vec<String>,
    popular_requested: bool,
    popular_error: Option<ApiError>,
    popular_request: Option<SearchRequest<Vec<String>>>,
    /// The account's recent searches, newest first, and whose they are.
    history: Vec<String>,
    history_owner: Option<i64>,
    history_load: Option<(i64, mpsc::Receiver<Vec<String>>)>,
    hints: Vec<String>,
    hints_for: String,
    hints_error: Option<ApiError>,
    hints_request: Option<SearchRequest<Vec<String>>>,
    hints_due: Option<Instant>,
    /// The last suggestions shown, kept in the popup while those for the
    /// edited query load, so it does not shrink and grow with every key.
    stale_hints: Vec<String>,
    selected_hint: Option<usize>,
    /// The suggestions popup under the search field, where it hangs and
    /// where it was drawn last frame.
    popup: bool,
    popup_anchor: Option<egui::Rect>,
    /// The field is being typed in, or its popup is open: it is wide then.
    field_open: bool,
    /// How wide it is on the way there and back, from 0 to 1.
    field_motion: crate::ui::flow::Motion<bool>,
    popup_rect: Option<egui::Rect>,
    /// What the popup found for the text in the field.
    typed: TypedSearch,
    /// The results page: what was searched for and what came. Typing on
    /// does not touch it.
    results: Option<Arc<crate::vk::api::SearchResults>>,
    results_query: String,
    results_error: Option<ApiError>,
    failed_offset: usize,
    category: SearchCategory,
    swipe: tab_swipe::Swipe,
    results_request: Option<SearchRequest<crate::vk::api::SearchResults>>,
    /// The next page of a tab other than the tracks', and the tab whose
    /// last page failed (it waits for "Retry" instead of asking again).
    more_request: Option<SearchRequest<(crate::vk::api::SearchKind, crate::vk::api::SearchMore)>>,
    more_failed: Option<crate::vk::api::SearchKind>,
    more_kind: Option<crate::vk::api::SearchKind>,
    /// The last complete first page and when it came: Enter on the same
    /// query soon after shows it without asking VK again.
    fetched: Option<(String, Instant)>,
    cache: HashMap<String, Arc<crate::vk::api::SearchResults>>,
}

/// The search the popup makes by itself for the text in the field.
#[derive(Default)]
struct TypedSearch {
    query: String,
    results: Option<Arc<crate::vk::api::SearchResults>>,
    error: Option<ApiError>,
    request: Option<SearchRequest<crate::vk::api::SearchResults>>,
    /// Its tracks and artists, which arrive before its albums and playlists:
    /// the popup shows them at once.
    preview: Option<Arc<crate::vk::api::SearchResults>>,
    preview_receiver: Option<mpsc::Receiver<crate::vk::api::SearchResults>>,
}

/// How long typing pauses before the popup asks VK.
const TYPING_PAUSE: Duration = Duration::from_millis(250);
/// How long a search's first page counts as fresh for Enter.
const SEARCH_FRESH: Duration = Duration::from_secs(60);

/// Whether a tab's next page is to be asked for: half a screen before the end.
/// Tracks found by their lyrics come some twenty at a time whatever VK is asked
/// for, so once the tab is scrolled they are asked for two screens ahead, still
/// one page after another.
fn search_page_due(kind: crate::vk::api::SearchKind, offset: f32, view: f32, height: f32) -> bool {
    let lyrics = kind == crate::vk::api::SearchKind::Lyrics;
    let ahead = if lyrics && offset > 0.0 { 2.0 } else { 0.5 };
    offset + view * (1.0 + ahead) + 116.0 >= height
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SearchCategory {
    #[default]
    All,
    Tracks,
    Artists,
    Albums,
    Playlists,
    /// Tracks with the words searched for in their lyrics.
    Lyrics,
}

impl SearchCategory {
    /// The tab VK continues with "Show all", if this is one.
    fn kind(self) -> Option<crate::vk::api::SearchKind> {
        match self {
            Self::Artists => Some(crate::vk::api::SearchKind::Artists),
            Self::Albums => Some(crate::vk::api::SearchKind::Albums),
            Self::Playlists => Some(crate::vk::api::SearchKind::Playlists),
            Self::Lyrics => Some(crate::vk::api::SearchKind::Lyrics),
            Self::All | Self::Tracks => None,
        }
    }
}

impl SearchState {
    /// The text in the field is another one.
    fn edit(&mut self) {
        self.hints_request = None;
        self.typed = TypedSearch::default();
        if !self.hints.is_empty() {
            self.stale_hints = std::mem::take(&mut self.hints);
        }
        self.hints_for.clear();
        self.hints_error = None;
        self.hints_due = None;
        self.selected_hint = None;
    }

    /// The results page is of another search from here on.
    fn put(
        &mut self,
        query: String,
        results: Option<Arc<crate::vk::api::SearchResults>>,
        request: Option<SearchRequest<crate::vk::api::SearchResults>>,
    ) {
        self.swipe.clear();
        self.category = SearchCategory::All;
        self.results_query = query;
        self.results = results;
        self.results_request = request;
        self.results_error = None;
        self.failed_offset = 0;
        self.more_request = None;
        self.more_failed = None;
    }

    fn cancel_requests(&mut self) {
        self.swipe.clear();
        self.popular_request = None;
        self.hints_request = None;
        self.typed.request = None;
        self.typed.preview_receiver = None;
        self.results_request = None;
        self.more_request = None;
        self.more_failed = None;
        self.hints_due = None;
        if self.popular.is_empty() && self.popular_error.is_none() {
            self.popular_requested = false;
        }
        self.hints_for.clear();
    }
}

fn search_reply<T>(
    request: &mut Option<SearchRequest<T>>,
) -> Option<(SearchRequest<T>, Result<T, ApiError>)> {
    let pending = request.as_ref()?;
    let result = match pending.receiver.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err(ApiError::Network),
    };
    Some((request.take()?, result))
}

/// The page a VK Music link opens: a track opens its album or single.
fn link_page(target: crate::platform::link_router::Target) -> MusicPage {
    match target {
        crate::platform::link_router::Target::Track(track) => {
            MusicPage::TrackAlbum(track.key, String::new())
        }
        crate::platform::link_router::Target::Album(album) => MusicPage::Album(album),
        crate::platform::link_router::Target::Playlist(playlist) => MusicPage::Playlist(playlist),
        crate::platform::link_router::Target::Artist(artist) => MusicPage::Artist(artist),
    }
}

struct LinkTrackRequest {
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<Track, ApiError>>,
}

type LinkHandlerReply = (
    Option<Result<(), crate::platform::link_router::RouterError>>,
    crate::platform::link_router::Status,
);

enum TrackAction {
    Menu(Track, track_menu::Action),
    /// A row of the open list dropped at a new place.
    Reorder(row_drag::Move),
    ToggleLike(Track),
    Play((i64, i64)),
    /// "Shuffle" over the open list: play all of it in a fresh random order.
    Shuffle,
    Artist(ArtistRef),
    Album(AlbumRef),
    /// The title of a track VK has no album for: searched for at once.
    FindTitle(String),
}

enum LibraryChange {
    AlreadyAdded,
    Added((i64, i64)),
    Removed(Vec<(i64, i64)>),
}

/// A track just removed from My music, kept to restore it in place.
struct LibraryUndo {
    owner: i64,
    row: Track,
    index: Option<usize>,
    until: Instant,
}

struct LikeRequest {
    owner: i64,
    source: Track,
    /// Added to My music, not removed: its hearts show it at once.
    adding: bool,
    /// What a removal took out of the lists before VK's answer.
    hidden: Option<HiddenRows>,
    /// Where an undone removal returns in the visible library.
    restore_index: Option<usize>,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<LibraryChange, ApiError>>,
}

/// The rows of My music a removal has hidden until VK answers: they come
/// back when it refuses.
struct HiddenRows {
    keys: Vec<(i64, i64)>,
    /// Each with its place, and whether VK had confirmed it this time.
    rows: Vec<(usize, bool, Track)>,
}

/// An artist, or an album or playlist, whose heart is on its page.
#[derive(Clone, PartialEq, Eq)]
enum Followed {
    Artist(String),
    Collection((i64, i64)),
    Curator(i64),
}

/// What the user has just added to the library or taken from it.
struct FollowBeat {
    what: Followed,
    added: bool,
    at: Instant,
}

/// How far a heart that began to break at `at` is into it.
fn heart_breaks(at: Instant) -> Option<f32> {
    Some(at.elapsed().as_secs_f32() / icons::HEART_SECONDS).filter(|progress| *progress < 1.0)
}

/// How long after a press a heart that fills is still the user's doing.
const HEART_ASKED: Duration = Duration::from_secs(30);

/// A track just removed from My music, and since when its hearts break.
struct HeartBreak {
    source: Track,
    at: Instant,
}

/// The thumbs-down the user has just pressed, marking the track or not.
struct DislikeBeat {
    key: (i64, i64),
    down: bool,
    at: Instant,
}

struct DislikeRequest {
    owner: i64,
    key: (i64, i64),
    dislike: bool,
    receiver: Receiver<Result<(), ApiError>>,
}

struct PlaylistAddRequest {
    owner: i64,
    source: Track,
    target: AlbumRef,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<(i64, i64), ApiError>>,
}

struct PlaylistCreateForm {
    name: String,
    focus_name: bool,
    error: Option<ApiError>,
}

struct PlaylistCreateRequest {
    owner: i64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<crate::vk::api::UserPlaylist, ApiError>>,
}

struct HomeRequest {
    owner: i64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<Vec<crate::vk::api::HomeCollection>, ApiError>>,
}

/// Home's genres, moods, friends and artist mixes. They come with the same
/// VK reply as its collections, but are shown as soon as it is here.
struct CatalogRequest {
    owner: i64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<crate::vk::api::HomeCatalog, ApiError>>,
}

struct PlaylistRequest {
    owner: i64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<Vec<crate::vk::api::UserPlaylist>, ApiError>>,
}

#[derive(Clone, PartialEq, Eq)]
struct NavigationLocation {
    page: MusicPage,
    /// The tab a search is in.
    tab: Option<nav_tabs::Tab>,
    settings: bool,
    section: SettingsSection,
    filter: String,
}

/// Where the theme editor is being left for.
enum ThemeExit {
    /// The settings behind it.
    Settings,
    /// A section of the settings, or a search in them.
    Section(SettingsSection, String),
    Back,
    Forward,
    To(Box<NavigationLocation>),
}

struct MixRequest {
    owner: i64,
    start: bool,
    seed: Option<MixSeed>,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<crate::vk::api::MixPage, ApiError>>,
}

type MixSettingsReceiver = Receiver<Result<crate::vk::api::MixSettings, ApiError>>;

/// The "Configure VK Mix" dialog: VK's options load in the background.
#[derive(Default)]
struct MixSettingsDialog {
    open: bool,
    request: Option<(Arc<AtomicBool>, MixSettingsReceiver)>,
    settings: Option<crate::vk::api::MixSettings>,
    selection: Vec<(String, String)>,
    error: Option<ApiError>,
}

impl MixSettingsDialog {
    fn close(&mut self) {
        if let Some((canceled, _)) = self.request.take() {
            canceled.store(true, Ordering::Release);
        }
        *self = Self::default();
    }
}

/// Disk sizes in binary units, like the cache limit.
fn format_size(bytes: u64, language: Language) -> String {
    let units = [
        language.text("Б", "B"),
        language.text("КБ", "KB"),
        language.text("МБ", "MB"),
        language.text("ГБ", "GB"),
    ];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", units[0])
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

/// VK's player picks a random 13-digit id for a mix session (and for a set
/// of VK Mix choices) and reuses it for every batch.
fn random_mix_session() -> u64 {
    let random = getrandom::u64().unwrap_or_else(|_| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos() as u64)
    });
    1_000_000_000_000 + random % 9_000_000_000_000
}

struct ArtistLibrary {
    artist: String,
    stamp: (usize, usize, u64),
    tracks: Arc<[Track]>,
}

/// Whether `track` is by `artist`: by VK's artist ID, or by name where the
/// track carries no artist list yet.
fn track_by_artist(track: &Track, artist: &ArtistRef) -> bool {
    let name = artist.name.trim().to_lowercase();
    if !track.artists.is_empty() {
        return track.artists.iter().any(|credited| {
            (!artist.id.is_empty() && credited.id == artist.id)
                || (!name.is_empty() && credited.name.trim().to_lowercase() == name)
        });
    }
    if name.is_empty() {
        return false;
    }
    let credits = track.artist.to_lowercase();
    let credits = [" feat. ", " ft. ", " feat ", " & ", " x "]
        .iter()
        .fold(credits, |credits, joiner| credits.replace(joiner, ","));
    credits.split(',').any(|credited| credited.trim() == name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MixSeed {
    Track((i64, i64)),
    Playlist((i64, i64)),
    /// A Home genre, mood or artist mix; the definition is `catalog_mix`.
    Catalog(u64),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SettingsSection {
    #[default]
    General,
    Interface,
    Appearance,
    Animations,
    Playback,
    Equalizer,
    Cache,
    About,
}

impl SettingsSection {
    const ALL: [Self; 8] = [
        Self::General,
        Self::Interface,
        Self::Appearance,
        Self::Animations,
        Self::Playback,
        Self::Equalizer,
        Self::Cache,
        Self::About,
    ];

    fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Interface => Icon::Interface,
            Self::Appearance => Icon::Palette,
            Self::Animations => Icon::Motion,
            Self::Playback => Icon::Play,
            Self::Equalizer => Icon::Equalizer,
            Self::Cache => Icon::Storage,
            Self::About => Icon::Info,
        }
    }
    fn title(self, language: Language) -> &'static str {
        match self {
            Self::General => language.text("Общие", "General"),
            Self::Interface => language.text("Интерфейс", "Interface"),
            Self::Appearance => language.text("Оформление", "Appearance"),
            Self::Animations => language.text("Анимации", "Animations"),
            Self::Playback => language.text("Воспроизведение", "Playback"),
            Self::Equalizer => language.text("Эквалайзер", "Equalizer"),
            Self::Cache => language.text("Кэш", "Cache"),
            Self::About => language.text("О приложении", "About"),
        }
    }
}

#[derive(Debug)]
enum UiError {
    Music(ApiError),
    MusicStorage,
    SessionLocked,
    Qr(qr_auth::Error),
    QrCode(qr_auth::Error),
    QrImage,
    Password(password_auth::Error),
    Playback(PlaybackError),
    NoStream,
    WorkerStart,
    Interrupted,
}

impl UiError {
    fn message(&self, language: Language) -> String {
        match self {
            Self::Music(error) => error.localized(language),
            Self::Playback(error) => error.localized(language),
            Self::Qr(error) => error.localized(language),
            Self::Password(error) => error.localized(language),
            Self::QrCode(qr_auth::Error::IncorrectCode) => {
                qr_auth::Error::IncorrectCode.localized(language)
            }
            Self::QrCode(error) => {
                let text = language.text("Не удалось проверить код. Повторите ввод — текущий QR-код остаётся действующим.", "Could not verify the code. Try entering it again; the current QR code remains active.");
                match error {
                    qr_auth::Error::Api(code) => format!("{text} (VK {code})"),
                    qr_auth::Error::Http(code) => format!("{text} (HTTP {code})"),
                    _ => text.into(),
                }
            }
            Self::QrImage => language
                .text(
                    "Не удалось отобразить QR-код. Обновите его.",
                    "Could not display the QR code. Refresh it.",
                )
                .into(),
            Self::NoStream => language
                .text(
                    "Для этого трека нет доступной аудиоссылки.",
                    "No playable audio is available for this track.",
                )
                .into(),
            Self::MusicStorage => language
                .text(
                    "Не удалось прочитать сохранённый вход. Войдите по QR-коду заново.",
                    "Could not read the saved session. Sign in with the QR code again.",
                )
                .into(),
            Self::SessionLocked => language
                .text(
                    "Сохранённый вход зашифрован ключом из хранилища паролей системы, а оно недоступно или заблокировано. Разблокируйте его и перезапустите VK Fast или войдите по QR-коду заново.",
                    "The saved session is sealed with a key from the system's password store, which is unavailable or locked. Unlock it and restart VK Fast, or sign in with the QR code again.",
                )
                .into(),
            Self::WorkerStart => language
                .text(
                    "Не удалось запустить сетевой запрос.",
                    "Could not start the network request.",
                )
                .into(),
            Self::Interrupted => language
                .text(
                    "Сетевой запрос был прерван. Повторите попытку.",
                    "The network request was interrupted. Try again.",
                )
                .into(),
        }
    }
}

struct ResolvedTrack {
    track: Track,
    /// None of it for a track the cache keeps whole.
    link: crate::audio::playback::Link,
    /// Names the very file: its format too.
    cache_key: CacheKey,
    /// A stored file below the chosen quality, taken only because the account
    /// is not confirmed yet: VK is asked for the right one once it is.
    stand_in: bool,
}

/// How long the seek bar waits on the network before its loading glow
/// shows: the cache check before a link request, and a start from stored
/// chunks, take less.
const LOADING_GLOW_DELAY: f64 = 0.2;

/// Whether the player waits on VK: a link being found, or a track that
/// streams from VK buffering. A track the cache keeps whole never does.
fn waits_on_network(playing: bool, resolving: bool, state: &PlaybackState, offline: bool) -> bool {
    playing && (resolving || (*state == PlaybackState::Loading && !offline))
}

/// The gap between the settings list (and its scrollbar) and the search
/// field above it, and the window's bottom below it.
const SETTINGS_EDGE: f32 = 18.0;

/// The same broadcast status is not sent again within this time.
const BROADCAST_REPEAT: Duration = Duration::from_secs(20 * 60);
/// Wait briefly before updating the VK status so rapid track skips send one call.
const BROADCAST_DEBOUNCE: Duration = Duration::from_secs(2);

/// Where a background resolve hands over its track's audio.
type ResolveReceiver = Receiver<Result<ResolvedTrack, UiError>>;

/// How long before its crossfade, or the playing track's end without one,
/// the next track starts loading.
const PRELOAD_SECONDS: f64 = 10.0;

/// The next track, found and prepared ahead of its start.
struct CrossfadePreload {
    /// The track that was playing when it was asked for.
    from: (i64, i64),
    key: (i64, i64),
    cancel: Arc<AtomicBool>,
    /// Its search; with neither this nor `resolved`, the search failed.
    receiver: Option<ResolveReceiver>,
    /// Found, and handed to the player to prepare.
    resolved: Option<ResolvedTrack>,
}

struct QrConnected {
    profile: Profile,
    tokens: crate::vk::tokens::TokenSession,
    music: ApiClient,
    page: AudioPage,
    cached: Vec<Track>,
    recent: Vec<Track>,
    resume: Option<playback_resume::Snapshot>,
}

fn finish_token_connection(signed_in: qr_auth::SignedInTokens) -> Result<QrConnected, UiError> {
    // The UI thread saves the session with this key, from memory: the keyring
    // is D-Bus and may ask to be unlocked.
    music_session_store::prepare_key();
    let music = ApiClient::new_token(signed_in.tokens.clone()).map_err(UiError::Music)?;
    music
        .verify_owner(signed_in.profile.id)
        .map_err(UiError::Music)?;
    let page = music
        .page(signed_in.profile.id, 0)
        .map_err(UiError::Music)?;
    let cached = library_cache::load(signed_in.profile.id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let recent = read_recent_snapshot(signed_in.profile.id);
    let resume = read_playback_resume(signed_in.profile.id);
    Ok(QrConnected {
        resume,
        recent,
        cached,
        profile: signed_in.profile,
        tokens: signed_in.tokens,
        music,
        page,
    })
}

#[derive(Default)]
struct PasswordLoginState {
    open: bool,
    login: String,
    password: String,
    show_password: bool,
    code: String,
    control: Option<password_auth::Control>,
    events: Option<Receiver<password_auth::Event>>,
    pending: Option<Receiver<Result<QrConnected, UiError>>>,
    stage: Option<password_auth::Stage>,
    code_method: Option<password_auth::ValidationMethod>,
    code_mask: Option<String>,
    can_request_sms: bool,
    sms_notice: Option<bool>,
    error: Option<UiError>,
}

impl PasswordLoginState {
    fn cancel(&mut self) {
        if let Some(control) = self.control.take() {
            control.cancel();
        }
        self.events = None;
        self.pending = None;
        self.stage = None;
        self.code_method = None;
        self.code_mask = None;
        self.can_request_sms = false;
        self.sms_notice = None;
        self.error = None;
        self.open = false;
        self.show_password = false;
        self.login.zeroize();
        self.password.zeroize();
        self.code.zeroize();
    }
}

type QrWindowLayout = (
    egui::Rect,
    egui::Rect,
    Option<[egui::Rect; 2]>,
    [egui::Rect; 2],
);

pub(crate) fn time_label(seconds: f64) -> String {
    let seconds = if seconds.is_finite() {
        seconds.max(0.0) as u64
    } else {
        0
    };
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn bounded_track_position(position: f64, duration: u32) -> f64 {
    if !position.is_finite() {
        return 0.0;
    }
    position.clamp(
        0.0,
        f64::from(if duration == 0 { u32::MAX } else { duration }),
    )
}

/// Where a line of Inter looks centred, in ems above its baseline: between the
/// middle of the capitals (0.727 high) and that of the small letters (0.546).
const INTER_MIDDLE: f32 = (0.727 + 0.546) / 4.0;
/// The bitrate pill's text size and height.
const BITRATE_PILL_FONT: f32 = 11.0;
const BITRATE_PILL_HEIGHT: f32 = 17.0;

fn bitrate_pill_width(text: &egui::Galley) -> f32 {
    (text.mesh_bounds.width() + 14.0).ceil()
}

/// The playing track's bitrate in a pill whose left middle is `at`, filled
/// like the theme's controls; the text centred by its own letters.
fn paint_bitrate_pill(
    painter: &egui::Painter,
    at: egui::Pos2,
    text: Arc<egui::Galley>,
    fill: Color32,
) {
    let pixels = painter.pixels_per_point();
    let snap = |value: f32| (value * pixels).round() / pixels;
    let rect = egui::Rect::from_min_size(
        egui::pos2(snap(at.x), snap(at.y - BITRATE_PILL_HEIGHT * 0.5)),
        egui::vec2(bitrate_pill_width(&text), BITRATE_PILL_HEIGHT),
    );
    painter.rect_filled(rect, BITRATE_PILL_HEIGHT * 0.5, fill);
    let offset = rect.center() - text.mesh_bounds.center();
    painter.galley(
        egui::pos2(snap(offset.x), snap(offset.y)),
        text,
        theme::muted(),
    );
}

fn time_slot_width(ui: &egui::Ui, duration: u32) -> f32 {
    let font = egui::TextStyle::Small.resolve(ui.style());
    ui.fonts_mut(|fonts| {
        let widest_digit = ('0'..='9')
            .max_by(|left, right| {
                fonts
                    .glyph_width(&font, *left)
                    .total_cmp(&fonts.glyph_width(&font, *right))
            })
            .unwrap_or('8');
        // With room for the sign of what is left: the bar does not move as
        // that is shown instead of the length.
        let template = format!("{MINUS}{}", time_label(f64::from(duration)))
            .chars()
            .map(|character| {
                if character.is_ascii_digit() {
                    widest_digit
                } else {
                    character
                }
            })
            .collect();
        fonts
            .layout_no_wrap(template, font, theme::muted())
            .size()
            .x
            .ceil()
            + 2.0
    })
}

fn track_index_width(ui: &egui::Ui, count: usize) -> f32 {
    let id = egui::Id::new("track-index-width");
    if let Some((cached_count, width)) = ui.ctx().data(|data| data.get_temp::<(usize, f32)>(id))
        && cached_count == count
    {
        return width;
    }
    let font = egui::TextStyle::Small.resolve(ui.style());
    let width = ui.fonts_mut(|fonts| {
        let widest = ('0'..='9')
            .map(|digit| fonts.glyph_width(&font, digit))
            .fold(0.0, f32::max);
        (widest * count.max(1).to_string().len() as f32 + 3.0)
            .ceil()
            .max(24.0)
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(id, (count, width)));
    width
}

/// `text` with every digit in a place as wide as the widest one, and how wide
/// it is: a time that changes does not shift its other digits.
fn time_galley(ui: &egui::Ui, text: &str) -> (Arc<egui::Galley>, f32) {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let format = egui::TextFormat::simple(font.clone(), theme::muted());
    // Glyphs are drawn to a quarter of a pixel: in places of whole quarters
    // each falls the same way wherever it stands.
    let quarters = 4.0 * ui.pixels_per_point();
    ui.fonts_mut(|fonts| {
        let widest = ('0'..='9')
            .map(|digit| fonts.glyph_width(&font, digit))
            .fold(0.0, f32::max);
        let mut job = egui::text::LayoutJob::default();
        let (mut width, mut spare) = (0.0, 0.0);
        for (at, character) in text.char_indices() {
            let own = fonts.glyph_width(&font, character);
            let place = if character.is_ascii_digit() {
                widest
            } else {
                own
            };
            let place = (place * quarters).ceil() / quarters;
            let side = (place - own) * 0.5;
            job.append(
                &text[at..at + character.len_utf8()],
                spare + side,
                format.clone(),
            );
            spare = side;
            width += place;
        }
        (fonts.layout_job(job), width)
    })
}

/// Paints a time of the player. At the left of `rect` it still ends where
/// `longest` would, so it stays put as it gets a digit shorter.
fn paint_time(
    ui: &egui::Ui,
    rect: egui::Rect,
    text: &str,
    longest: &str,
    align: egui::Align2,
    id: &str,
    sense: Sense,
) -> egui::Response {
    let (galley, width) = time_galley(ui, text);
    let right = if align == egui::Align2::RIGHT_CENTER {
        rect.right()
    } else {
        rect.left() + time_galley(ui, longest).1.max(width)
    };
    let at = egui::pos2(right - width, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(at, galley, theme::muted());
    let response = ui.interact(rect, ui.id().with(id), sense);
    let kind = if sense.senses_click() {
        egui::WidgetType::Button
    } else {
        egui::WidgetType::Label
    };
    response.widget_info(|| egui::WidgetInfo::labeled(kind, ui.is_enabled(), text));
    response
}

impl MusicApp {
    /// The player's two times: where the track is, and how long it is or how
    /// much of it is left; a click on the second changes which.
    fn paint_times(
        &mut self,
        ui: &egui::Ui,
        (elapsed, total): (egui::Rect, egui::Rect),
        (elapsed_align, total_align): (egui::Align2, egui::Align2),
        position: f64,
        duration: u32,
    ) {
        let now = time_label(position);
        paint_time(
            ui,
            elapsed,
            &now,
            &now,
            elapsed_align,
            "elapsed-time",
            Sense::hover(),
        );
        let length = time_label(f64::from(duration));
        // Counted from the second shown on the left, so both change at once.
        let left = f64::from(duration) - position.floor();
        let (text, longest) = if self.time_left && duration > 0 {
            (
                format!("{MINUS}{}", time_label(left)),
                format!("{MINUS}{length}"),
            )
        } else {
            (length.clone(), length)
        };
        let sense = if duration > 0 {
            Sense::click()
        } else {
            Sense::hover()
        };
        let id = "track-duration";
        let response = paint_time(ui, total, &text, &longest, total_align, id, sense);
        release_pointer_focus(&response);
        if response.clicked() {
            self.time_left = !self.time_left;
            let left = self.time_left;
            if !cfg!(test) {
                let _ = std::thread::Builder::new()
                    .name("save-time-left".into())
                    .spawn(move || preferences::save_time_left(left));
            }
            ui.ctx().request_repaint();
        }
    }
}

/// Before the time that is left.
const MINUS: char = '−';

/// Pointer changes are only previews; keyboard and accessibility changes can
/// commit immediately. An unpaired release outside the control still finishes
/// a captured gesture, while losing focus/capture cancels it.
pub(crate) fn seek_commit(
    preview: &mut Option<f64>,
    position: f64,
    duration: f64,
    response: &egui::Response,
) -> Option<f64> {
    let (focused, released, primary_down) = response.ctx.input(|input| {
        (
            input.focused,
            input.pointer.button_released(egui::PointerButton::Primary),
            input.pointer.primary_down(),
        )
    });
    if !response.enabled() || !focused {
        *preview = None;
        return None;
    }
    if released {
        let captured = preview.take().is_some();
        return (captured || response.clicked())
            .then(|| seek_bar::position_at_pointer(response, duration).unwrap_or(position));
    }
    if (response.is_pointer_button_down_on() && primary_down)
        || response.dragged_by(egui::PointerButton::Primary)
    {
        *preview = Some(position);
        return None;
    }
    if preview.is_some() {
        if !primary_down {
            *preview = None;
        }
        return None;
    }
    response.changed().then_some(position)
}

fn qr_image(ctx: &egui::Context, url: &str) -> Option<egui::TextureHandle> {
    let qr = qrcode::QrCode::new(url.as_bytes()).ok()?;
    let scale = 4;
    let side = (qr.width() + 8) * scale;
    let mut pixels = vec![Color32::WHITE; side * side];
    for y in 0..qr.width() {
        for x in 0..qr.width() {
            if qr[(x, y)] == qrcode::Color::Dark {
                for dy in 0..scale {
                    for dx in 0..scale {
                        pixels[((y + 4) * scale + dy) * side + (x + 4) * scale + dx] =
                            Color32::from_rgb(20, 31, 44);
                    }
                }
            }
        }
    }
    Some(ctx.load_texture(
        "vk-fast-qr",
        egui::ColorImage::new([side, side], pixels),
        egui::TextureOptions::NEAREST,
    ))
}

#[derive(Default)]
struct Library {
    tracks: Vec<Track>,
    total: Option<usize>,
    offset: usize,
    fresh_prefix: usize,
    exhausted: bool,
    /// The signed-in account. Rows its heart would show as not saved are
    /// kept out: VK's music page can list recently played tracks there.
    owner: Option<i64>,
    /// Rows the last page has shown to be no longer in VK's list.
    gone: Vec<Track>,
}

impl Library {
    fn from_cached(tracks: Vec<Track>) -> Self {
        Self {
            tracks,
            ..Self::default()
        }
    }

    /// The same rule as the heart: VK's saved mark, else the account's own copy.
    fn saved(owner: i64, track: &Track) -> bool {
        track.library_liked.unwrap_or(track.owner_id == owner)
    }

    fn for_owner(mut self, owner: i64) -> Self {
        self.owner = Some(owner);
        self.tracks.retain(|track| Self::saved(owner, track));
        self
    }

    fn refresh(&mut self, page: AudioPage) {
        if page.count == Some(0) && page.items.is_empty() {
            self.tracks.clear();
        }
        self.offset = 0;
        self.fresh_prefix = 0;
        self.exhausted = false;
        self.append(page);
    }

    fn append(&mut self, mut page: AudioPage) {
        // VK's offsets count every row it sent, shown or not.
        let received = page.items.len();
        if let Some(owner) = self.owner {
            page.items.retain(|track| Self::saved(owner, track));
            if received != page.items.len() {
                crate::diagnostics::event("library", "unsaved_rows_hidden");
            }
        }
        self.total = page.count.or(self.total);
        self.offset = self.offset.saturating_add(received);
        let known_metadata: HashMap<_, _> = self
            .tracks
            .iter()
            .map(|track| {
                (
                    track.key(),
                    (
                        track.unavailable,
                        track.library_source_key,
                        track.added,
                        track.album.clone(),
                    ),
                )
            })
            .collect();
        let mut old = std::mem::take(&mut self.tracks);
        let tail = old.split_off(self.fresh_prefix.min(old.len()));
        let mut known: HashMap<_, _> = old
            .iter()
            .enumerate()
            .map(|(index, track)| (track.key(), index))
            .collect();
        for mut track in page.items {
            if let Some((unavailable, source, added, album)) = known_metadata.get(&track.key()) {
                track.unavailable = track.unavailable.or(*unavailable);
                track.library_source_key = track.library_source_key.or(*source);
                // Website rows carry no dates: keep the ones already loaded.
                track.added = track.added.or(*added);
                // Nor album names: keep the ones already learned.
                album_titles::keep_known_album(&mut track, album.as_ref());
            }
            if let Some(index) = known.get(&track.key()).copied() {
                old[index] = track;
            } else {
                known.insert(track.key(), old.len());
                old.push(track);
            }
        }
        self.fresh_prefix = old.len();
        old.extend(
            tail.into_iter()
                .filter(|track| !known.contains_key(&track.key())),
        );
        self.tracks = old;
        if self.total == Some(0) && !self.tracks.is_empty() {
            self.total = None;
        }
        self.exhausted = page.exhausted.unwrap_or_else(|| {
            received == 0 || self.total.is_some_and(|total| self.offset >= total)
        });
        // VK listed the whole library, and as many tracks as it counts were
        // seen: rows kept from the saved list beyond them are no longer in
        // it (removed elsewhere, or deleted by their uploader). Kept, they
        // sat at the end of the list as if moved there. With fewer seen (the
        // library changed while loading, or rows were hidden) nothing goes.
        if self.exhausted
            && self.total.is_some_and(|total| self.fresh_prefix >= total)
            && self.tracks.len() > self.fresh_prefix
        {
            self.gone = self.tracks.split_off(self.fresh_prefix);
            crate::diagnostics::event(
                "library",
                &format!("stale_rows_dropped count={}", self.gone.len()),
            );
        }
    }

    /// Takes the rows with these keys out.
    fn take_rows(&mut self, keys: &[(i64, i64)]) -> Vec<Track> {
        let fresh = self.fresh_prefix.min(self.tracks.len());
        let taken = |track: &Track| keys.contains(&track.key());
        self.fresh_prefix = fresh - self.tracks[..fresh].iter().filter(|row| taken(row)).count();
        self.tracks.extract_if(.., |track| taken(track)).collect()
    }
}

pub struct MusicApp {
    session: Option<Session>,
    pending: Option<Receiver<Result<Reply, UiError>>>,
    /// A saved session is being restored at startup.
    restoring: bool,
    workers: Vec<thread::JoinHandle<()>>,
    library: Library,
    track_view_cache: track_view_cache::TrackViewCache,
    page: MusicPage,
    scrolling: Scrolling,
    back_history: Vec<NavigationLocation>,
    forward_history: Vec<NavigationLocation>,
    last_history_frame: Option<u64>,
    search_tabs: nav_tabs::SearchTabs,
    page_age: page_age::PageAge,
    recent: Vec<Track>,
    recents: recent_app::State,
    library_search: library_search::State,
    recent_save_pending: Option<Receiver<bool>>,
    recent_save_current: Option<(i64, Arc<Vec<Track>>)>,
    recent_save_queue: HashMap<i64, Arc<Vec<Track>>>,
    recent_latest: HashMap<i64, Arc<Vec<Track>>>,
    play_queue: Option<Vec<Track>>,
    play_order: PlaybackOrder,
    playback_modes_writer: crate::audio::playback_modes::Writer,
    queued_tracks: HashMap<(i64, i64), Track>,
    queue_ui: queue_app::PanelState,
    right_motion: right_panel_app::State,
    left_motion: left_panel_app::State,
    lyrics: lyrics_app::State,
    queue_origin: Option<String>,
    /// The queue was taken from a list with only its first tracks yet, and
    /// gets the rest when they come.
    queue_unfinished: bool,
    /// What the queue came from, by name: shown above the current track.
    queue_place: Option<queue_app::Place>,
    /// The same for a mix that is still on its way.
    mix_place: Option<queue_app::Place>,
    home_sources: Vec<crate::vk::api::HomeCollection>,
    /// The collection VK gave no tracks for, and the error if there was one,
    /// while Home is asked whether it is still there.
    home_refused: Option<((i64, i64), Option<ApiError>)>,
    home_catalog: crate::vk::api::HomeCatalog,
    catalog_request: Option<CatalogRequest>,
    catalog_mix: Option<(u64, crate::vk::api::CatalogMix)>,
    /// The user's VK Mix settings, sent with every VK Mix batch.
    mix_tuning: Option<crate::vk::api::MixTuning>,
    /// The same choices as saved, for the account that made them.
    saved_mix: Option<preferences::SavedMix>,
    mix_settings: MixSettingsDialog,
    mix_icons: crate::covers::mix_icons::MixIconCache,
    recommendations: recommendations_app::State,
    explore: explore_app::State,
    home_request: Option<HomeRequest>,
    home_requested: bool,
    home_error: Option<ApiError>,
    playlist_items: Vec<playlist_ui::PlaylistItem>,
    editable_playlists: Vec<AlbumRef>,
    playlist_add_request: Option<PlaylistAddRequest>,
    playlist_create_form: Option<PlaylistCreateForm>,
    playlist_create_request: Option<PlaylistCreateRequest>,
    playlist_controls: playlist_actions::State,
    library_browser: library_app::State,
    audio_upload: audio_upload_app::State,
    track_menu_error: Option<ApiError>,
    track_menu_notice: Option<(String, Instant)>,
    /// Undo for the notice whose deadline it shares.
    library_undo: Option<LibraryUndo>,
    /// When the shown error notice hides, and which errors it shows: a
    /// new error starts its own time.
    error_closing: Option<Instant>,
    error_shown: Option<(Option<ApiError>, Option<ApiError>)>,
    playlist_removal: playlist_removal::State,
    /// Set while a reorderable list draws its rows: rows may then be dragged.
    row_drag_enabled: bool,
    /// The rect of the row whose drag began this frame.
    row_drag_started: Option<egui::Rect>,
    /// The lifted copy of a dragged row is being drawn: it starts no drag.
    row_drag_lane: bool,
    reorder_request: Option<track_reorder::Request>,
    album_titles: album_titles::State,
    playlist_request: Option<PlaylistRequest>,
    playlists_requested: bool,
    playlist_error: Option<ApiError>,
    details: HashMap<String, Arc<DetailPage>>,
    detail_request: Option<DetailRequest>,
    /// The rest of a list left before it came, which still plays.
    detail_behind: Option<DetailRequest>,
    list_tail: list_tail::State,
    detail_error: Option<ApiError>,
    /// The open page is only being read anew behind what it shows.
    detail_quiet: bool,
    metadata_request: Option<MetadataRequest>,
    metadata_attempted: HashSet<(i64, i64)>,
    metadata_retry: album_titles::Retry,
    /// The playing track whose metadata fullscreen lyrics fetched afresh:
    /// its copy in the queue may lack the large album cover another copy got.
    fullscreen_metadata: Option<(i64, i64)>,
    like_request: Option<LikeRequest>,
    dislike_request: Option<DislikeRequest>,
    dislike_beat: Option<DislikeBeat>,
    /// The disliked track that is playing: skipped once its thumb has struck.
    dislike_skip: Option<((i64, i64), Instant)>,
    /// Tracks marked "Не нравится" during this session.
    disliked: HashSet<(i64, i64)>,
    like_aliases: HashMap<(i64, i64), (i64, i64)>,
    removed_from_library: HashSet<(i64, i64)>,
    like_error: Option<ApiError>,
    library_refresh_due: bool,
    library_check: library_check::State,
    search: SearchState,
    mix_request: Option<MixRequest>,
    mix_active: bool,
    mix_seed: Option<MixSeed>,
    /// Tracks a track mix already went on from, so it never loops back.
    mix_track_seeds: HashSet<(i64, i64)>,
    /// The mix that follows the queue, fetched while its last track plays.
    prepared_mix: Option<mix_prepare::PreparedMix>,
    /// An artist page's tracks from My music, kept while the library and
    /// the artist stay the same.
    artist_library: Option<ArtistLibrary>,
    /// Full popular tracks loaded on demand for `MusicPage::ArtistPopular`.
    artist_popular: HashMap<String, ArtistPopularCache>,
    artist_popular_request: Option<ArtistPopularRequest>,
    artist_popular_error: Option<ApiError>,
    /// `MusicPage::ArtistDiscography`: its releases' tracks and layout.
    discography: discography_app::State,
    /// What the diagnostic log last wrote about the interface.
    frame_log: app_diagnostics::FrameLog,
    mix_has_more: bool,
    mix_advance: bool,
    mix_error: Option<ApiError>,
    /// VK kept repeating its last batch: when to ask again, and how many
    /// times in a row it has. No error is shown; the mix goes on after.
    mix_retry: Option<(Instant, u32)>,
    library_save_pending: Option<Receiver<bool>>,
    library_save_current: Option<(i64, Arc<Vec<Track>>)>,
    library_save_queue: HashMap<i64, Arc<Vec<Track>>>,
    filter: String,
    selected: Option<(i64, i64)>,
    auth_error: Option<UiError>,
    audio_error: Option<UiError>,
    /// VK limited the app's requests (its anti-bot check) and the app is
    /// leaving VK alone: once the pause is over, music loads again.
    vk_hold_seen: bool,
    demo: bool,
    language: Language,
    player: Player,
    unavailable_playback: unavailable_playback::State,
    /// Artists blocked from the artist menu: their tracks are greyed out
    /// and skipped (`blocked_artists`).
    blocked_artists: crate::storage::blocked_artists::Blocked,
    /// A blocked track is being skipped: no "Track unavailable" notice.
    skipping_blocked: bool,
    playback_retry: playback_retry::State,
    system_media: system_media_app::State,
    tray: tray_app::State,
    minimize_to_tray: bool,
    tray_save_failed: bool,
    logging_enabled: bool,
    logging_save_failed: bool,
    logging_runtime_failed: bool,
    discord_rpc: discord_rpc_app::State,
    discord_rpc_enabled: bool,
    remote: remote_app::State,
    discord_rpc_save_failed: bool,
    /// The system link handler as last read; None until Settings load it.
    link_handler: Option<crate::platform::link_router::Status>,
    link_handler_pending: Option<Receiver<LinkHandlerReply>>,
    link_handler_error: Option<crate::platform::link_router::RouterError>,
    /// A VK Music link from the system, opened once music is connected.
    pending_link: Option<crate::platform::link_router::Target>,
    /// A linked track being looked up before it starts playing.
    link_track: Option<LinkTrackRequest>,
    #[cfg(any(windows, target_os = "macos", test))]
    updater: update_app::State,
    playing: Option<Track>,
    playback_pending: Option<Receiver<Result<ResolvedTrack, UiError>>>,
    /// User toggled pause while the next track's link is still being resolved.
    pause_after_resolve: bool,
    /// The current track plays from the audio cache, without a link: its
    /// loading needs no network, so the seek bar shows no loading glow.
    playing_offline: bool,
    /// The format the track in the player was loaded in.
    playing_format: Option<crate::audio::quality::Format>,
    quality: crate::audio::quality::Quality,
    quality_save_failed: bool,
    quality_switch: Option<quality_app::Switch>,
    /// The playing track is a `ResolvedTrack::stand_in`.
    quality_stand_in: bool,
    /// Since when the seek bar has been waiting on the network; the glow
    /// shows only after `LOADING_GLOW_DELAY`, so a quick start never
    /// flashes it.
    loading_since: Option<f64>,
    playback_cancel: Option<Arc<AtomicBool>>,
    playback_error: Option<UiError>,
    logged_playback_failure: Option<PlaybackError>,
    seek_position: Option<f64>,
    /// Committed position while a restored track waits for Play or resolution.
    resume_position: Option<f64>,
    time_slots: Option<PlayerTimeSlots>,
    finished_handled: bool,
    advance_on_load: bool,
    covers: CoverCache,
    avatars: AvatarCache,
    avatar_refresh_ready: bool,
    avatar_refresh_url: Option<String>,
    volume_save_at: Option<Instant>,
    volume_save_failed: bool,
    /// The equalizer's curve and presets, as last applied to the player.
    equalizer: crate::audio::equalizer::Settings,
    equalizer_ui: crate::ui::equalizer_ui::State,
    equalizer_save_at: Option<Instant>,
    equalizer_save_failed: bool,
    compact_seek_bar: bool,
    /// The right time in the player is what is left, not the length.
    time_left: bool,
    seek_layout_save_failed: bool,
    system_titlebar: bool,
    titlebar_save_failed: bool,
    double_click_to_play: bool,
    click_behavior_save_failed: bool,
    /// The page the window opens on ("Page at start" in General).
    start_page: preferences::StartPage,
    start_page_save_failed: bool,
    mix_style: preferences::MixStyle,
    mix_style_save_failed: bool,
    /// Recent searches are kept and shown above the popular ones.
    search_history: bool,
    /// VK's popular searches are shown on the empty search page.
    popular_searches: bool,
    search_lists_save_failed: bool,
    search_history_writer: crate::storage::search_history::Writer,
    /// The buttons beside a track in the player and in track lists.
    track_buttons_player: crate::ui::track_buttons::Set,
    track_buttons_lists: crate::ui::track_buttons::Set,
    track_button_order: crate::ui::track_buttons::Order,
    /// Tracks from a folder on this computer (`local_music_app`).
    local: local_music_app::LocalMusic,
    track_buttons_save_failed: bool,
    /// The folder for downloads; empty for the system's Downloads.
    download_dir: String,
    download_dir_save_failed: bool,
    download_dir_pick: Option<mpsc::Receiver<Option<std::path::PathBuf>>>,
    downloads: Vec<download_app::DownloadJob>,
    /// Whole lists being downloaded from a page's menu.
    download_lists: Vec<download_app::DownloadList>,
    /// The "Add tracks" window of an own playlist, while open.
    add_tracks: Option<playlist_add_app::AddTracks>,
    middle_autoscroll: bool,
    middle_autoscroll_save_failed: bool,
    /// The "E" badge by explicit tracks' titles.
    explicit_badge: bool,
    explicit_badge_save_failed: bool,
    /// The playing track's codec and bitrate after its title in the player.
    show_bitrate: bool,
    /// The device named in the details of that sound.
    sound_output: sound_info_app::Output,
    show_bitrate_save_failed: bool,
    /// Covers from Deezer for tracks VK has none for (`cover_lookup`).
    deezer_covers: bool,
    deezer_covers_save_failed: bool,
    cover_lookup: crate::covers::cover_lookup::Lookup,
    /// The fullscreen cover last fetched onto the disk ahead of time.
    preloaded_cover: Option<String>,
    /// The fullscreen player's animated blurred backdrop.
    animated_backdrop: bool,
    /// A click on the player's cover opens fullscreen lyrics, not the album.
    cover_opens_fullscreen: bool,
    cover_opens_fullscreen_save_failed: bool,
    /// Fullscreen lyrics fill the window as it is, without resizing it.
    fullscreen_in_window: bool,
    fullscreen_in_window_save_failed: bool,
    /// Settings → Animations could not be saved.
    animations_save_failed: bool,
    /// The track the user last asked to add to My music, and when: its
    /// hearts pulse as they fill.
    like_asked: Option<((i64, i64), Instant)>,
    /// The track just removed from My music: its hearts break.
    heart_break: Option<HeartBreak>,
    /// The same for the hearts of artists, albums and playlists.
    follow_beat: Option<FollowBeat>,
    /// Fullscreen lyrics without the player bar below them.
    hide_player_in_fullscreen: bool,
    hide_player_in_fullscreen_save_failed: bool,
    theme: theme::Theme,
    accent: Color32,
    accent_save_at: Option<Instant>,
    theme_save_failed: bool,
    /// «Создать тему» or «Изменить тему» is open: the window is drawn in its
    /// draft until it is saved or cancelled.
    theme_editor: Option<crate::ui::theme_editor::Editor>,
    /// The last theme file written in the background could not be.
    theme_file_failed: Arc<AtomicBool>,
    /// «Удалить тему?» is asked for this theme of the user's.
    theme_delete: Option<theme::Theme>,
    /// «Выйти без сохранения?» is asked before going there from an edited
    /// theme.
    theme_exit: Option<ThemeExit>,
    /// The themes folder being read again for «Оформление».
    /// The chosen theme while its file is gone or broken; the dark one shows.
    theme_missing: Option<String>,
    theme_reload: Option<std::sync::mpsc::Receiver<Vec<crate::ui::themes::Definition>>>,
    /// Kept for as long as the app runs: it reports changes to theme files.
    #[allow(dead_code)]
    theme_watcher: Option<notify::RecommendedWatcher>,
    /// A chosen theme spreading over the window in a circle; off in tests,
    /// which expect a picked theme at once.
    theme_reveal: crate::ui::theme_reveal::Reveal,
    theme_reveal_enabled: bool,
    /// The cover flying between the player and fullscreen lyrics.
    cover_flight: crate::ui::cover_flight::Flight,
    cover_flight_enabled: bool,
    /// A theme file changed since the last frame.
    theme_files_changed: Arc<AtomicBool>,
    /// When to read the themes after the last change: a save is several
    /// changes in a row, read once they settle.
    theme_files_due: Option<Instant>,
    /// The last frame «Оформление» was drawn in: one after a gap means it
    /// was just opened.
    appearance_frame: Option<u64>,
    /// How often tests would have read the themes folder again.
    #[cfg(test)]
    theme_reloads: u32,
    /// Audio cache jobs started: tests count them rather than look for a
    /// live worker, which may already be done and dropped.
    #[cfg(test)]
    cache_jobs: u32,
    /// Tests keep what the editor saved here instead of the catalog.
    #[cfg(test)]
    saved_theme: Option<crate::ui::themes::Definition>,
    /// The theme tests deleted, instead of taking it out of the catalog.
    #[cfg(test)]
    deleted_theme: Option<String>,
    /// The interface scale in percent as set in Settings (while its slider
    /// is dragged it runs ahead of `ui_scale_applied`, the zoom in effect).
    ui_scale: u16,
    ui_scale_applied: u16,
    ui_scale_save_at: Option<Instant>,
    ui_scale_save_failed: bool,
    /// The frame in which the app last set the zoom: egui puts it into effect
    /// from the next frame, so until then the old zoom is not a key press.
    ui_scale_set_frame: Option<u64>,
    /// The scale follows the monitor's resolution (X11 and Windows; on
    /// Wayland the compositor scales). `ui_scale` stays the user's own.
    auto_ui_scale: bool,
    auto_ui_scale_save_failed: bool,
    animated_backdrop_save_failed: bool,
    /// Ctrl + the keyboard's volume keys change VK Fast's own volume.
    volume_keys_enabled: bool,
    volume_keys_save_failed: bool,
    volume_keys: crate::platform::volume_keys::VolumeKeys,
    /// The seek bar's width in physical pixels when last drawn.
    seek_pixels: f32,
    autoscroll: crate::ui::autoscroll::Autoscroll,
    /// The page area of the last frame, where a middle click autoscrolls.
    page_rect: egui::Rect,
    /// A Page key held down: its direction and when it was pressed.
    page_key: Option<(f32, f64)>,
    mix_after_queue: bool,
    mix_after_queue_save_failed: bool,
    /// Tracks crossfade over `crossfade_seconds` when one ends by itself.
    crossfade: bool,
    /// Every track at about the same loudness (`loudness`).
    loudness_normalization: bool,
    loudness_normalization_save_failed: bool,
    crossfade_seconds: u8,
    crossfade_save_failed: bool,
    /// Until then, the track being resolved crossfades with the one still
    /// playing out (set when its last seconds started the next one).
    crossfade_until: Option<Instant>,
    /// The track a seek into its last seconds played on without a crossfade.
    crossfade_skipped: Option<(i64, i64)>,
    crossfade_preload: Option<CrossfadePreload>,
    screen_cache: Option<(i64, Receiver<screen_cache_app::Snapshot>)>,
    screen_cache_owner: Option<i64>,
    /// Known "date added" of own playlist tracks, by playlist.
    playlist_dates: HashMap<String, HashMap<(i64, i64), i64>>,
    /// Column sort per track list, by its queue origin.
    track_sorts: HashMap<String, track_sort::Sort>,
    /// The last sorted row order and what it was built from.
    sort_cache: Option<track_sort::Cached>,
    /// The same for the open playlist, album, owner's page or local files.
    page_order: Option<track_sort::PageOrder>,
    /// The search over the open album, playlist or local files; what is
    /// typed there is `filter`, as in My music.
    list_search: crate::ui::search_field::SearchField,
    row_moves: row_moves::RowMoves,
    /// The row being drawn passes under the pointer: it does not light up.
    row_passing: bool,
    /// My music read from its end for a reversed list: tracks in VK's order
    /// starting at `library_tail_start`.
    library_tail: Vec<Track>,
    library_tail_start: Option<usize>,
    library_tail_request: Option<(i64, LibraryTailReceiver)>,
    /// What `pending` asks for goes on My music rather than reads it again.
    library_continues: bool,
    /// Added to a row's index for its "#": the list's first real position.
    row_number_offset: usize,
    /// The longest number the open list's rows show, when the rows are not
    /// the view's own tracks (a release in a discography).
    row_number_count: usize,
    /// Tell VK what is listened to, for its recommendations.
    share_listening: bool,
    share_listening_save_failed: bool,
    listening: listening_app::State,
    broadcast: bool,
    broadcast_save_failed: bool,
    /// The status last sent and when: a track that starts again (a retry,
    /// a reload after an error, a replay) is not sent again soon after.
    broadcast_sent: Option<(Option<(i64, i64)>, Instant)>,
    /// Debounced status update waiting for rapid track skipping to settle.
    broadcast_pending: Option<(Option<(i64, i64)>, Instant)>,
    window_reopen: bool,
    /// The small window that can stand in for the main one.
    mini: mini_player_app::State,
    /// Outer widths of the navigation and the lyrics/queue panels, as the
    /// user last dragged them. Saved with the window geometry.
    panel_widths: [f32; 2],
    /// Whether the left sidebar is collapsed to its icon-only rail.
    left_sidebar_collapsed: bool,
    /// `(started_collapsed, pre_drag_expanded_width)` while dragging the left
    /// sidebar edge, so collapsing preserves the remembered expanded width.
    left_sidebar_drag: Option<(bool, f32)>,
    ui_context: egui::Context,
    repaint_target: RepaintTarget,
    instance_activation: Option<crate::platform::single_instance::Activation>,
    audio_cache: Option<AudioCache>,
    cache_limit_mb: u32,
    /// Days a cached track may go unplayed (0: no limit), and when the
    /// cache was last swept for such tracks.
    cache_max_age_days: u16,
    cache_swept_at: Option<Instant>,
    cache_stats: Option<CacheStats>,
    cache_pending: Option<Receiver<Result<CacheStats, ()>>>,
    storage: StorageInfo,
    storage_pending: Option<Receiver<StorageInfo>>,
    cache_save_at: Option<Instant>,
    cache_error: bool,
    cache_save_failed: bool,
    settings_open: bool,
    settings_section: SettingsSection,
    settings_query: String,
    settings_scroll: settings_scroll::SettingsScroll,
    language_save_failed: bool,
    qr_control: Option<qr_auth::Control>,
    qr_events: Option<Receiver<qr_auth::Event>>,
    qr_pending: Option<Receiver<Result<QrConnected, UiError>>>,
    qr_texture: Option<egui::TextureHandle>,
    qr_url: Option<String>,
    qr_expires: Option<Instant>,
    qr_stage: qr_auth::Stage,
    qr_error: Option<UiError>,
    qr_open: bool,
    qr_code_input: String,
    password_login: PasswordLoginState,
    #[cfg(feature = "screenshot")]
    screenshot_path: Option<std::path::PathBuf>,
    #[cfg(feature = "screenshot")]
    screenshot_requested: bool,
    #[cfg(feature = "screenshot")]
    screenshot_ready_at: Option<Instant>,
}

impl MusicApp {
    fn location(&self) -> NavigationLocation {
        NavigationLocation {
            page: self.page.clone(),
            tab: matches!(self.page, MusicPage::Search(_)).then_some(self.search_tabs.open),
            settings: self.settings_open,
            section: self.settings_section,
            filter: self.filter.clone(),
        }
    }

    fn apply_location(&mut self, ctx: &egui::Context, location: NavigationLocation) {
        let opening_settings = location.settings && !self.settings_open;
        // An artist page and its discography share one load: going between
        // them keeps the discography still loading behind the latest releases.
        if self.page.data_key() != location.page.data_key() {
            self.leave_detail_request();
            self.detail_error = None;
        }
        self.discography.leave(&location.page, location.settings);
        let next_popular_key = match &location.page {
            MusicPage::ArtistPopular(artist) if !location.settings => {
                Some(artist_popular_key(artist))
            }
            _ => None,
        };
        if self
            .artist_popular_request
            .as_ref()
            .is_some_and(|request| next_popular_key.as_deref() != Some(request.key.as_str()))
        {
            self.artist_popular_request = None;
        }
        if next_popular_key.is_none()
            || !matches!(&self.page, MusicPage::ArtistPopular(prev) if Some(artist_popular_key(prev)) == next_popular_key)
        {
            self.artist_popular_error = None;
        }
        if !matches!(location.page, MusicPage::Search(_)) || location.settings {
            self.search.cancel_requests();
        }
        // Any navigation, the search page's too, closes the popup.
        self.search.popup = false;
        self.scrolling.stop();
        icons::forget_left_heart(ctx);
        self.page = location.page;
        self.settings_open = location.settings;
        self.settings_section = location.section;
        self.filter = location.filter;
        self.remember_tab(location.tab);
        if opening_settings {
            self.start_cache_job(ctx, CacheAction::Info);
            self.start_storage_job(ctx, StorageAction::Info);
            if crate::platform::link_router::available() {
                self.start_link_handler_job(ctx, None);
            }
        }
        if !self.settings_open {
            self.ensure_detail(ctx, false);
            self.ensure_artist_popular(ctx, false);
        }
        if !self.settings_open
            && let MusicPage::Search(query) = self.page.clone()
        {
            self.restore_search(ctx, &query);
        }
        if !self.settings_open
            && self.page == MusicPage::Home
            && !self.home_requested
            && (self.library.offset > 0 || self.library.exhausted)
        {
            self.load_home(ctx);
        }
        ctx.request_repaint();
    }

    fn navigate(&mut self, ctx: &egui::Context, location: NavigationLocation) {
        let current = self.location();
        if current == location
            || self.theme_editor_holds(ctx, ThemeExit::To(Box::new(location.clone())))
        {
            return;
        }
        self.back_history.push(current);
        if self.back_history.len() > 128 {
            self.back_history.remove(0);
        }
        self.forward_history.clear();
        self.apply_location(ctx, location);
        self.freshen_page(ctx);
    }

    fn navigate_music(&mut self, ctx: &egui::Context, page: MusicPage) {
        // A display name without VK's artist ID opens the artist whose name
        // VK's artist search returns exactly; without one exact match the
        // failed page is replaced by a search for the whole name.
        let page = match page {
            MusicPage::Artist(artist)
                if !crate::model::valid_artist_id(&artist.id) && !artist.name.trim().is_empty() =>
            {
                MusicPage::Artist(ArtistRef {
                    id: String::new(),
                    name: artist.name.trim().to_owned(),
                })
            }
            page => page,
        };
        if !self.settings_open && self.page == page {
            return;
        }
        if let MusicPage::Search(query) = page {
            let tab = self.tab_to_search_in();
            self.open_search_in(ctx, tab, query);
            return;
        }
        self.navigate(
            ctx,
            NavigationLocation {
                page,
                tab: None,
                settings: false,
                section: self.settings_section,
                filter: String::new(),
            },
        );
    }

    fn go_back(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        if self.last_history_frame == Some(frame) || self.theme_editor_holds(ctx, ThemeExit::Back) {
            return;
        }
        if let Some(location) = self.back_history.pop() {
            self.last_history_frame = Some(frame);
            self.forward_history.push(self.location());
            // Leaving a release's page, its cover flies back into its card.
            crate::ui::page_flight::back(ctx);
            self.apply_location(ctx, location);
        } else if self.settings_open {
            self.last_history_frame = Some(frame);
            self.forward_history.push(self.location());
            self.settings_open = false;
            self.scrolling.stop();
        }
    }

    /// Back as its button and the mouse's take it.
    fn step_back_page(&mut self, ctx: &egui::Context) {
        if self.theme_editor.is_some() {
            // Back from the theme editor is back to the settings, after
            // asking if something was changed.
            self.leave_theme_editor(ctx);
        } else {
            self.go_back(ctx);
        }
    }

    fn go_forward(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        if self.last_history_frame == Some(frame)
            || self.forward_history.is_empty()
            || self.theme_editor_holds(ctx, ThemeExit::Forward)
        {
            return;
        }
        if let Some(location) = self.forward_history.pop() {
            self.last_history_frame = Some(frame);
            self.back_history.push(self.location());
            self.apply_location(ctx, location);
        }
    }

    pub fn open_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            self.navigate(
                ctx,
                NavigationLocation {
                    settings: true,
                    ..self.location()
                },
            );
        }
    }

    #[cfg(test)]
    pub fn new(ctx: &egui::Context, demo: bool, language: Language) -> Self {
        Self::new_with_preferences(
            ctx,
            demo,
            language,
            &preferences::load_snapshot(),
            &RepaintTarget::default(),
        )
    }

    pub fn new_with_preferences(
        ctx: &egui::Context,
        demo: bool,
        language: Language,
        prefs: &preferences::Snapshot,
        repaint_target: &RepaintTarget,
    ) -> Self {
        // Before the first frame, so the window never shows another theme.
        // Tests keep the default theme: it is one global for all of them.
        let (appearance, accent) = if cfg!(test) {
            (theme::Theme::default(), crate::ui::palette::THEME_ACCENT)
        } else {
            (prefs.theme(), prefs.accent())
        };
        crate::ui::palette::set_active(appearance);
        crate::ui::palette::set_accent(accent);
        theme::install(ctx);
        crate::vk::tokens::set_language(language);
        // The animations as chosen; tests keep the defaults.
        if !cfg!(test) {
            crate::ui::animations::apply(prefs.animations());
            track_sort::choose(prefs.track_columns());
        }
        // Theme files changed by hand show at once; tests never watch the
        // user's themes folder.
        let theme_files_changed = Arc::new(AtomicBool::new(false));
        let theme_watcher = if cfg!(test) {
            None
        } else {
            let changed = Arc::clone(&theme_files_changed);
            let repaint = ctx.clone();
            crate::ui::themes::watch(move || {
                changed.store(true, Ordering::Relaxed);
                repaint.request_repaint_after(THEME_FILES_SETTLE);
            })
        };
        let ui_scale = if cfg!(test) {
            preferences::DEFAULT_UI_SCALE
        } else {
            prefs.ui_scale()
        };
        ctx.set_zoom_factor(f32::from(ui_scale) / 100.0);
        let cache_limit_mb = prefs.cache_limit_mb();
        let cache_max_age_days = if cfg!(test) {
            preferences::DEFAULT_CACHE_AGE_DAYS
        } else {
            prefs.cache_max_age_days()
        };
        let start_page = if cfg!(test) {
            preferences::StartPage::default()
        } else {
            prefs.start_page()
        };
        let mix_style = if cfg!(test) {
            preferences::MixStyle::default()
        } else {
            prefs.mix_style()
        };
        let saved_mix = if cfg!(test) { None } else { prefs.vk_mix() };
        let search_lists = if cfg!(test) {
            (true, true)
        } else {
            prefs.search_lists()
        };
        let (track_buttons, download_dir) = if cfg!(test) {
            (
                (
                    crate::ui::track_buttons::Set::PLAYER,
                    crate::ui::track_buttons::Set::LISTS,
                ),
                String::new(),
            )
        } else {
            (prefs.track_buttons(), prefs.download_dir())
        };
        #[cfg(not(test))]
        let audio_cache = AudioCache::open_lazy(u64::from(cache_limit_mb) * 1024 * 1024).ok();
        // UI tests inject a temporary cache and must never prune the user's cache.
        #[cfg(test)]
        let audio_cache: Option<AudioCache> = None;
        let player = audio_cache
            .clone()
            .map(Player::with_cache)
            .unwrap_or_default();
        if let Some(volume) = prefs.volume() {
            player.set_volume(volume);
        }
        #[cfg(not(test))]
        let equalizer = preferences::load_equalizer();
        // UI tests never read the user's equalizer.
        #[cfg(test)]
        let equalizer = {
            let _ = preferences::load_equalizer;
            crate::audio::equalizer::Settings::default()
        };
        player.set_equalizer(equalizer.enabled, &equalizer.gains);
        // UI tests never read the user's preferences for it.
        let loudness_normalization = !cfg!(test) && prefs.loudness_normalization();
        player.set_normalization(loudness_normalization);
        let quality = if cfg!(test) {
            Default::default()
        } else {
            prefs.quality()
        };
        crate::audio::quality::set(quality);
        #[cfg(not(test))]
        let (crossfade, crossfade_seconds) = prefs.crossfade();
        // UI tests never read the user's preferences for it.
        #[cfg(test)]
        let (crossfade, crossfade_seconds) = {
            let _ = preferences::save_crossfade;
            (false, preferences::DEFAULT_CROSSFADE_SECONDS)
        };
        let (shuffle, repeat) = prefs.playback_modes();
        let mut app = Self {
            session: None,
            pending: None,
            restoring: false,
            workers: Vec::new(),
            library: Library::default(),
            track_view_cache: track_view_cache::TrackViewCache::default(),
            page: MusicPage::start(start_page),
            scrolling: Scrolling::default(),
            back_history: Vec::new(),
            forward_history: Vec::new(),
            last_history_frame: None,
            search_tabs: nav_tabs::SearchTabs::default(),
            page_age: page_age::PageAge::default(),
            recent: Vec::new(),
            recents: recent_app::State::default(),
            library_search: library_search::State::default(),
            recent_save_pending: None,
            recent_save_current: None,
            recent_save_queue: HashMap::new(),
            recent_latest: HashMap::new(),
            play_queue: None,
            play_order: PlaybackOrder::with_modes(shuffle, repeat),
            playback_modes_writer: crate::audio::playback_modes::Writer::default(),
            queued_tracks: HashMap::new(),
            queue_ui: queue_app::PanelState::default(),
            right_motion: right_panel_app::State::default(),
            left_motion: left_panel_app::State::default(),
            lyrics: lyrics_app::State::default(),
            queue_origin: None,
            queue_unfinished: false,
            queue_place: None,
            mix_place: None,
            home_sources: Vec::new(),
            home_refused: None,
            home_catalog: Default::default(),
            catalog_request: None,
            catalog_mix: None,
            mix_tuning: None,
            saved_mix,
            mix_settings: MixSettingsDialog::default(),
            mix_icons: crate::covers::mix_icons::MixIconCache::new(),
            recommendations: recommendations_app::State::default(),
            explore: explore_app::State::default(),
            home_request: None,
            home_requested: false,
            home_error: None,
            playlist_items: Vec::new(),
            editable_playlists: Vec::new(),
            playlist_add_request: None,
            playlist_create_form: None,
            playlist_create_request: None,
            playlist_controls: playlist_actions::State::default(),
            library_browser: library_app::State::default(),
            audio_upload: audio_upload_app::State::default(),
            track_menu_error: None,
            track_menu_notice: None,
            library_undo: None,
            error_closing: None,
            error_shown: None,
            playlist_removal: playlist_removal::State::default(),
            row_drag_enabled: false,
            row_drag_started: None,
            row_drag_lane: false,
            reorder_request: None,
            album_titles: album_titles::State::default(),
            playlist_request: None,
            playlists_requested: false,
            playlist_error: None,
            details: HashMap::new(),
            detail_request: None,
            detail_behind: None,
            list_tail: list_tail::State::default(),
            detail_quiet: false,
            detail_error: None,
            metadata_request: None,
            metadata_attempted: HashSet::new(),
            metadata_retry: Default::default(),
            fullscreen_metadata: None,
            like_request: None,
            dislike_request: None,
            dislike_beat: None,
            dislike_skip: None,
            disliked: HashSet::new(),
            like_aliases: HashMap::new(),
            removed_from_library: HashSet::new(),
            like_error: None,
            library_refresh_due: false,
            library_check: Default::default(),
            search: SearchState::default(),
            mix_request: None,
            mix_active: false,
            mix_seed: None,
            mix_track_seeds: HashSet::new(),
            prepared_mix: None,
            artist_library: None,
            artist_popular: HashMap::new(),
            artist_popular_request: None,
            artist_popular_error: None,
            discography: discography_app::State::default(),
            frame_log: Default::default(),
            mix_has_more: false,
            mix_advance: false,
            mix_error: None,
            mix_retry: None,
            library_save_pending: None,
            library_save_current: None,
            library_save_queue: HashMap::new(),
            filter: String::new(),
            selected: None,
            auth_error: None,
            audio_error: None,
            vk_hold_seen: false,
            demo: false,
            language,
            player,
            blocked_artists: if cfg!(test) {
                crate::storage::blocked_artists::Blocked::default()
            } else {
                preferences::load_blocked_artists()
            },
            skipping_blocked: false,
            unavailable_playback: unavailable_playback::State::default(),
            playback_retry: playback_retry::State::default(),
            system_media: system_media_app::State::default(),
            tray: tray_app::State::default(),
            minimize_to_tray: prefs.minimize_to_tray(),
            tray_save_failed: false,
            logging_enabled: prefs.logging_enabled(),
            logging_save_failed: false,
            logging_runtime_failed: prefs.logging_enabled() && !crate::diagnostics::enabled(),
            discord_rpc: discord_rpc_app::State::default(),
            discord_rpc_enabled: prefs.discord_rpc_enabled(),
            remote: remote_app::State::new(prefs.local_remote()),
            discord_rpc_save_failed: false,
            link_handler: None,
            link_handler_pending: None,
            link_handler_error: None,
            pending_link: None,
            link_track: None,
            #[cfg(any(windows, target_os = "macos", test))]
            updater: if cfg!(test) {
                update_app::State::default()
            } else {
                update_app::State::new(
                    prefs.auto_updates(),
                    prefs.update_channel(),
                    prefs.update_check_hours(),
                )
            },
            playing: None,
            playback_pending: None,
            pause_after_resolve: false,
            playing_offline: false,
            playing_format: None,
            quality,
            quality_save_failed: false,
            quality_switch: None,
            quality_stand_in: false,
            loading_since: None,
            playback_cancel: None,
            playback_error: None,
            logged_playback_failure: None,
            seek_position: None,
            resume_position: None,
            time_slots: None,
            finished_handled: false,
            advance_on_load: false,
            covers: CoverCache::new(),
            avatars: AvatarCache::new(),
            avatar_refresh_ready: false,
            avatar_refresh_url: None,
            volume_save_at: None,
            volume_save_failed: false,
            equalizer,
            equalizer_ui: crate::ui::equalizer_ui::State::default(),
            equalizer_save_at: None,
            equalizer_save_failed: false,
            compact_seek_bar: prefs.compact_seek_bar(),
            time_left: !cfg!(test) && prefs.time_left(),
            seek_layout_save_failed: false,
            system_titlebar: prefs.system_titlebar(),
            titlebar_save_failed: false,
            double_click_to_play: prefs.double_click_to_play(),
            click_behavior_save_failed: false,
            start_page,
            start_page_save_failed: false,
            mix_style,
            mix_style_save_failed: false,
            search_history: search_lists.0,
            popular_searches: search_lists.1,
            search_lists_save_failed: false,
            search_history_writer: Default::default(),
            track_buttons_player: track_buttons.0,
            track_buttons_lists: track_buttons.1,
            track_button_order: if cfg!(test) {
                crate::ui::track_buttons::Button::ALL
            } else {
                prefs.track_button_order()
            },
            local: local_music_app::LocalMusic::load_from(prefs),
            track_buttons_save_failed: false,
            download_dir,
            download_dir_save_failed: false,
            download_dir_pick: None,
            downloads: Vec::new(),
            download_lists: Vec::new(),
            add_tracks: None,
            middle_autoscroll: prefs.middle_autoscroll(),
            middle_autoscroll_save_failed: false,
            explicit_badge: prefs.explicit_badge(),
            explicit_badge_save_failed: false,
            show_bitrate: !cfg!(test) && prefs.show_bitrate(),
            sound_output: Default::default(),
            show_bitrate_save_failed: false,
            deezer_covers: prefs.deezer_covers(),
            deezer_covers_save_failed: false,
            cover_lookup: crate::covers::cover_lookup::Lookup::new(
                RepaintTarget::new(ctx),
                !cfg!(test) && !demo,
            ),
            preloaded_cover: None,
            animated_backdrop: prefs.animated_backdrop(),
            cover_opens_fullscreen: !cfg!(test) && prefs.cover_opens_fullscreen(),
            cover_opens_fullscreen_save_failed: false,
            fullscreen_in_window: !cfg!(test) && prefs.fullscreen_in_window(),
            fullscreen_in_window_save_failed: false,
            animations_save_failed: false,
            like_asked: None,
            heart_break: None,
            follow_beat: None,
            hide_player_in_fullscreen: !cfg!(test) && prefs.hide_player_in_fullscreen(),
            hide_player_in_fullscreen_save_failed: false,
            theme: appearance,
            accent,
            accent_save_at: None,
            theme_save_failed: false,
            theme_editor: None,
            theme_file_failed: Arc::default(),
            theme_delete: None,
            theme_exit: None,
            theme_missing: None,
            theme_reload: None,
            theme_watcher,
            theme_reveal: Default::default(),
            theme_reveal_enabled: !cfg!(test),
            cover_flight: Default::default(),
            cover_flight_enabled: !cfg!(test),
            theme_files_changed,
            theme_files_due: None,
            appearance_frame: None,
            #[cfg(test)]
            theme_reloads: 0,
            #[cfg(test)]
            cache_jobs: 0,
            #[cfg(test)]
            saved_theme: None,
            #[cfg(test)]
            deleted_theme: None,
            ui_scale,
            ui_scale_applied: ui_scale,
            ui_scale_save_at: None,
            ui_scale_save_failed: false,
            ui_scale_set_frame: Some(ctx.cumulative_frame_nr()),
            auto_ui_scale: !cfg!(test) && prefs.auto_ui_scale(),
            auto_ui_scale_save_failed: false,
            animated_backdrop_save_failed: false,
            volume_keys_enabled: prefs.volume_keys(),
            volume_keys_save_failed: false,
            volume_keys: crate::platform::volume_keys::VolumeKeys::default(),
            seek_pixels: 0.0,
            autoscroll: Default::default(),
            page_rect: egui::Rect::NOTHING,
            page_key: None,
            mix_after_queue: prefs.mix_after_queue(),
            mix_after_queue_save_failed: false,
            crossfade,
            crossfade_seconds,
            loudness_normalization,
            loudness_normalization_save_failed: false,
            crossfade_save_failed: false,
            crossfade_until: None,
            crossfade_skipped: None,
            crossfade_preload: None,
            screen_cache: None,
            screen_cache_owner: None,
            playlist_dates: HashMap::new(),
            track_sorts: HashMap::new(),
            sort_cache: None,
            page_order: None,
            list_search: Default::default(),
            row_moves: Default::default(),
            row_passing: false,
            library_tail: Vec::new(),
            library_tail_start: None,
            library_tail_request: None,
            library_continues: false,
            row_number_offset: 0,
            row_number_count: 0,
            share_listening: prefs.share_listening(),
            share_listening_save_failed: false,
            listening: Default::default(),
            broadcast: prefs.broadcast(),
            broadcast_save_failed: false,
            broadcast_sent: None,
            broadcast_pending: None,
            window_reopen: false,
            mini: mini_player_app::State::new(
                !cfg!(test) && prefs.mini_player_controls(),
                cfg!(test) || prefs.mini_player_on_top(),
            ),
            panel_widths: DEFAULT_PANEL_WIDTHS,
            left_sidebar_collapsed: false,
            left_sidebar_drag: None,
            ui_context: ctx.clone(),
            repaint_target: repaint_target.with_context(ctx),
            instance_activation: None,
            audio_cache,
            cache_limit_mb,
            cache_max_age_days,
            cache_swept_at: None,
            cache_stats: None,
            cache_pending: None,
            storage: StorageInfo::default(),
            storage_pending: None,
            cache_save_at: None,
            cache_error: false,
            cache_save_failed: false,
            settings_open: false,
            settings_section: SettingsSection::default(),
            settings_query: String::new(),
            settings_scroll: Default::default(),
            language_save_failed: false,
            qr_control: None,
            qr_events: None,
            qr_pending: None,
            qr_texture: None,
            qr_url: None,
            qr_expires: None,
            qr_stage: qr_auth::Stage::Creating,
            qr_error: None,
            qr_open: false,
            qr_code_input: String::new(),
            password_login: PasswordLoginState::default(),
            #[cfg(feature = "screenshot")]
            screenshot_path: None,
            #[cfg(feature = "screenshot")]
            screenshot_requested: false,
            #[cfg(feature = "screenshot")]
            screenshot_ready_at: None,
        };
        // The next track starts at once, with or without the window.
        let repaint_target = app.repaint_target.clone();
        app.player.on_end(move || repaint_target.request_repaint());
        if demo {
            app.enter_demo();
        }
        app
    }

    pub fn uses_system_titlebar(&self) -> bool {
        self.system_titlebar
    }

    pub fn window_reopen_requested(&self) -> bool {
        self.window_reopen
    }

    /// A bare context for the time without a window. The closed window's own
    /// one goes with its glyphs, laid out text and last frame; what it
    /// remembers moves over, and on to the next window.
    pub(crate) fn background_context(&mut self) -> egui::Context {
        let ctx = egui::Context::default();
        // One empty pass before anything is remembered in it: fonts and frame
        // numbers exist only after the first.
        let input = egui::RawInput {
            focused: false,
            ..Default::default()
        };
        ctx.run_ui(input, |_| {}).drop_without_applying_deltas();
        self.prepare_reopened_window(&ctx);
        // Nothing here draws the pictures; the next window gets its own.
        ctx.tex_manager().write().take_delta().clear();
        ctx
    }

    pub(crate) fn attach_instance(
        &mut self,
        activation: crate::platform::single_instance::Activation,
    ) {
        activation.set_repaint_target(self.repaint_target.clone());
        self.instance_activation = Some(activation);
    }

    fn poll_instance_activation(&mut self, ctx: &egui::Context) {
        // Do not show a bootstrap-hidden window before its first UI frame has
        // reached the renderer. Keep early activation queued for the next tick.
        if ctx.cumulative_frame_nr() > 0
            && self
                .instance_activation
                .as_ref()
                .is_some_and(crate::platform::single_instance::Activation::take_pending)
            && !self.tray_quit_requested()
        {
            self.show_application(ctx);
        }
    }

    pub fn prepare_reopened_window(&mut self, ctx: &egui::Context) {
        self.system_media.window_recreated();
        if self.ui_context != *ctx {
            let memory = self.ui_context.memory(Clone::clone);
            ctx.memory_mut(|current| *current = memory);
            ctx.data_mut(|data| {
                // Frame numbers restart with the replacement context.
                data.remove::<u64>(egui::Id::new("vk-fast-window-command-frame"));
                data.remove::<u64>(egui::Id::new("player-pointer-release-frame"));
                data.remove::<(usize, f32)>(egui::Id::new("track-index-width"));
            });
            keybinds::forget(ctx);
            theme::install(ctx);
            self.set_zoom(ctx, self.ui_scale_applied);
            crate::ui::app_icon::rebind(&self.ui_context);
            crate::ui::app_icon::rebind(ctx);
            self.covers.rebind_context(ctx);
            self.avatars.rebind_context(ctx);
            self.mix_icons.rebind_context(ctx);
            self.playlist_controls.rebind(ctx);
            self.lyrics.rebind(ctx);
            self.qr_texture = self.qr_url.as_deref().and_then(|url| qr_image(ctx, url));
            // Existing worker clones share this target and wake the new window.
            self.repaint_target.set_context(ctx);
            // The former renderer has retired. Its queued texture frees must
            // not survive until the old worker context is eventually dropped.
            self.ui_context.tex_manager().write().take_delta().clear();
            self.ui_context = ctx.clone();
        }
        self.window_reopen = false;
        self.mini.window_made(ctx);
        self.last_history_frame = None;
        self.search.swipe.clear();
        self.scrolling.stop();
        self.autoscroll = Default::default();
        self.seek_position = None;
        self.time_slots = None;
        ctx.request_repaint();
    }

    #[cfg(feature = "screenshot")]
    pub fn with_screenshot(mut self, path: Option<std::path::PathBuf>) -> Self {
        self.screenshot_path = path;
        self
    }

    /// Screenshot builds only: show a scene that needs clicks otherwise.
    #[cfg(feature = "screenshot")]
    pub fn screenshot_scene(&mut self, ctx: &egui::Context, args: &[String]) {
        let has = |flag: &str| args.iter().any(|arg| arg == flag);
        if has("--interface") {
            self.settings_section = SettingsSection::Interface;
        }
        if has("--appearance") {
            self.settings_section = SettingsSection::Appearance;
        }
        if has("--cache") {
            self.settings_section = SettingsSection::Cache;
        }
        if has("--animations") {
            self.settings_section = SettingsSection::Animations;
        }
        if has("--equalizer") {
            self.settings_section = SettingsSection::Equalizer;
        }
        if has("--playing") || has("--queue") || has("--lyrics") || has("--fullscreen") {
            self.playing = self.library.tracks.first().cloned();
        }
        if has("--queue") {
            self.toggle_queue(ctx);
        }
        if has("--lyrics") {
            self.toggle_lyrics(ctx);
        }
        if has("--fullscreen") {
            self.set_lyrics_fullscreen(ctx, true);
        }
        if has("--recommendations") {
            self.recommendations.demo();
        }
        if has("--discography") {
            self.discography_demo(ctx);
        }
        if has("--theme-editor") {
            self.settings_section = SettingsSection::Appearance;
            self.open_theme_editor(ctx, None);
        }
        if has("--theme-delete") {
            self.settings_section = SettingsSection::Appearance;
            self.theme_delete = theme::Theme::all().last().filter(|theme| !theme.builtin());
        }
        if has("--accent-picker") {
            egui::Popup::open_id(ctx, egui::Id::new(crate::ui::appearance_ui::PICKER));
        }
        if has("--account-menu") {
            egui::Popup::open_id(ctx, egui::Id::new("account-popup"));
        }
        if has("--search-popup") {
            self.search_popup_demo();
        }
        if has("--password-login") {
            self.password_login.open = true;
        }
        if has("--anti-bot") {
            self.page = MusicPage::Library;
            self.audio_error = Some(UiError::Music(ApiError::Limited));
            crate::vk::api::hold_vk_for(Some(Duration::from_secs(4 * 60 + 52)));
        }
        if has("--toast") {
            self.track_menu_notice = Some((
                self.language
                    .text("Трек добавлен в очередь", "Track added to the queue")
                    .to_owned(),
                Instant::now() + Duration::from_secs(60),
            ));
        }
    }

    #[cfg(feature = "screenshot")]
    fn capture(&mut self, ui: &mut egui::Ui) {
        if self.cache_pending.is_some() {
            return;
        }
        let Some(path) = &self.screenshot_path else {
            return;
        };
        if matches!(self.page, MusicPage::Search(_)) {
            if self.pending.is_some()
                || self.search.popular_request.is_some()
                || self.search.hints_request.is_some()
                || self.search.results_request.is_some()
                || self.search.typed.request.is_some()
                || self.search.hints_due.is_some()
            {
                self.screenshot_ready_at = None;
                return;
            }
            let ready = self
                .screenshot_ready_at
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(1500));
            if Instant::now() < *ready {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                return;
            }
        }
        if self.page == MusicPage::Home {
            if self.pending.is_some()
                || self.home_request.is_some()
                || self.catalog_request.is_some()
            {
                self.screenshot_ready_at = None;
                return;
            }
            let ready = self
                .screenshot_ready_at
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(1500));
            if Instant::now() < *ready {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                return;
            }
        }
        let image = ui.input(|input| {
            input.events.iter().find_map(|event| {
                // Its own capture, not the theme circle's.
                if let egui::Event::Screenshot {
                    image, user_data, ..
                } = event
                    && user_data.data.is_none()
                {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(image) = image {
            let bytes: Vec<u8> = image
                .pixels
                .iter()
                .flat_map(|color| color.to_array())
                .collect();
            if let Err(error) = image::save_buffer_with_format(
                path,
                &bytes,
                image.width() as u32,
                image.height() as u32,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            ) {
                eprintln!("Could not save screenshot: {error}");
            }
            self.screenshot_path = None;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !self.screenshot_requested {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            self.screenshot_requested = true;
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        ui.horizontal(|ui| {
            let caption_width = if self.system_titlebar {
                0.0
            } else {
                titlebar::controls_width(ui.ctx())
            };
            let caption_room = caption_width
                + if caption_width > 0.0 {
                    ui.spacing().item_spacing.x
                } else {
                    0.0
                };
            #[cfg(any(windows, target_os = "macos", test))]
            let update_width = self.updater.notification_width();
            #[cfg(not(any(windows, target_os = "macos", test)))]
            let update_width = 0.0;
            let back = self.settings_open || !self.back_history.is_empty();
            let forward = !self.forward_history.is_empty();
            match history_buttons::show(ui, language, back, forward) {
                Some(history_buttons::Step::Back) => self.step_back_page(ui.ctx()),
                Some(history_buttons::Step::Forward) => self.go_forward(ui.ctx()),
                None => {}
            }
            let available = (ui.available_width() - 96.0 - caption_room - update_width).max(80.0);
            let search_width = if self.settings_open {
                available
            } else {
                let drag_width = if self.system_titlebar { 0.0 } else { 32.0 };
                let wide = search_ui::INPUT_WIDTH.min((available - drag_width).max(80.0));
                let rest = search_ui::input_rest_width(ui, language).min(wide);
                let open = self.search.field_open;
                let share =
                    self.search
                        .field_motion
                        .advance(ui.ctx(), open, if open { 1.0 } else { 0.0 });
                egui::lerp(rest..=wide, share)
            };
            let input = ui
                .allocate_ui_with_layout(
                    egui::vec2(search_width, 38.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if self.settings_open {
                            None
                        } else {
                            Some(search_ui::input(ui, &mut self.search.input, language))
                        }
                    },
                )
                .inner;
            if let Some(input) = input {
                let focused = input.focused;
                self.handle_global_search(ui, input);
                let open = focused || self.search_popup_shown();
                if self.search.field_open != open {
                    self.search.field_open = open;
                    ui.ctx().request_repaint();
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.system_titlebar {
                    titlebar::controls(ui, language);
                }
                self.account_button(ui);
                if icons::compact_button(
                    ui,
                    Icon::Settings,
                    language.text("Настройки", "Settings"),
                    true,
                    self.settings_open,
                )
                .clicked()
                {
                    if self.settings_open {
                        self.go_back(ui.ctx());
                    } else {
                        self.open_settings(ui.ctx());
                    }
                }
                #[cfg(any(windows, target_os = "macos", test))]
                self.updater.notification_button(ui, language);
            });
        });
    }

    pub fn panel_widths(&self) -> [f32; 2] {
        self.panel_widths
    }

    pub fn restore_panel_widths(&mut self, widths: [f32; 2]) {
        self.panel_widths = [
            widths[0].clamp(LEFT_PANEL_WIDTHS.0, LEFT_PANEL_WIDTHS.1),
            widths[1].clamp(RIGHT_PANEL_WIDTHS.0, RIGHT_PANEL_WIDTHS.1),
        ];
    }

    pub fn left_panel_collapsed(&self) -> bool {
        self.left_sidebar_collapsed
    }

    pub fn restore_left_panel_collapsed(&mut self, collapsed: bool) {
        self.left_sidebar_collapsed = collapsed;
    }

    /// Start each frame from the chosen width, unless the user is dragging
    /// the edge right now: egui then owns the size until the drag ends.
    pub(super) fn seed_panel_width(ctx: &egui::Context, id: &str, width: f32) {
        let id = egui::Id::new(id);
        if ctx
            .read_response(id.with("__resize"))
            .is_some_and(|response| response.dragged())
        {
            return;
        }
        let state = egui::containers::panel::PanelState {
            outer_rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1.0)),
        };
        ctx.data_mut(|data| data.insert_persisted(id, state));
    }

    /// Keep a width only from the user's own drag: a window that is briefly
    /// too narrow squeezes the panel without forgetting the chosen width.
    pub(super) fn remember_panel_width(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        id: &str,
        width: f32,
    ) {
        let dragged = ctx
            .read_response(egui::Id::new(id).with("__resize"))
            .is_some_and(|response| response.dragged() || response.drag_stopped());
        if dragged && width.is_finite() {
            let (min, max) = [LEFT_PANEL_WIDTHS, RIGHT_PANEL_WIDTHS][index];
            self.panel_widths[index] = width.clamp(min, max);
        }
    }

    fn render(&mut self, ui: &mut egui::Ui) {
        let started = Instant::now();
        // Closing the window may keep the app in the tray; Ctrl+Q never does.
        if keybinds::take_quit(ui.ctx()) {
            crate::diagnostics::event("window", "quit: shortcut");
            self.request_quit(ui.ctx());
        }
        // Before any widget sees it: Space only pauses (or types in a field).
        keybinds::take_space(ui.ctx());
        if let Some(chosen) = self.theme_reveal.poll(ui.ctx()) {
            self.choose_theme(ui.ctx(), chosen);
        }
        theme::set_explicit_badges(ui.ctx(), self.explicit_badge);
        if self.mini.open {
            self.mini_player(ui);
            self.log_frame(ui.ctx(), started);
            return;
        }
        self.cover_flight.begin_frame();
        crate::ui::page_flight::set_enabled(
            ui.ctx(),
            self.cover_flight_enabled
                && crate::ui::animations::on(crate::ui::animations::Kind::AlbumCover),
        );
        self.render_frame(ui);
        self.paint_cover_flight(ui.ctx());
        crate::ui::page_flight::paint(ui.ctx(), &mut self.covers, self.page_rect);
        crate::ui::queue_flight::paint(ui.ctx(), &mut self.covers);
        icons::paint_left_heart(ui);
        crate::ui::dialog::paint_closing(ui.ctx());
        self.theme_reveal.paint(ui.ctx());
        self.autoscroll.show_cursor(ui.ctx());
        // Rows drawn this frame that still miss their album's name.
        self.request_album_titles(ui.ctx());
        self.log_frame(ui.ctx(), started);
    }

    /// The playing track's cover, between the player and fullscreen lyrics.
    fn paint_cover_flight(&mut self, ctx: &egui::Context) {
        let track = self.playing.as_ref();
        let large = track.and_then(crate::ui::lyrics_ui::fullscreen_cover);
        let shown = track.and_then(crate::covers::cover_lookup::cover);
        let urls: Vec<&str> = [large.as_deref(), shown.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        self.cover_flight.paint(ctx, &mut self.covers, &urls);
    }

    fn render_frame(&mut self, ui: &mut egui::Ui) {
        self.scrolling.apply(ui.ctx());
        crate::ui::track_drag::begin_frame(ui.ctx());
        if ui.ctx().current_pass_index() == 0 {
            let enabled = self.middle_autoscroll && !self.lyrics.fullscreen;
            self.autoscroll.apply(ui.ctx(), enabled, self.page_rect);
        }
        self.poll_lyrics(ui.ctx());
        if self.lyrics.fullscreen
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.set_lyrics_fullscreen(ui.ctx(), false);
        }
        // Fullscreen lyrics included: they fill the window as it is, and it
        // is dragged by its top like any other; in a real fullscreen window
        // the region itself does nothing.
        if !self.system_titlebar {
            let window = ui.ctx().viewport_rect();
            let caption = egui::Rect::from_min_max(
                window.min,
                egui::pos2(window.right(), (window.top() + 50.0).min(window.bottom())),
            );
            // Register the background first: search, navigation, account and
            // caption buttons keep their own pointer interactions above it.
            titlebar::drag_region(ui, caption, ui.id().with("window-caption-drag"));
        }
        if ui.ctx().current_pass_index() == 0
            && self.playlist_create_form.is_none()
            && !self.playlist_controls.has_modal()
            && !self.audio_upload.has_modal()
            && self.theme_delete.is_none()
            && self.theme_exit.is_none()
        {
            if ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Extra1)) {
                if self.lyrics.fullscreen {
                    self.set_lyrics_fullscreen(ui.ctx(), false);
                } else {
                    self.step_back_page(ui.ctx());
                }
            } else if !self.lyrics.fullscreen
                && ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Extra2))
            {
                self.go_forward(ui.ctx());
            }
        }
        // While the cover flies, the window is drawn as it is, with the
        // scene of fullscreen lyrics over it (`lyrics_scene`).
        let lyrics_fullscreen = self.lyrics.fullscreen && !self.cover_flight.flying();
        // Under fullscreen lyrics, a light theme's player bar turns dark with
        // the scene above it.
        let dark_bar = lyrics_fullscreen && theme::is_light();
        // The setting hides the player under fullscreen lyrics: playback
        // still follows the keyboard and the media keys.
        let show_player = !(lyrics_fullscreen && self.hide_player_in_fullscreen);
        let mut player = |ui: &mut egui::Ui| {
            egui::Panel::bottom("player")
                // The page's light separator would glare over the dark scene.
                .show_separator_line(!dark_bar)
                .frame(
                    Frame::new()
                        .fill(theme::panel())
                        .inner_margin(egui::Margin::symmetric(16, PLAYER_PADDING_Y)),
                )
                .show(ui, |ui| {
                    if dark_bar {
                        *ui.visuals_mut() = theme::visuals(&crate::ui::palette::current());
                    }
                    self.player_bar(ui);
                })
                .response
                .rect
        };
        let player = match (show_player, dark_bar) {
            (false, _) => None,
            (true, true) => Some(crate::ui::palette::dark_scene(|| player(ui))),
            (true, false) => Some(player(ui)),
        };
        if lyrics_fullscreen {
            let player_reveal = if self.hide_player_in_fullscreen {
                self.advance_fullscreen_hover_player(ui.ctx())
            } else {
                self.lyrics.reset_player_reveal();
                0.0
            };
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                // Over the cover: a dark scene in a light theme too.
                .show(ui, |ui| {
                    theme::dark_scene(ui, |ui| self.lyrics_fullscreen(ui))
                });
            if self.hide_player_in_fullscreen {
                self.paint_fullscreen_hover_player(ui, dark_bar, player_reveal);
            }
            // The window keeps its size under the lyrics, so its edges
            // still resize it.
            if !self.system_titlebar && !egui::Popup::is_any_open(ui.ctx()) {
                titlebar::resize(ui.ctx());
            }
            self.render_overlays_and_shortcuts(ui);
            return;
        }
        self.lyrics.reset_player_reveal();
        self.left_panel(ui);
        // Home may stand on VK Mix's colours: then neither its page nor the toolbar
        // over it has another background.
        let mut backdrop = (!self.settings_open
            && self.page == MusicPage::Home
            && self.mix_style == preferences::MixStyle::Gradient)
            .then(|| crate::ui::home_ui::Backdrop::new(ui));
        let ground = if backdrop.is_some() {
            Color32::TRANSPARENT
        } else {
            theme::background()
        };
        egui::Panel::top("header")
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(ground).inner_margin(HEADER_MARGIN))
            .show(ui, |ui| self.toolbar(ui));
        self.right_panel(ui);
        if let Some(backdrop) = &mut backdrop {
            backdrop.end_at(ui.available_rect_before_wrap().right());
        }
        self.slide_page_beside_left_panel(ui);
        let page = egui::CentralPanel::default()
            .frame(Frame::new().fill(ground).inner_margin(egui::Margin {
                left: 8,
                right: 8,
                top: if !self.settings_open && matches!(self.page, MusicPage::Search(_)) {
                    8
                } else {
                    16
                },
                bottom: if self.settings_open {
                    SETTINGS_EDGE as i8
                } else {
                    0
                },
            }))
            .show(ui, |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                if self.settings_open {
                    self.settings_content(ui);
                } else if self.page == MusicPage::Home {
                    self.home_content(ui, backdrop.as_ref());
                } else if matches!(self.page, MusicPage::Explore(_)) {
                    self.explore_content(ui);
                } else if matches!(self.page, MusicPage::Search(_)) {
                    self.search_content(ui);
                } else if matches!(self.page, MusicPage::ArtistDiscography(_)) {
                    self.discography_content(ui);
                } else if self.page == MusicPage::LocalFiles {
                    self.local_files_content(ui);
                } else if self.page.detail_key().is_some() {
                    self.detail_content(ui);
                } else {
                    self.content(ui);
                }
            });
        self.page_rect = page.response.rect;
        self.search_popup(ui.ctx());
        crate::ui::track_drag::end_frame(ui.ctx(), &mut self.covers);
        let _ = self.qr_window(ui.ctx());
        self.password_window(ui.ctx());
        self.mix_settings_window(ui.ctx());
        self.recommendation_settings_window(ui.ctx());
        self.add_tracks_window(ui.ctx());
        self.playlist_create_window(ui.ctx());
        self.playlist_manage_window(ui.ctx());
        self.local_cover_window(ui.ctx());
        self.audio_upload_window(ui.ctx());
        if !self.system_titlebar
            && !self.qr_open
            && !self.password_login.open
            && !self.mix_settings.open
            && !self.audio_upload.has_modal()
            && self.playlist_create_form.is_none()
            && !self.playlist_controls.has_modal()
            && !egui::Popup::is_any_open(ui.ctx())
        {
            titlebar::resize(ui.ctx());
        }
        // Opening or closing, fullscreen lyrics over the window, where they
        // stand once open: above the player, or over all of it when it hides.
        if self.cover_flight.flying() {
            let window = ui.ctx().viewport_rect();
            let full = match player {
                Some(player) if !self.hide_player_in_fullscreen => window.with_max_y(player.top()),
                _ => window,
            };
            self.lyrics_scene(ui.ctx(), full);
        }
        self.render_overlays_and_shortcuts(ui);
    }

    fn render_overlays_and_shortcuts(&mut self, ui: &mut egui::Ui) {
        if !self.system_titlebar {
            titlebar::fullscreen_buttons(ui.ctx(), self.language);
        }
        if self.audio_upload.has_modal() {
            return;
        }
        #[cfg(any(windows, target_os = "macos", test))]
        {
            self.updater
                .dialog(ui.ctx(), self.language, &self.repaint_target);
            if self.updater.open {
                return;
            }
        }
        if !self.render_track_unavailable_notice(ui.ctx()) && !self.playlist_mix_notice(ui.ctx()) {
            let menu_error = self.track_menu_error.is_some();
            if let Some(error) = self.track_menu_error.as_ref().or(self.like_error.as_ref()) {
                let message = if menu_error && *error == ApiError::Rejected {
                    self.language
                        .text(
                            "VK не разрешил выполнить это действие.",
                            "VK did not allow this action.",
                        )
                        .into()
                } else {
                    error.localized(self.language)
                };
                // VK's own limits are told apart from what the app failed at.
                let title = error.limit_title(self.language).unwrap_or(if menu_error {
                    self.language.text(
                        "Не удалось выполнить действие",
                        "Could not complete the action",
                    )
                } else {
                    self.language.text(
                        "Не удалось обновить мою музыку",
                        "Could not update My music",
                    )
                });
                let mut dismiss = false;
                // Errors hide by themselves too, given longer to read than
                // the short notices.
                let shown = (self.track_menu_error.clone(), self.like_error.clone());
                if self.error_shown.as_ref() != Some(&shown) {
                    self.error_shown = Some(shown);
                    self.error_closing = Some(Instant::now() + Duration::from_secs(6));
                }
                let opacity = self
                    .error_closing
                    .map_or(1.0, |until| notice_fade::opacity(ui.ctx(), until));
                egui::Area::new(egui::Id::new("library-action-error"))
                    .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -112.0))
                    .order(egui::Order::Foreground)
                    .show(ui.ctx(), |ui| {
                        ui.multiply_opacity(opacity);
                        Frame::popup(ui.style()).inner_margin(12).show(ui, |ui| {
                            ui.set_max_width(340.0);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(title).color(theme::strong()));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::Vec2::splat(22.0),
                                        Sense::hover(),
                                    );
                                    dismiss = icons::panel_button(
                                        ui,
                                        rect,
                                        Icon::Close,
                                        self.language.text("Закрыть", "Close"),
                                    )
                                    .clicked();
                                });
                            });
                            ui.label(RichText::new(message).color(theme::muted()));
                        });
                    });
                if dismiss && let Some(until) = &mut self.error_closing {
                    notice_fade::dismiss(ui.ctx(), until);
                }
                if self
                    .error_closing
                    .is_some_and(|until| Instant::now() >= until)
                {
                    self.like_error = None;
                    self.track_menu_error = None;
                    self.error_closing = None;
                    self.error_shown = None;
                }
            } else if let Some((message, until)) = &self.track_menu_notice {
                self.error_closing = None;
                self.error_shown = None;
                let until = *until;
                if Instant::now() >= until {
                    self.track_menu_notice = None;
                    self.library_undo = None;
                } else {
                    // The undo belongs to this notice only, not to a newer one.
                    let playlist_undo = self
                        .playlist_removal
                        .pending
                        .as_ref()
                        .is_some_and(|removal| removal.until == until);
                    let undo = if playlist_undo {
                        Some(true)
                    } else {
                        self.library_undo
                            .as_ref()
                            .filter(|undo| undo.until == until)
                            .map(|_| {
                                self.like_request.is_none() && self.playlist_add_request.is_none()
                            })
                    };
                    let opacity = notice_fade::opacity(ui.ctx(), until);
                    let mut undone = false;
                    egui::Area::new(egui::Id::new("track-menu-notice"))
                        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -112.0))
                        .order(egui::Order::Foreground)
                        .show(ui.ctx(), |ui| {
                            ui.multiply_opacity(opacity);
                            Frame::popup(ui.style()).inner_margin(12).show(ui, |ui| {
                                ui.set_max_width(360.0);
                                let Some(enabled) = undo else {
                                    // Text alone: no row sized for a button.
                                    ui.label(message);
                                    return;
                                };
                                ui.horizontal(|ui| {
                                    ui.label(message);
                                    {
                                        let response = ui.add_enabled(
                                            enabled,
                                            egui::Button::new(self.language.text("Отмена", "Undo")),
                                        );
                                        undone = response.clicked();
                                        release_pointer_focus(&response);
                                    }
                                });
                            });
                        });
                    if undone {
                        if playlist_undo {
                            self.undo_playlist_removal();
                        } else {
                            self.undo_library_removal(ui.ctx());
                        }
                        if let Some((_, until)) = &mut self.track_menu_notice {
                            notice_fade::dismiss(ui.ctx(), until);
                        }
                    }
                }
            } else {
                self.error_closing = None;
                self.error_shown = None;
            }
        }
        if ui.ctx().current_pass_index() == 0
            && (!self.settings_open || self.lyrics.fullscreen)
            && !self.qr_open
            && !self.password_login.open
            && !self.mix_settings.open
            && self.playlist_create_form.is_none()
            && !self.playlist_controls.has_modal()
            && !egui::Popup::is_any_open(ui.ctx())
            && !ui.ctx().text_edit_focused()
            && ui.input(|input| input.pointer.button_released(egui::PointerButton::Primary))
            && let Some(id) = ui.ctx().memory(|memory| memory.focused())
        {
            ui.ctx().memory_mut(|memory| memory.surrender_focus(id));
            let frame = ui.ctx().cumulative_frame_nr();
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::new("player-pointer-release-frame"), frame)
            });
        }
        self.handle_shortcuts(ui.ctx());
    }
}

impl eframe::App for MusicApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::background().to_normalized_gamma_f32()
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.background_tick(ctx, Some(frame));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render(ui);
        if ui.ctx().cumulative_frame_nr() < 3 {
            // Keep startup reveal frames flowing until the window finishes its
            // cloaked native presents, then run deferred init on frame 3.
            ui.ctx().request_repaint();
        }
        #[cfg(feature = "screenshot")]
        self.capture(ui);
    }
}

impl MusicApp {
    pub(super) fn background_tick(&mut self, ctx: &egui::Context, frame: Option<&eframe::Frame>) {
        // Defer non-visual native initialization across the cloaked startup
        // reveal frames (0..3) so tray/SMTC/hotkey setup cannot delay reveal.
        let startup_reveal_frame = frame.is_some() && ctx.cumulative_frame_nr() < 3;
        if !startup_reveal_frame {
            #[cfg(any(windows, target_os = "macos", test))]
            {
                if self.updater.tick(&self.repaint_target) {
                    self.request_quit(ctx);
                }
                if let Some(delay) = self.updater.next_check_in() {
                    ctx.request_repaint_after(delay);
                }
            }
            self.sweep_audio_cache(ctx);
            self.poll_volume_keys();
            self.release_hidden_window(ctx, frame);
            self.poll_system_tray(ctx, frame);
            self.poll_system_media(ctx, frame);
            self.poll_remote(ctx);
        }
        self.save_session_cookies();
        crate::ui::ui_fonts::refresh(ctx);
        self.poll_instance_activation(ctx);
        self.poll_links(ctx);
        self.poll_link_track(ctx);
        self.poll_link_handler();
        self.cover_lookup.poll(self.deezer_covers);
        if self.deezer_covers && !self.in_tray() && self.cover_lookup.prefetch_due() {
            crate::covers::cover_lookup::prefetch(self.view_tracks());
        }
        self.preload_fullscreen_cover(ctx);
        self.poll_lyrics(ctx);
        self.poll(ctx);
        // The saved Home and sidebar are read right after sign-in, before
        // VK answers anything.
        if self.session.is_some() {
            self.start_screen_cache(ctx);
        }
        self.poll_screen_cache();
        self.poll_library_tail();
        self.poll_home(ctx);
        self.poll_home_catalog();
        self.poll_explore(ctx);
        self.drive_explore(ctx);
        self.poll_recent(ctx);
        self.drive_recent(ctx);
        self.poll_library_search(ctx);
        self.poll_playlists(ctx);
        self.poll_library_artists(ctx);
        if !self.playlists_requested && self.playlist_ready() {
            self.load_playlists(ctx, false);
        }
        self.poll_search(ctx);
        self.drive_search(ctx);
        self.poll_downloads();
        self.poll_download_dir();
        self.poll_local_music(ctx);
        self.refresh_library_view();
        self.poll_detail(ctx);
        self.poll_list_tail(ctx);
        self.poll_artist_popular(ctx);
        self.poll_discography(ctx);
        self.poll_metadata(ctx);
        self.hydrate_library_dates(ctx);
        self.poll_like(ctx);
        self.poll_dislike(ctx);
        self.poll_playlist_add(ctx);
        self.poll_playlist_removal(ctx);
        self.poll_reorder(ctx);
        self.poll_album_titles(ctx);
        self.request_release_titles(ctx);
        self.poll_playlist_create(ctx);
        self.poll_audio_upload(ctx);
        self.poll_playlist_actions(ctx);
        self.poll_broadcast(ctx);
        if self.library_refresh_due && self.pending.is_none() {
            self.library_refresh_due = false;
            self.load_page(ctx, true);
        }
        self.check_library(ctx);
        if let Some(key) = self.fullscreen_metadata_key() {
            self.hydrate_metadata(ctx, vec![key], false);
            // Only once it really went out: another request may be under way.
            if self.metadata_attempted.contains(&key) {
                self.fullscreen_metadata = Some(key);
            }
        } else if self.resume_position.is_none()
            && let Some(track) = self.playing.as_ref().filter(|track| {
                track.artists.is_empty()
                    || track.subtitle.is_none()
                    || track.library_liked.is_none()
            })
        {
            self.hydrate_metadata(ctx, vec![track.key()], false);
        }
        self.poll_mix(ctx);
        self.prepare_queue_end_mix(ctx);
        if self.mix_active
            && self.mix_has_more
            && !self.unavailable_playback.halted()
            && !self.unavailable_playback.active()
            && self.mix_request.is_none()
            && self.mix_error.is_none()
            && self.mix_retry_due(ctx)
        {
            let remaining = self
                .playing
                .as_ref()
                .map(|playing| self.play_order.remaining_after(playing.key()));
            if remaining.is_some_and(|remaining| remaining <= 3) {
                self.load_mix(ctx, false);
            }
        }
        if self.page == MusicPage::Home
            && !self.home_requested
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.music.is_some())
            && (self.library.offset > 0 || self.library.exhausted)
        {
            self.load_home(ctx);
        }
        self.poll_library_save(ctx);
        self.poll_recent_save(ctx);
        self.poll_playback(ctx);
        self.poll_listening(ctx);
        let snapshot = self.player.snapshot();
        let failure = match snapshot.state {
            PlaybackState::Failed(error) => Some(error),
            _ => None,
        };
        if failure != self.logged_playback_failure {
            if let Some(error) = &failure {
                crate::diagnostics::event(
                    "playback",
                    &format!(
                        "engine_failed: {error:?} position_s={:.2} track_s={}",
                        snapshot.position,
                        self.playing.as_ref().map_or(0, |track| track.duration)
                    ),
                );
            }
            self.logged_playback_failure = failure;
        }
        self.poll_qr(ctx);
        self.poll_password_login(ctx);
        self.poll_mix_settings(ctx);
        self.poll_recommendation_settings(ctx);
        self.poll_cache(ctx);
        self.poll_theme_files(ctx);
        self.follow_vk_hold(ctx);
        self.publish_system_media();
        self.tell_elsewhere();
        self.publish_remote();
        self.publish_discord_rpc();
        if self.qr_open || self.password_login.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.follow_keyboard_zoom(ctx);
        self.follow_monitor_scale(ctx);
        if let Some(deadline) = self.ui_scale_save_at {
            if Instant::now() >= deadline {
                self.ui_scale_save_at = None;
                self.save_ui_scale_now();
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
        if let Some(deadline) = self.equalizer_save_at {
            if Instant::now() >= deadline {
                self.equalizer_save_at = None;
                self.save_equalizer_now();
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
        if let Some(deadline) = self.accent_save_at {
            if Instant::now() >= deadline {
                self.accent_save_at = None;
                self.save_accent_now();
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
        if let Some(deadline) = self.volume_save_at {
            if Instant::now() >= deadline {
                self.volume_save_at = None;
                self.volume_save_failed = !save_volume_value(self.player.snapshot().volume);
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
        if self.restoring {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        // Another device wakes the app itself when something changes there;
        // only what is seen of its track moves on here.
        let in_tray = self.in_tray();
        let elsewhere = self.plays_elsewhere();
        if elsewhere && in_tray {
            self.player.set_watched(false);
            return;
        }
        let snapshot = self
            .elsewhere_snapshot()
            .unwrap_or_else(|| self.player.snapshot());
        self.player.set_watched(!in_tray);
        let paused_buffering = snapshot.state == PlaybackState::Paused
            && !in_tray
            && self.playing.is_some()
            && !self.playing_offline
            && self.resume_position.is_none()
            && snapshot.buffered_until <= snapshot.position + 0.05;
        if self.playback_pending.is_some()
            || snapshot.state == PlaybackState::Loading
            || paused_buffering
        {
            // What is found wakes the app itself; in the tray only the start
            // of the sound is left to notice.
            ctx.request_repaint_after(std::time::Duration::from_millis(if in_tray {
                500
            } else {
                100
            }));
        } else if snapshot.state == PlaybackState::Playing {
            // Only when something visibly changes or the track ends: paused
            // music needs no wakes at all.
            let duration = self
                .playing
                .as_ref()
                .map_or(0.0, |track| f64::from(track.duration));
            let mut wake = if in_tray {
                unseen_wake(snapshot.position, duration)
            } else {
                playing_wake(snapshot.position, duration, self.seek_pixels)
            };
            // Wake for the crossfade's start too, even with no window shown.
            let fade = if self.crossfade {
                f64::from(self.crossfade_seconds)
            } else {
                0.0
            };
            let next_in = duration - fade - snapshot.position;
            let skipped = self.crossfade
                && self.crossfade_skipped.is_some()
                && self.crossfade_skipped == self.playing.as_ref().map(Track::key);
            if duration > 0.0 && !self.finished_handled && !skipped {
                // The next track's preload and its start, whichever comes next.
                let preload_in = next_in - PRELOAD_SECONDS;
                for at in [preload_in, next_in] {
                    if at > 0.0 {
                        wake = wake.min(Duration::from_secs_f64(at + 0.005));
                        break;
                    }
                }
            }
            ctx.request_repaint_after(wake);
        }
    }
}

impl MusicApp {
    /// VK limited the app's requests (its anti-bot check): the app sends VK
    /// nothing for a while (`api::vk_hold_left`) and, once the pause is
    /// over, loads music again by itself, with or without the window.
    fn follow_vk_hold(&mut self, ctx: &egui::Context) {
        if let Some(left) = crate::vk::api::vk_hold_left() {
            self.vk_hold_seen = true;
            ctx.request_repaint_after(left + Duration::from_millis(50));
        } else if self.vk_hold_seen && self.pending.is_none() {
            self.vk_hold_seen = false;
            if matches!(&self.audio_error, Some(UiError::Music(error)) if error.passes())
                && self.session.is_some()
            {
                crate::diagnostics::event("session", "VK pause over; loading music again");
                self.load_page(ctx, true);
            }
            // The open page, too, if the pause left it with an error.
            let error = match &self.page {
                MusicPage::Home => &self.home_error,
                MusicPage::Search(_) => &self.search.results_error,
                MusicPage::ArtistPopular(_) => &self.artist_popular_error,
                MusicPage::Explore(_) => self.explore_error(),
                MusicPage::Library | MusicPage::ArtistLibrary(_) => &None,
                _ => &self.detail_error,
            };
            if error.as_ref().is_some_and(ApiError::passes) && self.session.is_some() {
                if matches!(self.page, MusicPage::Explore(_)) {
                    // Only its continuation, if that is what failed.
                    self.retry_explore(ctx);
                    return;
                }
                self.reload_page(ctx);
            }
        }
    }
}

/// The longest sleep while music plays in the tray. Windows shows the position
/// it was last given and asks for a new one about every five seconds; the
/// others count it on by themselves, and it is only checked now and then (the
/// sound may have waited for the network).
const UNSEEN_WAKE: f64 = if cfg!(windows) { 5.0 } else { 10.0 };

/// The next wake while music plays and no window shows it: the track's end
/// (the player wakes the app then too), or `UNSEEN_WAKE`.
fn unseen_wake(position: f64, duration: f64) -> std::time::Duration {
    let mut wait = UNSEEN_WAKE;
    if duration > 0.0 {
        wait = wait.min((duration - position).max(0.0) + 0.02);
    }
    std::time::Duration::from_secs_f64(wait.max(0.05))
}

/// The next wake while music plays: when the elapsed time ticks to the next
/// second, the seek bar moves by a physical pixel (at most twice a second),
/// or the track ends (the player wakes the window then too:
/// `Player::on_end`). Between 50 ms and 1 s.
fn playing_wake(position: f64, duration: f64, seek_pixels: f32) -> std::time::Duration {
    let to_second = 1.0 - position.rem_euclid(1.0) + 0.005;
    let mut wait = to_second;
    if duration > 0.0 {
        if seek_pixels >= 1.0 {
            wait = wait.min((duration / f64::from(seek_pixels)).max(0.5));
        }
        wait = wait.min((duration - position).max(0.0) + 0.02);
    } else {
        // Without a known length, the end is checked often.
        wait = wait.min(0.25);
    }
    std::time::Duration::from_secs_f64(wait.clamp(0.05, 1.0))
}

/// Background threads that only read (from VK, the compositor or the disk) or
/// wait for a folder to be chosen, safe to leave behind when the application
/// exits.
/// How long exit waits for a change of the system's link handler.
const LINK_HANDLER_EXIT: Duration = Duration::from_secs(1);

fn read_only_worker(name: Option<&str>) -> bool {
    matches!(
        name,
        Some(
            "vk-api"
                | "vk-home"
                | "vk-home-playlist"
                | "vk-explore"
                | "vk-search"
                | "vk-artist-album"
                | "vk-list-tail"
                | "vk-track-metadata"
                | "vk-track-prefetch"
                | "vk-resolve-audio"
                | "vk-lyrics"
                | "vk-mix"
                | "vk-mix-settings"
                | "vk-playlists"
                | "vk-owner-playlists"
                | "vk-library-artists"
                | "vk-link-track"
                | "vk-discord-links"
                | "vk-playlist-play"
                | "vk-qr-login"
                | "vk-window-focus"
                | "vk-broadcast"
                | "vk-listening"
                | "vk-screen-cache"
                | "vk-library-tail"
                | "vk-library-check"
                | "vk-album-titles"
                | "vk-album-names"
                | "vk-artist-popular"
                | "vk-artist-picks"
                | "vk-artist-search"
                | "vk-discography"
                | "vk-mix-ahead"
                | "vk-storage"
                | "vk-local-folder"
                | "vk-download-folder"
        )
    )
}

impl Drop for MusicApp {
    fn drop(&mut self) {
        self.tray.detach();
        self.system_media.detach();
        self.discord_rpc.detach();
        self.remote.detach();
        // Capture committed media time before Stop resets the engine snapshot.
        let resume = self.playback_resume_snapshot();
        self.cancel_qr();
        self.cancel_password_login();
        self.pending = None;
        self.home_request = None;
        self.explore = explore_app::State::default();
        self.recents = recent_app::State::default();
        self.library_search = library_search::State::default();
        self.detail_request = None;
        self.detail_behind = None;
        self.list_tail = list_tail::State::default();
        self.playlist_request = None;
        self.metadata_request = None;
        // It reads the whole of My music at a background pace: many seconds.
        self.library_check = library_check::State::default();
        // Dropping one of these cancels it: what was pressed is still sent,
        // by the workers awaited below.
        std::mem::forget(self.like_request.take());
        std::mem::forget(self.playlist_add_request.take());
        std::mem::forget(self.playlist_create_request.take());
        self.playlist_create_form = None;
        self.playlist_controls = playlist_actions::State::default();
        self.library_browser = library_app::State::default();
        self.audio_upload = audio_upload_app::State::default();
        self.search.cancel_requests();
        // Its worker waits for the next track to add until this is gone;
        // what was pressed is still added.
        self.add_tracks = None;
        self.mix_request = None;
        if let Some(cancel) = self.playback_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.playback_pending = None;
        self.pause_after_resolve = false;
        self.player.stop();
        // A removal whose Undo was still offered is sent; the worker below
        // is awaited like other account changes.
        self.send_all_playlist_removals();
        self.save_album_names(true);
        self.save_session_cookies();
        if self.volume_save_at.is_some() {
            let _ = save_volume_value(self.player.snapshot().volume);
        }
        if self.equalizer_save_at.take().is_some() {
            self.save_equalizer_now();
        }
        if self.accent_save_at.take().is_some() {
            self.save_accent_now();
        }
        if self.ui_scale_save_at.take().is_some() {
            self.save_ui_scale_now();
        }
        if self.cache_save_at.is_some() {
            let _ = preferences::save_cache_limit_mb(self.cache_limit_mb);
        }
        self.stop_all_downloads();
        for worker in self.workers.drain(..) {
            // Canceled reads may still wait for VK's answer (up to the HTTP
            // timeout); the process exits without them. Saves and account
            // changes are still awaited.
            // Changing the system's link handler may wait for the person's
            // answer in the browser, or for a system tool: not for long.
            if worker.thread().name() == Some("vk-link-handler") {
                let until = Instant::now() + LINK_HANDLER_EXIT;
                while !worker.is_finished() && Instant::now() < until {
                    thread::sleep(Duration::from_millis(10));
                }
                continue;
            }
            if worker.is_finished() || !read_only_worker(worker.thread().name()) {
                let _ = worker.join();
            }
        }
        let recent_failed = self
            .recent_save_pending
            .as_ref()
            .is_some_and(|receiver| receiver.try_recv().is_ok_and(|saved| !saved));
        if recent_failed && let Some((owner, tracks)) = self.recent_save_current.take() {
            self.recent_save_queue.entry(owner).or_insert(tracks);
        }
        for (owner, tracks) in self.recent_save_queue.drain() {
            let _ = write_recent_snapshot(owner, &tracks);
        }
        let failed = self
            .library_save_pending
            .as_ref()
            .is_some_and(|receiver| receiver.try_recv().is_ok_and(|saved| !saved));
        if failed && let Some((owner, tracks)) = self.library_save_current.take() {
            self.library_save_queue.entry(owner).or_insert(tracks);
        }
        for (owner, tracks) in self.library_save_queue.drain() {
            let _ = write_library_snapshot(owner, &tracks);
        }
        if let Some((owner, snapshot)) = resume {
            let _ = write_playback_resume(owner, &snapshot);
        }
    }
}

/// The system scales each monitor itself (a Wayland compositor, macOS), so
/// there is no scale to follow the monitor's resolution.
fn system_scales_monitors() -> bool {
    cfg!(target_os = "macos") || wayland_session()
}

/// A Wayland session: the compositor scales each monitor itself.
fn wayland_session() -> bool {
    matches!(
        crate::platform::volume_keys::support(),
        crate::platform::volume_keys::Support::Wayland
    )
}

/// The scale a monitor calls for: its shorter side over 1080 pixels (1440p
/// 135 %, 4K 200 %), in steps of 5 %, beyond the system's own scale
/// (`native`, already applied) and never below it.
fn monitor_scale(short_side: f32, native: f32) -> u16 {
    let wanted = (short_side / 1080.0).clamp(1.0, 2.5);
    let zoom = (wanted / native.max(0.5)).max(1.0);
    let percent = ((zoom * 20.0).round() * 5.0) as u16;
    percent.clamp(
        *preferences::UI_SCALE_RANGE.start(),
        *preferences::UI_SCALE_RANGE.end(),
    )
}

#[cfg(test)]
mod tests;
