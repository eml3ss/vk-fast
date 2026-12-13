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

#[path = "album_titles.rs"]
mod album_titles;
#[path = "app_diagnostics.rs"]
mod app_diagnostics;
#[path = "audio_upload_app.rs"]
mod audio_upload_app;

#[cfg(test)]
#[path = "crossfade_tests.rs"]
mod crossfade_tests;
#[cfg(test)]
#[path = "current_settings_tests.rs"]
mod current_settings_tests;
#[path = "discography_app.rs"]
mod discography_app;
#[path = "discord_rpc_app.rs"]
mod discord_rpc_app;
#[path = "download_app.rs"]
mod download_app;
#[cfg(target_os = "ios")]
#[path = "ios_app.rs"]
mod ios_app;
#[cfg(target_os = "ios")]
#[path = "ios_now_playing.rs"]
mod ios_now_playing;
#[cfg(target_os = "ios")]
#[path = "ios_player.rs"]
mod ios_player;
#[path = "library_app.rs"]
mod library_app;
#[cfg(test)]
#[path = "library_membership_tests.rs"]
mod library_membership_tests;
#[path = "local_music_app.rs"]
mod local_music_app;
#[path = "lyrics_app.rs"]
mod lyrics_app;
#[path = "mix_prepare.rs"]
mod mix_prepare;
#[path = "notice_fade.rs"]
mod notice_fade;
#[cfg(test)]
#[path = "owner_page_tests.rs"]
mod owner_page_tests;
#[path = "playback_retry.rs"]
mod playback_retry;
#[path = "playlist_actions.rs"]
mod playlist_actions;
#[path = "playlist_add_app.rs"]
mod playlist_add_app;
#[path = "playlist_removal.rs"]
mod playlist_removal;
#[path = "queue_app.rs"]
mod queue_app;
#[path = "recommendations_app.rs"]
mod recommendations_app;
#[path = "row_drag.rs"]
mod row_drag;
#[path = "screen_cache_app.rs"]
mod screen_cache_app;
#[path = "search_popup_app.rs"]
mod search_popup_app;
#[path = "system_media_app.rs"]
mod system_media_app;
#[path = "track_reorder.rs"]
mod track_reorder;
#[path = "track_sort.rs"]
mod track_sort;
#[path = "track_view_cache.rs"]
mod track_view_cache;
#[path = "tray_app.rs"]
mod tray_app;
#[cfg(test)]
#[path = "unavailable_library_tests.rs"]
mod unavailable_library_tests;
#[path = "unavailable_playback.rs"]
mod unavailable_playback;
#[cfg(any(windows, target_os = "macos", test))]
#[path = "update_app.rs"]
mod update_app;

use crate::{
    audio_cache::{AudioCache, CacheKey, CacheStats},
    avatar_cache::AvatarCache,
    cover_art::{self, CoverCache},
    detail_ui, home_ui,
    i18n::Language,
    icons::{self, Icon},
    keybinds, library_cache,
    model::{AlbumRef, ArtistRef, AudioPage, Profile, Track, demo_tracks},
    music_session_store, password_auth,
    play_order::{PlaybackOrder, RepeatMode},
    playback::{PlaybackError, PlaybackState, Player},
    playback_resume, playlist_create_ui, playlist_ui, preferences, qr_auth, recent_cache,
    release_info,
    repaint_target::RepaintTarget,
    scrolling::Scrolling,
    search_swipe, search_ui, seek_bar,
    settings_search::{self, Query as SettingsQuery, Setting},
    theme, titlebar, track_menu,
    web_audio::{WebAudioClient, WebAudioError},
};

const PLAYER_PADDING_Y: i8 = 8;
/// Default outer widths of the left navigation and the right lyrics/queue panel.
pub(crate) const DEFAULT_PANEL_WIDTHS: [f32; 2] = [252.0, 340.0];
/// Allowed outer widths; the central page always keeps `MIN_CONTENT_WIDTH`.
/// The minimum keeps the Russian "Библиотека" heading clear of its buttons.
pub(crate) const LEFT_PANEL_WIDTHS: (f32, f32) = (238.0, 420.0);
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
    #[cfg(not(test))]
    {
        music_session_store::update_profile(profile).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (profile, music_session_store::update_profile);
        true
    }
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
    #[cfg(not(test))]
    {
        preferences::save_compact_seek_bar(compact).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (compact, preferences::save_compact_seek_bar);
        true
    }
}

fn save_volume_value(volume: f32) -> bool {
    #[cfg(not(test))]
    {
        preferences::save_volume(volume).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (volume, preferences::save_volume);
        true
    }
}

fn save_titlebar_choice(system: bool) -> bool {
    #[cfg(not(test))]
    {
        preferences::save_system_titlebar(system).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (system, preferences::save_system_titlebar);
        true
    }
}

fn save_click_behavior(double_click: bool) -> bool {
    #[cfg(not(test))]
    {
        preferences::save_double_click_to_play(double_click).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (double_click, preferences::save_double_click_to_play);
        true
    }
}

fn save_tray_preference(enabled: bool) -> bool {
    #[cfg(not(test))]
    {
        preferences::save_minimize_to_tray(enabled).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (enabled, preferences::save_minimize_to_tray);
        true
    }
}

fn save_logging_preference(enabled: bool) -> bool {
    #[cfg(not(test))]
    {
        preferences::save_logging_enabled(enabled).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (enabled, preferences::save_logging_enabled);
        true
    }
}

fn configure_logging(enabled: bool) -> bool {
    #[cfg(not(test))]
    {
        crate::diagnostics::set_enabled(enabled).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (enabled, crate::diagnostics::set_enabled);
        true
    }
}

fn save_discord_preference(enabled: bool) -> bool {
    #[cfg(not(test))]
    {
        preferences::save_discord_rpc_enabled(enabled).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (enabled, preferences::save_discord_rpc_enabled);
        true
    }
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
    #[cfg(not(test))]
    {
        library_cache::save(owner, tracks).is_ok()
    }
    #[cfg(test)]
    {
        // UI tests use synthetic accounts; filesystem behavior is covered by
        // library_cache's isolated temporary-directory tests.
        let _ = (owner, tracks, library_cache::save);
        true
    }
}

fn read_recent_snapshot(owner: i64) -> Vec<Track> {
    #[cfg(not(test))]
    {
        recent_cache::load(owner).unwrap_or_default()
    }
    #[cfg(test)]
    {
        let _ = (owner, recent_cache::load);
        Vec::new()
    }
}

fn write_recent_snapshot(owner: i64, tracks: &[Track]) -> bool {
    #[cfg(not(test))]
    {
        recent_cache::save(owner, tracks).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (owner, tracks, recent_cache::save);
        true
    }
}

fn read_playback_resume(owner: i64) -> Option<playback_resume::Snapshot> {
    #[cfg(not(test))]
    {
        playback_resume::load(owner).ok().flatten()
    }
    #[cfg(test)]
    {
        let _ = (owner, playback_resume::load);
        None
    }
}

fn write_playback_resume(owner: i64, snapshot: &playback_resume::Snapshot) -> bool {
    #[cfg(not(test))]
    {
        playback_resume::save(owner, snapshot).is_ok()
    }
    #[cfg(test)]
    {
        let _ = (owner, snapshot, playback_resume::save);
        true
    }
}

struct Session {
    profile: Profile,
    cache_warning: bool,
    music: Option<WebAudioClient>,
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
    history: Option<u64>,
    history_path: Option<std::path::PathBuf>,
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

/// Where a track list page's collapsing top is drawn (`collapsed_header`).
#[derive(Clone, Copy)]
struct CollapsedHeader {
    /// Where the list starts.
    top: f32,
    /// The list's scroll this frame.
    offset: f32,
    /// Where the list's view ends.
    bottom: f32,
    height_id: egui::Id,
    pagination_id: egui::Id,
    show_date: track_sort::Extra,
    index_width: f32,
}

#[derive(Clone, Default, PartialEq, Eq)]
enum MusicPage {
    Home,
    Search(String),
    #[default]
    Library,
    Recent,
    Collection(String),
    Artist(ArtistRef),
    Album(AlbumRef),
    Playlist(AlbumRef),
    Owner(crate::web_audio::PlaylistCreator),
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
    /// iOS: the account's playlists, albums and artists (the left panel's
    /// list elsewhere), opened from My music.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    Collections,
}

impl MusicPage {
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
    Artist(crate::web_audio::ArtistPage),
    Album(crate::web_audio::AlbumPage),
    Playlist(crate::web_audio::AlbumPage),
    Owner(crate::web_audio::OwnerPage),
}

impl DetailPage {
    fn tracks(&self) -> &[Track] {
        match self {
            Self::Artist(page) => &page.tracks,
            Self::Album(page) | Self::Playlist(page) => &page.tracks,
            Self::Owner(page) => &page.tracks,
        }
    }
}

type LibraryTailReceiver = Receiver<Result<(usize, Vec<Track>), WebAudioError>>;

struct DetailRequest {
    owner: i64,
    key: String,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<DetailPage, WebAudioError>>,
}

struct ArtistPopularRequest {
    owner: i64,
    key: String,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<(Vec<Track>, bool), WebAudioError>>,
}

impl Drop for ArtistPopularRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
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
    receiver: Receiver<Result<Vec<Track>, WebAudioError>>,
}

struct SearchRequest<T> {
    owner: i64,
    query: String,
    offset: usize,
    generation: u64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<T, WebAudioError>>,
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
    popular_error: Option<WebAudioError>,
    popular_request: Option<SearchRequest<Vec<String>>>,
    /// The account's recent searches, newest first, and whose they are.
    history: Vec<String>,
    history_owner: Option<i64>,
    history_load: Option<(i64, mpsc::Receiver<Vec<String>>)>,
    hints: Vec<String>,
    hints_for: String,
    hints_error: Option<WebAudioError>,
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
    popup_rect: Option<egui::Rect>,
    generation: u64,
    results: Option<Arc<crate::web_audio::SearchResults>>,
    results_query: String,
    results_error: Option<WebAudioError>,
    failed_offset: usize,
    category: SearchCategory,
    swipe: search_swipe::Swipe,
    results_request: Option<SearchRequest<crate::web_audio::SearchResults>>,
    /// The next page of the artist, album or playlist tab, and the tab whose
    /// last page failed (it waits for "Retry" instead of asking again).
    more_request:
        Option<SearchRequest<(crate::web_audio::SearchKind, crate::web_audio::SearchMore)>>,
    more_failed: Option<crate::web_audio::SearchKind>,
    more_kind: Option<crate::web_audio::SearchKind>,
    /// The tracks and artists of the search on its way, which arrive before
    /// its albums and playlists: the popup shows them at once.
    preview: Option<(String, Arc<crate::web_audio::SearchResults>)>,
    preview_receiver: Option<mpsc::Receiver<crate::web_audio::SearchResults>>,
    /// The last complete first page and when it came: Enter on the same
    /// query soon after shows it without asking VK again.
    fetched: Option<(String, Instant)>,
    cache: HashMap<String, Arc<crate::web_audio::SearchResults>>,
}

/// How long a search's first page counts as fresh for Enter.
const SEARCH_FRESH: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SearchCategory {
    #[default]
    All,
    Tracks,
    Artists,
    Albums,
    Playlists,
}

impl SearchCategory {
    /// The tab VK continues with "Show all", if this is one.
    fn kind(self) -> Option<crate::web_audio::SearchKind> {
        match self {
            Self::Artists => Some(crate::web_audio::SearchKind::Artists),
            Self::Albums => Some(crate::web_audio::SearchKind::Albums),
            Self::Playlists => Some(crate::web_audio::SearchKind::Playlists),
            Self::All | Self::Tracks => None,
        }
    }
}

impl SearchState {
    fn edit(&mut self) {
        self.swipe.clear();
        self.generation = self.generation.wrapping_add(1);
        self.hints_request = None;
        self.results_request = None;
        self.more_request = None;
        self.more_failed = None;
        self.preview_receiver = None;
        if !self.hints.is_empty() {
            self.stale_hints = std::mem::take(&mut self.hints);
        }
        self.hints_for.clear();
        self.hints_error = None;
        self.hints_due = None;
        self.selected_hint = None;
        self.results_error = None;
        self.failed_offset = 0;
    }

    fn cancel_requests(&mut self) {
        self.swipe.clear();
        self.generation = self.generation.wrapping_add(1);
        self.popular_request = None;
        self.hints_request = None;
        self.results_request = None;
        self.more_request = None;
        self.more_failed = None;
        self.preview_receiver = None;
        self.hints_due = None;
        if self.popular.is_empty() && self.popular_error.is_none() {
            self.popular_requested = false;
        }
        self.hints_for.clear();
    }
}

fn search_reply<T>(
    request: &mut Option<SearchRequest<T>>,
) -> Option<(SearchRequest<T>, Result<T, WebAudioError>)> {
    let pending = request.as_ref()?;
    let result = match pending.receiver.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
    };
    Some((request.take()?, result))
}

impl Drop for MetadataRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl Drop for DetailRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

/// The page a VK Music link opens: a track opens its album or single.
fn link_page(target: crate::link_router::Target) -> MusicPage {
    match target {
        crate::link_router::Target::Track(track) => MusicPage::TrackAlbum(track.key, String::new()),
        crate::link_router::Target::Album(album) => MusicPage::Album(album),
        crate::link_router::Target::Playlist(playlist) => MusicPage::Playlist(playlist),
        crate::link_router::Target::Artist(artist) => MusicPage::Artist(artist),
    }
}

struct LinkTrackRequest {
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<Track, WebAudioError>>,
}

type LinkHandlerReply = (
    Option<Result<(), crate::link_router::RouterError>>,
    crate::link_router::Status,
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
    TrackAlbum((i64, i64), String),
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
    /// Where an undone removal returns in the visible library.
    restore_index: Option<usize>,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<LibraryChange, WebAudioError>>,
}

struct DislikeRequest {
    owner: i64,
    key: (i64, i64),
    dislike: bool,
    receiver: Receiver<Result<(), WebAudioError>>,
}

struct PlaylistAddRequest {
    owner: i64,
    source: Track,
    target: AlbumRef,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<(i64, i64), WebAudioError>>,
}

struct PlaylistCreateForm {
    name: String,
    focus_name: bool,
    error: Option<WebAudioError>,
}

struct PlaylistCreateRequest {
    owner: i64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<crate::web_audio::UserPlaylist, WebAudioError>>,
}

impl Drop for PlaylistCreateRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl Drop for PlaylistAddRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl Drop for LikeRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

enum HomeReply {
    Catalog(Vec<crate::web_audio::HomeCollection>),
    Tracks(String, Vec<Track>),
}

struct HomeRequest {
    owner: i64,
    collection: Option<String>,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<HomeReply, WebAudioError>>,
}

/// VK's catalog Home blocks load beside the legacy Home, so neither waits
/// for the other.
struct CatalogRequest {
    owner: i64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<crate::web_audio::HomeCatalog, WebAudioError>>,
}

impl Drop for CatalogRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

struct PlaylistRequest {
    owner: i64,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<Vec<crate::web_audio::UserPlaylist>, WebAudioError>>,
}

impl Drop for PlaylistRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl Drop for HomeRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

#[derive(Clone, PartialEq, Eq)]
struct NavigationLocation {
    page: MusicPage,
    settings: bool,
    section: SettingsSection,
    filter: String,
}

struct MixRequest {
    owner: i64,
    start: bool,
    seed: Option<MixSeed>,
    canceled: Arc<AtomicBool>,
    receiver: Receiver<Result<crate::web_audio::MixPage, WebAudioError>>,
}

impl Drop for MixRequest {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

type MixSettingsReceiver = Receiver<Result<crate::web_audio::MixSettings, WebAudioError>>;

/// The "Configure VK Mix" dialog: VK's options load in the background.
#[derive(Default)]
struct MixSettingsDialog {
    open: bool,
    request: Option<(Arc<AtomicBool>, MixSettingsReceiver)>,
    settings: Option<crate::web_audio::MixSettings>,
    selection: Vec<(String, String)>,
    error: Option<WebAudioError>,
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
    Music(WebAudioError),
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
    url: Option<String>,
    cache_key: CacheKey,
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

/// How long before its crossfade the next track starts loading.
const CROSSFADE_PRELOAD_SECONDS: f64 = 10.0;

/// The next track, found and opened paused ahead of its crossfade.
struct CrossfadePreload {
    /// The track that was playing when it was asked for.
    from: (i64, i64),
    key: (i64, i64),
    cancel: Arc<AtomicBool>,
    receiver: Option<ResolveReceiver>,
    /// Found, and handed to the player to open paused.
    resolved: Option<ResolvedTrack>,
}

struct QrConnected {
    profile: Profile,
    tokens: crate::vk_tokens::TokenSession,
    music: WebAudioClient,
    page: AudioPage,
    cached: Vec<Track>,
    recent: Vec<Track>,
    resume: Option<playback_resume::Snapshot>,
}

fn finish_token_connection(signed_in: qr_auth::SignedInTokens) -> Result<QrConnected, UiError> {
    // The UI thread saves the session with this key, from memory: the keyring
    // is D-Bus and may ask to be unlocked.
    music_session_store::prepare_key();
    let music = WebAudioClient::new_token(signed_in.tokens.clone()).map_err(UiError::Music)?;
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

fn time_label(seconds: f64) -> String {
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

/// Inter's capital height in ems.
const INTER_CAP_HEIGHT: f32 = 0.727;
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
        let template = time_label(f64::from(duration))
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
            + 1.0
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

fn paint_time(ui: &egui::Ui, rect: egui::Rect, text: String, align: egui::Align2, id: &str) {
    let anchor = if align == egui::Align2::RIGHT_CENTER {
        rect.right_center()
    } else {
        rect.left_center()
    };
    ui.painter().text(
        anchor,
        align,
        &text,
        egui::TextStyle::Small.resolve(ui.style()),
        theme::muted(),
    );
    ui.interact(rect, ui.id().with(id), Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), &text));
}

/// Pointer changes are only previews; keyboard and accessibility changes can
/// commit immediately. An unpaired release outside the control still finishes
/// a captured gesture, while losing focus/capture cancels it.
fn seek_commit(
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
            let stale = self.tracks.len() - self.fresh_prefix;
            self.tracks.truncate(self.fresh_prefix);
            crate::diagnostics::event("library", &format!("stale_rows_dropped count={stale}"));
        }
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
    recent: Vec<Track>,
    recent_save_pending: Option<Receiver<bool>>,
    recent_save_current: Option<(i64, Arc<Vec<Track>>)>,
    recent_save_queue: HashMap<i64, Arc<Vec<Track>>>,
    recent_latest: HashMap<i64, Arc<Vec<Track>>>,
    play_queue: Option<Vec<Track>>,
    play_order: PlaybackOrder,
    playback_modes_writer: crate::playback_modes::Writer,
    queued_tracks: HashMap<(i64, i64), Track>,
    queue_ui: queue_app::PanelState,
    lyrics: lyrics_app::State,
    queue_origin: Option<String>,
    home_collections: Vec<home_ui::Collection>,
    home_sources: Vec<crate::web_audio::HomeCollection>,
    home_catalog: crate::web_audio::HomeCatalog,
    catalog_request: Option<CatalogRequest>,
    catalog_mix: Option<(u64, crate::web_audio::CatalogMix)>,
    /// The user's VK Mix settings, sent with every VK Mix batch.
    mix_tuning: Option<crate::web_audio::MixTuning>,
    mix_settings: MixSettingsDialog,
    recommendations: recommendations_app::State,
    home_request: Option<HomeRequest>,
    home_requested: bool,
    home_error: Option<WebAudioError>,
    home_autoplay: Option<String>,
    playlist_items: Vec<playlist_ui::PlaylistItem>,
    editable_playlists: Vec<AlbumRef>,
    playlist_add_request: Option<PlaylistAddRequest>,
    playlist_create_form: Option<PlaylistCreateForm>,
    playlist_create_request: Option<PlaylistCreateRequest>,
    playlist_controls: playlist_actions::State,
    library_browser: library_app::State,
    audio_upload: audio_upload_app::State,
    track_menu_error: Option<WebAudioError>,
    track_menu_notice: Option<(String, Instant)>,
    /// Undo for the notice whose deadline it shares.
    library_undo: Option<LibraryUndo>,
    /// When the shown error notice hides, and which errors it shows: a
    /// new error starts its own time.
    error_closing: Option<Instant>,
    error_shown: Option<(Option<WebAudioError>, Option<WebAudioError>)>,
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
    playlist_error: Option<WebAudioError>,
    details: HashMap<String, Arc<DetailPage>>,
    detail_request: Option<DetailRequest>,
    detail_error: Option<WebAudioError>,
    metadata_request: Option<MetadataRequest>,
    metadata_attempted: HashSet<(i64, i64)>,
    /// The playing track whose metadata fullscreen lyrics fetched afresh:
    /// its copy in the queue may lack the large album cover another copy got.
    fullscreen_metadata: Option<(i64, i64)>,
    like_request: Option<LikeRequest>,
    dislike_request: Option<DislikeRequest>,
    /// Tracks marked "Не нравится" during this session.
    disliked: HashSet<(i64, i64)>,
    like_aliases: HashMap<(i64, i64), (i64, i64)>,
    removed_from_library: HashSet<(i64, i64)>,
    like_error: Option<WebAudioError>,
    library_refresh_due: bool,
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
    artist_popular_error: Option<WebAudioError>,
    /// `MusicPage::ArtistDiscography`: its releases' tracks and layout.
    discography: discography_app::State,
    /// What the diagnostic log last wrote about the interface.
    frame_log: app_diagnostics::FrameLog,
    mix_has_more: bool,
    mix_advance: bool,
    mix_error: Option<WebAudioError>,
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
    blocked_artists: crate::blocked_artists::Blocked,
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
    discord_rpc_save_failed: bool,
    /// The system link handler as last read; None until Settings load it.
    link_handler: Option<crate::link_router::Status>,
    link_handler_pending: Option<Receiver<LinkHandlerReply>>,
    link_handler_error: Option<crate::link_router::RouterError>,
    /// A VK Music link from the system, opened once music is connected.
    pending_link: Option<crate::link_router::Target>,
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
    equalizer: crate::equalizer::Settings,
    equalizer_ui: crate::equalizer_ui::State,
    equalizer_save_at: Option<Instant>,
    equalizer_save_failed: bool,
    compact_seek_bar: bool,
    seek_layout_save_failed: bool,
    system_titlebar: bool,
    titlebar_save_failed: bool,
    double_click_to_play: bool,
    click_behavior_save_failed: bool,
    search_on_enter: bool,
    search_on_enter_save_failed: bool,
    /// Recent searches are kept and shown above the popular ones.
    search_history: bool,
    /// VK's popular searches are shown on the empty search page.
    popular_searches: bool,
    search_lists_save_failed: bool,
    search_history_writer: crate::search_history::Writer,
    /// The buttons beside a track in the player and in track lists.
    track_buttons_player: crate::track_buttons::Set,
    track_buttons_lists: crate::track_buttons::Set,
    /// Tracks from a folder on this computer (`local_music_app`).
    local: local_music_app::LocalMusic,
    track_buttons_save_failed: bool,
    /// The folder for downloads; empty for the system's Downloads.
    download_dir: String,
    download_dir_save_failed: bool,
    download_dir_pick: Option<mpsc::Receiver<Option<std::path::PathBuf>>>,
    downloads: Vec<download_app::DownloadJob>,
    /// The "Add tracks" window of an own playlist, while open.
    add_tracks: Option<playlist_add_app::AddTracks>,
    middle_autoscroll: bool,
    middle_autoscroll_save_failed: bool,
    /// The "E" badge by explicit tracks' titles.
    explicit_badge: bool,
    explicit_badge_save_failed: bool,
    /// The playing track's measured bitrate after its title in the player.
    show_bitrate: bool,
    show_bitrate_save_failed: bool,
    /// Covers from Deezer for tracks VK has none for (`cover_lookup`).
    deezer_covers: bool,
    deezer_covers_save_failed: bool,
    cover_lookup: crate::cover_lookup::Lookup,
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
    /// Fullscreen lyrics without the player bar below them.
    hide_player_in_fullscreen: bool,
    hide_player_in_fullscreen_save_failed: bool,
    theme: theme::Theme,
    accent: Color32,
    accent_save_at: Option<Instant>,
    theme_save_failed: bool,
    /// «Создать тему» or «Изменить тему» is open: the window is drawn in its
    /// draft until it is saved or cancelled.
    theme_editor: Option<crate::theme_editor::Editor>,
    /// The last theme file written in the background could not be.
    theme_file_failed: Arc<AtomicBool>,
    /// «Удалить тему?» is asked for this theme of the user's.
    theme_delete: Option<theme::Theme>,
    /// «Выйти без сохранения?» is asked before leaving an edited theme.
    theme_leave: bool,
    /// The themes folder being read again for «Оформление».
    theme_reload: Option<std::sync::mpsc::Receiver<Vec<crate::themes::Definition>>>,
    /// Kept for as long as the app runs: it reports changes to theme files.
    #[allow(dead_code)]
    theme_watcher: Option<notify::RecommendedWatcher>,
    /// A chosen theme spreading over the window in a circle; off in tests,
    /// which expect a picked theme at once.
    theme_reveal: crate::theme_reveal::Reveal,
    theme_reveal_enabled: bool,
    /// The cover flying between the player and fullscreen lyrics.
    cover_flight: crate::cover_flight::Flight,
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
    saved_theme: Option<crate::themes::Definition>,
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
    volume_keys: crate::volume_keys::VolumeKeys,
    /// The seek bar's width in physical pixels when last drawn.
    seek_pixels: f32,
    autoscroll: crate::autoscroll::Autoscroll,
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
    /// My music read from its end for a reversed list: tracks in VK's order
    /// starting at `library_tail_start`.
    library_tail: Vec<Track>,
    library_tail_start: Option<usize>,
    library_tail_request: Option<(i64, LibraryTailReceiver)>,
    /// Added to a row's index for its "#": the list's first real position.
    row_number_offset: usize,
    /// The longest number the open list's rows show, when the rows are not
    /// the view's own tracks (a release in a discography).
    row_number_count: usize,
    broadcast: bool,
    broadcast_save_failed: bool,
    /// The status last sent and when: a track that starts again (a retry,
    /// a reload after an error, a replay) is not sent again soon after.
    broadcast_sent: Option<(Option<(i64, i64)>, Instant)>,
    /// Debounced status update waiting for rapid track skipping to settle.
    broadcast_pending: Option<(Option<(i64, i64)>, Instant)>,
    window_reopen: bool,
    /// Outer widths of the navigation and the lyrics/queue panels, as the
    /// user last dragged them. Saved with the window geometry.
    panel_widths: [f32; 2],
    ui_context: egui::Context,
    repaint_target: RepaintTarget,
    instance_activation: Option<crate::single_instance::Activation>,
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
            settings: self.settings_open,
            section: self.settings_section,
            filter: self.filter.clone(),
        }
    }

    fn apply_location(
        &mut self,
        ctx: &egui::Context,
        location: NavigationLocation,
        restore_pending: bool,
    ) {
        let opening_settings = location.settings && !self.settings_open;
        // An artist page and its discography share one load: going between
        // them keeps the discography still loading behind the latest releases.
        if self.page.data_key() != location.page.data_key() {
            self.detail_request = None;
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
        self.page = location.page;
        self.settings_open = location.settings;
        self.settings_section = location.section;
        self.filter = location.filter;
        if opening_settings {
            self.start_cache_job(ctx, CacheAction::Info);
            self.start_storage_job(ctx, StorageAction::Info);
            if crate::link_router::available() {
                self.start_link_handler_job(ctx, None);
            }
        }
        if restore_pending
            && !self.settings_open
            && let MusicPage::Collection(id) = self.page.clone()
        {
            let empty = self
                .home_collections
                .iter()
                .find(|collection| collection.id == id)
                .is_none_or(|collection| collection.tracks.is_empty());
            let loading_this = self
                .home_request
                .as_ref()
                .is_some_and(|request| request.collection.as_deref() == Some(id.as_str()));
            if empty && !loading_this {
                self.open_collection(ctx, id, false);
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
        if current == location {
            return;
        }
        self.back_history.push(current);
        if self.back_history.len() > 128 {
            self.back_history.remove(0);
        }
        self.forward_history.clear();
        self.apply_location(ctx, location, false);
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
        self.navigate(
            ctx,
            NavigationLocation {
                page,
                settings: false,
                section: self.settings_section,
                filter: String::new(),
            },
        );
    }

    fn go_back(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        if self.last_history_frame == Some(frame) {
            return;
        }
        if let Some(location) = self.back_history.pop() {
            self.last_history_frame = Some(frame);
            self.forward_history.push(self.location());
            // Leaving a release's page, its cover flies back into its card.
            crate::page_flight::back(ctx);
            self.apply_location(ctx, location, true);
        } else if self.settings_open {
            self.last_history_frame = Some(frame);
            self.forward_history.push(self.location());
            self.settings_open = false;
            self.scrolling.stop();
        }
    }

    fn go_forward(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        if self.last_history_frame == Some(frame) {
            return;
        }
        if let Some(location) = self.forward_history.pop() {
            self.last_history_frame = Some(frame);
            self.back_history.push(self.location());
            self.apply_location(ctx, location, true);
        }
    }

    pub fn open_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            self.navigate(
                ctx,
                NavigationLocation {
                    page: self.page.clone(),
                    settings: true,
                    section: self.settings_section,
                    filter: self.filter.clone(),
                },
            );
        }
    }

    #[cfg(test)]
    pub fn new(ctx: &egui::Context, demo: bool, language: Language) -> Self {
        Self::new_with_preferences(ctx, demo, language, &preferences::load_snapshot())
    }

    pub fn new_with_preferences(
        ctx: &egui::Context,
        demo: bool,
        language: Language,
        prefs: &preferences::Snapshot,
    ) -> Self {
        // Before the first frame, so the window never shows another theme.
        // Tests keep the default theme: it is one global for all of them.
        let (appearance, accent) = if cfg!(test) {
            (theme::Theme::default(), crate::palette::THEME_ACCENT)
        } else {
            (prefs.theme(), prefs.accent())
        };
        crate::palette::set_active(appearance);
        crate::palette::set_accent(accent);
        theme::install(ctx);
        // The animations as chosen; tests keep the defaults.
        if !cfg!(test) {
            crate::animations::apply(prefs.animations());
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
            crate::themes::watch(move || {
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
        let search_lists = if cfg!(test) {
            (true, true)
        } else {
            prefs.search_lists()
        };
        let (track_buttons, download_dir) = if cfg!(test) {
            (
                (
                    crate::track_buttons::Set::PLAYER,
                    crate::track_buttons::Set::LISTS,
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
            .unwrap_or_else(Player::new);
        if let Some(volume) = prefs.volume() {
            player.set_volume(volume);
        }
        #[cfg(not(test))]
        let equalizer = preferences::load_equalizer();
        // UI tests never read the user's equalizer.
        #[cfg(test)]
        let equalizer = {
            let _ = preferences::load_equalizer;
            crate::equalizer::Settings::default()
        };
        player.set_equalizer(equalizer.enabled, &equalizer.gains);
        // UI tests never read the user's preferences for it.
        let loudness_normalization = !cfg!(test) && prefs.loudness_normalization();
        player.set_normalization(loudness_normalization);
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
            page: MusicPage::default(),
            scrolling: Scrolling::default(),
            back_history: Vec::new(),
            forward_history: Vec::new(),
            last_history_frame: None,
            recent: Vec::new(),
            recent_save_pending: None,
            recent_save_current: None,
            recent_save_queue: HashMap::new(),
            recent_latest: HashMap::new(),
            play_queue: None,
            play_order: PlaybackOrder::with_modes(shuffle, repeat),
            playback_modes_writer: crate::playback_modes::Writer::default(),
            queued_tracks: HashMap::new(),
            queue_ui: queue_app::PanelState::default(),
            lyrics: lyrics_app::State::default(),
            queue_origin: None,
            home_collections: Vec::new(),
            home_sources: Vec::new(),
            home_catalog: Default::default(),
            catalog_request: None,
            catalog_mix: None,
            mix_tuning: None,
            mix_settings: MixSettingsDialog::default(),
            recommendations: recommendations_app::State::default(),
            home_request: None,
            home_requested: false,
            home_error: None,
            home_autoplay: None,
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
            detail_error: None,
            metadata_request: None,
            metadata_attempted: HashSet::new(),
            fullscreen_metadata: None,
            like_request: None,
            dislike_request: None,
            disliked: HashSet::new(),
            like_aliases: HashMap::new(),
            removed_from_library: HashSet::new(),
            like_error: None,
            library_refresh_due: false,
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
                crate::blocked_artists::Blocked::default()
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
            equalizer_ui: crate::equalizer_ui::State::default(),
            equalizer_save_at: None,
            equalizer_save_failed: false,
            compact_seek_bar: prefs.compact_seek_bar(),
            seek_layout_save_failed: false,
            system_titlebar: prefs.system_titlebar(),
            titlebar_save_failed: false,
            double_click_to_play: prefs.double_click_to_play(),
            click_behavior_save_failed: false,
            search_on_enter: prefs.search_on_enter(),
            search_history: search_lists.0,
            popular_searches: search_lists.1,
            search_lists_save_failed: false,
            search_history_writer: Default::default(),
            track_buttons_player: track_buttons.0,
            track_buttons_lists: track_buttons.1,
            local: local_music_app::LocalMusic::load_from(prefs),
            track_buttons_save_failed: false,
            download_dir,
            download_dir_save_failed: false,
            download_dir_pick: None,
            downloads: Vec::new(),
            add_tracks: None,
            search_on_enter_save_failed: false,
            middle_autoscroll: prefs.middle_autoscroll(),
            middle_autoscroll_save_failed: false,
            explicit_badge: prefs.explicit_badge(),
            explicit_badge_save_failed: false,
            show_bitrate: !cfg!(test) && prefs.show_bitrate(),
            show_bitrate_save_failed: false,
            deezer_covers: prefs.deezer_covers(),
            deezer_covers_save_failed: false,
            cover_lookup: crate::cover_lookup::Lookup::new(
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
            hide_player_in_fullscreen: !cfg!(test) && prefs.hide_player_in_fullscreen(),
            hide_player_in_fullscreen_save_failed: false,
            theme: appearance,
            accent,
            accent_save_at: None,
            theme_save_failed: false,
            theme_editor: None,
            theme_file_failed: Arc::default(),
            theme_delete: None,
            theme_leave: false,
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
            volume_keys: crate::volume_keys::VolumeKeys::default(),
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
            library_tail: Vec::new(),
            library_tail_start: None,
            library_tail_request: None,
            row_number_offset: 0,
            row_number_count: 0,
            broadcast: prefs.broadcast(),
            broadcast_save_failed: false,
            broadcast_sent: None,
            broadcast_pending: None,
            window_reopen: false,
            panel_widths: DEFAULT_PANEL_WIDTHS,
            ui_context: ctx.clone(),
            repaint_target: RepaintTarget::new(ctx),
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

    pub(crate) fn background_context(&self) -> egui::Context {
        self.ui_context.clone()
    }

    pub(crate) fn attach_instance(&mut self, activation: crate::single_instance::Activation) {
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
                .is_some_and(crate::single_instance::Activation::take_pending)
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
            theme::install(ctx);
            self.set_zoom(ctx, self.ui_scale_applied);
            crate::app_icon::rebind(&self.ui_context);
            crate::app_icon::rebind(ctx);
            self.covers.rebind_context(ctx);
            self.avatars.rebind_context(ctx);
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
        self.last_history_frame = None;
        self.search.swipe.clear();
        self.scrolling.stop();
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
            egui::Popup::open_id(ctx, egui::Id::new(crate::appearance_ui::PICKER));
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
            self.audio_error = Some(UiError::Music(WebAudioError::Temporary));
            crate::web_audio::hold_vk_for(Some(Duration::from_secs(4 * 60 + 52)));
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

    fn reset(&mut self) {
        if let Some(request) = self.link_track.take() {
            request.canceled.store(true, Ordering::Release);
        }
        self.pending_link = None;
        self.screen_cache = None;
        self.screen_cache_owner = None;
        self.playlist_dates.clear();
        self.library_tail.clear();
        self.library_tail_start = None;
        self.library_tail_request = None;
        self.audio_upload = audio_upload_app::State::default();
        self.cancel_qr();
        self.cancel_password_login();
        self.stop_playback();
        self.play_order =
            PlaybackOrder::with_modes(self.play_order.shuffle(), self.play_order.repeat());
        self.restoring = false;
        // VK Mix settings and dislikes belong to the account that chose them.
        self.mix_tuning = None;
        self.dislike_request = None;
        self.disliked.clear();
        self.broadcast_sent = None;
        self.broadcast_pending = None;
        self.mix_settings.close();
        self.recommendations.close();
        self.pending = None; // Discard any late response from the previous session.
        self.session = None;
        self.avatar_refresh_ready = false;
        self.avatar_refresh_url = None;
        self.library = Library::default();
        self.track_view_cache = track_view_cache::TrackViewCache::default();
        self.recent.clear();
        self.scrolling.stop();
        self.back_history.clear();
        self.forward_history.clear();
        self.leave_mix();
        self.home_request = None;
        self.home_requested = false;
        self.home_collections.clear();
        self.home_sources.clear();
        self.home_catalog = Default::default();
        self.artist_popular.clear();
        self.artist_popular_request = None;
        self.artist_popular_error = None;
        self.catalog_request = None;
        self.catalog_mix = None;
        self.playlist_items.clear();
        self.editable_playlists.clear();
        self.playlist_add_request = None;
        self.playlist_create_form = None;
        self.playlist_create_request = None;
        self.playlist_controls = playlist_actions::State::default();
        self.library_browser = library_app::State::default();
        self.track_menu_error = None;
        self.track_menu_notice = None;
        self.library_undo = None;
        self.error_closing = None;
        self.error_shown = None;
        self.playlist_removal.reset();
        self.reorder_request = None;
        self.album_titles.reset();
        self.playlist_request = None;
        self.playlists_requested = false;
        self.playlist_error = None;
        self.details.clear();
        self.detail_request = None;
        self.detail_error = None;
        self.metadata_request = None;
        self.metadata_attempted.clear();
        self.like_request = None;
        self.like_aliases.clear();
        self.removed_from_library.clear();
        self.like_error = None;
        self.library_refresh_due = false;
        self.search = SearchState::default();
        self.home_error = None;
        self.home_autoplay = None;
        if matches!(self.page, MusicPage::Search(_)) {
            self.page = MusicPage::Search(String::new());
        } else if !matches!(self.page, MusicPage::Home | MusicPage::Library) {
            self.page = MusicPage::Home;
        }
        self.filter.clear();
        self.selected = None;
        self.auth_error = None;
        self.audio_error = None;
        self.demo = false;
    }

    fn cancel_qr(&mut self) {
        if let Some(control) = self.qr_control.take() {
            control.cancel();
        }
        self.qr_pending = None;
        self.qr_events = None;
        self.qr_texture = None;
        if let Some(mut url) = self.qr_url.take() {
            url.zeroize();
        }
        self.qr_expires = None;
        self.qr_open = false;
        self.qr_code_input.zeroize();
    }

    pub fn connect_qr(&mut self, ctx: &egui::Context) {
        self.cancel_qr();
        self.cancel_password_login();
        self.restoring = false;
        self.pending = None;
        self.qr_open = true;
        self.qr_error = None;
        self.qr_stage = qr_auth::Stage::Creating;
        let control = qr_auth::Control::default();
        self.qr_control = Some(control.clone());
        let (events_sender, events) = mpsc::sync_channel(8);
        let (sender, pending) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-qr-login".into())
            .spawn(move || {
                let result = (|| {
                    let signed_in =
                        qr_auth::start_token(control, events_sender).map_err(UiError::Qr)?;
                    finish_token_connection(signed_in)
                })();
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.qr_events = Some(events);
                self.qr_pending = Some(pending);
            }
            Err(_) => self.qr_error = Some(UiError::WorkerStart),
        }
    }

    pub fn open_password_login(&mut self) {
        self.cancel_qr();
        self.cancel_password_login();
        self.restoring = false;
        self.pending = None;
        self.password_login.open = true;
    }

    fn cancel_password_login(&mut self) {
        self.password_login.cancel();
    }

    fn submit_password_login(&mut self, ctx: &egui::Context) {
        if self.password_login.pending.is_some() {
            return;
        }
        let login = zeroize::Zeroizing::new(self.password_login.login.trim().to_owned());
        let password = zeroize::Zeroizing::new(self.password_login.password.clone());
        if login.is_empty() || password.is_empty() {
            self.password_login.error = Some(UiError::Password(
                password_auth::Error::IncorrectCredentials,
            ));
            return;
        }
        if let Some(control) = self.password_login.control.take() {
            control.cancel();
        }
        self.password_login.error = None;
        self.password_login.sms_notice = None;
        self.password_login.code.zeroize();
        self.password_login.code_method = None;
        self.password_login.code_mask = None;
        self.password_login.can_request_sms = false;
        self.password_login.stage = Some(password_auth::Stage::SigningIn);

        let control = password_auth::Control::default();
        self.password_login.control = Some(control.clone());
        let (events_sender, events) = mpsc::sync_channel(8);
        let (sender, pending) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        let credentials = password_auth::Credentials { login, password };
        match thread::Builder::new()
            .name("vk-password-login".into())
            .spawn(move || {
                let result = (|| {
                    let signed_in = password_auth::start_token(credentials, control, events_sender)
                        .map_err(UiError::Password)?;
                    finish_token_connection(signed_in)
                })();
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.password_login.events = Some(events);
                self.password_login.pending = Some(pending);
            }
            Err(_) => {
                self.password_login.stage = None;
                self.password_login.error = Some(UiError::WorkerStart);
            }
        }
    }

    fn apply_connected_session(
        &mut self,
        ctx: &egui::Context,
        signed_in: QrConnected,
    ) -> Result<(), UiError> {
        if music_session_store::save_token_profile(&signed_in.profile, &signed_in.tokens).is_err() {
            return Err(UiError::MusicStorage);
        }
        self.reset();
        self.session = Some(Session {
            profile: signed_in.profile,
            cache_warning: false,
            music: Some(signed_in.music),
        });
        self.avatar_refresh_ready = true;
        self.avatar_refresh_url = self
            .session
            .as_ref()
            .and_then(|session| session.profile.avatar_url.clone());
        self.recent =
            self.restored_recent(self.session.as_ref().unwrap().profile.id, signed_in.recent);
        self.library =
            self.restored_library(self.session.as_ref().unwrap().profile.id, signed_in.cached);
        self.library.refresh(signed_in.page);
        self.restore_playback_resume(self.session.as_ref().unwrap().profile.id, signed_in.resume);
        self.save_library(ctx);
        Ok(())
    }

    fn poll_password_login(&mut self, ctx: &egui::Context) {
        if let Some(events) = &self.password_login.events {
            while let Ok(event) = events.try_recv() {
                match event {
                    password_auth::Event::Status(stage) => {
                        self.password_login.stage = Some(stage);
                    }
                    password_auth::Event::NeedCode {
                        method,
                        mask,
                        can_request_sms,
                    } => {
                        self.password_login.code_method = Some(method);
                        self.password_login.code_mask = mask;
                        self.password_login.can_request_sms = can_request_sms;
                        self.password_login.error = None;
                        self.password_login.sms_notice = None;
                    }
                    password_auth::Event::CodeResult(result) => {
                        self.password_login.error = result.err().map(UiError::Password);
                    }
                    password_auth::Event::SmsResult(result) => match result {
                        Ok(()) => {
                            self.password_login.error = None;
                            self.password_login.sms_notice = Some(true);
                        }
                        Err(error) => {
                            self.password_login.sms_notice = None;
                            self.password_login.error = Some(UiError::Password(error));
                        }
                    },
                }
            }
        }
        if let Some(receiver) = &self.password_login.pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(UiError::Interrupted)),
            };
            if let Some(result) = result {
                self.password_login.pending = None;
                self.password_login.control = None;
                self.password_login.events = None;
                self.password_login.stage = None;
                self.password_login.code.zeroize();
                match result {
                    Ok(signed_in) => {
                        if let Err(error) = self.apply_connected_session(ctx, signed_in) {
                            self.password_login.error = Some(error);
                        }
                    }
                    Err(error) => self.password_login.error = Some(error),
                }
            }
        }
    }

    fn poll_qr(&mut self, ctx: &egui::Context) {
        if let Some(events) = &self.qr_events {
            while let Ok(event) = events.try_recv() {
                match event {
                    qr_auth::Event::Ready { url, expires_in } => {
                        self.qr_texture = qr_image(ctx, &url);
                        self.qr_url = Some(url);
                        if self.qr_texture.is_none() {
                            self.qr_error = Some(UiError::QrImage);
                        }
                        self.qr_expires =
                            Some(Instant::now() + Duration::from_secs(expires_in.min(300)));
                    }
                    qr_auth::Event::Status(stage) => self.qr_stage = stage,
                    qr_auth::Event::CodeResult(result) => {
                        self.qr_error = result.err().map(UiError::QrCode);
                    }
                }
            }
        }
        if let Some(receiver) = &self.qr_pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(UiError::Interrupted)),
            };
            if let Some(result) = result {
                self.qr_pending = None;
                match result {
                    Ok(signed_in) => {
                        if let Err(error) = self.apply_connected_session(ctx, signed_in) {
                            self.qr_error = Some(error);
                        }
                    }
                    Err(error) => self.qr_error = Some(error),
                }
            }
        }
    }

    fn stop_playback(&mut self) {
        let ctx = self.ui_context.clone();
        self.set_lyrics_fullscreen(&ctx, false);
        self.lyrics.clear_track();
        self.lyrics.open = false;
        self.discord_rpc.clear();
        self.unavailable_playback.clear();
        self.playlist_controls.cancel_play();
        if let Some(cancel) = self.playback_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.playback_pending = None;
        self.pause_after_resolve = false;
        self.player.stop();
        self.playing = None;
        self.play_queue = None;
        self.play_order.clear_queued();
        self.queued_tracks.clear();
        self.queue_ui = queue_app::PanelState::default();
        self.play_order.reset_source(&[], None);
        self.queue_origin = None;
        self.playback_error = None;
        self.seek_position = None;
        self.resume_position = None;
        self.time_slots = None;
        self.finished_handled = false;
        self.advance_on_load = false;
    }

    fn restore_playback_resume(&mut self, owner: i64, saved: Option<playback_resume::Snapshot>) {
        let Some(saved) = saved else { return };
        let local = crate::local_music::is_local_key(saved.track.key());
        if self.demo
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != owner)
            || (!local && (saved.track.id <= 0 || saved.track.owner_id == 0))
            || !saved.position.is_finite()
            || saved.position < 0.0
        {
            return;
        }
        if local {
            // Known by its key alone: the scanned folder gives the track, now
            // or once the scan is done (`resume_local_file`).
            self.local.resume = Some(saved);
            self.resume_local_file();
            return;
        }
        self.resume_saved(saved);
    }

    /// Reopens with `saved`: its track paused at its place, and its queue.
    pub(super) fn resume_saved(&mut self, mut saved: playback_resume::Snapshot) {
        let right_panel = self.right_panel_state();
        self.stop_playback();
        self.restore_right_panel_state(right_panel);
        // Credentials and stream URLs are always resolved afresh after Play;
        // a local file's link is its path.
        if !crate::local_music::is_local_key(saved.track.key()) {
            saved.track.url = None;
        }
        if let Some(album) = &mut saved.track.album {
            album.access_key = None;
        }
        let position = bounded_track_position(saved.position, saved.track.duration);
        let key = saved.track.key();
        self.selected = Some(key);
        self.playing = Some(saved.track.clone());
        let queue = saved.queue.take().unwrap_or_default();
        let in_library = self.library.tracks.iter().any(|track| track.key() == key);
        if queue.tracks.iter().any(|track| track.key() == key) {
            // The source it played from, such as an artist's page.
            self.play_queue = Some(queue.tracks);
            self.queue_origin = Some(queue.origin);
        } else if queue.tracks.is_empty() && in_library {
            self.queue_origin = Some(if queue.origin.is_empty() {
                "library".into()
            } else {
                queue.origin
            });
        } else if !in_library {
            self.play_queue = Some(vec![saved.track]);
            self.queue_origin = Some("resume".into());
        }
        self.resume_position = Some(position);
        self.synchronize_order();
        for mut track in queue.added {
            track.url = None;
            if self.play_order.enqueue(track.key()) {
                self.queued_tracks.insert(track.key(), track);
            }
        }
        for mut track in queue.at_end {
            track.url = None;
            if self.play_order.append(track.key()) {
                self.queued_tracks.insert(track.key(), track);
            }
        }
    }

    /// Whether play/pause signs show Pause: playing or loading, or a track
    /// on its way — its link being found, a retry due, an advance waiting
    /// for tracks to load. Switching tracks passes through "stopped" while
    /// the next link is found; counting that as stopped flipped every sign
    /// to Play and straight back.
    fn shows_pause(&self) -> bool {
        matches!(
            self.playback_snapshot().state,
            PlaybackState::Playing | PlaybackState::Loading
        ) || (self.playback_pending.is_some() && !self.pause_after_resolve)
            || self.playback_retry.retry_due()
            || self.mix_advance
            || self.advance_on_load
    }

    fn playback_snapshot(&self) -> crate::playback::Snapshot {
        let mut snapshot = self.player.snapshot();
        if let Some(position) = self.resume_position.filter(|_| self.playing.is_some()) {
            snapshot.position = position;
            snapshot.buffered_until = position;
            snapshot.state = if self.playback_pending.is_some() && !self.pause_after_resolve {
                PlaybackState::Loading
            } else {
                PlaybackState::Paused
            };
        }
        snapshot
    }

    fn commit_playback_seek(&mut self, position: f64) {
        let Some(track) = &self.playing else { return };
        let position = bounded_track_position(position, track.duration);
        // Seeking into the seconds where the crossfade would already have
        // begun cancels it for this track: it plays to its end and the next
        // one starts as usual. Seeking back before them restores it.
        let starts_at = f64::from(track.duration) - f64::from(self.crossfade_seconds);
        self.crossfade_skipped = (self.crossfade && position >= starts_at).then(|| track.key());
        // A seek ends a crossfade under way outright: the next track, if it
        // is still loading, starts without one, and nothing stays preloaded.
        self.crossfade_until = None;
        self.drop_crossfade_preload();
        self.system_media.position_changed();
        if self.resume_position.is_some() {
            self.resume_position = Some(position);
        } else {
            self.player.seek(position);
        }
    }

    fn playback_resume_snapshot(&self) -> Option<(i64, playback_resume::Snapshot)> {
        if self.demo {
            return None;
        }
        let owner = self.session.as_ref()?.profile.id;
        let track = self.playing.clone()?;
        let local = crate::local_music::is_local_key(track.key());
        if owner <= 0 || (!local && (track.id <= 0 || track.owner_id == 0)) {
            return None;
        }
        let position = self
            .resume_position
            .unwrap_or_else(|| self.player.snapshot().position);
        if !position.is_finite() || position < 0.0 {
            return None;
        }
        Some((
            owner,
            playback_resume::Snapshot {
                position: bounded_track_position(position, track.duration),
                queue: Some(self.saved_queue(track.key())),
                track,
            },
        ))
    }

    /// The queue to reopen with: its source (My music is cached apart, so
    /// it saves no tracks) around the current track, and the added tracks.
    fn saved_queue(&self, current: (i64, i64)) -> playback_resume::Queue {
        let tracks = self.play_queue.as_deref().map_or_else(Vec::new, |tracks| {
            let at = tracks
                .iter()
                .position(|track| track.key() == current)
                .unwrap_or(0);
            // Keep some history before the current track and the rest ahead.
            let start = at
                .saturating_sub(playback_resume::MAX_QUEUE / 10)
                .min(tracks.len().saturating_sub(playback_resume::MAX_QUEUE));
            tracks
                .iter()
                .skip(start)
                .take(playback_resume::MAX_QUEUE)
                .cloned()
                .collect()
        });
        let added = self
            .play_order
            .queued()
            .iter()
            .filter_map(|entry| self.queued_tracks.get(&entry.key).cloned())
            .take(playback_resume::MAX_ADDED)
            .collect();
        let at_end = self
            .play_order
            .tail()
            .iter()
            .filter_map(|entry| self.queued_tracks.get(&entry.key).cloned())
            .take(playback_resume::MAX_ADDED)
            .collect();
        playback_resume::Queue {
            origin: self
                .queue_origin
                .clone()
                .unwrap_or_else(|| "library".into()),
            tracks,
            added,
            at_end,
        }
    }

    fn play_track(&mut self, ctx: &egui::Context, key: (i64, i64)) {
        self.play_track_at(ctx, key, 0.0);
    }

    fn play_track_at(&mut self, ctx: &egui::Context, key: (i64, i64), position: f64) {
        self.playback_retry.starting();
        self.playlist_controls.cancel_play();
        self.home_autoplay = None;
        self.mix_advance = false;
        if self.demo {
            return;
        }
        // A local file plays without VK.
        let account_id = match &self.session {
            Some(session) => session.profile.id,
            None if crate::local_music::is_local_key(key) => 0,
            None => return,
        };
        let Some(track) = self.known_track(key) else {
            return;
        };
        if track.unavailable == Some(true) {
            crate::diagnostics::event("playback", "play_request: explicit_provider_restriction");
            self.reject_unavailable_track(ctx, key, false);
            return;
        }
        // A blocked artist's track is skipped quietly, like an unavailable one.
        if self.blocked_artists.blocks(&track) {
            crate::diagnostics::event("playback", "play_request: blocked_artist; skipped");
            self.skipping_blocked = true;
            self.reject_unavailable_track(ctx, key, false);
            self.skipping_blocked = false;
            return;
        }
        crate::diagnostics::event("playback", "play_request: resolve_start");
        let keys = self.playback_keys();
        self.play_order.sync(&keys, Some(key));
        self.play_order.record_played(key);
        let cache_key = CacheKey {
            account_id,
            owner_id: key.0,
            track_id: key.1,
            duration: track.duration,
        };
        if let Some(cancel) = self.playback_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        // Resolved ahead for a crossfade into this very track: no new request.
        let preloaded = self.take_crossfade_preload(key);
        let cancel = preloaded.as_ref().map_or_else(
            || Arc::new(AtomicBool::new(false)),
            |(cancel, _)| cancel.clone(),
        );
        self.playback_cancel = Some(cancel.clone());
        // A crossfade keeps the ending track audible while this one loads.
        if !self.crossfading() {
            self.player.stop();
        }
        self.playback_pending = None;
        self.pause_after_resolve = false;
        self.playback_error = None;
        self.selected = Some(key);
        let mut track = track.clone();
        if let Some(known) = &self.playing {
            track.keep_known_metadata(known);
        }
        self.playing = Some(track.clone());
        self.seek_position = None;
        self.resume_position = Some(bounded_track_position(position, track.duration));
        self.time_slots = None;
        self.finished_handled = false;
        self.crossfade_skipped = None;
        self.advance_on_load = false;
        if let Some((_, receiver)) = preloaded {
            self.playback_pending = Some(receiver);
            ctx.request_repaint();
            return;
        }
        // One more try after a failure (`playback_retry`) takes the other
        // media server VK names for the track.
        let retry = self.playback_retry.retried;
        match self.spawn_resolve(ctx, track, cache_key, cancel, retry) {
            Some(receiver) => self.playback_pending = Some(receiver),
            None => self.playback_error = Some(UiError::WorkerStart),
        }
    }

    /// The track with `key` among those the app holds.
    fn known_track(&self, key: (i64, i64)) -> Option<Track> {
        self.play_queue
            .iter()
            .flat_map(|tracks| tracks.iter())
            .chain(self.library.tracks.iter())
            .chain(self.local.tracks.iter())
            .chain(self.recent.iter())
            .chain(self.queued_tracks.get(&key))
            .chain(self.playing.iter())
            .chain(
                self.home_collections
                    .iter()
                    .flat_map(|collection| collection.tracks.iter()),
            )
            .find(|track| track.key() == key)
            .cloned()
    }

    /// Finds `track`'s audio in the background: the complete cache, VK, or
    /// the track's own link.
    fn spawn_resolve(
        &mut self,
        ctx: &egui::Context,
        track: Track,
        cache_key: CacheKey,
        cancel: Arc<AtomicBool>,
        retry: bool,
    ) -> Option<ResolveReceiver> {
        let key = track.key();
        let music = self
            .session
            .as_ref()
            .and_then(|session| session.music.clone());
        let owner = self
            .session
            .as_ref()
            .map_or(0, |session| session.profile.id);
        let cache = self.audio_cache.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-resolve-audio".into())
            .spawn(move || {
                let result = (|| {
                    // A file on this computer plays as it is: no cache, no VK.
                    if crate::local_music::is_local(&track) {
                        crate::diagnostics::event("playback", "resolve: local_file");
                        return match track.url.clone() {
                            Some(url) => Ok(ResolvedTrack {
                                track,
                                url: Some(url),
                                cache_key,
                            }),
                            None => Err(UiError::NoStream),
                        };
                    }
                    let complete = cache.as_ref().is_some_and(|cache| {
                        cache
                            .complete_frames(&cache_key)
                            .ok()
                            .flatten()
                            .is_some_and(|frames| {
                                crate::playback::completed_duration_plausible(
                                    frames,
                                    cache_key.duration,
                                ) && cache.contains_range(&cache_key, 0, frames).unwrap_or(false)
                            })
                    });
                    if cancel.load(Ordering::Acquire) {
                        return Err(UiError::Interrupted);
                    }
                    // The original file kept whole plays from disk too.
                    let media = !complete
                        && cache.as_ref().is_some_and(|cache| {
                            cache.media_complete(&cache_key).ok().flatten().is_some()
                        });
                    let url = if complete {
                        crate::diagnostics::event("playback", "resolve: complete_pcm_cache");
                        None
                    } else if media {
                        crate::diagnostics::event("playback", "resolve: complete_media_cache");
                        None
                    } else if let Some(music) = music {
                        crate::diagnostics::event("playback", "resolve: vk_session");
                        let first = if retry {
                            music.resolve_retry(key, &cancel)
                        } else {
                            music.resolve_cached(key, &cancel)
                        };
                        let url = match first {
                            // VK may want the sign-in renewed first: the
                            // viewer page renews it as a browser would, and
                            // a session confirmed alive gets one more try.
                            Err(WebAudioError::Expired) => {
                                match music.confirm_expired(owner, WebAudioError::Expired) {
                                    WebAudioError::Temporary => {
                                        crate::diagnostics::event(
                                            "playback",
                                            "resolve: session_confirmed; retry",
                                        );
                                        music.resolve_cached(key, &cancel)
                                    }
                                    error => Err(error),
                                }
                            }
                            result => result,
                        };
                        Some(url.map_err(UiError::Music)?)
                    } else {
                        if !track.has_stream() {
                            return Err(UiError::NoStream);
                        }
                        Some(
                            track
                                .url
                                .clone()
                                .filter(|url| url.starts_with("https://"))
                                .ok_or(UiError::NoStream)?,
                        )
                    };
                    Ok(ResolvedTrack {
                        track,
                        url,
                        cache_key,
                    })
                })();
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                Some(receiver)
            }
            Err(_) => None,
        }
    }

    fn playback_keys(&self) -> Vec<(i64, i64)> {
        self.play_queue
            .as_deref()
            .unwrap_or(&self.library.tracks)
            .iter()
            .filter(|track| track.unavailable != Some(true))
            .map(Track::key)
            .collect()
    }

    fn synchronize_order(&mut self) {
        let current = self.playing.as_ref().map(Track::key).or(self.selected);
        let keys: Vec<_> = self
            .play_queue
            .as_deref()
            .unwrap_or(&self.library.tracks)
            .iter()
            .filter(|track| track.unavailable != Some(true) || Some(track.key()) == current)
            .map(Track::key)
            .collect();
        self.play_order.sync(&keys, current);
    }

    fn view_queue_origin(&self) -> String {
        match &self.page {
            MusicPage::Recent => "recent".into(),
            MusicPage::Search(query) => format!("search:{query}"),
            MusicPage::Collection(id) => format!("collection:{id}"),
            MusicPage::Artist(_)
            | MusicPage::Album(_)
            | MusicPage::Playlist(_)
            | MusicPage::Owner(_)
            | MusicPage::TrackAlbum(_, _) => self.page.detail_key().unwrap_or_default(),
            MusicPage::Home | MusicPage::Library | MusicPage::Collections => "library".into(),
            MusicPage::ArtistLibrary(artist) => format!("artist-library:{}", artist.id),
            MusicPage::ArtistPopular(artist) => format!("artist-popular:{}", artist.id),
            MusicPage::ArtistDiscography(artist) => {
                format!("artist-discography:{}", artist.id)
            }
            MusicPage::LocalFiles => "local".into(),
        }
    }

    fn replace_play_queue_from(&mut self, queue: Option<Vec<Track>>, origin: String) {
        let same_source = self.queue_origin.as_ref() == Some(&origin);
        self.play_queue = queue;
        self.queue_origin = Some(origin);
        let keys = self.playback_keys();
        if same_source {
            self.play_order.sync(
                &keys,
                self.playing.as_ref().map(Track::key).or(self.selected),
            );
        } else {
            self.play_order.reset_source(&keys, None);
        }
    }

    fn replace_play_queue(&mut self, queue: Option<Vec<Track>>) {
        let origin = if queue.is_none() {
            "library".into()
        } else {
            self.view_queue_origin()
        };
        self.replace_play_queue_from(queue, origin);
    }

    fn allow_queue_wrap(&self) -> bool {
        if self.mix_active {
            !self.mix_has_more
        } else {
            !self.library_queue_active() || self.library.exhausted
        }
    }

    fn library_queue_active(&self) -> bool {
        self.play_queue.is_none() || self.queue_origin.as_deref() == Some("library")
    }

    fn start_queue_from(&mut self, ctx: &egui::Context, tracks: Vec<Track>, origin: String) {
        self.unavailable_playback.clear();
        if tracks.is_empty() {
            return;
        }
        self.replace_play_queue_from(Some(tracks), origin);
        if let Some(first) = self.first_playback_key() {
            self.play_order.select_source(first);
            self.play_track(ctx, first);
        }
    }

    fn start_queue(&mut self, ctx: &egui::Context, tracks: Vec<Track>) {
        self.start_queue_from(ctx, tracks, self.view_queue_origin());
    }

    fn first_playback_key(&self) -> Option<(i64, i64)> {
        self.play_order.first().or_else(|| {
            self.play_queue
                .as_deref()
                .unwrap_or(&self.library.tracks)
                .first()
                .map(Track::key)
        })
    }

    fn toggle_shuffle(&mut self) {
        let keys = self.playback_keys();
        self.play_order.set_shuffle(
            !self.play_order.shuffle(),
            &keys,
            self.playing.as_ref().map(Track::key).or(self.selected),
        );
        self.save_playback_modes();
    }

    fn save_playback_modes(&mut self) {
        self.playback_modes_writer
            .save(self.play_order.shuffle(), self.play_order.repeat());
    }

    fn cancel_delayed_advance(&mut self) {
        self.unavailable_playback.clear();
        self.playlist_controls.cancel_play();
        self.cancel_mix_start();
        self.mix_advance = false;
        self.home_autoplay = None;
        self.advance_on_load = false;
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.qr_open
            || self.password_login.open
            || self.mix_settings.open
            || self.recommendations.open
            || self.playlist_create_form.is_some()
            || self.playlist_controls.has_modal()
            || egui::Popup::is_any_open(ctx)
            || ctx.data(|data| data.get_temp::<u64>(egui::Id::new("player-pointer-release-frame")))
                == Some(ctx.cumulative_frame_nr())
        {
            return;
        }
        let commands = keybinds::read(ctx);
        for command in commands {
            match command {
                keybinds::Command::Volume(delta) => self.nudge_volume(delta),
                keybinds::Command::Seek(seconds) => self.seek_by(seconds),
                keybinds::Command::TogglePause if !self.demo && self.session.is_some() => {
                    self.toggle_playback(ctx)
                }
                keybinds::Command::Previous if !self.demo && self.session.is_some() => {
                    self.previous_track(ctx, false)
                }
                keybinds::Command::Next if !self.demo && self.session.is_some() => {
                    self.next_track(ctx)
                }
                keybinds::Command::Reload if !self.demo && self.session.is_some() => {
                    self.reload_page(ctx)
                }
                keybinds::Command::Page(direction) => {
                    self.page_key = Some((direction, ctx.input(|input| input.time)));
                    self.key_scroll(ctx, crate::autoscroll::KeyScroll::Page(direction));
                }
                keybinds::Command::Top => {
                    self.scrolling.stop();
                    self.key_scroll(ctx, crate::autoscroll::KeyScroll::Top);
                }
                keybinds::Command::Bottom => {
                    self.scrolling.stop();
                    self.key_scroll(ctx, crate::autoscroll::KeyScroll::Bottom);
                }
                _ => {}
            }
            ctx.request_repaint();
        }
        self.glide_page_key(ctx);
    }

    /// After a Page key's jump, holding it scrolls on smoothly at an even
    /// speed until it is released, instead of jumping page by page.
    fn glide_page_key(&mut self, ctx: &egui::Context) {
        const DELAY: f64 = 0.35;
        const SPEED: f32 = 3200.0;
        let Some((direction, since)) = self.page_key else {
            return;
        };
        let key = if direction > 0.0 {
            egui::Key::PageDown
        } else {
            egui::Key::PageUp
        };
        let (held, now, dt) = ctx.input(|input| (input.key_down(key), input.time, input.stable_dt));
        if !held || ctx.egui_wants_keyboard_input() {
            self.page_key = None;
            return;
        }
        if now - since >= DELAY {
            let points = direction * SPEED * dt.min(0.05);
            self.key_scroll(ctx, crate::autoscroll::KeyScroll::Glide(points));
        }
        ctx.request_repaint();
    }

    /// Page Up/Down, Home and End scroll the list under the pointer, or the
    /// page when the pointer is elsewhere.
    fn key_scroll(&self, ctx: &egui::Context, scroll: crate::autoscroll::KeyScroll) {
        let window = ctx.content_rect();
        let anchor = ctx
            .input(|input| input.pointer.hover_pos())
            .filter(|point| window.contains(*point))
            .or_else(|| {
                self.page_rect
                    .is_positive()
                    .then(|| self.page_rect.center())
            });
        if let Some(anchor) = anchor {
            crate::autoscroll::request_key_scroll(ctx, anchor, scroll);
        }
    }

    /// Ctrl+R: the same refresh as the open page's own Refresh button.
    fn reload_page(&mut self, ctx: &egui::Context) {
        if self.settings_open {
            return;
        }
        match self.page.clone() {
            MusicPage::Home => {
                if self.home_request.is_none() && self.catalog_request.is_none() {
                    self.load_home(ctx);
                    if self.pending.is_none() {
                        self.load_page(ctx, true);
                    }
                }
            }
            MusicPage::Library | MusicPage::ArtistLibrary(_) => {
                if self.pending.is_none() && self.home_request.is_none() {
                    self.load_page(ctx, true);
                }
            }
            MusicPage::ArtistPopular(_) => {
                if self.artist_popular_request.is_none() {
                    self.ensure_artist_popular(ctx, true);
                }
            }
            MusicPage::ArtistDiscography(_) => {
                if self.detail_request.is_none() {
                    self.discography = discography_app::State::default();
                    self.ensure_detail(ctx, true);
                }
            }
            MusicPage::Collection(id) => {
                if self.pending.is_none() && self.home_request.is_none() {
                    self.open_collection(ctx, id, true);
                }
            }
            MusicPage::Search(query) if !query.is_empty() => {
                if self.search.results_request.is_none() {
                    self.search.cache.remove(&query);
                    self.search.results = None;
                    self.search.results_error = None;
                    self.start_search_results(ctx, 0);
                }
            }
            MusicPage::Artist(_)
            | MusicPage::Album(_)
            | MusicPage::Playlist(_)
            | MusicPage::Owner(_)
            | MusicPage::TrackAlbum(..) => {
                if self.detail_request.is_none() {
                    self.ensure_detail(ctx, true);
                }
            }
            MusicPage::LocalFiles => {
                if self.local.enabled {
                    self.restart_local_scan();
                }
            }
            MusicPage::Collections => {
                self.playlist_sidebar_action(ctx, playlist_ui::Action::Refresh);
            }
            MusicPage::Search(_) | MusicPage::Recent => {}
        }
    }

    fn seek_by(&mut self, seconds: f64) {
        if self.playback_pending.is_some() {
            return;
        }
        let Some(track) = &self.playing else { return };
        if track.duration == 0 {
            return;
        }
        let snapshot = self.playback_snapshot();
        if !matches!(
            snapshot.state,
            PlaybackState::Playing
                | PlaybackState::Paused
                | PlaybackState::Loading
                | PlaybackState::Ended
        ) {
            return;
        }
        let target = (snapshot.position + seconds).clamp(0.0, f64::from(track.duration));
        self.cancel_delayed_advance();
        self.seek_position = None;
        self.finished_handled = false;
        self.commit_playback_seek(target);
    }

    fn previous_track(&mut self, ctx: &egui::Context, restart_after_three_seconds: bool) {
        if restart_after_three_seconds && self.restart_track_after_three_seconds() {
            return;
        }
        self.unavailable_playback.clear();
        self.cancel_delayed_advance();
        self.synchronize_order();
        let Some(current) = self.playing.as_ref().map(Track::key).or(self.selected) else {
            return;
        };
        if let Some(key) = self
            .play_order
            .advance_previous(current, self.allow_queue_wrap())
        {
            self.play_track(ctx, key);
        }
    }

    fn restart_track_after_three_seconds(&mut self) -> bool {
        if self.playing.is_some() && self.playback_snapshot().position > 3.0 {
            crate::diagnostics::event("playback", "previous_restart_current");
            self.unavailable_playback.clear();
            self.cancel_delayed_advance();
            self.seek_position = None;
            self.commit_playback_seek(0.0);
            self.finished_handled = false;
            true
        } else {
            false
        }
    }

    fn toggle_playback(&mut self, ctx: &egui::Context) {
        self.unavailable_playback.clear();
        self.cancel_mix_start();
        self.mix_advance = false;
        self.home_autoplay = None;
        self.advance_on_load = false;
        if self.playback_pending.is_some() {
            self.pause_after_resolve = !self.pause_after_resolve;
            return;
        }
        if self.playing.is_none() && self.play_order.has_added() {
            self.synchronize_order();
            if let Some(key) = self.play_order.start_queued(None) {
                self.play_track(ctx, key);
            }
            return;
        }
        if let Some(track) = &self.playing
            && track.unavailable == Some(true)
            && !matches!(
                self.player.snapshot().state,
                PlaybackState::Playing | PlaybackState::Loading
            )
        {
            let key = track.key();
            self.reject_unavailable_track(ctx, key, false);
            return;
        }
        if let Some(position) = self.resume_position
            && let Some(key) = self.playing.as_ref().map(Track::key)
        {
            self.play_track_at(ctx, key, position);
            return;
        }
        match self.player.snapshot().state {
            PlaybackState::Playing | PlaybackState::Loading => self.player.pause(),
            PlaybackState::Paused => self.player.resume(),
            _ => {
                if self.playing.is_none() && self.play_order.shuffle() {
                    self.prepare_view_queue();
                    if let Some(key) = self.first_playback_key() {
                        self.play_track(ctx, key);
                    }
                    return;
                }
                if let Some(key) = self
                    .playing
                    .as_ref()
                    .map(Track::key)
                    .or(self.selected)
                    .or_else(|| self.view_tracks().first().map(Track::key))
                {
                    if self.playing.is_none() {
                        self.play_from_view(ctx, key);
                    } else {
                        self.play_track(ctx, key);
                    }
                }
            }
        }
    }

    fn adjacent_track(&self, next: bool) -> Option<(i64, i64)> {
        if next && self.playing.is_none() && self.selected.is_none() {
            return self
                .play_order
                .queued()
                .front()
                .or_else(|| self.play_order.tail().front())
                .map(|entry| entry.key);
        }
        let key = self.playing.as_ref().map(Track::key).or(self.selected)?;
        let ordered = if next {
            self.play_order.next(key, self.allow_queue_wrap())
        } else {
            self.play_order.previous(key, self.allow_queue_wrap())
        };
        if ordered.is_some() || self.play_order.shuffle() {
            return ordered;
        }
        let tracks = self.play_queue.as_deref().unwrap_or(&self.library.tracks);
        let index = tracks.iter().position(|track| track.key() == key)?;
        if next {
            tracks[index + 1..]
                .iter()
                .find(|track| track.unavailable != Some(true))
                .map(Track::key)
        } else {
            tracks[..index]
                .iter()
                .rev()
                .find(|track| track.unavailable != Some(true))
                .map(Track::key)
        }
    }

    /// Whether Next has somewhere to go: a next track, more of the library
    /// or the mix to load, or the mix that starts when the queue ends.
    fn next_available(&self) -> bool {
        self.adjacent_track(true).is_some()
            || (self.library_queue_active() && !self.library.exhausted)
            || (self.mix_active && self.mix_has_more)
            || (self.mix_after_queue
                && !self.mix_active
                && self.playing.is_some()
                && self.search_ready())
    }

    fn next_track(&mut self, ctx: &egui::Context) {
        self.unavailable_playback.clear();
        if self.restart_repeated_track(ctx) {
            return;
        }
        self.advance_track(ctx, false);
    }

    fn schedule_broadcast(&mut self, ctx: &egui::Context, key: Option<(i64, i64)>) {
        self.broadcast_pending = Some((key, Instant::now() + BROADCAST_DEBOUNCE));
        ctx.request_repaint_after(BROADCAST_DEBOUNCE);
    }

    fn poll_broadcast(&mut self, ctx: &egui::Context) {
        let Some((key, due)) = self.broadcast_pending else {
            return;
        };
        let now = Instant::now();
        if now < due {
            ctx.request_repaint_after(due - now);
            return;
        }
        self.broadcast_pending = None;
        if self.broadcast {
            self.send_broadcast(key);
        }
    }

    /// Set or clear the account's "now playing" status. Fire and forget: a
    /// failure leaves the status as it was and never stops playback.
    fn send_broadcast(&mut self, key: Option<(i64, i64)>) {
        if !self.broadcast_due(key, Instant::now()) || self.demo || cfg!(test) {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        if let Ok(worker) = thread::Builder::new()
            .name("vk-broadcast".into())
            .spawn(move || {
                let result = client.set_broadcast(owner, key, &AtomicBool::new(false));
                crate::diagnostics::event(
                    "broadcast",
                    match (&result, key.is_some()) {
                        (Ok(()), true) => "set",
                        (Ok(()), false) => "cleared",
                        (Err(_), _) => "failed",
                    },
                );
            })
        {
            self.workers.push(worker);
        }
    }

    /// Whether the page's status should be set to `key` now: not when the
    /// same status went out less than `BROADCAST_REPEAT` ago. Counts it.
    fn broadcast_due(&mut self, key: Option<(i64, i64)>, now: Instant) -> bool {
        if self
            .broadcast_sent
            .is_some_and(|(sent, at)| sent == key && now.duration_since(at) < BROADCAST_REPEAT)
        {
            return false;
        }
        self.broadcast_sent = Some((key, now));
        true
    }

    /// Whether `track` cannot be played: VK restricts it, or its artist is
    /// blocked here. Such rows are greyed out and skipped.
    pub(super) fn unplayable(&self, track: &Track) -> bool {
        track.unavailable == Some(true) || self.blocked_artists.blocks(track)
    }

    /// Blocks `artist` on this computer, or unblocks it; the list is saved
    /// off the UI thread. The playing track gives way at once when its
    /// artist is now blocked.
    fn toggle_artist_block(&mut self, ctx: &egui::Context, artist: &ArtistRef) {
        let blocked = self.blocked_artists.toggle(artist);
        self.track_view_cache.invalidate();
        crate::diagnostics::event(
            "blocked-artists",
            &format!(
                "{} (count {})",
                if blocked { "blocked" } else { "unblocked" },
                self.blocked_artists.len()
            ),
        );
        self.track_menu_notice = Some((
            if blocked {
                self.language
                    .text("Исполнитель заблокирован", "Artist blocked")
            } else {
                self.language
                    .text("Исполнитель разблокирован", "Artist unblocked")
            }
            .into(),
            Instant::now() + Duration::from_secs(3),
        ));
        if !cfg!(test) {
            let list = self.blocked_artists.clone();
            if let Ok(worker) = thread::Builder::new()
                .name("vk-blocked-artists-save".into())
                .spawn(move || {
                    if preferences::save_blocked_artists(&list).is_err() {
                        crate::diagnostics::event("blocked-artists", "save failed");
                    }
                })
            {
                self.workers.push(worker);
            }
        }
        if blocked
            && self
                .playing
                .as_ref()
                .is_some_and(|track| self.blocked_artists.blocks(track))
        {
            self.next_track(ctx);
        }
        ctx.request_repaint();
    }

    /// With repeat one, Next plays the current track again from the start.
    fn restart_repeated_track(&mut self, ctx: &egui::Context) -> bool {
        self.synchronize_order();
        let Some(key) = self
            .play_order
            .repeats(self.playing.as_ref().map(Track::key))
        else {
            return false;
        };
        self.cancel_delayed_advance();
        self.play_track(ctx, key);
        true
    }

    fn advance_track(&mut self, ctx: &egui::Context, natural_end: bool) {
        if self.unavailable_playback.halted() {
            return;
        }
        if self.unavailable_playback.active() {
            self.continue_unavailable_recovery(ctx);
            return;
        }
        self.cancel_mix_start();
        self.mix_advance = false;
        self.home_autoplay = None;
        if self.playing.is_none() && self.play_order.has_added() {
            self.synchronize_order();
            if let Some(key) = self.play_order.start_queued(None) {
                self.play_track(ctx, key);
            }
            return;
        }
        if self.playing.is_none() && self.selected.is_none() {
            self.prepare_view_queue();
            if let Some(key) = self.first_playback_key() {
                self.play_track(ctx, key);
            }
            return;
        }
        self.synchronize_order();
        let key = self
            .playing
            .as_ref()
            .map(Track::key)
            .or(self.selected)
            .and_then(|key| {
                self.play_order
                    .advance_next(key, self.allow_queue_wrap(), natural_end)
            });
        if let Some(key) = key {
            self.play_track(ctx, key);
        } else if self.mix_active && self.mix_has_more {
            if !self.unavailable_playback.allow_continuation() {
                self.stop_unavailable_recovery();
                return;
            }
            self.mix_advance = true;
            self.load_mix(ctx, false);
        } else if self.library_queue_active() && !self.library.exhausted {
            if !self.unavailable_playback.allow_continuation() {
                self.stop_unavailable_recovery();
                return;
            }
            self.advance_on_load = true;
            if self.pending.is_none() {
                self.load_page(ctx, false);
            }
        } else if self.mix_after_queue
            && !self.mix_active
            && let Some(last) = self.playing.as_ref().map(Track::key)
        {
            // The queue has ended: carry on with a mix of the last track,
            // the one already shown in the queue when it is ready.
            if !self.unavailable_playback.allow_continuation() {
                self.stop_unavailable_recovery();
                return;
            }
            if !self.start_prepared_mix(ctx, None) {
                self.play_track_mix(ctx, last);
            }
        }
    }

    fn poll_playback(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.playback_pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(UiError::Interrupted)),
            };
            if let Some(result) = result {
                self.playback_pending = None;
                self.playback_cancel = None;
                match result {
                    Ok(mut resolved) => {
                        crate::diagnostics::event(
                            "playback",
                            "resolve: success; decoder_requested",
                        );
                        self.unavailable_playback.clear();
                        // The resolve took the track as it was when it
                        // started; keep the live playing copy so metadata
                        // fetched meanwhile (including a larger album cover)
                        // is never reverted.
                        if let Some(known) = &self.playing
                            && known.key() == resolved.track.key()
                        {
                            resolved.track = known.clone();
                        }
                        if self.session.is_some() {
                            resolved.track.library_liked =
                                Some(self.track_is_liked(&resolved.track));
                        }
                        self.recent
                            .retain(|track| track.key() != resolved.track.key());
                        self.track_view_cache.invalidate();
                        self.recent.insert(0, resolved.track.clone());
                        self.recent.truncate(recent_cache::MAX_RECENT);
                        self.save_recent(ctx);
                        if self.broadcast {
                            let key = resolved.track.key();
                            self.schedule_broadcast(
                                ctx,
                                Some(key).filter(|key| !crate::local_music::is_local_key(*key)),
                            );
                        }
                        self.playing_offline = resolved.url.is_none();
                        let position = self.resume_position.take().unwrap_or(0.0);
                        let start_paused = std::mem::take(&mut self.pause_after_resolve);
                        if !start_paused && position == 0.0 && self.crossfading() {
                            crate::diagnostics::event(
                                "playback",
                                &format!("crossfade: {}s", self.crossfade_seconds),
                            );
                            self.player.crossfade_cached(
                                resolved.cache_key,
                                resolved.url,
                                f32::from(self.crossfade_seconds),
                            );
                        } else {
                            self.player
                                .play_cached(resolved.cache_key, resolved.url, position);
                            if start_paused {
                                self.player.pause();
                            }
                        }
                        self.crossfade_until = None;
                        self.playing = Some(resolved.track);
                    }
                    Err(UiError::NoStream | UiError::Music(WebAudioError::NoStream)) => {
                        self.pause_after_resolve = false;
                        crate::diagnostics::event(
                            "playback",
                            "resolve_failed: no_stream; availability_unchanged",
                        );
                        self.playback_error = Some(UiError::Music(WebAudioError::NoStream));
                    }
                    Err(UiError::Music(
                        error @ (WebAudioError::Expired
                        | WebAudioError::NoSession
                        | WebAudioError::WrongAccount),
                    )) => {
                        self.pause_after_resolve = false;
                        self.disconnect_session("playback", error);
                    }
                    Err(error) => {
                        self.pause_after_resolve = false;
                        crate::diagnostics::event(
                            "playback",
                            "resolve_failed: other; availability_unchanged",
                        );
                        self.playback_error = Some(error);
                    }
                }
            }
        }
        self.preload_crossfade(ctx);
        self.start_crossfade(ctx);
        if self.playback_pending.is_none()
            && self.playing.is_some()
            && matches!(self.player.snapshot().state, PlaybackState::Ended)
            && !self.finished_handled
            && self.home_autoplay.is_none()
            && !self.playlist_controls.loading_play()
            && !self
                .mix_request
                .as_ref()
                .is_some_and(|request| request.start)
        {
            self.finished_handled = true;
            crate::diagnostics::event("playback", "track ended; advancing");
            self.playback_retry.advancing(true);
            self.advance_track(ctx, true);
            self.playback_retry.advancing(false);
        }
        self.recover_failed_playback(ctx);
    }

    /// Drops the next track found or opened ahead of a crossfade.
    fn drop_crossfade_preload(&mut self) {
        if let Some(preload) = self.crossfade_preload.take() {
            preload.cancel.store(true, Ordering::Release);
            if preload.resolved.is_some() {
                self.player.drop_preload();
            }
        }
    }

    /// The resolve of `key` made ahead of its crossfade, as the cancel flag
    /// and result channel of a regular one; anything else is dropped.
    fn take_crossfade_preload(
        &mut self,
        key: (i64, i64),
    ) -> Option<(Arc<AtomicBool>, ResolveReceiver)> {
        if self
            .crossfade_preload
            .as_ref()
            .is_none_or(|preload| preload.key != key || !self.crossfading())
        {
            self.drop_crossfade_preload();
            return None;
        }
        let preload = self.crossfade_preload.take()?;
        if let Some(resolved) = preload.resolved {
            let (sender, receiver) = mpsc::sync_channel(1);
            let _ = sender.send(Ok(resolved));
            return Some((preload.cancel, receiver));
        }
        preload.receiver.map(|receiver| (preload.cancel, receiver))
    }

    /// `CROSSFADE_PRELOAD_SECONDS` before a crossfade begins, finds the next
    /// track and has the player open it paused, so the crossfade starts on
    /// time; only its first seconds are decoded until then.
    fn preload_crossfade(&mut self, ctx: &egui::Context) {
        let current = self.playing.as_ref().map(Track::key);
        let crossfading = self.crossfading();
        if let Some(preload) = &mut self.crossfade_preload {
            if Some(preload.from) != current && !crossfading {
                self.drop_crossfade_preload();
                return;
            }
            let result = match &preload.receiver {
                Some(receiver) => match receiver.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err(UiError::Interrupted)),
                },
                None => None,
            };
            match result {
                Some(Ok(resolved)) => {
                    self.player
                        .preload_cached(resolved.cache_key, resolved.url.clone());
                    preload.receiver = None;
                    preload.resolved = Some(resolved);
                }
                // The crossfade then loads it the usual way.
                Some(Err(_)) => self.drop_crossfade_preload(),
                None => {}
            }
            return;
        }
        if !self.crossfade
            || self.finished_handled
            || self.playback_pending.is_some()
            || self.resume_position.is_some()
            || self.seek_position.is_some()
            || self.home_autoplay.is_some()
            || self.unavailable_playback.active()
        {
            return;
        }
        let Some(track) = &self.playing else { return };
        let from = track.key();
        if self.crossfade_skipped == Some(from) {
            return;
        }
        let snapshot = self.player.snapshot();
        let fade = f64::from(self.crossfade_seconds);
        let duration = f64::from(track.duration);
        let left = duration - snapshot.position;
        if snapshot.state != PlaybackState::Playing
            || duration < fade * 2.0 + 5.0
            || left <= fade
            || left > fade + CROSSFADE_PRELOAD_SECONDS
            || self.play_order.repeats(Some(from)).is_some()
        {
            return;
        }
        // What the end would play, asked of a copy: the queue itself moves
        // only when the crossfade begins.
        self.synchronize_order();
        let mut order = self.play_order.clone();
        let Some(key) = order
            .advance_next(from, self.allow_queue_wrap(), true)
            .filter(|key| *key != from)
        else {
            return;
        };
        let Some(next) = self
            .known_track(key)
            .filter(|next| next.unavailable != Some(true))
        else {
            return;
        };
        let Some(session) = &self.session else { return };
        let cache_key = CacheKey {
            account_id: session.profile.id,
            owner_id: key.0,
            track_id: key.1,
            duration: next.duration,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let Some(receiver) = self.spawn_resolve(ctx, next, cache_key, cancel.clone(), false) else {
            return;
        };
        crate::diagnostics::event(
            "playback",
            &format!("crossfade: preloading the next track {left:.1}s before the end"),
        );
        self.crossfade_preload = Some(CrossfadePreload {
            from,
            key,
            cancel,
            receiver: Some(receiver),
            resolved: None,
        });
    }

    /// The next track is being started under a crossfade.
    fn crossfading(&self) -> bool {
        self.crossfade_until
            .is_some_and(|until| Instant::now() < until)
    }

    /// In a track's last `crossfade_seconds`, starts the next one as it would
    /// start at the end, without stopping this one: only now does the next
    /// track begin to load. Repeat one, short tracks and a track that is
    /// paused, loading or seeking end as before.
    fn start_crossfade(&mut self, ctx: &egui::Context) {
        if !self.crossfade
            || self.finished_handled
            || self.playback_pending.is_some()
            || self.resume_position.is_some()
            || self.seek_position.is_some()
            || self.home_autoplay.is_some()
            || self.playlist_controls.loading_play()
            || self
                .mix_request
                .as_ref()
                .is_some_and(|request| request.start)
        {
            return;
        }
        let Some(track) = &self.playing else { return };
        if self.crossfade_skipped == Some(track.key()) {
            return;
        }
        let snapshot = self.player.snapshot();
        let fade = f64::from(self.crossfade_seconds);
        let duration = f64::from(track.duration);
        let left = duration - snapshot.position;
        if snapshot.state != PlaybackState::Playing
            || duration < fade * 2.0 + 5.0
            || left > fade
            || self.play_order.repeats(Some(track.key())).is_some()
        {
            return;
        }
        // The track's own end must not advance a second time.
        self.finished_handled = true;
        self.crossfade_until = Some(Instant::now() + Duration::from_secs_f64(left.max(0.0) + 0.5));
        crate::diagnostics::event(
            "playback",
            &format!(
                "crossfade: next track starting at {:.1}s of {duration:.0}s ({fade:.0}s fade)",
                snapshot.position
            ),
        );
        self.playback_retry.advancing(true);
        self.advance_track(ctx, true);
        self.playback_retry.advancing(false);
        if self.playback_pending.is_none() {
            // Nothing to fade into (a mix or page still loading, or the end).
            self.crossfade_until = None;
        }
    }

    fn enter_demo(&mut self) {
        self.reset();
        self.demo = true;
        self.library.tracks = demo_tracks();
        self.library.total = Some(self.library.tracks.len());
        self.library.offset = self.library.tracks.len();
        self.library.exhausted = true;
    }

    fn start_job(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce() -> Result<Reply, UiError> + Send + 'static,
    ) {
        self.workers.retain(|worker| !worker.is_finished());
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        match thread::Builder::new().name("vk-api".into()).spawn(move || {
            let _ = sender.send(job());
            ctx.request_repaint();
        }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.pending = Some(receiver);
            }
            Err(_) => {
                let message = UiError::WorkerStart;
                if self.session.is_some() {
                    self.audio_error = Some(message);
                } else {
                    self.auth_error = Some(message);
                }
            }
        }
    }

    pub fn restore_session(&mut self, ctx: &egui::Context) {
        self.restoring = true;
        self.start_job(ctx, move || {
            music_session_store::remove_retired_logins();
            match music_session_store::restore_session().map_err(|error| {
                if music_session_store::is_key_unavailable(&error) {
                    UiError::SessionLocked
                } else {
                    UiError::MusicStorage
                }
            })? {
                Some((profile, tokens)) => {
                    let music = WebAudioClient::new_token(tokens).map_err(UiError::Music)?;
                    let cached = library_cache::load(profile.id)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let recent = read_recent_snapshot(profile.id);
                    let resume = read_playback_resume(profile.id);
                    Ok(Reply::Connected(
                        Box::new(Session {
                            profile,
                            cache_warning: false,
                            music: Some(music),
                        }),
                        None,
                        false,
                        cached,
                        recent,
                        resume.map(Box::new),
                    ))
                }
                None => Ok(Reply::NoSavedSession),
            }
        });
    }

    /// Changes VK Fast's own volume by `delta` and saves it shortly after.
    fn nudge_volume(&mut self, delta: f32) {
        let previous = self.player.snapshot().volume;
        let value = (previous + delta).clamp(0.0, 1.0);
        if value != previous {
            self.player.set_volume(value);
            self.volume_save_at = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    /// Ctrl + volume keys, pressed anywhere: held only while enabled, and
    /// applied without the window, like other media commands.
    fn poll_volume_keys(&mut self) {
        self.volume_keys
            .sync(self.volume_keys_enabled, &self.repaint_target);
        let change = self.volume_keys.take_change();
        if change != 0.0 {
            self.nudge_volume(change);
        }
    }

    /// Persists renewed OAuth tokens off the UI thread.
    fn save_session_cookies(&mut self) {
        if cfg!(test) || self.demo {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(tokens) = session
            .music
            .as_ref()
            .and_then(WebAudioClient::take_token_update)
        else {
            return;
        };
        let owner = session.profile.id;
        self.workers.retain(|worker| !worker.is_finished());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-token-save".into())
            .spawn(move || {
                let saved = music_session_store::update_tokens(owner, &tokens).is_ok();
                crate::diagnostics::event("session", &format!("tokens_saved ok={saved}"));
            })
        {
            self.workers.push(worker);
        }
    }

    fn logout(&mut self) {
        self.reset();
        if music_session_store::clear().is_err() {
            self.auth_error = Some(UiError::MusicStorage);
        }
    }

    fn disconnect_session(&mut self, stage: &str, error: WebAudioError) {
        crate::diagnostics::event(
            "session",
            &format!("account_disconnected stage={stage} reason={error:?}"),
        );
        let clear_saved = matches!(error, WebAudioError::Expired | WebAudioError::WrongAccount);
        self.reset();
        self.auth_error = Some(UiError::Music(error));
        if clear_saved && !cfg!(test) {
            self.workers.retain(|worker| !worker.is_finished());
            if let Ok(worker) = thread::Builder::new()
                .name("vk-session-clear".into())
                .spawn(|| {
                    let cleared = music_session_store::clear().is_ok();
                    crate::diagnostics::event(
                        "session",
                        &format!("expired_session_cleared ok={cleared}"),
                    );
                })
            {
                self.workers.push(worker);
            }
        }
    }

    fn save_recent(&mut self, ctx: &egui::Context) {
        if let Some(session) = &self.session {
            let snapshot = Arc::new(self.recent.clone());
            self.recent_latest
                .insert(session.profile.id, snapshot.clone());
            self.recent_save_queue.insert(session.profile.id, snapshot);
            self.flush_recent_save(ctx);
        }
    }

    fn restored_recent(&self, owner: i64, fallback: Vec<Track>) -> Vec<Track> {
        let latest = self
            .recent_latest
            .get(&owner)
            .or_else(|| self.recent_save_queue.get(&owner))
            .or_else(|| {
                self.recent_save_current
                    .as_ref()
                    .filter(|(account, _)| *account == owner)
                    .map(|(_, tracks)| tracks)
            });
        latest.map_or(fallback, |tracks| tracks.as_ref().clone())
    }

    fn flush_recent_save(&mut self, ctx: &egui::Context) {
        if self.recent_save_pending.is_some() {
            return;
        }
        let Some((&owner, tracks)) = self.recent_save_queue.iter().next() else {
            return;
        };
        let tracks = tracks.clone();
        let snapshot = tracks.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-recent-cache".into())
            .spawn(move || {
                let _ = sender.send(write_recent_snapshot(owner, &snapshot));
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.recent_save_queue.remove(&owner);
            self.recent_save_current = Some((owner, tracks));
            self.recent_save_pending = Some(receiver);
        }
    }

    fn poll_recent_save(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.recent_save_pending else {
            return;
        };
        let saved = match receiver.try_recv() {
            Ok(saved) => saved,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => false,
        };
        self.recent_save_pending = None;
        if !saved {
            if let Some((owner, tracks)) = self.recent_save_current.take() {
                self.recent_save_queue.entry(owner).or_insert(tracks);
            }
            return;
        }
        self.recent_save_current = None;
        self.flush_recent_save(ctx);
    }

    fn save_library(&mut self, ctx: &egui::Context) {
        if let Some(session) = &self.session {
            self.library_save_queue
                .insert(session.profile.id, Arc::new(self.library.tracks.clone()));
            self.flush_library_save(ctx);
        }
    }

    fn restored_library(&self, owner: i64, fallback: Vec<Track>) -> Library {
        let latest = self.library_save_queue.get(&owner).or_else(|| {
            self.library_save_current
                .as_ref()
                .filter(|(account, _)| *account == owner)
                .map(|(_, tracks)| tracks)
        });
        #[cfg(not(test))]
        let total = library_cache::load_total(owner).ok().flatten();
        #[cfg(test)]
        let total = {
            let _ = library_cache::load_total;
            None
        };
        let library = Library {
            total,
            ..Library::from_cached(latest.map_or(fallback, |tracks| tracks.as_ref().clone()))
        };
        // Synthetic app tests use rows of other owners as library tracks.
        if cfg!(test) {
            library
        } else {
            library.for_owner(owner)
        }
    }

    fn flush_library_save(&mut self, ctx: &egui::Context) {
        if self.library_save_pending.is_some() {
            return;
        }
        let Some((&owner, tracks)) = self.library_save_queue.iter().next() else {
            return;
        };
        let tracks = tracks.clone();
        let writer_tracks = tracks.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-library-cache".into())
            .spawn(move || {
                let saved = write_library_snapshot(owner, &writer_tracks);
                let _ = sender.send(saved);
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.library_save_queue.remove(&owner);
            self.library_save_current = Some((owner, tracks));
            self.library_save_pending = Some(receiver);
        }
    }

    fn poll_library_save(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.library_save_pending else {
            return;
        };
        let saved = match receiver.try_recv() {
            Ok(saved) => saved,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => false,
        };
        self.library_save_pending = None;
        if !saved {
            if let Some((owner, tracks)) = self.library_save_current.take() {
                self.library_save_queue.entry(owner).or_insert(tracks);
            }
            return;
        }
        self.library_save_current = None;
        self.flush_library_save(ctx);
    }

    fn load_page(&mut self, ctx: &egui::Context, refresh: bool) {
        if self.pending.is_some() {
            return;
        }
        let Some(session) = &self.session else { return };
        let music = session.music.clone();
        let owner_id = session.profile.id;
        // Preserve the current library until a refresh actually succeeds.
        let offset = if refresh { 0 } else { self.library.offset };
        self.audio_error = None;
        self.start_job(ctx, move || {
            let mut refreshed = None;
            let page = if let Some(music) = music {
                let mut load = || {
                    if refresh {
                        let profile = music.refresh_profile(owner_id)?;
                        if profile.id != owner_id {
                            return Err(WebAudioError::WrongAccount);
                        }
                        let cache_warning = !write_profile_metadata(&profile);
                        refreshed = Some(RefreshedProfile {
                            profile,
                            cache_warning,
                        });
                    }
                    music.page_batch(owner_id, offset, 100)
                };
                load().map_err(|error| UiError::Music(music.confirm_expired(owner_id, error)))
            } else {
                Err(UiError::NoStream)
            };
            page.map(|page| Reply::Audio(page, refresh, refreshed))
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.restoring = false;
                self.avatar_refresh_ready = true;
                let message = UiError::Interrupted;
                if self.session.is_some() {
                    self.audio_error = Some(message);
                } else {
                    self.auth_error = Some(message);
                }
                return;
            }
        };
        self.pending = None;
        self.restoring = false;
        match result {
            Ok(Reply::NoSavedSession) => {}
            Ok(Reply::Connected(session, music_error, explicit_login, cached, recent, resume)) => {
                self.track_view_cache.invalidate();
                if explicit_login {
                    self.avatar_refresh_ready = true;
                    self.avatar_refresh_url = session.profile.avatar_url.clone();
                }
                self.recent = self.restored_recent(session.profile.id, recent);
                self.library = self.restored_library(session.profile.id, cached);
                self.session = Some(*session);
                self.restore_playback_resume(
                    self.session.as_ref().unwrap().profile.id,
                    resume.map(|resume| *resume),
                );
                self.auth_error = None;
                if let Some(error) = music_error {
                    self.audio_error = Some(error);
                } else {
                    self.load_page(ctx, true);
                }
            }
            Ok(Reply::Audio(page, refresh, refreshed)) => {
                if let Some(refreshed) = &refreshed
                    && self
                        .session
                        .as_ref()
                        .is_some_and(|session| session.profile.id != refreshed.profile.id)
                {
                    self.audio_error = Some(UiError::Music(WebAudioError::WrongAccount));
                    return;
                }
                if refresh && !self.avatar_refresh_ready {
                    self.avatar_refresh_ready = true;
                    self.avatar_refresh_url = refreshed
                        .as_ref()
                        .and_then(|update| update.profile.avatar_url.clone());
                }
                if let Some(refreshed) = refreshed
                    && let Some(session) = &mut self.session
                {
                    session.profile.merge_metadata(&refreshed.profile);
                    session.cache_warning |= refreshed.cache_warning;
                }
                if refresh {
                    self.library.refresh(page);
                } else {
                    self.library.append(page);
                }
                self.reconcile_library_removals();
                let availability: HashMap<_, _> = self
                    .library
                    .tracks
                    .iter()
                    .filter_map(|track| track.unavailable.map(|status| (track.key(), status)))
                    .collect();
                let mut availability_changed = false;
                self.update_known_tracks(|track| {
                    if let Some(status) = availability.get(&track.key()).copied()
                        && track.unavailable != Some(status)
                    {
                        track.unavailable = Some(status);
                        availability_changed = true;
                    }
                });
                if availability_changed {
                    self.save_recent(ctx);
                }
                if self.queue_origin.as_deref() == Some("library")
                    && let Some(queue) = &mut self.play_queue
                {
                    let mut known: HashSet<_> = queue.iter().map(Track::key).collect();
                    queue.extend(
                        self.library
                            .tracks
                            .iter()
                            .filter(|track| known.insert(track.key()))
                            .cloned(),
                    );
                }
                self.save_library(ctx);
                self.audio_error = None;
                if self.library_queue_active() {
                    self.synchronize_order();
                }
                if self.advance_on_load {
                    self.advance_on_load = false;
                    self.advance_track(ctx, false);
                }
            }
            Err(error) => {
                self.advance_on_load = false;
                // A failed startup check keeps the cached avatar for this run.
                // A later library refresh must not consume a stale stored URL.
                self.avatar_refresh_ready = true;
                if let UiError::Music(
                    music_error @ (WebAudioError::Expired
                    | WebAudioError::NoSession
                    | WebAudioError::WrongAccount),
                ) = error
                {
                    self.disconnect_session("library", music_error);
                } else if self.session.is_some() {
                    self.audio_error = Some(error);
                } else {
                    self.auth_error = Some(error);
                }
            }
        }
    }

    fn login_controls(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        let can_login = self.pending.is_none();
        let button_size = egui::vec2(ui.available_width(), 36.0);
        let pointing =
            |response: egui::Response| response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if pointing(
            ui.add_enabled(
                can_login,
                egui::Button::new(theme::on_primary_text(t("Войти", "Sign in")))
                    .fill(theme::primary())
                    .min_size(button_size),
            ),
        )
        .clicked()
        {
            self.open_password_login();
            egui::Popup::close_id(&ctx, egui::Id::new("account-popup"));
        }
        if pointing(ui.add_enabled(
            can_login,
            egui::Button::new(t("Войти по QR-коду", "Sign in with QR code")).min_size(button_size),
        ))
        .clicked()
        {
            self.connect_qr(&ctx);
            egui::Popup::close_id(&ctx, egui::Id::new("account-popup"));
        }
        if self.restoring {
            ui.label(t(
                "Восстанавливаем сохранённый вход…",
                "Restoring your saved sign-in…",
            ));
            if ui.button(t("Отменить", "Cancel")).clicked() {
                self.reset();
            }
        }
        if let Some(error) = &self.auth_error {
            ui.colored_label(theme::error(), error.message(language));
        }
    }

    fn account_menu(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        if let Some(session) = &self.session {
            ui.label(RichText::new(session.profile.display_name()).family(theme::semibold()));
            ui.label(
                RichText::new(format!("VK ID {}", session.profile.id))
                    .small()
                    .color(theme::muted()),
            );
            if session.cache_warning {
                ui.colored_label(
                    theme::warning(),
                    t(
                        "Вход выполнен, но сохранить сессию не удалось.",
                        "Signed in, but the session could not be saved.",
                    ),
                );
            }
            ui.add_space(8.0);
            ui.separator();
            if ui
                .add_sized(
                    [ui.available_width(), 36.0],
                    egui::Button::new(t("Выйти из аккаунта", "Sign out")),
                )
                .clicked()
            {
                self.logout();
                ui.close();
            }
        } else {
            ui.label(
                RichText::new(t("Подключение к VK", "Connect to VK")).family(theme::semibold()),
            );
            ui.add_space(4.0);
            ui.push_id("account-menu-login", |ui| self.login_controls(ui));
        }
    }

    fn account_button(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let profile = self.session.as_ref().map(|session| &session.profile);
        let initials: String = profile
            .into_iter()
            .flat_map(|profile| [&profile.first_name, &profile.last_name])
            .filter_map(|name| name.trim().chars().next())
            .flat_map(char::to_uppercase)
            .take(2)
            .collect();
        let texture = self.avatars.texture(
            ui.ctx(),
            profile.map(|profile| profile.id),
            self.avatar_refresh_url.as_deref(),
        );
        let response = cover_art::avatar_button(ui, texture.as_ref(), &initials, 38.0)
            .on_hover_text(self.language.text("Аккаунт", "Account"));
        egui::Popup::from_toggle_button_response(&response)
            .id(egui::Id::new("account-popup"))
            .align(egui::RectAlign::BOTTOM_END)
            .gap(10.0)
            .width(300.0)
            .layout(Layout::top_down(Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                Frame::popup(ui.style())
                    .fill(theme::surface())
                    .inner_margin(18)
                    .corner_radius(12),
            )
            .show(|ui| self.account_menu(ui));
        response
    }

    fn cancel_mix_start(&mut self) {
        if self
            .mix_request
            .as_ref()
            .is_some_and(|request| request.start)
        {
            self.mix_request = None;
            self.mix_error = None;
        }
    }

    fn leave_mix(&mut self) {
        self.playlist_controls.cancel_play();
        self.mix_request = None;
        self.mix_active = false;
        self.mix_seed = None;
        self.mix_track_seeds.clear();
        self.mix_has_more = false;
        self.mix_advance = false;
        self.mix_error = None;
    }

    fn play_mix(&mut self, ctx: &egui::Context) {
        if self.mix_active && self.mix_seed.is_none() && self.playing.is_some() {
            if matches!(self.player.snapshot().state, PlaybackState::Ended)
                && self.adjacent_track(true).is_none()
            {
                if self.mix_has_more {
                    self.mix_advance = true;
                    self.load_mix(ctx, false);
                } else {
                    self.leave_mix();
                    self.load_mix(ctx, true);
                }
            } else {
                self.toggle_playback(ctx);
            }
        } else {
            self.mix_request = None;
            self.load_mix_from(ctx, true, None);
        }
    }

    /// Open "Configure VK Mix" and load VK's current options for it.
    fn open_mix_settings(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        let Some((owner, client)) = self
            .session
            .as_ref()
            .and_then(|session| Some((session.profile.id, session.music.clone()?)))
        else {
            return;
        };
        self.mix_settings.close();
        self.mix_settings.open = true;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-mix-settings".into())
            .spawn(move || {
                let _ = sender.send(client.vk_mix_settings(owner, &worker_cancel));
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.mix_settings.request = Some((canceled, receiver));
            }
            Err(_) => self.mix_settings.error = Some(WebAudioError::Network),
        }
    }

    fn poll_mix_settings(&mut self) {
        let Some((_, receiver)) = &self.mix_settings.request else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        self.mix_settings.request = None;
        match result {
            Ok(settings) => {
                // The current choices: this run's own, else what VK applies.
                self.mix_settings.selection = match &self.mix_tuning {
                    Some(tuning) => tuning.choices.clone(),
                    None => settings
                        .categories
                        .iter()
                        .filter_map(|category| {
                            let option = category.options.iter().find(|option| option.selected)?;
                            Some((category.id.clone(), option.id.clone()))
                        })
                        .collect(),
                };
                self.mix_settings.selection.retain(|(category, option)| {
                    settings.categories.iter().any(|known| {
                        known.id == *category
                            && known.options.iter().any(|known| known.id == *option)
                    })
                });
                self.mix_settings.settings = Some(settings);
            }
            Err(error) => self.mix_settings.error = Some(error),
        }
    }

    fn mix_settings_window(&mut self, ctx: &egui::Context) {
        if !self.mix_settings.open {
            return;
        }
        let error = self
            .mix_settings
            .error
            .as_ref()
            .map(|error| error.localized(self.language));
        let output = crate::mix_settings_ui::show(
            ctx,
            crate::mix_settings_ui::View {
                language: self.language,
                settings: self.mix_settings.settings.as_ref(),
                loading: self.mix_settings.request.is_some(),
                error: error.as_deref(),
            },
            &mut self.mix_settings.selection,
        );
        match output {
            crate::mix_settings_ui::Output::None => {}
            crate::mix_settings_ui::Output::Close => self.mix_settings.close(),
            crate::mix_settings_ui::Output::Apply => {
                let choices = std::mem::take(&mut self.mix_settings.selection);
                let mix_id = self
                    .mix_settings
                    .settings
                    .as_ref()
                    .map(|settings| settings.mix_id.clone())
                    .unwrap_or_else(|| "common".into());
                self.mix_settings.close();
                self.mix_tuning = (!choices.is_empty()).then(|| crate::web_audio::MixTuning {
                    mix_id,
                    id: random_mix_session(),
                    choices,
                });
                // Like VK, applying starts VK Mix again with the new choices.
                self.leave_mix();
                self.load_mix_from(ctx, true, None);
            }
        }
    }

    /// Start a Home genre, mood or artist mix, or toggle the one already playing.
    fn play_catalog_mix(&mut self, ctx: &egui::Context, mix: crate::web_audio::CatalogMix) {
        if self.demo || !self.search_ready() {
            return;
        }
        if self.mix_active
            && self.playing.is_some()
            && let (Some(MixSeed::Catalog(session)), Some((current, active))) =
                (self.mix_seed, &self.catalog_mix)
            && session == *current
            && *active == mix
        {
            self.toggle_playback(ctx);
            return;
        }
        let session = random_mix_session();
        self.mix_request = None;
        self.track_menu_error = None;
        self.catalog_mix = Some((session, mix));
        self.load_mix_from(ctx, true, Some(MixSeed::Catalog(session)));
    }

    fn load_mix(&mut self, ctx: &egui::Context, start: bool) {
        self.load_mix_from(ctx, start, self.mix_seed);
    }

    fn play_track_mix(&mut self, ctx: &egui::Context, key: (i64, i64)) {
        if self.demo || !self.vk_connected() || key.0 == 0 || key.1 <= 0 {
            return;
        }
        self.mix_request = None;
        self.track_menu_error = None;
        self.load_mix_from(ctx, true, Some(MixSeed::Track(key)));
    }

    fn load_mix_from(&mut self, ctx: &egui::Context, start: bool, seed: Option<MixSeed>) {
        if start {
            self.playlist_controls.cancel_play();
        }
        if self.mix_request.is_some() {
            return;
        }
        if start && matches!(seed, Some(MixSeed::Playlist(_))) {
            self.clear_playlist_mix_notice();
        }
        let Some(session) = &self.session else {
            return;
        };
        let Some(client) = session.music.clone() else {
            if matches!(seed, Some(MixSeed::Playlist(_))) {
                self.mix_load_failed(ctx, start, seed, WebAudioError::NoSession);
            } else {
                self.mix_error = Some(WebAudioError::NoSession);
            }
            return;
        };
        let owner = session.profile.id;
        self.home_autoplay = None;
        self.advance_on_load = false;
        self.mix_error = None;
        let catalog = match seed {
            Some(MixSeed::Catalog(session)) => {
                let Some((_, mix)) = self
                    .catalog_mix
                    .as_ref()
                    .filter(|(current, _)| *current == session)
                else {
                    self.mix_load_failed(ctx, start, seed, WebAudioError::NoStream);
                    return;
                };
                Some(mix.clone())
            }
            _ => None,
        };
        let tuning = self.mix_tuning.clone();
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match thread::Builder::new().name("vk-mix".into()).spawn(move || {
            let result = match (seed, catalog) {
                (Some(MixSeed::Catalog(session)), Some(mix)) => {
                    client.catalog_mix(owner, &mix, session, &worker_cancel)
                }
                (Some(MixSeed::Catalog(_)), None) => Err(WebAudioError::NoStream),
                (Some(MixSeed::Track(key)), _) => client.track_mix(owner, key, &worker_cancel),
                (Some(MixSeed::Playlist((owner_id, id))), _) => client.playlist_mix(
                    owner,
                    &AlbumRef {
                        owner_id,
                        id,
                        title: String::new(),
                        access_key: None,
                        cover_url: None,
                    },
                    &worker_cancel,
                ),
                (None, _) => match &tuning {
                    Some(tuning) => client.vk_mix_tuned(owner, tuning, &worker_cancel),
                    None => client.vk_mix(owner, &worker_cancel),
                },
            };
            let _ = sender.send(result);
            repaint.request_repaint();
        }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.mix_request = Some(MixRequest {
                    owner,
                    start,
                    seed,
                    canceled,
                    receiver,
                });
            }
            Err(_) => {
                if matches!(seed, Some(MixSeed::Playlist(_))) {
                    self.mix_load_failed(ctx, start, seed, WebAudioError::Network);
                } else {
                    self.mix_error = Some(WebAudioError::Network);
                }
            }
        }
    }

    fn mix_load_failed(
        &mut self,
        ctx: &egui::Context,
        start: bool,
        seed: Option<MixSeed>,
        error: WebAudioError,
    ) {
        if matches!(seed, Some(MixSeed::Playlist(_))) {
            self.playlist_mix_unavailable(ctx);
            if !start {
                self.mix_error = Some(error);
            }
        } else {
            if start || seed.is_some() {
                self.track_menu_error = Some(error.clone());
            }
            if !start || !self.mix_active {
                self.mix_error = Some(error);
            }
        }
    }

    fn poll_mix(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.mix_request else {
            return;
        };
        let (owner, start, seed) = (request.owner, request.start, request.seed);
        let canceled = request.canceled.load(Ordering::Acquire);
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        self.mix_request = None;
        if canceled
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        if !start && self.mix_seed != seed {
            return;
        }
        match result {
            Ok(page) => {
                if start {
                    if !page.tracks.is_empty() {
                        if matches!(seed, Some(MixSeed::Playlist(_))) {
                            self.clear_playlist_mix_notice();
                        }
                        self.begin_mix(ctx, seed, page.tracks, page.has_more, None);
                    } else {
                        if matches!(seed, Some(MixSeed::Playlist(_))) {
                            self.mix_load_failed(ctx, true, seed, WebAudioError::NoStream);
                        } else {
                            if seed.is_some() {
                                self.track_menu_error = Some(WebAudioError::NoStream);
                            }
                            if !self.mix_active {
                                self.mix_error = Some(WebAudioError::NoStream);
                            }
                        }
                    }
                } else if self.mix_active && self.mix_seed == seed {
                    self.mix_has_more = page.has_more;
                    let queue = self.play_queue.get_or_insert_with(Vec::new);
                    let mut known: HashSet<_> = queue.iter().map(Track::key).collect();
                    let before = queue.len();
                    queue.extend(
                        page.tracks
                            .into_iter()
                            .filter(|track| known.insert(track.key())),
                    );
                    let added = queue.len() - before;
                    crate::diagnostics::event(
                        "mix",
                        &format!(
                            "continuation track_mix={} new={added}",
                            matches!(seed, Some(MixSeed::Track(_)))
                        ),
                    );
                    if added == 0 && self.mix_has_more {
                        if self.reseed_track_mix(ctx) {
                            return;
                        }
                        self.mix_load_failed(ctx, false, seed, WebAudioError::Pagination);
                        return;
                    }
                    if let Some(position) = self.playing.as_ref().and_then(|playing| {
                        queue.iter().position(|track| track.key() == playing.key())
                    }) && queue.len() > 200
                        && position > 20
                        && !self.play_order.shuffle()
                    {
                        queue.drain(..position - 20);
                    }
                    self.synchronize_order();
                    if self.mix_advance {
                        self.mix_advance = false;
                        self.advance_track(ctx, false);
                    }
                }
            }
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount),
            ) => {
                self.disconnect_session("mix", error);
            }
            Err(WebAudioError::Canceled) => {}
            // VK gave the same batch again: a track mix goes on from another track.
            Err(WebAudioError::Pagination) if !start && self.reseed_track_mix(ctx) => {}
            Err(error) => self.mix_load_failed(ctx, start, seed, error),
        }
    }

    /// Plays a mix's first tracks as the new queue, from `first` when it is
    /// one of them, or from the queue's first track.
    fn begin_mix(
        &mut self,
        ctx: &egui::Context,
        seed: Option<MixSeed>,
        tracks: Vec<Track>,
        has_more: bool,
        first: Option<(i64, i64)>,
    ) {
        self.mix_has_more = has_more;
        self.mix_active = true;
        self.mix_seed = seed;
        self.mix_track_seeds.clear();
        if let Some(MixSeed::Track(key)) = seed {
            self.mix_track_seeds.insert(key);
        }
        self.mix_advance = false;
        let origin = seed.map_or_else(
            || "mix".into(),
            |seed| match seed {
                MixSeed::Track(key) => format!("track-mix:{}_{}", key.0, key.1),
                MixSeed::Playlist(key) => format!("playlist-mix:{}_{}", key.0, key.1),
                MixSeed::Catalog(session) => format!("catalog-mix:{session}"),
            },
        );
        match first.filter(|key| tracks.iter().any(|track| track.key() == *key)) {
            Some(key) => {
                self.unavailable_playback.clear();
                self.replace_play_queue_from(Some(tracks), origin);
                self.play_order.select_source(key);
                self.play_track(ctx, key);
            }
            None => self.start_queue_from(ctx, tracks, origin),
        }
    }

    /// A track mix whose source has nothing new left goes on from the newest
    /// track in the queue that has not been a source yet, as a radio does.
    /// A Next pressed meanwhile plays once the new tracks arrive.
    fn reseed_track_mix(&mut self, ctx: &egui::Context) -> bool {
        const MAX_SOURCES: usize = 32;
        if !matches!(self.mix_seed, Some(MixSeed::Track(_)))
            || self.mix_track_seeds.len() >= MAX_SOURCES
        {
            return false;
        }
        let Some(next) = self.play_queue.as_ref().and_then(|queue| {
            queue
                .iter()
                .rev()
                .filter(|track| track.unavailable != Some(true))
                .map(Track::key)
                .find(|key| key.0 != 0 && key.1 > 0 && !self.mix_track_seeds.contains(key))
        }) else {
            return false;
        };
        crate::diagnostics::event("mix", "continuation track_mix=true reseed");
        self.mix_track_seeds.insert(next);
        self.mix_seed = Some(MixSeed::Track(next));
        self.load_mix(ctx, false);
        true
    }

    fn view_tracks(&self) -> &[Track] {
        match &self.page {
            MusicPage::ArtistLibrary(artist) => self
                .artist_library
                .as_ref()
                .filter(|cached| cached.artist == artist.id)
                .map_or(&[], |cached| &cached.tracks),
            MusicPage::ArtistPopular(artist) => {
                let key = artist_popular_key(artist);
                if let Some(cached) = self.artist_popular.get(&key) {
                    cached.tracks.as_slice()
                } else {
                    MusicPage::Artist(artist.clone())
                        .detail_key()
                        .and_then(|detail| self.details.get(&detail))
                        .map_or(&[], |page| page.tracks())
                }
            }
            // Each release plays as its own queue; the page has no one list.
            MusicPage::ArtistDiscography(_) | MusicPage::Collections => &[],
            MusicPage::LocalFiles => &self.local.tracks,
            MusicPage::Recent => &self.recent,
            MusicPage::Search(query) => self
                .search
                .results
                .as_ref()
                .filter(|_| {
                    !query.is_empty()
                        && query == self.search.input.trim()
                        && query == &self.search.results_query
                })
                .map_or(&[], |results| results.tracks.as_slice()),
            MusicPage::Collection(id) => self
                .home_collections
                .iter()
                .find(|collection| &collection.id == id)
                .map_or(&[], |collection| collection.tracks.as_slice()),
            MusicPage::Artist(_)
            | MusicPage::Album(_)
            | MusicPage::Playlist(_)
            | MusicPage::Owner(_)
            | MusicPage::TrackAlbum(_, _) => self
                .page
                .detail_key()
                .and_then(|key| self.details.get(&key))
                .map_or(&[], |page| page.tracks()),
            MusicPage::Library if self.library_tail_mode() => &self.library_tail,
            // Saved local files stand above VK's tracks.
            MusicPage::Library => self.local_library_view().unwrap_or(&self.library.tracks),
            MusicPage::Home => &self.library.tracks,
        }
    }

    /// The artist's tracks in My music, in its order.
    fn library_tracks_by(&mut self, artist: &ArtistRef) -> Arc<[Track]> {
        let stamp = (
            self.library.tracks.as_ptr() as usize,
            self.library.tracks.len(),
            self.track_view_cache.revision(),
        );
        if let Some(cached) = &self.artist_library
            && cached.artist == artist.id
            && cached.stamp == stamp
        {
            return cached.tracks.clone();
        }
        let tracks: Arc<[Track]> = self
            .library
            .tracks
            .iter()
            .filter(|track| track_by_artist(track, artist))
            .cloned()
            .collect();
        self.artist_library = Some(ArtistLibrary {
            artist: artist.id.clone(),
            stamp,
            tracks: tracks.clone(),
        });
        tracks
    }

    fn play_from_view(&mut self, ctx: &egui::Context, key: (i64, i64)) {
        self.unavailable_playback.clear();
        self.leave_mix();
        self.prepare_view_queue();
        self.play_order.select_source(key);
        self.play_track(ctx, key);
    }

    /// Plays the open list in a fresh random order, whatever track plays
    /// now, and leaves Shuffle on.
    fn shuffle_view(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        self.unavailable_playback.clear();
        self.leave_mix();
        self.prepare_view_queue();
        let keys = self.playback_keys();
        self.play_order.set_shuffle(true, &keys, None);
        // A new bag even when the list already played shuffled.
        self.play_order.reset_source(&keys, None);
        self.save_playback_modes();
        if let Some(first) = self.first_playback_key() {
            self.play_order.select_source(first);
            self.play_track(ctx, first);
        }
    }

    fn prepare_view_queue(&mut self) {
        self.refresh_library_view();
        // My music with local files in it plays as its own list, which new
        // pages of VK's still join (origin `library`).
        let local_library = self.page == MusicPage::Library
            && !self.library_tail_mode()
            && self.local_library_view().is_some();
        let queue = if local_library
            || matches!(
                self.page,
                MusicPage::Recent
                    | MusicPage::Search(_)
                    | MusicPage::Collection(_)
                    | MusicPage::Artist(_)
                    | MusicPage::Album(_)
                    | MusicPage::Playlist(_)
                    | MusicPage::Owner(_)
                    | MusicPage::TrackAlbum(_, _)
                    | MusicPage::ArtistLibrary(_)
                    | MusicPage::ArtistPopular(_)
                    | MusicPage::LocalFiles
            ) {
            Some(self.view_tracks().to_vec())
        } else {
            None
        };
        // A sorted list plays in the order it is shown.
        let sort = self.current_sort();
        let queue = if sort.active() {
            let tracks = queue.as_deref().unwrap_or(if self.library_tail_mode() {
                &self.library_tail
            } else {
                &self.library.tracks
            });
            Some(
                track_sort::order(tracks, 0..tracks.len(), sort)
                    .into_iter()
                    .map(|index| tracks[index].clone())
                    .collect(),
            )
        } else {
            queue
        };
        self.replace_play_queue(queue);
    }

    fn current_sort(&self) -> track_sort::Sort {
        self.track_sorts
            .get(&self.view_queue_origin())
            .copied()
            .unwrap_or_default()
    }

    fn set_sort(&mut self, column: track_sort::Column) {
        let was_tail = self.library_tail_mode();
        let next = self.current_sort().clicked(column);
        let origin = self.view_queue_origin();
        if next.active() {
            self.track_sorts.insert(origin, next);
        } else {
            self.track_sorts.remove(&origin);
        }
        self.sort_cache = None;
        if was_tail != self.library_tail_mode() {
            self.track_view_cache.invalidate();
        }
    }

    /// A reversed My music that is not fully loaded reads from VK's end.
    fn library_tail_mode(&self) -> bool {
        self.page == MusicPage::Library
            && !self.library.exhausted
            && !self.demo
            && self
                .track_sorts
                .get("library")
                .is_some_and(|sort| sort.reversed())
    }

    /// Load the next 100 tracks from the end of My music.
    fn load_library_tail(&mut self, ctx: &egui::Context) {
        if self.library_tail_request.is_some() || self.library_tail_start == Some(0) {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let before = self.library_tail_start;
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-library-tail".into())
            .spawn(move || {
                let _ = sender.send(client.library_tail(owner, before, &AtomicBool::new(false)));
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.library_tail_request = Some((owner, receiver));
        }
    }

    fn poll_library_tail(&mut self) {
        let Some((owner, receiver)) = &self.library_tail_request else {
            return;
        };
        let owner = *owner;
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        self.library_tail_request = None;
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        match result {
            Ok((start, mut tracks)) => {
                let known: HashSet<_> = self.library_tail.iter().map(Track::key).collect();
                tracks.retain(|track| !known.contains(&track.key()));
                tracks.append(&mut self.library_tail);
                self.library_tail = tracks;
                self.library_tail_start = Some(start);
                self.track_view_cache.invalidate();
                self.sort_cache = None;
            }
            Err(WebAudioError::Canceled) => {}
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount),
            ) => {
                self.disconnect_session("library_tail", error);
            }
            Err(error) => self.audio_error = Some(UiError::Music(error)),
        }
    }

    /// "Date added" only for the account's own lists, and only when VK sent
    /// the dates.
    fn show_date_column(&self) -> bool {
        let owner = self.session.as_ref().map(|session| session.profile.id);
        let own = match &self.page {
            MusicPage::Library => true,
            MusicPage::Playlist(reference) => owner == Some(reference.owner_id),
            _ => false,
        };
        own && self.view_tracks().iter().any(|track| track.added.is_some())
    }

    /// The list's visible rows in the chosen order, reused until the list,
    /// its filter or the sort changes.
    fn sorted_rows(
        &mut self,
        visible: track_view_cache::VisibleRows,
    ) -> track_view_cache::VisibleRows {
        let sort = self.current_sort();
        if !sort.active() {
            return visible;
        }
        let origin = self.view_queue_origin();
        let revision = self.track_view_cache.revision();
        let length = self.view_tracks().len();
        if let Some((cached_origin, cached_sort, cached_revision, cached_length, filter, rows)) =
            &self.sort_cache
            && *cached_origin == origin
            && *cached_sort == sort
            && *cached_revision == revision
            && *cached_length == length
            && *filter == self.filter
        {
            return track_view_cache::VisibleRows::Matching(rows.clone());
        }
        let rows: Arc<[usize]> = track_sort::order(
            self.view_tracks(),
            (0..visible.len()).map(|row| visible.source_index(row)),
            sort,
        )
        .into();
        self.sort_cache = Some((
            origin,
            sort,
            revision,
            length,
            self.filter.clone(),
            rows.clone(),
        ));
        track_view_cache::VisibleRows::Matching(rows)
    }

    fn search_ready(&self) -> bool {
        self.vk_connected() && (self.library.offset > 0 || self.library.exhausted)
    }

    /// The playing track's fullscreen cover goes onto the disk ahead of
    /// time, so fullscreen lyrics show it sharp at once. Only while the
    /// window has focus (no work in the background); a track that changed
    /// meanwhile is fetched when focus returns. Open fullscreen lyrics are
    /// the exception: their cover loads with or without focus.
    fn preload_fullscreen_cover(&mut self, ctx: &egui::Context) {
        if self.demo || !(ctx.input(|input| input.focused) || self.lyrics.fullscreen) {
            return;
        }
        let Some(url) = self
            .playing
            .as_ref()
            .and_then(crate::lyrics_ui::fullscreen_cover)
        else {
            return;
        };
        if self.preloaded_cover.as_deref() != Some(url.as_str()) {
            self.covers.preload(ctx, &url);
            self.preloaded_cover = Some(url);
        }
    }

    /// VK is connected, whether or not My music has loaded yet. The buttons
    /// beside a track need no more: their requests wait for the account to be
    /// verified themselves, and the heart confirms membership with VK before
    /// adding. Waiting for My music's first page greyed them out at start.
    fn vk_connected(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.music.is_some())
    }

    fn spawn_search<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        query: String,
        offset: usize,
        job: impl FnOnce(WebAudioClient, i64, &AtomicBool) -> Result<T, WebAudioError> + Send + 'static,
    ) -> Result<SearchRequest<T>, WebAudioError> {
        let session = self.session.as_ref().ok_or(WebAudioError::NoSession)?;
        let client = session.music.clone().ok_or(WebAudioError::NoSession)?;
        let owner = session.profile.id;
        let generation = self.search.generation;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        let worker = thread::Builder::new()
            .name("vk-search".into())
            .spawn(move || {
                let result = job(client, owner, &worker_cancel);
                let _ = sender.send(result);
                ctx.request_repaint();
            })
            .map_err(|_| WebAudioError::Network)?;
        self.workers.push(worker);
        Ok(SearchRequest {
            owner,
            query,
            offset,
            generation,
            canceled,
            receiver,
        })
    }

    fn restore_search(&mut self, ctx: &egui::Context, query: &str) {
        if !query.is_empty() && self.search.input != query {
            self.search.input = query.to_owned();
            self.search.edit();
        }
        if query.is_empty() {
            return;
        }
        if self.search.results_query != query || self.search.results.is_none() {
            self.search.results = self.search.cache.get(query).cloned();
            self.search.results_query = query.to_owned();
        }
        if self.search.results.is_none()
            && self.search.results_request.is_none()
            && self.search.results_error.is_none()
            && self.search_ready()
        {
            self.start_search_results(ctx, 0);
        }
    }

    /// Remembers a search the user made, while history is on.
    fn remember_search(&mut self, query: &str) {
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        if !self.search_history || self.demo || self.search.history_owner != Some(owner) {
            return;
        }
        crate::search_history::remember(&mut self.search.history, query);
        self.search_history_writer.save(owner, &self.search.history);
    }

    fn forget_search(&mut self, query: Option<&str>) {
        let Some(owner) = self.search.history_owner else {
            return;
        };
        match query {
            Some(query) => crate::search_history::forget(&mut self.search.history, query),
            None => self.search.history.clear(),
        }
        self.search_history_writer.save(owner, &self.search.history);
    }

    /// Reads the account's history in the background the first time search
    /// is used; searches made meanwhile stay the newest.
    fn load_search_history(&mut self, ctx: &egui::Context) {
        if let Some((owner, receiver)) = &self.search.history_load {
            match receiver.try_recv() {
                Ok(mut loaded) => {
                    if self.search.history_owner == Some(*owner) && self.search_history {
                        for query in self.search.history.iter().rev() {
                            crate::search_history::remember(&mut loaded, query);
                        }
                        self.search.history = loaded;
                    }
                    self.search.history_load = None;
                }
                Err(TryRecvError::Disconnected) => self.search.history_load = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        if !self.search_history || self.demo || self.search.history_owner == Some(owner) {
            return;
        }
        self.search.history_owner = Some(owner);
        self.search.history.clear();
        if cfg!(test) {
            return;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-search-history-load".into())
            .spawn(move || {
                let _ = sender.send(crate::search_history::load(owner).unwrap_or_default());
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.search.history_load = Some((owner, receiver));
        }
    }

    fn set_search_lists(&mut self, history: bool, popular: bool) {
        if !history && self.search_history {
            // Off means not kept: what was saved goes too.
            self.forget_search(None);
        }
        if history && !self.search_history {
            self.search.history_owner = None;
        }
        if popular && !self.popular_searches {
            self.search.popular_error = None;
            self.search.popular_requested = false;
        }
        self.search_history = history;
        self.popular_searches = popular;
        self.search_lists_save_failed =
            !cfg!(test) && preferences::save_search_lists(history, popular).is_err();
    }

    fn submit_search(&mut self, ctx: &egui::Context, query: String) {
        let query = query.trim().chars().take(512).collect::<String>();
        self.remember_search(&query);
        // The popup's search for this very query, still on its way, carries
        // on instead of starting again.
        let in_flight = self
            .search
            .results_request
            .take()
            .filter(|request| request.query == query && request.offset == 0);
        let preview = self.search.preview_receiver.take();
        self.search.input = query.clone();
        self.search.edit();
        if let Some(mut request) = in_flight {
            request.generation = self.search.generation;
            self.search.results_request = Some(request);
            self.search.preview_receiver = preview;
        }
        self.page = MusicPage::Search(query.clone());
        self.scrolling.stop();
        if self.search.results_query != query {
            self.search.results = self.search.cache.get(&query).cloned();
        }
        let fresh = self.search.results.is_some()
            && self
                .search
                .fetched
                .as_ref()
                .is_some_and(|(fetched, at)| fetched == &query && at.elapsed() < SEARCH_FRESH);
        self.search.results_query = query;
        self.search.category = SearchCategory::All;
        if !self.search.input.is_empty()
            && self.search_ready()
            && self.search.results_request.is_none()
            && !fresh
        {
            self.start_search_results(ctx, 0);
        }
        ctx.request_repaint();
    }

    fn start_search_results(&mut self, ctx: &egui::Context, offset: usize) {
        if self.search.results_request.is_some() || !self.search_ready() {
            return;
        }
        let query = self.search.input.trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.search.results_error = None;
        let worker_query = query.clone();
        // The first page's tracks and artists arrive ahead of the rest.
        let (preview_sender, preview_receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match self.spawn_search(ctx, query, offset, move |client, owner, cancel| {
            client.search_with_preview(owner, &worker_query, offset, cancel, &|page| {
                if preview_sender.try_send(page).is_ok() {
                    repaint.request_repaint();
                }
            })
        }) {
            Ok(request) => {
                self.search.results_request = Some(request);
                self.search.preview_receiver = (offset == 0).then_some(preview_receiver);
            }
            Err(error) => {
                self.search.failed_offset = offset;
                self.search.results_error = Some(error);
            }
        }
    }

    fn drive_search(&mut self, ctx: &egui::Context) {
        let on_search = !self.settings_open && matches!(self.page, MusicPage::Search(_));
        if !(on_search || self.search_popup_shown()) || !self.search_ready() {
            return;
        }
        let query = self.search.input.trim().to_owned();
        if query.is_empty() {
            if self.popular_searches && !self.search.popular_requested {
                self.search.popular_requested = true;
                match self.spawn_search(ctx, String::new(), 0, |client, owner, cancel| {
                    client.search_popular(owner, cancel)
                }) {
                    Ok(request) => self.search.popular_request = Some(request),
                    Err(error) => self.search.popular_error = Some(error),
                }
            }
            return;
        }
        let submitted =
            on_search && matches!(&self.page, MusicPage::Search(submitted) if submitted == &query);
        if submitted {
            if self.search.results.is_none()
                && self.search.results_request.is_none()
                && self.search.results_error.is_none()
            {
                self.start_search_results(ctx, 0);
            }
            return;
        }
        if self.search.hints_request.is_none()
            && self.search.hints_for != query
            && self.search.hints_due.is_none()
        {
            self.search.hints_due = Some(
                Instant::now()
                    + Duration::from_millis(if self.search_on_enter { 250 } else { 400 }),
            );
        }
        if let Some(deadline) = self.search.hints_due {
            if Instant::now() < deadline {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
                return;
            }
            self.search.hints_due = None;
            if on_search && !self.search_on_enter {
                // On the search page itself, a pause in typing searches there.
                self.page = MusicPage::Search(query.clone());
                if self.search.results_query != query {
                    self.search.results = self.search.cache.get(&query).cloned();
                }
                self.search.results_query = query;
                self.search.category = SearchCategory::All;
                self.start_search_results(ctx, 0);
                return;
            }
            // Suggestions go out first: with VK's three requests a second
            // (`vk_pace`) they share the first second with the search's
            // tracks and artists, ahead of its albums and playlists, and
            // they take the first free slot ahead of every other request
            // (`vk_pace::urgent`), a previous search's included.
            self.search.hints_for = query.clone();
            let worker_query = query.clone();
            match self.spawn_search(ctx, query.clone(), 0, move |client, owner, cancel| {
                // Watched while typing: ahead of every other request to VK,
                // the search's own included.
                crate::vk_pace::urgent(|| client.search_hints(owner, &worker_query, cancel))
            }) {
                Ok(request) => self.search.hints_request = Some(request),
                Err(error) => self.search.hints_error = Some(error),
            }
            if !on_search && self.search.results_query != query {
                // The popup shows the first results under the suggestions,
                // Enter or not: the search the page would make, after the
                // same pause in typing.
                if let Some(cached) = self.search.cache.get(&query).cloned() {
                    self.search.results = Some(cached);
                    self.search.results_query = query;
                } else {
                    self.start_search_results(ctx, 0);
                }
            }
        }
    }

    fn poll_search(&mut self, ctx: &egui::Context) {
        self.load_search_history(ctx);
        if let Some((request, result)) = search_reply(&mut self.search.popular_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
        {
            match result {
                Ok(queries) => {
                    self.search.popular = queries;
                    self.search.popular_error = None;
                }
                Err(error @ WebAudioError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                    return;
                }
                Err(WebAudioError::Canceled) => {}
                Err(error) => self.search.popular_error = Some(error),
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.hints_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
            && request.generation == self.search.generation
            && request.query == self.search.input.trim()
        {
            match result {
                Ok(queries) => {
                    self.search.hints = queries;
                    self.search.hints_error = None;
                }
                Err(error @ WebAudioError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                    return;
                }
                Err(WebAudioError::Canceled) => {}
                Err(error) => self.search.hints_error = Some(error),
            }
        }
        if let Some(receiver) = &self.search.preview_receiver
            && let Ok(page) = receiver.try_recv()
        {
            self.search.preview_receiver = None;
            if let Some(request) = &self.search.results_request
                && request.generation == self.search.generation
                && request.query == self.search.input.trim()
            {
                self.search.preview = Some((request.query.clone(), Arc::new(page)));
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.results_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
            && request.generation == self.search.generation
            && request.query == self.search.input.trim()
        {
            match result {
                Ok(mut next) => {
                    let page = if request.offset == 0 {
                        Arc::new(next)
                    } else {
                        self.search.cache.remove(&request.query);
                        let mut page = self.search.results.take().unwrap_or_else(|| {
                            Arc::new(crate::web_audio::SearchResults {
                                album_kinds: Default::default(),
                                tracks: Vec::new(),
                                artists: Vec::new(),
                                artist_images: HashMap::new(),
                                albums: Vec::new(),
                                playlists: Vec::new(),
                                has_more: false,
                                next_offset: 0,
                                more: Default::default(),
                            })
                        });
                        let current = Arc::make_mut(&mut page);
                        let before = current.tracks.len();
                        let mut seen: HashSet<_> = current.tracks.iter().map(Track::key).collect();
                        current.tracks.extend(
                            next.tracks
                                .drain(..)
                                .filter(|track| seen.insert(track.key())),
                        );
                        current.has_more = next.has_more
                            && next.next_offset > request.offset
                            && current.tracks.len() > before;
                        current.next_offset = next.next_offset;
                        page
                    };
                    if self.search.cache.len() >= 8
                        && !self.search.cache.contains_key(&request.query)
                        && let Some(key) = self
                            .search
                            .cache
                            .keys()
                            .find(|key| *key != &request.query)
                            .cloned()
                    {
                        self.search.cache.remove(&key);
                    }
                    self.search
                        .cache
                        .insert(request.query.clone(), page.clone());
                    self.search.results = Some(page);
                    self.search.results_query = request.query.clone();
                    self.search.results_error = None;
                    self.search.failed_offset = 0;
                    self.search.preview_receiver = None;
                    if request.offset == 0 {
                        self.search.fetched = Some((request.query.clone(), Instant::now()));
                    }
                }
                Err(error @ WebAudioError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                }
                Err(WebAudioError::Canceled) => {}
                Err(error) => {
                    self.search.failed_offset = request.offset;
                    self.search.results_error = Some(error);
                }
            }
        }
        if let Some((request, result)) = search_reply(&mut self.search.more_request)
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.profile.id == request.owner)
            && request.generation == self.search.generation
            && request.query == self.search.input.trim()
        {
            match result {
                Ok((kind, more)) => {
                    if let Some(results) = &mut self.search.results
                        && self.search.results_query == request.query
                    {
                        let added = Arc::make_mut(results).extend_with(kind, more);
                        crate::diagnostics::event(
                            "search",
                            &format!("show_all kind={kind:?} added={added}"),
                        );
                        self.search
                            .cache
                            .insert(request.query.clone(), results.clone());
                    }
                }
                Err(error @ WebAudioError::WrongAccount) => {
                    self.reset();
                    self.auth_error = Some(UiError::Music(error));
                }
                Err(WebAudioError::Canceled) => {}
                Err(error) => {
                    crate::diagnostics::event("search", &format!("show_all failed {error:?}"));
                    self.search.more_failed = self.search.more_kind;
                }
            }
        }
    }

    /// A release's kind VK already told this window: in the search results
    /// or on an artist page that is open or was opened. Never asks VK.
    fn known_release_kind(&self, album: &AlbumRef) -> crate::artist_releases::Kind {
        let key = (album.owner_id, album.id);
        if let Some(kind) = self
            .search
            .results
            .as_ref()
            .and_then(|results| results.album_kinds.get(&key))
        {
            return *kind;
        }
        // The album's own page, when it was opened.
        if let Some(kind) = self.details.values().find_map(|page| match page.as_ref() {
            DetailPage::Album(album) | DetailPage::Playlist(album)
                if (album.album.owner_id, album.album.id) == key
                    && album.kind != crate::artist_releases::Kind::Unknown =>
            {
                Some(album.kind)
            }
            _ => None,
        }) {
            return kind;
        }
        self.details
            .values()
            .filter_map(|page| match page.as_ref() {
                DetailPage::Artist(artist) => Some(artist),
                _ => None,
            })
            .flat_map(|artist| {
                artist
                    .latest_releases
                    .iter()
                    .chain(&artist.discography)
                    .chain(&artist.featuring)
            })
            .find(|release| {
                (release.album.owner_id, release.album.id) == key
                    && release.kind != crate::artist_releases::Kind::Unknown
            })
            .map_or(crate::artist_releases::Kind::Unknown, |release| {
                release.kind
            })
    }

    /// The next page of the open artist, album or playlist tab.
    fn start_search_more(&mut self, ctx: &egui::Context, kind: crate::web_audio::SearchKind) {
        if self.search.more_request.is_some() || !self.search_ready() {
            return;
        }
        let Some(results) = &self.search.results else {
            return;
        };
        let cursor = match results.more.cursor(kind) {
            crate::web_audio::SearchCursor::Start => None,
            crate::web_audio::SearchCursor::Next(cursor) => Some(cursor.clone()),
            crate::web_audio::SearchCursor::Done => return,
        };
        let sections = results.more.sections.clone();
        let query = self.search.results_query.clone();
        let worker_query = query.clone();
        self.search.more_failed = None;
        match self.spawn_search(ctx, query, 0, move |client, owner, cancel| {
            client
                .search_more(
                    owner,
                    &worker_query,
                    kind,
                    sections,
                    cursor.as_deref(),
                    cancel,
                )
                .map(|page| (kind, page))
        }) {
            Ok(request) => {
                self.search.more_request = Some(request);
                self.search.more_kind = Some(kind);
            }
            Err(_) => self.search.more_failed = Some(kind),
        }
    }

    fn handle_global_search(&mut self, ui: &mut egui::Ui, input: search_ui::SearchInput) {
        let ctx = ui.ctx().clone();
        let on_search = !self.settings_open && matches!(self.page, MusicPage::Search(_));
        if input.changed {
            // A pasted VK Music link opens the track or page, not a search.
            if let Some(target) = crate::link_router::parse(&self.search.input) {
                self.search.input.clear();
                self.search.edit();
                self.pending_link = Some(target);
                ctx.request_repaint();
                return;
            }
            // Typing stays on the page: the popup under the field shows
            // suggestions, and Enter opens the search page.
            if !on_search {
                self.search.popup = true;
            }
            self.search.edit();
            if self.search.input.trim().is_empty() {
                self.search.stale_hints.clear();
                self.search.results_query.clear();
                self.search.results = None;
                if matches!(self.page, MusicPage::Search(_)) {
                    self.page = MusicPage::Search(String::new());
                }
            }
            self.scrolling.stop();
            ctx.request_repaint();
        }
        if input.opened && !on_search {
            self.search.popup = true;
        }
        self.search.popup_anchor = input.rect;
        let popup = self.search_popup_shown();
        if popup
            && !egui::Popup::is_any_open(&ctx)
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.search.popup = false;
        }
        if popup && input.lost_focus && !self.pointer_over_search_popup(&ctx) {
            // Focus left the field for somewhere other than the popup.
            self.search.popup = false;
        }
        let popup = self.search_popup_shown();
        let query = self.search.input.trim().to_owned();
        let on_search = !self.settings_open && matches!(self.page, MusicPage::Search(_));
        let submitted = !query.is_empty()
            && matches!(&self.page, MusicPage::Search(submitted) if submitted == &query);
        if input.focused
            && (on_search || popup)
            && !submitted
            && !self.search.hints.is_empty()
            && self.search.hints_for == query
        {
            let count = self.search.hints.len().min(if popup {
                search_popup_app::HINTS
            } else {
                search_ui::MAX_HINTS
            });
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown))
            {
                self.search.selected_hint = Some(
                    self.search
                        .selected_hint
                        .map_or(0, |selected| (selected + 1) % count),
                );
            }
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                self.search.selected_hint = Some(
                    self.search
                        .selected_hint
                        .map_or(count - 1, |selected| (selected + count - 1) % count),
                );
            }
        }
        if input.submitted {
            self.search.popup = false;
            let selected = (on_search || popup)
                .then(|| {
                    self.search
                        .selected_hint
                        .and_then(|index| self.search.hints.get(index))
                        .cloned()
                })
                .flatten();
            if !on_search {
                let value = self.search.input.clone();
                self.navigate_music(&ctx, MusicPage::Search(String::new()));
                self.search.input = value;
            }
            self.submit_search(&ctx, selected.unwrap_or(query));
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
            let available = (ui.available_width() - 96.0 - caption_room - update_width).max(80.0);
            let search_width = if self.settings_open {
                available
            } else {
                let drag_width = if self.system_titlebar { 0.0 } else { 32.0 };
                search_ui::preferred_input_width(ui).min((available - drag_width).max(80.0))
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
                self.handle_global_search(ui, input);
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

    fn search_content(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        let query = self.search.input.trim().to_owned();
        let submitted = !query.is_empty()
            && matches!(&self.page, MusicPage::Search(submitted) if submitted == &query);
        if self.session.is_none() {
            ui.label(language.text(
                "Войдите в VK для поиска музыки.",
                "Sign in with VK to search music.",
            ));
            // The same buttons as the account menu, as wide as there, not
            // the whole page.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width().min(260.0), 0.0),
                Layout::top_down(Align::Min),
                |ui| self.login_controls(ui),
            );
            return;
        }
        let mut action = None;
        let mut track_action = None;
        let results = self
            .search
            .results
            .clone()
            .filter(|_| submitted && self.search.results_query == query);
        // Whether the results fill the view: a short page says it is
        // searching under its content, a full one keeps the corner spinner.
        let mut page_short = true;
        let scroll = theme::scroll_area(
            ui,
            egui::ScrollArea::vertical()
                .id_salt(("search-content", &query))
                .auto_shrink([false, false]),
            |ui| {
                if query.is_empty() {
                    let history = self.search_history && !self.search.history.is_empty();
                    if history {
                        action = search_ui::history(ui, language, &self.search.history);
                    }
                    if self.popular_searches {
                        if history {
                            // As far below the recent searches as they are below the search field.
                            ui.add_space(10.0);
                        }
                        let error = self
                            .search
                            .popular_error
                            .as_ref()
                            .map(|error| error.localized(language));
                        let popular = search_ui::queries(
                            ui,
                            language,
                            search_ui::QueryKind::Popular,
                            &self.search.popular,
                            self.search.popular_request.is_some() || !self.search.popular_requested,
                            error.as_deref(),
                            None,
                        );
                        if action.is_none() {
                            action = popular;
                        }
                    } else if !history {
                        theme::inset_heading(ui, |ui| {
                            ui.label(
                                RichText::new(language.text(
                                    "Введите запрос, чтобы найти музыку.",
                                    "Type a search to find music.",
                                ))
                                .color(theme::muted()),
                            )
                        });
                    }
                } else if !submitted {
                    let error = self
                        .search
                        .hints_error
                        .as_ref()
                        .map(|error| error.localized(language));
                    action = search_ui::queries(
                        ui,
                        language,
                        search_ui::QueryKind::Suggestions,
                        &self.search.hints,
                        self.search.hints_request.is_some()
                            || self.search.hints_due.is_some()
                            || self.search.hints_for != query,
                        error.as_deref(),
                        self.search.selected_hint,
                    );
                } else {
                    if let Some(error) = &self.search.results_error {
                        theme::inset_heading(ui, |ui| {
                            ui.colored_label(theme::error(), error.localized(language))
                        });
                    }
                    if let Some(results) = &results {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            for (category, title) in [
                                (SearchCategory::All, language.text("Всё", "All")),
                                (SearchCategory::Tracks, language.text("Треки", "Tracks")),
                                (
                                    SearchCategory::Artists,
                                    language.text("Исполнители", "Artists"),
                                ),
                                (SearchCategory::Albums, language.text("Альбомы", "Albums")),
                                (
                                    SearchCategory::Playlists,
                                    language.text("Плейлисты", "Playlists"),
                                ),
                            ] {
                                let previous = self.search.category;
                                if ui
                                    .selectable_value(&mut self.search.category, category, title)
                                    .clicked()
                                    && previous != category
                                {
                                    self.search.swipe.start(
                                        previous as usize,
                                        category as usize,
                                        ui.input(|input| input.time),
                                    );
                                    self.scrolling.stop();
                                }
                            }
                        });
                        ui.add_space(10.0);
                        (action, track_action) = self.render_search_categories(ui, results);
                    }
                    page_short = ui.min_rect().height() + 40.0 < ui.clip_rect().height();
                    if page_short
                        && (self.search.results_request.is_some()
                            || self.search.more_request.is_some())
                    {
                        theme::inset_heading(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(language.text("Ищем музыку…", "Searching music…"));
                                ui.spinner();
                            })
                        });
                    }
                    // A tab's next page that failed waits for the user.
                    if self.search.more_failed.is_some()
                        && self.search.more_failed == self.search.category.kind()
                        && theme::inset_heading(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    theme::error(),
                                    language
                                        .text("Не удалось загрузить ещё.", "Could not load more."),
                                );
                                ui.button(language.text("Повторить", "Retry"))
                            })
                            .inner
                        })
                        .clicked()
                        && let Some(kind) = self.search.category.kind()
                    {
                        self.start_search_more(&ctx, kind);
                    }
                }
                let error = if query.is_empty() {
                    self.popular_searches && self.search.popular_error.is_some()
                } else if submitted {
                    self.search.results_error.is_some()
                } else {
                    self.search.hints_error.is_some()
                };
                if error
                    && theme::inset_heading(ui, |ui| ui.button(language.text("Повторить", "Retry")))
                        .clicked()
                {
                    if query.is_empty() {
                        self.search.popular_error = None;
                        self.search.popular_requested = false;
                    } else if submitted {
                        self.start_search_results(&ctx, self.search.failed_offset);
                    } else {
                        self.search.hints_for.clear();
                        self.search.hints_error = None;
                    }
                }
            },
        );
        if submitted && (track_action.is_some() || action.is_some()) {
            // Opening or playing a result keeps the search, Enter or not.
            self.remember_search(&query);
        }
        match action {
            Some(search_ui::Action::Search(query)) => self.submit_search(&ctx, query),
            Some(search_ui::Action::Forget(query)) => self.forget_search(Some(&query)),
            Some(search_ui::Action::ClearHistory) => self.forget_search(None),
            Some(search_ui::Action::OpenArtist(artist)) => {
                self.navigate_music(&ctx, MusicPage::Artist(artist))
            }
            Some(search_ui::Action::OpenAlbum(album)) => {
                self.navigate_music(&ctx, MusicPage::Album(album))
            }
            Some(search_ui::Action::OpenPlaylist(playlist)) => {
                self.navigate_music(&ctx, MusicPage::Playlist(playlist))
            }
            None => {}
        }
        if let Some(action) = track_action {
            self.handle_track_action(&ctx, action);
        }
        // Artists, albums and playlists go on like VK's "Show all": the next
        // page is asked for half a screen before the end of the tab.
        if let Some(kind) = self.search.category.kind()
            && let Some(results) = results.as_ref()
            && submitted
            && self.search.results_request.is_none()
            && self.search.more_request.is_none()
            && self.search.more_failed.is_none()
            && *results.more.cursor(kind) != crate::web_audio::SearchCursor::Done
            && !self.search.swipe.active()
            && matches!(&self.page, MusicPage::Search(current) if current == &query)
            && scroll.state.offset.y + scroll.inner_rect.height() * 1.5 + 116.0
                >= scroll.content_size.y
        {
            self.start_search_more(&ctx, kind);
        }
        // Like My music: a small spinner in the corner while more loads
        // under a full page.
        if submitted
            && !page_short
            && (self.search.results_request.is_some() || self.search.more_request.is_some())
        {
            ui.put(
                egui::Rect::from_center_size(
                    scroll.inner_rect.right_bottom() - egui::vec2(14.0, 14.0),
                    egui::vec2(16.0, 16.0),
                ),
                egui::Spinner::new().size(16.0),
            );
        }
        if let Some(results) = results
            && submitted
            && matches!(
                self.search.category,
                SearchCategory::All | SearchCategory::Tracks
            )
            && self.search.results_request.is_none()
            && self.search.results_error.is_none()
            && results.has_more
            && matches!(&self.page, MusicPage::Search(current) if current == &query)
            && scroll.state.offset.y + scroll.inner_rect.height() + 116.0 >= scroll.content_size.y
        {
            self.start_search_results(&ctx, results.next_offset);
        }
    }

    fn render_search_categories(
        &mut self,
        ui: &mut egui::Ui,
        results: &crate::web_audio::SearchResults,
    ) -> (Option<search_ui::Action>, Option<TrackAction>) {
        let available = ui.available_rect_before_wrap();
        let width = available.width().max(1.0);
        let bounds = egui::Rect::from_min_size(
            available.min,
            egui::vec2(width, available.height().max(1.0)),
        );
        let clip = ui.clip_rect().intersect(egui::Rect::from_min_max(
            egui::pos2(bounds.left(), ui.clip_rect().top()),
            egui::pos2(bounds.right(), ui.clip_rect().bottom()),
        ));
        let animation = self.search.swipe.frame(ui.input(|input| input.time), width);
        if let Some(frame) = animation {
            let from = match frame.outgoing {
                0 => SearchCategory::All,
                1 => SearchCategory::Tracks,
                2 => SearchCategory::Artists,
                3 => SearchCategory::Albums,
                _ => SearchCategory::Playlists,
            };
            let mut outgoing = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("search-category-outgoing", frame.outgoing))
                    .max_rect(bounds.translate(egui::vec2(frame.outgoing_x, 0.0)))
                    .layout(Layout::top_down(Align::Min)),
            );
            outgoing.set_clip_rect(clip);
            outgoing.disable();
            outgoing.set_opacity(1.0);
            let _ = self.render_search_category(&mut outgoing, results, from);
        }
        let offset = animation.map_or(0.0, |frame| frame.incoming_x);
        let index = animation.map_or(self.search.category as usize, |frame| frame.incoming);
        let mut incoming = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("search-category", index))
                .max_rect(bounds.translate(egui::vec2(offset, 0.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        incoming.set_clip_rect(clip);
        if animation.is_some() {
            incoming.disable();
            incoming.set_opacity(1.0);
        }
        let action = self.render_search_category(&mut incoming, results, self.search.category);
        let height = incoming.min_rect().height().max(0.0);
        ui.advance_cursor_after_rect(egui::Rect::from_min_size(
            bounds.min,
            egui::vec2(width, height),
        ));
        if animation.is_some() {
            ui.ctx().request_repaint();
            (None, None)
        } else {
            action
        }
    }

    fn render_search_category(
        &mut self,
        ui: &mut egui::Ui,
        results: &crate::web_audio::SearchResults,
        category: SearchCategory,
    ) -> (Option<search_ui::Action>, Option<TrackAction>) {
        let language = self.language;
        let mut action = None;
        let mut track_action = None;
        match category {
            SearchCategory::All => {
                action = search_ui::results_metadata(
                    ui,
                    &mut self.covers,
                    language,
                    &results.artists,
                    &results.albums,
                    &results.artist_images,
                    &results.album_kinds,
                );
                action = search_ui::playlist_results(
                    ui,
                    &mut self.covers,
                    language,
                    &results.playlists,
                    true,
                    Some(6),
                )
                .or(action);
                if !results.tracks.is_empty() {
                    if !results.artists.is_empty()
                        || !results.albums.is_empty()
                        || !results.playlists.is_empty()
                    {
                        ui.add_space(4.0);
                    }
                    theme::inset_heading(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(language.text("Треки", "Tracks"))
                                    .size(20.0)
                                    .family(theme::semibold()),
                            )
                            .selectable(false),
                        )
                    });
                    ui.add_space(4.0);
                    track_action = self.search_track_rows(ui, &results.tracks);
                } else if results.artists.is_empty()
                    && results.albums.is_empty()
                    && results.playlists.is_empty()
                {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                }
            }
            SearchCategory::Tracks => {
                if results.tracks.is_empty() {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                } else {
                    track_action = self.search_track_rows(ui, &results.tracks);
                }
            }
            SearchCategory::Artists | SearchCategory::Albums => {
                let artists = if category == SearchCategory::Artists {
                    results.artists.as_slice()
                } else {
                    &[]
                };
                let albums = if category == SearchCategory::Albums {
                    results.albums.as_slice()
                } else {
                    &[]
                };
                action = search_ui::results_metadata_sections(
                    ui,
                    &mut self.covers,
                    language,
                    artists,
                    albums,
                    false,
                    &results.artist_images,
                    &results.album_kinds,
                );
                if artists.is_empty() && albums.is_empty() {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                }
            }
            SearchCategory::Playlists => {
                action = search_ui::playlist_results(
                    ui,
                    &mut self.covers,
                    language,
                    &results.playlists,
                    false,
                    None,
                );
                if results.playlists.is_empty() {
                    theme::inset_heading(ui, |ui| {
                        ui.label(language.text("Ничего не найдено.", "No results found."))
                    });
                }
            }
        }
        (action, track_action)
    }

    fn search_track_rows(&mut self, ui: &mut egui::Ui, tracks: &[Track]) -> Option<TrackAction> {
        let active = self.shows_pause();
        self.clipped_track_rows(
            ui,
            tracks,
            1,
            active,
            "search-track-rows",
            track_sort::Extra::default(),
            false,
        )
    }

    // Reserve the complete list height, but lay out only rows in the viewport.
    // Detail pages share this with search so large playlists do not create
    // widgets and text layouts for every off-screen track.
    /// Track rows that can be dragged into a new order, sliding like the
    /// sidebar. Rows are looked up in the open list by display row.
    #[allow(clippy::too_many_arguments)]
    fn lane_track_rows(
        &mut self,
        ui: &mut egui::Ui,
        id: &'static str,
        origin_y: f32,
        range: std::ops::Range<usize>,
        count: usize,
        source: &dyn Fn(usize) -> usize,
        active: bool,
        show_date: track_sort::Extra,
        visit: &mut dyn FnMut(&Track),
    ) -> Option<TrackAction> {
        let lane_id = egui::Id::new(("track-row-drag", id));
        // The open page is the list: a track on two pages starts in place.
        let scope = row_drag::scope_key(&self.view_queue_origin());
        let mut lane = row_drag::Lane::begin(ui, lane_id, origin_y, 58.0, 54.0, scope, |key| {
            let tracks = self.view_tracks();
            (0..count).position(|row| {
                tracks
                    .get(source(row))
                    .is_some_and(|track| row_drag::track_key(track.key()) == key)
            })
        });
        let lifted = lane.dragging() || lane.suppressing();
        let mut action = None;
        // One extra row at each edge covers rows sliding into view.
        for row in range.start.saturating_sub(1)..(range.end + 1).min(count) {
            let index = source(row);
            let Some(track) = self.view_tracks().get(index).cloned() else {
                continue;
            };
            if range.contains(&row) {
                visit(&track);
            }
            let key = row_drag::track_key(track.key());
            if lane.hides(key) {
                continue;
            }
            let rect = lane.rect(ui.ctx(), row, key);
            self.row_drag_enabled = !lane.dragging();
            let intent = ui
                .scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .id_salt(("lane-row", track.key())),
                    |ui| self.track_row(ui, &track, index, active, show_date),
                )
                .inner;
            self.row_drag_enabled = false;
            if let Some(started) = self.row_drag_started.take() {
                lane.start(ui, row, key, started, 0..=count.saturating_sub(1));
            }
            if !lifted && !lane.dragging() && intent.is_some() {
                action = intent;
            }
        }
        if let Some(moved) = lane.moved {
            action = Some(TrackAction::Reorder(moved));
        }
        // The queue took the dragged row over: this list lets go of it.
        if crate::track_drag::handed_over(ui.ctx()) {
            lane.cancel();
        }
        let dragged = lane
            .dragged()
            .and_then(|row| self.view_tracks().get(source(row)).cloned());
        let list = lane.clip();
        let ghost = lane.finish(ui);
        if let Some((from, rect)) = ghost
            && let Some(track) = self.view_tracks().get(source(from)).cloned()
        {
            self.row_drag_lane = true;
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(rect).id_salt("lane-ghost"),
                |ui| {
                    self.track_row(ui, &track, source(from), active, show_date);
                },
            );
            self.row_drag_lane = false;
        }
        // The dragged row can also be carried away to a playlist or the
        // queue; away from the list it shrinks from where it was last drawn.
        let ctx = ui.ctx().clone();
        let carried = crate::track_drag::carried(&ctx);
        match dragged {
            Some(track) => {
                let row = ghost
                    .map(|(_, rect)| rect)
                    .or_else(|| {
                        carried
                            .filter(|carried| carried.reorder)
                            .map(|carried| carried.row)
                    })
                    .unwrap_or(list);
                crate::track_drag::carry(
                    &ctx,
                    crate::track_drag::Carried {
                        track,
                        list,
                        row,
                        reorder: true,
                    },
                );
            }
            None if carried.is_some_and(|carried| carried.reorder) => {
                crate::track_drag::clear(&ctx);
            }
            None => {}
        }
        action
    }

    #[allow(clippy::too_many_arguments)]
    fn clipped_track_rows(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        columns: usize,
        active: bool,
        id: &'static str,
        show_date: track_sort::Extra,
        reorder: bool,
    ) -> Option<TrackAction> {
        if tracks.is_empty() {
            return None;
        }
        let stride = 58.0;
        let rows = tracks.len().div_ceil(columns);
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), rows as f32 * stride - 4.0),
            Sense::hover(),
        );
        let first = ((ui.clip_rect().top() - rect.top()) / stride)
            .floor()
            .max(0.0) as usize;
        let last = (((ui.clip_rect().bottom() - rect.top()) / stride)
            .ceil()
            .max(0.0) as usize
            + 1)
        .min(rows);
        if first >= last {
            return None;
        }
        let mut action = None;
        if reorder && columns == 1 {
            // Rows of the open list itself, so drags find them again.
            ui.scope_builder(
                egui::UiBuilder::new()
                    .id_salt(id)
                    .max_rect(rect)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    action = self.lane_track_rows(
                        ui,
                        id,
                        rect.top(),
                        first..last,
                        rows,
                        &|row| row,
                        active,
                        show_date,
                        &mut |_| {},
                    );
                },
            );
            ui.advance_cursor_after_rect(rect);
            return action;
        }
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(id)
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(rect.left(), rect.top() + first as f32 * stride),
                    rect.max,
                ))
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for row in first..last {
                    let row_id = ui.make_persistent_id(("clipped-track-row", row));
                    ui.scope_builder(egui::UiBuilder::new().id(row_id), |ui| {
                        if columns == 1 {
                            if let Some(intent) =
                                self.track_row(ui, &tracks[row], row, active, show_date)
                            {
                                action = Some(intent);
                            }
                        } else {
                            ui.columns(columns, |uis| {
                                for (column, column_ui) in uis.iter_mut().enumerate() {
                                    let index = row * columns + column;
                                    if let Some(track) = tracks.get(index)
                                        && let Some(intent) = self.track_row(
                                            column_ui,
                                            track,
                                            index,
                                            active,
                                            track_sort::Extra::default(),
                                        )
                                    {
                                        action = Some(intent);
                                    }
                                }
                            });
                        }
                    });
                }
            },
        );
        ui.advance_cursor_after_rect(rect);
        action
    }

    pub fn open_search(&mut self, ctx: &egui::Context, query: Option<String>) {
        let query = query.unwrap_or_else(|| self.search.results_query.clone());
        self.navigate_music(ctx, MusicPage::Search(query));
    }

    pub fn open_home(&mut self, ctx: &egui::Context) {
        self.navigate_music(ctx, MusicPage::Home);
        if !self.home_requested && (self.library.offset > 0 || self.library.exhausted) {
            self.load_home(ctx);
        }
    }

    fn playlist_ready(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.music.is_some())
            && (self.library.offset > 0 || self.library.exhausted)
    }

    fn load_playlists(&mut self, ctx: &egui::Context, refresh: bool) {
        if self.playlist_request.is_some()
            || (!refresh && self.playlists_requested)
            || !self.playlist_ready()
        {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        self.playlists_requested = true;
        self.playlist_error = None;
        self.start_screen_cache(ctx);
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-playlists".into())
            .spawn(move || {
                let result = client
                    .playlists(owner, &worker_cancel)
                    .map_err(|error| client.confirm_expired(owner, error));
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.playlist_request = Some(PlaylistRequest {
                    owner,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.playlist_error = Some(WebAudioError::Network),
        }
    }

    fn poll_playlists(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.playlist_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        let request = self
            .playlist_request
            .take()
            .expect("Active playlist request");
        if request.canceled.load(Ordering::Acquire)
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        match result {
            Ok(playlists) => {
                self.editable_playlists = playlists
                    .iter()
                    .filter(|playlist| playlist.can_add_tracks)
                    .map(|playlist| playlist.album.clone())
                    .collect();
                self.playlist_items = playlists
                    .into_iter()
                    .map(|playlist| playlist_ui::PlaylistItem {
                        kind: playlist.kind,
                        release: playlist.release,
                        reference: playlist.album,
                        subtitle: playlist.byline,
                        can_edit: playlist.can_add_tracks,
                        pinned: false,
                    })
                    .collect();
                self.remember_playlist_order();
                self.sync_playlist_pins();
                self.playlist_error = None;
                self.save_library_cache();
            }
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount),
            ) => {
                self.disconnect_session("playlists", error);
            }
            Err(WebAudioError::Canceled) => {}
            Err(error) => self.playlist_error = Some(error),
        }
        ctx.request_repaint();
    }

    fn playlist_create_window(&mut self, ctx: &egui::Context) {
        let Some(form) = &mut self.playlist_create_form else {
            return;
        };
        let error = form.error.as_ref().map(|error| {
            if *error == WebAudioError::Rejected {
                self.language
                    .text(
                        "VK не разрешил создать плейлист.",
                        "VK did not allow this playlist to be created.",
                    )
                    .into()
            } else {
                error.localized(self.language)
            }
        });
        let action = playlist_create_ui::show(
            ctx,
            playlist_create_ui::View {
                language: self.language,
                name: &mut form.name,
                creating: self.playlist_create_request.is_some(),
                error: error.as_deref(),
                focus_name: form.focus_name,
            },
        );
        form.focus_name = false;
        match action {
            Some(playlist_create_ui::Action::Cancel) => self.playlist_create_form = None,
            Some(playlist_create_ui::Action::Submit) => self.create_playlist(ctx),
            None => {}
        }
    }

    fn create_playlist(&mut self, ctx: &egui::Context) {
        if self.playlist_create_request.is_some() {
            return;
        }
        let Some(form) = &mut self.playlist_create_form else {
            return;
        };
        let title = form.name.trim().to_owned();
        if title.is_empty()
            || title.chars().count() > crate::web_audio::PLAYLIST_TITLE_MAX_CHARS
            || title.chars().any(char::is_control)
        {
            return;
        }
        let Some((owner, client)) = self
            .session
            .as_ref()
            .and_then(|session| {
                session
                    .music
                    .clone()
                    .map(|client| (session.profile.id, client))
            })
            .filter(|_| !self.demo)
        else {
            form.error = Some(WebAudioError::NoSession);
            return;
        };
        form.error = None;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-playlist-create".into())
            .spawn(move || {
                let result = client.create_playlist(owner, &title, &worker_cancel);
                let _ = sender.send(result);
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.playlist_create_request = Some(PlaylistCreateRequest {
                    owner,
                    canceled,
                    receiver,
                });
            }
            Err(_) => form.error = Some(WebAudioError::Network),
        }
    }

    fn poll_playlist_create(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.playlist_create_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        let request = self
            .playlist_create_request
            .take()
            .expect("Active playlist creation");
        if request.canceled.load(Ordering::Acquire)
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        match result {
            Ok(playlist) => {
                let reference = playlist.album;
                self.playlist_create_form = None;
                // A read begun before creation must not replace the new entry.
                self.playlist_request = None;
                self.playlist_items.retain(|item| {
                    item.reference.owner_id != reference.owner_id
                        || item.reference.id != reference.id
                });
                if playlist.can_add_tracks {
                    self.editable_playlists.retain(|item| {
                        item.owner_id != reference.owner_id || item.id != reference.id
                    });
                    self.editable_playlists.insert(0, reference.clone());
                }
                self.playlist_items.insert(
                    0,
                    playlist_ui::PlaylistItem {
                        kind: playlist.kind,
                        release: playlist.release,
                        reference: reference.clone(),
                        subtitle: playlist.byline,
                        can_edit: playlist.can_add_tracks,
                        pinned: false,
                    },
                );
                self.sync_playlist_pins();
                self.playlists_requested = true;
                self.playlist_error = None;
                self.load_playlists(ctx, true);
                self.navigate_music(ctx, MusicPage::Playlist(reference));
                self.track_menu_notice = Some((
                    self.language
                        .text("Плейлист создан", "Playlist created")
                        .into(),
                    Instant::now() + Duration::from_secs(3),
                ));
            }
            Err(WebAudioError::Canceled) => {}
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount),
            ) => {
                self.disconnect_session("playlist_create", error);
            }
            Err(error) => {
                if let Some(form) = &mut self.playlist_create_form {
                    form.error = Some(error);
                }
            }
        }
        ctx.request_repaint();
    }

    fn load_home(&mut self, ctx: &egui::Context) {
        if self.home_request.is_some() {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        self.home_requested = true;
        self.home_error = None;
        self.start_screen_cache(ctx);
        self.load_home_catalog(ctx, client.clone(), owner);
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-home".into())
            .spawn(move || {
                let result = client
                    .home(owner, &worker_cancel)
                    .map(HomeReply::Catalog)
                    .map_err(|error| client.confirm_expired(owner, error));
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.home_request = Some(HomeRequest {
                    owner,
                    collection: None,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.home_error = Some(WebAudioError::Network),
        }
    }

    fn open_collection(&mut self, ctx: &egui::Context, id: String, reload: bool) {
        self.home_autoplay = None;
        if !self.home_sources.iter().any(|source| source.id == id) {
            return;
        }
        self.navigate_music(ctx, MusicPage::Collection(id.clone()));
        self.home_error = None;
        if !reload
            && self
                .home_collections
                .iter()
                .any(|collection| collection.id == id && !collection.tracks.is_empty())
        {
            return;
        }
        self.load_collection_tracks(ctx, id);
    }

    /// Which album or playlist is current or loading, for cover play buttons.
    fn cover_playback(&self) -> crate::cover_play::Playback {
        let active = self
            .queue_origin
            .as_deref()
            .filter(|_| !self.mix_active && self.playing.is_some())
            .and_then(|origin| {
                origin
                    .strip_prefix("album:")
                    .or_else(|| origin.strip_prefix("playlist:"))
            })
            .and_then(|key| key.split_once('_'))
            .and_then(|(owner, id)| Some((owner.parse().ok()?, id.parse().ok()?)));
        crate::cover_play::Playback {
            pending: self.playlist_controls.pending_play(),
            active,
            audible: self.shows_pause(),
        }
    }

    /// The sidebar's covers: VK's collections, and the local files' row
    /// while its queue plays.
    fn sidebar_playback(&self) -> crate::cover_play::Playback {
        let mut playback = self.cover_playback();
        if playback.active.is_none()
            && !self.mix_active
            && self.playing.is_some()
            && self.queue_origin.as_deref() == Some("local")
        {
            playback.active = Some(playlist_ui::LOCAL_FILES);
        }
        playback
    }

    /// A cover's play button: toggle the current collection, or start it in
    /// the background without leaving the page.
    fn play_cover(&mut self, ctx: &egui::Context, reference: AlbumRef, page: MusicPage) {
        let key = (reference.owner_id, reference.id);
        if self.cover_playback().active == Some(key) {
            self.toggle_playback(ctx);
        } else {
            self.play_collection(ctx, reference, page, false);
        }
    }

    /// Home's play button: start the collection, or toggle it when it is the
    /// current queue. Missing tracks load in place; it never opens the page.
    fn play_home_collection(&mut self, ctx: &egui::Context, id: String) {
        let origin = format!("collection:{id}");
        if !self.mix_active
            && self.playing.is_some()
            && self.queue_origin.as_deref() == Some(origin.as_str())
        {
            self.toggle_playback(ctx);
            return;
        }
        self.leave_mix();
        let tracks = self
            .home_collections
            .iter()
            .find(|collection| collection.id == id)
            .map(|collection| collection.tracks.clone())
            .unwrap_or_default();
        if !tracks.is_empty() {
            self.start_queue_from(ctx, tracks, origin);
        } else {
            self.home_error = None;
            self.load_collection_tracks(ctx, id.clone());
            if self.home_request.is_some() {
                self.home_autoplay = Some(id);
                self.advance_on_load = false;
            }
        }
    }

    /// Fetch a Home collection's tracks in the background, wherever the user is.
    fn load_collection_tracks(&mut self, ctx: &egui::Context, id: String) {
        let Some(source) = self
            .home_sources
            .iter()
            .find(|source| source.id == id)
            .cloned()
        else {
            return;
        };
        self.home_request = None;
        let Some(session) = &self.session else {
            return;
        };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        let request_id = id.clone();
        match thread::Builder::new()
            .name("vk-home-playlist".into())
            .spawn(move || {
                let result = client
                    .playlist_tracks(owner, &source, &worker_cancel)
                    .map(|tracks| HomeReply::Tracks(id, tracks))
                    .map_err(|error| client.confirm_expired(owner, error));
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.home_request = Some(HomeRequest {
                    owner,
                    collection: Some(request_id),
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.home_error = Some(WebAudioError::Network),
        }
    }

    fn load_home_catalog(
        &mut self,
        ctx: &egui::Context,
        client: crate::web_audio::WebAudioClient,
        owner: i64,
    ) {
        if self.catalog_request.is_some() {
            return;
        }
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-home-catalog".into())
            .spawn(move || {
                let _ = sender.send(client.home_catalog(owner, &worker_cancel));
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.catalog_request = Some(CatalogRequest {
                owner,
                canceled,
                receiver,
            });
        }
    }

    /// Optional blocks: a failed catalog keeps the legacy Home as it is.
    fn poll_home_catalog(&mut self) {
        let Some(request) = &self.catalog_request else {
            return;
        };
        let owner = request.owner;
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        self.catalog_request = None;
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        if let Ok(catalog) = result {
            self.home_catalog = catalog;
            self.rebuild_home_collections();
            self.save_home_cache();
        }
    }

    /// The legacy Home repeats VK's genre and mood tiles as large playlist
    /// cards; Home shows those tiles as compact chips instead. Tracks already
    /// loaded into a card are kept.
    fn rebuild_home_collections(&mut self) {
        let chips: HashSet<&str> = self
            .home_catalog
            .genres
            .iter()
            .chain(&self.home_catalog.moods)
            .map(|tile| tile.title.as_str())
            .collect();
        let previous = std::mem::take(&mut self.home_collections);
        self.home_collections = self
            .home_sources
            .iter()
            .filter(|source| !chips.contains(source.title.as_str()))
            .map(|source| home_ui::Collection {
                id: source.id.clone(),
                title: source.title.clone(),
                subtitle: source.subtitle.clone(),
                cover_url: source.cover_url.clone(),
                tracks: previous
                    .iter()
                    .find(|collection| collection.id == source.id && !collection.tracks.is_empty())
                    .map_or_else(
                        || source.tracks.clone(),
                        |collection| collection.tracks.clone(),
                    ),
            })
            .collect();
    }

    fn poll_home(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.home_request else {
            return;
        };
        let owner = request.owner;
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        self.home_request = None;
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        if result.is_ok() {
            self.track_view_cache.invalidate();
        }
        match result {
            Ok(HomeReply::Catalog(sources)) => {
                self.home_sources = sources;
                self.rebuild_home_collections();
                self.home_error = None;
                self.save_home_cache();
            }
            Ok(HomeReply::Tracks(id, tracks)) => {
                let autoplay = self
                    .home_autoplay
                    .take()
                    .is_some_and(|pending| pending == id);
                if let Some(collection) = self
                    .home_collections
                    .iter_mut()
                    .find(|collection| collection.id == id)
                {
                    collection.tracks = tracks.clone();
                }
                self.home_error = None;
                if autoplay {
                    self.start_queue_from(ctx, tracks, format!("collection:{id}"));
                }
            }
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount),
            ) => {
                self.disconnect_session("home", error);
            }
            Err(WebAudioError::Canceled) => {}
            Err(error) => {
                self.home_autoplay = None;
                self.home_error = Some(error);
            }
        }
        ctx.request_repaint();
    }

    fn owned_library_key(&self, track: &Track) -> Option<(i64, i64)> {
        let owner = self.session.as_ref()?.profile.id;
        if self.removed_from_library.contains(&track.key())
            || track
                .library_source_key
                .is_some_and(|key| self.removed_from_library.contains(&key))
        {
            return None;
        }
        self.like_aliases
            .get(&track.key())
            .copied()
            .or_else(|| {
                self.track_view_cache
                    .library_key(&self.library.tracks, track, owner)
            })
            .filter(|key| key.0 == owner)
    }

    fn track_is_liked(&self, track: &Track) -> bool {
        // A local file is saved on this computer, not in VK.
        if crate::local_music::is_local(track) {
            return self.local_liked(track.key());
        }
        let Some(session) = &self.session else {
            return false;
        };
        if self.removed_from_library.contains(&track.key())
            || track
                .library_source_key
                .is_some_and(|key| self.removed_from_library.contains(&key))
        {
            return false;
        }
        track
            .library_liked
            .unwrap_or(track.owner_id == session.profile.id)
            || self.owned_library_key(track).is_some()
    }

    fn like_button(&self, ui: &mut egui::Ui, track: &Track) -> egui::Response {
        let liked = self.track_is_liked(track);
        let pending = self.like_request.as_ref().is_some_and(|request| {
            request.source.key() == track.key()
                || request.source.library_source_key == Some(track.key())
                || track.library_source_key == Some(request.source.key())
        });
        let response = icons::heart_button(
            ui,
            self.language.text(
                if liked {
                    "Убрать из моей музыки"
                } else {
                    "Добавить в мою музыку"
                },
                if liked {
                    "Remove from My music"
                } else {
                    "Add to My music"
                },
            ),
            !self.demo
                && (crate::local_music::is_local(track)
                    || (self.vk_connected()
                        && self.like_request.is_none()
                        && self.playlist_add_request.is_none())),
            liked,
            pending,
            // Asked by the user a moment ago: this heart pulses as it fills.
            self.like_asked.is_some_and(|(key, at)| {
                (track.key() == key || track.library_source_key == Some(key))
                    && at.elapsed() < Duration::from_secs(30)
            }),
        );
        release_pointer_focus(&response);
        response
    }

    fn dislike_button(&self, ui: &mut egui::Ui, track: &Track) -> egui::Response {
        let disliked = self.disliked.contains(&track.key());
        let response = icons::track_button(
            ui,
            if disliked {
                Icon::DislikeFilled
            } else {
                Icon::Dislike
            },
            if disliked {
                self.language
                    .text("Убрать из «Не нравится»", "Remove dislike")
            } else {
                self.language.text("Не нравится", "Dislike")
            },
            !self.demo
                && self.vk_connected()
                && self.dislike_request.is_none()
                && track.unavailable != Some(true),
            disliked,
            self.dislike_request
                .as_ref()
                .is_some_and(|request| request.key == track.key()),
        );
        release_pointer_focus(&response);
        response
    }

    fn track_mix_button(&self, ui: &mut egui::Ui) -> egui::Response {
        let response = icons::track_button(
            ui,
            Icon::Radio,
            self.language.text("Микс по треку", "Go to track mix"),
            !self.demo && self.vk_connected(),
            false,
            false,
        );
        release_pointer_focus(&response);
        response
    }

    /// Mark or unmark VK's "Не нравится" for a track. Like VK's player, a
    /// disliked track that is playing is skipped.
    fn toggle_dislike(&mut self, ctx: &egui::Context, track: &Track) {
        if self.demo
            || self.dislike_request.is_some()
            || !self.vk_connected()
            || crate::local_music::is_local(track)
        {
            return;
        }
        let Some((owner, client)) = self
            .session
            .as_ref()
            .and_then(|session| Some((session.profile.id, session.music.clone()?)))
        else {
            return;
        };
        let key = track.key();
        let dislike = !self.disliked.contains(&key);
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-dislike".into())
            .spawn(move || {
                let canceled = AtomicBool::new(false);
                let _ = sender.send(client.set_dislike(owner, key, dislike, &canceled));
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.dislike_request = Some(DislikeRequest {
                    owner,
                    key,
                    dislike,
                    receiver,
                });
            }
            Err(_) => self.track_menu_error = Some(WebAudioError::Network),
        }
    }

    fn poll_dislike(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.dislike_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        let DislikeRequest {
            owner,
            key,
            dislike,
            ..
        } = self.dislike_request.take().unwrap();
        if self.session.as_ref().map(|session| session.profile.id) != Some(owner) {
            return;
        }
        match result {
            Ok(()) => {
                let text = if dislike {
                    self.disliked.insert(key);
                    self.language
                        .text("Отмечено «Не нравится»", "Marked as disliked")
                } else {
                    self.disliked.remove(&key);
                    self.language
                        .text("Убрано из «Не нравится»", "Dislike removed")
                };
                self.track_menu_notice =
                    Some((text.into(), Instant::now() + Duration::from_secs(3)));
                if dislike
                    && self
                        .playing
                        .as_ref()
                        .is_some_and(|track| track.key() == key)
                {
                    self.advance_track(ctx, false);
                }
            }
            Err(error) => self.track_menu_error = Some(error),
        }
    }

    fn toggle_like(&mut self, ctx: &egui::Context, source: Track) {
        // Its hearts pulse when it turns liked (not when it is removed).
        if !self.track_is_liked(&source) {
            self.like_asked = Some((source.key(), Instant::now()));
        }
        if crate::local_music::is_local(&source) {
            self.toggle_local_like(ctx, &source);
            return;
        }
        if self.demo
            || self.like_request.is_some()
            || self.playlist_add_request.is_some()
            || !self.vk_connected()
        {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let liked = self.track_is_liked(&source);
        let owned = self
            .owned_library_key(&source)
            .or_else(|| (source.owner_id == owner).then_some(source.key()));
        let source_key = source.key();
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker_ctx = self.repaint_target.with_context(ctx);
        self.like_error = None;
        match thread::Builder::new()
            .name("vk-library-action".into())
            .spawn(move || {
                let result = if liked {
                    if let Some(owned) = owned {
                        client.remove_from_library(owner, owned, &worker_cancel)
                    } else {
                        client.remove_source_from_library(owner, source_key, &worker_cancel)
                    }
                    .map(LibraryChange::Removed)
                } else if source_key.0 == owner {
                    client
                        .restore_to_library(owner, source_key, &worker_cancel)
                        .map(LibraryChange::Added)
                } else {
                    // Foreign search results can omit membership. Confirm it
                    // before adding, so a stale outline cannot create a copy.
                    client
                        .track_metadata(owner, source_key, &worker_cancel)
                        .and_then(|fresh| {
                            if fresh.library_liked == Some(true) {
                                Ok(LibraryChange::AlreadyAdded)
                            } else {
                                client
                                    .add_to_library(owner, source_key, &worker_cancel)
                                    .map(LibraryChange::Added)
                            }
                        })
                };
                let _ = sender.send(result);
                worker_ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.like_request = Some(LikeRequest {
                    owner,
                    source,
                    restore_index: None,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.like_error = Some(WebAudioError::Network),
        }
    }

    fn update_known_tracks(&mut self, mut update: impl FnMut(&mut Track)) {
        self.track_view_cache.invalidate();
        for track in self
            .library
            .tracks
            .iter_mut()
            .chain(self.recent.iter_mut())
            .chain(self.play_queue.iter_mut().flatten())
            .chain(self.queued_tracks.values_mut())
            .chain(self.playing.iter_mut())
            .chain(
                self.home_collections
                    .iter_mut()
                    .flat_map(|collection| &mut collection.tracks),
            )
        {
            update(track);
        }
        for page in self.details.values_mut() {
            let tracks = match Arc::make_mut(page) {
                DetailPage::Artist(page) => &mut page.tracks,
                DetailPage::Album(page) | DetailPage::Playlist(page) => &mut page.tracks,
                DetailPage::Owner(_) => continue,
            };
            for track in tracks {
                update(track);
            }
        }
        for track in self
            .artist_popular
            .values_mut()
            .flat_map(|cached| &mut cached.tracks)
        {
            update(track);
        }
        for result in self
            .search
            .results
            .iter_mut()
            .chain(self.search.cache.values_mut())
        {
            for track in &mut Arc::make_mut(result).tracks {
                update(track);
            }
        }
    }

    fn reconcile_library_removals(&mut self) {
        self.track_view_cache.invalidate();
        // Offset counts VK rows, including removed rows returned by an older
        // request. Only the fresh prefix is adjusted when hiding those rows.
        let mut index = 0;
        let mut removed_prefix = 0;
        self.library.tracks.retain(|track| {
            let remove = self.removed_from_library.contains(&track.key())
                || track
                    .library_source_key
                    .is_some_and(|key| self.removed_from_library.contains(&key));
            if remove && index < self.library.fresh_prefix {
                removed_prefix += 1;
            }
            index += 1;
            !remove
        });
        self.library.fresh_prefix = self.library.fresh_prefix.saturating_sub(removed_prefix);
    }

    fn apply_library_change(&mut self, ctx: &egui::Context, source: &Track, change: LibraryChange) {
        let mut identities = HashSet::from([source.key()]);
        identities.extend(source.library_source_key);
        match change {
            LibraryChange::AlreadyAdded => {
                self.update_known_tracks(|track| {
                    if identities.contains(&track.key())
                        || track
                            .library_source_key
                            .is_some_and(|key| identities.contains(&key))
                    {
                        track.library_liked = Some(true);
                    }
                });
            }
            LibraryChange::Added(owned) => {
                identities.insert(owned);
                for key in &identities {
                    self.like_aliases.insert(*key, owned);
                    self.removed_from_library.remove(key);
                }
                let confirmed_source = source
                    .library_source_key
                    .or_else(|| (source.key() != owned).then_some(source.key()));
                if let Some(saved) = self
                    .library
                    .tracks
                    .iter_mut()
                    .find(|track| track.key() == owned)
                {
                    saved.library_source_key = confirmed_source;
                } else {
                    let mut saved = source.clone();
                    saved.owner_id = owned.0;
                    saved.id = owned.1;
                    saved.url = None;
                    // The source's date is its release or when it joined
                    // another list; this copy was added to My music now.
                    saved.added = Some(chrono::Utc::now().timestamp());
                    saved.library_liked = Some(true);
                    saved.library_source_key = confirmed_source;
                    saved.release_key = source
                        .release_key
                        .or_else(|| (source.key() != owned).then_some(source.key()));
                    self.library.tracks.insert(0, saved);
                    self.library.fresh_prefix += 1;
                }
                self.update_known_tracks(|track| {
                    if identities.contains(&track.key())
                        || track
                            .library_source_key
                            .is_some_and(|key| identities.contains(&key))
                    {
                        track.library_liked = Some(true);
                    }
                });
            }
            LibraryChange::Removed(owned) => {
                identities.extend(owned);
                if let Some(key) = self.owned_library_key(source) {
                    identities.insert(key);
                }
                for track in &self.library.tracks {
                    if identities.contains(&track.key()) {
                        identities.extend(track.library_source_key);
                    }
                }
                for (alias, saved) in &self.like_aliases {
                    if identities.contains(saved) {
                        identities.insert(*alias);
                    }
                }
                // Keep the active source independent of membership edits. In
                // particular, removing the playing track must not lose its
                // position or prevent Next from reaching the following track.
                if self.play_queue.is_none() && self.playing.is_some() {
                    self.play_queue = Some(self.library.tracks.clone());
                    self.queue_origin = Some("library".into());
                }
                self.removed_from_library.extend(identities.iter().copied());
                self.like_aliases.retain(|alias, owned| {
                    !identities.contains(alias) && !identities.contains(owned)
                });
                self.update_known_tracks(|track| {
                    if identities.contains(&track.key())
                        || track
                            .library_source_key
                            .is_some_and(|key| identities.contains(&key))
                    {
                        track.library_liked = Some(false);
                    }
                });
                self.reconcile_library_removals();
            }
        }
        self.save_library(ctx);
        self.save_recent(ctx);
        self.synchronize_order();
        // Membership edits can invalidate VK's opaque catalog continuation.
        // Rebase it after an older page finishes, keeping the visible cache.
        self.library_refresh_due = true;
    }

    fn poll_like(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.like_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        let request = self.like_request.take().expect("Active library action");
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        match result {
            Ok(change) => {
                let undo = match &change {
                    LibraryChange::Removed(owned) => {
                        self.removal_undo(request.owner, &request.source, owned)
                    }
                    LibraryChange::Added(owned) => {
                        if let Some(index) = request.restore_index {
                            self.reinsert_library_row(&request.source, *owned, index);
                        }
                        None
                    }
                    LibraryChange::AlreadyAdded => None,
                };
                self.apply_library_change(ctx, &request.source, change);
                if let Some(undo) = undo {
                    self.track_menu_notice = Some((
                        self.language
                            .text("Трек удалён из моей музыки", "Removed from My music")
                            .into(),
                        undo.until,
                    ));
                    self.library_undo = Some(undo);
                }
            }
            Err(WebAudioError::Canceled) => {}
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount),
            ) => {
                self.disconnect_session("like", error);
            }
            Err(error) => self.like_error = Some(error),
        }
        ctx.request_repaint();
    }

    /// The owned row a removal deleted, so its notice can restore it. VK
    /// restores only the account's own copy.
    fn removal_undo(
        &self,
        owner: i64,
        source: &Track,
        owned: &[(i64, i64)],
    ) -> Option<LibraryUndo> {
        let mut identities: HashSet<_> = owned.iter().copied().collect();
        identities.insert(source.key());
        identities.extend(source.library_source_key);
        identities.extend(self.owned_library_key(source));
        let (index, row) = match self
            .library
            .tracks
            .iter()
            .position(|track| track.owner_id == owner && identities.contains(&track.key()))
        {
            Some(index) => (Some(index), self.library.tracks[index].clone()),
            None => {
                let key = owned
                    .iter()
                    .copied()
                    .chain(self.owned_library_key(source))
                    .chain(std::iter::once(source.key()))
                    .find(|key| key.0 == owner)?;
                let mut row = source.clone();
                if row.key() != key {
                    row.library_source_key = row.library_source_key.or(Some(source.key()));
                }
                (row.owner_id, row.id) = key;
                row.url = None;
                (None, row)
            }
        };
        Some(LibraryUndo {
            owner,
            row,
            index,
            until: Instant::now() + Duration::from_secs(5),
        })
    }

    /// An undone removal returns to its old place instead of the top.
    fn reinsert_library_row(&mut self, row: &Track, owned: (i64, i64), index: usize) {
        if self.library.tracks.iter().any(|track| track.key() == owned) {
            return;
        }
        let mut row = row.clone();
        (row.owner_id, row.id) = owned;
        row.library_liked = Some(true);
        let index = index.min(self.library.tracks.len());
        if index <= self.library.fresh_prefix {
            self.library.fresh_prefix += 1;
        }
        self.library.tracks.insert(index, row);
        self.track_view_cache.invalidate();
    }

    /// "Undo" in the removal notice: VK restores the deleted copy.
    fn undo_library_removal(&mut self, ctx: &egui::Context) {
        let Some(undo) = self.library_undo.take() else {
            return;
        };
        if self.demo
            || self.like_request.is_some()
            || self.playlist_add_request.is_some()
            || !self.search_ready()
        {
            return;
        }
        let Some(session) = &self.session else { return };
        if session.profile.id != undo.owner {
            return;
        }
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = undo.owner;
        let key = undo.row.key();
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker_ctx = self.repaint_target.with_context(ctx);
        self.like_error = None;
        match thread::Builder::new()
            .name("vk-library-restore".into())
            .spawn(move || {
                let result = client
                    .restore_to_library(owner, key, &worker_cancel)
                    .map(LibraryChange::Added);
                let _ = sender.send(result);
                worker_ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.like_request = Some(LikeRequest {
                    owner,
                    source: undo.row,
                    restore_index: Some(undo.index.unwrap_or(0)),
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.like_error = Some(WebAudioError::Network),
        }
    }

    /// In fullscreen lyrics every track that starts playing, by hand or on
    /// its own, gets its metadata once more, even if fetched before: the
    /// queue's copy may have only a list row's small cover, and the large
    /// album cover comes with the metadata.
    fn fullscreen_metadata_key(&mut self) -> Option<(i64, i64)> {
        if !self.lyrics.fullscreen {
            self.fullscreen_metadata = None;
            return None;
        }
        let key = self.playing.as_ref().map(Track::key)?;
        if self.fullscreen_metadata == Some(key) {
            return None;
        }
        self.metadata_attempted.remove(&key);
        Some(key)
    }

    /// `background`: a fill for rows on screen or dates, paced behind what
    /// the user is waiting for (`vk_pace`); the playing track's own is not.
    fn hydrate_metadata(&mut self, ctx: &egui::Context, keys: Vec<(i64, i64)>, background: bool) {
        if self.demo || self.metadata_request.is_some() {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let mut unique = HashSet::new();
        let keys: Vec<_> = keys
            .into_iter()
            // Local tracks are not VK's to describe.
            .filter(|key| {
                !crate::local_music::is_local_key(*key)
                    && !self.metadata_attempted.contains(key)
                    && unique.insert(*key)
            })
            .take(100)
            .collect();
        if keys.is_empty() {
            return;
        }
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.metadata_attempted.extend(keys.iter().copied());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-track-metadata".into())
            .spawn(move || {
                let fetch = || client.tracks_metadata(owner, &keys, &worker_cancel);
                let result = if background {
                    crate::vk_pace::background(fetch)
                } else {
                    fetch()
                };
                let _ = sender.send(result);
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.metadata_request = Some(MetadataRequest {
                owner,
                canceled,
                receiver,
            });
        }
    }

    /// My music comes from VK's website without dates. While it is open,
    /// fill them 100 tracks at a time from the API, which reports when the
    /// account's own copy was added; this enables "Date added".
    fn hydrate_library_dates(&mut self, ctx: &egui::Context) {
        if self.demo || self.metadata_request.is_some() || self.settings_open {
            return;
        }
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        // My music, or an own playlist: its own copies' dates come the same way.
        let tracks: &[Track] = if self.page == MusicPage::Library {
            &self.library.tracks
        } else if self.own_playlist().is_some() {
            self.view_tracks()
        } else {
            return;
        };
        let keys: Vec<_> = tracks
            .iter()
            .filter(|track| {
                track.added.is_none()
                    && track.owner_id == owner
                    && !self.metadata_attempted.contains(&track.key())
            })
            .map(Track::key)
            .take(100)
            .collect();
        if !keys.is_empty() {
            self.hydrate_metadata(ctx, keys, true);
        }
    }

    fn poll_metadata(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.metadata_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        let request = self
            .metadata_request
            .take()
            .expect("Active metadata request");
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        let fresh = match result {
            Ok(tracks) => tracks,
            Err(error @ WebAudioError::WrongAccount) => {
                self.reset();
                self.auth_error = Some(UiError::Music(error));
                return;
            }
            Err(_) => return,
        };
        let fresh: HashMap<_, _> = fresh
            .into_iter()
            .map(|track| (track.key(), track))
            .collect();
        // What the playing track's metadata says of its album cover: the
        // fullscreen cover is that one, large.
        if let Some(metadata) = self
            .playing
            .as_ref()
            .and_then(|track| fresh.get(&track.key()))
        {
            let album = match &metadata.album {
                Some(album) if album.cover_url.is_some() => "album with a cover",
                Some(_) => "album without a cover",
                None => "no album",
            };
            crate::diagnostics::event("metadata", &format!("playing track: {album}"));
        }
        self.track_view_cache.invalidate();
        let removed = &self.removed_from_library;
        let added = &self.like_aliases;
        // `library`: a My music row, whose own copy's VK date outranks any
        // date it brought from elsewhere. A playlist row keeps its own date.
        let enrich = |track: &mut Track, library: bool| {
            let Some(metadata) = fresh.get(&track.key()) else {
                return false;
            };
            let mut changed = false;
            if !metadata.artists.is_empty() && metadata.artists != track.artists {
                track.artists = metadata.artists.clone();
                changed = true;
            }
            if metadata.subtitle.is_some() && metadata.subtitle != track.subtitle {
                track.subtitle = metadata.subtitle.clone();
                changed = true;
            }
            if metadata.unavailable.is_some() && metadata.unavailable != track.unavailable {
                track.unavailable = metadata.unavailable;
                changed = true;
            }
            if metadata.album.is_some() && metadata.album != track.album {
                track.album = metadata.album.clone();
                changed = true;
            }
            if track.release_key.is_none() && metadata.release_key.is_some() {
                track.release_key = metadata.release_key;
                changed = true;
            }
            if let Some(native_liked) = metadata.library_liked {
                let liked = if removed.contains(&track.key())
                    || track
                        .library_source_key
                        .is_some_and(|key| removed.contains(&key))
                {
                    false
                } else if added.contains_key(&track.key())
                    || track
                        .library_source_key
                        .is_some_and(|key| added.contains_key(&key))
                {
                    true
                } else {
                    native_liked
                };
                if track.library_liked != Some(liked) {
                    track.library_liked = Some(liked);
                    changed = true;
                }
            }
            if track.cover_url.is_none() && metadata.cover_url.is_some() {
                track.cover_url = metadata.cover_url.clone();
                changed = true;
            }
            // An own copy's VK date is when it was added to My music.
            if metadata.added.is_some()
                && metadata.added != track.added
                && (library || track.added.is_none())
                && track.owner_id == request.owner
            {
                track.added = metadata.added;
                changed = true;
            }
            changed
        };
        let mut library_changed = false;
        for track in &mut self.library.tracks {
            library_changed |= enrich(track, true);
        }
        for track in self
            .recent
            .iter_mut()
            .chain(self.play_queue.iter_mut().flatten())
            .chain(self.queued_tracks.values_mut())
            .chain(self.playing.iter_mut())
        {
            enrich(track, false);
        }
        for track in self
            .home_collections
            .iter_mut()
            .flat_map(|collection| &mut collection.tracks)
        {
            enrich(track, false);
        }
        for page in self.details.values_mut() {
            let tracks = match Arc::make_mut(page) {
                DetailPage::Artist(page) => &mut page.tracks,
                DetailPage::Album(page) | DetailPage::Playlist(page) => &mut page.tracks,
                DetailPage::Owner(_) => continue,
            };
            for track in tracks {
                enrich(track, false);
            }
        }
        for track in self
            .artist_popular
            .values_mut()
            .flat_map(|cached| &mut cached.tracks)
        {
            enrich(track, false);
        }
        for result in self
            .search
            .results
            .iter_mut()
            .chain(self.search.cache.values_mut())
        {
            for track in &mut Arc::make_mut(result).tracks {
                enrich(track, false);
            }
        }
        if library_changed {
            self.save_library(ctx);
        }
        self.apply_playlist_dates();
        ctx.request_repaint();
    }

    fn ensure_detail(&mut self, ctx: &egui::Context, reload: bool) {
        let Some(key) = self.page.data_key() else {
            self.detail_request = None;
            self.detail_error = None;
            return;
        };
        // An artist page left before its discography finished (its request
        // dropped for the next page's) is loaded again: kept as it was, its
        // discography would spin for ever.
        let complete = self.details.get(&key).is_some_and(
            |page| !matches!(page.as_ref(), DetailPage::Artist(artist) if artist.releases_pending),
        );
        if !reload
            && (complete
                || self
                    .detail_request
                    .as_ref()
                    .is_some_and(|request| request.key == key))
        {
            return;
        }
        self.detail_request = None;
        self.detail_error = None;
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let Some(page) = self.page.data_page() else {
            return;
        };
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        // Two slots: an artist page arrives first without its full discography.
        let (sender, receiver) = mpsc::sync_channel(2);
        let ctx = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-artist-album".into())
            .spawn(move || {
                let result = match page {
                    MusicPage::Artist(artist) => client
                        .artist_page_progressive(owner, &artist, &worker_cancel, |first| {
                            let _ = sender.try_send(Ok(DetailPage::Artist(first)));
                            ctx.request_repaint();
                        })
                        .map(DetailPage::Artist),
                    MusicPage::Album(album) => client
                        .album_page(owner, &album, &worker_cancel)
                        .map(DetailPage::Album),
                    MusicPage::Playlist(playlist) => client
                        .collection_page(owner, &playlist, &worker_cancel)
                        .map(|(page, kind)| match kind {
                            crate::web_audio::CollectionKind::Album => DetailPage::Album(page),
                            crate::web_audio::CollectionKind::Playlist => {
                                DetailPage::Playlist(page)
                            }
                        }),
                    MusicPage::Owner(creator) => client
                        .owner_page(owner, &creator, 0, &worker_cancel)
                        .map(DetailPage::Owner),
                    MusicPage::TrackAlbum(key, _) => client
                        .track_metadata(owner, key, &worker_cancel)
                        .and_then(|track| track.album.ok_or(WebAudioError::NoAlbum))
                        .and_then(|album| client.album_page(owner, &album, &worker_cancel))
                        .map(DetailPage::Album),
                    _ => Err(WebAudioError::Canceled),
                };
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.detail_request = Some(DetailRequest {
                    owner,
                    key,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.detail_error = Some(WebAudioError::Network),
        }
    }

    fn poll_detail(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.detail_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        // A partial artist page keeps the request open for its discography.
        let partial = matches!(&result, Ok(DetailPage::Artist(page)) if page.releases_pending);
        let (owner, mut key, canceled) = (
            request.owner,
            request.key.clone(),
            request.canceled.load(Ordering::Acquire),
        );
        if !partial {
            self.detail_request = None;
        }
        if canceled
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        if self.page.data_key().as_deref() != Some(key.as_str()) {
            return;
        }
        // An artist opened by name becomes the artist VK matched, so its
        // follow state, history and later reloads use the canonical ID.
        if let (MusicPage::Artist(reference), Ok(DetailPage::Artist(found))) = (&self.page, &result)
            && reference.id.is_empty()
            && crate::model::valid_artist_id(&found.artist.id)
        {
            self.page = MusicPage::Artist(found.artist.clone());
            key = self.page.detail_key().unwrap_or(key);
            if let Some(request) = &mut self.detail_request {
                request.key = key.clone();
            }
        }
        // A `/music/playlist/` link can lead to an album or single: show it
        // as VK describes it.
        if let (MusicPage::Playlist(reference), Ok(DetailPage::Album(_))) = (&self.page, &result) {
            self.page = MusicPage::Album(reference.clone());
            key = self.page.detail_key().unwrap_or(key);
        }
        match result {
            Ok(mut page) => {
                if let DetailPage::Owner(batch) = &mut page {
                    if batch.offset > 0 {
                        if let Some(cached) = self.details.get_mut(&key)
                            && let DetailPage::Owner(cached) = Arc::make_mut(cached)
                        {
                            cached.append(batch.clone());
                        }
                        ctx.request_repaint();
                        return;
                    }
                    if batch.playlists_error.is_some()
                        && let Some(cached) = self.details.get(&key)
                        && let DetailPage::Owner(cached) = cached.as_ref()
                    {
                        batch.playlists = cached.playlists.clone();
                        batch.total = cached.total;
                        batch.next_offset = cached.next_offset;
                    }
                }
                if let DetailPage::Artist(fresh) = &mut page
                    && fresh.releases_error.is_some()
                    && let Some(old) = self.details.get(&key)
                    && let DetailPage::Artist(old) = old.as_ref()
                {
                    let present: HashSet<_> = fresh
                        .discography
                        .iter()
                        .map(|release| (release.album.owner_id, release.album.id))
                        .collect();
                    fresh.discography.extend(
                        old.discography
                            .iter()
                            .filter(|release| {
                                !present.contains(&(release.album.owner_id, release.album.id))
                            })
                            .cloned(),
                    );
                }
                if self.details.len() >= 32 && !self.details.contains_key(&key) {
                    let retained: HashSet<_> = self
                        .back_history
                        .iter()
                        .rev()
                        .take(8)
                        .filter_map(|location| location.page.data_key())
                        .collect();
                    if let Some(key) = self
                        .details
                        .keys()
                        .find(|key| !retained.contains(*key))
                        .cloned()
                    {
                        self.details.remove(&key);
                    }
                }
                self.details.insert(key.clone(), Arc::new(page));
                self.detail_error = None;
                self.apply_playlist_dates();
            }
            Err(error @ WebAudioError::WrongAccount) => {
                self.reset();
                self.auth_error = Some(UiError::Music(error));
            }
            Err(WebAudioError::Canceled) => {}
            Err(error) => {
                // Failed after part of an artist page came: its discography
                // stops loading, with the error and its Retry.
                if let Some(cached) = self.details.get_mut(&key)
                    && let DetailPage::Artist(artist) = Arc::make_mut(cached)
                    && artist.releases_pending
                {
                    artist.releases_pending = false;
                    artist.releases_error.get_or_insert(error.clone());
                }
                let query = if self.settings_open {
                    None
                } else {
                    match (&self.page, &error) {
                        (
                            MusicPage::Artist(artist),
                            WebAudioError::Format
                            | WebAudioError::Rejected
                            | WebAudioError::NoStream,
                        ) => Some(artist.name.clone()),
                        (
                            MusicPage::Album(album),
                            WebAudioError::Format
                            | WebAudioError::Rejected
                            | WebAudioError::NoAlbum
                            | WebAudioError::NoStream,
                        ) => Some(if album.title.trim().is_empty() {
                            self.playing
                                .iter()
                                .chain(self.library.tracks.iter())
                                .chain(self.recent.iter())
                                .find(|track| {
                                    track.album.as_ref().is_some_and(|release| {
                                        release.owner_id == album.owner_id && release.id == album.id
                                    })
                                })
                                .map(|track| track.display_title().into_owned())
                                .unwrap_or_default()
                        } else {
                            album.title.clone()
                        }),
                        (
                            MusicPage::TrackAlbum(_, title),
                            WebAudioError::Format
                            | WebAudioError::Rejected
                            | WebAudioError::NoAlbum
                            | WebAudioError::NoStream,
                        ) => Some(title.clone()),
                        _ => None,
                    }
                }
                .filter(|query| {
                    !query.trim().is_empty()
                        || matches!(self.page, MusicPage::Album(_) | MusicPage::TrackAlbum(_, _))
                });
                if let Some(query) = query {
                    self.detail_error = None;
                    // Replace the missing detail page so Back returns to its
                    // source rather than reopening the failed artist/release.
                    self.submit_search(ctx, query);
                } else {
                    self.detail_error = Some(error);
                }
            }
        }
        ctx.request_repaint();
    }

    fn ensure_artist_popular(&mut self, ctx: &egui::Context, reload: bool) {
        let MusicPage::ArtistPopular(artist) = self.page.clone() else {
            return;
        };
        let key = artist_popular_key(&artist);
        if !reload
            && (self
                .artist_popular
                .get(&key)
                .is_some_and(|cached| cached.complete)
                || self
                    .artist_popular_request
                    .as_ref()
                    .is_some_and(|request| request.key == key))
        {
            return;
        }
        let (initial, source) = MusicPage::Artist(artist.clone())
            .detail_key()
            .and_then(|detail| self.details.get(&detail))
            .and_then(|page| match page.as_ref() {
                DetailPage::Artist(page) => {
                    Some((page.tracks.clone(), page.popular_source.clone()))
                }
                _ => None,
            })
            .unwrap_or_default();
        if !reload && source.is_complete(initial.len()) {
            self.artist_popular.insert(
                key,
                ArtistPopularCache {
                    tracks: initial,
                    complete: true,
                },
            );
            self.artist_popular_error = None;
            return;
        }
        self.artist_popular_request = None;
        self.artist_popular_error = None;
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(4);
        let ctx = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-artist-popular".into())
            .spawn(move || {
                let result = client
                    .artist_popular_tracks_progressive(
                        owner,
                        &artist,
                        &source,
                        initial,
                        reload,
                        &worker_cancel,
                        |so_far| {
                            let _ = sender.try_send(Ok((so_far, true)));
                            ctx.request_repaint();
                        },
                    )
                    .map(|tracks| (tracks, false));
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.artist_popular_request = Some(ArtistPopularRequest {
                    owner,
                    key,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.artist_popular_error = Some(WebAudioError::Network),
        }
    }

    fn poll_artist_popular(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.artist_popular_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        let partial = matches!(&result, Ok((_, true)));
        let (owner, key, canceled) = (
            request.owner,
            request.key.clone(),
            request.canceled.load(Ordering::Acquire),
        );
        if !partial {
            self.artist_popular_request = None;
        }
        if canceled
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        match result {
            Ok((tracks, pending)) => {
                if self.artist_popular.len() >= 32 && !self.artist_popular.contains_key(&key) {
                    let retained: HashSet<_> = self
                        .back_history
                        .iter()
                        .rev()
                        .take(8)
                        .filter_map(|location| match &location.page {
                            MusicPage::ArtistPopular(artist) => Some(artist_popular_key(artist)),
                            _ => None,
                        })
                        .collect();
                    if let Some(evict) = self
                        .artist_popular
                        .keys()
                        .find(|cached| !retained.contains(*cached))
                        .cloned()
                    {
                        self.artist_popular.remove(&evict);
                    }
                }
                self.artist_popular.insert(
                    key.clone(),
                    ArtistPopularCache {
                        tracks: tracks.clone(),
                        complete: !pending,
                    },
                );
                self.artist_popular_error = None;
                self.track_view_cache.invalidate();
                if let MusicPage::ArtistPopular(artist) = &self.page
                    && artist_popular_key(artist) == key
                {
                    let origin = self.view_queue_origin();
                    if self.queue_origin.as_deref() == Some(origin.as_str()) {
                        self.prepare_view_queue();
                    }
                }
            }
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount),
            ) => {
                self.disconnect_session("artist_popular", error);
            }
            Err(WebAudioError::Canceled) => {}
            Err(error) => {
                if let MusicPage::ArtistPopular(artist) = &self.page
                    && artist_popular_key(artist) == key
                {
                    self.artist_popular_error = Some(error);
                }
            }
        }
        ctx.request_repaint();
    }

    fn detail_content(&mut self, ui: &mut egui::Ui) {
        let cover_playback = self.cover_playback();
        let ctx = ui.ctx().clone();
        let page = self.page.clone();
        let language = self.language;
        ui.horizontal(|ui| {
            if icons::compact_button(
                ui,
                Icon::ArrowLeft,
                language.text("Назад", "Back"),
                !self.back_history.is_empty(),
                false,
            )
            .clicked()
            {
                self.go_back(&ctx);
            }
            ui.label(
                RichText::new(language.text("Вернуться назад", "Go back"))
                    .small()
                    .color(theme::muted()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::compact_button(
                    ui,
                    Icon::Refresh,
                    language.text("Обновить", "Refresh"),
                    self.detail_request.is_none(),
                    false,
                )
                .clicked()
                {
                    self.ensure_detail(&ctx, true);
                }
            });
        });
        if self.page != page {
            return;
        }
        ui.add_space(12.0);
        let loading = self.detail_request.is_some();
        if let Some(error) = &self.detail_error {
            theme::inset_heading(ui, |ui| {
                ui.colored_label(theme::error(), error.localized(language))
            });
        }
        if let MusicPage::Owner(creator) = &page {
            self.owner_content(ui, creator);
            return;
        }
        let stored = page
            .detail_key()
            .and_then(|key| self.details.get(&key))
            .cloned();
        let data = stored.as_deref();
        // A partial artist page is shown; only its discography is loading.
        let releases_pending =
            matches!(data, Some(DetailPage::Artist(artist)) if artist.releases_pending);
        let loading = loading && !releases_pending;
        let can_edit_playlist =
            matches!(&page, MusicPage::Playlist(reference) if self.can_edit_playlist(reference));
        let tracks = data.map_or(&[][..], DetailPage::tracks);
        let active = self.shows_pause();
        // The current track (playing or paused) is one of this page's: Play
        // resumes it instead of starting the page over.
        let current = self
            .playing
            .as_ref()
            .is_some_and(|playing| tracks.iter().any(|track| track.key() == playing.key()));
        let playing = active && current;
        let (artist, artist_image, albums, album, album_artists, year) = match (&page, data) {
            (_, Some(DetailPage::Artist(data))) => (
                Some(data.artist.clone()),
                data.image_url.clone(),
                data.latest_releases.clone(),
                None,
                Vec::new(),
                None,
            ),
            (_, Some(DetailPage::Album(data) | DetailPage::Playlist(data))) => (
                None,
                None,
                Vec::new(),
                Some(data.album.clone()),
                data.artists.clone(),
                data.year,
            ),
            (MusicPage::Artist(artist), _) => (
                Some(artist.clone()),
                None,
                Vec::new(),
                None,
                Vec::new(),
                None,
            ),
            (MusicPage::Album(album) | MusicPage::Playlist(album), _) => (
                None,
                None,
                Vec::new(),
                Some(album.clone()),
                Vec::new(),
                None,
            ),
            (MusicPage::TrackAlbum(_, title), _) => (
                None,
                None,
                Vec::new(),
                Some(AlbumRef {
                    id: 0,
                    owner_id: 0,
                    title: title.clone(),
                    access_key: None,
                    cover_url: None,
                }),
                Vec::new(),
                None,
            ),
            _ => return,
        };
        let follow = album
            .as_ref()
            .and_then(|album| self.playlist_follow_view(album));
        let artist_follow = artist
            .as_ref()
            .and_then(|artist| self.artist_follow_view(artist));
        let library_tracks = artist
            .as_ref()
            .map(|artist| self.library_tracks_by(artist))
            .filter(|tracks| !tracks.is_empty());
        let mut action = None;
        let mut track_action = None;
        let mut open_library = false;
        let mut open_popular = false;
        let connected = !self.demo && self.search_ready();
        theme::scroll_area(
            ui,
            egui::ScrollArea::vertical()
                .id_salt(("music-detail", page.detail_key()))
                .auto_shrink([false, false]),
            |ui| {
                if let Some(artist) = &artist {
                    action = detail_ui::artist_header(
                        ui,
                        &mut self.covers,
                        detail_ui::ArtistView {
                            language,
                            name: &artist.name,
                            image_url: artist_image.as_deref(),
                            track_count: tracks.len(),
                            loading,
                            playing,
                            follow: artist_follow,
                            mix: connected && crate::model::valid_artist_id(&artist.id),
                        },
                    );
                } else if let Some(album) = &album {
                    let subtitle = year.map_or_else(String::new, |year| year.to_string());
                    let kind = match data {
                        Some(DetailPage::Album(page))
                            if page.kind != crate::artist_releases::Kind::Unknown =>
                        {
                            page.kind
                        }
                        _ => self.known_release_kind(album),
                    };
                    let view = detail_ui::AlbumView {
                        cover_key: (!matches!(page, MusicPage::Playlist(_)))
                            .then_some((album.owner_id, album.id)),
                        language,
                        title: if album.title.is_empty() {
                            if matches!(page, MusicPage::Playlist(_)) {
                                language.text("Плейлист", "Playlist")
                            } else {
                                language.text("Альбом", "Album")
                            }
                        } else {
                            &album.title
                        },
                        artists: &album_artists,
                        creator: match data {
                            Some(DetailPage::Playlist(playlist)) => playlist.creator.as_ref(),
                            _ => None,
                        },
                        image_url: album.cover_url.as_deref(),
                        subtitle: &subtitle,
                        track_count: tracks.len(),
                        loading,
                        playing,
                        can_edit_playlist,
                        follow,
                        mix: connected && album.owner_id != 0 && album.id > 0,
                    };
                    action = if matches!(page, MusicPage::Playlist(_)) {
                        detail_ui::playlist_header(ui, &mut self.covers, view)
                    } else {
                        detail_ui::album_header_of(ui, &mut self.covers, view, kind)
                    };
                }
                if let Some(DetailPage::Playlist(playlist)) = data
                    && let Some(description) = playlist.description.as_deref()
                {
                    detail_ui::playlist_description(ui, description);
                }
                ui.add_space(20.0);
                if artist.is_some() {
                    if detail_ui::popular_tracks_heading(ui, language, !tracks.is_empty()) {
                        open_popular = true;
                    }
                } else {
                    let total = match data {
                        Some(DetailPage::Album(album) | DetailPage::Playlist(album)) => {
                            album.total_tracks
                        }
                        _ => None,
                    };
                    let count = total.map_or(tracks.len(), |total| total.max(tracks.len()));
                    detail_ui::tracks_heading(ui, language, Some(count));
                }
                ui.add_space(8.0);
                if loading && tracks.is_empty() {
                    theme::inset_heading(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(language.text("Загружаем…", "Loading…"));
                            ui.spinner();
                        })
                    });
                } else if tracks.is_empty() && self.detail_error.is_none() {
                    let empty = matches!(data,Some(DetailPage::Album(album)|DetailPage::Playlist(album)) if album.confirmed_empty());
                    let text = match (&page, empty) {
                        (MusicPage::Playlist(_), true) => language.text(
                            "В этом плейлисте пока нет треков.",
                            "This playlist is empty.",
                        ),
                        (MusicPage::Album(_) | MusicPage::TrackAlbum(..), true) => {
                            language.text("В этом альбоме пока нет треков.", "This album is empty.")
                        }
                        (MusicPage::Artist(_), _) => language.text(
                            "VK не вернул популярные треки.",
                            "VK did not return popular tracks.",
                        ),
                        (MusicPage::Playlist(_), _) => language.text(
                            "VK не вернул треки плейлиста.",
                            "VK did not return the playlist tracks.",
                        ),
                        _ => language.text(
                            "VK не вернул треки альбома.",
                            "VK did not return the album tracks.",
                        ),
                    };
                    theme::inset_heading(ui, |ui| ui.label(text));
                }
                ui.spacing_mut().item_spacing.y = 4.0;
                let expanded_id = ui.make_persistent_id(("artist-all-tracks", page.detail_key()));
                let expanded = ui
                    .ctx()
                    .data(|data| data.get_temp::<bool>(expanded_id))
                    .unwrap_or(false);
                let count = if artist.is_some() && !expanded {
                    tracks.len().min(6)
                } else {
                    tracks.len()
                };
                let columns = if artist.is_some() && ui.available_width() >= 560.0 {
                    2
                } else {
                    1
                };
                // Albums and playlists sort from their column header; an
                // artist's top tracks keep VK's order.
                let show_date = track_sort::Extra {
                    // An album page would repeat its own title on every row.
                    album: artist.is_none() && matches!(self.page, MusicPage::Playlist(_)),
                    date: artist.is_none() && self.show_date_column(),
                };
                let mut shuffle = false;
                let sorted = if artist.is_none() && !tracks.is_empty() {
                    let sort = self.current_sort();
                    let index_width = track_index_width(ui, tracks.len());
                    if let Some(column) = track_sort::header(
                        ui,
                        language,
                        sort,
                        show_date,
                        index_width,
                        false,
                        download_app::controls_width(self.track_buttons_lists),
                    ) {
                        self.set_sort(column);
                        ui.ctx().request_repaint();
                    }
                    shuffle = track_sort::shuffle_row(ui, language, index_width);
                    let sort = self.current_sort();
                    sort.active().then(|| {
                        track_sort::order(tracks, 0..tracks.len(), sort)
                            .into_iter()
                            .map(|index| tracks[index].clone())
                            .collect::<Vec<_>>()
                    })
                } else {
                    None
                };
                let reorder = artist.is_none() && sorted.is_none() && self.playlist_reorderable();
                track_action = self.clipped_track_rows(
                    ui,
                    &sorted.as_deref().unwrap_or(tracks)[..count],
                    columns,
                    active,
                    "detail-track-rows",
                    show_date,
                    reorder,
                );
                if shuffle {
                    track_action = Some(TrackAction::Shuffle);
                }
                if let Some(DetailPage::Album(release) | DetailPage::Playlist(release)) = data {
                    release_info::show(ui, language, tracks, &release.stats);
                }
                if artist.is_some()
                    && tracks.len() > 6
                    && detail_ui::popular_expand_button(ui, language, expanded)
                {
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(expanded_id, !expanded));
                    ui.ctx()
                        .request_discard("popular tracks expanded or hidden");
                }
                // The artist's tracks the account keeps in My music, one entry
                // that opens them as a list.
                if let Some(library_tracks) = &library_tracks
                    && self.artist_library_entry(
                        ui,
                        language,
                        artist_image.as_deref(),
                        library_tracks,
                    )
                {
                    open_library = true;
                }
                if let Some(DetailPage::Artist(artist_page)) = data
                    && let Some(intent) = detail_ui::artist_releases(
                        ui,
                        &mut self.covers,
                        detail_ui::ReleasesView {
                            language,
                            artist_id: &artist_page.artist.id,
                            latest: &albums,
                            discography: &artist_page.discography,
                            incomplete: artist_page.releases_error.is_some(),
                            loading,
                            pending: releases_pending,
                            playback: cover_playback,
                            related: &artist_page.related,
                            featuring: &artist_page.featuring,
                        },
                    )
                {
                    action = Some(intent);
                }
            },
        );
        if let Some(action) = track_action {
            self.handle_track_action(&ctx, action);
            return;
        }
        if open_popular && let Some(artist) = &artist {
            self.navigate_music(&ctx, MusicPage::ArtistPopular(artist.clone()));
            return;
        }
        if action == Some(detail_ui::Action::OpenDiscography)
            && let Some(artist) = &artist
        {
            self.navigate_music(&ctx, MusicPage::ArtistDiscography(artist.clone()));
            return;
        }
        if open_library && let Some(artist) = &artist {
            self.navigate_music(&ctx, MusicPage::ArtistLibrary(artist.clone()));
            return;
        }
        match action {
            Some(detail_ui::Action::ReloadReleases) => self.ensure_detail(&ctx, true),
            Some(detail_ui::Action::ToggleLibraryLike) => {
                if let Some(artist) = &artist {
                    self.toggle_artist_follow(&ctx, artist.clone());
                } else if let Some(album) = &album {
                    self.toggle_playlist_follow(&ctx, album.clone());
                }
            }
            Some(detail_ui::Action::CopyLink) => {
                let link = if let Some(artist) = &artist {
                    crate::model::valid_artist_id(&artist.id)
                        .then(|| format!("https://vk.ru/artist/{}", artist.id))
                } else {
                    album.as_ref().and_then(|album| {
                        playlist_actions::collection_link(
                            album,
                            !matches!(page, MusicPage::Playlist(_)),
                        )
                    })
                };
                if let Some(link) = link {
                    ctx.copy_text(link);
                    self.playlist_notice(self.language.text("Ссылка скопирована", "Link copied"));
                }
            }
            Some(detail_ui::Action::ArtistMix) => {
                if let Some(artist) = &artist
                    && crate::model::valid_artist_id(&artist.id)
                {
                    self.play_catalog_mix(
                        &ctx,
                        crate::web_audio::CatalogMix::Artist {
                            entity_id: artist.id.clone(),
                        },
                    );
                }
            }
            Some(detail_ui::Action::CollectionMix) => {
                if let MusicPage::Album(reference) | MusicPage::Playlist(reference) = page
                    && !self.demo
                    && self.search_ready()
                    && reference.owner_id != 0
                    && reference.id > 0
                {
                    // The same playlist mix the sidebar starts for albums.
                    self.mix_request = None;
                    self.track_menu_error = None;
                    self.load_mix_from(
                        &ctx,
                        true,
                        Some(MixSeed::Playlist((reference.owner_id, reference.id))),
                    );
                }
            }
            Some(detail_ui::Action::AddTracks) => {
                if let MusicPage::Playlist(reference) = page {
                    self.open_add_tracks(&ctx, reference);
                }
            }
            Some(detail_ui::Action::EditPlaylist) => {
                if let MusicPage::Playlist(reference) = page {
                    self.open_playlist_editor(&ctx, reference, false);
                }
            }
            Some(detail_ui::Action::OpenArtist(artist)) => {
                self.navigate_music(&ctx, MusicPage::Artist(artist))
            }
            Some(detail_ui::Action::OpenAlbum(album)) => {
                self.navigate_music(&ctx, MusicPage::Album(album))
            }
            Some(detail_ui::Action::PlayAlbum(album)) => {
                self.play_cover(&ctx, album.clone(), MusicPage::Album(album));
            }
            Some(detail_ui::Action::OpenCreator(creator)) if creator.owner_id != 0 => {
                self.navigate_music(&ctx, MusicPage::Owner(creator));
            }
            Some(detail_ui::Action::Play) if current => self.toggle_playback(&ctx),
            Some(detail_ui::Action::Play | detail_ui::Action::Shuffle) if !tracks.is_empty() => {
                self.leave_mix();
                if matches!(action, Some(detail_ui::Action::Shuffle)) {
                    let keys: Vec<_> = tracks.iter().map(Track::key).collect();
                    self.play_order.set_shuffle(true, &keys, None);
                    self.save_playback_modes();
                }
                self.start_queue(&ctx, tracks.to_vec());
            }
            _ => {}
        }
    }

    /// "You liked" on an artist page: the artist's photo with a heart, and
    /// how many of their tracks are in My music. A click opens
    /// those tracks. Returns whether it was clicked.
    fn artist_library_entry(
        &mut self,
        ui: &mut egui::Ui,
        language: Language,
        image_url: Option<&str>,
        tracks: &[Track],
    ) -> bool {
        const PHOTO: f32 = 52.0;
        ui.add_space(16.0);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), Sense::click());
        let title = language.text("Вам понравилось", "You liked");
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 8.0, theme::surface());
        }
        let photo = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 8.0, rect.center().y - PHOTO * 0.5),
            egui::vec2(PHOTO, PHOTO),
        );
        let mut art = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(photo)
                .layout(Layout::top_down(Align::Min)),
        );
        self.covers
            .show_rounded(&mut art, image_url, PHOTO, (PHOTO * 0.5) as u8);
        // The heart in a ring of the page's background, at the photo's corner.
        let badge = photo.right_bottom() - egui::vec2(7.0, 7.0);
        ui.painter().circle_filled(badge, 12.0, theme::background());
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(badge, egui::Vec2::splat(18.0)),
            Icon::HeartFilled,
            theme::accent(),
        );
        let subtitle = crate::release_info::counted(
            tracks.len() as u64,
            language,
            ["трек", "трека", "треков"],
            ["song", "songs"],
        );
        let left = photo.right() + 14.0;
        let width = (rect.right() - 8.0 - left).max(0.0);
        let line = |text: String, font: egui::FontId, color: Color32| {
            let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            ui.painter().layout_job(job)
        };
        let heading = line(
            title.to_owned(),
            egui::FontId::new(17.0, theme::semibold()),
            ui.visuals().text_color(),
        );
        let details = line(subtitle, egui::FontId::proportional(13.0), theme::muted());
        let height = heading.size().y + 3.0 + details.size().y;
        let top = rect.center().y - height * 0.5;
        ui.painter()
            .galley(egui::pos2(left, top), heading, Color32::WHITE);
        ui.painter().galley(
            egui::pos2(left, top + height - details.size().y),
            details,
            Color32::WHITE,
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }

    fn owner_content(&mut self, ui: &mut egui::Ui, creator: &crate::web_audio::PlaylistCreator) {
        let stored = self
            .page
            .detail_key()
            .and_then(|key| self.details.get(&key))
            .cloned();
        let page = stored.as_deref().and_then(|page| match page {
            DetailPage::Owner(page) => Some(page),
            _ => None,
        });
        let playback = self.cover_playback();
        let language = self.language;
        let loading = self.detail_request.is_some();
        let tab_id = egui::Id::new(("owner-tab", creator.owner_id));
        let mut tab: crate::owner_ui::Tab =
            ui.data(|data| data.get_temp(tab_id)).unwrap_or_default();
        let mut action = None;
        let mut track_action = None;
        theme::scroll_area(
            ui,
            egui::ScrollArea::vertical()
                .id_salt(("playlist-owner", creator.owner_id))
                .auto_shrink([false, false]),
            |ui| {
                action = crate::owner_ui::show(
                    ui,
                    &mut self.covers,
                    language,
                    creator,
                    page,
                    loading,
                    playback,
                    &mut tab,
                );
                if tab == crate::owner_ui::Tab::Playlists {
                    return;
                }
                let Some(page) = page.filter(|page| page.closed.is_none()) else {
                    return;
                };
                ui.add_space(if tab == crate::owner_ui::Tab::All {
                    24.0
                } else {
                    16.0
                });
                let count = page
                    .track_total
                    .map_or(page.tracks.len(), |total| total.max(page.tracks.len()));
                detail_ui::tracks_heading(ui, language, Some(count));
                ui.add_space(10.0);
                if page.tracks.is_empty() {
                    let message = if page.tracks_error == Some(WebAudioError::Rejected) {
                        language
                            .text(
                                "VK не предоставил доступ к трекам.",
                                "VK did not grant access to these tracks.",
                            )
                            .into()
                    } else if let Some(error) = &page.tracks_error {
                        error.localized(language)
                    } else {
                        language
                            .text("Нет доступных треков.", "No available tracks.")
                            .into()
                    };
                    theme::inset_heading(ui, |ui| {
                        ui.label(RichText::new(message).color(theme::muted()))
                    });
                    return;
                }
                let tracks = &page.tracks;
                let sort = self.current_sort();
                let index_width = track_index_width(ui, tracks.len());
                if let Some(column) = track_sort::header(
                    ui,
                    language,
                    sort,
                    track_sort::Extra {
                        album: true,
                        date: false,
                    },
                    index_width,
                    false,
                    download_app::controls_width(self.track_buttons_lists),
                ) {
                    self.set_sort(column);
                    ui.ctx().request_repaint();
                }
                let shuffle = track_sort::shuffle_row(ui, language, index_width);
                let sort = self.current_sort();
                let sorted = sort.active().then(|| {
                    track_sort::order(tracks, 0..tracks.len(), sort)
                        .into_iter()
                        .map(|index| tracks[index].clone())
                        .collect::<Vec<_>>()
                });
                let active = self.shows_pause();
                ui.spacing_mut().item_spacing.y = 4.0;
                track_action = self.clipped_track_rows(
                    ui,
                    sorted.as_deref().unwrap_or(tracks),
                    1,
                    active,
                    "owner-track-rows",
                    track_sort::Extra {
                        album: true,
                        date: false,
                    },
                    false,
                );
                if shuffle {
                    track_action = Some(TrackAction::Shuffle);
                }
                ui.add_space(22.0);
            },
        );
        ui.data_mut(|data| data.insert_temp(tab_id, tab));
        let ctx = ui.ctx().clone();
        if let Some(track_action) = track_action {
            self.handle_track_action(&ctx, track_action);
        }
        match action {
            Some(crate::owner_ui::Action::OpenPlaylist(playlist)) => {
                self.navigate_music(&ctx, MusicPage::Playlist(playlist))
            }
            Some(crate::owner_ui::Action::PlayPlaylist(playlist)) => {
                self.play_cover(&ctx, playlist.clone(), MusicPage::Playlist(playlist));
            }
            Some(crate::owner_ui::Action::More) if self.detail_error.is_none() => {
                self.load_more_owner(&ctx)
            }
            Some(crate::owner_ui::Action::Retry) => {
                if page.is_some_and(|page| {
                    page.retry_offset
                        .is_some_and(|offset| offset > 0 && page.next_offset == Some(offset))
                }) {
                    self.load_more_owner(&ctx);
                } else {
                    self.ensure_detail(&ctx, true);
                }
            }
            Some(crate::owner_ui::Action::More) | None => {}
        }
    }

    fn load_more_owner(&mut self, ctx: &egui::Context) {
        if self.detail_request.is_some() || self.settings_open {
            return;
        }
        let MusicPage::Owner(creator) = self.page.clone() else {
            return;
        };
        let key = self.page.detail_key().expect("Owner page identity");
        let Some(DetailPage::Owner(page)) = self.details.get(&key).map(Arc::as_ref) else {
            return;
        };
        let Some(offset) = page.next_offset else {
            return;
        };
        let Some(session) = &self.session else {
            return;
        };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.detail_error = None;
        match thread::Builder::new()
            .name("vk-owner-playlists".into())
            .spawn(move || {
                let result = client
                    .owner_page(owner, &creator, offset, &worker_cancel)
                    .map(DetailPage::Owner);
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.detail_request = Some(DetailRequest {
                    owner,
                    key,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.detail_error = Some(WebAudioError::Network),
        }
    }

    fn home_content(&mut self, ui: &mut egui::Ui) {
        // The same title row as My music: refresh sits at the top right.
        let refresh_enabled = (self.session.is_some() || self.demo)
            && self.home_request.is_none()
            && self.catalog_request.is_none()
            && !(self.pending.is_some() && !self.home_requested);
        let mut refresh = false;
        ui.horizontal(|ui| {
            theme::inset_heading(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(self.language.text("Главная", "Home"))
                            .text_style(egui::TextStyle::Heading)
                            .size(26.0),
                    )
                    .selectable(false),
                )
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                refresh = icons::compact_button(
                    ui,
                    Icon::Refresh,
                    self.language.text("Обновить", "Refresh"),
                    refresh_enabled,
                    false,
                )
                .clicked();
            });
        });
        if refresh {
            let ctx = ui.ctx().clone();
            self.load_home(&ctx);
            // Home shows the My music track count: refresh it too.
            if self.pending.is_none() {
                self.load_page(&ctx, true);
            }
        }
        ui.add_space(8.0);
        #[cfg(feature = "screenshot")]
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                egui::Id::new("home-screenshot"),
                self.screenshot_path.is_some(),
            )
        });
        let error = self
            .mix_error
            .as_ref()
            .filter(|_| !matches!(self.mix_seed, Some(MixSeed::Playlist(_))))
            .or(self.home_error.as_ref())
            .map(|error| error.localized(self.language))
            .or_else(|| {
                self.auth_error
                    .as_ref()
                    .map(|error| error.message(self.language))
            });
        let catalog_mix = self.catalog_mix.as_ref();
        let mut track_rows = Vec::new();
        let shows_pause = self.shows_pause();
        let action = home_ui::show(
            ui,
            &mut self.covers,
            home_ui::HomeView {
                language: self.language,
                library: &self.library.tracks,
                library_total: self.library.total,
                recent: &self.recent,
                playing: self.playing.as_ref(),
                queue_origin: self.queue_origin.as_deref(),
                connected: self.session.is_some() || self.demo,
                mix_loading: self
                    .mix_request
                    .as_ref()
                    .is_some_and(|request| request.start && request.seed.is_none()),
                mix_playing: self.mix_active && self.mix_seed.is_none() && shows_pause,
                loading: self.home_request.is_some()
                    || (!self.home_requested && self.pending.is_some() && self.session.is_some()),
                collections: &self.home_collections,
                active_collection: self
                    .queue_origin
                    .as_deref()
                    .filter(|_| !self.mix_active && self.playing.is_some())
                    .and_then(|origin| origin.strip_prefix("collection:")),
                pending_collection: self
                    .home_autoplay
                    .as_deref()
                    .filter(|_| self.home_request.is_some()),
                catalog: &self.home_catalog,
                active_mix: catalog_mix
                    .filter(|_| self.mix_active)
                    .filter(|(session, _)| self.mix_seed == Some(MixSeed::Catalog(*session)))
                    .map(|(_, mix)| mix),
                active_mix_playing: shows_pause,
                pending_mix: catalog_mix
                    .filter(|(session, _)| {
                        self.mix_request.as_ref().is_some_and(|request| {
                            request.start && request.seed == Some(MixSeed::Catalog(*session))
                        })
                    })
                    .map(|(_, mix)| mix),
                error: error.as_deref(),
            },
            &mut track_rows,
        );
        // Friends' playlist tracks take the same context menu as track lists.
        let mut track_action = None;
        for (response, track) in &track_rows {
            if let Some(intent) = self.track_popup(ui, response, response.rect, track, None) {
                track_action = Some(intent);
            }
        }
        if let Some(intent) = track_action {
            self.handle_track_action(&ui.ctx().clone(), intent);
        }
        // Like My music: a small spinner in the corner while any Home block
        // (VK's picks, the catalog rows or the library tiles) is loading.
        if self.home_request.is_some() || self.catalog_request.is_some() || self.pending.is_some() {
            let area = ui.clip_rect();
            egui::Spinner::new().size(16.0).paint_at(
                ui,
                egui::Rect::from_center_size(
                    area.right_bottom() - egui::vec2(14.0, 14.0),
                    egui::vec2(16.0, 16.0),
                ),
            );
        }
        let ctx = ui.ctx().clone();
        match action {
            Some(home_ui::Action::OpenLibrary) => self.navigate_music(&ctx, MusicPage::Library),
            Some(home_ui::Action::OpenRecent) => {
                self.navigate_music(&ctx, MusicPage::Recent);
            }
            Some(home_ui::Action::PlayMix) => self.play_mix(&ctx),
            Some(home_ui::Action::ConfigureMix) => self.open_mix_settings(&ctx),
            Some(home_ui::Action::ConfigureRecommendations) => {
                self.open_recommendation_settings(&ctx);
            }
            Some(home_ui::Action::PlayRecent) => {
                self.leave_mix();
                if !self.recent.is_empty() {
                    self.start_queue_from(&ctx, self.recent.clone(), "recent".into());
                }
            }
            Some(home_ui::Action::PlayTrack(key)) => {
                if self
                    .playing
                    .as_ref()
                    .is_some_and(|track| track.key() == key)
                {
                    self.toggle_playback(&ctx);
                } else {
                    self.leave_mix();
                    self.replace_play_queue_from(Some(self.recent.clone()), "recent".into());
                    self.play_track(&ctx, key);
                }
            }
            Some(home_ui::Action::OpenCollection(id)) => self.open_collection(&ctx, id, false),
            Some(home_ui::Action::PlayCollection(id)) => self.play_home_collection(&ctx, id),
            Some(home_ui::Action::PlayCatalogMix(mix)) => self.play_catalog_mix(&ctx, mix),
            Some(home_ui::Action::OpenPlaylist(reference)) => {
                self.navigate_music(&ctx, MusicPage::Playlist(reference));
            }
            Some(home_ui::Action::PlayFriendTrack(_, key))
                if self
                    .playing
                    .as_ref()
                    .is_some_and(|track| track.key() == key) =>
            {
                // Like Recently played: the playing track pauses and resumes.
                self.toggle_playback(&ctx);
            }
            Some(home_ui::Action::PlayFriendTrack(playlist, key)) => {
                let tracks = self
                    .home_catalog
                    .friends
                    .iter()
                    .find(|friend| (friend.playlist.owner_id, friend.playlist.id) == playlist)
                    .map(|friend| friend.tracks.clone())
                    .unwrap_or_default();
                if tracks.iter().any(|track| track.key() == key) {
                    self.leave_mix();
                    self.replace_play_queue_from(
                        Some(tracks),
                        format!("friend-playlist:{}_{}", playlist.0, playlist.1),
                    );
                    self.play_track(&ctx, key);
                }
            }
            Some(home_ui::Action::SignIn) => self.open_password_login(),
            None => {}
        }
    }

    fn nav_item(ui: &mut egui::Ui, icon: Icon, label: &str, selected: bool) -> egui::Response {
        Self::navigation_button(ui, icon, label, selected, 42.0, Some(SIDEBAR_PILL))
    }

    /// `pill`: the list whose moving pill marks the selected item
    /// (`nav_pill`); without one the item paints its own.
    fn navigation_button(
        ui: &mut egui::Ui,
        icon: Icon,
        label: &str,
        selected: bool,
        height: f32,
        pill: Option<&str>,
    ) -> egui::Response {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
        let group = pill
            .map(egui::Id::new)
            .filter(|group| crate::nav_pill::active(ui.ctx(), *group));
        let covered = match group {
            Some(group) => {
                if selected {
                    crate::nav_pill::select(ui, group, response.id, rect, 9.0);
                }
                crate::nav_pill::coverage(ui.ctx(), group, rect, selected)
            }
            None => f32::from(u8::from(selected)),
        };
        match group {
            None if selected => {
                ui.painter().rect_filled(rect, 9.0, theme::active());
            }
            // Under the pill, which passes over it.
            Some(group) if !selected && response.hovered() => {
                crate::nav_pill::hover(ui, group, rect, 9.0, theme::panel_hover());
            }
            None if response.hovered() => {
                ui.painter().rect_filled(rect, 9.0, theme::panel_hover());
            }
            _ => {}
        }
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 22.0, rect.center().y),
                egui::vec2(19.0, 19.0),
            ),
            icon,
            crate::nav_pill::blend(theme::muted(), theme::on_active(theme::accent()), covered),
        );
        let text = ui.visuals().text_color();
        ui.painter().text(
            egui::pos2(rect.left() + 43.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::TextStyle::Button.resolve(ui.style()),
            crate::nav_pill::blend(text, theme::on_active(text), covered),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        response
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let group = egui::Id::new(SIDEBAR_PILL);
        crate::nav_pill::begin(ui, group);
        let open = self.sidebar_items(ui);
        crate::nav_pill::finish(ui, group, theme::active());
        // A page is opened once the whole sidebar, playlists included, is
        // drawn: opening it in the middle left no item selected in that
        // frame (the one clicked drawn before, the old one after), and the
        // pill appeared on an item above without moving up to it.
        match open {
            Some(MusicPage::Home) => self.open_home(ui.ctx()),
            Some(MusicPage::Search(_)) => self.open_search(ui.ctx(), None),
            Some(page) => self.navigate_music(ui.ctx(), page),
            None => {}
        }
    }

    /// The page clicked, opened by the caller.
    fn sidebar_items(&mut self, ui: &mut egui::Ui) -> Option<MusicPage> {
        let language = self.language;
        let mut open = None;
        // iOS has these three in the native tab bar at the bottom.
        if !cfg!(target_os = "ios") {
            if Self::nav_item(
                ui,
                Icon::Home,
                language.text("Главная", "Home"),
                !matches!(
                    self.page,
                    MusicPage::Library
                        | MusicPage::Search(_)
                        | MusicPage::Playlist(_)
                        | MusicPage::Album(_)
                        | MusicPage::Artist(_)
                        | MusicPage::LocalFiles
                ),
            )
            .clicked()
            {
                open = Some(MusicPage::Home);
            }
            if Self::nav_item(
                ui,
                Icon::Search,
                language.text("Поиск", "Search"),
                matches!(self.page, MusicPage::Search(_)),
            )
            .clicked()
            {
                open = Some(MusicPage::Search(String::new()));
            }
            if Self::nav_item(
                ui,
                Icon::Heart,
                language.text("Моя музыка", "My music"),
                self.page == MusicPage::Library,
            )
            .clicked()
            {
                open = Some(MusicPage::Library);
            }
        }
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.music.is_none())
        {
            // Without VK there is no library list: local files stand alone.
            if self.local.enabled
                && Self::nav_item(
                    ui,
                    Icon::Folder,
                    language.text("Локальные треки", "Local tracks"),
                    self.page == MusicPage::LocalFiles,
                )
                .clicked()
            {
                open = Some(MusicPage::LocalFiles);
            }
            return open;
        }
        ui.add_space(12.0);
        let (divider, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(divider.left() + 6.0, divider.center().y),
                egui::pos2(divider.right() - 6.0, divider.center().y),
            ],
            egui::Stroke::new(1.0, theme::tone(Color32::from_rgb(57, 65, 77))),
        );
        ui.add_space(0.0);
        self.library_list(ui);
        open
    }

    /// The account's playlists, albums and artists with their filters and
    /// search: the left panel's list, and on iOS the Playlists page.
    fn library_list(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let selected = match &self.page {
            MusicPage::Playlist(playlist) | MusicPage::Album(playlist) => {
                Some((playlist.owner_id, playlist.id))
            }
            MusicPage::LocalFiles => Some(playlist_ui::LOCAL_FILES),
            _ => None,
        };
        let error = self
            .playlist_error
            .as_ref()
            .or(self.library_browser.error.as_ref())
            .map(|error| error.localized(language));
        self.refresh_local_sidebar();
        let library_loading = self.playlist_request.is_some()
            || !self.playlists_requested
            || self.library_browser.loading();
        let playback = self.sidebar_playback();
        if let Some(action) = playlist_ui::show_sidebar(
            ui,
            &mut self.covers,
            &mut self.library_browser.sidebar,
            playlist_ui::SidebarView {
                language,
                items: self
                    .local
                    .sidebar
                    .as_ref()
                    .map_or(&self.playlist_items, |(_, items)| items),
                artists: &self.library_browser.artists,
                selected,
                selected_artist: match &self.page {
                    MusicPage::Artist(artist) => Some(&artist.id),
                    _ => None,
                },
                loading: library_loading,
                error: error.as_deref(),
                playback,
            },
        ) {
            self.playlist_sidebar_action(ui.ctx(), action);
        }
    }

    /// The library list as a page of its own (iOS), with Back to My music.
    fn collections_content(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.back_history.is_empty() {
            ui.horizontal(|ui| {
                if icons::compact_button(
                    ui,
                    Icon::ArrowLeft,
                    self.language.text("Назад", "Back"),
                    true,
                    false,
                )
                .clicked()
                {
                    self.go_back(&ctx);
                }
            });
        }
        if self.page != MusicPage::Collections {
            return;
        }
        Frame::new()
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| self.library_list(ui));
    }

    /// iOS: whether the top of a track list page scrolls away with the
    /// tracks: a plain list of them is shown, with no error or empty note
    /// between the top and the rows.
    fn collapsing_header(&mut self, is_library: bool) -> bool {
        let errors = self.home_error.is_some()
            || self.artist_popular_error.is_some()
            || (is_library && self.audio_error.is_some());
        !errors
            && !self.view_tracks().is_empty()
            && !self
                .track_view_cache
                .visible(self.view_tracks(), &self.filter)
                .is_empty()
    }

    /// Draws the collapsing top (title, Playlists tile, filter, column
    /// header) over the list's empty lead, moved up by this frame's scroll
    /// and cut off where the list starts; drawn after the rows, so its
    /// buttons are above them, while a swipe over it still scrolls the list.
    /// Keeps its height for the lead. `false` when the page changed.
    fn collapsed_header(
        &mut self,
        ui: &mut egui::Ui,
        place: CollapsedHeader,
        rendered_page: &MusicPage,
    ) -> bool {
        let x = ui.max_rect().x_range();
        let top = place.top - place.offset;
        let mut header = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_x_y_ranges(x, top..=top + 100_000.0))
                .layout(Layout::top_down(Align::Min)),
        );
        header.set_clip_rect(
            ui.clip_rect()
                .intersect(egui::Rect::from_x_y_ranges(x, place.top..=place.bottom)),
        );
        if !self.content_header(&mut header, place.pagination_id, rendered_page) {
            return false;
        }
        let sort = self.current_sort();
        if let Some(column) = track_sort::header(
            &mut header,
            self.language,
            sort,
            place.show_date,
            place.index_width,
            true,
            download_app::controls_width(self.track_buttons_lists),
        ) {
            self.set_sort(column);
            ui.ctx().request_repaint();
        }
        let height = header.min_rect().height() + header.spacing().item_spacing.y;
        let known = ui.ctx().data(|data| data.get_temp::<f32>(place.height_id));
        if known.is_none_or(|known| (known - height).abs() > 0.5) {
            ui.ctx()
                .data_mut(|data| data.insert_temp(place.height_id, height));
            ui.ctx().request_repaint();
        }
        true
    }

    /// The top of a track list page: its title and buttons, My music's
    /// Playlists tile (iOS), sign-in and demo notes and the track filter.
    /// `false` when the page changed meanwhile.
    fn content_header(
        &mut self,
        ui: &mut egui::Ui,
        pagination_id: egui::Id,
        rendered_page: &MusicPage,
    ) -> bool {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        let is_library = self.page == MusicPage::Library;
        let heading = match &self.page {
            MusicPage::Recent => t("Недавнее", "Recent").to_owned(),
            MusicPage::ArtistLibrary(artist) => {
                format!("{} · {}", t("Вам понравилось", "You liked"), artist.name)
            }
            MusicPage::ArtistPopular(artist) => {
                format!("{} · {}", t("Популярное", "Popular"), artist.name)
            }
            MusicPage::Collection(id) => self
                .home_collections
                .iter()
                .find(|collection| &collection.id == id)
                .map_or_else(
                    || t("Подборка", "Playlist").to_owned(),
                    |collection| collection.title.clone(),
                ),
            _ => t("Моя музыка", "My music").to_owned(),
        };
        ui.horizontal(|ui| {
            if matches!(
                self.page,
                MusicPage::Recent
                    | MusicPage::Collection(_)
                    | MusicPage::ArtistLibrary(_)
                    | MusicPage::ArtistPopular(_)
            ) && !self.back_history.is_empty()
                && icons::compact_button(ui, Icon::ArrowLeft, t("Назад", "Back"), true, false)
                    .clicked()
            {
                self.go_back(&ctx);
            }
            let title_width =
                (ui.available_width() - if is_library { 92.0 } else { 44.0 }).max(80.0);
            ui.allocate_ui_with_layout(
                egui::vec2(title_width, 36.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    theme::inset_heading(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let count = is_library
                            .then_some(self.library.total)
                            .flatten()
                            .map(|total| total + self.local_liked_shown());
                        let number = count.map(|total| {
                            ui.fonts_mut(|fonts| {
                                fonts.layout_no_wrap(
                                    total.to_string(),
                                    egui::FontId::proportional(16.0),
                                    theme::muted(),
                                )
                            })
                        });
                        let count_width =
                            number.as_ref().map_or(0.0, |galley| galley.size().x + 8.0);
                        let heading_width = (ui.available_width() - count_width).max(0.0);
                        let heading_galley = ui.fonts_mut(|fonts| {
                            fonts.layout_no_wrap(
                                heading.clone(),
                                egui::FontId::new(26.0, theme::semibold()),
                                ui.visuals().text_color(),
                            )
                        });
                        let response = ui.add_sized(
                            egui::vec2(heading_galley.size().x.min(heading_width), 36.0),
                            egui::Label::new(
                                RichText::new(&heading).size(26.0).family(theme::semibold()),
                            )
                            .truncate()
                            .selectable(false),
                        );
                        if let Some(number) = number {
                            let center_y = response.rect.center().y
                                + heading_galley.mesh_bounds.center().y
                                - heading_galley.size().y * 0.5;
                            let (rect, label) = ui.allocate_exact_size(
                                egui::vec2(number.size().x, 36.0),
                                Sense::hover(),
                            );
                            label.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Label,
                                    ui.is_enabled(),
                                    number.text(),
                                )
                            });
                            let pos =
                                egui::pos2(rect.left(), center_y - number.mesh_bounds.center().y);
                            ui.painter().galley(pos, number, theme::muted());
                        }
                        response
                    })
                    .on_hover_text(&heading);
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::compact_button(
                    ui,
                    Icon::Refresh,
                    t("Обновить", "Refresh"),
                    self.session.is_some()
                        && self.pending.is_none()
                        && self.home_request.is_none()
                        && self.artist_popular_request.is_none()
                        && self.page != MusicPage::Recent,
                    false,
                )
                .clicked()
                {
                    ctx.data_mut(|data| data.remove::<(i64, usize, usize)>(pagination_id));
                    if let MusicPage::Collection(id) = self.page.clone() {
                        self.open_collection(&ctx, id, true);
                    } else if matches!(self.page, MusicPage::ArtistPopular(_)) {
                        self.ensure_artist_popular(&ctx, true);
                    } else {
                        self.load_page(&ctx, true);
                    }
                }
                if is_library
                    && icons::compact_button(
                        ui,
                        Icon::Plus,
                        t("Загрузить свой трек", "Upload your track"),
                        self.session
                            .as_ref()
                            .is_some_and(|session| session.music.is_some())
                            && !self.demo,
                        false,
                    )
                    .clicked()
                {
                    self.open_audio_upload();
                }
            });
        });
        if self.page != *rendered_page || self.settings_open {
            return false;
        }
        #[cfg(target_os = "ios")]
        if is_library {
            self.playlists_tile(ui);
        }
        if self.demo {
            ui.label(
                RichText::new(t(
                    "Демо · вымышленные треки, без подключения к VK",
                    "Demo · sample tracks, no VK connection",
                ))
                .color(theme::muted()),
            );
        } else if self.session.is_none() {
            if let Some(error) = self.auth_error.as_ref() {
                let heading = if matches!(
                    error,
                    UiError::Music(WebAudioError::Expired | WebAudioError::WrongAccount)
                ) {
                    t("Сессия VK завершена", "Signed out of VK")
                } else {
                    t("Вход не выполнен", "Not signed in")
                };
                let message = error.message(language);
                Frame::new()
                    .fill(Color32::from_rgb(58, 40, 41))
                    .inner_margin(egui::Margin::same(12))
                    .corner_radius(8)
                    .show(ui, |ui| {
                        ui.label(RichText::new(heading).family(theme::semibold()));
                        ui.label(message);
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(theme::on_primary_text(t(
                                        "Войти",
                                        "Sign in",
                                    )))
                                    .fill(theme::primary()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.open_password_login();
                            }
                            if ui
                                .button(t("Войти по QR-коду", "Sign in with QR code"))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.connect_qr(&ctx);
                            }
                        });
                    });
            } else {
                theme::inset_heading(ui, |ui| {
                    ui.label(
                        RichText::new(t(
                            "Ваша библиотека начнётся с подключения аккаунта",
                            "Connect your account to see your library",
                        ))
                        .color(theme::muted()),
                    )
                });
            }
        }
        ui.add_space(8.0);
        if self.session.is_some() || !self.view_tracks().is_empty() {
            Frame::new()
                .fill(theme::surface())
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 22.0;
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.horizontal(|ui| {
                        icons::show(ui, Icon::Search, theme::muted(), 16.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.filter)
                                // One id wherever the page's top is drawn
                                // (the collapsing top on iOS), so typing
                                // keeps the focus and the keyboard.
                                .id(egui::Id::new("track-list-filter"))
                                .frame(Frame::NONE)
                                .desired_width(ui.available_width())
                                .hint_text(t("Поиск по трекам", "Search tracks")),
                        );
                    });
                });
            ui.add_space(8.0);
        }
        true
    }
    fn content(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        let pagination_id = ui.make_persistent_id("track-autopage");
        let is_library = self.page == MusicPage::Library;
        let rendered_page = self.page.clone();
        self.refresh_library_view();
        if let MusicPage::ArtistLibrary(artist) = &rendered_page {
            self.library_tracks_by(artist);
        }
        // iOS: the top of the page scrolls away with the tracks; it is drawn
        // after the list, where this frame's scroll puts it.
        let collapse = cfg!(target_os = "ios") && self.collapsing_header(is_library);
        let header_top = ui.cursor().min.y;
        if !collapse && !self.content_header(ui, pagination_id, &rendered_page) {
            return;
        }
        let library_error = self
            .audio_error
            .as_ref()
            .filter(|_| is_library)
            .map(|error| {
                let limited = matches!(error, UiError::Music(WebAudioError::Temporary))
                    .then(|| {
                        crate::web_audio::vk_hold_left()
                            .or(self.vk_hold_seen.then_some(Duration::ZERO))
                    })
                    .flatten();
                (error.message(language), limited)
            });
        if let Some((message, limited)) = library_error {
            Frame::new()
                .fill(Color32::from_rgb(58, 40, 41))
                .inner_margin(egui::Margin {
                    left: 8,
                    right: 12,
                    top: 12,
                    bottom: 12,
                })
                .corner_radius(8)
                .show(ui, |ui| {
                    if let Some(left) = limited {
                        ui.label(
                            RichText::new(t(
                                "VK временно ограничил запросы",
                                "VK is limiting requests for now",
                            ))
                            .family(theme::semibold()),
                        );
                        ui.label(t(
                            "Так VK отвечает на слишком частые запросы с вашей сети. Приложение пока не обращается к VK, а потом попробует снова само — музыка загрузится без перезапуска.",
                            "VK does this when your network sends it too many requests. The app is leaving VK alone for now and will try again by itself: music will load without a restart.",
                        ));
                        let seconds = left.as_secs_f32().ceil() as u64;
                        let next = if seconds == 0 {
                            t("Пробуем снова…", "Trying again…").to_owned()
                        } else {
                            format!(
                                "{} {}:{:02}",
                                t("Следующая попытка через", "Next try in"),
                                seconds / 60,
                                seconds % 60
                            )
                        };
                        ui.label(RichText::new(next).small().color(theme::muted()));
                        // The countdown moves once a second.
                        if seconds > 0 {
                            let into = left.as_secs_f32().fract();
                            ui.ctx().request_repaint_after(Duration::from_secs_f32(
                                if into > 0.0 { into } else { 1.0 },
                            ));
                        }
                        return;
                    }
                    ui.label(
                        RichText::new(t("Не удалось загрузить музыку", "Could not load music"))
                            .family(theme::semibold()),
                    );
                    ui.label(message);
                    ui.label(
                        RichText::new(t(
                            "Профиль подключён, но VK не дал доступ к музыке.",
                            "Your profile is connected, but VK did not grant music access.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                });
            ui.add_space(6.0);
        }
        let artist_library = matches!(self.page, MusicPage::ArtistLibrary(_));
        let artist_popular = matches!(self.page, MusicPage::ArtistPopular(_));
        if artist_popular && let Some(error) = &self.artist_popular_error {
            theme::inset_heading(ui, |ui| {
                ui.colored_label(theme::error(), error.localized(language))
            });
        } else if !is_library
            && !artist_library
            && !artist_popular
            && let Some(error) = &self.home_error
        {
            theme::inset_heading(ui, |ui| {
                ui.colored_label(theme::error(), error.localized(language))
            });
        }
        if self.view_tracks().is_empty() && !is_library {
            ui.add_space(28.0);
            if (artist_popular && self.artist_popular_request.is_some())
                || (!artist_popular && !artist_library && self.home_request.is_some())
            {
                theme::inset_heading(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(t("Загружаем треки…", "Loading tracks…"));
                        ui.spinner();
                    })
                });
            } else if (artist_popular && self.artist_popular_error.is_none())
                || (!artist_popular && (self.home_error.is_none() || artist_library))
            {
                theme::inset_heading(ui, |ui| {
                    ui.label(if self.page == MusicPage::Recent {
                        t(
                            "Здесь появятся треки, которые вы слушаете в VK Fast.",
                            "Tracks you listen to in VK Fast will appear here.",
                        )
                    } else if matches!(self.page, MusicPage::ArtistLibrary(_)) {
                        t(
                            "В вашей музыке больше нет треков этого исполнителя.",
                            "My music has no more tracks by this artist.",
                        )
                    } else if artist_popular {
                        t(
                            "VK не вернул популярные треки.",
                            "VK did not return popular tracks.",
                        )
                    } else {
                        t(
                            "VK не вернул треки подборки.",
                            "VK did not return the collection tracks.",
                        )
                    })
                });
            }
            return;
        }
        if self.view_tracks().is_empty() {
            ctx.data_mut(|data| data.remove::<(i64, usize, usize)>(pagination_id));
            if self.pending.is_some() && self.session.is_some() {
                theme::inset_heading(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(t("Загружаем аудиозаписи…", "Loading tracks…"));
                        ui.spinner();
                    })
                });
            } else if self.audio_error.is_none() && self.session.is_some() {
                theme::inset_heading(ui, |ui| {
                    ui.label(if self.library.total == Some(0) {
                        t(
                            "В вашей музыке пока нет треков.",
                            "Your music library is empty.",
                        )
                    } else {
                        t(
                            "VK не вернул треки библиотеки.",
                            "VK did not return the library tracks.",
                        )
                    })
                });
            } else if self.audio_error.is_none() {
                let hero_height = 180.0;
                let top_gap = ((ui.available_height() - hero_height) * 0.25).clamp(0.0, 60.0);
                ui.add_space(top_gap);
                ui.vertical_centered(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(t("Музыка рядом", "Your music, closer")).size(24.0),
                        )
                        .selectable(false),
                    );
                    ui.label(t(
                        "Войдите в VK, чтобы слушать свою музыку.",
                        "Sign in with VK to listen to your music.",
                    ));
                    ui.add_space(18.0);
                    let width = ui.available_width().min(300.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 0.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.push_id("empty-library-login", |ui| self.login_controls(ui));
                        },
                    );
                });
            }
            return;
        }
        let filtering = !self.filter.trim().is_empty();
        let visible = self
            .track_view_cache
            .visible(self.view_tracks(), &self.filter);
        let show_date = track_sort::Extra {
            album: true,
            date: self.show_date_column(),
        };
        let mut shuffle = false;
        let index_width = track_index_width(ui, self.view_tracks().len());
        if !visible.is_empty() && !collapse {
            let sort = self.current_sort();
            if let Some(column) = track_sort::header(
                ui,
                self.language,
                sort,
                show_date,
                index_width,
                true,
                download_app::controls_width(self.track_buttons_lists),
            ) {
                self.set_sort(column);
                ui.ctx().request_repaint();
            }
        }
        // "Shuffle" scrolls with the tracks as the list's first line, with
        // room above it for its highlight. A filtered list would still
        // shuffle all of it: no line then.
        let lead = if filtering || visible.is_empty() {
            0.0
        } else {
            track_sort::SHUFFLE_HOVER_REACH
                + track_sort::SHUFFLE_ROW_HEIGHT
                + track_sort::SHUFFLE_GAP_BELOW
        };
        // The collapsing top's room, as tall as it was last drawn.
        let header_height_id = pagination_id.with("collapsing-header");
        let lead = lead
            + if collapse {
                ctx.data(|data| data.get_temp::<f32>(header_height_id))
                    .unwrap_or(0.0)
            } else {
                0.0
            };
        let language = self.language;
        let visible = self.sorted_rows(visible);
        let tail_mode = self.library_tail_mode();
        if tail_mode && self.library_tail_start.is_none() {
            self.load_library_tail(ui.ctx());
        }
        self.row_number_offset = if tail_mode {
            self.library_tail_start.unwrap_or(0)
        } else {
            0
        };
        if visible.is_empty() {
            let more_to_load = filtering
                && is_library
                && self.audio_error.is_none()
                && if tail_mode {
                    self.library_tail_start != Some(0)
                } else {
                    !self.library.exhausted
                };
            theme::inset_heading(ui, |ui| {
                if more_to_load {
                    ui.horizontal(|ui| {
                        ui.label(t(
                            "Ищем среди остальных треков…",
                            "Searching the rest of your tracks…",
                        ));
                        ui.spinner();
                    })
                    .response
                } else {
                    ui.label(t("Ничего не найдено.", "No matching tracks."))
                }
            });
        }
        let row_height = 54.0;
        let active = self.shows_pause();
        let mut track_action = None;
        let mut metadata_keys = Vec::new();
        let reorder = is_library && self.library_reorderable();
        let scroll = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.style_mut().interaction.selectable_labels = false;
                theme::scroll_rows_led(
                    ui,
                    egui::ScrollArea::vertical()
                        .id_salt((
                            "track-list",
                            match &self.page {
                                MusicPage::Recent => "recent",
                                MusicPage::Collection(id) => id,
                                MusicPage::ArtistLibrary(artist)
                                | MusicPage::ArtistPopular(artist) => artist.id.as_str(),
                                _ => "library",
                            },
                            match &self.page {
                                MusicPage::ArtistLibrary(_) => 1u8,
                                MusicPage::ArtistPopular(_) => 2u8,
                                _ => 0u8,
                            },
                        ))
                        .max_height(ui.available_height().max(row_height))
                        .auto_shrink([false, false]),
                    lead,
                    row_height,
                    visible.len(),
                    |ui, range, lead_rect| {
                        if let Some(place) = lead_rect {
                            let bottom = place.bottom() - track_sort::SHUFFLE_GAP_BELOW;
                            let row = egui::Rect::from_x_y_ranges(
                                place.x_range(),
                                bottom - track_sort::SHUFFLE_ROW_HEIGHT..=bottom,
                            );
                            shuffle = track_sort::shuffle_row_at(ui, row, language, index_width);
                        }
                        let mut visit = |track: &Track| {
                            if track.artists.is_empty()
                                || track.subtitle.is_none()
                                || track.library_liked.is_none()
                            {
                                metadata_keys.push(track.key());
                            }
                        };
                        if reorder {
                            let stride = row_height + ui.spacing().item_spacing.y;
                            let origin_y = ui.max_rect().top() - range.start as f32 * stride;
                            track_action = self.lane_track_rows(
                                ui,
                                "library",
                                origin_y,
                                range,
                                visible.len(),
                                &|row| visible.source_index(row),
                                active,
                                show_date,
                                &mut visit,
                            );
                            return;
                        }
                        for row in range {
                            let i = visible.source_index(row);
                            let Some(track) = self.view_tracks().get(i).cloned() else {
                                continue;
                            };
                            visit(&track);
                            if let Some(action) = self.track_row(ui, &track, i, active, show_date) {
                                track_action = Some(action);
                            }
                        }
                    },
                )
            })
            .inner;
        if collapse
            && !self.collapsed_header(
                ui,
                CollapsedHeader {
                    top: header_top,
                    offset: scroll.state.offset.y,
                    bottom: scroll.inner_rect.bottom(),
                    height_id: header_height_id,
                    pagination_id,
                    show_date,
                    index_width,
                },
                &rendered_page,
            )
        {
            return;
        }
        self.hydrate_metadata(&ctx, metadata_keys, true);
        if shuffle {
            track_action = Some(TrackAction::Shuffle);
        }
        if let Some(action) = track_action {
            self.handle_track_action(&ctx, action);
            if self.page != rendered_page {
                return;
            }
        }
        let near_bottom = scroll.state.offset.y + scroll.inner_rect.height() + row_height * 2.0
            >= scroll.content_size.y;
        // A search in My music looks through all of it: the rest loads page
        // after page while it is typed, as scrolling to the end would.
        let wants_more = near_bottom || (filtering && is_library);
        if !wants_more {
            ctx.data_mut(|data| data.remove::<(i64, usize, usize)>(pagination_id));
        }
        self.row_number_offset = 0;
        if tail_mode {
            // Reversed: scrolling down reads further back from VK's end.
            if wants_more {
                self.load_library_tail(&ctx);
            }
        } else if is_library
            && wants_more
            && self.pending.is_none()
            && self.audio_error.is_none()
            && !self.library.exhausted
            && let Some(session) = &self.session
        {
            let current = (
                session.profile.id,
                self.library.offset,
                self.library.tracks.len(),
            );
            let previous = ctx.data(|data| data.get_temp::<(i64, usize, usize)>(pagination_id));
            // Cached rows can repeat in a fresh pagination sequence. Continue
            // while its logical offset advances; empty/repeated pages stop.
            let progressed =
                previous.is_none_or(|previous| previous.0 != current.0 || previous.1 != current.1);
            if progressed {
                ctx.data_mut(|data| data.insert_temp(pagination_id, current));
                self.load_page(&ctx, false);
            }
        }
        if self.pending.is_some() || (artist_popular && self.artist_popular_request.is_some()) {
            ui.put(
                egui::Rect::from_center_size(
                    scroll.inner_rect.right_bottom() - egui::vec2(14.0, 14.0),
                    egui::vec2(16.0, 16.0),
                ),
                egui::Spinner::new().size(16.0),
            );
        }
    }

    fn track_popup(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
        track: &Track,
        target: Option<track_menu::Target>,
    ) -> Option<TrackAction> {
        self.track_popup_in(ui, response, &[rect], track, target)
    }

    /// The row's menu. `target` is what this frame's right click hit when it
    /// was an artist or album link: that menu opens instead of the track's
    /// and stays until the next right click.
    fn track_popup_in(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        areas: &[egui::Rect],
        track: &Track,
        target: Option<track_menu::Target>,
    ) -> Option<TrackAction> {
        // Child artist/heart controls own their primary clicks. A secondary
        // click anywhere in the visible track region opens the same menu.
        let requested = ui
            .input(|input| {
                input
                    .pointer
                    .button_clicked(egui::PointerButton::Secondary)
                    .then(|| input.pointer.interact_pos())
                    .flatten()
            })
            .is_some_and(|point| {
                ui.is_enabled()
                    && areas
                        .iter()
                        .any(|rect| rect.intersect(ui.clip_rect()).contains(point))
                    && ui.ctx().layer_id_at(point) == Some(ui.layer_id())
            });
        let id = response.id.with(("track-context-menu", track.key()));
        let target_id = id.with("target");
        if requested || response.secondary_clicked() {
            let target = target.unwrap_or_default();
            ui.ctx()
                .data_mut(|data| data.insert_temp(target_id, target));
        }
        let popup = egui::Popup::context_menu(response).id(id);
        let popup = if requested {
            popup.open_memory(egui::SetOpenCommand::Bool(true))
        } else {
            popup
        };
        let language = self.language;
        let connected = !self.demo && self.search_ready();
        popup
            .show(|menu| {
                let target = menu
                    .ctx()
                    .data(|data| data.get_temp::<track_menu::Target>(target_id))
                    .unwrap_or_default();
                let action = match &target {
                    track_menu::Target::Track => return self.track_context_menu(menu, track),
                    track_menu::Target::Artist(artist) => {
                        let follow = self.artist_follow_view(artist);
                        track_menu::show_artist(
                            menu,
                            track_menu::ArtistView {
                                language,
                                artist,
                                connected,
                                followed: follow.as_ref().map(|follow| follow.saved),
                                follow_busy: follow.is_some_and(|follow| follow.busy),
                                blocked: self.blocked_artists.contains(artist),
                            },
                        )
                    }
                    track_menu::Target::Album(album) => {
                        track_menu::show_album(menu, language, album, connected)
                    }
                };
                action.map(|action| TrackAction::Menu(track.clone(), action))
            })
            .and_then(|inner| inner.inner)
    }

    fn track_context_menu(&mut self, ui: &mut egui::Ui, track: &Track) -> Option<TrackAction> {
        let connected = !self.demo && self.search_ready();
        let removable = self.removable_playlist(track);
        let action = track_menu::show(
            ui,
            track_menu::View {
                language: self.language,
                track,
                liked: self.track_is_liked(track),
                like_enabled: crate::local_music::is_local(track)
                    || (connected
                        && self.like_request.is_none()
                        && self.playlist_add_request.is_none()),
                like_pending: self
                    .like_request
                    .as_ref()
                    .is_some_and(|request| request.source.key() == track.key()),
                playlists: &self.editable_playlists,
                playlists_loading: self.playlist_request.is_some() || !self.playlists_requested,
                playlist_busy: self.playlist_add_request.is_some() || self.like_request.is_some(),
                connected,
                disliked: self.disliked.contains(&track.key()),
                dislike_pending: self.dislike_request.is_some(),
                removable_from: removable.as_ref(),
                downloading: self.downloading(track.key()),
            },
        )?;
        Some(TrackAction::Menu(track.clone(), action))
    }

    fn handle_track_menu_action(
        &mut self,
        ctx: &egui::Context,
        track: &Track,
        action: track_menu::Action,
    ) {
        self.track_menu_error = None;
        self.track_menu_notice = None;
        self.like_error = None;
        match action {
            track_menu::Action::AddToQueue => self.add_to_queue(ctx, track.clone(), true),
            track_menu::Action::PlayNext => self.add_to_queue(ctx, track.clone(), false),
            track_menu::Action::ShowInFolder => {
                // Opened by the system, as the logs folder is; the path
                // never reaches the log.
                if let Some(folder) = track
                    .url
                    .as_deref()
                    .and_then(crate::local_music::file_of)
                    .and_then(|file| file.parent().map(std::path::Path::to_path_buf))
                {
                    crate::diagnostics::event("local music", "show in folder");
                    let _ = open::that(folder);
                }
            }
            track_menu::Action::ToggleLike => self.toggle_like(ctx, track.clone()),
            track_menu::Action::ToggleDislike => self.toggle_dislike(ctx, track),
            track_menu::Action::AddToPlaylist(playlist) => {
                self.add_track_to_playlist(ctx, track.clone(), playlist)
            }
            track_menu::Action::RemoveFromPlaylist(playlist) => {
                self.remove_from_playlist(ctx, track, playlist)
            }
            track_menu::Action::TrackMix => self.play_track_mix(
                ctx,
                track
                    .release_key
                    .filter(|key| key.0 != 0 && key.1 > 0)
                    .unwrap_or(track.key()),
            ),
            track_menu::Action::Artist(artist) => {
                self.set_lyrics_fullscreen(ctx, false);
                self.navigate_music(ctx, MusicPage::Artist(artist))
            }
            track_menu::Action::Album => {
                let action = track.album.as_ref().map_or_else(
                    || TrackAction::TrackAlbum(track.key(), track.display_title().into_owned()),
                    |album| TrackAction::Album(album.clone()),
                );
                self.handle_track_action(ctx, action);
            }
            track_menu::Action::CopyLink => {
                let key = track
                    .release_key
                    .filter(|key| key.0 != 0 && key.1 > 0)
                    .unwrap_or(track.key());
                if key.0 != 0 && key.1 > 0 {
                    ctx.copy_text(format!("https://vk.ru/audio{}_{}", key.0, key.1));
                    self.link_copied_notice();
                }
            }
            track_menu::Action::OpenAlbum(album) => {
                self.set_lyrics_fullscreen(ctx, false);
                self.handle_track_action(ctx, TrackAction::Album(album));
            }
            track_menu::Action::CopyArtistLink(artist) => {
                if crate::model::valid_artist_id(&artist.id) {
                    ctx.copy_text(format!("https://vk.ru/artist/{}", artist.id));
                    self.link_copied_notice();
                }
            }
            track_menu::Action::CopyAlbumLink(album) => {
                if let Some(link) = playlist_actions::collection_link(&album, true) {
                    ctx.copy_text(link);
                    self.link_copied_notice();
                }
            }
            track_menu::Action::ArtistMix(artist) => {
                if crate::model::valid_artist_id(&artist.id) {
                    // VK's artist mix takes the artist's own ID as its entity.
                    self.play_catalog_mix(
                        ctx,
                        crate::web_audio::CatalogMix::Artist {
                            entity_id: artist.id,
                        },
                    );
                }
            }
            track_menu::Action::AlbumMix(album) => {
                if self.search_ready() && !self.demo && album.owner_id != 0 && album.id > 0 {
                    self.mix_request = None;
                    self.load_mix_from(
                        ctx,
                        true,
                        Some(MixSeed::Playlist((album.owner_id, album.id))),
                    );
                }
            }
            track_menu::Action::ToggleFollow(artist) => self.toggle_artist_follow(ctx, artist),
            track_menu::Action::ToggleBlock(artist) => self.toggle_artist_block(ctx, &artist),
            track_menu::Action::Download => self.download_track(ctx, track),
            track_menu::Action::RefreshPlaylists => self.load_playlists(ctx, true),
            track_menu::Action::CopyDetails(detail) => {
                let text = detail.text(track);
                if !text.is_empty() {
                    ctx.copy_text(text);
                    self.track_menu_notice = Some((
                        self.language.text("Скопировано", "Copied").into(),
                        Instant::now() + Duration::from_secs(3),
                    ));
                }
            }
        }
    }

    fn link_copied_notice(&mut self) {
        self.track_menu_notice = Some((
            self.language
                .text("Ссылка скопирована", "Link copied")
                .into(),
            Instant::now() + Duration::from_secs(3),
        ));
    }

    fn add_track_to_playlist(&mut self, ctx: &egui::Context, source: Track, target: AlbumRef) {
        if self.demo
            || crate::local_music::is_local(&source)
            || !self.search_ready()
            || self.playlist_add_request.is_some()
            || self.like_request.is_some()
        {
            return;
        }
        if !self
            .editable_playlists
            .iter()
            .any(|playlist| playlist.owner_id == target.owner_id && playlist.id == target.id)
        {
            self.track_menu_error = Some(WebAudioError::Rejected);
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let worker_target = target.clone();
        let source_key = source.key();
        let repaint = self.repaint_target.with_context(ctx);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.like_error = None;
        match thread::Builder::new()
            .name("vk-playlist-add".into())
            .spawn(move || {
                let result =
                    client.add_to_playlist(owner, &worker_target, source_key, &worker_cancel);
                let _ = sender.send(result);
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.playlist_add_request = Some(PlaylistAddRequest {
                    owner,
                    source,
                    target,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.track_menu_error = Some(WebAudioError::Network),
        }
    }

    fn poll_playlist_add(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.playlist_add_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        let request = self
            .playlist_add_request
            .take()
            .expect("Active playlist addition");
        if request.canceled.load(Ordering::Acquire)
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        match result {
            Ok(owned) => {
                if owned.0 == request.owner {
                    self.apply_library_change(ctx, &request.source, LibraryChange::Added(owned));
                }
                let playlist_key = MusicPage::Playlist(request.target.clone())
                    .detail_key()
                    .unwrap();
                let album_key = MusicPage::Album(request.target.clone())
                    .detail_key()
                    .unwrap();
                let active = self.page.detail_key();
                for key in [&playlist_key, &album_key] {
                    if active.as_deref() != Some(key) {
                        self.details.remove(key);
                    }
                }
                if active.as_deref() == Some(&playlist_key) || active.as_deref() == Some(&album_key)
                {
                    self.ensure_detail(ctx, true);
                }
                // A confirmed mutation is a reason to update the sidebar once.
                self.load_playlists(ctx, true);
                self.track_menu_notice = Some((
                    self.language
                        .text("Трек добавлен в плейлист", "Track added to playlist")
                        .into(),
                    Instant::now() + Duration::from_secs(3),
                ));
            }
            Err(WebAudioError::Canceled) => {}
            Err(
                error @ (WebAudioError::Expired
                | WebAudioError::NoSession
                | WebAudioError::WrongAccount),
            ) => {
                self.disconnect_session("track_menu", error);
            }
            Err(error) => self.track_menu_error = Some(error),
        }
        ctx.request_repaint();
    }

    fn track_row(
        &mut self,
        ui: &mut egui::Ui,
        track: &Track,
        index: usize,
        active: bool,
        show_date: track_sort::Extra,
    ) -> Option<TrackAction> {
        let highlighted = self.selected == Some(track.key())
            || self
                .playing
                .as_ref()
                .is_some_and(|current| current.key() == track.key());
        let playing = self
            .playing
            .as_ref()
            .is_some_and(|current| current.key() == track.key());
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 54.0), Sense::hover());
        // Every row can be carried to a playlist or the queue; rows of a
        // reorderable list also move within it.
        let id = ui.id().with(("track-row", track.key(), index));
        let response = ui.interact(rect, id, crate::touch_drag::row_sense(ui, id, rect, true));
        if response.drag_started_by(egui::PointerButton::Primary) {
            if self.row_drag_enabled {
                self.row_drag_started = Some(rect);
            } else if !self.row_drag_lane && crate::track_drag::carried(ui.ctx()).is_none() {
                crate::track_drag::carry(
                    ui.ctx(),
                    crate::track_drag::Carried {
                        track: track.clone(),
                        list: ui.clip_rect(),
                        row: rect,
                        reorder: false,
                    },
                );
            }
        }
        let row_hovered = ui.is_enabled()
            && response.contains_pointer()
            && ui.input(|input| {
                input
                    .pointer
                    .hover_pos()
                    .is_some_and(|point| rect.contains(point))
            });
        ui.painter().rect_filled(
            rect,
            5.0,
            if row_hovered {
                theme::surface()
            } else {
                theme::background()
            },
        );
        let index_width = track_index_width(
            ui,
            self.view_tracks()
                .len()
                .max(index + 1)
                .max(self.row_number_count)
                + self.row_number_offset,
        );
        let unavailable = self.unplayable(track);
        // A local track has only the heart: the other buttons reach VK. The
        // space stays where VK's tracks share the list, so columns line up.
        let local = crate::local_music::is_local(track);
        let buttons = self.list_buttons();
        let mut action = None;
        let mut controls_contain_pointer = false;
        let mut menu_target = None;
        let mut index_contains_pointer = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(("track", track.key(), index))
                .max_rect(rect.shrink2(egui::vec2(4.0, 6.0)))
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if unavailable {
                    ui.set_opacity(ui.opacity() * 0.65);
                    ui.visuals_mut().override_text_color = Some(theme::muted());
                }
                let (index_rect, index_response) =
                    ui.allocate_exact_size(egui::vec2(index_width, 40.0), Sense::click());
                index_contains_pointer = index_response.contains_pointer();
                if index_response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    action = Some(TrackAction::Play(track.key()));
                }
                if playing || row_hovered {
                    icons::play_pause(
                        ui.painter(),
                        ui.id().with("row-play-pause"),
                        egui::Rect::from_center_size(index_rect.center(), egui::vec2(16.0, 16.0)),
                        playing && active,
                        if unavailable {
                            theme::muted()
                        } else if playing {
                            theme::accent()
                        } else {
                            theme::strong()
                        },
                    );
                } else {
                    ui.painter().text(
                        index_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        (index + 1 + self.row_number_offset).to_string(),
                        egui::TextStyle::Small.resolve(ui.style()),
                        if !unavailable && highlighted {
                            theme::accent()
                        } else {
                            theme::muted()
                        },
                    );
                }
                let cover_url = crate::cover_lookup::cover(track);
                let cover = self.covers.show(ui, cover_url.as_deref(), 40.0);
                // "Add to queue" flies this cover to the queue button.
                crate::queue_flight::note_cover(
                    ui.ctx(),
                    track.key(),
                    cover.rect,
                    cover_url.as_deref(),
                );
                let columns =
                    show_date.fit(ui.available_width() - download_app::controls_width(buttons));
                let width = columns.title;
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 40.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_min_width(width);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        // Title and artists centred on the 40 px cover, not
                        // pinned to its top.
                        let title_font = egui::FontId::new(14.0, theme::semibold());
                        let small = egui::TextStyle::Small.resolve(ui.style());
                        let (title_height, artist_height) = ui.fonts_mut(|fonts| {
                            (
                                fonts.row_height(&title_font),
                                fonts.row_height(&small).max(16.0),
                            )
                        });
                        ui.add_space(((40.0 - title_height - 3.0 - artist_height) * 0.5).max(0.0));
                        ui.add(
                            egui::Label::new(theme::track_title(
                                track,
                                if unavailable {
                                    theme::muted()
                                } else if highlighted {
                                    theme::accent()
                                } else {
                                    ui.visuals().text_color()
                                },
                                egui::FontId::new(14.0, theme::semibold()),
                            ))
                            .truncate()
                            .selectable(false),
                        );
                        let badge = theme::explicit_badge(
                            ui.ctx(),
                            Some(track),
                            egui::TextStyle::Small.resolve(ui.style()).size,
                        );
                        let (clicked, secondary) = theme::badged_line(ui, badge, |ui| {
                            detail_ui::artist_links_clicks(
                                ui,
                                &track.artists,
                                &track.artist,
                                egui::TextStyle::Small.resolve(ui.style()),
                            )
                        });
                        if let Some(artist) = clicked {
                            action = Some(TrackAction::Artist(artist));
                        }
                        if let Some(artist) = secondary {
                            menu_target = Some(track_menu::Target::Artist(artist));
                        }
                    },
                );
                if let Some(album_width) = columns.album {
                    ui.allocate_ui_with_layout(
                        egui::vec2(album_width, 40.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(album_width);
                            if let Some(label) = self.album_titles.label(track)
                                && let Some(album) = self.album_titles.named(track)
                            {
                                let link = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(label).color(theme::muted()),
                                        )
                                        .truncate()
                                        .selectable(false)
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if link.hovered() {
                                    ui.painter().hline(
                                        link.rect.x_range(),
                                        link.rect.bottom() - 1.0,
                                        egui::Stroke::new(1.0, theme::muted()),
                                    );
                                }
                                controls_contain_pointer |= link.contains_pointer();
                                if link.secondary_clicked() {
                                    menu_target = Some(track_menu::Target::Album(album.clone()));
                                }
                                if link.clicked() {
                                    action = Some(TrackAction::Album(album));
                                }
                            } else if let Some(album) = self.local_album(track) {
                                // A file's album tag: no page to open.
                                ui.add(
                                    egui::Label::new(RichText::new(album).color(theme::muted()))
                                        .truncate()
                                        .selectable(false),
                                );
                            }
                        },
                    );
                }
                if let Some(date_width) = columns.date {
                    let label = track
                        .added
                        .map(|added| track_sort::date_label(added, self.language))
                        .unwrap_or_default();
                    ui.allocate_ui_with_layout(
                        egui::vec2(date_width, 40.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(date_width);
                            ui.add(
                                egui::Label::new(RichText::new(label).color(theme::muted()))
                                    .truncate()
                                    .selectable(false),
                            );
                        },
                    );
                }
                let row_buttons = if local {
                    local_music_app::local_buttons(buttons)
                } else {
                    buttons
                };
                for button in crate::track_buttons::Button::ROW {
                    if !buttons.has(button) {
                        continue;
                    }
                    if !row_buttons.has(button) {
                        // Keep the button's slot so the heart and duration stay
                        // aligned with VK tracks in the same list.
                        ui.allocate_space(egui::vec2(22.0, 22.0));
                        continue;
                    }
                    let response = self.track_button(ui, track, button);
                    controls_contain_pointer |= response.contains_pointer();
                    if response.clicked() {
                        action = Some(Self::track_button_action(track, button));
                    }
                }
                ui.add(
                    egui::Label::new(RichText::new(track.duration_label()).color(theme::muted()))
                        .selectable(false),
                );
            },
        );
        if let Some(intent) = self.track_popup(ui, &response, rect, track, menu_target) {
            action = Some(intent);
        }
        release_pointer_focus(&response);
        ui.advance_cursor_after_rect(rect);
        let row_clicked = action.is_none()
            && !controls_contain_pointer
            && !index_contains_pointer
            && response.clicked_by(egui::PointerButton::Primary);
        let play = if self.double_click_to_play {
            track_double_click(ui, &response, row_clicked)
        } else {
            row_clicked
        };
        if play {
            action = Some(TrackAction::Play(track.key()));
        }
        action
    }

    fn handle_track_action(&mut self, ctx: &egui::Context, action: TrackAction) {
        if self.lyrics.fullscreen
            && matches!(
                &action,
                TrackAction::Artist(_) | TrackAction::Album(_) | TrackAction::TrackAlbum(..)
            )
        {
            self.set_lyrics_fullscreen(ctx, false);
        }
        match action {
            TrackAction::Reorder(moved) => self.reorder_view(ctx, moved),
            TrackAction::Menu(track, action) => self.handle_track_menu_action(ctx, &track, action),
            TrackAction::ToggleLike(track) => self.toggle_like(ctx, track),
            TrackAction::Artist(artist) => self.navigate_music(ctx, MusicPage::Artist(artist)),
            TrackAction::Album(album) => self.navigate_music(ctx, MusicPage::Album(album)),
            TrackAction::TrackAlbum(key, title) => {
                self.navigate_music(ctx, MusicPage::TrackAlbum(key, title))
            }
            TrackAction::Shuffle => self.shuffle_view(ctx),
            TrackAction::Play(key) => {
                if self.demo {
                    self.selected = Some(key);
                } else if self
                    .playing
                    .as_ref()
                    .is_some_and(|track| track.key() == key)
                {
                    self.toggle_playback(ctx);
                } else {
                    self.play_from_view(ctx, key);
                }
            }
        }
    }

    /// The seek bar in `control_rect`: drags, loading glow and the seek
    /// it commits. Returns the position to show and the bar's response.
    fn seek_control(
        &mut self,
        ui: &mut egui::Ui,
        control_rect: egui::Rect,
        duration: u32,
        snapshot: &crate::playback::Snapshot,
        resolving: bool,
    ) -> (f64, egui::Response) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let mut position = bounded_track_position(
            if duration == 0 {
                snapshot.position
            } else {
                self.seek_position.unwrap_or(snapshot.position)
            },
            duration,
        );
        // An unknown total has no meaningful progress fraction. Keep
        // its committed time visible without filling the disabled bar.
        let mut progress = if duration == 0 { 0.0 } else { position };
        let can_seek = self.playing.is_some()
            && !resolving
            && duration > 0
            && matches!(
                &snapshot.state,
                PlaybackState::Playing
                    | PlaybackState::Paused
                    | PlaybackState::Loading
                    | PlaybackState::Ended
            );
        // Fetching the link, or buffering from VK before the first
        // sound; a track the cache keeps whole loads from disk.
        let paused_buffering = snapshot.state == PlaybackState::Paused
            && !self.playing_offline
            && self.resume_position.is_none()
            && snapshot.buffered_until <= snapshot.position + 0.05;
        let waiting = waits_on_network(
            self.playing.is_some(),
            resolving,
            &snapshot.state,
            self.playing_offline,
        ) || (self.playing.is_some() && paused_buffering);
        let now = ui.input(|input| input.time);
        let since = if waiting {
            *self.loading_since.get_or_insert(now)
        } else {
            self.loading_since = None;
            now
        };
        let loading = waiting && now - since >= LOADING_GLOW_DELAY;
        if waiting && !loading {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    (LOADING_GLOW_DELAY - (now - since)).max(0.0),
                ));
        }
        self.seek_pixels = control_rect.width() * ui.ctx().pixels_per_point();
        let response = ui
            .scope_builder(
                egui::UiBuilder::new()
                    .id_salt(("seek-control", self.playing.as_ref().map(Track::key)))
                    .max_rect(control_rect)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.add_enabled_ui(can_seek, |ui| {
                        seek_bar::show(
                            ui,
                            &mut progress,
                            seek_bar::Progress {
                                duration: f64::from(duration.max(1)),
                                width: control_rect.width(),
                                label: t("Позиция воспроизведения", "Playback position"),
                                loading,
                            },
                        )
                    })
                    .inner
                },
            )
            .inner;
        if duration > 0 {
            position = progress;
        }
        if let Some(target) = seek_commit(
            &mut self.seek_position,
            position,
            f64::from(duration.max(1)),
            &response,
        ) {
            position = target;
            crate::diagnostics::event(
                "playback",
                &format!(
                    "seek to {:.0}% of the track",
                    target / f64::from(duration.max(1)) * 100.0
                ),
            );
            self.cancel_mix_start();
            self.mix_advance = false;
            self.home_autoplay = None;
            self.advance_on_load = false;
            self.finished_handled = false;
            self.commit_playback_seek(target);
        }
        (position, response)
    }

    fn player_bar(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.y = 4.0;
        let snapshot = self.playback_snapshot();
        let resolving = self.playback_pending.is_some();
        let active = self.shows_pause();
        let ready = !self.demo
            && self.session.is_some()
            && (self.playing.is_some()
                || !self.view_tracks().is_empty()
                || self.play_order.has_added());
        let track = self.playing.as_ref().or_else(|| {
            self.library
                .tracks
                .iter()
                .find(|track| Some(track.key()) == self.selected)
        });
        let duration = track.map_or(0, |track| track.duration);
        let time_key = track.map(Track::key);
        let time_slots = match self.time_slots {
            Some(slots) if slots.key == time_key && slots.duration == duration => slots,
            _ => {
                let slots = PlayerTimeSlots {
                    key: time_key,
                    duration,
                    width: time_slot_width(
                        ui,
                        if duration == 0 {
                            snapshot.position.ceil() as u32
                        } else {
                            duration
                        },
                    ),
                };
                self.time_slots = Some(slots);
                slots
            }
        };
        let title_track = track.cloned();
        let bitrate_label = self
            .show_bitrate
            .then_some(())
            .and(track)
            .filter(|track| {
                self.playing
                    .as_ref()
                    .is_some_and(|playing| playing.key() == track.key())
            })
            .zip(self.session.as_ref())
            .and_then(|(track, session)| {
                crate::playback::bitrate(CacheKey {
                    account_id: session.profile.id,
                    owner_id: track.owner_id,
                    track_id: track.id,
                    duration: track.duration,
                })
            })
            .map(|kbps| kbps.to_string());
        let has_track = track.is_some();
        // A local file has only the heart: the others reach VK.
        let player_buttons = if track.is_some_and(crate::local_music::is_local) {
            local_music_app::local_buttons(self.track_buttons_player)
        } else {
            self.track_buttons_player
        };
        let track_key = track.map(Track::key);
        let artists = track.map_or_else(Vec::new, |track| track.artists.clone());
        let album = track.and_then(|track| track.album.clone());
        let mut metadata_action = None;
        let cover_url = track
            .and_then(|track| crate::cover_lookup::cover(track).map(std::borrow::Cow::into_owned));
        let title = track.map_or_else(
            || t("Выберите трек", "Choose a track").to_owned(),
            |track| track.display_title().into_owned(),
        );
        let artist = track
            .map_or(
                t(
                    "Нажмите на трек в библиотеке",
                    "Click a track in your library",
                ),
                |track| track.artist.as_str(),
            )
            .to_owned();
        let (body, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 80.0), Sense::hover());
        let seek_row = player_seek_rect(body, self.compact_seek_bar, time_slots.width);
        let panel_top = body.top() - f32::from(PLAYER_PADDING_Y);
        let row = egui::Rect::from_center_size(
            egui::pos2(body.center().x, (panel_top + seek_row.center().y) * 0.5),
            egui::vec2(body.width(), 44.0),
        );
        let transport = egui::Rect::from_center_size(
            row.center(),
            egui::vec2(PLAYER_TRANSPORT_WIDTH, row.height()),
        );
        let side_row = if self.compact_seek_bar {
            egui::Rect::from_center_size(body.center(), egui::vec2(body.width(), 64.0))
        } else {
            row
        };
        let artwork_size = if self.compact_seek_bar { 64.0 } else { 40.0 };
        let title_font = egui::FontId::new(14.0, theme::semibold());
        let artist_font = egui::TextStyle::Small.resolve(ui.style());
        let (title_line_height, artist_line_height) = ui.fonts_mut(|fonts| {
            (
                fonts.row_height(&title_font).max(22.0),
                fonts.row_height(&artist_font).max(16.0),
            )
        });
        let metadata_height = title_line_height + artist_line_height + 2.0;
        let metadata_right = if self.compact_seek_bar {
            seek_row.left().min(transport.left()) - PLAYER_COLUMN_GAP
        } else {
            transport.left() - PLAYER_COLUMN_GAP
        };
        let metadata = egui::Rect::from_min_max(
            side_row.min,
            egui::pos2(metadata_right.max(side_row.left()), side_row.bottom()),
        );
        let mut menu_areas = Vec::with_capacity(2);
        let mut menu_target = None;
        let mut artwork_rect = None;
        let mut cover_fullscreen = None;
        let metadata_response = ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("player-metadata")
                .max_rect(metadata)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(metadata));
                // While the cover flies back from fullscreen lyrics, its
                // place waits for it.
                let artwork = if self
                    .cover_flight
                    .hides_home_cover(crate::cover_flight::Home::Player)
                {
                    ui.allocate_exact_size(egui::vec2(artwork_size, artwork_size), Sense::hover())
                        .1
                } else {
                    self.covers.show(ui, cover_url.as_deref(), artwork_size)
                };
                self.cover_flight.saw_player(ui.ctx(), artwork.rect);
                if self.cover_opens_fullscreen && has_track {
                    artwork_rect = Some(artwork.rect);
                    let fullscreen = self.lyrics.fullscreen;
                    let response = ui
                        .interact(
                            artwork.rect,
                            ui.id().with("player-fullscreen"),
                            Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(if fullscreen {
                            t("Выйти из полноэкранного режима", "Exit fullscreen")
                        } else {
                            t("На весь экран", "Fullscreen lyrics")
                        });
                    if response.hovered() {
                        // The lyrics panel's own fullscreen icon, in the
                        // accent of the seek bar's played part.
                        crate::home_ui::cover_icon_in(
                            ui.painter(),
                            artwork.rect,
                            if fullscreen {
                                Icon::Collapse
                            } else {
                                Icon::Expand
                            },
                            theme::accent(),
                        );
                    }
                    if response.clicked() {
                        cover_fullscreen = Some(!fullscreen);
                    }
                } else if let Some(album) = &album {
                    artwork_rect = Some(artwork.rect);
                    let response = ui
                        .interact(artwork.rect, ui.id().with("player-album"), Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(language.text("Открыть альбом", "Open album"));
                    if response.clicked() {
                        metadata_action = Some(TrackAction::Album(album.clone()));
                    }
                }
                let cover_gap = ui.spacing().item_spacing.x;
                let heart_gap = 10.0;
                let action_gap = 6.0;
                let shown = player_buttons.count() as f32;
                let actions_width = (shown * 22.0 + (shown - 1.0).max(0.0) * action_gap).max(0.0);
                let max_text_width = (metadata.width()
                    - artwork_size
                    - cover_gap
                    - if has_track {
                        actions_width + heart_gap
                    } else {
                        0.0
                    })
                .max(0.0);
                let title_job = title_track.as_ref().map_or_else(
                    || {
                        egui::text::LayoutJob::simple_singleline(
                            title.clone(),
                            title_font.clone(),
                            ui.visuals().text_color(),
                        )
                    },
                    |track| {
                        theme::track_title(track, ui.visuals().text_color(), title_font.clone())
                    },
                );
                let title_width = ui.painter().layout_job(title_job.clone()).size().x;
                // The playing track's measured bitrate after its title, on
                // the title's baseline; the title gives way to it.
                let bitrate = bitrate_label.as_ref().map(|label| {
                    ui.painter().layout_no_wrap(
                        label.clone(),
                        egui::FontId::new(BITRATE_PILL_FONT, theme::semibold()),
                        theme::muted(),
                    )
                });
                let bitrate_width = bitrate
                    .as_ref()
                    .map_or(0.0, |galley| bitrate_pill_width(galley) + 6.0);
                let artist_width = ui.fonts_mut(|fonts| {
                    let mut width = |text: &str| {
                        fonts
                            .layout_no_wrap(text.to_owned(), artist_font.clone(), theme::muted())
                            .size()
                            .x
                    };
                    if artists.is_empty() {
                        width(&artist)
                    } else {
                        let separator = width(", ");
                        artists
                            .iter()
                            .map(|artist| width(&artist.name))
                            .sum::<f32>()
                            + separator * artists.len().saturating_sub(1) as f32
                    }
                });
                let artist_badge =
                    theme::explicit_badge(ui.ctx(), title_track.as_ref(), artist_font.size);
                let artist_width =
                    artist_width + artist_badge.map_or(0.0, |size| size + theme::EXPLICIT_GAP);
                let text_width = (title_width + bitrate_width)
                    .max(artist_width)
                    .ceil()
                    .min(max_text_width);
                ui.spacing_mut().item_spacing.x = heart_gap;
                ui.allocate_ui_with_layout(
                    egui::vec2(text_width, metadata_height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), title_line_height),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let width = title_width
                                    .min((ui.available_width() - bitrate_width).max(0.0));
                                let title_response = ui.add_sized(
                                    egui::vec2(width, title_line_height),
                                    egui::Label::new(title_job.clone())
                                        .truncate()
                                        .selectable(false)
                                        .sense(if has_track {
                                            Sense::click()
                                        } else {
                                            Sense::hover()
                                        }),
                                );
                                menu_areas.push(title_response.rect);
                                if let Some(galley) = bitrate.clone() {
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(bitrate_pill_width(&galley), title_line_height),
                                        Sense::hover(),
                                    );
                                    // Centred on the title's letters: from
                                    // its capitals to its baseline.
                                    let title_galley = ui.painter().layout_job(title_job.clone());
                                    let baseline = title_galley.rows.first().map_or(
                                        title_galley.size().y,
                                        |row| {
                                            row.pos.y
                                                + row
                                                    .glyphs
                                                    .first()
                                                    .map_or(row.height(), |glyph| glyph.pos.y)
                                        },
                                    );
                                    let title_top = title_response.rect.center().y
                                        - title_galley.size().y * 0.5;
                                    let middle = title_top + baseline
                                        - title_font.size * INTER_CAP_HEIGHT * 0.5;
                                    paint_bitrate_pill(
                                        ui.painter(),
                                        egui::pos2(rect.left(), middle),
                                        galley,
                                        ui.visuals().widgets.inactive.bg_fill,
                                    );
                                }
                                if let Some(key) = track_key
                                    && title_response
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(t(
                                            "Открыть альбом / сингл",
                                            "Open album / single",
                                        ))
                                        .clicked()
                                {
                                    metadata_action = Some(album.as_ref().map_or_else(
                                        || TrackAction::TrackAlbum(key, title.clone()),
                                        |album| TrackAction::Album(album.clone()),
                                    ));
                                }
                            },
                        );
                        menu_areas.push(egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(
                                artist_width.min(ui.available_width().max(0.0)),
                                artist_line_height,
                            ),
                        ));
                        if has_track {
                            let (clicked, secondary) = theme::badged_line(ui, artist_badge, |ui| {
                                detail_ui::artist_links_clicks(
                                    ui,
                                    &artists,
                                    &artist,
                                    artist_font.clone(),
                                )
                            });
                            if let Some(artist) = clicked {
                                metadata_action = Some(TrackAction::Artist(artist));
                            }
                            if let Some(artist) = secondary {
                                menu_target = Some(track_menu::Target::Artist(artist));
                            }
                        } else {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&artist)
                                        .font(artist_font.clone())
                                        .color(theme::muted()),
                                )
                                .truncate()
                                .selectable(false),
                            );
                        }
                    },
                );
                if let Some(track) = &title_track {
                    let (slot, _) = ui.allocate_exact_size(
                        egui::vec2(actions_width, metadata_height),
                        Sense::hover(),
                    );
                    let middle = (title_line_height * 0.5
                        + title_line_height
                        + 2.0
                        + artist_line_height * 0.5)
                        * 0.5;
                    let actions = egui::Rect::from_center_size(
                        egui::pos2(slot.center().x, slot.top() + middle),
                        egui::vec2(actions_width, 22.0),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .id_salt("player-track-actions")
                            .max_rect(actions)
                            .layout(Layout::left_to_right(Align::Center)),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = action_gap;
                            for button in crate::track_buttons::Button::ALL {
                                if player_buttons.has(button)
                                    && self.track_button(ui, track, button).clicked()
                                {
                                    metadata_action =
                                        Some(Self::track_button_action(track, button));
                                }
                            }
                        },
                    );
                }
            },
        );
        if let Some(track) = &title_track
            && let Some(action) = self.track_popup_in(
                ui,
                &metadata_response.response,
                &menu_areas,
                track,
                menu_target,
            )
        {
            metadata_action = Some(action);
        }
        if let Some(action) = metadata_action {
            self.handle_track_action(&ctx, action);
        }
        if let Some(fullscreen) = cover_fullscreen {
            // From the player's cover, and back to it.
            self.set_lyrics_fullscreen_from(
                &ctx,
                fullscreen,
                Some(crate::cover_flight::Home::Player),
            );
        }
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("player-transport")
                .max_rect(transport)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let shuffle = icons::toggle_button(
                    ui,
                    Icon::Shuffle,
                    if self.play_order.shuffle() {
                        t("Перемешивание: вкл.", "Shuffle: on")
                    } else {
                        t("Перемешивание: выкл.", "Shuffle: off")
                    },
                    ready,
                    self.play_order.shuffle(),
                );
                release_pointer_focus(&shuffle);
                if shuffle.clicked() {
                    self.toggle_shuffle();
                }
                let previous = icons::compact_button(
                    ui,
                    Icon::Previous,
                    t("Предыдущий трек", "Previous track"),
                    ready && (self.playing.is_some() || self.adjacent_track(false).is_some()),
                    false,
                );
                release_pointer_focus(&previous);
                if previous.clicked() {
                    self.previous_track(&ctx, true);
                }
                let play = icons::compact_button(
                    ui,
                    if active { Icon::Pause } else { Icon::Play },
                    if active {
                        t("Пауза", "Pause")
                    } else {
                        t("Воспроизвести", "Play")
                    },
                    ready && !resolving,
                    true,
                );
                release_pointer_focus(&play);
                if play.clicked() {
                    self.toggle_playback(&ctx);
                }
                let next = icons::compact_button(
                    ui,
                    Icon::Next,
                    t("Следующий трек", "Next track"),
                    ready && self.next_available(),
                    false,
                );
                release_pointer_focus(&next);
                if next.clicked() {
                    self.next_track(&ctx);
                }
                let repeat = self.play_order.repeat();
                let repeat_label = match repeat {
                    RepeatMode::Off => t("Повтор: выключен", "Loop: off"),
                    RepeatMode::All => t("Повтор очереди", "Loop: queue"),
                    RepeatMode::One => t("Повтор трека", "Loop: track"),
                };
                let repeat_button = icons::toggle_button(
                    ui,
                    if repeat == RepeatMode::One {
                        Icon::LoopOne
                    } else {
                        Icon::Loop
                    },
                    repeat_label,
                    ready,
                    repeat != RepeatMode::Off,
                );
                release_pointer_focus(&repeat_button);
                if repeat_button.clicked() {
                    self.play_order.cycle_repeat();
                    self.save_playback_modes();
                }
            },
        );
        let volume_left = if self.compact_seek_bar {
            (side_row.right() - 252.0).max(seek_row.right() + PLAYER_COLUMN_GAP)
        } else {
            side_row.right() - 252.0
        };
        let volume_rect = egui::Rect::from_min_max(
            egui::pos2(volume_left.min(side_row.right()), side_row.top()),
            side_row.max,
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("player-volume")
                .max_rect(volume_rect)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(volume_rect));
                ui.spacing_mut().item_spacing.x = 4.0;
                let mut volume = snapshot.volume;
                let volume_width = (volume_rect.width() - 124.0).clamp(17.0, 120.0);
                let response =
                    seek_bar::volume(ui, &mut volume, volume_width, t("Громкость", "Volume"));
                if response.changed() {
                    self.player.set_volume(volume);
                    self.volume_save_at = Some(Instant::now() + Duration::from_millis(500));
                }
                release_pointer_focus(&response);
                response.on_hover_text(if self.volume_save_failed {
                    t(
                        "Не удалось сохранить громкость",
                        "Could not save the volume",
                    )
                    .into()
                } else {
                    format!("{}: {:.0}%", t("Громкость", "Volume"), volume * 100.0)
                });
                let mute = icons::toggle_button_sized(
                    ui,
                    Icon::volume(volume),
                    if volume > 0.0 {
                        t("Выключить звук", "Mute")
                    } else {
                        t("Включить звук", "Unmute")
                    },
                    true,
                    false,
                    32.0,
                );
                release_pointer_focus(&mute);
                if mute.clicked() {
                    self.player.toggle_mute();
                    self.volume_save_at = Some(Instant::now() + Duration::from_millis(500));
                }
                let queue = icons::toggle_button_sized(
                    ui,
                    Icon::Queue,
                    t("Очередь", "Queue"),
                    true,
                    self.queue_ui.open,
                    32.0,
                );
                release_pointer_focus(&queue);
                crate::queue_flight::note_target(&ctx, queue.rect);
                if queue.clicked() {
                    self.toggle_queue(&ctx);
                }
                let lyrics = icons::toggle_button_sized(
                    ui,
                    Icon::Lyrics,
                    t("Текст", "Lyrics"),
                    true,
                    self.lyrics.active && self.lyrics.open,
                    32.0,
                );
                release_pointer_focus(&lyrics);
                if lyrics.clicked() {
                    self.toggle_lyrics(&ctx);
                }
            },
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("player-position")
                .max_rect(seek_row)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let gap = PLAYER_TIME_GAP;
                let elapsed_rect = egui::Rect::from_min_size(
                    seek_row.min,
                    egui::vec2(time_slots.width, seek_row.height()),
                );
                let duration_rect = egui::Rect::from_min_max(
                    egui::pos2(seek_row.right() - time_slots.width, seek_row.top()),
                    seek_row.max,
                );
                let control_rect = egui::Rect::from_min_max(
                    egui::pos2(elapsed_rect.right() + gap, seek_row.top()),
                    egui::pos2(duration_rect.left() - gap, seek_row.bottom()),
                );
                let (position, response) =
                    self.seek_control(ui, control_rect, duration, &snapshot, resolving);
                release_pointer_focus(&response);
                paint_time(
                    ui,
                    elapsed_rect,
                    time_label(position),
                    egui::Align2::RIGHT_CENTER,
                    "elapsed-time",
                );
                paint_time(
                    ui,
                    duration_rect,
                    time_label(f64::from(duration)),
                    egui::Align2::LEFT_CENTER,
                    "track-duration",
                );
            },
        );
        if let Some(error) = &self.playback_error {
            ui.colored_label(theme::error(), error.message(language));
        } else if let PlaybackState::Failed(error) = &snapshot.state {
            ui.colored_label(
                theme::error(),
                UiError::Playback(error.clone()).message(language),
            );
        } else if self.demo {
            ui.label(
                RichText::new(t(
                    "Демо: вымышленные треки без аудио",
                    "Demo: sample tracks without audio",
                ))
                .small()
                .color(theme::muted()),
            );
        }
        // In the player only the cover, the title and the artists are links
        // with a hand; buttons and sliders keep the arrow. Menus opened over
        // the bar are another layer and keep their own cursor.
        // The whole bar with its padding: egui takes a widget as hovered a
        // few points past its edge, so the seek bar reaches into the padding.
        let bar = egui::Rect::from_min_max(
            egui::pos2(body.left() - 16.0, panel_top),
            body.max + egui::vec2(16.0, f32::from(PLAYER_PADDING_Y)),
        );
        if let Some(pointer) = ctx.pointer_hover_pos()
            && bar.contains(pointer)
            && ctx.layer_id_at(pointer) == Some(ui.layer_id())
            && !menu_areas
                .iter()
                .chain(artwork_rect.iter())
                .any(|area| area.contains(pointer))
            && ctx.output(|output| output.cursor_icon) == egui::CursorIcon::PointingHand
        {
            ctx.set_cursor_icon(egui::CursorIcon::Default);
        }
    }

    fn qr_accepts_code(&self) -> bool {
        self.qr_texture.is_some()
            && self.qr_pending.is_some()
            && self
                .qr_expires
                .is_some_and(|deadline| deadline > Instant::now())
            && matches!(
                self.qr_stage,
                qr_auth::Stage::Scanned | qr_auth::Stage::Confirming
            )
    }

    fn qr_window(&mut self, ctx: &egui::Context) -> Option<QrWindowLayout> {
        if !self.qr_open {
            return None;
        }
        let code_entry = self.qr_accepts_code();
        let error = self
            .qr_error
            .as_ref()
            .map(|error| error.message(self.language));
        let output = crate::qr_login_ui::show(
            ctx,
            crate::qr_login_ui::View {
                language: self.language,
                texture: self.qr_texture.as_ref(),
                stage: self.qr_stage,
                pending: self.qr_pending.is_some(),
                remaining: self
                    .qr_expires
                    .map(|deadline| deadline.saturating_duration_since(Instant::now()).as_secs()),
                code_entry,
                code: &mut self.qr_code_input,
                error: error.as_deref(),
            },
        );
        match output.action {
            Some(crate::qr_login_ui::Action::Cancel) => {
                self.cancel_qr();
                if self.session.is_none() && !self.demo && self.pending.is_none() {
                    self.restore_session(ctx);
                }
            }
            Some(crate::qr_login_ui::Action::Refresh) => self.connect_qr(ctx),
            Some(crate::qr_login_ui::Action::Submit) => {
                if let Some(control) = &self.qr_control {
                    self.qr_error = None;
                    control.submit_code(std::mem::take(&mut self.qr_code_input));
                }
            }
            Some(crate::qr_login_ui::Action::UsePassword) => self.open_password_login(),
            None => {}
        }
        Some(output.layout)
    }

    fn password_window(&mut self, ctx: &egui::Context) {
        if !self.password_login.open {
            return;
        }
        let error = self
            .password_login
            .error
            .as_ref()
            .map(|error| error.message(self.language));
        let sms_notice = self.password_login.sms_notice.map(|_| {
            let base = self.language.text("Код отправлен по SMS", "SMS code sent");
            let prompt_shows_mask = matches!(
                self.password_login.code_method,
                Some(password_auth::ValidationMethod::Sms | password_auth::ValidationMethod::Call)
            );
            match self
                .password_login
                .code_mask
                .as_deref()
                .filter(|mask| !mask.is_empty() && !prompt_shows_mask)
            {
                Some(mask) => format!("{base} ({mask})."),
                None => format!("{base}."),
            }
        });
        let action = crate::password_login_ui::show(
            ctx,
            crate::password_login_ui::View {
                language: self.language,
                login: &mut self.password_login.login,
                password: &mut self.password_login.password,
                show_password: &mut self.password_login.show_password,
                code: &mut self.password_login.code,
                stage: self.password_login.stage,
                pending: self.password_login.pending.is_some(),
                code_method: self.password_login.code_method,
                code_mask: self.password_login.code_mask.as_deref(),
                can_request_sms: self.password_login.can_request_sms,
                sms_notice: sms_notice.as_deref(),
                error: error.as_deref(),
            },
        );
        match action {
            Some(crate::password_login_ui::Action::Cancel) => {
                self.cancel_password_login();
                if self.session.is_none() && !self.demo && self.pending.is_none() {
                    self.restore_session(ctx);
                }
            }
            Some(crate::password_login_ui::Action::SubmitCredentials) => {
                self.submit_password_login(ctx);
            }
            Some(crate::password_login_ui::Action::SubmitCode) => {
                if let Some(control) = &self.password_login.control {
                    self.password_login.error = None;
                    self.password_login.sms_notice = None;
                    control.submit_code(std::mem::take(&mut self.password_login.code));
                }
            }
            Some(crate::password_login_ui::Action::RequestSms) => {
                if let Some(control) = &self.password_login.control {
                    self.password_login.error = None;
                    control.request_sms();
                }
            }
            Some(crate::password_login_ui::Action::UseQr) => {
                self.connect_qr(ctx);
            }
            None => {}
        }
    }

    /// The choice of how long an unplayed track stays in the audio cache.
    fn cache_age_setting(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let name = |days: u16| match days {
            0 => language.text("Никогда", "Never").to_owned(),
            days => match language {
                Language::Russian => format!("{days} дней"),
                Language::English => format!("{days} days"),
            },
        };
        ui.label(language.text(
            "Удалять треки, которые не слушали",
            "Remove tracks not played",
        ));
        let previous = self.cache_max_age_days;
        ui.add_enabled_ui(self.audio_cache.is_some(), |ui| {
            egui::ComboBox::from_id_salt("settings-cache-age")
                .width(200.0)
                .selected_text(name(self.cache_max_age_days))
                .show_ui(ui, |ui| {
                    for days in preferences::CACHE_AGE_CHOICES {
                        ui.selectable_value(&mut self.cache_max_age_days, days, name(days));
                    }
                });
        });
        if self.cache_max_age_days != previous {
            crate::diagnostics::event(
                "settings",
                &format!("cache age days={}", self.cache_max_age_days),
            );
            self.cache_save_failed =
                preferences::save_cache_max_age_days(self.cache_max_age_days).is_err();
            // The new age applies at once; info is refreshed with it.
            self.cache_swept_at = None;
            self.sweep_audio_cache(ui.ctx());
        }
    }

    /// Remove the cached tracks left unplayed past the chosen age: at start,
    /// then twice a day while the app runs (in the tray, too), off the UI
    /// thread.
    fn sweep_audio_cache(&mut self, ctx: &egui::Context) {
        const EVERY: Duration = Duration::from_secs(12 * 3600);
        let Some(cache) = &self.audio_cache else {
            return;
        };
        if self.cache_pending.is_some() {
            return;
        }
        if cache.needs_startup() {
            self.cache_swept_at = Some(Instant::now());
            self.start_cache_job(ctx, CacheAction::Startup(self.cache_max_age_days));
            return;
        }
        if self.cache_max_age_days == 0
            || self.cache_swept_at.is_some_and(|at| at.elapsed() < EVERY)
        {
            return;
        }
        self.cache_swept_at = Some(Instant::now());
        self.start_cache_job(ctx, CacheAction::Sweep(self.cache_max_age_days));
    }

    fn start_cache_job(&mut self, ctx: &egui::Context, action: CacheAction) {
        if self.cache_pending.is_some() {
            return;
        }
        let Some(cache) = self.audio_cache.clone() else {
            self.cache_error = true;
            return;
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-audio-cache".into())
            .spawn(move || {
                let result = match action {
                    CacheAction::Info => Ok(cache.stats()),
                    CacheAction::Apply(limit) => cache.set_limit(limit).map(|()| cache.stats()),
                    CacheAction::Clear => cache.clear().map(|()| cache.stats()),
                    CacheAction::Startup(days) => {
                        let max_age =
                            (days > 0).then(|| Duration::from_secs(u64::from(days) * 86_400));
                        cache.maintain_startup(max_age).map(|(removed, stats)| {
                            if days > 0 {
                                crate::diagnostics::event(
                                    "cache",
                                    &format!("unused tracks removed count={removed} days={days}"),
                                );
                            }
                            stats
                        })
                    }
                    CacheAction::Sweep(days) => cache
                        .remove_unused_for(Duration::from_secs(u64::from(days) * 86_400))
                        .map(|removed| {
                            crate::diagnostics::event(
                                "cache",
                                &format!("unused tracks removed count={removed} days={days}"),
                            );
                            cache.stats()
                        }),
                }
                .map_err(|_| ());
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.cache_pending = Some(receiver);
                #[cfg(test)]
                {
                    self.cache_jobs += 1;
                }
            }
            Err(_) => self.cache_error = true,
        }
    }

    /// Measure artwork and history, or clear artwork, off the UI thread.
    /// Runs when Settings open and after a change, never on a timer.
    /// Read the system link handler, or turn it on or off first. Runs when
    /// Settings open and on the switch, off the UI thread.
    fn start_link_handler_job(&mut self, ctx: &egui::Context, enable: Option<bool>) {
        // Tests never read or change the system's link handlers.
        if cfg!(test) || self.link_handler_pending.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-link-handler".into())
            .spawn(move || {
                let result = enable.map(|enable| {
                    if enable {
                        crate::link_router::enable()
                    } else {
                        crate::link_router::disable()
                    }
                });
                let _ = sender.send((result, crate::link_router::status()));
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.link_handler_pending = Some(receiver);
            }
            Err(_) => self.link_handler_error = Some(crate::link_router::RouterError::System),
        }
    }

    fn poll_link_handler(&mut self) {
        let Some(receiver) = &self.link_handler_pending else {
            return;
        };
        match receiver.try_recv() {
            Ok((result, status)) => {
                self.link_handler_pending = None;
                if let Some(result) = result {
                    self.link_handler_error = result.err();
                }
                self.link_handler = Some(status);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.link_handler_pending = None;
                self.link_handler_error = Some(crate::link_router::RouterError::System);
            }
        }
    }

    /// Take links sent by later launches and open the newest one as soon as
    /// the music session can load it.
    fn poll_links(&mut self, ctx: &egui::Context) {
        if let Some(activation) = &self.instance_activation {
            for link in activation.take_links() {
                if let Some(target) = crate::link_router::parse(&link) {
                    self.pending_link = Some(target);
                }
            }
        }
        if self.demo
            || !self
                .session
                .as_ref()
                .is_some_and(|session| session.music.is_some())
        {
            return;
        }
        let Some(target) = self.pending_link.take() else {
            return;
        };
        if let crate::link_router::Target::Track(track) = target {
            self.play_linked_track(ctx, track);
            return;
        }
        if self.lyrics.fullscreen {
            self.set_lyrics_fullscreen(ctx, false);
        }
        self.navigate_music(ctx, link_page(target));
    }

    /// A track link plays the track itself, as its own one-track queue.
    fn play_linked_track(&mut self, ctx: &egui::Context, link: crate::link_router::TrackLink) {
        if let Some(request) = self.link_track.take() {
            request.canceled.store(true, Ordering::Release);
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-link-track".into())
            .spawn(move || {
                let result = client.linked_track(
                    owner,
                    link.key,
                    link.access_key.as_deref(),
                    &worker_cancel,
                );
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.link_track = Some(LinkTrackRequest { canceled, receiver });
            }
            Err(_) => self.track_menu_error = Some(WebAudioError::Network),
        }
    }

    fn poll_link_track(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.link_track else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(WebAudioError::Network),
        };
        self.link_track = None;
        match result {
            Ok(track) => {
                let origin = format!("link:{}_{}", track.owner_id, track.id);
                self.leave_mix();
                self.start_queue_from(ctx, vec![track], origin);
            }
            Err(WebAudioError::Canceled) => {}
            Err(error) => self.track_menu_error = Some(error),
        }
    }

    fn link_handler_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use crate::link_router::RouterError;
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let busy = self.link_handler_pending.is_some();
        let status = self.link_handler.clone();
        let mut enabled = status.as_ref().is_some_and(|status| status.enabled);
        ui.horizontal(|ui| {
            let changed = ui
                .add_enabled_ui(status.is_some() && !busy, |ui| {
                    theme::switch(
                        ui,
                        &mut enabled,
                        t(
                            "Открывать ссылки VK Музыки в VK Fast",
                            "Open VK Music links in VK Fast",
                        ),
                    )
                    .changed()
                })
                .inner;
            if changed {
                self.link_handler_error = None;
                self.start_link_handler_job(ctx, Some(enabled));
            }
            if busy {
                ui.add(egui::Spinner::new().size(14.0));
            }
        });
        let browser = status
            .as_ref()
            .and_then(|status| status.browser.clone())
            .map_or_else(
                || t("в браузере", "in your browser").to_owned(),
                |browser| format!("{} {browser}", t("в", "in")),
            );
        ui.label(
            RichText::new(format!(
                "{} {browser}.",
                t(
                    "Треки, альбомы, плейлисты и исполнители по ссылкам из других приложений откроются здесь, остальные ссылки —",
                    "Tracks, albums, playlists and artists linked from other apps open here; other links open",
                )
            ))
            .small()
            .color(theme::muted()),
        );
        if status
            .as_ref()
            .is_some_and(|status| status.enabled && !status.active)
        {
            ui.label(
                RichText::new(t(
                    "Осталось выбрать VK Fast для ссылок HTTP и HTTPS в параметрах Windows.",
                    "Now choose VK Fast for HTTP and HTTPS links in Windows Settings.",
                ))
                .small()
                .color(theme::muted()),
            );
            if ui
                .button(t("Открыть параметры Windows", "Open Windows Settings"))
                .clicked()
            {
                let _ = open::that("ms-settings:defaultapps?registeredAppUser=VK%20Fast");
            }
        }
        if let Some(error) = &self.link_handler_error {
            ui.colored_label(
                theme::error(),
                match error {
                    RouterError::NoBrowser => t(
                        "Не найден браузер по умолчанию, которому VK Fast передавал бы остальные ссылки.",
                        "No default browser was found to receive the other links.",
                    ),
                    RouterError::UnsupportedPath => t(
                        "Путь к VK Fast содержит символы, которые нельзя записать в настройки системы.",
                        "The path to VK Fast contains characters the system settings cannot store.",
                    ),
                    RouterError::System => t(
                        "Не удалось изменить обработчик ссылок в системе.",
                        "Could not change the system's link handler.",
                    ),
                },
            );
        }
    }

    fn start_storage_job(&mut self, ctx: &egui::Context, action: StorageAction) {
        if self.storage_pending.is_some() {
            return;
        }
        let disk = self.covers.disk();
        let owner = self.session.as_ref().map(|session| session.profile.id);
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-storage".into())
            .spawn(move || {
                if action == StorageAction::ClearCovers {
                    let _ = disk.clear();
                }
                let history_path = owner.and_then(|owner| recent_cache::state_path(owner).ok());
                let info = StorageInfo {
                    covers: disk.usage().ok(),
                    covers_path: disk.root().map(std::path::Path::to_owned),
                    audio_path: if cfg!(test) {
                        None
                    } else {
                        crate::audio_cache::root_path().ok()
                    },
                    history: history_path
                        .as_ref()
                        .filter(|_| !cfg!(test))
                        .map(|path| std::fs::metadata(path).map_or(0, |metadata| metadata.len())),
                    history_path,
                };
                let _ = sender.send(info);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.storage_pending = Some(receiver);
            }
            Err(_) => self.storage = StorageInfo::default(),
        }
    }

    /// Settings → Cache: what VK Fast keeps on this computer, where, and how
    /// to clear each part.
    fn storage_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let size = |bytes: Option<u64>| {
            bytes.map_or_else(|| "—".to_owned(), |bytes| format_size(bytes, language))
        };
        let home = (!cfg!(windows))
            .then(|| std::env::var_os("HOME").map(std::path::PathBuf::from))
            .flatten()
            .filter(|home| home.is_absolute());
        let place = |path: &Option<std::path::PathBuf>| {
            path.as_ref().map_or_else(
                || "—".to_owned(),
                |path| match home.as_ref().and_then(|home| path.strip_prefix(home).ok()) {
                    // Paths inside the home folder read like the shell's ~/…
                    Some(relative) => format!("~/{}", relative.display()),
                    None => path.display().to_string(),
                },
            )
        };
        ui.add(
            egui::Label::new(
                RichText::new(t("Хранилище", "Storage"))
                    .size(18.0)
                    .family(theme::semibold()),
            )
            .selectable(false),
        );
        ui.add_space(8.0);
        let audio = self.cache_stats.as_ref().map_or_else(
            || "—".to_owned(),
            |stats| {
                format!(
                    "{} {} {}",
                    format_size(stats.used_bytes, language),
                    t("из", "of"),
                    format_size(stats.limit_bytes, language)
                )
            },
        );
        let rows = [
            (
                format!(
                    "{} · {}",
                    t("Обложки", "Artwork cache"),
                    size(self.storage.covers)
                ),
                format!(
                    "{} {}",
                    t("Хранятся в", "Stored in"),
                    place(&self.storage.covers_path)
                ),
                t("Очистить", "Clear"),
                self.storage_pending.is_none() && self.storage.covers_path.is_some(),
            ),
            (
                format!("{} · {audio}", t("Аудиокэш", "Audio cache")),
                format!(
                    "{} {}",
                    t("Хранится в", "Stored in"),
                    place(&self.storage.audio_path)
                ),
                t("Очистить", "Clear"),
                self.audio_cache.is_some() && self.cache_pending.is_none(),
            ),
            (
                format!(
                    "{} · {}",
                    t("История прослушиваний", "Play history"),
                    size(self.storage.history)
                ),
                format!(
                    "{} {}",
                    t("Хранится в", "Stored in"),
                    place(&self.storage.history_path)
                ),
                t("Очистить", "Clear"),
                self.session.is_some() && !self.recent.is_empty(),
            ),
        ];
        // The text column ends before the widest button, plus a gap, so long
        // paths wrap instead of running under the buttons.
        let font = egui::TextStyle::Button.resolve(ui.style());
        let button_column = rows
            .iter()
            .map(|(_, _, action, _)| {
                ui.painter()
                    .layout_no_wrap((*action).to_owned(), font.clone(), Color32::WHITE)
                    .size()
                    .x
                    + 54.0
            })
            .fold(0.0_f32, f32::max)
            + 16.0;
        let mut clicked = None;
        egui::Frame::new()
            .fill(theme::surface())
            .stroke(egui::Stroke::new(
                1.0,
                theme::tone(Color32::from_rgb(44, 53, 67)),
            ))
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                for (index, (title, description, action, enabled)) in rows.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - button_column).max(120.0));
                            ui.label(RichText::new(title.as_str()).size(15.0));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(description.as_str())
                                        .small()
                                        .color(theme::muted()),
                                )
                                .wrap(),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let widgets = &mut ui.style_mut().visuals.widgets;
                            widgets.inactive.bg_fill = theme::tone(Color32::from_rgb(35, 41, 50));
                            widgets.inactive.weak_bg_fill =
                                theme::tone(Color32::from_rgb(35, 41, 50));
                            widgets.hovered.bg_fill = theme::tone(Color32::from_rgb(45, 53, 65));
                            widgets.hovered.bg_stroke = egui::Stroke::NONE;
                            if icons::button(ui, Icon::Trash, action, *enabled).clicked() {
                                clicked = Some(index);
                            }
                        });
                    });
                    if index + 1 < rows.len() {
                        ui.add_space(10.0);
                    }
                }
            });
        match clicked {
            Some(0) => self.start_storage_job(ctx, StorageAction::ClearCovers),
            Some(1) => self.start_cache_job(ctx, CacheAction::Clear),
            Some(2) => self.clear_history(ctx),
            _ => {}
        }
    }

    fn clear_history(&mut self, ctx: &egui::Context) {
        self.recent.clear();
        self.save_recent(ctx);
        self.storage.history = Some(0);
    }

    fn poll_cache(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.storage_pending {
            match receiver.try_recv() {
                Ok(info) => {
                    self.storage = info;
                    self.storage_pending = None;
                }
                Err(TryRecvError::Disconnected) => self.storage_pending = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(receiver) = &self.cache_pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(())),
            };
            if let Some(result) = result {
                self.cache_pending = None;
                match result {
                    Ok(stats) => {
                        self.cache_stats = Some(stats);
                        self.cache_error = false;
                    }
                    Err(()) => self.cache_error = true,
                }
            }
        }
        if let Some(deadline) = self.cache_save_at {
            if Instant::now() >= deadline && self.cache_pending.is_none() {
                self.cache_save_at = None;
                self.cache_save_failed =
                    preferences::save_cache_limit_mb(self.cache_limit_mb).is_err();
                self.start_cache_job(
                    ctx,
                    CacheAction::Apply(u64::from(self.cache_limit_mb) * 1024 * 1024),
                );
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    fn settings_sidebar(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        if Self::navigation_button(
            ui,
            Icon::ArrowLeft,
            language.text("К музыке", "Back to music"),
            false,
            36.0,
            None,
        )
        .clicked()
        {
            self.go_back(ui.ctx());
        }
        ui.add_space(16.0);
        ui.label(
            RichText::new(language.text("НАСТРОЙКИ", "SETTINGS"))
                .small()
                .color(theme::muted()),
        );
        ui.add_space(6.0);
        let group = egui::Id::new(SETTINGS_PILL);
        crate::nav_pill::begin(ui, group);
        // Chosen after every section is drawn, as in the sidebar: the pill
        // then moves up as well as down.
        let mut chosen = None;
        for section in SettingsSection::ALL {
            ui.push_id(section as u8, |ui| {
                if Self::navigation_button(
                    ui,
                    section.icon(),
                    section.title(language),
                    self.settings_query.trim().is_empty() && self.settings_section == section,
                    36.0,
                    Some(SETTINGS_PILL),
                )
                .clicked()
                {
                    chosen = Some(section);
                }
            });
        }
        if let Some(section) = chosen {
            self.settings_section = section;
            self.settings_query.clear();
        }
        crate::nav_pill::finish(ui, group, theme::active());
    }

    fn settings_content(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 36.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                // iOS: the left panel's "Back to music" is here.
                if cfg!(target_os = "ios")
                    && icons::compact_button(
                        ui,
                        Icon::ArrowLeft,
                        language.text("К музыке", "Back to music"),
                        true,
                        false,
                    )
                    .clicked()
                {
                    self.go_back(ui.ctx());
                }
                theme::inset_heading(ui, |ui| {
                    let title = language.text("Настройки", "Settings");
                    let width = ui
                        .painter()
                        .layout_no_wrap(
                            title.into(),
                            egui::FontId::new(26.0, theme::semibold()),
                            ui.visuals().text_color(),
                        )
                        .size()
                        .x;
                    ui.add_sized(
                        egui::vec2(width.min(ui.available_width()), 36.0),
                        egui::Label::new(RichText::new(title).size(26.0).family(theme::semibold()))
                            .truncate()
                            .selectable(false),
                    )
                });
            },
        );
        ui.add_space(10.0);
        let field_spacing = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_max_width(ui.available_width().min(640.0));
        settings_search::input(ui, &mut self.settings_query, language);
        // The list, and its scrollbar, start as far under the search field
        // as they end above the window's bottom.
        ui.add_space(SETTINGS_EDGE);
        let query = SettingsQuery::new(&self.settings_query);
        let searching = !query.is_empty();
        let scroll_key = self.settings_query.trim().to_lowercase();
        theme::scroll_area(
            ui,
            egui::ScrollArea::vertical()
                .id_salt(("settings-content", scroll_key))
                .auto_shrink([false, false]),
            |ui| {
                ui.set_max_width(ui.available_width().min(640.0));
                let mut found = false;
                for section in SettingsSection::ALL {
                    // iOS has no section list: every section, one after
                    // another, on one page.
                    if (!searching && !cfg!(target_os = "ios") && section != self.settings_section)
                        || (searching && !Self::settings_section_matches(section, &query))
                    {
                        continue;
                    }
                    // The list's own gap from the field is enough above the
                    // first heading.
                    if found {
                        ui.add_space(18.0);
                    }
                    found = true;
                    let title = section.title(language);
                    let color = ui.visuals().text_color();
                    let galley = ui.painter().layout_no_wrap(
                        title.into(),
                        egui::FontId::new(20.0, theme::semibold()),
                        color,
                    );
                    let ink = galley.mesh_bounds;
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), ink.height().max(1.0)),
                        Sense::hover(),
                    );
                    ui.painter().galley(
                        rect.min + egui::vec2(8.0, 0.0) - ink.min.to_vec2(),
                        galley,
                        color,
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title)
                    });
                    ui.add_space(18.0);
                    ui.push_id(("settings-section", section as u8), |ui| {
                        Frame::new()
                            .fill(theme::surface())
                            .corner_radius(12)
                            .inner_margin(20)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = field_spacing;
                                ui.set_min_width(ui.available_width());
                                self.settings_fields(ui, section, &query);
                            });
                    });
                }
                if !found {
                    ui.add_space(18.0);
                    theme::inset_heading(ui, |ui| {
                        ui.label(
                            RichText::new(
                                language.text("Настройки не найдены.", "No settings found."),
                            )
                            .color(theme::muted()),
                        );
                    });
                }
            },
        );
    }

    /// The interface scale: a slider in steps of 5 %, put into effect when
    /// it settles (a drag would rescale the slider under the pointer), and a
    /// button back to 100 %.
    fn ui_scale_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let auto = self.auto_ui_scale && !system_scales_monitors();
        if auto {
            ui.label(format!(
                "{}: {} % ({})",
                t("Масштаб интерфейса", "Interface scale"),
                self.ui_scale_applied,
                t("по монитору", "by monitor"),
            ));
        } else {
            ui.label(format!(
                "{}: {} %",
                t("Масштаб интерфейса", "Interface scale"),
                self.ui_scale
            ));
        }
        let mut scale = self.ui_scale;
        let mut apply = None;
        ui.add_enabled_ui(!auto, |ui| {
            ui.horizontal(|ui| {
                let slider = theme::slider(ui, &mut scale, preferences::UI_SCALE_RANGE, 5.0);
                if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                    apply = Some(scale);
                }
                if scale != preferences::DEFAULT_UI_SCALE
                    && ui
                        .button(t("Сбросить", "Reset"))
                        .on_hover_text("100 %")
                        .clicked()
                {
                    apply = Some(preferences::DEFAULT_UI_SCALE);
                }
            })
        });
        self.ui_scale = scale;
        if let Some(percent) = apply {
            self.apply_ui_scale(ui.ctx(), percent);
        }
        ui.label(
            RichText::new(t(
                "Размер текста и всех элементов окна. Также Ctrl + плюс и Ctrl + минус, Ctrl + 0 — 100 %.",
                "The size of text and everything in the window. Also Ctrl + plus and Ctrl + minus; Ctrl + 0 is 100 %.",
            ))
            .small()
            .color(theme::muted()),
        );
        // On Wayland the compositor scales each monitor itself; scaling by
        // its resolution on top would enlarge everything twice.
        if !system_scales_monitors() {
            ui.add_space(10.0);
            let mut enabled = self.auto_ui_scale;
            if theme::switch(
                ui,
                &mut enabled,
                t(
                    "Автомасштаб под разрешение монитора",
                    "Scale to the monitor's resolution",
                ),
            )
            .changed()
            {
                self.set_auto_ui_scale(ui.ctx(), enabled);
            }
            ui.label(
                RichText::new(t(
                    "Масштаб по разрешению экрана: 1080p — 100 %, 1440p — 135 %, 4K — 200 %. Масштаб системы учитывается, меньше него не бывает. Ctrl + плюс или минус выключает автомасштаб.",
                    "A scale for the screen's resolution: 1080p 100 %, 1440p 135 %, 4K 200 %. The system's own scale counts, and it never goes below it. Ctrl + plus or minus turns it off.",
                ))
                .small()
                .color(theme::muted()),
            );
        }
        if self.ui_scale_save_failed || self.auto_ui_scale_save_failed {
            ui.colored_label(
                theme::error(),
                t(
                    "Не удалось сохранить настройку.",
                    "Could not save the setting.",
                ),
            );
        }
    }

    /// The crossfade switch and, while it is on, its length.
    /// Settings → Animations: each newer animation on or off, and how long
    /// it takes (0.1 to 2 s).
    fn animation_settings(&mut self, ui: &mut egui::Ui) {
        use crate::animations::{self, Kind, MAX_MS, MIN_MS};
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let mut settings = animations::current();
        let mut save = false;
        for (index, kind) in Kind::ALL.into_iter().enumerate() {
            if index > 0 {
                ui.add_space(16.0);
            }
            // Each row under its own id: the length that shows under a
            // switch turned on must not shift the ids of the switches below,
            // or they take each other's animation and seem to flick off.
            ui.push_id(kind.key(), |ui| {
                let mut setting = settings.get(kind);
                if theme::switch(ui, &mut setting.on, kind.label(language)).changed() {
                    save = true;
                }
                ui.label(
                    RichText::new(kind.hint(language))
                        .small()
                        .color(theme::muted()),
                );
                if kind.adjustable() && setting.on {
                    ui.add_space(10.0);
                    let mut seconds = f32::from(setting.ms) / 1000.0;
                    let format = |seconds: f32| {
                        let shown = format!("{seconds:.2} {}", t("с", "s"));
                        if language == Language::Russian {
                            shown.replace('.', ",")
                        } else {
                            shown
                        }
                    };
                    ui.label(format!(
                        "{}: {}",
                        t("Длительность", "Length"),
                        format(seconds)
                    ));
                    let (slider, reset) = ui
                        .push_id(kind.key(), |ui| {
                            ui.horizontal(|ui| {
                                let slider = theme::slider(
                                    ui,
                                    &mut seconds,
                                    f32::from(MIN_MS) / 1000.0..=f32::from(MAX_MS) / 1000.0,
                                    // Fine enough for every default (0.22 s) to
                                    // stand as it is.
                                    0.01,
                                );
                                // Back to its own length, shown on hover.
                                let reset = setting.ms != kind.default_ms()
                                    && ui
                                        .button(t("Сбросить", "Reset"))
                                        .on_hover_text(format(kind.default_seconds()))
                                        .clicked();
                                (slider, reset)
                            })
                            .inner
                        })
                        .inner;
                    if slider.changed() {
                        setting.ms = (seconds * 1000.0).round() as u16;
                    }
                    if reset {
                        setting.ms = kind.default_ms();
                        save = true;
                    }
                    // Saved once the slider settles, not on every step of a drag.
                    if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                        save = true;
                    }
                }
                settings.set(kind, setting);
            });
        }
        animations::apply(settings);
        if save {
            self.animations_save_failed =
                !cfg!(test) && preferences::save_animations(settings).is_err();
        }
        if self.animations_save_failed {
            ui.colored_label(
                theme::error(),
                t(
                    "Не удалось сохранить настройку.",
                    "Could not save the setting.",
                ),
            );
        }
    }

    fn crossfade_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let mut save = false;
        if theme::switch(
            ui,
            &mut self.crossfade,
            t("Плавный переход между треками", "Crossfade between tracks"),
        )
        .changed()
        {
            save = true;
        }
        ui.label(
            RichText::new(t(
                "Когда трек заканчивается сам, следующий начинает играть заранее и плавно сменяет его. Следующий трек начинает загружаться только в этот момент.",
                "When a track ends by itself, the next one starts early and gradually takes over. The next track only starts loading at that moment.",
            ))
            .small()
            .color(theme::muted()),
        );
        if self.crossfade {
            ui.add_space(10.0);
            ui.label(format!(
                "{}: {} {}",
                t("Длительность перехода", "Crossfade length"),
                self.crossfade_seconds,
                t("с", "s"),
            ));
            let slider = theme::slider(
                ui,
                &mut self.crossfade_seconds,
                1..=preferences::MAX_CROSSFADE_SECONDS,
                1.0,
            );
            // Saved once the slider settles, not on every step of a drag.
            if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                save = true;
            }
        }
        if save {
            self.crossfade_save_failed = !cfg!(test)
                && preferences::save_crossfade(self.crossfade, self.crossfade_seconds).is_err();
        }
        if self.crossfade_save_failed {
            ui.colored_label(
                theme::error(),
                t(
                    "Не удалось сохранить настройку.",
                    "Could not save the setting.",
                ),
            );
        }
    }

    /// Applies a changed equalizer at once and saves it shortly after, so a
    /// drag writes the file once.
    fn equalizer_changed(&mut self, ctx: &egui::Context, outcome: crate::equalizer_ui::Outcome) {
        if outcome.sound {
            self.player
                .set_equalizer(self.equalizer.enabled, &self.equalizer.gains);
        }
        if outcome.save {
            let deadline = Instant::now() + Duration::from_millis(600);
            self.equalizer_save_at = Some(deadline);
            ctx.request_repaint_after(Duration::from_millis(600));
        }
    }

    fn save_ui_scale_now(&mut self) {
        // The user's own scale, also while the monitor's is in effect.
        self.ui_scale_save_failed =
            !cfg!(test) && preferences::save_ui_scale(self.ui_scale).is_err();
    }

    fn set_auto_ui_scale(&mut self, ctx: &egui::Context, enabled: bool) {
        self.save_auto_ui_scale(enabled);
        if !enabled && self.ui_scale_applied != self.ui_scale {
            // Back to the user's own scale.
            self.ui_scale_applied = self.ui_scale;
            self.set_zoom(ctx, self.ui_scale);
        }
    }

    fn save_auto_ui_scale(&mut self, enabled: bool) {
        self.auto_ui_scale = enabled;
        self.auto_ui_scale_save_failed =
            !cfg!(test) && preferences::save_auto_ui_scale(enabled).is_err();
    }

    /// While the scale follows the monitor, the one its resolution calls
    /// for; looked at again when the window moves to another monitor.
    fn follow_monitor_scale(&mut self, ctx: &egui::Context) {
        if !self.auto_ui_scale || system_scales_monitors() {
            return;
        }
        // egui reports the monitor in points of the zoom in effect when it
        // looked; a zoom just set is not in those points yet.
        if self
            .ui_scale_set_frame
            .is_some_and(|frame| ctx.cumulative_frame_nr() <= frame + 2)
        {
            return;
        }
        let (monitor, native) = ctx.input(|input| {
            (
                input.viewport().monitor_size,
                input.viewport().native_pixels_per_point,
            )
        });
        let (Some(monitor), Some(native)) = (monitor, native) else {
            return;
        };
        let short_side = monitor.x.min(monitor.y) * ctx.pixels_per_point();
        if !short_side.is_finite() || short_side < 240.0 {
            return;
        }
        let percent = monitor_scale(short_side, native);
        if percent != self.ui_scale_applied {
            self.ui_scale_applied = percent;
            self.set_zoom(ctx, percent);
        }
    }

    /// Put `percent` into effect and save it shortly (or at exit).
    fn apply_ui_scale(&mut self, ctx: &egui::Context, percent: u16) {
        let percent = percent.clamp(
            *preferences::UI_SCALE_RANGE.start(),
            *preferences::UI_SCALE_RANGE.end(),
        );
        self.ui_scale = percent;
        if percent != self.ui_scale_applied {
            self.ui_scale_applied = percent;
            self.set_zoom(ctx, percent);
            self.ui_scale_save_at = Some(Instant::now() + Duration::from_millis(600));
        }
    }

    fn set_zoom(&mut self, ctx: &egui::Context, percent: u16) {
        ctx.set_zoom_factor(f32::from(percent) / 100.0);
        self.ui_scale_set_frame = Some(ctx.cumulative_frame_nr());
    }

    /// egui's own zoom keys (Ctrl + plus, minus or 0) change the scale like
    /// Settings do, kept within the same range and saved the same way.
    fn follow_keyboard_zoom(&mut self, ctx: &egui::Context) {
        if self.ui_scale_set_frame == Some(ctx.cumulative_frame_nr()) {
            return;
        }
        let zoom = ctx.zoom_factor();
        if (zoom * 100.0 - f32::from(self.ui_scale_applied)).abs() < 0.5 {
            return;
        }
        let percent = (zoom * 100.0).round().clamp(0.0, f32::from(u16::MAX)) as u16;
        let clamped = percent.clamp(
            *preferences::UI_SCALE_RANGE.start(),
            *preferences::UI_SCALE_RANGE.end(),
        );
        // A scale picked by hand takes over from the monitor's; it is in
        // effect already, so the user's former one is not put back first.
        if self.auto_ui_scale {
            self.save_auto_ui_scale(false);
        }
        // The applied value is the old one here, so the change is saved.
        self.apply_ui_scale(ctx, clamped);
        if clamped != percent {
            self.set_zoom(ctx, clamped);
        }
    }

    fn save_accent_now(&mut self) {
        self.theme_save_failed = !cfg!(test) && preferences::save_accent(self.accent).is_err();
    }

    /// Make `theme` the app's theme, with its own accent, and remember it.
    fn choose_theme(&mut self, ctx: &egui::Context, theme: theme::Theme) {
        self.theme = theme;
        // Another theme comes with its own accent (blue for the built-in
        // ones); only the current theme's accent is kept, across restarts,
        // until the theme changes.
        if self.accent != crate::palette::THEME_ACCENT {
            self.accent = crate::palette::THEME_ACCENT;
            self.save_accent_now();
        }
        theme::apply(ctx, self.theme, self.accent);
        self.theme_save_failed =
            self.theme_save_failed || (!cfg!(test) && preferences::save_theme(self.theme).is_err());
    }

    fn open_theme_editor(&mut self, ctx: &egui::Context, editing: Option<theme::Theme>) {
        let editor = match editing {
            Some(theme) => crate::theme_editor::Editor::edit(
                theme.code(),
                theme.title(self.language),
                theme.palette(),
            ),
            // A new theme starts as the window looks now, accent included.
            None => crate::theme_editor::Editor::new(crate::palette::current()),
        };
        crate::diagnostics::event(
            "appearance",
            if editing.is_some() {
                "theme editor opened for a custom theme"
            } else {
                "theme editor opened for a new theme"
            },
        );
        theme::preview(ctx, Some(editor.palette));
        self.theme_editor = Some(editor);
    }

    /// Read the themes folder again whenever «Оформление» is opened: a
    /// fallback for folders the system cannot watch.
    fn follow_theme_files(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        let opened = self
            .appearance_frame
            .is_none_or(|last| last.saturating_add(1) < frame);
        self.appearance_frame = Some(frame);
        if opened && self.theme_reload.is_none() {
            self.reload_themes(ctx);
        }
    }

    /// On every frame: read the themes again once changes to their files
    /// settle, and take a catalog read in the background.
    fn poll_theme_files(&mut self, ctx: &egui::Context) {
        if self.theme_files_changed.swap(false, Ordering::Relaxed) {
            self.theme_files_due = Some(Instant::now() + THEME_FILES_SETTLE);
        }
        // «Удалить тему?» holds a theme by its place: the new catalog waits.
        if let Some(reload) = &self.theme_reload
            && self.theme_delete.is_none()
        {
            match reload.try_recv() {
                Ok(catalog) => {
                    self.theme_reload = None;
                    self.take_theme_catalog(ctx, catalog);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.theme_reload = None,
            }
        }
        if let Some(due) = self.theme_files_due {
            let now = Instant::now();
            if now < due {
                ctx.request_repaint_after(due - now);
            } else if self.theme_reload.is_none() {
                self.theme_files_due = None;
                self.reload_themes(ctx);
            }
        }
    }

    fn reload_themes(&mut self, ctx: &egui::Context) {
        // Tests never read the user's themes folder.
        #[cfg(test)]
        {
            let _ = ctx;
            self.theme_reloads += 1;
        }
        #[cfg(not(test))]
        {
            let (sender, receiver) = std::sync::mpsc::channel();
            let repaint = ctx.clone();
            crate::themes::reload(move |catalog| {
                let _ = sender.send(catalog);
                repaint.request_repaint();
            });
            self.theme_reload = Some(receiver);
        }
    }

    /// Use the themes just read from disk, keeping the chosen theme (its
    /// colours as the file has them now), or the dark one if it is gone.
    #[cfg_attr(test, allow(dead_code))]
    fn take_theme_catalog(&mut self, ctx: &egui::Context, catalog: Vec<crate::themes::Definition>) {
        let chosen = self.theme.code().to_owned();
        crate::themes::replace(catalog);
        crate::diagnostics::event(
            "appearance",
            &format!("themes reloaded count={}", crate::themes::count()),
        );
        match theme::Theme::from_code(&chosen) {
            Some(kept) => {
                self.theme = kept;
                theme::apply(ctx, self.theme, self.accent);
            }
            None => self.choose_theme(ctx, theme::Theme::default()),
        }
    }

    /// Delete the user's `deleted` theme, its file in the background. The
    /// chosen theme stays, or the dark one takes the place of a deleted one.
    fn delete_theme(&mut self, ctx: &egui::Context, deleted: theme::Theme) {
        if deleted.builtin() {
            return;
        }
        let id = deleted.code().to_owned();
        crate::diagnostics::event("appearance", "theme deleted");
        #[cfg(test)]
        {
            // Tests never delete theme files or change the shared catalog.
            let _ = ctx;
            self.deleted_theme = Some(id);
        }
        #[cfg(not(test))]
        {
            let current = self.theme.code().to_owned();
            let failed = Arc::clone(&self.theme_file_failed);
            let repaint = ctx.clone();
            crate::themes::delete(&id, move |deleted| {
                failed.store(!deleted, Ordering::Relaxed);
                repaint.request_repaint();
            });
            crate::themes::remove(&id);
            // Indexes after the deleted theme moved down by one.
            match theme::Theme::from_code(&current) {
                Some(kept) if current != id => {
                    self.theme = kept;
                    theme::apply(ctx, self.theme, self.accent);
                }
                _ => self.choose_theme(ctx, theme::Theme::default()),
            }
        }
    }

    /// Cancel or the mouse's Back button: leave at once, or ask first when
    /// something was changed.
    fn leave_theme_editor(&mut self, ctx: &egui::Context) {
        match &self.theme_editor {
            Some(editor) if editor.changed() => self.theme_leave = true,
            Some(_) => self.close_theme_editor(ctx, false),
            None => {}
        }
    }

    fn close_theme_editor(&mut self, ctx: &egui::Context, save: bool) {
        self.theme_leave = false;
        let Some(editor) = self.theme_editor.take() else {
            return;
        };
        theme::preview(ctx, None);
        if !save || !editor.valid() {
            crate::diagnostics::event("appearance", "theme editor cancelled");
            return;
        }
        let existing = editor
            .editing
            .as_deref()
            .and_then(theme::Theme::from_code)
            .filter(|theme| !theme.builtin());
        let definition = match existing {
            Some(theme) => {
                let mut definition = theme
                    .definition()
                    .clone()
                    .renamed(&editor.name, self.language);
                definition.palette = editor.palette.as_theme();
                definition
            }
            None => crate::themes::Definition::new(
                crate::themes::new_id(&editor.name),
                &editor.name,
                editor.palette,
            ),
        };
        crate::diagnostics::event(
            "appearance",
            if existing.is_some() {
                "theme edited"
            } else {
                "theme created"
            },
        );
        #[cfg(test)]
        {
            // Tests never write theme files or change the shared catalog.
            self.saved_theme = Some(definition);
        }
        #[cfg(not(test))]
        {
            let failed = Arc::clone(&self.theme_file_failed);
            let repaint = ctx.clone();
            crate::themes::save(&definition, move |saved| {
                failed.store(!saved, Ordering::Relaxed);
                repaint.request_repaint();
            });
            let theme = theme::Theme::at(crate::themes::upsert(definition));
            self.choose_theme(ctx, theme);
        }
    }

    fn save_equalizer_now(&mut self) {
        let preset = self.equalizer.builtin().map_or(
            if self.equalizer.custom().is_some() {
                "custom"
            } else {
                "manual"
            },
            crate::equalizer::Builtin::id,
        );
        // Preset names are the user's text and never reach the log.
        crate::diagnostics::event(
            "equalizer",
            &format!(
                "saved enabled={} preset={preset} presets={}",
                self.equalizer.enabled,
                self.equalizer.presets.len()
            ),
        );
        #[cfg(not(test))]
        {
            self.equalizer_save_failed = preferences::save_equalizer(&self.equalizer).is_err();
        }
        // UI tests never write the user's equalizer.
        #[cfg(test)]
        let _ = preferences::save_equalizer;
    }

    /// The switch that shows the playing track in the VK page's status.
    fn broadcast_settings(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let label = t(
            "Транслировать аудиозаписи на мою страницу",
            "Show what I listen to on my page",
        );
        if theme::switch(ui, &mut self.broadcast, label).changed() {
            self.broadcast_pending = None;
            self.broadcast_save_failed =
                !cfg!(test) && preferences::save_broadcast(self.broadcast).is_err();
            let key = self
                .broadcast
                .then(|| self.playing.as_ref().map(Track::key))
                .flatten();
            // On: show the playing track now. Off: clear the status.
            if !self.broadcast || key.is_some() {
                self.send_broadcast(key);
            }
        }
        ui.label(
            RichText::new(t(
                "Играющий трек показывается в статусе вашей страницы VK.",
                "The playing track is shown in your VK page status.",
            ))
            .small()
            .color(theme::muted()),
        );
        if self.broadcast_save_failed {
            ui.colored_label(
                theme::error(),
                t(
                    "Не удалось сохранить настройку.",
                    "Could not save the setting.",
                ),
            );
        }
    }

    fn settings_section_matches(section: SettingsSection, query: &SettingsQuery) -> bool {
        let fields: &[Setting] = match section {
            SettingsSection::General => &[
                Setting::Language,
                Setting::MinimizeToTray,
                Setting::LinkHandler,
                Setting::DiscordRpc,
                Setting::Broadcast,
                Setting::Logging,
                Setting::DownloadFolder,
                Setting::LocalMusic,
            ],
            SettingsSection::Appearance => &[Setting::Theme, Setting::Accent],
            SettingsSection::Interface => &[
                Setting::UiScale,
                Setting::SystemTitlebar,
                Setting::CompactSeek,
                Setting::DoubleClickPlay,
                Setting::SearchOnEnter,
                Setting::SearchLists,
                Setting::MiddleAutoscroll,
                Setting::ExplicitBadge,
                Setting::Bitrate,
                Setting::DeezerCovers,
                Setting::CoverFullscreen,
                Setting::FullscreenInWindow,
                Setting::HidePlayerInFullscreen,
                Setting::TrackButtons,
            ],
            SettingsSection::Playback => &[
                Setting::Normalization,
                Setting::VolumeKeys,
                Setting::MixAfterQueue,
                Setting::Crossfade,
                Setting::Lyrics,
            ],
            SettingsSection::Animations => &[Setting::Animations, Setting::AnimatedBackdrop],
            SettingsSection::Equalizer => &[Setting::Equalizer],
            SettingsSection::Cache => &[
                Setting::CacheLimit,
                Setting::CacheClear,
                Setting::CacheStatus,
            ],
            SettingsSection::About => &[
                Setting::About,
                #[cfg(any(windows, target_os = "macos", test))]
                Setting::Updates,
            ],
        };
        fields.iter().any(|field| query.matches(*field))
    }

    fn settings_fields(
        &mut self,
        ui: &mut egui::Ui,
        section: SettingsSection,
        query: &SettingsQuery,
    ) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        match section {
            SettingsSection::General => {
                if query.matches(Setting::Language) {
                    ui.label(t("Язык интерфейса", "Interface language"));
                    let previous = self.language;
                    egui::ComboBox::from_id_salt("settings-language")
                        .width(200.0)
                        .selected_text(match self.language {
                            Language::Russian => "Русский",
                            Language::English => "English",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.language, Language::Russian, "Русский");
                            ui.selectable_value(&mut self.language, Language::English, "English");
                        });
                    if self.language != previous {
                        self.language_save_failed =
                            preferences::save_language(self.language).is_err();
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(t(
                            "Изменения сохраняются автоматически.",
                            "Changes are saved automatically.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.language_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t("Не удалось сохранить язык.", "Could not save the language."),
                        );
                    }
                    if query.matches(Setting::MinimizeToTray)
                        || query.matches(Setting::LinkHandler)
                        || query.matches(Setting::DiscordRpc)
                        || query.matches(Setting::Broadcast)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::MinimizeToTray) {
                    let mut enabled = self.minimize_to_tray;
                    if theme::switch(
                        ui,
                        &mut enabled,
                        t(
                            "Сворачивать в системный трей при закрытии",
                            "Minimize to system tray when closing",
                        ),
                    )
                    .changed()
                    {
                        self.set_tray_enabled(&ctx, enabled);
                    }
                    ui.label(RichText::new(t("Музыка продолжит играть. Открыть окно или выйти можно через значок в трее.", "Music keeps playing. Use the tray icon to show the window or exit.")).small().color(theme::muted()));
                    if self.minimize_to_tray && self.tray.unavailable() {
                        ui.label(
                            RichText::new(t(
                                "Системный трей недоступен — закрытие завершит работу приложения.",
                                "System tray is unavailable; closing will exit the application.",
                            ))
                            .small()
                            .color(theme::muted()),
                        );
                    }
                    if self.tray_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку трея.",
                                "Could not save the tray preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::LinkHandler)
                        || query.matches(Setting::DiscordRpc)
                        || query.matches(Setting::Broadcast)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::LinkHandler) {
                    self.link_handler_settings(ui, &ctx);
                    if query.matches(Setting::DiscordRpc)
                        || query.matches(Setting::Broadcast)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::DiscordRpc) {
                    let mut enabled = self.discord_rpc_enabled;
                    if theme::switch(ui, &mut enabled, "Discord Rich Presence").changed() {
                        self.set_discord_rpc_enabled(enabled);
                    }
                    ui.label(
                        RichText::new(t(
                            "Показывать текущий трек в Discord.",
                            "Show the current track in Discord.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.discord_rpc_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку Discord.",
                                "Could not save the Discord preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::Broadcast)
                        || query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::Broadcast) {
                    self.broadcast_settings(ui);
                    if query.matches(Setting::Logging)
                        || query.matches(Setting::DownloadFolder)
                        || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::Logging) {
                    if theme::switch(
                        ui,
                        &mut self.logging_enabled,
                        t("Включить логи", "Enable logging"),
                    )
                    .changed()
                    {
                        self.logging_runtime_failed = !configure_logging(self.logging_enabled);
                        self.logging_save_failed = !save_logging_preference(self.logging_enabled);
                    }
                    ui.label(
                        RichText::new(t(
                            "Диагностика ошибок воспроизведения и работы приложения.",
                            "Diagnostics for playback and application issues.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if ui
                        .add_enabled(
                            self.logging_enabled && !self.logging_runtime_failed,
                            egui::Button::new(t("Открыть папку логов", "Open logs folder")),
                        )
                        .clicked()
                        && let Ok(file) = crate::diagnostics::file_path()
                        && let Some(folder) = file.parent()
                    {
                        let _ = open::that(folder);
                    }
                    if self.logging_runtime_failed || self.logging_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось включить логи или сохранить настройку.",
                                "Could not enable logging or save the preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::DownloadFolder) || query.matches(Setting::LocalMusic)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::DownloadFolder) {
                    self.download_folder_settings(ui, &ctx);
                    if query.matches(Setting::LocalMusic) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::LocalMusic) {
                    self.local_music_settings(ui, &ctx);
                }
            }
            SettingsSection::Appearance => {
                self.follow_theme_files(&ctx);
                if query.matches(Setting::Theme)
                    && let Some(editor) = &mut self.theme_editor
                {
                    let outcome = crate::theme_editor::show(ui, editor, language);
                    if outcome.changed {
                        theme::preview(&ctx, Some(editor.palette));
                    }
                    match outcome.action {
                        Some(crate::theme_editor::Action::Save) => {
                            self.close_theme_editor(&ctx, true);
                        }
                        Some(crate::theme_editor::Action::Cancel) => self.leave_theme_editor(&ctx),
                        None => {}
                    }
                    if self.theme_leave
                        && let Some(editor) = &self.theme_editor
                        && let Some(leave) =
                            crate::theme_editor::confirm_leave(&ctx, editor, language)
                    {
                        if leave {
                            self.close_theme_editor(&ctx, false);
                        } else {
                            self.theme_leave = false;
                        }
                    }
                    return;
                }
                if query.matches(Setting::Theme) {
                    ui.label(t("Тема оформления", "Theme"));
                    ui.add_space(4.0);
                    let mut chosen = self.theme;
                    match crate::appearance_ui::theme_cards(ui, &mut chosen, self.accent, language)
                    {
                        Some(crate::appearance_ui::CardAction::Picked) => {
                            // The new theme spreads from the card clicked.
                            if self.theme_reveal_enabled
                                && crate::animations::on(crate::animations::Kind::Theme)
                                && chosen != self.theme
                            {
                                let center = ctx
                                    .input(|input| input.pointer.interact_pos())
                                    .unwrap_or_else(|| ctx.viewport_rect().center());
                                self.theme_reveal.start(&ctx, chosen, center);
                            } else {
                                self.choose_theme(&ctx, chosen);
                            }
                        }
                        Some(crate::appearance_ui::CardAction::Create) => {
                            self.open_theme_editor(&ctx, None);
                        }
                        Some(crate::appearance_ui::CardAction::Edit(theme)) => {
                            self.open_theme_editor(&ctx, Some(theme));
                        }
                        Some(crate::appearance_ui::CardAction::Delete(theme)) => {
                            self.theme_delete = Some(theme);
                        }
                        None => {}
                    }
                    if let Some(deleted) = self.theme_delete
                        && let Some(delete) = crate::theme_editor::confirm_delete(
                            &ctx,
                            deleted.title(language),
                            language,
                        )
                    {
                        self.theme_delete = None;
                        if delete {
                            self.delete_theme(&ctx, deleted);
                        }
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t(
                            "Чёрная тема выключает пиксели фона на OLED-экранах. Полноэкранный текст и карточка VK Микса остаются тёмными в любой теме.",
                            "The black theme switches background pixels off on OLED screens. Fullscreen lyrics and the VK Mix card stay dark in every theme.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.theme_save_failed || self.theme_file_failed.load(Ordering::Relaxed) {
                        ui.colored_label(
                            theme::error(),
                            t("Не удалось сохранить тему.", "Could not save the theme."),
                        );
                    }
                    if query.matches(Setting::Accent) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::Accent) {
                    ui.label(t("Цвет акцента", "Accent colour"));
                    ui.add_space(4.0);
                    let outcome = crate::appearance_ui::accent_picker(
                        ui,
                        &mut self.accent,
                        self.theme.palette().own_accent(),
                        language,
                    );
                    if outcome.changed {
                        theme::apply(ui.ctx(), self.theme, self.accent);
                        // A drag in the picker writes the file once, after it.
                        let deadline = Instant::now() + Duration::from_millis(600);
                        self.accent_save_at = Some(deadline);
                        ui.ctx().request_repaint_after(Duration::from_millis(600));
                    } else if outcome.dragging && self.accent_save_at.is_some() {
                        self.accent_save_at = Some(Instant::now() + Duration::from_millis(600));
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t(
                            "Цвет кнопок, ссылок, выделения и играющего трека. Слишком тёмные и светлые цвета приводятся к читаемой яркости.",
                            "The colour of buttons, links, highlights and the playing track. Very dark and light colours are brought to a readable brightness.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.theme_save_failed && !query.matches(Setting::Theme) {
                        ui.colored_label(
                            theme::error(),
                            t("Не удалось сохранить тему.", "Could not save the theme."),
                        );
                    }
                }
                if query.matches(Setting::Theme) {
                    ui.add_space(16.0);
                    let open = ui.add_enabled(
                        crate::app_paths::config_dir().is_ok(),
                        egui::Button::new(t("Открыть папку с темами", "Open themes folder")),
                    );
                    if open.clicked()
                        && let Ok(config) = crate::app_paths::config_dir()
                    {
                        let folder = config.join("themes");
                        // The path itself never reaches the log.
                        let opened =
                            std::fs::create_dir_all(&folder).is_ok() && open::that(&folder).is_ok();
                        crate::diagnostics::event(
                            "appearance",
                            if opened {
                                "themes folder opened"
                            } else {
                                "themes folder not opened"
                            },
                        );
                    }
                }
            }
            SettingsSection::Interface => {
                if query.matches(Setting::UiScale) {
                    self.ui_scale_settings(ui);
                    if query.matches(Setting::SystemTitlebar)
                        || query.matches(Setting::CompactSeek)
                        || query.matches(Setting::DoubleClickPlay)
                        || query.matches(Setting::SearchOnEnter)
                        || query.matches(Setting::SearchLists)
                        || query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::SystemTitlebar) {
                    let label = t("Системный заголовок окна", "System title bar");
                    if theme::switch(ui, &mut self.system_titlebar, label).changed() {
                        self.titlebar_save_failed = !save_titlebar_choice(self.system_titlebar);
                        self.window_reopen = true;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    ui.label(
                        RichText::new(t(
                            "Выключено — кнопки окна встроены в верхнюю панель VK Fast.",
                            "Off: window controls are integrated into the VK Fast toolbar.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.titlebar_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить оформление окна.",
                                "Could not save the window decoration preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::CompactSeek)
                        || query.matches(Setting::DoubleClickPlay)
                        || query.matches(Setting::SearchOnEnter)
                        || query.matches(Setting::SearchLists)
                        || query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::CompactSeek) {
                    let label = t("Короткая полоска по центру", "Centered compact seek bar");
                    if theme::switch(ui, &mut self.compact_seek_bar, label).changed() {
                        self.seek_layout_save_failed = !save_seek_layout(self.compact_seek_bar);
                    }
                    ui.label(
                        RichText::new(t(
                            "Выключено — полоска занимает всю ширину плеера.",
                            "Off: the seek bar spans the full player width.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.seek_layout_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить вид полоски.",
                                "Could not save the seek bar layout.",
                            ),
                        );
                    }
                    if query.matches(Setting::DoubleClickPlay)
                        || query.matches(Setting::SearchOnEnter)
                        || query.matches(Setting::SearchLists)
                        || query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::DoubleClickPlay) {
                    let label = t(
                        "Запускать трек двойным щелчком",
                        "Play tracks with a double click",
                    );
                    if theme::switch(ui, &mut self.double_click_to_play, label).changed() {
                        self.click_behavior_save_failed =
                            !save_click_behavior(self.double_click_to_play);
                    }
                    ui.label(RichText::new(t(
                        "Выключено — один клик по строке. Кнопка Play вместо номера всегда запускает трек одним кликом.",
                        "Off: click a row once. The Play button in place of its number always works with one click.",
                    )).small().color(theme::muted()));
                    if self.click_behavior_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить способ запуска треков.",
                                "Could not save the track click preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::SearchOnEnter) || query.matches(Setting::SearchLists)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::SearchOnEnter) {
                    let label = t("Поиск при нажатии Enter", "Search on Enter");
                    if theme::switch(ui, &mut self.search_on_enter, label).changed() {
                        self.search_on_enter_save_failed = !cfg!(test)
                            && preferences::save_search_on_enter(self.search_on_enter).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Выключено — на странице «Поиск» поиск начинается сразу при вводе текста.",
                            "Off: on the Search page, search starts as you type.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.search_on_enter_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку поиска.",
                                "Could not save the search preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::SearchLists)
                        || query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::SearchLists) {
                    let (mut history, mut popular) = (self.search_history, self.popular_searches);
                    let history_changed =
                        theme::switch(ui, &mut history, t("История поиска", "Search history"))
                            .changed();
                    ui.label(
                        RichText::new(t(
                            "Недавние запросы над популярными. Выключение удаляет сохранённую историю.",
                            "Recent searches above the popular ones. Turning it off deletes the saved history.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    ui.add_space(8.0);
                    let popular_changed = theme::switch(
                        ui,
                        &mut popular,
                        t("Популярные запросы", "Popular searches"),
                    )
                    .changed();
                    ui.label(
                        RichText::new(t(
                            "Что сейчас ищут в VK — на пустой странице поиска, под недавними запросами.",
                            "What people search for on VK now, on the empty search page under recent searches.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if history_changed || popular_changed {
                        self.set_search_lists(history, popular);
                    }
                    if self.search_lists_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку поиска.",
                                "Could not save the search preference.",
                            ),
                        );
                    }
                    if query.matches(Setting::MiddleAutoscroll)
                        || query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::MiddleAutoscroll) {
                    let label = t(
                        "Автопрокрутка по щелчку колёсиком",
                        "Autoscroll on middle click",
                    );
                    if theme::switch(ui, &mut self.middle_autoscroll, label).changed() {
                        self.middle_autoscroll_save_failed = !cfg!(test)
                            && preferences::save_middle_autoscroll(self.middle_autoscroll).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Щёлкните колёсиком на странице и ведите мышь вверх или вниз. Любой щелчок останавливает прокрутку.",
                            "Middle-click a page and move the mouse up or down. Any click stops scrolling.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.middle_autoscroll_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                    if query.matches(Setting::ExplicitBadge)
                        || query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::ExplicitBadge) {
                    let label = t("Значок Explicit у треков", "Explicit badge on tracks");
                    if theme::switch(ui, &mut self.explicit_badge, label).changed() {
                        self.explicit_badge_save_failed = !cfg!(test)
                            && preferences::save_explicit_badge(self.explicit_badge).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Буква E в квадрате рядом с названием трека, который VK отметил как содержащий ненормативную лексику.",
                            "A boxed E next to the title of tracks VK marks as explicit.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.explicit_badge_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                    if query.matches(Setting::Bitrate)
                        || query.matches(Setting::DeezerCovers)
                        || query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::Bitrate) {
                    let label = t("Битрейт трека", "Track bitrate");
                    if theme::switch(ui, &mut self.show_bitrate, label).changed() {
                        self.show_bitrate_save_failed = !cfg!(test)
                            && preferences::save_show_bitrate(self.show_bitrate).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Битрейт играющего трека рядом с его названием в плеере.",
                            "The playing track's bitrate next to its title in the player.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.show_bitrate_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                    if query.matches(Setting::DeezerCovers) || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::DeezerCovers) {
                    let label = t(
                        "Искать обложки, которых нет в VK",
                        "Find covers VK does not have",
                    );
                    if theme::switch(ui, &mut self.deezer_covers, label).changed() {
                        self.deezer_covers_save_failed = !cfg!(test)
                            && preferences::save_deezer_covers(self.deezer_covers).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Если у трека в VK нет обложки, она ищется в Deezer, iTunes, SoundCloud и NetEase по названию и исполнителю.",
                            "When VK has no cover for a track, it is looked up on Deezer, iTunes, SoundCloud and NetEase by title and artist.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.deezer_covers_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                    if query.matches(Setting::CoverFullscreen)
                        || query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::CoverFullscreen) {
                    let label = t(
                        "Полноэкранный режим при клике на обложку",
                        "Open fullscreen from the cover",
                    );
                    if theme::switch(ui, &mut self.cover_opens_fullscreen, label).changed() {
                        self.cover_opens_fullscreen_save_failed = !cfg!(test)
                            && preferences::save_cover_opens_fullscreen(
                                self.cover_opens_fullscreen,
                            )
                            .is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Клик по обложке трека в плеере открывает текст на весь экран вместо альбома, повторный — возвращает обратно.",
                            "Clicking the track's cover in the player opens fullscreen lyrics instead of the album; clicking it again goes back.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.cover_opens_fullscreen_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                    if query.matches(Setting::FullscreenInWindow)
                        || query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::FullscreenInWindow) {
                    let label = t(
                        "Полноэкранный текст в пределах окна",
                        "Fullscreen lyrics within the window",
                    );
                    if theme::switch(ui, &mut self.fullscreen_in_window, label).changed() {
                        self.fullscreen_in_window_save_failed = !cfg!(test)
                            && preferences::save_fullscreen_in_window(self.fullscreen_in_window)
                                .is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Текст занимает окно приложения, а само окно не разворачивается на весь экран.",
                            "The lyrics fill the app's window; the window itself doesn't expand to the whole screen.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.fullscreen_in_window_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                    if query.matches(Setting::HidePlayerInFullscreen)
                        || query.matches(Setting::TrackButtons)
                    {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::HidePlayerInFullscreen) {
                    let label = t(
                        "Скрывать плеер в полноэкранном режиме",
                        "Hide the player in fullscreen lyrics",
                    );
                    if theme::switch(ui, &mut self.hide_player_in_fullscreen, label).changed() {
                        self.hide_player_in_fullscreen_save_failed = !cfg!(test)
                            && preferences::save_hide_player_in_fullscreen(
                                self.hide_player_in_fullscreen,
                            )
                            .is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Панель плеера скрыта под полноэкранным текстом и появляется при наведении на нижний край экрана. Управлять воспроизведением также можно клавишами и медиакнопками.",
                            "The player bar stays hidden under fullscreen lyrics and slides up when you hover the bottom edge. Playback still follows the keyboard and the media keys.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.hide_player_in_fullscreen_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                    if query.matches(Setting::TrackButtons) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::TrackButtons) {
                    self.track_buttons_settings(ui);
                }
            }
            SettingsSection::Playback => {
                // A gap above every setting shown after another one.
                let mut shown = false;
                if query.matches(Setting::Normalization) {
                    if shown {
                        ui.add_space(16.0);
                    }
                    shown = true;
                    let label = t("Нормализация громкости", "Volume normalization");
                    if theme::switch(ui, &mut self.loudness_normalization, label).changed() {
                        self.player.set_normalization(self.loudness_normalization);
                        self.loudness_normalization_save_failed = !cfg!(test)
                            && preferences::save_loudness_normalization(
                                self.loudness_normalization,
                            )
                            .is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Все треки звучат примерно одинаково громко.",
                            "Every track plays at about the same loudness.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.loudness_normalization_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                }
                if query.matches(Setting::VolumeKeys) {
                    if shown {
                        ui.add_space(16.0);
                    }
                    shown = true;
                    let support = crate::volume_keys::support();
                    let available = support == crate::volume_keys::Support::Available;
                    let label = t(
                        "Изменение громкости с помощью Ctrl + мультимедийных клавиш",
                        "Adjust the volume with Ctrl + media keys",
                    );
                    let mut enabled = self.volume_keys_enabled && available;
                    if ui
                        .add_enabled_ui(available, |ui| theme::switch(ui, &mut enabled, label))
                        .inner
                        .changed()
                    {
                        self.volume_keys_enabled = enabled;
                        self.volume_keys_save_failed =
                            !cfg!(test) && preferences::save_volume_keys(enabled).is_err();
                    }
                    let hint = match support {
                        crate::volume_keys::Support::Available => t(
                            "Зажатие Ctrl при использовании мультимедийных клавиш будет менять громкость треков в VK Fast.",
                            "Holding down Ctrl while using media keys will change the volume of tracks in VK Fast.",
                        ),
                        // Hidden in a Wayland session, which takes no keys.
                        crate::volume_keys::Support::Wayland
                        | crate::volume_keys::Support::Unsupported => {
                            t("Недоступно в этой системе.", "Unavailable on this system.")
                        }
                    };
                    ui.label(RichText::new(hint).small().color(theme::muted()));
                    if self.volume_keys_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    } else if let Some(error) = self.volume_keys.error().filter(|_| enabled) {
                        ui.colored_label(
                            theme::error(),
                            match error {
                                crate::volume_keys::Error::Taken => t(
                                    "Эти сочетания уже заняты другой программой.",
                                    "Another program already uses these combinations.",
                                ),
                                crate::volume_keys::Error::Failed => t(
                                    "Не удалось занять клавиши громкости.",
                                    "Could not take the volume keys.",
                                ),
                            },
                        );
                    }
                }
                if query.matches(Setting::MixAfterQueue) {
                    if shown {
                        ui.add_space(16.0);
                    }
                    shown = true;
                    let label = t(
                        "Включать микс, когда очередь закончится",
                        "Start a mix when the queue ends",
                    );
                    if theme::switch(ui, &mut self.mix_after_queue, label).changed() {
                        self.mix_after_queue_save_failed = !cfg!(test)
                            && preferences::save_mix_after_queue(self.mix_after_queue).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Музыка продолжится миксом, похожим на последний трек.",
                            "Music continues with a mix based on the last track.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.mix_after_queue_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                }
                if query.matches(Setting::Crossfade) {
                    if shown {
                        ui.add_space(16.0);
                    }
                    shown = true;
                    self.crossfade_settings(ui);
                }
                if query.matches(Setting::Lyrics) {
                    if shown {
                        ui.add_space(18.0);
                    }
                    self.lyrics_settings(ui);
                }
            }
            SettingsSection::Cache => {
                if query.matches(Setting::CacheStatus) {
                    ui.label(t("Загруженное аудио сохраняется на диске для перемотки и повторного воспроизведения.",
                        "Loaded audio is kept on disk for seeking and playing again."));
                    ui.add_space(16.0);
                }
                if query.matches(Setting::CacheLimit) {
                    ui.label(t("Лимит аудиокэша", "Audio cache limit"));
                    let mut gb = self.cache_limit_mb as f32 / 1024.0;
                    ui.horizontal(|ui| {
                        let response = ui
                            .add_enabled_ui(self.audio_cache.is_some(), |ui| {
                                theme::slider(
                                    ui,
                                    &mut gb,
                                    0.0..=preferences::MAX_CACHE_MB as f32 / 1024.0,
                                    0.25,
                                )
                            })
                            .inner;
                        ui.label(format!("{gb:.2} {}", t("ГБ", "GB")));
                        if response.changed() {
                            self.cache_limit_mb = (gb * 1024.0).round() as u32;
                            self.cache_save_at = Some(Instant::now() + Duration::from_millis(500));
                        }
                    });
                    ui.label(RichText::new(if self.cache_limit_mb==0 { t("Кэш выключен","Cache is off") }
                        else { t("При достижении лимита старые записи удаляются автоматически.","Older entries are removed automatically when the limit is reached.") }).small().color(theme::muted()));
                    ui.add_space(16.0);
                    self.cache_age_setting(ui);
                    if query.matches(Setting::CacheStatus) || query.matches(Setting::CacheClear) {
                        ui.add_space(16.0);
                    }
                }
                if query.matches(Setting::CacheStatus) || query.matches(Setting::CacheClear) {
                    self.storage_panel(ui, &ctx);
                    ui.add_space(8.0);
                }
                if self.audio_cache.is_none() || self.cache_error || self.cache_save_failed {
                    ui.colored_label(
                        theme::error(),
                        t(
                            "Не удалось обновить кэш или сохранить настройки.",
                            "Could not update the cache or save settings.",
                        ),
                    );
                }
            }
            SettingsSection::Animations => {
                if query.matches(Setting::Animations) {
                    self.animation_settings(ui);
                }
                if query.matches(Setting::AnimatedBackdrop) {
                    if query.matches(Setting::Animations) {
                        ui.add_space(16.0);
                    }
                    let label = t(
                        "Анимированный фон в полноэкранном режиме",
                        "Animated fullscreen background",
                    );
                    if theme::switch(ui, &mut self.animated_backdrop, label).changed() {
                        self.animated_backdrop_save_failed = !cfg!(test)
                            && preferences::save_animated_backdrop(self.animated_backdrop).is_err();
                    }
                    ui.label(
                        RichText::new(t(
                            "Размытая обложка трека медленно переливается за текстом. Выключено — спокойный градиент в её цвете.",
                            "The track's blurred cover slowly drifts behind the lyrics. Off: a still gradient in its colour.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                    if self.animated_backdrop_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить настройку.",
                                "Could not save the setting.",
                            ),
                        );
                    }
                }
            }
            SettingsSection::Equalizer => {
                if query.matches(Setting::Equalizer) {
                    let outcome = crate::equalizer_ui::show(
                        ui,
                        language,
                        &mut self.equalizer,
                        &mut self.equalizer_ui,
                    );
                    self.equalizer_changed(&ctx, outcome);
                    if self.equalizer_save_failed {
                        ui.colored_label(
                            theme::error(),
                            t(
                                "Не удалось сохранить эквалайзер.",
                                "Could not save the equalizer.",
                            ),
                        );
                    }
                }
            }
            SettingsSection::About => {
                if query.matches(Setting::About) {
                    ui.horizontal(|ui| {
                        crate::app_icon::show(ui, 56.0);
                        ui.label(
                            RichText::new("VK")
                                .size(28.0)
                                .family(theme::semibold())
                                .color(theme::accent()),
                        );
                        ui.label(RichText::new("FAST").size(26.0).family(theme::semibold()));
                    });
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            t("Версия", "Version"),
                            env!("CARGO_PKG_VERSION")
                        ))
                        .color(theme::muted()),
                    );
                    ui.label(t("Музыкальный плеер для VK", "Music player for VK"));
                    ui.add_space(12.0);
                    ui.label(RichText::new("GPL-3.0-only").small().color(theme::muted()));
                }
                #[cfg(any(windows, target_os = "macos", test))]
                if query.matches(Setting::Updates) {
                    self.updater.settings(ui, language, &self.repaint_target);
                }
            }
        }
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

    /// Start each frame from the chosen width, unless the user is dragging
    /// the edge right now: egui then owns the size until the drag ends.
    pub(super) fn seed_panel_width(&self, ctx: &egui::Context, index: usize, id: &str) {
        let id = egui::Id::new(id);
        if ctx
            .read_response(id.with("__resize"))
            .is_some_and(|response| response.dragged())
        {
            return;
        }
        let state = egui::containers::panel::PanelState {
            outer_rect: egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.panel_widths[index], 1.0),
            ),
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

    /// The right lyrics/queue panel: resizable from its left edge, keeping
    /// the central page at least `MIN_CONTENT_WIDTH` wide.
    pub(super) fn right_side_panel(&self, ui: &egui::Ui) -> egui::Panel {
        self.seed_panel_width(ui.ctx(), 1, RIGHT_PANEL_ID);
        let max = (ui.available_width() - MIN_CONTENT_WIDTH)
            .clamp(RIGHT_PANEL_WIDTHS.0, RIGHT_PANEL_WIDTHS.1);
        egui::Panel::right(RIGHT_PANEL_ID)
            .resizable(true)
            // Neither a drag nor a double click on the edge closes the panel;
            // its own close button does.
            .drag_to_open(false)
            .default_size(self.panel_widths[1])
            .size_range(RIGHT_PANEL_WIDTHS.0..=max)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(theme::panel())
                    .stroke(theme::panel_line().unwrap_or(egui::Stroke::NONE))
                    .inner_margin(12)
                    // The page keeps its own 8 px on the right, so the gap to
                    // this card matches the page's gap to the left sidebar.
                    .outer_margin(egui::Margin {
                        left: 0,
                        right: 8,
                        top: 6,
                        bottom: 6,
                    })
                    .corner_radius(14),
            )
    }

    fn render(&mut self, ui: &mut egui::Ui) {
        let started = Instant::now();
        // Before any widget sees it: Space only pauses (or types in a field).
        keybinds::take_space(ui.ctx());
        if let Some(chosen) = self.theme_reveal.poll(ui.ctx()) {
            self.choose_theme(ui.ctx(), chosen);
        }
        theme::set_explicit_badges(ui.ctx(), self.explicit_badge);
        self.cover_flight.begin_frame();
        crate::page_flight::set_enabled(
            ui.ctx(),
            self.cover_flight_enabled && crate::animations::on(crate::animations::Kind::AlbumCover),
        );
        self.render_frame(ui);
        self.paint_cover_flight(ui.ctx());
        crate::page_flight::paint(ui.ctx(), &mut self.covers, self.page_rect);
        crate::queue_flight::paint(ui.ctx(), &mut self.covers);
        self.theme_reveal.paint(ui.ctx());
        self.autoscroll.show_cursor(ui.ctx());
        // Rows drawn this frame that still miss their album's name.
        self.request_album_titles(ui.ctx());
        self.log_frame(ui.ctx(), started);
    }

    /// The playing track's cover, between the player and fullscreen lyrics.
    fn paint_cover_flight(&mut self, ctx: &egui::Context) {
        let track = self.playing.as_ref();
        let large = track.and_then(crate::lyrics_ui::fullscreen_cover);
        let shown = track.and_then(crate::cover_lookup::cover);
        let urls: Vec<&str> = [large.as_deref(), shown.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        self.cover_flight.paint(ctx, &mut self.covers, &urls);
    }

    fn render_frame(&mut self, ui: &mut egui::Ui) {
        self.scrolling.apply(ui.ctx());
        crate::track_drag::begin_frame(ui.ctx());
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
            && !self.theme_leave
        {
            if ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Extra1)) {
                if self.lyrics.fullscreen {
                    self.set_lyrics_fullscreen(ui.ctx(), false);
                } else if self.settings_open
                    && self.settings_section == SettingsSection::Appearance
                    && self.theme_editor.is_some()
                {
                    // Back from the theme editor is back to the theme cards,
                    // after asking if something was changed.
                    self.leave_theme_editor(ui.ctx());
                } else {
                    self.go_back(ui.ctx());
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
                        *ui.visuals_mut() = theme::visuals(&crate::palette::current());
                    }
                    self.player_bar(ui);
                })
                .response
                .rect
        };
        // iOS: the native mini player and tab bar float over the page, which
        // runs on under them; this player shows only under fullscreen lyrics.
        let show_player = show_player && (!cfg!(target_os = "ios") || lyrics_fullscreen);
        let player = match (show_player, dark_bar) {
            (false, _) => None,
            (true, true) => Some(crate::palette::dark_scene(|| player(ui))),
            (true, false) => Some(player(ui)),
        };
        if lyrics_fullscreen {
            let player_reveal = if self.hide_player_in_fullscreen {
                self.advance_fullscreen_hover_player(ui.ctx())
            } else {
                self.lyrics.reset_player_reveal();
                0.0
            };
            let bottom_inset = lyrics_app::PLAYER_BAR_HEIGHT * player_reveal;
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                // Over the cover: a dark scene in a light theme too.
                .show(ui, |ui| {
                    theme::dark_scene(ui, |ui| self.lyrics_fullscreen(ui, bottom_inset))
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
        let left_max = (ui.available_width() * 0.4).clamp(LEFT_PANEL_WIDTHS.0, LEFT_PANEL_WIDTHS.1);
        self.seed_panel_width(ui.ctx(), 0, LEFT_PANEL_ID);
        // iOS has no left panel: its pages are in the tab bar, the library
        // on My music's Playlists page and every setting on one page.
        if !cfg!(target_os = "ios") {
            let left = egui::Panel::left(LEFT_PANEL_ID)
                .resizable(true)
                .default_size(self.panel_widths[0])
                .size_range(LEFT_PANEL_WIDTHS.0..=left_max)
                // Panels as dark as the page are set apart by a line.
                .show_separator_line(theme::panel_line().is_some())
                .frame(
                    Frame::new()
                        .fill(theme::panel())
                        .inner_margin(egui::Margin {
                            left: 18,
                            right: 18,
                            top: 18
                                + if self.system_titlebar {
                                    0
                                } else {
                                    titlebar::native_buttons_inset(ui.ctx()) as i8
                                },
                            bottom: if self.settings_open { 18 } else { 9 },
                        }),
                )
                .show(ui, |ui| {
                    if self.settings_open {
                        self.settings_sidebar(ui);
                    } else {
                        self.sidebar(ui);
                    }
                });
            self.remember_panel_width(ui.ctx(), 0, LEFT_PANEL_ID, left.response.rect.width());
        }
        egui::Panel::top("header")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(theme::background())
                    .inner_margin(HEADER_MARGIN),
            )
            .show(ui, |ui| self.toolbar(ui));
        // iOS: the queue and the lyrics are in the full player instead.
        if !cfg!(target_os = "ios") {
            self.right_panel(ui);
        }
        let page = egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::background())
                    .inner_margin(egui::Margin {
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
                    }),
            )
            .show(ui, |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                if self.settings_open {
                    self.settings_content(ui);
                } else if self.page == MusicPage::Home {
                    self.home_content(ui);
                } else if matches!(self.page, MusicPage::Search(_)) {
                    self.search_content(ui);
                } else if matches!(self.page, MusicPage::ArtistDiscography(_)) {
                    self.discography_content(ui);
                } else if self.page == MusicPage::LocalFiles {
                    self.local_files_content(ui);
                } else if self.page == MusicPage::Collections {
                    self.collections_content(ui);
                } else if self.page.detail_key().is_some() {
                    self.detail_content(ui);
                } else {
                    self.content(ui);
                }
            });
        self.page_rect = page.response.rect;
        self.search_popup(ui.ctx());
        crate::track_drag::end_frame(ui.ctx(), &mut self.covers);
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
                let message = if menu_error && *error == WebAudioError::Rejected {
                    self.language
                        .text(
                            "VK не разрешил выполнить это действие.",
                            "VK did not allow this action.",
                        )
                        .into()
                } else {
                    error.localized(self.language)
                };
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
                                ui.label(
                                    RichText::new(if menu_error {
                                        self.language.text(
                                            "Не удалось выполнить действие",
                                            "Could not complete the action",
                                        )
                                    } else {
                                        self.language.text(
                                            "Не удалось обновить мою музыку",
                                            "Could not update My music",
                                        )
                                    })
                                    .color(theme::strong()),
                                );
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

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        #[cfg(target_os = "ios")]
        {
            self.sync_ios_tabs(ui.ctx(), frame);
            self.sync_ios_player(ui.ctx(), frame);
            self.render_in_safe_area(ui);
            self.ios_now_playing(ui.ctx());
            crate::ios_scroll::sync(ui.ctx());
        }
        #[cfg(not(target_os = "ios"))]
        {
            let _ = frame;
            self.render(ui);
        }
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
            self.poll_system_tray(ctx, frame);
            self.poll_system_media(ctx, frame);
        }
        self.save_session_cookies();
        crate::ui_fonts::refresh(ctx);
        self.poll_instance_activation(ctx);
        self.poll_links(ctx);
        self.poll_link_track(ctx);
        self.poll_link_handler();
        self.cover_lookup.poll(self.deezer_covers);
        if self.deezer_covers && self.cover_lookup.prefetch_due() {
            crate::cover_lookup::prefetch(self.view_tracks());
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
        self.poll_mix_settings();
        self.poll_recommendation_settings(ctx);
        self.poll_cache(ctx);
        self.poll_theme_files(ctx);
        self.follow_vk_hold(ctx);
        self.publish_system_media();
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
        let snapshot = self.player.snapshot();
        let paused_buffering = snapshot.state == PlaybackState::Paused
            && self.playing.is_some()
            && !self.playing_offline
            && self.resume_position.is_none()
            && snapshot.buffered_until <= snapshot.position + 0.05;
        if self.playback_pending.is_some()
            || snapshot.state == PlaybackState::Loading
            || paused_buffering
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else if snapshot.state == PlaybackState::Playing {
            // Only when something visibly changes or the track ends: paused
            // music needs no wakes at all.
            let duration = self
                .playing
                .as_ref()
                .map_or(0.0, |track| f64::from(track.duration));
            let mut wake = playing_wake(snapshot.position, duration, self.seek_pixels);
            // Wake for the crossfade's start too, even with no window shown.
            let crossfade_in = duration - f64::from(self.crossfade_seconds) - snapshot.position;
            let skipped = self.crossfade_skipped.is_some()
                && self.crossfade_skipped == self.playing.as_ref().map(Track::key);
            if self.crossfade && !self.finished_handled && !skipped {
                // The preload and the crossfade itself, whichever comes next.
                let preload_in = crossfade_in - CROSSFADE_PRELOAD_SECONDS;
                for at in [preload_in, crossfade_in] {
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
    /// nothing for a while (`web_audio::vk_hold_left`) and, once the pause is
    /// over, loads music again by itself, with or without the window.
    fn follow_vk_hold(&mut self, ctx: &egui::Context) {
        if let Some(left) = crate::web_audio::vk_hold_left() {
            self.vk_hold_seen = true;
            ctx.request_repaint_after(left + Duration::from_millis(50));
        } else if self.vk_hold_seen && self.pending.is_none() {
            self.vk_hold_seen = false;
            if matches!(
                self.audio_error,
                Some(UiError::Music(WebAudioError::Temporary))
            ) && self.session.is_some()
            {
                crate::diagnostics::event("session", "VK pause over; loading music again");
                self.load_page(ctx, true);
            }
        }
    }
}

/// The next wake while music plays: when the elapsed time ticks to the next
/// second, the seek bar moves by a physical pixel (at most twice a second),
/// or the track ends (its end is noticed by polling). Between 50 ms and 1 s.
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

/// Background threads that only read from VK or the compositor, safe to
/// leave behind when the application exits.
fn read_only_worker(name: Option<&str>) -> bool {
    matches!(
        name,
        Some(
            "vk-api"
                | "vk-home"
                | "vk-home-catalog"
                | "vk-home-playlist"
                | "vk-search"
                | "vk-artist-album"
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
                | "vk-screen-cache"
                | "vk-library-tail"
                | "vk-album-titles"
                | "vk-album-names"
        )
    )
}

impl Drop for MusicApp {
    fn drop(&mut self) {
        self.tray.detach();
        self.system_media.detach();
        self.discord_rpc.detach();
        // Capture committed media time before Stop resets the engine snapshot.
        let resume = self.playback_resume_snapshot();
        self.cancel_qr();
        self.cancel_password_login();
        self.pending = None;
        self.home_request = None;
        self.detail_request = None;
        self.playlist_request = None;
        self.metadata_request = None;
        self.like_request = None;
        self.playlist_add_request = None;
        self.playlist_create_form = None;
        self.playlist_create_request = None;
        self.playlist_controls = playlist_actions::State::default();
        self.library_browser = library_app::State::default();
        self.audio_upload = audio_upload_app::State::default();
        self.search.cancel_requests();
        self.mix_request = None;
        if let Some(cancel) = self.playback_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.playback_pending = None;
        self.pause_after_resolve = false;
        self.player.stop();
        // A removal whose Undo was still offered is sent; the worker below
        // is awaited like other account changes.
        self.send_playlist_removal();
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
        for worker in self.workers.drain(..) {
            // Canceled reads may still wait for VK's answer (up to the HTTP
            // timeout); the process exits without them. Saves and account
            // changes are still awaited.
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
        crate::volume_keys::support(),
        crate::volume_keys::Support::Wayland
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
mod tests {
    use super::*;

    #[test]
    fn playing_wakes_only_for_visible_changes_and_the_track_end() {
        let secs = |wait: std::time::Duration| wait.as_secs_f64();
        // A 3-minute track on a wide bar: the next second, at most twice a
        // second for the bar, never the old ten times a second.
        let wait = secs(playing_wake(10.2, 180.0, 750.0));
        assert!((0.5..=0.81).contains(&wait), "{wait}");
        assert!(secs(playing_wake(10.0, 180.0, 750.0)) >= 0.5);
        // A long track on a narrow bar still updates the elapsed seconds.
        assert!(secs(playing_wake(10.0, 3600.0, 100.0)) <= 1.01);
        // The end is caught right after it comes.
        let wait = secs(playing_wake(179.9, 180.0, 750.0));
        assert!((0.05..=0.13).contains(&wait), "{wait}");
        assert!((secs(playing_wake(181.0, 180.0, 750.0)) - 0.05).abs() < 1e-9);
        // An unknown length is checked often.
        assert!(secs(playing_wake(5.5, 0.0, 750.0)) <= 0.25);
    }
    use crate::web_audio::MixPage;

    struct SeekIntentHarness {
        context: egui::Context,
        preview: Option<f64>,
        position: f64,
        displayed: f64,
        commits: Vec<f64>,
        tick: u32,
        focused: bool,
        enabled: bool,
    }

    impl SeekIntentHarness {
        fn new() -> Self {
            Self {
                context: egui::Context::default(),
                preview: None,
                position: 10.0,
                displayed: 10.0,
                commits: Vec::new(),
                tick: 0,
                focused: true,
                enabled: true,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::Response {
            self.tick += 1;
            self.displayed = self.preview.unwrap_or(self.position);
            let context = self.context.clone();
            let mut response = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 100.0),
                    )),
                    time: Some(f64::from(self.tick) * 0.1),
                    focused: self.focused,
                    events,
                    ..Default::default()
                },
                |ui| {
                    let result = ui
                        .add_enabled_ui(self.enabled, |ui| {
                            seek_bar::show(
                                ui,
                                &mut self.displayed,
                                seek_bar::Progress {
                                    duration: 100.0,
                                    width: 240.0,
                                    label: "Synthetic seek",
                                    loading: false,
                                },
                            )
                        })
                        .inner;
                    if let Some(target) =
                        seek_commit(&mut self.preview, self.displayed, 100.0, &result)
                    {
                        self.position = target;
                        self.commits.push(target);
                    }
                    response = Some(result);
                },
            );
            output.textures_delta.clear();
            response.unwrap()
        }

        fn warm(&mut self) -> egui::Response {
            self.frame(Vec::new());
            self.frame(Vec::new())
        }
    }

    fn seek_pointer(position: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn seeking_previews_press_hold_and_drag_but_commits_only_once_on_release() {
        let mut gesture = SeekIntentHarness::new();
        let rect = gesture.warm().rect;
        let point = |fraction| {
            egui::pos2(
                rect.left() + 8.0 + (rect.width() - 16.0) * fraction,
                rect.center().y,
            )
        };
        let pressed = gesture.frame(seek_pointer(point(0.25), true));
        assert!(pressed.is_pointer_button_down_on());
        assert!(
            !pressed.dragged(),
            "Press must cover the pre-drag decision frame"
        );
        assert!((gesture.displayed - 25.0).abs() < 1e-5);
        assert!(gesture.preview.is_some());
        assert!(gesture.commits.is_empty());
        gesture.frame(Vec::new());
        assert!(gesture.commits.is_empty());
        for fraction in [0.4, 0.6, 0.8] {
            let moved = gesture.frame(vec![egui::Event::PointerMoved(point(fraction))]);
            assert!(moved.dragged());
            assert!((gesture.displayed - f64::from(fraction) * 100.0).abs() < 1e-5);
            assert!(gesture.commits.is_empty());
        }
        let released = gesture.frame(seek_pointer(point(0.8), false));
        assert!(released.drag_stopped());
        assert!(
            !released.changed(),
            "An unchanged release must still commit its preview"
        );
        assert_eq!(gesture.commits.len(), 1);
        assert!((gesture.commits[0] - 80.0).abs() < 1e-5);
        assert!(gesture.preview.is_none());
        gesture.frame(Vec::new());
        assert_eq!(gesture.commits.len(), 1);
    }

    #[test]
    fn seek_click_and_outside_release_commit_the_final_pointer_once() {
        for outside in [false, true] {
            for had_drag_frame in [false, true] {
                let mut gesture = SeekIntentHarness::new();
                let rect = gesture.warm().rect;
                let start = egui::pos2(rect.center().x, rect.center().y);
                gesture.frame(seek_pointer(start, true));
                assert!(gesture.commits.is_empty());
                if had_drag_frame {
                    gesture.frame(vec![egui::Event::PointerMoved(
                        start + egui::vec2(40.0, 0.0),
                    )]);
                    assert!(gesture.commits.is_empty());
                }
                let end = if outside {
                    egui::pos2(rect.right() + 30.0, rect.center().y)
                } else {
                    start
                };
                gesture.frame(seek_pointer(end, false));
                assert_eq!(gesture.commits.len(), 1);
                let expected = if outside { 100.0 } else { 50.0 };
                assert!((gesture.commits[0] - expected).abs() < 1e-5);
                assert!(gesture.preview.is_none());
                gesture.frame(Vec::new());
                assert_eq!(gesture.commits.len(), 1);
            }
        }
    }

    #[test]
    fn keyboard_seek_commits_immediately_and_lost_focus_or_disable_cancels_preview() {
        let mut gesture = SeekIntentHarness::new();
        let response = gesture.warm();
        gesture
            .context
            .memory_mut(|memory| memory.request_focus(response.id));
        gesture.frame(vec![egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: Some(egui::Key::ArrowRight),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(gesture.commits, [15.0]);
        assert!(gesture.preview.is_none());

        for disable in [false, true] {
            let mut gesture = SeekIntentHarness::new();
            let response = gesture.warm();
            gesture.frame(seek_pointer(response.rect.center(), true));
            gesture.frame(vec![egui::Event::PointerMoved(
                response.rect.center() + egui::vec2(30.0, 0.0),
            )]);
            assert!(gesture.preview.is_some());
            assert!(gesture.commits.is_empty());
            gesture.focused = disable;
            gesture.enabled = !disable;
            gesture.frame(vec![egui::Event::PointerGone]);
            assert!(gesture.preview.is_none());
            assert!(gesture.commits.is_empty());
            gesture.focused = true;
            gesture.enabled = true;
            let release = gesture.frame(seek_pointer(response.rect.center(), false));
            assert!(
                gesture.commits.is_empty(),
                "Canceled gesture committed on release (disable={disable}, clicked={}, drag_stopped={}, changed={}): {:?}",
                release.clicked(),
                release.drag_stopped(),
                release.changed(),
                gesture.commits,
            );
        }
    }

    #[test]
    fn seek_track_reserves_compact_time_slots_once_for_each_track() {
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            let context = egui::Context::default();
            let mut app = account_ui_app(&context, Language::English);
            let mut frame = 0;
            for duration in [0, 180, 600, 3661] {
                let mut first_track = None;
                app.playing = Some(Track {
                    explicit: false,
                    added: None,
                    unavailable: None,
                    id: 77,
                    owner_id: 42,
                    artist: "Synthetic artist".into(),
                    title: "Synthetic track".into(),
                    duration,
                    url: None,
                    cover_url: None,
                    subtitle: None,
                    artists: Vec::new(),
                    album: None,
                    library_liked: None,
                    release_key: None,
                    library_source_key: None,
                });
                for position in [0.0_f64, 599.0, 600.0] {
                    // The player is stopped and has no device/source. This
                    // paints a preview label without issuing Player::seek.
                    let (output, track) = (0..4)
                        .find_map(|_| {
                            app.seek_position = Some(position);
                            let output =
                                account_ui_frame(&context, &mut app, size, &mut frame, Vec::new());
                            let track = account_ui_shapes(&output).into_iter().find_map(|shape| {
                                crate::seek_bar::painted_capsule(shape)
                                    .map(|(rect, _)| rect)
                                    .filter(|rect| {
                                        (rect.height() - 7.0).abs() <= 0.5
                                            && rect.width() > size.x * 0.5
                                    })
                            });
                            // The initial invisible panel-sizing pass paints no
                            // controls. Compare from the first visible frame.
                            track.map(|track| (output, track))
                        })
                        .expect("Missing seek track");
                    if let Some(first) = first_track {
                        assert_eq!(
                            track, first,
                            "Seek bar moved with duration={duration}, position={position} at {size:?}"
                        );
                    } else {
                        first_track = Some(track);
                    }
                    let elapsed = time_label(position.min(f64::from(duration)));
                    let total = time_label(f64::from(duration));
                    let labels: Vec<_> = account_ui_shapes(&output)
                        .into_iter()
                        .filter_map(|shape| match shape {
                            egui::Shape::Text(text)
                                if text.galley.text() == elapsed || text.galley.text() == total =>
                            {
                                Some(text.visual_bounding_rect())
                            }
                            _ => None,
                        })
                        .collect();
                    let elapsed_rect = labels
                        .iter()
                        .find(|label| label.right() < track.left())
                        .unwrap();
                    let total_rect = labels
                        .iter()
                        .find(|label| label.left() > track.right())
                        .unwrap();
                    assert!(
                        track.left() - elapsed_rect.right() < 14.0,
                        "Excess elapsed-time gap"
                    );
                    assert!(
                        total_rect.left() - track.right() < 14.0,
                        "Excess duration gap"
                    );
                    assert!(
                        app.time_slots.unwrap().width < 48.0,
                        "Oversized time reservation"
                    );
                    assert!(app.seek_position.is_none());
                }
            }
        }
    }

    // These UI fixtures never load saved preferences, caches or account data.
    pub(super) fn account_ui_app(ctx: &egui::Context, language: Language) -> MusicApp {
        theme::install(ctx);
        MusicApp {
            session: None,
            pending: None,
            restoring: false,
            workers: Vec::new(),
            library: Library::default(),
            track_view_cache: track_view_cache::TrackViewCache::default(),
            page: MusicPage::default(),
            scrolling: Scrolling::default(),
            back_history: Vec::new(),
            forward_history: Vec::new(),
            last_history_frame: None,
            recent: Vec::new(),
            recent_save_pending: None,
            recent_save_current: None,
            recent_save_queue: HashMap::new(),
            recent_latest: HashMap::new(),
            play_queue: None,
            play_order: PlaybackOrder::default(),
            playback_modes_writer: crate::playback_modes::Writer::default(),
            queued_tracks: HashMap::new(),
            queue_ui: queue_app::PanelState::default(),
            lyrics: lyrics_app::State::default(),
            queue_origin: None,
            home_collections: Vec::new(),
            home_sources: Vec::new(),
            home_catalog: Default::default(),
            catalog_request: None,
            catalog_mix: None,
            mix_tuning: None,
            mix_settings: MixSettingsDialog::default(),
            recommendations: recommendations_app::State::default(),
            home_request: None,
            home_requested: false,
            home_error: None,
            home_autoplay: None,
            details: HashMap::new(),
            playlist_items: Vec::new(),
            editable_playlists: Vec::new(),
            playlist_add_request: None,
            playlist_create_form: None,
            playlist_create_request: None,
            playlist_controls: playlist_actions::State::default(),
            library_browser: library_app::State::fixture(),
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
            detail_request: None,
            detail_error: None,
            metadata_request: None,
            metadata_attempted: HashSet::new(),
            fullscreen_metadata: None,
            like_request: None,
            dislike_request: None,
            disliked: HashSet::new(),
            like_aliases: HashMap::new(),
            removed_from_library: HashSet::new(),
            like_error: None,
            library_refresh_due: false,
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
            player: Player::new(),
            blocked_artists: crate::blocked_artists::Blocked::default(),
            skipping_blocked: false,
            unavailable_playback: unavailable_playback::State::default(),
            playback_retry: playback_retry::State::default(),
            system_media: system_media_app::State::default(),
            tray: tray_app::State::default(),
            minimize_to_tray: false,
            tray_save_failed: false,
            logging_enabled: false,
            logging_save_failed: false,
            logging_runtime_failed: false,
            discord_rpc: discord_rpc_app::State::default(),
            discord_rpc_enabled: false,
            discord_rpc_save_failed: false,
            link_handler: None,
            link_handler_pending: None,
            link_handler_error: None,
            pending_link: None,
            link_track: None,
            #[cfg(any(windows, target_os = "macos", test))]
            updater: update_app::State::default(),
            playing: None,
            playback_pending: None,
            pause_after_resolve: false,
            playing_offline: false,
            loading_since: None,
            playback_cancel: None,
            playback_error: None,
            logged_playback_failure: None,
            seek_position: None,
            time_slots: None,
            resume_position: None,
            finished_handled: false,
            advance_on_load: false,
            covers: CoverCache::new(),
            avatars: AvatarCache::new(),
            avatar_refresh_ready: false,
            avatar_refresh_url: None,
            volume_save_at: None,
            volume_save_failed: false,
            equalizer: crate::equalizer::Settings::default(),
            equalizer_ui: crate::equalizer_ui::State::default(),
            equalizer_save_at: None,
            equalizer_save_failed: false,
            compact_seek_bar: false,
            seek_layout_save_failed: false,
            // Existing layout fixtures exercise the system-decorated variant.
            // Custom chrome and live switching are covered separately below.
            system_titlebar: true,
            titlebar_save_failed: false,
            double_click_to_play: false,
            click_behavior_save_failed: false,
            search_on_enter: true,
            search_history: true,
            popular_searches: true,
            search_lists_save_failed: false,
            search_history_writer: Default::default(),
            track_buttons_player: crate::track_buttons::Set::PLAYER,
            track_buttons_lists: crate::track_buttons::Set::LISTS,
            local: local_music_app::LocalMusic::default(),
            track_buttons_save_failed: false,
            download_dir: String::new(),
            download_dir_save_failed: false,
            download_dir_pick: None,
            downloads: Vec::new(),
            add_tracks: None,
            search_on_enter_save_failed: false,
            middle_autoscroll: false,
            middle_autoscroll_save_failed: false,
            explicit_badge: true,
            explicit_badge_save_failed: false,
            show_bitrate: false,
            show_bitrate_save_failed: false,
            deezer_covers: true,
            deezer_covers_save_failed: false,
            cover_lookup: crate::cover_lookup::Lookup::new(RepaintTarget::default(), false),
            preloaded_cover: None,
            animated_backdrop: true,
            cover_opens_fullscreen: false,
            cover_opens_fullscreen_save_failed: false,
            fullscreen_in_window: false,
            fullscreen_in_window_save_failed: false,
            animations_save_failed: false,
            like_asked: None,
            hide_player_in_fullscreen: false,
            hide_player_in_fullscreen_save_failed: false,
            theme: theme::Theme::default(),
            accent: theme::Accent::default().color(),
            accent_save_at: None,
            theme_save_failed: false,
            theme_editor: None,
            theme_file_failed: Arc::default(),
            theme_delete: None,
            theme_leave: false,
            theme_reload: None,
            theme_watcher: None,
            theme_reveal: Default::default(),
            theme_reveal_enabled: false,
            cover_flight: Default::default(),
            cover_flight_enabled: false,
            theme_files_changed: Arc::default(),
            theme_files_due: None,
            appearance_frame: None,
            theme_reloads: 0,
            cache_jobs: 0,
            saved_theme: None,
            deleted_theme: None,
            ui_scale: preferences::DEFAULT_UI_SCALE,
            ui_scale_applied: preferences::DEFAULT_UI_SCALE,
            ui_scale_save_at: None,
            ui_scale_save_failed: false,
            ui_scale_set_frame: None,
            auto_ui_scale: false,
            auto_ui_scale_save_failed: false,
            animated_backdrop_save_failed: false,
            volume_keys_enabled: false,
            volume_keys_save_failed: false,
            volume_keys: crate::volume_keys::VolumeKeys::default(),
            seek_pixels: 0.0,
            autoscroll: Default::default(),
            page_rect: egui::Rect::NOTHING,
            page_key: None,
            mix_after_queue: false,
            mix_after_queue_save_failed: false,
            crossfade: false,
            crossfade_seconds: preferences::DEFAULT_CROSSFADE_SECONDS,
            loudness_normalization: false,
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
            library_tail: Vec::new(),
            library_tail_start: None,
            library_tail_request: None,
            row_number_offset: 0,
            row_number_count: 0,
            broadcast: false,
            broadcast_save_failed: false,
            broadcast_sent: None,
            broadcast_pending: None,
            window_reopen: false,
            panel_widths: DEFAULT_PANEL_WIDTHS,
            ui_context: ctx.clone(),
            repaint_target: RepaintTarget::new(ctx),
            instance_activation: None,
            audio_cache: None,
            cache_limit_mb: preferences::DEFAULT_CACHE_MB,
            cache_max_age_days: preferences::DEFAULT_CACHE_AGE_DAYS,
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
        }
    }

    pub(super) fn account_ui_shapes(output: &egui::FullOutput) -> Vec<&egui::Shape> {
        fn flatten<'a>(shape: &'a egui::Shape, output: &mut Vec<&'a egui::Shape>) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        flatten(shape, output);
                    }
                }
                _ => output.push(shape),
            }
        }
        let mut shapes = Vec::new();
        for shape in &output.shapes {
            flatten(&shape.shape, &mut shapes);
        }
        shapes
    }

    pub(super) fn account_ui_text_rect(
        output: &egui::FullOutput,
        label: &str,
    ) -> Option<egui::Rect> {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
    }

    fn account_ui_button_rect(output: &egui::FullOutput, label: &str) -> egui::Rect {
        let text = account_ui_text_rect(output, label)
            .unwrap_or_else(|| panic!("Missing button text: {label}"));
        account_ui_shapes(output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if (34.0..=40.0).contains(&rect.rect.height())
                        && rect.rect.expand(1.0).contains_rect(text) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .min_by(|a, b| a.area().total_cmp(&b.area()))
            .unwrap_or_else(|| panic!("Missing button background: {label} at {text:?}"))
    }

    pub(super) fn account_ui_frame(
        ctx: &egui::Context,
        app: &mut MusicApp,
        size: egui::Vec2,
        frame: &mut u32,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        *frame += 1;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                time: Some(f64::from(*frame) * 0.1),
                events,
                ..Default::default()
            },
            |ui| app.render(ui),
        );
        output.textures_delta.clear();
        let volume_save = app.volume_save_at.take();
        let cache_save = app.cache_save_at.take();
        assert!(volume_save.is_none(), "UI armed an unintended volume write");
        assert!(
            cache_save.is_none(),
            "UI armed an unintended cache preference write"
        );
        assert!(
            app.workers.is_empty(),
            "UI started a worker without a login click"
        );
        assert!(app.qr_pending.is_none());
        assert!(app.qr_control.is_none());
        output
    }

    pub(super) fn account_ui_click(
        ctx: &egui::Context,
        app: &mut MusicApp,
        size: egui::Vec2,
        frame: &mut u32,
        position: egui::Pos2,
    ) -> egui::FullOutput {
        let events = |pressed| {
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        account_ui_frame(ctx, app, size, frame, events(true));
        account_ui_frame(ctx, app, size, frame, events(false))
    }

    #[test]
    fn compact_library_rows_keep_uniform_fill_and_virtualized_stride_without_load_controls() {
        fn covers(output: &egui::FullOutput) -> Vec<egui::Rect> {
            account_ui_shapes(output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::selected()
                            && (rect.rect.width() - 40.0).abs() <= 0.5
                            && (rect.rect.height() - 40.0).abs() <= 0.5
                            && rect.rect.left() > 200.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .collect()
        }
        fn same_cover_column(output: &egui::FullOutput, left: f32) {
            let images = covers(output);
            assert!(!images.is_empty(), "No 40 px row artwork rendered");
            for image in images {
                assert!(
                    (image.left() - left).abs() <= 0.5,
                    "Digits or the playing icon shifted artwork: {image:?}, expected x={left}"
                );
            }
        }
        fn scroll_rows(
            ctx: &egui::Context,
            app: &mut MusicApp,
            size: egui::Vec2,
            frame: &mut u32,
            position: egui::Pos2,
            delta: f32,
        ) -> egui::FullOutput {
            let _ = account_ui_frame(
                ctx,
                app,
                size,
                frame,
                vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta: egui::vec2(0.0, delta / 120.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            for _ in 0..6 {
                let _ = account_ui_frame(ctx, app, size, frame, Vec::new());
            }
            // Only scrolling is simulated. Clearing hover makes the uniform
            // row/background assertions independent of pointer feedback.
            account_ui_frame(ctx, app, size, frame, vec![egui::Event::PointerGone])
        }
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            for language in [Language::Russian, Language::English] {
                for connected in [false, true] {
                    let ctx = egui::Context::default();
                    let mut app = account_ui_app(&ctx, language);
                    let (sender, receiver) = mpsc::sync_channel(1);
                    if connected {
                        app.session = Some(Session {
                            profile: Profile {
                                id: 42,
                                first_name: "Test".into(),
                                last_name: "User".into(),
                                avatar_url: None,
                            },
                            cache_warning: false,
                            music: None,
                        });
                        // A short connected page is deliberately underfilled.
                        // Its existing request must never be replaced by paging.
                        app.pending = Some(receiver);
                    } else {
                        app.demo = true;
                        drop(receiver);
                    }
                    let count = if connected { 4 } else { 100 };
                    app.library.tracks = (1..=count)
                        .map(|id| Track {
                            explicit: false,
                            added: None,
                            unavailable: None,
                            id,
                            owner_id: 42,
                            title: format!(
                                "ROW {id:03} — {}",
                                "Длинное название / Long title ".repeat(4)
                            ),
                            artist: format!(
                                "ARTIST {id:03} — {}",
                                "Длинный исполнитель / Long artist ".repeat(4)
                            ),
                            duration: 180,
                            url: None,
                            cover_url: None,
                            subtitle: None,
                            artists: Vec::new(),
                            album: None,
                            library_liked: None,
                            release_key: None,
                            library_source_key: None,
                        })
                        .collect();
                    app.library.total = Some(0); // The old counter showed N of 0.
                    app.library.offset = count as usize;
                    app.library.exhausted = !connected;
                    app.selected = Some((42, 1));
                    let mut frame = 0;
                    let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                    for _ in 0..3 {
                        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                    }
                    let shapes = account_ui_shapes(&output);
                    let mut rows: Vec<_> = shapes
                        .iter()
                        .filter_map(|shape| match shape {
                            egui::Shape::Rect(rect)
                                if (rect.rect.height() - 54.0).abs() <= 0.5
                                    && rect.rect.width() > 200.0
                                    && rect.rect.left() > 200.0 =>
                            {
                                Some((rect.rect, rect.fill))
                            }
                            _ => None,
                        })
                        .collect();
                    rows.sort_by(|left, right| left.0.top().total_cmp(&right.0.top()));
                    assert!(rows.len() >= 3, "Too few rows rendered at {size:?}");
                    for (rect, fill) in &rows {
                        assert_eq!(
                            *fill,
                            theme::background(),
                            "Unexpected zebra/selection fill at {rect:?}"
                        );
                    }
                    let artwork = covers(&output);
                    let cover_left = artwork.first().expect("Missing row artwork").left();
                    same_cover_column(&output, cover_left);
                    for (row, _) in rows.iter().take(2) {
                        let label = |prefix: &str| {
                            shapes
                                .iter()
                                .find_map(|shape| match shape {
                                    egui::Shape::Text(text)
                                        if text.galley.text().starts_with(prefix)
                                            && row
                                                .contains(text.visual_bounding_rect().center()) =>
                                    {
                                        Some(text.visual_bounding_rect())
                                    }
                                    _ => None,
                                })
                                .unwrap_or_else(|| panic!("Missing {prefix} inside row {row:?}"))
                        };
                        let title = label("ROW ");
                        let artist = label("ARTIST ");
                        assert!(
                            row.expand(0.5).contains_rect(title),
                            "Clipped title: {title:?} in {row:?}"
                        );
                        assert!(
                            row.expand(0.5).contains_rect(artist),
                            "Clipped artist: {artist:?} in {row:?}"
                        );
                        assert!(
                            title.bottom() + 0.5 <= artist.top(),
                            "Title/artist overlap in {row:?}"
                        );
                        assert!(
                            artwork.iter().any(|image| row.contains_rect(*image)),
                            "40 px artwork does not fit its own row {row:?}"
                        );
                    }
                    for pair in rows.windows(2) {
                        assert!(
                            (pair[1].0.top() - pair[0].0.top() - 58.0).abs() <= 0.5,
                            "Row cursor/virtualization drift at {size:?}: {:?} then {:?}",
                            pair[0].0,
                            pair[1].0
                        );
                        assert!(pair[1].0.top() >= pair[0].0.bottom() + 3.5);
                    }
                    let search = shapes
                        .iter()
                        .find_map(|shape| match shape {
                            egui::Shape::Rect(rect)
                                if rect.fill == theme::surface()
                                    && rect.rect.width() >= rows[0].0.width() * 0.9
                                    && rect.rect.left() >= rows[0].0.left() - 1.0
                                    && rect.rect.bottom() <= rows[0].0.top()
                                    && rect.rect.height() < 50.0 =>
                            {
                                Some(rect.rect)
                            }
                            _ => None,
                        })
                        .expect("Missing compact search field");
                    assert!(
                        search.height() <= 36.5,
                        "Search field is too tall: {search:?}"
                    );
                    for shape in &shapes {
                        if let egui::Shape::Text(text) = shape {
                            let label = text.galley.text();
                            assert!(
                                !label.starts_with("Загружено ") && !label.starts_with("Loaded ")
                            );
                            assert!(
                                !label.starts_with("Показано:") && !label.starts_with("Shown:")
                            );
                            assert_ne!(label, "Загрузить ещё");
                            assert_ne!(label, "Load more");
                        }
                    }
                    drop(shapes);
                    if !connected {
                        let pointer = egui::pos2(rows[0].0.left() + 80.0, rows[1].0.center().y);
                        output =
                            scroll_rows(&ctx, &mut app, size, &mut frame, pointer, -6.0 * 58.0);
                        same_cover_column(&output, cover_left);
                        assert!(
                            account_ui_shapes(&output).iter().any(|shape| match shape {
                                egui::Shape::Text(text) =>
                                    text.galley.text().starts_with("ROW 007"),
                                _ => false,
                            }),
                            "Scroll fixture did not expose row 7"
                        );
                        app.playing = Some(app.library.tracks[6].clone());
                        app.selected = app.playing.as_ref().map(Track::key);
                        for _ in 0..3 {
                            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                        }
                        same_cover_column(&output, cover_left);
                        output =
                            scroll_rows(&ctx, &mut app, size, &mut frame, pointer, -3.0 * 58.0);
                        same_cover_column(&output, cover_left);
                        assert!(
                            account_ui_shapes(&output).iter().any(|shape| match shape {
                                egui::Shape::Text(text) =>
                                    text.galley.text().starts_with("ROW 010"),
                                _ => false,
                            }),
                            "Scroll fixture did not expose a two-digit index"
                        );
                    }
                    if connected {
                        assert!(
                            sender
                                .send(Ok(Reply::Audio(page(0, &[]), false, None)))
                                .is_ok(),
                            "Rendering replaced the existing pagination receiver"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn home_navigation_sits_above_music_and_keeps_the_current_queue() {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            app.demo = true;
            app.library.tracks = page(3, &[1, 2, 3]).items;
            app.library.exhausted = true;
            app.recent = page(1, &[9]).items;
            app.play_queue = Some(page(2, &[9, 10]).items);
            app.playing = app.recent.first().cloned();
            let size = egui::vec2(1040.0, 720.0);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let home = account_ui_text_rect(&output, language.text("Главная", "Home")).unwrap();
            let music =
                account_ui_text_rect(&output, language.text("Моя музыка", "My music")).unwrap();
            assert!(home.bottom() < music.top());
            account_ui_click(&ctx, &mut app, size, &mut frame, home.center());
            assert!(app.page == MusicPage::Home);
            assert_eq!(app.playing.as_ref().map(Track::key), Some((1, 9)));
            assert_eq!(app.adjacent_track(true), Some((1, 10)));
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let recent =
                account_ui_text_rect(&output, language.text("Недавнее", "Recent")).unwrap();
            account_ui_click(&ctx, &mut app, size, &mut frame, recent.center());
            assert!(app.page == MusicPage::Recent);
            assert_eq!(
                app.view_tracks()
                    .iter()
                    .map(|track| track.id)
                    .collect::<Vec<_>>(),
                [9]
            );
            assert_eq!(app.adjacent_track(true), Some((1, 10)));
            for _ in 0..2 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let music =
                account_ui_text_rect(&output, language.text("Моя музыка", "My music")).unwrap();
            account_ui_click(&ctx, &mut app, size, &mut frame, music.center());
            assert!(app.page == MusicPage::Library);
            assert_eq!(app.library.tracks.len(), 3);
            assert_eq!(app.adjacent_track(true), Some((1, 10)));
        }
    }

    #[test]
    fn a_late_catalog_hides_duplicate_genre_cards_and_keeps_loaded_tracks() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.session = Some(Session {
            profile: Profile {
                id: 42,
                first_name: "Test".into(),
                last_name: "User".into(),
                avatar_url: None,
            },
            music: None,
            cache_warning: false,
        });
        let source = |id: &str, title: &str| crate::web_audio::HomeCollection {
            id: id.into(),
            owner_id: 42,
            playlist_id: 5,
            title: title.into(),
            subtitle: String::new(),
            cover_url: None,
            access_key: None,
            tracks: Vec::new(),
        };
        app.home_sources = vec![source("for-you", "Для вас"), source("pop", "Поп")];
        app.rebuild_home_collections();
        assert_eq!(app.home_collections.len(), 2, "legacy Home shows first");
        app.home_collections[0].tracks = page(2, &[7, 8]).items;

        let mut catalog = crate::web_audio::HomeCatalog::default();
        catalog.genres.push(crate::web_audio::MixTile {
            id: "pop_genre".into(),
            title: "Поп".into(),
            image_url: None,
            mix: crate::web_audio::CatalogMix::Common {
                options: vec![("additionals".into(), "pop".into())],
            },
        });
        let (sender, receiver) = mpsc::sync_channel(1);
        app.catalog_request = Some(CatalogRequest {
            owner: 42,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        sender.send(Ok(catalog)).unwrap();
        app.poll_home_catalog();
        assert!(app.catalog_request.is_none());
        assert_eq!(
            app.home_collections
                .iter()
                .map(|collection| collection.id.as_str())
                .collect::<Vec<_>>(),
            ["for-you"]
        );
        assert_eq!(app.home_collections[0].tracks.len(), 2);
        assert_eq!(app.home_catalog.genres.len(), 1);
    }

    #[test]
    fn home_play_button_starts_a_collection_without_opening_its_page() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.page = MusicPage::Home;
        app.home_sources.push(crate::web_audio::HomeCollection {
            id: "unloaded".into(),
            owner_id: 42,
            playlist_id: 5,
            title: "Unloaded playlist".into(),
            subtitle: String::new(),
            cover_url: None,
            access_key: None,
            tracks: Vec::new(),
        });
        app.home_collections.push(home_ui::Collection {
            id: "unloaded".into(),
            title: "Unloaded playlist".into(),
            subtitle: String::new(),
            cover_url: None,
            tracks: Vec::new(),
        });
        app.play_home_collection(&ctx, "unloaded".into());
        assert!(
            app.page == MusicPage::Home,
            "play must not open the playlist"
        );

        app.home_collections[0].tracks = page(2, &[7, 8]).items;
        app.play_home_collection(&ctx, "unloaded".into());
        assert!(app.page == MusicPage::Home);
        assert_eq!(app.queue_origin.as_deref(), Some("collection:unloaded"));
        assert_eq!(app.play_queue.as_ref().map(Vec::len), Some(2));
    }

    #[test]
    fn manual_playback_toggle_cancels_a_delayed_collection_start() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.demo = true;
        app.session = Some(Session {
            profile: Profile {
                id: 42,
                first_name: "Test".into(),
                last_name: "User".into(),
                avatar_url: None,
            },
            music: None,
            cache_warning: false,
        });
        app.home_collections.push(home_ui::Collection {
            id: "pending".into(),
            title: "Pending playlist".into(),
            subtitle: String::new(),
            cover_url: None,
            tracks: Vec::new(),
        });
        let (sender, receiver) = mpsc::sync_channel(1);
        app.home_request = Some(HomeRequest {
            owner: 42,
            collection: None,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        app.home_autoplay = Some("pending".into());
        app.advance_on_load = true;
        app.toggle_playback(&ctx);
        assert!(app.home_autoplay.is_none());
        assert!(!app.advance_on_load);
        assert!(
            sender
                .send(Ok(HomeReply::Tracks("pending".into(), page(1, &[7]).items)))
                .is_ok()
        );
        app.poll_home(&ctx);
        assert_eq!(app.home_collections[0].tracks.len(), 1);
        assert!(app.playing.is_none());
        assert!(app.playback_pending.is_none());
    }

    #[test]
    fn only_child_page_headers_have_a_back_arrow() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::Russian);
        app.demo = true;
        app.library.tracks = page(2, &[1, 2]).items;
        app.library.exhausted = true;
        app.recent = page(1, &[9]).items;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        for (route, title, child) in [
            (MusicPage::Home, "Главная", false),
            (MusicPage::Library, "Моя музыка", false),
            (MusicPage::Recent, "Недавнее", true),
        ] {
            app.navigate_music(&ctx, route);
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let heading = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == title && text.pos.x > 252.0 =>
                    {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(
                heading.left() > 300.0,
                child,
                "Unexpected Back affordance at {title}: {heading:?}"
            );
        }
    }

    #[test]
    fn mouse_side_buttons_restore_page_history_and_search_without_changing_volume() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.demo = true;
        app.library.tracks = page(2, &[1, 2]).items;
        app.library.exhausted = true;
        app.recent = page(1, &[9]).items;
        app.filter = "library query".into();
        app.open_home(&ctx);
        app.navigate_music(&ctx, MusicPage::Recent);
        app.filter = "recent query".into();
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let volume = player_volume_rail(&output, size).center();
        let initial_volume = app.player.snapshot().volume;
        let mut click_side = |app: &mut MusicApp, button| {
            for pressed in [true, false] {
                account_ui_frame(
                    &ctx,
                    app,
                    size,
                    &mut frame,
                    vec![
                        egui::Event::PointerMoved(volume),
                        egui::Event::PointerButton {
                            pos: volume,
                            button,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        click_side(&mut app, egui::PointerButton::Extra1);
        assert!(app.page == MusicPage::Home);
        click_side(&mut app, egui::PointerButton::Extra1);
        assert!(app.page == MusicPage::Library);
        assert_eq!(app.filter, "library query");
        click_side(&mut app, egui::PointerButton::Extra2);
        assert!(app.page == MusicPage::Home);
        click_side(&mut app, egui::PointerButton::Extra2);
        assert!(app.page == MusicPage::Recent);
        assert_eq!(app.filter, "recent query");
        assert_eq!(app.player.snapshot().volume, initial_volume);
        click_side(&mut app, egui::PointerButton::Extra1);
        app.navigate_music(&ctx, MusicPage::Library);
        assert!(app.forward_history.is_empty());
    }

    #[test]
    fn pausing_mix_cancels_delayed_advance_but_keeps_the_next_batch() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.demo = true;
        app.session = Some(Session {
            profile: Profile {
                id: 42,
                first_name: "Test".into(),
                last_name: "User".into(),
                avatar_url: None,
            },
            music: None,
            cache_warning: false,
        });
        app.mix_active = true;
        app.mix_has_more = true;
        app.mix_advance = true;
        app.play_queue = Some(page(2, &[1, 2]).items);
        app.playing = app.play_queue.as_ref().unwrap().first().cloned();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.mix_request = Some(MixRequest {
            owner: 42,
            start: false,
            seed: None,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        app.toggle_playback(&ctx);
        assert!(!app.mix_advance);
        assert!(
            sender
                .send(Ok(crate::web_audio::MixPage {
                    tracks: page(1, &[3]).items,
                    has_more: true
                }))
                .is_ok()
        );
        app.poll_mix(&ctx);
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 3);
        assert_eq!(app.playing.as_ref().unwrap().id, 1);
        assert!(app.playback_pending.is_none());
    }

    #[test]
    fn reset_cancels_home_requests_and_discards_late_account_data() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let canceled = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::sync_channel(1);
        app.home_request = Some(HomeRequest {
            owner: 42,
            collection: None,
            canceled: canceled.clone(),
            receiver,
        });
        app.home_autoplay = Some("old-playlist".into());
        app.recent = page(1, &[7]).items;
        app.play_queue = Some(page(1, &[7]).items);
        app.page = MusicPage::Collection("old-playlist".into());
        app.reset();
        assert!(canceled.load(Ordering::Acquire));
        assert!(sender.send(Ok(HomeReply::Catalog(Vec::new()))).is_err());
        assert!(app.recent.is_empty());
        assert!(app.play_queue.is_none());
        assert!(app.home_autoplay.is_none());
        assert!(app.page == MusicPage::Home);
    }

    fn player_volume_rail(output: &egui::FullOutput, size: egui::Vec2) -> egui::Rect {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| {
                crate::seek_bar::painted_capsule(shape)
                    .filter(|(rect, fill)| {
                        *fill == Color32::from_rgb(43, 49, 59)
                            && (rect.height() - 7.0).abs() < 0.5
                            && rect.width() > 40.0
                            && rect.width() < 150.0
                            && rect.left() > size.x * 0.7
                            && rect.top() > size.y - 110.0
                    })
                    .map(|(rect, _)| rect)
            })
            .expect("Player volume rail")
    }

    fn seek_track_in_player(output: &egui::FullOutput, screen_height: f32) -> egui::Rect {
        account_ui_shapes(output)
            .into_iter()
            .find_map(|shape| {
                crate::seek_bar::painted_capsule(shape)
                    .map(|(rect, _)| rect)
                    .filter(|rect| {
                        (rect.height() - 7.0).abs() < 0.5
                            && rect.width() > 32.0
                            && rect.bottom() > screen_height - 40.0
                    })
            })
            .expect("Playback position track")
    }

    fn shortcut_test_frame(
        ctx: &egui::Context,
        app: &mut MusicApp,
        frame: &mut u32,
        events: Vec<egui::Event>,
    ) {
        *frame += 1;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1040.0, 720.0),
                )),
                time: Some(f64::from(*frame) * 0.1),
                events,
                ..Default::default()
            },
            |ui| app.render(ui),
        );
        output.textures_delta.clear();
        app.volume_save_at.take();
    }

    #[test]
    fn player_shortcuts_seek_and_adjust_volume_once_and_leave_search_editing_alone() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.library.exhausted = true;
        let mut track = page(1, &[1]).items.remove(0);
        track.duration = 90;
        app.playing = Some(track);
        let (player, _commands) = Player::test_paused(90, 20.0);
        app.player = player;
        let key = |key, modifiers, repeat| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat,
            modifiers,
        };
        let mut frame = 0;
        shortcut_test_frame(&ctx, &mut app, &mut frame, Vec::new());
        let original = app.player.snapshot().volume;
        shortcut_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            vec![
                key(egui::Key::ArrowRight, egui::Modifiers::NONE, false),
                key(egui::Key::ArrowUp, egui::Modifiers::NONE, false),
            ],
        );
        assert_eq!(app.player.snapshot().position, 25.0);
        assert!((app.player.snapshot().volume - original - 0.05).abs() < 1e-6);
        shortcut_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            vec![
                key(egui::Key::ArrowLeft, egui::Modifiers::NONE, true),
                key(egui::Key::ArrowDown, egui::Modifiers::NONE, false),
            ],
        );
        assert_eq!(app.player.snapshot().position, 20.0);
        assert!((app.player.snapshot().volume - original).abs() < 1e-6);
        // Clicking the global field keeps arrows for caret/suggestion navigation.
        shortcut_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            vec![
                egui::Event::PointerMoved(egui::pos2(350.0, 25.0)),
                egui::Event::PointerButton {
                    pos: egui::pos2(350.0, 25.0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        shortcut_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            vec![egui::Event::PointerButton {
                pos: egui::pos2(350.0, 25.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(ctx.text_edit_focused());
        shortcut_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            vec![
                key(egui::Key::ArrowRight, egui::Modifiers::NONE, false),
                key(egui::Key::ArrowUp, egui::Modifiers::NONE, false),
            ],
        );
        assert_eq!(app.player.snapshot().position, 20.0);
        assert!((app.player.snapshot().volume - original).abs() < 1e-6);
        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        shortcut_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            [egui::Key::ArrowLeft, egui::Key::ArrowRight]
                .into_iter()
                .map(|key| egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .collect(),
        );
        app.library.tracks = page(3, &[1, 2, 3]).items;
        app.playing = Some(app.library.tracks[1].clone());
        app.prepare_view_queue();
        app.synchronize_order();
        let (player, _more_commands) = Player::test_paused(90, 20.0);
        app.player = player;
        shortcut_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            vec![key(egui::Key::ArrowLeft, egui::Modifiers::CTRL, false)],
        );
        assert_eq!(
            app.playing.as_ref().unwrap().id,
            1,
            "Ctrl+Left must select the previous track even after 3 seconds"
        );
        shortcut_test_frame(
            &ctx,
            &mut app,
            &mut frame,
            vec![key(egui::Key::ArrowRight, egui::Modifiers::CTRL, false)],
        );
        assert_eq!(app.playing.as_ref().unwrap().id, 2);
    }

    #[test]
    fn the_shuffle_row_scrolls_away_with_the_tracks() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.tracks = page(40, &(1..=40).collect::<Vec<_>>()).items;
        app.library.exhausted = true;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let label = |output: &egui::FullOutput| {
            account_ui_shapes(output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == "Shuffle" => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
        };
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..2 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let shown = label(&output).expect("Shuffle over the tracks");
        let _ = account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![
                egui::Event::PointerMoved(egui::pos2(600.0, 400.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -400.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        for _ in 0..8 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(
            label(&output).is_none_or(|moved| moved.top() < shown.top() - 100.0),
            "Shuffle stays pinned over the list: {:?} then {:?}",
            shown,
            label(&output)
        );
    }

    #[test]
    fn the_shuffle_row_over_my_music_plays_it_shuffled_and_is_thinner_than_a_track() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.library.tracks = page(4, &[1, 2, 3, 4]).items;
        app.library.exhausted = true;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..2 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let label = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == "Shuffle" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("a Shuffle row over the tracks");
        let first_title = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Text(text)
                    if text.galley.text() == app.library.tracks[0].title.as_str() =>
                {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap();
        assert!(
            label.bottom() < first_title.top(),
            "it stands over the tracks"
        );
        assert!(
            (label.left() - first_title.left()).abs() < 1.0,
            "its label lines up with the titles"
        );
        const { assert!(track_sort::SHUFFLE_ROW_HEIGHT < 54.0) };
        // Starting a track starts its link request, which the account
        // frames refuse: click in plain frames.
        let at = label.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![button(true)],
            vec![button(false)],
        ] {
            frame += 1;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(f64::from(frame) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| app.render(ui),
            );
        }
        assert!(app.play_order.shuffle());
        let playing = app.playing.as_ref().expect("a track starts").key();
        assert!(
            app.library
                .tracks
                .iter()
                .any(|track| track.key() == playing)
        );
    }

    #[test]
    fn shuffle_and_loop_buttons_change_modes_without_interrupting_the_current_track() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.library.tracks = page(4, &[1, 2, 3, 4]).items;
        app.library.exhausted = true;
        app.playing = Some(app.library.tracks[0].clone());
        app.prepare_view_queue();
        app.synchronize_order();
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let play = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::primary()
                        && rect.rect.width() == 38.0
                        && rect.rect.bottom() > size.y - 100.0 =>
                {
                    Some(rect.rect.center())
                }
                _ => None,
            })
            .unwrap();
        account_ui_click(
            &ctx,
            &mut app,
            size,
            &mut frame,
            play - egui::vec2(96.0, 0.0),
        );
        assert!(app.play_order.shuffle());
        assert_eq!(app.playing.as_ref().unwrap().id, 1);
        let next = app.adjacent_track(true).unwrap();
        assert_ne!(next, (1, 1));
        assert_eq!(app.adjacent_track(true), Some(next));
        for mode in [RepeatMode::All, RepeatMode::One, RepeatMode::Off] {
            account_ui_click(
                &ctx,
                &mut app,
                size,
                &mut frame,
                play + egui::vec2(96.0, 0.0),
            );
            assert_eq!(app.play_order.repeat(), mode);
        }
        assert_eq!(
            app.library
                .tracks
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        assert!(app.playback_pending.is_none());
        // Selecting within the same source must preserve the shuffled back-history.
        app.play_order.record_played(next);
        app.playing = app
            .library
            .tracks
            .iter()
            .find(|track| track.key() == next)
            .cloned();
        app.prepare_view_queue();
        assert_eq!(app.adjacent_track(false), Some((1, 1)));
        let old_keys = app.playback_keys();
        app.start_queue(&ctx, Vec::new());
        assert_eq!(app.playback_keys(), old_keys);
    }

    #[test]
    fn recent_restore_keeps_newest_history_even_after_a_finished_write_or_account_reset() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.recent = page(2, &[8, 7]).items;
        app.save_recent(&ctx);
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.recent_save_pending.is_some() {
            app.poll_recent_save(&ctx);
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(app.recent_save_current.is_none());
        assert_eq!(
            app.restored_recent(42, page(1, &[1]).items)
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [8, 7]
        );
        app.reset();
        assert!(app.recent.is_empty());
        assert_eq!(
            app.restored_recent(42, Vec::new())
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [8, 7]
        );
        assert!(app.restored_recent(43, Vec::new()).is_empty());
    }

    #[test]
    fn compact_player_enlarges_metadata_and_centers_side_controls_on_the_full_panel() {
        for size in [
            egui::vec2(800.0, 540.0),
            egui::vec2(1040.0, 720.0),
            egui::vec2(1600.0, 900.0),
        ] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.demo = false;
            let mut track = page(1, &[1]).items.remove(0);
            track.title = "Large title".into();
            track.artist = "First, Second".into();
            track.artists = vec![
                ArtistRef {
                    id: "first".into(),
                    name: "First".into(),
                },
                ArtistRef {
                    id: "second".into(),
                    name: "Second".into(),
                },
            ];
            app.playing = Some(track);
            let mut frame = 0;
            let mut last = None;
            for compact in [false, true] {
                app.compact_seek_bar = compact;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let shapes = account_ui_shapes(&output);
                let panel = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.fill == theme::surface()
                                && (rect.rect.width() - size.x).abs() < 0.5
                                && (rect.rect.bottom() - size.y).abs() < 0.5 =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .unwrap();
                let art_size = if compact { 64.0 } else { 40.0 };
                let art = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if (rect.rect.width() - art_size).abs() < 0.5
                                && (rect.rect.height() - art_size).abs() < 0.5
                                && rect.rect.left() < 30.0
                                && panel.contains_rect(rect.rect) =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Player artwork");
                let volume = player_volume_rail(&output, size).center();
                assert!((volume.y - art.center().y).abs() < 0.5);
                for (caption, expected_font) in [("Large title", 14.0), ("Second", 12.0)] {
                    let font = shapes
                        .iter()
                        .find_map(|shape| match shape {
                            egui::Shape::Text(text)
                                if text.galley.text() == caption
                                    && panel.contains_rect(text.visual_bounding_rect()) =>
                            {
                                Some(text.galley.job.sections[0].format.font_id.size)
                            }
                            _ => None,
                        })
                        .unwrap();
                    assert_eq!(font, expected_font);
                }
                let title = account_ui_text_rect(&output, "Large title").unwrap();
                let artist = account_ui_text_rect(&output, "Second").unwrap();
                let text_block = title.union(artist);
                assert!((text_block.center().y - art.center().y).abs() < 3.0);
                if compact {
                    assert!((art.center().y - panel.center().y).abs() < 0.5);
                    assert!(text_block.bottom() < seek_track_in_player(&output, size.y).top());
                }
                last = Some(output);
            }
            let output = last.unwrap();
            let second = account_ui_text_rect(&output, "Second").unwrap().center();
            account_ui_click(&ctx, &mut app, size, &mut frame, second);
            assert!(matches!(&app.page,MusicPage::Artist(artist) if artist.id=="second"));
            assert!(app.playing.is_some());
        }
    }

    #[test]
    fn compact_player_keeps_long_metadata_outside_the_timeline_while_resizing() {
        for duration in [263, u32::MAX] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.demo = false;
            app.compact_seek_bar = true;
            let mut track = page(1, &[1]).items.remove(0);
            track.duration = duration;
            track.title = "LONG_TITLE Very long title / Очень длинное название ".repeat(8);
            track.subtitle = Some("Slowed".into());
            track.artist = "LONG_ARTIST Очень длинный исполнитель ".repeat(8);
            track.artists = vec![ArtistRef {
                id: "long".into(),
                name: track.artist.clone(),
            }];
            app.playing = Some(track);
            let mut frame = 0;
            let mut widths = Vec::new();
            for size in [
                egui::vec2(640.0, 540.0),
                egui::vec2(800.0, 540.0),
                egui::vec2(1040.0, 720.0),
                egui::vec2(1600.0, 900.0),
                egui::vec2(800.0, 540.0),
            ] {
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let body = egui::Rect::from_min_size(
                    egui::pos2(16.0, size.y - 88.0),
                    egui::vec2(size.x - 32.0, 80.0),
                );
                let seek = player_seek_rect(body, true, app.time_slots.unwrap().width);
                let track = seek_track_in_player(&output, size.y);
                widths.push(track.width());
                assert!((seek.center().x - size.x * 0.5).abs() < 0.5);
                let elapsed = account_ui_text_rect(&output, "0:00").unwrap();
                let total =
                    account_ui_text_rect(&output, &time_label(f64::from(duration))).unwrap();
                assert!(elapsed.left() >= seek.left() - 1.0 && total.right() <= seek.right() + 1.0);
                for prefix in ["LONG_TITLE", "LONG_ARTIST"] {
                    let visible = output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text)
                                if text.galley.text().starts_with(prefix)
                                    && text.pos.y > body.top() =>
                            {
                                Some(text.visual_bounding_rect().intersect(shape.clip_rect))
                            }
                            _ => None,
                        })
                        .unwrap();
                    assert!(
                        visible.right() <= seek.left() - PLAYER_COLUMN_GAP + 1.0,
                        "Metadata overlaps time at {size:?}: {visible:?} vs {seek:?}"
                    );
                    assert!(!visible.intersects(elapsed) && !visible.intersects(total));
                }
                let volume_left = (body.right() - 160.0).max(seek.right() + PLAYER_COLUMN_GAP);
                assert!(total.right() < volume_left);
            }
            assert!(widths[0] < widths[1] && widths[1] < widths[2]);
            assert_eq!(
                widths[1], widths[4],
                "Returning to a window size must restore the same layout"
            );
        }
    }

    #[test]
    fn the_page_status_is_set_once_per_track_not_on_every_start() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let now = Instant::now();
        assert!(app.broadcast_due(Some((1, 7)), now));
        // A retry, a reload after an error, a replay: not again soon after.
        assert!(!app.broadcast_due(Some((1, 7)), now + Duration::from_secs(5)));
        assert!(!app.broadcast_due(Some((1, 7)), now + Duration::from_secs(600)));
        // Another track, or clearing the status, goes at once.
        assert!(app.broadcast_due(Some((1, 8)), now + Duration::from_secs(601)));
        assert!(app.broadcast_due(None, now + Duration::from_secs(602)));
        assert!(app.broadcast_due(Some((1, 8)), now + Duration::from_secs(603)));
        // The same track long after is set again.
        assert!(app.broadcast_due(
            Some((1, 8)),
            now + BROADCAST_REPEAT + Duration::from_secs(700)
        ));
        // Rapid track skips collapse into a single debounced update.
        app.broadcast = true;
        app.schedule_broadcast(&ctx, Some((1, 10)));
        app.schedule_broadcast(&ctx, Some((1, 11)));
        app.schedule_broadcast(&ctx, Some((1, 12)));
        assert_eq!(
            app.broadcast_pending.map(|(key, _)| key),
            Some(Some((1, 12)))
        );
        // Before the debounce expires, it stays queued; once due, it fires once.
        app.poll_broadcast(&ctx);
        assert!(app.broadcast_pending.is_some());
        app.broadcast_pending = Some((Some((1, 12)), Instant::now() - Duration::from_millis(1)));
        app.poll_broadcast(&ctx);
        assert!(app.broadcast_pending.is_none());
        assert_eq!(app.broadcast_sent.map(|(key, _)| key), Some(Some((1, 12))));
    }

    #[test]
    fn the_seek_bar_glows_only_while_waiting_on_vk_and_not_at_once() {
        // Buffering from VK waits on the network; from the cache it doesn't.
        assert!(waits_on_network(
            true,
            false,
            &PlaybackState::Loading,
            false
        ));
        assert!(!waits_on_network(
            true,
            false,
            &PlaybackState::Loading,
            true
        ));
        assert!(waits_on_network(true, true, &PlaybackState::Stopped, true));
        assert!(!waits_on_network(
            true,
            false,
            &PlaybackState::Playing,
            false
        ));
        assert!(!waits_on_network(
            false,
            true,
            &PlaybackState::Loading,
            false
        ));

        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        let mut track = page(1, &[1]).items.remove(0);
        track.duration = 263;
        app.playing = Some(track);
        // A link being found, with no answer yet.
        let (_sender, receiver) = mpsc::sync_channel(1);
        app.playback_pending = Some(receiver);
        let size = egui::vec2(1040.0, 720.0);
        // The glow: a capsule over the bar whose colour changes along it.
        let glows = |output: &egui::FullOutput| {
            let seek = seek_track_in_player(output, size.y);
            account_ui_shapes(output).into_iter().any(|shape| {
                let egui::Shape::Mesh(mesh) = &shape else {
                    return false;
                };
                let mut fills = mesh
                    .vertices
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| matches!(index % 4, 1 | 2))
                    .map(|(_, vertex)| vertex.color);
                let first = fills.next();
                crate::seek_bar::painted_capsule(shape).is_some_and(|(rect, _)| {
                    (rect.center() - seek.center()).length() < 0.5
                        && fills.any(|fill| Some(fill) != first)
                })
            })
        };
        let mut frame = 0;
        // 0.1 s in: a quick start (a cached track) would be playing by now.
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let output2 = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(!glows(&output) && !glows(&output2));
        let mut output = output2;
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(glows(&output), "still waiting: the glow shows");
    }

    #[test]
    fn compact_seek_bar_is_centered_and_changes_only_the_timeline_width() {
        for size in [
            egui::vec2(800.0, 540.0),
            egui::vec2(1040.0, 720.0),
            egui::vec2(1600.0, 900.0),
        ] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.demo = false;
            let mut track = page(1, &[1]).items.remove(0);
            track.duration = 263;
            app.playing = Some(track);
            let mut frame = 0;
            let mut wide = None;
            let mut transport_center = None;
            for compact in [false, true] {
                app.compact_seek_bar = compact;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let seek = seek_track_in_player(&output, size.y);
                assert!((seek.center().x - size.x * 0.5).abs() < 1.0);
                let play = account_ui_shapes(&output)
                    .into_iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.fill == theme::primary()
                                && (rect.rect.width() - 38.0).abs() < 0.5
                                && rect.rect.bottom() > size.y - 100.0 =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .unwrap();
                if let Some(center) = transport_center {
                    assert_eq!(play.center(), center);
                } else {
                    transport_center = Some(play.center());
                }
                if compact {
                    assert!(seek.width() <= 520.0 && seek.width() < wide.unwrap() * 0.7);
                } else {
                    wide = Some(seek.width());
                }
                assert!(account_ui_text_rect(&output, "4:23").is_some());
            }
        }
    }

    #[test]
    fn signs_stay_on_pause_while_the_next_track_is_on_its_way() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        assert!(!app.shows_pause());
        // Switching tracks: stopped while the next link is found.
        let (_sender, receiver) = std::sync::mpsc::channel();
        app.playback_pending = Some(receiver);
        assert!(app.shows_pause());
        app.playback_pending = None;
        // An advance waiting for the next tracks to load.
        app.advance_on_load = true;
        assert!(app.shows_pause());
        app.advance_on_load = false;
        app.mix_advance = true;
        assert!(app.shows_pause());
        app.mix_advance = false;
        assert!(!app.shows_pause());
    }

    #[test]
    fn the_settings_pill_moves_up_to_a_section_above_as_well_as_down() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.settings_open = true;
        app.settings_section = SettingsSection::Cache;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let in_sidebar = |output: &egui::FullOutput, label: &str| {
            account_ui_shapes(output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == label && text.pos.x < 260.0 =>
                    {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap()
        };
        let pill = |output: &egui::FullOutput| {
            account_ui_shapes(output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::active()
                            && (rect.rect.height() - 36.0).abs() < 0.5
                            && rect.rect.left() < 260.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let cache = pill(&output);
        let general = in_sidebar(&output, "General");
        assert!(cache.contains(in_sidebar(&output, "Cache").center()));
        account_ui_click(&ctx, &mut app, size, &mut frame, general.center());
        assert!(app.settings_section == SettingsSection::General);
        // The frame the new section is drawn in keeps the pill where it was.
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert_eq!(pill(&output), cache);
        // Then it is on its way up, neither still nor already there.
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let moving = pill(&output);
        assert!(
            moving.top() < cache.top() - 1.0,
            "{moving:?} from {cache:?}"
        );
        assert!(
            !moving.contains(general.center()),
            "{moving:?} jumped to {general:?}"
        );
        for _ in 0..4 {
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(pill(&output).contains(general.center()));
    }

    #[test]
    fn the_settings_scrollbar_keeps_the_same_gap_above_and_below() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.settings_open = true;
        app.settings_section = SettingsSection::Interface;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let rects: Vec<egui::Rect> = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect.rect),
                _ => None,
            })
            .collect();
        // The page under the header, the search field, and the scrollbar's
        // track at the right of the list.
        let page = rects
            .iter()
            .find(|rect| rect.width() > 600.0 && rect.height() > 400.0)
            .unwrap();
        let field = rects
            .iter()
            .find(|rect| {
                (rect.height() - 38.0).abs() < 0.5
                    && rect.width() > 300.0
                    && rect.top() > page.top()
            })
            .unwrap();
        let bar = rects
            .iter()
            .filter(|rect| {
                rect.width() <= 10.0 && rect.height() > 100.0 && rect.left() > field.left()
            })
            .max_by(|a, b| a.height().total_cmp(&b.height()))
            .expect("a scrollbar: the section is longer than the window");
        let above = bar.top() - field.bottom();
        let below = page.bottom() - bar.bottom();
        assert!((above - below).abs() < 0.5, "{above} above, {below} below");
        assert!((above - SETTINGS_EDGE).abs() < 0.5, "{above}");
    }

    #[test]
    fn about_settings_contains_brand_and_package_version_in_both_languages() {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            app.settings_open = true;
            app.settings_section = SettingsSection::General;
            let size = egui::vec2(1040.0, 720.0);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let version = format!(
                "{} {}",
                language.text("Версия", "Version"),
                env!("CARGO_PKG_VERSION")
            );
            assert!(account_ui_text_rect(&output, &version).is_none());
            let tab = account_ui_text_rect(&output, language.text("О приложении", "About"))
                .unwrap()
                .center();
            account_ui_click(&ctx, &mut app, size, &mut frame, tab);
            assert!(app.settings_section == SettingsSection::About);
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let version_rect = account_ui_text_rect(&output, &version).unwrap();
            assert!(
                version_rect.left() > 240.0,
                "Version belongs in the settings content"
            );
            assert!(account_ui_shapes(&output).iter().any(|shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == "VK" && text.pos.x > 240.0)));
            assert!(account_ui_shapes(&output).iter().any(|shape| matches!(shape, egui::Shape::Text(text) if text.galley.text() == "FAST" && text.pos.x > 240.0)));
            assert!(account_ui_text_rect(&output, "GPL-3.0-only").is_some());
            let icon = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.brush.is_some()
                            && (rect.rect.width() - 56.0).abs() < 0.5
                            && (rect.rect.height() - 56.0).abs() < 0.5
                            && rect.rect.left() > 240.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("About should display the embedded application icon");
            let brand_center = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == "VK" && text.pos.x > 240.0 => {
                        Some(text.pos.y + text.galley.size().y * 0.5)
                    }
                    _ => None,
                })
                .unwrap();
            assert!((icon.center().y - brand_center).abs() < 1.0);
        }
    }

    #[test]
    fn interface_settings_switch_applies_both_layouts_without_touching_user_preferences() {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            app.settings_open = true;
            app.settings_section = SettingsSection::General;
            let size = egui::vec2(1040.0, 720.0);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let label = language.text("Короткая полоска по центру", "Centered compact seek bar");
            assert!(account_ui_text_rect(&output, label).is_none());
            app.settings_section = SettingsSection::Playback;
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            assert!(account_ui_text_rect(&output, label).is_none());
            assert!(
                account_ui_text_rect(
                    &output,
                    language.text(
                        "Включать микс, когда очередь закончится",
                        "Start a mix when the queue ends"
                    )
                )
                .is_some()
            );
            assert!(account_ui_text_rect(&output, language.text("Громкость", "Volume")).is_none());
            let interface = account_ui_text_rect(&output, language.text("Интерфейс", "Interface"))
                .unwrap()
                .center();
            account_ui_click(&ctx, &mut app, size, &mut frame, interface);
            assert!(app.settings_section == SettingsSection::Interface);
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            let wide = seek_track_in_player(&output, size.y);
            let switch = account_ui_text_rect(&output, label).unwrap().center();
            account_ui_click(&ctx, &mut app, size, &mut frame, switch);
            assert!(app.compact_seek_bar);
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            assert!(seek_track_in_player(&output, size.y).width() < wide.width() * 0.7);
            account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut frame,
                vec![egui::Event::Key {
                    key: egui::Key::Space,
                    physical_key: Some(egui::Key::Space),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert!(
                app.compact_seek_bar,
                "Space pauses instead of clicking the focused switch"
            );
            account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut frame,
                vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: Some(egui::Key::Enter),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            assert!(
                !app.compact_seek_bar,
                "Enter still activates the focused switch"
            );
            assert!(!app.seek_layout_save_failed);
        }
    }

    #[test]
    fn player_transport_stays_centered_with_solid_glyphs_and_separate_metadata_and_volume() {
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            for language in [Language::Russian, Language::English] {
                let ctx = egui::Context::default();
                let mut app = account_ui_app(&ctx, language);
                app.session = Some(Session {
                    profile: Profile {
                        id: 42,
                        first_name: "Test".into(),
                        last_name: "User".into(),
                        avatar_url: None,
                    },
                    cache_warning: false,
                    music: None,
                });
                let track = Track {
                    explicit: false,
                    added: None,
                    unavailable: None,
                    id: 2,
                    owner_id: 42,
                    title: "TITLE Очень длинное название / A deliberately long track title "
                        .repeat(4),
                    artist: "ARTIST Очень длинный исполнитель / A deliberately long artist name "
                        .repeat(4),
                    duration: 240,
                    url: None,
                    cover_url: None,
                    subtitle: None,
                    artists: Vec::new(),
                    album: None,
                    library_liked: None,
                    release_key: None,
                    library_source_key: None,
                };
                app.library.tracks = [1, 2, 3]
                    .into_iter()
                    .map(|id| Track {
                        unavailable: None,
                        id,
                        ..track.clone()
                    })
                    .collect();
                app.library.total = Some(3);
                app.library.offset = 3;
                app.library.exhausted = true;
                app.selected = Some(track.key());
                app.playing = Some(track);
                let mut frame = 0;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let shapes = account_ui_shapes(&output);
                let panel = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.fill == theme::surface()
                                && (rect.rect.width() - size.x).abs() <= 1.0
                                && (rect.rect.bottom() - size.y).abs() <= 1.0 =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Missing full-width player panel");
                assert!(
                    panel.height() <= 100.0,
                    "Player scopes inflated the footer: {panel:?}"
                );
                let play = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.fill == theme::primary()
                                && (rect.rect.width() - 38.0).abs() <= 0.5
                                && (rect.rect.height() - 38.0).abs() <= 0.5
                                && panel.contains_rect(rect.rect) =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Missing 38 px primary play/pause button");
                assert!(
                    (play.center().x - panel.center().x).abs() <= 1.0,
                    "Transport moved off-center at {size:?}: {play:?} in {panel:?}"
                );
                let seek_track = shapes
                    .iter()
                    .find_map(|shape| {
                        crate::seek_bar::painted_capsule(shape)
                            .map(|(rect, _)| rect)
                            .filter(|rect| {
                                (rect.height() - 7.0).abs() <= 0.5
                                    && rect.width() > size.x * 0.5
                                    && panel.contains_rect(*rect)
                            })
                    })
                    .expect("Missing playback position track");
                let expected_y = (panel.top() + seek_track.center().y) * 0.5;
                assert!(
                    (play.center().y - expected_y).abs() <= 1.0,
                    "Transport is not halfway between panel and seek bar: {play:?}, {seek_track:?}, {panel:?}"
                );
                let mut triangles: Vec<_> = shapes
                    .iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Path(path)
                            if path.closed
                                && path.points.len() >= 6
                                && path.fill != Color32::TRANSPARENT
                                && path.stroke.width == 0.0 =>
                        {
                            let bounds = egui::Rect::from_points(&path.points);
                            ((bounds.center().y - play.center().y).abs() <= 1.0
                                && (bounds.center().x - play.center().x).abs() < 80.0)
                                .then_some(bounds)
                        }
                        _ => None,
                    })
                    .collect();
                triangles.sort_by(|left, right| left.center().x.total_cmp(&right.center().x));
                assert_eq!(
                    triangles.len(),
                    3,
                    "Previous/play/next must have filled rounded glyphs"
                );
                assert!(play.contains_rect(triangles[1]));
                assert!(triangles[0].right() < play.left());
                assert!(triangles[2].left() > play.right());
                for triangle in [triangles[0], triangles[2]] {
                    assert!(
                        shapes.iter().any(|shape| match shape {
                            egui::Shape::Rect(rect) =>
                                rect.fill != Color32::TRANSPARENT
                                    && (1.0..=3.0).contains(&rect.rect.width())
                                    && (8.0..=15.0).contains(&rect.rect.height())
                                    && (rect.rect.center().y - play.center().y).abs() <= 1.0
                                    && rect.rect.center().distance(triangle.center()) < 16.0,
                            _ => false,
                        }),
                        "Previous/next is missing its solid vertical bar"
                    );
                }
                let idle_backgrounds = shapes
                    .iter()
                    .filter(|shape| match shape {
                        egui::Shape::Rect(rect) => {
                            (rect.rect.width() - 38.0).abs() <= 0.5
                                && (rect.rect.height() - 38.0).abs() <= 0.5
                                && (rect.rect.center().y - play.center().y).abs() <= 1.0
                                && (rect.rect.center().x - play.center().x).abs() < 80.0
                        }
                        _ => false,
                    })
                    .count();
                assert_eq!(
                    idle_backgrounds, 1,
                    "Idle previous/next acquired circular backgrounds"
                );
                for prefix in ["TITLE ", "ARTIST "] {
                    let text = shapes
                        .iter()
                        .find_map(|shape| match shape {
                            egui::Shape::Text(text)
                                if text.galley.text().starts_with(prefix)
                                    && panel.contains(text.pos) =>
                            {
                                Some(text.visual_bounding_rect())
                            }
                            _ => None,
                        })
                        .expect("Missing player metadata");
                    assert!(
                        text.right() < triangles[0].left() - 5.0,
                        "Long metadata overlaps transport: {text:?} and {:?}",
                        triangles[0]
                    );
                    assert!(panel.contains_rect(text));
                }
                let volume = player_volume_rail(&output, size);
                assert!(volume.left() >= panel.right() - 160.0);
                assert!(volume.right() <= panel.right() - 8.0);
                assert!(volume.left() > triangles[2].right() + 16.0);
                assert!(panel.contains_rect(volume));
            }
        }
    }

    #[test]
    fn profile_refresh_replaces_numeric_fallback_and_keeps_known_metadata_on_partial_responses() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let placeholder = Profile {
            id: 42,
            first_name: "VK".into(),
            last_name: "42".into(),
            avatar_url: Some("https://images.example.test/cached.jpg".into()),
        };
        app.session = Some(Session {
            profile: placeholder.clone(),
            music: None,
            cache_warning: false,
        });
        let fresh = Profile {
            id: 42,
            first_name: "Анна".into(),
            last_name: "Test".into(),
            avatar_url: None,
        };
        for profile in [
            fresh.clone(),
            Profile {
                avatar_url: None,
                ..placeholder.clone()
            },
            Profile { id: 99, ..fresh },
        ] {
            let foreign = profile.id != 42;
            let (sender, receiver) = mpsc::sync_channel(1);
            app.pending = Some(receiver);
            sender
                .send(Ok(Reply::Audio(
                    page(0, &[]),
                    true,
                    Some(RefreshedProfile {
                        profile,
                        cache_warning: false,
                    }),
                )))
                .ok()
                .unwrap();
            app.poll(&ctx);
            let session = app.session.as_ref().unwrap();
            assert_eq!(session.profile.display_name(), "Анна Test");
            assert_eq!(session.profile.avatar_url, placeholder.avatar_url);
            if foreign {
                assert!(matches!(
                    app.audio_error,
                    Some(UiError::Music(WebAudioError::WrongAccount))
                ));
            }
        }
    }

    #[test]
    fn avatar_refresh_uses_only_the_first_viewer_check_of_the_run() {
        for first in [
            None,
            Some("https://images.example.test/first.jpg".to_owned()),
        ] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            for avatar in [
                first.clone(),
                Some("https://images.example.test/changed.jpg".to_owned()),
            ] {
                let (sender, receiver) = mpsc::sync_channel(1);
                app.pending = Some(receiver);
                assert!(
                    sender
                        .send(Ok(Reply::Audio(
                            page(0, &[]),
                            true,
                            Some(RefreshedProfile {
                                profile: Profile {
                                    id: 42,
                                    first_name: "Test".into(),
                                    last_name: "User".into(),
                                    avatar_url: avatar,
                                },
                                cache_warning: false,
                            })
                        )))
                        .is_ok()
                );
                app.poll(&ctx);
                assert!(app.avatar_refresh_ready);
                assert_eq!(app.avatar_refresh_url, first);
            }
        }
    }

    #[test]
    fn account_popup_opens_at_avatar_and_closes_without_starting_auth() {
        let id = egui::Id::new("account-popup");
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            for language in [Language::Russian, Language::English] {
                let ctx = egui::Context::default();
                let mut app = account_ui_app(&ctx, language);
                let mut frame = 0;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                assert!(!egui::Popup::is_id_open(&ctx, id));
                let shapes = account_ui_shapes(&output);
                let avatar = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Circle(circle)
                            if circle.radius >= 18.0 && circle.center.y < 90.0 =>
                        {
                            Some(egui::Rect::from_center_size(
                                circle.center,
                                egui::vec2(38.0, 38.0),
                            ))
                        }
                        _ => None,
                    })
                    .expect("Missing account avatar in header");
                let settings = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.rect.center().y < 90.0
                                && rect.rect.size() == egui::vec2(38.0, 38.0) =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Missing settings button in header");
                assert!(avatar.left() > settings.right());
                assert!((avatar.center().y - settings.center().y).abs() <= 1.0);

                account_ui_click(&ctx, &mut app, size, &mut frame, avatar.center());
                assert!(egui::Popup::is_id_open(&ctx, id));
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let popup = ctx.memory(|memory| memory.area_rect(id)).unwrap();
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                assert!(
                    screen.contains_rect(popup),
                    "Popup clipped at {size:?}: {popup:?}"
                );
                assert!((popup.right() - avatar.right()).abs() <= 2.0);
                assert!(popup.top() >= avatar.bottom());
                assert!(
                    account_ui_text_rect(
                        &output,
                        language.text("Подключение к VK", "Connect to VK")
                    )
                    .is_some()
                );

                account_ui_click(&ctx, &mut app, size, &mut frame, egui::pos2(4.0, 100.0));
                assert!(!egui::Popup::is_id_open(&ctx, id));
                account_ui_click(&ctx, &mut app, size, &mut frame, avatar.center());
                assert!(egui::Popup::is_id_open(&ctx, id));
                account_ui_frame(
                    &ctx,
                    &mut app,
                    size,
                    &mut frame,
                    vec![egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: Some(egui::Key::Escape),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
                assert!(!egui::Popup::is_id_open(&ctx, id));
            }
        }
    }

    #[test]
    fn signed_out_library_centers_login_actions_and_hides_legacy_connection_ui() {
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            for language in [Language::Russian, Language::English] {
                let ctx = egui::Context::default();
                let mut app = account_ui_app(&ctx, language);
                let mut frame = 0;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let hero = account_ui_text_rect(
                    &output,
                    language.text("Музыка рядом", "Your music, closer"),
                )
                .unwrap();
                let qr = account_ui_button_rect(
                    &output,
                    language.text("Войти по QR-коду", "Sign in with QR code"),
                );
                assert!(qr.top() > hero.bottom());
                assert!((qr.center().x - hero.center().x).abs() <= 2.0);
                let player = account_ui_shapes(&output)
                    .into_iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if (rect.rect.bottom() - size.y).abs() <= 1.0
                                && (rect.rect.width() - size.x).abs() <= 1.0
                                && rect.fill == theme::surface() =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Missing player panel");
                assert!(
                    qr.bottom() <= player.top(),
                    "Login actions overlap player at {size:?}: QR {qr:?}, player {player:?}"
                );
                let texts: Vec<_> = account_ui_shapes(&output)
                    .into_iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                for removed in [
                    "Войти через VK",
                    "Sign in with VK",
                    "Вход по токену",
                    "Token sign-in",
                    "Посмотреть демо",
                    "Explore demo",
                    "О подключении",
                    "About connecting",
                    "Подключение к VK",
                    "Connect to VK",
                ] {
                    assert!(
                        !texts.contains(&removed),
                        "Legacy connection UI is visible: {removed}"
                    );
                }

                let (_sender, receiver) = mpsc::sync_channel(1);
                app.pending = Some(receiver);
                app.restoring = true;
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                assert!(
                    account_ui_text_rect(
                        &output,
                        language.text(
                            "Восстанавливаем сохранённый вход…",
                            "Restoring your saved sign-in…"
                        ),
                    )
                    .is_some()
                );

                app.restoring = false;
                app.session = Some(Session {
                    profile: Profile {
                        id: 42,
                        first_name: "Synthetic".into(),
                        last_name: "Listener".into(),
                        avatar_url: None,
                    },
                    cache_warning: false,
                    music: None,
                });
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                assert!(
                    account_ui_text_rect(
                        &output,
                        language.text("Загружаем аудиозаписи…", "Loading tracks…"),
                    )
                    .is_some()
                );
                for label in [
                    language.text("Войти через VK", "Sign in with VK"),
                    language.text("Войти по QR-коду", "Sign in with QR code"),
                    language.text("Отменить", "Cancel"),
                ] {
                    assert!(account_ui_text_rect(&output, label).is_none());
                }
            }
        }
    }

    struct CacheScheduleDirectory(std::path::PathBuf);

    impl CacheScheduleDirectory {
        fn new() -> Self {
            let mut bytes = [0_u8; 12];
            getrandom::fill(&mut bytes).unwrap();
            let suffix: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            let path = std::env::temp_dir().join(format!("vk-fast-cache-schedule-{suffix}"));
            std::fs::create_dir(&path).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            Self(path)
        }
    }

    impl Drop for CacheScheduleDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn cache_schedule_app() -> (CacheScheduleDirectory, egui::Context, MusicApp, AudioCache) {
        let directory = CacheScheduleDirectory::new();
        let cache = AudioCache::test_at(directory.0.join("audio"), 4096).unwrap();
        let ctx = egui::Context::default();
        let mut app = MusicApp::new(&ctx, false, Language::Russian);
        app.audio_cache = Some(cache.clone());
        app.cache_limit_mb = preferences::DEFAULT_CACHE_MB;
        (directory, ctx, app, cache)
    }

    fn cache_schedule_key(track_id: i64) -> CacheKey {
        CacheKey {
            account_id: 42,
            owner_id: 42,
            track_id,
            duration: 60,
        }
    }

    fn finish_cache_schedule_job(app: &mut MusicApp, ctx: &egui::Context) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.cache_pending.is_some() {
            app.poll_cache(ctx);
            assert!(Instant::now() < deadline, "Cache job did not complete");
            if app.cache_pending.is_some() {
                thread::sleep(Duration::from_millis(2));
            }
        }
        assert!(app.cache_save_at.is_none());
        assert!(app.volume_save_at.is_none());
    }

    #[test]
    fn cache_settings_snapshot_is_requested_once_per_open_and_refreshed_on_reopen() {
        let (_directory, ctx, mut app, cache) = cache_schedule_app();
        cache
            .write_range(&cache_schedule_key(1), 0, &[0; 64])
            .unwrap();
        let initial = cache.stats();
        assert!(initial.used_bytes > 0);
        app.open_settings(&ctx);
        assert!(app.settings_open);
        assert!(app.cache_pending.is_some());
        assert_eq!(app.cache_jobs, 1);
        app.open_settings(&ctx);
        assert_eq!(app.cache_jobs, 1);
        finish_cache_schedule_job(&mut app, &ctx);
        assert_eq!(
            app.cache_stats.as_ref().unwrap().used_bytes,
            initial.used_bytes
        );

        cache
            .write_range(&cache_schedule_key(2), 0, &[0; 64])
            .unwrap();
        let updated = cache.stats();
        assert!(updated.used_bytes > initial.used_bytes);
        for (frame, section) in [
            SettingsSection::Cache,
            SettingsSection::General,
            SettingsSection::Playback,
        ]
        .into_iter()
        .enumerate()
        {
            app.settings_section = section;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(frame as f64 + 10.0),
                    ..Default::default()
                },
                |ui| app.settings_content(ui),
            );
            output.textures_delta.clear();
            // Empty input must never arm a real preference write, even if a
            // future UI regression causes this test to fail during teardown.
            let cache_save = app.cache_save_at.take();
            let volume_save = app.volume_save_at.take();
            assert!(cache_save.is_none());
            assert!(volume_save.is_none());
            app.open_settings(&ctx);
            app.poll_cache(&ctx);
            assert!(app.cache_pending.is_none());
        }
        // The old implementation polled cache size every second while the
        // settings window was open. Cross that interval without changing state.
        thread::sleep(Duration::from_millis(1100));
        for _ in 0..3 {
            app.poll_cache(&ctx);
        }
        assert!(app.cache_pending.is_none());
        assert_eq!(app.cache_jobs, 1);
        assert_eq!(
            app.cache_stats.as_ref().unwrap().used_bytes,
            initial.used_bytes
        );

        app.settings_open = false;
        app.open_settings(&ctx);
        assert!(app.cache_pending.is_some());
        assert_eq!(app.cache_jobs, 2);
        finish_cache_schedule_job(&mut app, &ctx);
        let snapshot = app.cache_stats.as_ref().unwrap();
        assert_eq!(snapshot.used_bytes, updated.used_bytes);
        assert_eq!(snapshot.limit_bytes, updated.limit_bytes);
        drop(app);
    }

    #[test]
    fn cache_settings_open_reuses_pending_apply_or_clear_result() {
        for (action, expected_limit, clears) in [
            (CacheAction::Apply(2048), 2048, false),
            (CacheAction::Clear, 4096, true),
        ] {
            let (_directory, ctx, mut app, cache) = cache_schedule_app();
            cache
                .write_range(&cache_schedule_key(1), 0, &[0; 64])
                .unwrap();
            app.cache_error = true;
            app.start_cache_job(&ctx, action);
            assert_eq!(app.cache_jobs, 1);
            app.open_settings(&ctx);
            assert!(app.settings_open);
            assert_eq!(app.cache_jobs, 1, "the pending job's result is reused");
            finish_cache_schedule_job(&mut app, &ctx);
            assert!(!app.cache_error);
            let snapshot = app.cache_stats.as_ref().unwrap();
            assert_eq!(snapshot.limit_bytes, expected_limit);
            if clears {
                assert_eq!(snapshot.used_bytes, 0);
            } else {
                assert!(snapshot.used_bytes > 0);
            }
            app.poll_cache(&ctx);
            app.open_settings(&ctx);
            assert!(app.cache_pending.is_none());
            assert_eq!(app.cache_jobs, 1);
            drop(app);
        }
    }

    #[test]
    fn cache_settings_failed_or_disconnected_job_waits_for_explicit_reopen() {
        for disconnected in [false, true] {
            let (_directory, ctx, mut app, _cache) = cache_schedule_app();
            let (sender, receiver) = mpsc::sync_channel(1);
            app.cache_pending = Some(receiver);
            app.open_settings(&ctx);
            assert_eq!(app.cache_jobs, 0);
            if !disconnected {
                sender.send(Err(())).unwrap();
            }
            drop(sender);
            app.poll_cache(&ctx);
            assert!(app.cache_error);
            assert!(app.cache_pending.is_none());
            for section in [SettingsSection::Cache, SettingsSection::General] {
                app.settings_section = section;
                app.open_settings(&ctx);
                app.poll_cache(&ctx);
                assert!(app.cache_pending.is_none());
            }
            assert_eq!(app.cache_jobs, 0);
            app.settings_open = false;
            app.open_settings(&ctx);
            assert!(app.cache_pending.is_some());
            finish_cache_schedule_job(&mut app, &ctx);
            assert!(!app.cache_error);
            assert_eq!(app.cache_stats.as_ref().unwrap().used_bytes, 0);
            drop(app);
        }
    }

    pub(crate) fn resume_test_app(ctx: &egui::Context) -> MusicApp {
        let mut app = account_ui_app(ctx, Language::English);
        app.session = Some(Session {
            profile: Profile {
                id: 42,
                first_name: "Test".into(),
                last_name: "User".into(),
                avatar_url: None,
            },
            music: None,
            cache_warning: false,
        });
        app.library.exhausted = true;
        app
    }

    fn resume_test_saved(position: f64) -> playback_resume::Snapshot {
        let mut track = page(1, &[7]).items.remove(0);
        track.title = "Saved current track".into();
        track.artist = "Saved artist".into();
        track.duration = 200;
        track.url = Some("https://audio.example.test/stale?access_token=synthetic".into());
        track.album = Some(AlbumRef {
            id: 8,
            owner_id: -7,
            title: "Saved album".into(),
            access_key: Some("synthetic-stale-album-key".into()),
            cover_url: None,
        });
        track.library_liked = Some(false);
        track.release_key = Some((-7, 8));
        playback_resume::Snapshot {
            track,
            position,
            queue: None,
        }
    }

    #[test]
    fn playback_resume_is_applied_only_after_accepting_the_saved_account_reply() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let session = resume_test_app(&ctx).session.take().unwrap();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.pending = Some(receiver);
        assert!(app.playing.is_none());
        assert!(
            sender
                .send(Ok(Reply::Connected(
                    Box::new(session),
                    Some(UiError::Music(WebAudioError::Network)),
                    false,
                    Vec::new(),
                    Vec::new(),
                    Some(Box::new(resume_test_saved(42.75))),
                )))
                .is_ok()
        );
        app.poll(&ctx);
        assert_eq!(app.session.as_ref().unwrap().profile.id, 42);
        assert_eq!(app.playback_snapshot().state, PlaybackState::Paused);
        assert_eq!(app.playback_snapshot().position, 42.75);
        assert!(matches!(
            app.audio_error,
            Some(UiError::Music(WebAudioError::Network))
        ));
        assert!(app.workers.is_empty() && app.playback_pending.is_none());
    }

    #[test]
    fn the_queue_an_artist_page_started_comes_back_after_a_restart() {
        let ctx = egui::Context::default();
        let mut app = resume_test_app(&ctx);
        let mut source = page(3, &[6, 7, 8]).items;
        for track in &mut source {
            track.title = format!("Artist song {}", track.id);
        }
        let mut added = page(1, &[90]).items.remove(0);
        added.owner_id = -5;
        app.play_queue = Some(source.clone());
        app.queue_origin = Some("artist:canonical".into());
        app.playing = Some(source[1].clone());
        app.selected = Some(source[1].key());
        app.synchronize_order();
        app.play_order.enqueue(added.key());
        app.queued_tracks.insert(added.key(), added.clone());
        let (owner, saved) = app.playback_resume_snapshot().unwrap();
        let queue = saved.queue.as_ref().unwrap();
        assert_eq!(queue.origin, "artist:canonical");
        assert_eq!(queue.tracks.len(), 3);
        assert_eq!(queue.added[0].key(), added.key());
        // A fresh start of the app with that snapshot.
        let mut restarted = resume_test_app(&ctx);
        restarted.restore_playback_resume(owner, Some(saved));
        assert_eq!(restarted.queue_origin.as_deref(), Some("artist:canonical"));
        let keys: Vec<_> = restarted
            .play_queue
            .as_ref()
            .unwrap()
            .iter()
            .map(Track::key)
            .collect();
        assert_eq!(keys, source.iter().map(Track::key).collect::<Vec<_>>());
        assert_eq!(restarted.playing.as_ref().unwrap().key(), source[1].key());
        let upcoming: Vec<_> = restarted
            .play_order
            .upcoming(Some(source[1].key()), false)
            .into_iter()
            .map(|entry| entry.key)
            .collect();
        assert_eq!(upcoming, [added.key(), source[2].key()]);
        assert_eq!(restarted.player.snapshot().state, PlaybackState::Stopped);
        assert!(restarted.workers.is_empty());
    }

    #[test]
    fn playback_resume_restores_a_visible_paused_track_without_audio_or_resolution() {
        let ctx = egui::Context::default();
        let mut app = resume_test_app(&ctx);
        app.restore_playback_resume(43, Some(resume_test_saved(42.75)));
        assert!(
            app.playing.is_none(),
            "A different account must not restore its track"
        );
        app.restore_playback_resume(42, Some(resume_test_saved(42.75)));
        assert_eq!(app.player.snapshot().state, PlaybackState::Stopped);
        let shown = app.playback_snapshot();
        assert_eq!(shown.state, PlaybackState::Paused);
        assert_eq!(shown.position, 42.75);
        assert_eq!(app.playing.as_ref().unwrap().key(), (1, 7));
        assert!(app.playing.as_ref().unwrap().url.is_none());
        assert!(
            app.playing
                .as_ref()
                .unwrap()
                .album
                .as_ref()
                .unwrap()
                .access_key
                .is_none()
        );
        assert_eq!(app.playing.as_ref().unwrap().library_liked, Some(false));
        assert!(app.playback_pending.is_none() && app.metadata_request.is_none());
        assert!(app.workers.is_empty());
        assert_eq!(app.player.decoder_starts(), 0);
        let mut frame = 0;
        let size = egui::vec2(1040.0, 720.0);
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "Saved current track").is_some());
        assert!(account_ui_text_rect(&output, "0:42").is_some());
        assert!(account_ui_text_rect(&output, "3:20").is_some());
        assert!(app.playback_pending.is_none() && app.workers.is_empty());
        let (owner, saved) = app.playback_resume_snapshot().unwrap();
        assert_eq!(owner, 42);
        assert_eq!(saved.position, 42.75);
        assert_eq!(saved.track.release_key, Some((-7, 8)));
        app.reset();
        assert!(
            app.playback_resume_snapshot().is_none(),
            "Logging out must not overwrite a saved file with empty state"
        );
    }

    #[test]
    fn playback_resume_play_keeps_the_offset_through_transient_resolution_failure_and_success() {
        let ctx = egui::Context::default();
        let mut app = resume_test_app(&ctx);
        app.restore_playback_resume(42, Some(resume_test_saved(76.25)));
        // Play finds the saved track without opening audio. A transient network
        // failure keeps its resume offset; a permanent missing stream is skipped.
        app.toggle_playback(&ctx);
        assert!(
            app.playback_pending.is_some(),
            "The restored track can be found outside the library"
        );
        assert_eq!(app.resume_position, Some(76.25));
        assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 76.25);
        for worker in app.workers.drain(..) {
            worker.join().unwrap();
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .send(Err(UiError::Music(WebAudioError::Network)))
            .ok()
            .unwrap();
        app.playback_pending = Some(receiver);
        app.poll_playback(&ctx);
        assert!(matches!(
            app.playback_error,
            Some(UiError::Music(WebAudioError::Network))
        ));
        assert_eq!(app.resume_position, Some(76.25));
        assert_eq!(app.playback_snapshot().state, PlaybackState::Paused);

        let (player, _commands) = Player::test_paused(200, 0.0);
        app.player = player;
        app.player.stop();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.playback_pending = Some(receiver);
        assert!(
            sender
                .send(Ok(ResolvedTrack {
                    track: app.playing.clone().unwrap(),
                    url: None,
                    cache_key: CacheKey {
                        account_id: 42,
                        owner_id: 1,
                        track_id: 7,
                        duration: 200
                    },
                }))
                .is_ok()
        );
        app.poll_playback(&ctx);
        assert!(app.resume_position.is_none());
        assert_eq!(app.player.snapshot().state, PlaybackState::Loading);
        assert_eq!(app.player.snapshot().position, 76.25);
        assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 76.25);
        assert_eq!(
            app.player.decoder_starts(),
            0,
            "The synthetic player never opens audio"
        );
    }

    #[test]
    fn toggle_playback_works_while_track_is_resolving_and_loading() {
        let ctx = egui::Context::default();
        let mut app = resume_test_app(&ctx);
        let track = page(1, &[55]).items.remove(0);
        let (player, _commands) = Player::test_paused(track.duration, 0.0);
        app.player = player;
        app.player.stop();
        app.playing = Some(track.clone());
        let (sender, receiver) = mpsc::sync_channel(1);
        app.playback_pending = Some(receiver);

        // Resolving: shows Pause initially; toggling flips pause_after_resolve cleanly.
        assert!(app.shows_pause());
        app.toggle_playback(&ctx);
        assert!(app.pause_after_resolve);
        assert!(!app.shows_pause());
        app.toggle_playback(&ctx);
        assert!(!app.pause_after_resolve);
        assert!(app.shows_pause());
        app.toggle_playback(&ctx);
        assert!(app.pause_after_resolve);

        // Once resolved, the track starts paused and one toggle resumes it immediately.
        sender
            .send(Ok(ResolvedTrack {
                track: track.clone(),
                url: Some("https://audio.example.test/55.mp3".into()),
                cache_key: CacheKey {
                    account_id: 42,
                    owner_id: track.owner_id,
                    track_id: track.id,
                    duration: track.duration,
                },
            }))
            .ok()
            .unwrap();
        app.poll_playback(&ctx);
        assert!(!app.pause_after_resolve);
        assert_eq!(app.player.snapshot().state, PlaybackState::Paused);
        assert!(!app.shows_pause());

        app.toggle_playback(&ctx);
        assert_eq!(app.player.snapshot().state, PlaybackState::Loading);
        assert!(app.shows_pause());
        app.toggle_playback(&ctx);
        assert_eq!(app.player.snapshot().state, PlaybackState::Paused);
        assert!(!app.shows_pause());
    }

    #[test]
    fn playback_resume_seek_saves_only_the_released_position_and_supports_keys() {
        let ctx = egui::Context::default();
        let mut app = resume_test_app(&ctx);
        app.restore_playback_resume(42, Some(resume_test_saved(40.0)));
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let rail = seek_track_in_player(&output, size.y);
        let point = egui::pos2(egui::lerp(rail.x_range(), 0.75), rail.center().y);
        account_ui_frame(&ctx, &mut app, size, &mut frame, seek_pointer(point, true));
        assert!(app.seek_position.is_some());
        assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 40.0);
        assert_eq!(app.resume_position, Some(40.0));
        account_ui_frame(&ctx, &mut app, size, &mut frame, seek_pointer(point, false));
        let released = app.resume_position.unwrap();
        assert!((released - 150.0).abs() < 1.0);
        assert_eq!(app.playback_resume_snapshot().unwrap().1.position, released);
        assert!(app.seek_position.is_none());
        app.seek_by(5.0);
        assert!((app.resume_position.unwrap() - released - 5.0).abs() < 1e-6);
        app.previous_track(&ctx, true);
        assert_eq!(app.resume_position, Some(0.0));
        assert_eq!(app.player.snapshot().state, PlaybackState::Stopped);
        assert_eq!(app.player.decoder_starts(), 0);
        assert!(app.workers.is_empty());
    }

    #[test]
    fn playback_resume_preserves_unknown_duration_and_clamps_known_duration() {
        let ctx = egui::Context::default();
        let mut app = resume_test_app(&ctx);
        let mut saved = resume_test_saved(71.25);
        saved.track.duration = 0;
        app.restore_playback_resume(42, Some(saved));
        assert_eq!(app.resume_position, Some(71.25));
        assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 71.25);
        let mut frame = 0;
        let size = egui::vec2(1040.0, 720.0);
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            app.seek_position = Some(599.0); // Disabled previews cannot replace committed time.
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "1:11").is_some());
        assert!(account_ui_text_rect(&output, "0:00").is_some());
        assert!(account_ui_text_rect(&output, "0:01").is_none());
        assert_eq!(app.resume_position, Some(71.25));
        assert!(app.seek_position.is_none());
        assert!(app.time_slots.unwrap().width < 48.0);
        app.restore_playback_resume(42, Some(resume_test_saved(251.25)));
        assert_eq!(app.resume_position, Some(200.0));
        assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 200.0);
    }

    #[test]
    fn playback_resume_snapshot_captures_live_committed_time_while_loading() {
        let ctx = egui::Context::default();
        let mut app = resume_test_app(&ctx);
        let saved = resume_test_saved(40.0);
        app.playing = Some(saved.track);
        let (player, _commands) = Player::test_paused(200, 51.25);
        app.player = player;
        app.seek_position = Some(123.0);
        assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 51.25);
        app.player.play_cached(
            CacheKey {
                account_id: 42,
                owner_id: 1,
                track_id: 7,
                duration: 200,
            },
            None,
            65.5,
        );
        assert_eq!(app.player.snapshot().state, PlaybackState::Loading);
        assert_eq!(app.playback_resume_snapshot().unwrap().1.position, 65.5);
    }

    pub(super) fn page(count: usize, ids: &[i64]) -> AudioPage {
        AudioPage {
            count: Some(count),
            exhausted: None,
            items: ids
                .iter()
                .map(|id| Track {
                    explicit: false,
                    added: None,
                    unavailable: None,
                    id: *id,
                    owner_id: 1,
                    artist: "A".into(),
                    title: "T".into(),
                    duration: 1,
                    url: None,
                    cover_url: None,
                    subtitle: None,
                    artists: Vec::new(),
                    album: None,
                    library_liked: None,
                    release_key: None,
                    library_source_key: None,
                })
                .collect(),
        }
    }

    pub(super) fn search_test_app(ctx: &egui::Context) -> MusicApp {
        let mut app = account_ui_app(ctx, Language::English);
        app.demo = true;
        app.session = Some(Session {
            profile: Profile {
                id: 42,
                first_name: "Test".into(),
                last_name: "User".into(),
                avatar_url: None,
            },
            music: None,
            cache_warning: false,
        });
        app
    }

    #[test]
    fn the_fullscreen_cover_preloads_only_with_focus_or_open_fullscreen() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        let mut track = page(1, &[7]).items.remove(0);
        track.cover_url = Some("https://sun9-1.vkuserphoto.ru/impg/a/b.jpg".into());
        app.playing = Some(track);
        let focus = |focused: bool| {
            ctx.run_ui(
                egui::RawInput {
                    focused,
                    ..Default::default()
                },
                |_| {},
            )
            .textures_delta
            .clear();
        };
        focus(false);
        app.preload_fullscreen_cover(&ctx);
        assert_eq!(app.preloaded_cover, None, "nothing in the background");
        focus(true);
        app.preload_fullscreen_cover(&ctx);
        assert_eq!(
            app.preloaded_cover.as_deref(),
            Some("https://sun9-1.vkuserphoto.ru/impg/a/b.jpg"),
            "fetched once focus returns"
        );
        // Open fullscreen lyrics load their cover without focus too.
        app.playing.as_mut().unwrap().cover_url =
            Some("https://sun9-1.vkuserphoto.ru/impg/a/c.jpg".into());
        focus(false);
        app.lyrics.fullscreen = true;
        app.preload_fullscreen_cover(&ctx);
        assert_eq!(
            app.preloaded_cover.as_deref(),
            Some("https://sun9-1.vkuserphoto.ru/impg/a/c.jpg")
        );
    }

    #[test]
    fn track_buttons_work_before_my_music_has_loaded() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        // Unverified, so nothing reaches VK: requests wait for verification.
        app.session.as_mut().unwrap().music = Some(WebAudioClient::synthetic());
        assert!(!app.search_ready(), "My music's first page has not come");
        assert!(app.vk_connected());
        let track = page(1, &[7]).items.remove(0);
        let mut enabled = Vec::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            for button in crate::track_buttons::Button::ALL {
                enabled.push(app.track_button(ui, &track, button).enabled());
            }
        })
        .textures_delta
        .clear();
        assert_eq!(enabled, [true; 4], "heart, dislike, mix and download");
        app.toggle_like(&ctx, track);
        let request = app
            .like_request
            .take()
            .expect("the heart sends its request");
        request.canceled.store(true, Ordering::Release);
    }

    #[test]
    fn links_from_later_launches_wait_for_music_and_open_the_newest_release() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        let activation = crate::single_instance::Activation::default();
        app.attach_instance(activation.clone());
        activation.open_link("https://vk.ru/audio1_2");
        activation.open_link("https://example.com/not-music");
        activation.open_link("https://vk.ru/music/album/-2000_5_ab");
        app.poll_links(&ctx);
        // No music session yet: the newest music link waits for it.
        let album = AlbumRef {
            id: 5,
            owner_id: -2000,
            title: String::new(),
            access_key: Some("ab".into()),
            cover_url: None,
        };
        assert_eq!(
            app.pending_link,
            Some(crate::link_router::Target::Album(album.clone()))
        );
        assert!(activation.take_links().is_empty());
        assert!(app.page != MusicPage::Album(album.clone()));
        assert!(app.workers.is_empty());
        assert!(
            link_page(crate::link_router::Target::Album(album.clone())) == MusicPage::Album(album)
        );
        assert!(
            link_page(crate::link_router::Target::Track(
                crate::link_router::TrackLink {
                    key: (1, 2),
                    access_key: Some("0a1b".into()),
                }
            )) == MusicPage::TrackAlbum((1, 2), String::new())
        );
        let artist = ArtistRef {
            id: "synthetic".into(),
            name: "synthetic".into(),
        };
        assert!(
            link_page(crate::link_router::Target::Artist(artist.clone()))
                == MusicPage::Artist(artist)
        );
    }

    #[test]
    fn a_linked_track_plays_as_its_own_queue_instead_of_opening_its_release() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.library.tracks = page(2, &[1, 2]).items;
        let mut linked = page(1, &[7]).items.remove(0);
        linked.owner_id = -2001;
        linked.title = "Linked track".into();
        let page_before = app.page.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.link_track = Some(LinkTrackRequest {
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        app.poll_link_track(&ctx);
        assert!(app.link_track.is_some(), "waits for the lookup");
        sender.send(Ok(linked.clone())).unwrap();
        app.poll_link_track(&ctx);
        assert!(app.link_track.is_none());
        assert_eq!(app.playing.as_ref().map(Track::key), Some(linked.key()));
        assert_eq!(
            app.play_queue
                .as_deref()
                .map(|queue| queue.iter().map(Track::key).collect::<Vec<_>>()),
            Some(vec![linked.key()])
        );
        assert_eq!(app.queue_origin.as_deref(), Some("link:-2001_7"));
        assert!(app.page == page_before, "the page stays where it was");

        let (sender, receiver) = mpsc::sync_channel(1);
        app.link_track = Some(LinkTrackRequest {
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        sender.send(Err(WebAudioError::NoStream)).unwrap();
        app.poll_link_track(&ctx);
        assert_eq!(app.track_menu_error, Some(WebAudioError::NoStream));
        assert_eq!(app.playing.as_ref().map(Track::key), Some(linked.key()));
    }

    #[test]
    fn exit_leaves_pending_reads_behind_but_waits_for_saves() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let saved = Arc::new(AtomicBool::new(false));
        let done = saved.clone();
        app.workers.push(
            thread::Builder::new()
                .name("vk-search".into())
                .spawn(|| thread::sleep(Duration::from_secs(5)))
                .unwrap(),
        );
        app.workers.push(
            thread::Builder::new()
                .name("vk-recent-cache".into())
                .spawn(move || {
                    thread::sleep(Duration::from_millis(100));
                    done.store(true, Ordering::Release);
                })
                .unwrap(),
        );
        let started = Instant::now();
        drop(app);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        assert!(saved.load(Ordering::Acquire), "a save is not cut off");
        assert!(read_only_worker(Some("vk-home")));
        assert!(!read_only_worker(Some("vk-playlist-add")));
        assert!(!read_only_worker(None));
    }

    #[test]
    fn link_handler_switch_describes_the_browser_and_waits_for_windows_confirmation() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.language = Language::Russian;
        app.settings_open = true;
        app.settings_section = SettingsSection::General;
        app.link_handler = Some(crate::link_router::Status {
            enabled: true,
            active: false,
            browser: Some("Helium".into()),
        });
        let mut frame = 0;
        let mut output = account_ui_frame(
            &ctx,
            &mut app,
            egui::vec2(1040.0, 720.0),
            &mut frame,
            Vec::new(),
        );
        for _ in 0..2 {
            output = account_ui_frame(
                &ctx,
                &mut app,
                egui::vec2(1040.0, 720.0),
                &mut frame,
                Vec::new(),
            );
        }
        assert!(account_ui_text_rect(&output, "Открывать ссылки VK Музыки в VK Fast").is_some());
        let texts: Vec<String> = account_ui_shapes(&output)
            .into_iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        assert!(
            texts
                .iter()
                .any(|text| text.ends_with("остальные ссылки — в Helium.")),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| text.starts_with("Осталось выбрать VK Fast"))
        );
        app.link_handler.as_mut().unwrap().active = true;
        for _ in 0..2 {
            output = account_ui_frame(
                &ctx,
                &mut app,
                egui::vec2(1040.0, 720.0),
                &mut frame,
                Vec::new(),
            );
        }
        assert!(account_ui_text_rect(&output, "Открыть параметры Windows").is_none());
        assert!(SettingsQuery::new("ссылки браузер").matches(Setting::LinkHandler));
        assert!(SettingsQuery::new("open links").matches(Setting::LinkHandler));
    }

    #[test]
    fn expired_music_key_keeps_profile_and_cached_tracks_across_library_home_and_playlists() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.tracks = page(2, &[1, 2]).items;
        app.recent = page(1, &[3]).items;
        let (sender, receiver) = mpsc::sync_channel(1);
        app.pending = Some(receiver);
        sender
            .send(Err(UiError::Music(WebAudioError::TokenExpired)))
            .unwrap();
        app.poll(&ctx);
        assert!(matches!(
            app.audio_error,
            Some(UiError::Music(WebAudioError::TokenExpired))
        ));

        let (sender, receiver) = mpsc::sync_channel(1);
        app.home_request = Some(HomeRequest {
            owner: 42,
            collection: None,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        sender.send(Err(WebAudioError::TokenExpired)).unwrap();
        app.poll_home(&ctx);
        assert_eq!(app.home_error, Some(WebAudioError::TokenExpired));

        let (sender, receiver) = mpsc::sync_channel(1);
        app.playlist_request = Some(PlaylistRequest {
            owner: 42,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        sender.send(Err(WebAudioError::TokenExpired)).unwrap();
        app.poll_playlists(&ctx);
        assert_eq!(app.playlist_error, Some(WebAudioError::TokenExpired));
        assert_eq!(app.session.as_ref().unwrap().profile.id, 42);
        assert_eq!(app.library.tracks.len(), 2);
        assert_eq!(app.recent.len(), 1);
        assert!(app.auth_error.is_none());
    }

    fn like_test_page(count: usize, ids: &[i64]) -> AudioPage {
        let mut result = page(count, ids);
        for track in &mut result.items {
            track.owner_id = 42;
        }
        result
    }

    fn like_reply(
        owner: i64,
        source: Track,
        result: Result<LibraryChange, WebAudioError>,
    ) -> LikeRequest {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(result).ok().unwrap();
        LikeRequest {
            owner,
            source,
            restore_index: None,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        }
    }

    #[test]
    fn library_hearts_wait_for_vk_and_map_the_new_owned_copy_without_changing_playback() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library = Library::from_cached(like_test_page(2, &[1, 2]).items);
        app.library.offset = 100;
        let mut source = like_test_page(1, &[9]).items.remove(0);
        source.owner_id = -10;
        source.library_liked = Some(false);
        app.play_queue = Some(vec![source.clone()]);
        app.queue_origin = Some("search:query".into());
        app.playing = Some(source.clone());
        app.recent = vec![source.clone()];
        assert!(!app.track_is_liked(&source));
        let (sender, receiver) = mpsc::sync_channel(1);
        app.like_request = Some(LikeRequest {
            owner: 42,
            source: source.clone(),
            restore_index: None,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        app.poll_like(&ctx);
        assert_eq!(app.library.tracks.len(), 2);
        assert!(!app.track_is_liked(&source));
        sender
            .send(Ok(LibraryChange::Added((42, 999))))
            .ok()
            .unwrap();
        app.poll_like(&ctx);
        assert!(app.like_request.is_none());
        assert_eq!(app.library.tracks[0].key(), (42, 999));
        assert_eq!(app.library.tracks[0].release_key, Some(source.key()));
        assert!(app.library.tracks[0].url.is_none());
        assert_eq!(app.library.offset, 100);
        assert!(app.track_is_liked(&source));
        assert_eq!(app.playing.as_ref().unwrap().key(), source.key());
        assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), source.key());
        assert_eq!(app.recent[0].library_liked, Some(true));
        assert_eq!(app.owned_library_key(&source), Some((42, 999)));
        app.apply_library_change(&ctx, &source, LibraryChange::Added((42, 999)));
        assert_eq!(
            app.library
                .tracks
                .iter()
                .filter(|track| track.key() == (42, 999))
                .count(),
            1
        );
    }

    #[test]
    fn removing_playing_library_track_keeps_queue_and_rejects_stale_refresh_rows() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.refresh(like_test_page(100, &[1, 2, 3]));
        let mut original = app.library.tracks[0].clone();
        original.library_liked = Some(true);
        original.release_key = Some((-5, 71));
        app.library.tracks[0] = original.clone();
        app.playing = Some(original.clone());
        app.selected = Some(original.key());
        app.recent = vec![original.clone()];
        app.queue_origin = Some("library".into());
        app.synchronize_order();
        app.apply_library_change(&ctx, &original, LibraryChange::Removed(vec![(42, 1)]));
        assert_eq!(
            app.library
                .tracks
                .iter()
                .map(Track::key)
                .collect::<Vec<_>>(),
            vec![(42, 2), (42, 3)]
        );
        assert_eq!(app.playing.as_ref().unwrap().key(), (42, 1));
        assert_eq!(app.playing.as_ref().unwrap().library_liked, Some(false));
        assert_eq!(app.recent[0].library_liked, Some(false));
        assert_eq!(app.adjacent_track(true), Some((42, 2)));
        assert!(app.library_queue_active());
        assert!(!app.allow_queue_wrap());
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .send(Ok(Reply::Audio(
                like_test_page(100, &[1, 2, 3, 4]),
                true,
                None,
            )))
            .ok()
            .unwrap();
        app.pending = Some(receiver);
        app.poll(&ctx);
        assert_eq!(
            app.library.offset, 4,
            "Pagination must count even a hidden stale row"
        );
        assert_eq!(app.library.fresh_prefix, 3);
        assert!(
            !app.library
                .tracks
                .iter()
                .any(|track| track.key() == (42, 1))
        );
        assert!(
            app.play_queue
                .as_ref()
                .unwrap()
                .iter()
                .any(|track| track.key() == (42, 4))
        );
        assert!(!app.track_is_liked(&original));
        app.apply_library_change(&ctx, &original, LibraryChange::Added(original.key()));
        assert!(app.track_is_liked(&original));
        assert_eq!(app.library.tracks[0].key(), original.key());
    }

    #[test]
    fn error_notices_hide_by_themselves_and_short_notices_fit_their_text() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let size = egui::vec2(1100.0, 760.0);
        let mut frame = 0;
        app.track_menu_error = Some(WebAudioError::Network);
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..2 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let until = app.error_closing.expect("errors hide by themselves");
        assert!(until > Instant::now() + Duration::from_secs(5));
        let color = |label: &str| {
            account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.galley.job.sections[0].format.color)
                    }
                    _ => None,
                })
        };
        let title = color("Could not complete the action").unwrap();
        let body = color(&WebAudioError::Network.localized(Language::English)).unwrap();
        assert_eq!((title, body), (Color32::WHITE, theme::muted()));
        // The same error keeps its time; it ends with a fade.
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert_eq!(app.error_closing, Some(until));
        app.error_closing = Some(Instant::now());
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(app.track_menu_error.is_none() && app.error_closing.is_none());
        // A short notice is its text plus the frame's margins.
        app.playlist_notice("Link copied");
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..2 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let text = account_ui_text_rect(&output, "Link copied").unwrap();
        let area = ctx
            .memory(|memory| memory.area_rect(egui::Id::new("track-menu-notice")))
            .unwrap();
        assert!(
            area.height() <= text.height() + 2.0 * 12.0 + 6.0,
            "{area:?} for {text:?}"
        );
    }

    #[test]
    fn removal_notice_offers_undo_that_restores_the_row_in_place() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.refresh(like_test_page(3, &[1, 2, 3]));
        let track = app.library.tracks[1].clone();
        app.like_request = Some(like_reply(
            42,
            track.clone(),
            Ok(LibraryChange::Removed(vec![track.key()])),
        ));
        app.poll_like(&ctx);
        assert_eq!(app.library.tracks.len(), 2);
        let (_, until) = app.track_menu_notice.clone().unwrap();
        let undo = app.library_undo.as_ref().unwrap();
        assert_eq!(undo.until, until, "the undo belongs to this notice");
        assert_eq!((undo.row.key(), undo.index), (track.key(), Some(1)));
        // A newer notice hides the button; its own expiry drops the undo.
        app.playlist_notice("Link copied");
        assert_ne!(app.track_menu_notice.as_ref().unwrap().1, until);
        let undo = app.library_undo.take().unwrap();
        let mut request = like_reply(42, undo.row, Ok(LibraryChange::Added(track.key())));
        request.restore_index = undo.index;
        app.like_request = Some(request);
        app.poll_like(&ctx);
        let keys: Vec<_> = app.library.tracks.iter().map(Track::key).collect();
        assert_eq!(keys, [(42, 1), (42, 2), (42, 3)]);
        assert!(app.track_is_liked(&track));
        assert!(app.library_undo.is_none(), "restoring offers no new undo");
        app.reset();
        assert!(app.library_undo.is_none() && app.error_closing.is_none());
    }

    #[test]
    fn my_music_dates_are_when_the_copy_was_added_not_the_sources() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        // A track from someone's playlist: its date is when it joined that
        // playlist, or its release.
        let mut source = like_test_page(1, &[9]).items.remove(0);
        source.owner_id = -10;
        source.added = Some(1_500_000_000);
        let before = chrono::Utc::now().timestamp();
        app.apply_library_change(&ctx, &source, LibraryChange::Added((42, 77)));
        let saved = app
            .library
            .tracks
            .iter()
            .find(|track| track.key() == (42, 77))
            .unwrap();
        assert!(saved.added.is_some_and(|added| added >= before));
        // VK's own date for the copy replaces a wrong one in My music, but a
        // playlist row keeps the date it joined that playlist.
        let mut wrong = like_test_page(1, &[5]).items.remove(0);
        wrong.added = Some(1_400_000_000);
        app.library.tracks.push(wrong.clone());
        let album = AlbumRef {
            owner_id: 42,
            id: 3,
            title: "Mine".into(),
            access_key: None,
            cover_url: None,
        };
        let mut in_playlist = wrong.clone();
        in_playlist.added = Some(1_450_000_000);
        app.details.insert(
            MusicPage::Playlist(album.clone()).detail_key().unwrap(),
            Arc::new(DetailPage::Playlist(crate::web_audio::AlbumPage {
                kind: Default::default(),
                album,
                artists: Vec::new(),
                year: None,
                description: None,
                creator: None,
                tracks: vec![in_playlist],
                total_tracks: Some(1),
                stats: crate::web_audio::AlbumStats::default(),
            })),
        );
        let mut fresh = wrong.clone();
        fresh.added = Some(1_700_000_000);
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(Ok(vec![fresh])).ok().unwrap();
        app.metadata_request = Some(MetadataRequest {
            owner: 42,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        app.poll_metadata(&ctx);
        let library = app
            .library
            .tracks
            .iter()
            .find(|track| track.key() == wrong.key())
            .unwrap();
        assert_eq!(library.added, Some(1_700_000_000));
        let DetailPage::Playlist(page) = app.details.values().next().unwrap().as_ref() else {
            panic!()
        };
        assert_eq!(page.tracks[0].added, Some(1_450_000_000));
    }

    #[test]
    fn library_like_errors_and_previous_account_replies_leave_membership_unchanged() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.refresh(like_test_page(1, &[1]));
        let track = app.library.tracks[0].clone();
        app.like_request = Some(like_reply(42, track.clone(), Err(WebAudioError::Network)));
        app.poll_like(&ctx);
        assert_eq!(app.like_error, Some(WebAudioError::Network));
        assert!(app.track_is_liked(&track));
        app.like_request = Some(like_reply(
            99,
            track.clone(),
            Ok(LibraryChange::Removed(vec![track.key()])),
        ));
        app.poll_like(&ctx);
        assert_eq!(app.library.tracks.len(), 1);
        assert!(app.removed_from_library.is_empty());
        let request = like_reply(42, track, Ok(LibraryChange::Added((42, 8))));
        let canceled = request.canceled.clone();
        app.like_request = Some(request);
        app.reset();
        assert!(canceled.load(Ordering::Acquire));
        assert!(app.like_request.is_none());
        assert!(app.like_aliases.is_empty());
    }

    #[test]
    fn fresh_membership_replaces_cached_flags_but_cannot_undo_a_newer_local_change() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let mut source = like_test_page(1, &[9]).items.remove(0);
        source.owner_id = -8;
        source.library_liked = Some(false);
        app.recent = vec![source.clone()];
        let mut fresh = source.clone();
        fresh.library_liked = Some(true);
        for locally_removed in [false, true] {
            if locally_removed {
                app.removed_from_library.insert(source.key());
            }
            let (sender, receiver) = mpsc::sync_channel(1);
            sender.send(Ok(vec![fresh.clone()])).ok().unwrap();
            app.metadata_request = Some(MetadataRequest {
                owner: 42,
                canceled: Arc::new(AtomicBool::new(false)),
                receiver,
            });
            app.poll_metadata(&ctx);
            assert_eq!(app.recent[0].library_liked, Some(!locally_removed));
        }
        app.removed_from_library.clear();
        app.recent[0].library_liked = Some(false);
        app.apply_library_change(&ctx, &source, LibraryChange::AlreadyAdded);
        assert!(
            app.library.tracks.is_empty(),
            "Unknown owned identities must never be invented"
        );
        assert_eq!(app.recent[0].library_liked, Some(true));
        assert!(app.library_refresh_due);
    }

    #[test]
    fn hearts_recover_confirmed_source_identity_and_preserve_explicit_unliked_history() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let mut owned = like_test_page(1, &[1]).items.remove(0);
        owned.release_key = Some((-6, 99));
        owned.library_source_key = Some((-6, 99));
        app.library.tracks = vec![owned.clone()];
        let mut source = owned.clone();
        source.owner_id = -6;
        source.id = 99;
        source.release_key = None;
        source.library_source_key = None;
        assert_eq!(app.owned_library_key(&source), Some(owned.key()));
        assert!(app.track_is_liked(&source));
        let mut unrelated = source.clone();
        unrelated.id = 100;
        assert!(
            !app.track_is_liked(&unrelated),
            "Matching text must never imply membership"
        );
        app.apply_library_change(&ctx, &source, LibraryChange::Removed(vec![owned.key()]));
        owned.library_liked = Some(false);
        app.removed_from_library.clear(); // Simulate a restart with persisted recent metadata.
        assert!(!app.track_is_liked(&owned));
    }

    #[test]
    fn row_hearts_are_left_of_duration_and_do_not_trigger_the_row_play_action() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.library.refresh(like_test_page(1, &[1]));
        let track = app.library.tracks[0].clone();
        let mut action = None;
        let mut tick = 0;
        let mut frame = |app: &mut MusicApp, events: Vec<egui::Event>| {
            tick += 1;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 100.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = app.track_row(ui, &track, 0, false, track_sort::Extra::default());
                },
            );
            let duration = account_ui_text_rect(&output, &track.duration_label());
            // The heart has a fixed 22px hitbox, six pixels before the duration.
            let position = duration
                .map(|time| egui::pos2(time.left() - 17.0, time.center().y))
                .unwrap();
            output.textures_delta.clear();
            position
        };
        frame(&mut app, Vec::new());
        let position = frame(&mut app, Vec::new());
        frame(&mut app, seek_pointer(position, true));
        frame(&mut app, seek_pointer(position, false));
        // Disabled until a verified music session exists, and never falls
        // through to starting the row when clicked in that state.
        assert!(action.is_none());
        assert!(app.playing.is_none());
        app.session.as_mut().unwrap().music = Some(WebAudioClient::synthetic());
        // A new closure avoids holding the previous frame's action borrow.
        let mut enabled_action = None;
        for (tick, events) in [
            Vec::new(),
            seek_pointer(position, true),
            seek_pointer(position, false),
        ]
        .into_iter()
        .enumerate()
        {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 100.0),
                    )),
                    time: Some(1.0 + tick as f64 * 0.1),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ui| {
                    enabled_action =
                        app.track_row(ui, &track, 0, false, track_sort::Extra::default());
                },
            );
            output.textures_delta.clear();
        }
        assert!(
            matches!(enabled_action,Some(TrackAction::ToggleLike(ref selected)) if selected.key()==track.key())
        );
        assert!(app.like_request.is_none() && app.playing.is_none());
    }

    #[test]
    fn track_menus_open_on_child_controls_in_rows_and_player_and_copy_the_clicked_link() {
        for footer in [false, true] {
            for target in 0..4 {
                let ctx = egui::Context::default();
                let mut app = search_test_app(&ctx);
                let mut track = page(1, &[71]).items.remove(0);
                track.title = "Context song".into();
                track.artist = "Context artist".into();
                track.artists = vec![ArtistRef {
                    id: "context-artist".into(),
                    name: track.artist.clone(),
                }];
                track.release_key = Some((-7, 99));
                track.url = Some("https://example.invalid/private-stream".into());
                app.library.tracks.push(track.clone());
                app.library.exhausted = true;
                app.playing = Some(track.clone());
                app.play_queue = Some(vec![track.clone()]);
                let size = egui::vec2(1040.0, 720.0);
                let mut frame = 0;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let label_rect = |label: &str| {
                    let mut rects: Vec<_> = account_ui_shapes(&output)
                        .into_iter()
                        .filter_map(|shape| match shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                Some(text.visual_bounding_rect())
                            }
                            _ => None,
                        })
                        .collect();
                    rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
                    *if footer { rects.last() } else { rects.first() }.unwrap()
                };
                let title = label_rect(&track.title);
                let position = match target {
                    0 => title.center(),
                    1 => label_rect(&track.artist).center(),
                    2 => title.left_center() - egui::vec2(25.0, 0.0),
                    _ if footer => title.right_center() + egui::vec2(17.0, 0.0),
                    _ => {
                        let duration = label_rect(&track.duration_label());
                        duration.left_center() - egui::vec2(17.0, 0.0)
                    }
                };
                for pressed in [true, false] {
                    account_ui_frame(
                        &ctx,
                        &mut app,
                        size,
                        &mut frame,
                        vec![
                            egui::Event::PointerMoved(position),
                            egui::Event::PointerButton {
                                pos: position,
                                button: egui::PointerButton::Secondary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                    );
                }
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                // In the player only the title and artists open the menu,
                // not the cover or the heart next to them.
                if footer && target >= 2 {
                    assert!(account_ui_text_rect(&output, "Copy link").is_none());
                    continue;
                }
                // On an artist's name the menu is the artist's own.
                let artist = target == 1;
                let labels: &[&str] = if artist {
                    &["Go to artist", "Go to artist mix", "Follow", "Copy link"]
                } else {
                    &["Add to queue", "Go to artist", "Go to album", "Copy link"]
                };
                for label in labels {
                    assert!(
                        account_ui_text_rect(&output, label).is_some(),
                        "Missing {label}, footer={footer}, target={target}"
                    );
                }
                assert_eq!(
                    account_ui_text_rect(&output, "Add to queue").is_none(),
                    artist
                );
                let link = if artist {
                    "https://vk.ru/artist/context-artist"
                } else {
                    "https://vk.ru/audio-7_99"
                };
                let copy = account_ui_text_rect(&output, "Copy link").unwrap().center();
                let copied = account_ui_click(&ctx, &mut app, size, &mut frame, copy);
                assert!(
                    copied
                        .platform_output
                        .commands
                        .iter()
                        .any(|command| matches!(command,
                            egui::OutputCommand::CopyText(text) if text == link
                        ))
                );
                assert!(app.page == MusicPage::Library);
                assert!(app.selected.is_none());
                assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
                assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), track.key());
                assert!(app.like_request.is_none() && app.playlist_add_request.is_none());
            }
        }
    }

    #[test]
    fn a_right_click_on_a_rows_album_opens_the_albums_menu_and_copies_its_link() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let mut track = page(1, &[71]).items.remove(0);
        track.title = "Context song".into();
        track.album = Some(AlbumRef {
            id: 5,
            owner_id: -7,
            title: "Context album".into(),
            access_key: Some("key".into()),
            cover_url: None,
        });
        app.library.tracks.push(track.clone());
        app.library.exhausted = true;
        let size = egui::vec2(1400.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let album = account_ui_text_rect(&output, "Context album")
            .unwrap()
            .center();
        for pressed in [true, false] {
            account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut frame,
                vec![
                    egui::Event::PointerMoved(album),
                    egui::Event::PointerButton {
                        pos: album,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(account_ui_text_rect(&output, "Go to album").is_some());
        assert!(account_ui_text_rect(&output, "Go to album mix").is_some());
        assert!(account_ui_text_rect(&output, "Add to queue").is_none());
        let copy = account_ui_text_rect(&output, "Copy link").unwrap().center();
        let copied = account_ui_click(&ctx, &mut app, size, &mut frame, copy);
        assert!(copied.platform_output.commands.iter().any(|command| matches!(command,
            egui::OutputCommand::CopyText(text) if text == "https://vk.ru/music/album/-7_5_key"
        )));

        // A right click on the row itself is the track's menu again.
        let title = account_ui_text_rect(&copied, "Context song")
            .unwrap()
            .center();
        for pressed in [true, false] {
            account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut frame,
                vec![
                    egui::Event::PointerMoved(title),
                    egui::Event::PointerButton {
                        pos: title,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(account_ui_text_rect(&output, "Add to queue").is_some());
    }

    #[test]
    fn disabled_track_rows_cannot_open_menus_during_a_search_transition() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let track = page(1, &[71]).items.remove(0);
        for tick in 0..5 {
            let point = egui::pos2(130.0, 30.0);
            let events = if tick == 2 || tick == 3 {
                vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Secondary,
                        pressed: tick == 2,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            } else {
                Vec::new()
            };
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 400.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.add_enabled_ui(false, |ui| {
                        assert!(
                            app.track_row(ui, &track, 0, false, track_sort::Extra::default())
                                .is_none()
                        );
                    });
                },
            );
            assert!(account_ui_text_rect(&output, "Copy link").is_none());
            assert!(!egui::Popup::is_any_open(&ctx));
            output.textures_delta.clear();
        }
    }

    fn playlist_add_reply(
        owner: i64,
        source: Track,
        target: AlbumRef,
        result: Result<(i64, i64), WebAudioError>,
    ) -> PlaylistAddRequest {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(result).ok().unwrap();
        PlaylistAddRequest {
            owner,
            source,
            target,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        }
    }

    #[test]
    fn playlist_addition_accepts_only_current_account_results_and_preserves_playback() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let mut source = page(1, &[9]).items.remove(0);
        source.library_liked = Some(false);
        let mut target = search_test_playlist(14).album;
        target.owner_id = 42;
        app.playing = Some(source.clone());
        app.play_queue = Some(vec![source.clone()]);
        app.queue_origin = Some("search:context".into());
        app.library = Library::from_cached(like_test_page(1, &[1]).items);
        for (owner, canceled, result) in [
            (43, false, Ok((43, 999))),
            (42, true, Ok((42, 999))),
            (42, false, Err(WebAudioError::Rejected)),
        ] {
            let request = playlist_add_reply(owner, source.clone(), target.clone(), result);
            request.canceled.store(canceled, Ordering::Release);
            app.playlist_add_request = Some(request);
            app.poll_playlist_add(&ctx);
            assert_eq!(app.library.tracks.len(), 1);
            assert_eq!(app.library.tracks[0].id, 1);
            assert!(!app.track_is_liked(&source));
        }
        assert!(matches!(
            app.track_menu_error,
            Some(WebAudioError::Rejected)
        ));
        app.track_menu_error = None;
        app.playlist_add_request = Some(playlist_add_reply(
            42,
            source.clone(),
            target.clone(),
            Ok((42, 999)),
        ));
        app.poll_playlist_add(&ctx);
        assert_eq!(app.library.tracks[0].key(), (42, 999));
        assert_eq!(app.library.tracks[0].release_key, Some(source.key()));
        assert!(app.track_is_liked(&source));
        assert!(app.track_menu_notice.is_some());
        assert_eq!(app.playing.as_ref().unwrap().key(), source.key());
        assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), source.key());
        assert_eq!(app.queue_origin.as_deref(), Some("search:context"));
        let request = playlist_add_reply(42, source, target, Ok((42, 999)));
        let canceled = request.canceled.clone();
        app.playlist_add_request = Some(request);
        app.reset();
        assert!(canceled.load(Ordering::Acquire));
        assert!(app.playlist_add_request.is_none());
        assert!(app.editable_playlists.is_empty() && app.track_menu_notice.is_none());
    }

    fn mix_reply(
        owner: i64,
        start: bool,
        seed: Option<MixSeed>,
        result: Result<MixPage, WebAudioError>,
    ) -> MixRequest {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(result).ok().unwrap();
        MixRequest {
            owner,
            start,
            seed,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        }
    }

    #[test]
    fn track_mix_switches_source_only_after_success_and_rejects_unrelated_continuations() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let original = page(1, &[1]).items.remove(0);
        app.playing = Some(original.clone());
        app.play_queue = Some(vec![original]);
        app.queue_origin = Some("mix".into());
        app.mix_active = true;
        app.mix_has_more = true;
        let seed = Some(MixSeed::Track((-7, 71)));
        for result in [
            Err(WebAudioError::Network),
            Ok(MixPage {
                tracks: Vec::new(),
                has_more: false,
            }),
        ] {
            app.mix_request = Some(mix_reply(42, true, seed, result));
            app.poll_mix(&ctx);
            assert!(app.mix_active && app.mix_has_more);
            assert_eq!(app.mix_seed, None);
            assert_eq!(app.queue_origin.as_deref(), Some("mix"));
            assert_eq!(app.play_queue.as_ref().unwrap()[0].id, 1);
        }
        app.mix_request = Some(mix_reply(
            42,
            true,
            seed,
            Ok(MixPage {
                tracks: page(2, &[10, 11]).items,
                has_more: true,
            }),
        ));
        app.poll_mix(&ctx);
        assert_eq!(app.mix_seed, seed);
        assert_eq!(app.queue_origin.as_deref(), Some("track-mix:-7_71"));
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
        app.mix_request = Some(mix_reply(
            42,
            false,
            None,
            Ok(MixPage {
                tracks: page(1, &[99]).items,
                has_more: false,
            }),
        ));
        app.poll_mix(&ctx);
        assert!(app.mix_has_more);
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
        app.mix_request = Some(mix_reply(
            42,
            false,
            seed,
            Ok(MixPage {
                tracks: page(2, &[11, 12]).items,
                has_more: false,
            }),
        ));
        app.poll_mix(&ctx);
        assert!(!app.mix_has_more);
        assert_eq!(
            app.play_queue
                .as_ref()
                .unwrap()
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [10, 11, 12]
        );
        let request = mix_reply(
            42,
            true,
            None,
            Ok(MixPage {
                tracks: page(1, &[99]).items,
                has_more: true,
            }),
        );
        request.canceled.store(true, Ordering::Release);
        app.mix_request = Some(request);
        app.poll_mix(&ctx);
        assert_eq!(app.mix_seed, seed);
        assert_eq!(app.queue_origin.as_deref(), Some("track-mix:-7_71"));
    }

    #[test]
    fn track_click_mode_changes_row_activation_but_hover_play_always_works_once() {
        for double_click in [false, true] {
            for index_button in [false, true] {
                let ctx = egui::Context::default();
                let mut app = account_ui_app(&ctx, Language::English);
                app.demo = true;
                app.double_click_to_play = double_click;
                let track = page(1, &[71]).items.remove(0);
                app.library.tracks.push(track.clone());
                let size = egui::vec2(1040.0, 720.0);
                let mut tick = 0;
                account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
                let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
                let index = account_ui_text_rect(&output, "1").unwrap();
                let title = account_ui_text_rect(&output, &track.title).unwrap();
                let position = if index_button {
                    index.center()
                } else {
                    title.center()
                };
                let hovered = account_ui_frame(
                    &ctx,
                    &mut app,
                    size,
                    &mut tick,
                    vec![egui::Event::PointerMoved(position)],
                );
                assert!(account_ui_text_rect(&hovered, "1").is_none());
                assert!(app.selected.is_none(), "Hover started playback");
                assert!(
                    account_ui_shapes(&hovered).iter().any(|shape| match shape {
                        egui::Shape::Path(path) =>
                            path.fill == Color32::WHITE
                                && path.points.iter().all(|p| p.x < title.left()
                                    && p.y > title.top() - 10.0
                                    && p.y < title.bottom() + 32.0),
                        _ => false,
                    }),
                    "Hovered index is missing its white Play icon"
                );
                account_ui_click(&ctx, &mut app, size, &mut tick, position);
                if double_click && !index_button {
                    assert!(
                        app.selected.is_none(),
                        "First row click must not play in double-click mode"
                    );
                    account_ui_click(&ctx, &mut app, size, &mut tick, position);
                }
                assert_eq!(
                    app.selected,
                    Some(track.key()),
                    "double={double_click}, index={index_button}"
                );
                assert!(app.playback_pending.is_none());
                let away = account_ui_frame(
                    &ctx,
                    &mut app,
                    size,
                    &mut tick,
                    vec![egui::Event::PointerGone],
                );
                assert!(account_ui_text_rect(&away, "1").is_some());
            }
        }
    }

    #[test]
    fn rapid_double_clicks_on_different_tracks_do_not_depend_on_global_triple_click_counts() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.demo = true;
        app.double_click_to_play = true;
        let mut tracks = page(3, &[71, 72, 73]).items;
        for track in &mut tracks {
            track.title = format!("Track {}", track.id);
        }
        app.library.tracks = tracks.clone();
        let size = egui::vec2(1040.0, 720.0);
        let mut tick = 0;
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let positions: Vec<_> = tracks
            .iter()
            .map(|track| {
                account_ui_text_rect(&output, &track.title)
                    .unwrap()
                    .center()
            })
            .collect();
        let mut previous = None;
        for (track, position) in tracks.iter().zip(positions) {
            account_ui_click(&ctx, &mut app, size, &mut tick, position);
            assert_eq!(
                app.selected, previous,
                "The first click must only begin a pair for this exact row"
            );
            account_ui_click(&ctx, &mut app, size, &mut tick, position);
            assert_eq!(app.selected, Some(track.key()));
            previous = Some(track.key());
        }
        assert!(app.playback_pending.is_none() && app.workers.is_empty());
    }

    #[test]
    fn double_click_preference_is_an_interface_switch_and_settings_search_finds_it() {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            app.settings_open = true;
            app.settings_section = SettingsSection::Interface;
            let size = egui::vec2(1040.0, 800.0);
            let mut tick = 0;
            let label = language.text(
                "Запускать трек двойным щелчком",
                "Play tracks with a double click",
            );
            account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            let position = account_ui_text_rect(&output, label).unwrap().center();
            account_ui_click(&ctx, &mut app, size, &mut tick, position);
            assert!(app.double_click_to_play && !app.click_behavior_save_failed);
            account_ui_click(&ctx, &mut app, size, &mut tick, position);
            assert!(!app.double_click_to_play);
            app.settings_section = SettingsSection::General;
            app.settings_query = "double click".into();
            let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            assert!(account_ui_text_rect(&output, label).is_some());
            assert!(app.playing.is_none() && app.cache_pending.is_none());
        }
    }

    fn playlist_create_reply(
        owner: i64,
        result: Result<crate::web_audio::UserPlaylist, WebAudioError>,
    ) -> PlaylistCreateRequest {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(result).ok().unwrap();
        PlaylistCreateRequest {
            owner,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        }
    }

    #[test]
    fn playlist_creation_keeps_errors_editable_then_inserts_the_confirmed_playlist_without_interrupting_audio()
     {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.playlist_create_form = Some(PlaylistCreateForm {
            name: "New playlist".into(),
            focus_name: true,
            error: None,
        });
        let mut created = search_test_playlist(123);
        created.album.owner_id = 42;
        created.album.title = "New playlist".into();
        created.can_add_tracks = true;
        let track = page(1, &[71]).items.remove(0);
        app.playing = Some(track.clone());
        app.play_queue = Some(vec![track.clone()]);
        app.queue_origin = Some("library".into());
        app.playlist_create_request = Some(playlist_create_reply(42, Err(WebAudioError::Network)));
        app.poll_playlist_create(&ctx);
        let form = app.playlist_create_form.as_ref().unwrap();
        assert_eq!(form.name, "New playlist");
        assert!(matches!(form.error, Some(WebAudioError::Network)));
        assert!(app.playlist_items.is_empty() && app.playlist_create_request.is_none());
        for (owner, canceled) in [(43, false), (42, true)] {
            let request = playlist_create_reply(owner, Ok(created.clone()));
            request.canceled.store(canceled, Ordering::Release);
            app.playlist_create_request = Some(request);
            app.poll_playlist_create(&ctx);
            assert!(app.playlist_items.is_empty() && app.playlist_create_form.is_some());
        }
        let (old_sender, old_receiver) = mpsc::sync_channel(1);
        let old_cancel = Arc::new(AtomicBool::new(false));
        app.playlist_request = Some(PlaylistRequest {
            owner: 42,
            canceled: old_cancel.clone(),
            receiver: old_receiver,
        });
        app.playlist_create_request = Some(playlist_create_reply(42, Ok(created.clone())));
        app.poll_playlist_create(&ctx);
        assert!(app.playlist_create_form.is_none());
        assert!(old_cancel.load(Ordering::Acquire));
        assert!(old_sender.send(Ok(Vec::new())).is_err());
        assert_eq!(app.playlist_items[0].reference, created.album);
        assert_eq!(app.playlist_items[0].subtitle, created.byline);
        assert_eq!(app.editable_playlists[0], created.album);
        assert!(matches!(&app.page, MusicPage::Playlist(reference) if *reference == created.album));
        assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
        assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), track.key());
        assert_eq!(app.queue_origin.as_deref(), Some("library"));
        let request = playlist_create_reply(42, Ok(created));
        let canceled = request.canceled.clone();
        app.playlist_create_request = Some(request);
        app.reset();
        assert!(canceled.load(Ordering::Acquire));
        assert!(app.playlist_create_form.is_none() && app.playlist_create_request.is_none());
    }

    #[test]
    fn playlist_dialog_blocks_player_shortcuts_and_background_history() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.session.as_mut().unwrap().music = Some(WebAudioClient::synthetic());
        app.library.exhausted = true;
        app.playlists_requested = true;
        app.back_history.push(NavigationLocation {
            page: MusicPage::Home,
            settings: false,
            section: SettingsSection::default(),
            filter: String::new(),
        });
        let volume = app.player.snapshot().volume;
        let size = egui::vec2(1040.0, 720.0);
        let mut tick = 0;
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let header = account_ui_text_rect(&output, "Library").unwrap();
        account_ui_click(
            &ctx,
            &mut app,
            size,
            &mut tick,
            egui::pos2(188.0, header.center().y),
        );
        assert!(
            app.playlist_create_form.is_some(),
            "Sidebar plus did not open the form"
        );
        let opened = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        assert!(account_ui_text_rect(&opened, "New playlist").is_some());
        assert!(app.playlist_create_request.is_none());
        app.playlist_create_form.as_mut().unwrap().name = "Draft".into();
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut tick,
            vec![
                egui::Event::Key {
                    key: egui::Key::ArrowDown,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: egui::pos2(10.0, 10.0),
                    button: egui::PointerButton::Extra1,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(app.player.snapshot().volume, volume);
        assert!(app.page == MusicPage::Library && app.back_history.len() == 1);
        assert_eq!(app.playlist_create_form.as_ref().unwrap().name, "Draft");
    }

    pub(super) fn search_test_playlist(id: i64) -> crate::web_audio::UserPlaylist {
        crate::web_audio::UserPlaylist {
            release: Default::default(),
            kind: crate::web_audio::CollectionKind::Playlist,
            byline: String::new(),
            original: None,
            album: AlbumRef {
                owner_id: -42,
                id,
                title: format!("Result Playlist {id}"),
                access_key: Some("synthetic-search-access".into()),
                cover_url: None,
            },
            subtitle: "Native subtitle".into(),
            track_count: Some(12),
            can_add_tracks: false,
        }
    }

    fn search_test_results(ids: &[i64], next_offset: usize) -> crate::web_audio::SearchResults {
        crate::web_audio::SearchResults {
            album_kinds: Default::default(),
            tracks: page(ids.len(), ids).items,
            artists: Vec::new(),
            artist_images: HashMap::new(),
            albums: Vec::new(),
            playlists: Vec::new(),
            has_more: true,
            next_offset,
            more: Default::default(),
        }
    }

    fn search_test_reply<T>(
        query: &str,
        offset: usize,
        generation: u64,
        result: Result<T, WebAudioError>,
    ) -> SearchRequest<T> {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(result).ok().unwrap();
        SearchRequest {
            owner: 42,
            query: query.into(),
            offset,
            generation,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        }
    }

    fn chrome_commands(output: &egui::FullOutput) -> Vec<egui::ViewportCommand> {
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter(|command| {
                matches!(
                    command,
                    egui::ViewportCommand::StartDrag
                        | egui::ViewportCommand::BeginResize(_)
                        | egui::ViewportCommand::Minimized(_)
                        | egui::ViewportCommand::Maximized(_)
                        | egui::ViewportCommand::Close
                        | egui::ViewportCommand::Decorations(_)
                )
            })
            .cloned()
            .collect()
    }

    #[test]
    fn queued_launch_activation_waits_for_the_first_ui_frame_and_survives_window_recreation() {
        let contexts = [egui::Context::default(), egui::Context::default()];
        let mut app = account_ui_app(&contexts[0], Language::English);
        app.resume_position = Some(42.0);
        let activation = crate::single_instance::Activation::default();
        app.attach_instance(activation.clone());

        for (index, ctx) in contexts.iter().enumerate() {
            if index != 0 {
                app.prepare_reopened_window(ctx);
            }
            activation.request_for_test();
            let hidden = ctx.run_logic(&egui::RawInput::default(), |ctx| {
                app.poll_instance_activation(ctx);
            });
            assert!(
                hidden
                    .viewport_commands
                    .get(&egui::ViewportId::ROOT)
                    .is_none_or(|commands| !commands
                        .contains(&egui::ViewportCommand::Visible(true))
                        && !commands.contains(&egui::ViewportCommand::Focus))
            );

            let mut first_frame = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.label("Synthetic initial frame");
            });
            first_frame.textures_delta.clear();
            let shown = ctx.run_logic(&egui::RawInput::default(), |ctx| {
                app.poll_instance_activation(ctx);
            });
            let commands = &shown.viewport_commands[&egui::ViewportId::ROOT];
            assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
            assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
            assert!(commands.contains(&egui::ViewportCommand::Focus));
            assert!(!activation.take_pending());
            assert_eq!(app.resume_position, Some(42.0));
            assert_eq!(app.player.decoder_starts(), 0);
        }
    }

    fn custom_caption_glyphs(
        output: &egui::FullOutput,
        size: egui::Vec2,
    ) -> (egui::Rect, egui::Rect) {
        let shapes = account_ui_shapes(output);
        let minimize = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - 12.0).abs() < 0.1
                        && (rect.rect.height() - 1.8).abs() < 0.1
                        && rect.rect.top() < 50.0
                        && rect.rect.left() > size.x - 130.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("Custom minimize glyph");
        let maximize = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - 11.0).abs() < 0.1
                        && (rect.rect.height() - 11.0).abs() < 0.1
                        && rect.rect.top() < 50.0
                        && rect.rect.left() > size.x - 85.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("Custom maximize glyph");
        (minimize, maximize)
    }

    #[test]
    fn custom_caption_buttons_share_the_toolbar_to_the_right_of_the_avatar() {
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            app.system_titlebar = false;
            let mut tick = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            }
            let (minimize, maximize) = custom_caption_glyphs(&output, size);
            let avatar = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Circle(circle)
                        if circle.radius == 19.0 && circle.center.y < 50.0 =>
                    {
                        Some(circle.center)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(minimize.left() > avatar.x + 19.0);
            assert!((minimize.center().y - avatar.y).abs() < 0.5);
            assert!((maximize.center().x - minimize.center().x - 36.0).abs() < 0.5);
            assert!((maximize.center().y - avatar.y).abs() < 0.5);
            let header = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::background()
                            && rect.rect.top() == 0.0
                            && rect.rect.left() > 250.0
                            && rect.rect.width() > 400.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(
                header.height(),
                50.0,
                "Chrome must not introduce another row"
            );
            let pressed = account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut tick,
                seek_pointer(minimize.center(), true),
            );
            assert!(
                chrome_commands(&pressed).is_empty(),
                "Caption buttons must not start a background drag"
            );
            let released = account_ui_frame(
                &ctx,
                &mut app,
                size,
                &mut tick,
                seek_pointer(minimize.center(), false),
            );
            assert_eq!(
                chrome_commands(&released),
                [egui::ViewportCommand::Minimized(true)]
            );
        }
    }

    #[test]
    fn custom_header_drag_does_not_capture_search_or_home_clicks() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.system_titlebar = false;
        let size = egui::vec2(1040.0, 720.0);
        let mut tick = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        }
        let home = account_ui_text_rect(&output, "Home").unwrap().center();
        let pressed = account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(home, true));
        assert!(chrome_commands(&pressed).is_empty());
        account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(home, false));
        assert!(app.page == MusicPage::Home);
        let search = egui::pos2(400.0, 25.0);
        let pressed = account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(search, true));
        assert!(chrome_commands(&pressed).is_empty());
        account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(search, false));
        assert!(ctx.text_edit_focused());
        let search_rect = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::surface()
                        && rect.rect.top() < 50.0
                        && rect.rect.left() >= 252.0
                        && rect.rect.width() > 200.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("Global search frame");
        let hint = account_ui_text_rect(&output, "Tracks, artists, albums, playlists").unwrap();
        assert!(search_rect.right() - hint.right() > 18.0);
        let caption_gap = egui::pos2(search_rect.right() + 16.0, search_rect.center().y);
        let pressed = account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut tick,
            seek_pointer(caption_gap, true),
        );
        assert_eq!(
            chrome_commands(&pressed),
            [egui::ViewportCommand::StartDrag]
        );
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut tick,
            seek_pointer(caption_gap, false),
        );
        let blank = egui::pos2(120.0, 12.0);
        let pressed = account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(blank, true));
        assert_eq!(
            chrome_commands(&pressed),
            [egui::ViewportCommand::StartDrag]
        );
    }

    #[test]
    fn fullscreen_lyrics_keep_the_window_draggable_by_its_top() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.system_titlebar = false;
        app.lyrics.fullscreen = true;
        app.lyrics.open = true;
        app.lyrics.active = true;
        let size = egui::vec2(1120.0, 850.0);
        let mut tick = 0;
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
        let blank = egui::pos2(120.0, 12.0);
        let pressed = account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(blank, true));
        assert_eq!(
            chrome_commands(&pressed),
            [egui::ViewportCommand::StartDrag]
        );
        assert!(app.lyrics.fullscreen, "dragging leaves the lyrics open");
    }

    #[test]
    fn interface_settings_switch_window_decoration_live_and_preserve_playback() {
        for language in [Language::Russian, Language::English] {
            let mut ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            app.system_titlebar = false;
            app.settings_open = true;
            app.settings_section = SettingsSection::Interface;
            let playing = page(1, &[9]).items.remove(0);
            app.playing = Some(playing.clone());
            let size = egui::vec2(1040.0, 720.0);
            let mut tick = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            }
            custom_caption_glyphs(&output, size);
            let label = language.text("Системный заголовок окна", "System title bar");
            let point = account_ui_text_rect(&output, label).unwrap().center();
            account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(point, true));
            let released =
                account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(point, false));
            assert!(app.system_titlebar);
            assert_eq!(chrome_commands(&released), [egui::ViewportCommand::Close]);
            assert!(app.window_reopen_requested());
            let replacement = egui::Context::default();
            app.prepare_reopened_window(&replacement);
            ctx = replacement;
            tick = 0;
            assert!(!app.window_reopen_requested());
            output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
            assert!(!account_ui_shapes(&output).iter().any(|shape|matches!(shape,egui::Shape::Rect(rect)
                if (rect.rect.width()-12.0).abs()<0.1 && (rect.rect.height()-1.8).abs()<0.1 && rect.rect.top()<50.0)));
            let point = account_ui_text_rect(&output, label).unwrap().center();
            account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(point, true));
            let released =
                account_ui_frame(&ctx, &mut app, size, &mut tick, seek_pointer(point, false));
            assert!(!app.system_titlebar);
            assert_eq!(chrome_commands(&released), [egui::ViewportCommand::Close]);
            assert!(!app.titlebar_save_failed);
            assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
            assert!(app.playback_pending.is_none());
        }
    }

    #[test]
    fn window_recreation_retains_music_and_pending_requests_and_rebuilds_qr_textures() {
        let old = egui::Context::default();
        let mut app = account_ui_app(&old, Language::English);
        let (player, _receiver) = Player::test_paused(200, 73.875);
        app.player = player;
        let track = page(1, &[8]).items.remove(0);
        app.playing = Some(track.clone());
        app.library.tracks = vec![track.clone()];
        app.recent = vec![track.clone()];
        app.play_queue = Some(vec![track.clone()]);
        app.settings_open = true;
        app.settings_section = SettingsSection::Interface;
        app.search.input = "kept query".into();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.pending = Some(receiver);
        app.window_reopen = true;
        app.qr_open = true;
        app.qr_url = Some("https://vk.ru/qr?synthetic=1".into());
        app.qr_texture = qr_image(&old, app.qr_url.as_deref().unwrap());
        let replacement = egui::Context::default();
        app.prepare_reopened_window(&replacement);
        assert!(!app.window_reopen_requested());
        assert_eq!(app.player.snapshot().state, PlaybackState::Paused);
        assert_eq!(app.player.snapshot().position, 73.875);
        assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
        assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), track.key());
        assert_eq!(app.library.tracks[0].key(), track.key());
        assert!(app.settings_open && app.settings_section == SettingsSection::Interface);
        assert_eq!(app.search.input, "kept query");
        assert!(app.qr_open && app.qr_texture.is_some());
        let mut uploaded = replacement.tex_manager().write().take_delta();
        assert!(!uploaded.is_empty());
        uploaded.clear();
        // A reply in flight while the old window closed is still accepted.
        sender.send(Ok(Reply::NoSavedSession)).ok().unwrap();
        app.poll(&replacement);
        assert!(app.pending.is_none());
        drop(app);
        old.tex_manager().write().take_delta().clear();
        replacement.tex_manager().write().take_delta().clear();
    }

    fn settings_search_test_frame(
        ctx: &egui::Context,
        app: &mut MusicApp,
        frame: &mut u32,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        *frame += 1;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1040.0, 720.0),
                )),
                time: Some(f64::from(*frame) * 0.1),
                events,
                ..Default::default()
            },
            |ui| app.render(ui),
        );
        output.textures_delta.clear();
        output
    }

    #[test]
    fn settings_search_filters_all_sections_and_leaves_the_volume_keys_switch_editable() {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, language);
            app.settings_open = true;
            app.settings_section = SettingsSection::General;
            app.search.input = "music query stays here".into();
            let mut frame = 0;
            let mut output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
            for _ in 0..3 {
                output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
            }
            let heading =
                account_ui_text_rect(&output, language.text("Настройки", "Settings")).unwrap();
            let field = account_ui_text_rect(
                &output,
                language.text("Поиск по настройкам", "Search settings"),
            )
            .unwrap();
            assert!(heading.top() >= 60.0 && field.top() > heading.bottom());
            assert!(
                (8.0..=34.0).contains(&(field.top() - heading.bottom())),
                "The settings search should sit directly under the page heading: {heading:?}; {field:?}"
            );
            let point = field.center();
            settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(point, true));
            settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(point, false));
            output = settings_search_test_frame(
                &ctx,
                &mut app,
                &mut frame,
                vec![egui::Event::Text(
                    language.text("ГРОМКОСТЬ", "VoLuMe").into(),
                )],
            );
            assert_eq!(app.settings_query, language.text("ГРОМКОСТЬ", "VoLuMe"));
            assert_eq!(app.search.input, "music query stays here");
            assert!(app.settings_section == SettingsSection::General);
            let keys = language.text(
                "Изменение громкости с помощью Ctrl + мультимедийных клавиш",
                "Adjust the volume with Ctrl + media keys",
            );
            assert!(account_ui_text_rect(&output, keys).is_some());
            assert!(account_ui_text_rect(&output, language.text("Громкость", "Volume")).is_none());
            for label in [
                language.text("Язык интерфейса", "Interface language"),
                language.text("Системный заголовок окна", "System title bar"),
                language.text("Лимит аудиокэша", "Audio cache limit"),
                language.text(
                    "Треки, исполнители, альбомы, плейлисты",
                    "Tracks, artists, albums, playlists",
                ),
                "music query stays here",
            ] {
                assert!(
                    account_ui_text_rect(&output, label).is_none(),
                    "Unmatched or global search leaked: {label}"
                );
            }
            let point = account_ui_text_rect(&output, keys).unwrap().center();
            let volume = app.player.snapshot().volume;
            settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(point, true));
            settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(point, false));
            assert!(app.volume_keys_enabled && !app.volume_keys_save_failed);
            assert_eq!(app.player.snapshot().volume, volume);
            assert!(app.volume_save_at.is_none());
            assert!(
                app.workers.is_empty()
                    && app.search.results_request.is_none()
                    && app.search.hints_due.is_none()
            );
        }
    }

    #[test]
    fn clearing_settings_search_restores_the_selected_section_without_refreshing_cache_stats() {
        let directory = CacheScheduleDirectory::new();
        let cache = AudioCache::test_at(directory.0.join("audio"), 4096).unwrap();
        let initial = cache.stats();
        cache
            .write_range(&cache_schedule_key(9), 0, &[0; 64])
            .unwrap();
        assert!(cache.stats().used_bytes > initial.used_bytes);
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        app.audio_cache = Some(cache);
        app.cache_stats = Some(initial);
        app.settings_open = true;
        app.settings_section = SettingsSection::Interface;
        app.settings_query = "cache".into();
        app.search.input = "untouched music search".into();
        let mut frame = 0;
        let mut output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
        for _ in 0..3 {
            output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "Audio cache limit").is_some());
        assert!(account_ui_text_rect(&output, "System title bar").is_none());
        assert_eq!(
            app.cache_stats.as_ref().unwrap().used_bytes,
            initial.used_bytes
        );
        let heading = account_ui_text_rect(&output, "Settings").unwrap();
        let field = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::surface()
                        && (rect.rect.height() - 38.0).abs() < 0.5
                        && rect.rect.top() > heading.bottom()
                        && rect.rect.top() < heading.bottom() + 32.0
                        && rect.rect.width() > 400.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .unwrap();
        let clear = egui::pos2(field.right() - 24.0, field.center().y);
        settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(clear, true));
        settings_search_test_frame(&ctx, &mut app, &mut frame, seek_pointer(clear, false));
        assert!(app.settings_query.is_empty());
        output = settings_search_test_frame(&ctx, &mut app, &mut frame, Vec::new());
        assert!(account_ui_text_rect(&output, "System title bar").is_some());
        assert!(account_ui_text_rect(&output, "Audio cache limit").is_none());
        assert_eq!(app.search.input, "untouched music search");
        assert!(app.settings_section == SettingsSection::Interface);
        assert_eq!(
            app.cache_stats.as_ref().unwrap().used_bytes,
            initial.used_bytes
        );
        assert!(
            app.cache_pending.is_none() && app.workers.is_empty() && app.cache_save_at.is_none()
        );
    }

    #[test]
    fn shell_has_full_height_navigation_compact_toolbar_and_only_player_separator() {
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let shapes = account_ui_shapes(&output);
            let player = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::surface()
                            && (rect.rect.width() - size.x).abs() < 0.5
                            && (rect.rect.bottom() - size.y).abs() < 0.5 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .unwrap();
            let sidebar = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::surface()
                            && rect.rect.left() == 0.0
                            && rect.rect.top() == 0.0
                            && (rect.rect.width() - 252.0).abs() < 1.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Navigation must reach the top edge");
            assert!((sidebar.bottom() - player.top()).abs() < 2.0);
            let header = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::background()
                            && rect.rect.top() == 0.0
                            && (rect.rect.left() - 252.0).abs() < 1.0
                            && rect.rect.width() > 400.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Toolbar must start to the right of navigation");
            assert!(header.height() <= 52.0);
            for caption in ["VK", "FAST", "prototype 0.1", "MUSIC"] {
                assert!(account_ui_text_rect(&output, caption).is_none());
            }
            let fields = shapes.iter().filter(|shape| matches!(shape,egui::Shape::Text(text) if text.galley.text()=="Tracks, artists, albums, playlists")).count();
            assert_eq!(fields, 1);
            let field = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::surface()
                            && rect.rect.width() > 200.0
                            && header.contains_rect(rect.rect) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Global search frame");
            let settings = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if (rect.rect.width() - 38.0).abs() < 0.5
                            && (rect.rect.height() - 38.0).abs() < 0.5
                            && header.contains_rect(rect.rect) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Settings button");
            let avatar = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Circle(circle)
                        if circle.radius == 19.0
                            && circle.center.x > size.x - 50.0
                            && header.contains(circle.center) =>
                    {
                        Some(circle.center)
                    }
                    _ => None,
                })
                .expect("Account avatar");
            assert!((field.height() - settings.height()).abs() < 0.5);
            assert!(
                (field.center().y - settings.center().y).abs() < 0.5
                    && (field.center().y - avatar.y).abs() < 0.5
            );
            let separators: Vec<_> = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::LineSegment { points, stroke }
                        if stroke.width > 0.0 && points[0].distance(points[1]) > 200.0 =>
                    {
                        Some(*points)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                separators.len(),
                1,
                "Only the player separator should remain: {separators:?}"
            );
            assert!((separators[0][0].y - player.top()).abs() < 2.0);
        }
    }

    #[test]
    fn toolbar_search_works_from_library_and_keeps_focus_queue_and_return_location() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.tracks = page(2, &[1, 2]).items;
        app.library.exhausted = true;
        app.filter = "library filter".into();
        app.play_queue = Some(page(1, &[99]).items);
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let input = account_ui_text_rect(&output, "Tracks, artists, albums, playlists").unwrap();
        assert!(input.center().y < 50.0);
        account_ui_click(&ctx, &mut app, size, &mut frame, input.center());
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::Text("nor".into())],
        );
        // Typing stays on the page: suggestions show in the popup.
        assert!(app.page == MusicPage::Library);
        assert!(app.search_popup_shown());
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::Text("t".into())],
        );
        assert_eq!(app.search.input, "nort");
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(matches!(&app.page,MusicPage::Search(query) if query=="nort"));
        assert_eq!(app.library.tracks.len(), 2);
        assert_eq!(app.play_queue.as_ref().unwrap()[0].id, 99);
        app.go_back(&ctx);
        assert!(app.page == MusicPage::Library);
        assert_eq!(app.filter, "library filter");
    }

    #[test]
    fn search_defaults_to_all_and_category_content_starts_next_to_the_pills() {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.language = language;
            assert!(app.search.category == SearchCategory::All);
            app.page = MusicPage::Search("query".into());
            app.search.input = "query".into();
            app.search.results_query = "query".into();
            let mut results = search_test_results(&[1, 2, 3], 100);
            for (index, track) in results.tracks.iter_mut().enumerate() {
                track.title = format!("Result track {}", index + 1);
            }
            results.artists = vec![ArtistRef {
                id: "result-artist".into(),
                name: "Result Artist".into(),
            }];
            results.albums = vec![AlbumRef {
                id: 9,
                owner_id: -42,
                title: "Result Album".into(),
                access_key: None,
                cover_url: None,
            }];
            results.playlists = vec![search_test_playlist(7)];
            results.has_more = false;
            app.search.results = Some(Arc::new(results));
            let size = egui::vec2(1040.0, 1000.0);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            for name in [
                "Result Artist",
                "Result Album",
                "Result Playlist 7",
                "Result track 1",
            ] {
                assert!(account_ui_text_rect(&output, name).is_some());
            }
            let captions = [
                language.text("Всё", "All"),
                language.text("Треки", "Tracks"),
                language.text("Исполнители", "Artists"),
                language.text("Альбомы", "Albums"),
                language.text("Плейлисты", "Playlists"),
            ];
            for (category, caption, height) in [
                (SearchCategory::Tracks, captions[1], 54.0),
                (SearchCategory::Artists, captions[2], 64.0),
                (SearchCategory::Albums, captions[3], 64.0),
                (SearchCategory::Playlists, captions[4], 64.0),
            ] {
                let target = account_ui_text_rect(&output, caption).unwrap().center();
                account_ui_click(&ctx, &mut app, size, &mut frame, target);
                assert!(app.search.category == category);
                for _ in 0..4 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let shapes = account_ui_shapes(&output);
                for caption in &captions[1..] {
                    assert_eq!(shapes.iter().filter(|shape|matches!(shape,egui::Shape::Text(text) if text.galley.text()==*caption)).count(),1,"Category heading was repeated for {caption}");
                }
                let pills_bottom = captions
                    .iter()
                    .map(|caption| account_ui_text_rect(&output, caption).unwrap().bottom())
                    .fold(0.0, f32::max);
                let first = shapes
                    .iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if (rect.rect.height() - height).abs() < 0.5
                                && rect.rect.left() >= 252.0
                                && rect.rect.top() > pills_bottom
                                && rect.rect.width() > 150.0 =>
                        {
                            Some(rect.rect.top())
                        }
                        _ => None,
                    })
                    .min_by(f32::total_cmp)
                    .unwrap();
                let selected_text = account_ui_text_rect(&output, caption).unwrap();
                let pill = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.fill == theme::selected()
                                && rect.rect.contains(selected_text.center()) =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Selected category pill");
                let search = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.fill == theme::surface()
                                && rect.rect.top() < 52.0
                                && rect.rect.left() >= 252.0
                                && rect.rect.width() > 200.0 =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Global search field");
                let before = pill.top() - search.bottom();
                let after = first - pill.bottom();
                assert!(
                    (after - before).abs() < 1.0,
                    "Category gaps differ: search-to-pill={before}, pill-to-content={after}"
                );
            }
            app.submit_search(&ctx, "another query".into());
            assert!(app.search.category == SearchCategory::All);
        }
    }

    #[test]
    fn search_playlists_open_the_exact_playlist_from_all_and_its_own_tab_without_changing_playback()
    {
        for category in [SearchCategory::All, SearchCategory::Playlists] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.page = MusicPage::Search("query".into());
            app.search.input = "query".into();
            app.search.results_query = "query".into();
            app.search.category = category;
            let playlist = search_test_playlist(17);
            let reference = playlist.album.clone();
            let mut results = search_test_results(&[], 0);
            results.playlists = vec![playlist];
            results.has_more = false;
            app.search.results = Some(Arc::new(results));
            let playing = page(1, &[99]).items.remove(0);
            app.playing = Some(playing.clone());
            app.play_queue = Some(vec![playing.clone()]);
            let size = egui::vec2(1040.0, 720.0);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            assert!(account_ui_text_rect(&output, "No results found.").is_none());
            let title = account_ui_text_rect(&output, &reference.title).unwrap();
            account_ui_click(&ctx, &mut app, size, &mut frame, title.center());
            assert!(matches!(&app.page,MusicPage::Playlist(found) if *found==reference));
            assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
            assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), playing.key());
            assert!(app.playback_pending.is_none());
            assert!(!app.back_history.is_empty());
        }
    }

    #[test]
    fn search_tabs_show_every_result_and_page_on_like_vks_show_all() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.page = MusicPage::Search("query".into());
        app.search.input = "query".into();
        app.search.results_query = "query".into();
        app.search.category = SearchCategory::Albums;
        let album = |id: i64| AlbumRef {
            id,
            owner_id: -2000,
            title: format!("Release {id}"),
            access_key: None,
            cover_url: None,
        };
        let mut results = search_test_results(&[], 0);
        results.has_more = false;
        results.albums = (1..=9).map(album).collect();
        app.search.results = Some(Arc::new(results));
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        // The tab shows all nine, not the overview's six.
        assert!(account_ui_text_rect(&output, "Release 9").is_some());
        assert!(account_ui_text_rect(&output, "Could not load more.").is_none());
        // A page that fails waits for Retry instead of asking again.
        app.search.more_kind = Some(crate::web_audio::SearchKind::Albums);
        app.search.more_request = Some(search_test_reply(
            "query",
            0,
            app.search.generation,
            Err(WebAudioError::Network),
        ));
        app.poll_search(&ctx);
        assert_eq!(
            app.search.more_failed,
            Some(crate::web_audio::SearchKind::Albums)
        );
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(account_ui_text_rect(&output, "Could not load more.").is_some());
        assert!(app.search.more_request.is_none());

        // A page that arrives joins the tab without repeats.
        app.search.more_failed = None;
        app.search.more_request = Some(search_test_reply(
            "query",
            0,
            app.search.generation,
            Ok((
                crate::web_audio::SearchKind::Albums,
                crate::web_audio::SearchMore {
                    albums: vec![album(9), album(10), album(11)],
                    next: None,
                    ..Default::default()
                },
            )),
        ));
        app.poll_search(&ctx);
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let results = app.search.results.as_ref().unwrap();
        assert_eq!(results.albums.len(), 11);
        assert_eq!(
            *results.more.cursor(crate::web_audio::SearchKind::Albums),
            crate::web_audio::SearchCursor::Done
        );
        assert!(account_ui_text_rect(&output, "Release 11").is_some());
        // Nothing more to ask for: no request and no failure.
        assert!(app.search.more_request.is_none() && app.search.more_failed.is_none());
        // The overview keeps its preview of six.
        app.search.category = SearchCategory::All;
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(account_ui_text_rect(&output, "Release 6").is_some());
        assert!(account_ui_text_rect(&output, "Release 7").is_none());
    }

    #[test]
    fn singles_and_eps_are_named_so_on_their_page_and_in_search() {
        use crate::artist_releases::Kind;
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = |id: i64| AlbumRef {
            id,
            owner_id: -2000,
            title: format!("Release {id}"),
            access_key: None,
            cover_url: None,
        };
        // Search tab cards say what each release is.
        app.page = MusicPage::Search("query".into());
        app.search.input = "query".into();
        app.search.results_query = "query".into();
        app.search.category = SearchCategory::Albums;
        let mut results = search_test_results(&[], 0);
        results.has_more = false;
        results.albums = vec![album(1), album(2), album(3)];
        results.album_kinds = HashMap::from([((-2000, 2), Kind::Single), ((-2000, 3), Kind::Ep)]);
        app.search.results = Some(Arc::new(results));
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for caption in ["Album", "Single", "EP"] {
            assert!(
                account_ui_text_rect(&output, caption).is_some(),
                "{caption}"
            );
        }
        // The release's page names its kind, from the page or, while it loads,
        // from what the search already said.
        for (id, data, kicker) in [
            (2, Kind::Unknown, "SINGLE"),
            (3, Kind::Ep, "EP"),
            (1, Kind::Unknown, "ALBUM"),
        ] {
            app.page = MusicPage::Album(album(id));
            let key = app.page.detail_key().unwrap();
            app.details.insert(
                key,
                Arc::new(DetailPage::Album(crate::web_audio::AlbumPage {
                    kind: data,
                    album: album(id),
                    artists: Vec::new(),
                    year: Some(2025),
                    description: None,
                    creator: None,
                    tracks: page(1, &[id]).items,
                    total_tracks: Some(1),
                    stats: Default::default(),
                })),
            );
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            assert!(account_ui_text_rect(&output, kicker).is_some(), "{kicker}");
        }
    }

    #[test]
    fn a_short_search_page_says_it_is_searching_and_a_full_one_does_not() {
        for (albums, short) in [(2, true), (90, false)] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.page = MusicPage::Search("query".into());
            app.search.input = "query".into();
            app.search.results_query = "query".into();
            app.search.category = SearchCategory::Albums;
            let mut results = search_test_results(&[], 0);
            results.has_more = false;
            results.albums = (1..=albums)
                .map(|id| AlbumRef {
                    id,
                    owner_id: -2000,
                    title: format!("Release {id}"),
                    access_key: None,
                    cover_url: None,
                })
                .collect();
            app.search.results = Some(Arc::new(results));
            // The next page is on its way.
            let (_sender, receiver) = mpsc::sync_channel(1);
            app.search.more_request = Some(SearchRequest {
                owner: 42,
                query: "query".into(),
                offset: 0,
                generation: app.search.generation,
                canceled: Arc::new(AtomicBool::new(false)),
                receiver,
            });
            let size = egui::vec2(1040.0, 720.0);
            let mut frame = 0;
            account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            assert_eq!(
                account_ui_text_rect(&output, "Searching music…").is_some(),
                short,
                "{albums} albums"
            );
            assert!(app.search.more_request.is_some());
        }
    }

    #[test]
    fn search_swipe_is_clipped_to_results_and_does_not_expand_the_page_sideways() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.page = MusicPage::Search("query".into());
        app.search.input = "query".into();
        app.search.results_query = "query".into();
        let mut results = search_test_results(&[1, 2], 100);
        results.tracks[0].title = "Swipe row".into();
        results.artists = vec![ArtistRef {
            id: "swipe-artist".into(),
            name: "Swipe Artist".into(),
        }];
        results.has_more = false;
        app.search.results = Some(Arc::new(results));
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let tabs = account_ui_text_rect(&output, "Artists").unwrap();
        account_ui_click(&ctx, &mut app, size, &mut frame, tabs.center());
        output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let moving = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == "Swipe row"
                        || text.galley.text() == "Swipe Artist" =>
                {
                    Some((shape.clip_rect, text.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!moving.is_empty());
        for (clip, rect) in moving {
            let visible = clip.intersect(rect);
            if visible.is_positive() {
                assert!(visible.left() >= 260.0 && visible.right() <= size.x - 8.0);
            }
        }
        assert!(app.playing.is_none() && app.playback_pending.is_none());
        for _ in 0..4 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "Swipe Artist").is_some());
        assert!(account_ui_text_rect(&output, "Swipe row").is_none());
    }

    #[test]
    fn search_is_the_second_tab_and_popular_queries_form_a_vertical_list() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.open_search(&ctx, None);
        app.search.popular = vec![
            "First popular query".into(),
            "Second popular query".into(),
            "Third popular query".into(),
        ];
        app.search.popular_requested = true;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let home = account_ui_text_rect(&output, "Home").unwrap();
        let search = account_ui_text_rect(&output, "Search").unwrap();
        let library = account_ui_text_rect(&output, "My music").unwrap();
        assert!(home.top() < search.top() && search.top() < library.top());
        let mut previous: Option<egui::Rect> = None;
        for query in &app.search.popular {
            let rect = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == query => {
                        Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                    }
                    _ => None,
                })
                .unwrap();
            if let Some(previous) = previous {
                assert!(
                    (rect.left() - previous.left()).abs() < 0.5 && rect.top() > previous.bottom()
                );
            }
            previous = Some(rect);
        }
        let second = account_ui_text_rect(&output, "Second popular query")
            .unwrap()
            .center();
        account_ui_click(&ctx, &mut app, size, &mut frame, second);
        assert_eq!(app.search.input, "Second popular query");
        assert!(matches!(&app.page, MusicPage::Search(query) if query == "Second popular query"));
        assert!(app.playing.is_none());
    }

    #[test]
    fn popular_searches_sit_as_far_below_recent_ones_as_recent_ones_below_search() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.open_search(&ctx, None);
        app.search.popular = vec!["Popular query".into()];
        app.search.popular_requested = true;
        app.search.history_owner = Some(42);
        app.search.history = vec!["Older search".into(), "Oldest search".into()];
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let shapes = account_ui_shapes(&output);
        let text = |label: &str| {
            shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .unwrap()
        };
        // The search field and the last recent search: rounded boxes
        // around their texts.
        let around = |inner: egui::Rect| {
            shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.contains_rect(inner) && rect.rect.height() >= 30.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .min_by(|a, b| a.area().total_cmp(&b.area()))
                .unwrap()
        };
        let field = around(text("Tracks, artists, albums, playlists"));
        let last = around(text("Oldest search"));
        let above_recent = text("Recent searches").top() - field.bottom();
        let above_popular = text("Popular searches").top() - last.bottom();
        assert!(
            (above_recent - above_popular).abs() < 0.5,
            "{above_recent} above recent, {above_popular} above popular"
        );
    }

    #[test]
    fn recent_searches_sit_above_popular_ones_and_either_list_can_be_turned_off() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.demo = false;
        app.open_search(&ctx, None);
        app.search.popular = vec!["Popular query".into()];
        app.search.popular_requested = true;
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        app.poll_search(&ctx);
        assert_eq!(
            app.search.history_owner,
            Some(42),
            "the account's history is read"
        );
        app.search.history = vec!["Older search".into(), "Oldest search".into()];
        app.submit_search(&ctx, "  New search ".into());
        assert_eq!(
            app.search.history,
            ["New search", "Older search", "Oldest search"]
        );
        app.submit_search(&ctx, String::new());
        account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        let recent = account_ui_text_rect(&output, "Recent searches").unwrap();
        let newest = account_ui_text_rect(&output, "New search").unwrap();
        let popular = account_ui_text_rect(&output, "Popular searches").unwrap();
        let older = account_ui_text_rect(&output, "Oldest search").unwrap();
        assert!(recent.bottom() < newest.top() && older.bottom() < popular.top());

        // A search picked from the history moves to its front.
        account_ui_click(&ctx, &mut app, size, &mut frame, older.center());
        assert!(matches!(&app.page, MusicPage::Search(query) if query == "Oldest search"));
        assert_eq!(app.search.history[0], "Oldest search");
        app.forget_search(Some("older SEARCH"));
        assert_eq!(app.search.history, ["Oldest search", "New search"]);

        // History off: nothing kept or shown, and searches are not recorded.
        app.set_search_lists(false, true);
        assert!(app.search.history.is_empty());
        app.submit_search(&ctx, "Private search".into());
        assert!(app.search.history.is_empty());

        // Both off: the empty page asks VK for nothing and says what to do.
        app.set_search_lists(false, false);
        app.search.popular_requested = false;
        app.submit_search(&ctx, String::new());
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(!app.search.popular_requested);
        assert!(account_ui_text_rect(&output, "Popular searches").is_none());
        assert!(account_ui_text_rect(&output, "Type a search to find music.").is_some());
    }

    #[test]
    fn search_keyboard_selects_the_hint_before_enter_and_cancels_old_requests_on_edit() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.open_search(&ctx, None);
        let size = egui::vec2(1040.0, 720.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let input = account_ui_text_rect(&output, "Tracks, artists, albums, playlists")
            .unwrap()
            .center();
        account_ui_click(&ctx, &mut app, size, &mut frame, input);
        let old = search_test_reply("old", 0, app.search.generation, Ok(vec!["stale".into()]));
        let canceled = old.canceled.clone();
        app.search.hints_request = Some(old);
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![egui::Event::Text("nor".into())],
        );
        assert!(canceled.load(Ordering::Acquire));
        assert_eq!(app.search.input, "nor");
        app.search.hints = vec!["nortmirage".into(), "north".into()];
        app.search.hints_for = "nor".into();
        let key = |key| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![key(egui::Key::ArrowDown)],
        );
        assert_eq!(app.search.selected_hint, Some(0));
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            vec![key(egui::Key::Enter)],
        );
        assert_eq!(app.search.input, "nortmirage");
        assert!(matches!(&app.page, MusicPage::Search(query) if query == "nortmirage"));
    }

    #[test]
    fn search_pagination_keeps_the_library_and_playing_queue_and_rejects_stale_replies() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.tracks = page(1, &[99]).items;
        app.search.input = "test".into();
        app.search.results_query = "test".into();
        app.page = MusicPage::Search("test".into());
        let mut initial = search_test_results(&[1, 2], 100);
        initial.artists.push(ArtistRef {
            id: "canonical".into(),
            name: "Artist".into(),
        });
        initial.playlists.push(search_test_playlist(7));
        app.search.results = Some(Arc::new(initial));
        app.play_queue = Some(page(1, &[1]).items);
        app.search.results_request = Some(search_test_reply(
            "test",
            100,
            0,
            Ok(search_test_results(&[2, 3], 200)),
        ));
        app.poll_search(&ctx);
        let results = app.search.results.as_ref().unwrap();
        assert_eq!(
            results.tracks.iter().map(Track::key).collect::<Vec<_>>(),
            [(1, 1), (1, 2), (1, 3)]
        );
        assert_eq!(results.artists.len(), 1);
        assert_eq!(results.playlists.len(), 1);
        assert_eq!(results.playlists[0].album, search_test_playlist(7).album);
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 1);
        assert_eq!(app.library.tracks[0].id, 99);
        app.search.results_request = Some(search_test_reply(
            "test",
            200,
            0,
            Ok(search_test_results(&[1, 2, 3], 300)),
        ));
        app.poll_search(&ctx);
        assert!(!app.search.results.as_ref().unwrap().has_more);
        app.search.results_request =
            Some(search_test_reply("test", 0, 0, Err(WebAudioError::Network)));
        app.poll_search(&ctx);
        assert_eq!(app.search.failed_offset, 0);
        app.search.results_request = Some(search_test_reply(
            "test",
            100,
            0,
            Err(WebAudioError::Timeout),
        ));
        app.poll_search(&ctx);
        assert_eq!(app.search.failed_offset, 100);
        app.search.generation = 1;
        app.search.results_request = Some(search_test_reply(
            "test",
            0,
            0,
            Ok(search_test_results(&[8], 100)),
        ));
        app.poll_search(&ctx);
        assert_eq!(app.search.results.as_ref().unwrap().tracks.len(), 3);
        app.search.input = "new draft".into();
        app.search.edit();
        assert!(
            app.view_tracks().is_empty(),
            "Hidden old results must not start via the player"
        );
    }

    #[test]
    fn search_history_restores_the_query_and_cached_results_without_changing_playback() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let results = Arc::new(search_test_results(&[1, 2], 100));
        app.search.cache.insert("test".into(), results.clone());
        app.open_search(&ctx, Some("test".into()));
        app.play_queue = Some(page(1, &[99]).items);
        app.navigate_music(
            &ctx,
            MusicPage::Artist(ArtistRef {
                id: "canonical".into(),
                name: "Artist".into(),
            }),
        );
        app.search.input = "draft".into();
        app.search.edit();
        app.go_back(&ctx);
        assert_eq!(app.search.input, "test");
        assert!(Arc::ptr_eq(app.search.results.as_ref().unwrap(), &results));
        assert_eq!(app.play_queue.as_ref().unwrap()[0].id, 99);
        assert!(app.workers.is_empty());
    }

    #[test]
    fn search_waits_for_verified_bootstrap_and_debounces_typing_without_a_poll_loop() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.page = MusicPage::Search(String::new());
        app.search.input = "nor".into();
        app.drive_search(&ctx);
        assert!(app.search.hints_due.is_none());
        let client = WebAudioClient::synthetic();
        app.session.as_mut().unwrap().music = Some(client);
        app.library.offset = 100;
        let before = Instant::now();
        app.drive_search(&ctx);
        let deadline = app.search.hints_due.unwrap();
        assert!(deadline >= before + Duration::from_millis(250));
        app.drive_search(&ctx);
        assert_eq!(app.search.hints_due, Some(deadline));
        app.search.input = "north".into();
        app.search.edit();
        assert!(app.search.hints_due.is_none());
        assert!(app.workers.is_empty());
        app.reset();
        assert!(app.search.input.is_empty() && app.search.cache.is_empty());
    }

    #[test]
    fn playlists_open_their_own_page_without_replacing_the_playing_queue() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.session.as_mut().unwrap().music = Some(WebAudioClient::synthetic());
        let reference = AlbumRef {
            owner_id: -99,
            id: 7,
            title: "Road playlist".into(),
            access_key: Some("synthetic-playlist-access-key".into()),
            cover_url: None,
        };
        let key = MusicPage::Playlist(reference.clone()).detail_key().unwrap();
        assert_ne!(
            key,
            MusicPage::Album(reference.clone()).detail_key().unwrap()
        );
        app.details.insert(
            key.clone(),
            Arc::new(DetailPage::Playlist(crate::web_audio::AlbumPage {
                kind: Default::default(),
                album: reference.clone(),
                artists: Vec::new(),
                year: None,
                description: Some("Hand picked tracks".into()),
                creator: Some(crate::web_audio::PlaylistCreator {
                    owner_id: -99,
                    name: "Creator group".into(),
                }),
                tracks: page(2, &[1, 2])
                    .items
                    .into_iter()
                    .map(|mut track| {
                        track.title = format!("Playlist track {}", track.id);
                        track
                    })
                    .collect(),
                total_tracks: None,
                stats: crate::web_audio::AlbumStats {
                    plays: Some(861),
                    created_at: Some(1785426660),
                    updated_at: Some(1785426660),
                },
            })),
        );
        app.playlist_items = vec![playlist_ui::PlaylistItem {
            release: Default::default(),
            kind: crate::web_audio::CollectionKind::Playlist,
            reference: reference.clone(),
            subtitle: "Personal selection".into(),
            can_edit: false,
            pinned: false,
        }];
        app.playlists_requested = true;
        app.library.tracks = page(1, &[99]).items;
        app.library.exhausted = true;
        app.play_queue = Some(page(1, &[88]).items);
        app.playing = app.play_queue.as_ref().unwrap().first().cloned();
        let size = egui::vec2(1040.0, 900.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let library = account_ui_text_rect(&output, "My music").unwrap();
        let playlists = account_ui_text_rect(&output, "Library").unwrap();
        let divider = account_ui_shapes(&output)
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.width == 1.0
                        && points[0].y > library.bottom()
                        && points[0].y < playlists.top()
                        && points[1].x < 252.0 =>
                {
                    Some(*points)
                }
                _ => None,
            })
            .expect("Inset divider after My music");
        assert!(divider[0].x > 18.0 && divider[1].x < 234.0);
        assert!(
            playlists.top() - divider[0].y < 20.0,
            "Playlist heading should stay near the divider"
        );
        let target = account_ui_text_rect(&output, "Road playlist")
            .unwrap()
            .center();
        account_ui_click(&ctx, &mut app, size, &mut frame, target);
        assert!(matches!(&app.page, MusicPage::Playlist(playlist) if *playlist == reference));
        assert_eq!(app.view_queue_origin(), key);
        assert_eq!(
            app.view_tracks()
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(app.playing.as_ref().unwrap().id, 88);
        assert_eq!(app.play_queue.as_ref().unwrap()[0].id, 88);
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "PLAYLIST").is_some());
        let description = account_ui_text_rect(&output, "Hand picked tracks").unwrap();
        // "ALBUM" only names the track column, never the playlist itself.
        assert!(
            account_ui_shapes(&output)
                .into_iter()
                .all(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == "ALBUM" => {
                        text.visual_bounding_rect().top() > description.bottom()
                    }
                    _ => true,
                })
        );
        let heading = account_ui_text_rect(&output, "Tracks").unwrap();
        let first = account_ui_text_rect(&output, &app.view_tracks()[0].title).unwrap();
        let last = account_ui_text_rect(&output, &app.view_tracks()[1].title).unwrap();
        let plays = account_ui_text_rect(&output, "861 plays").unwrap();
        assert!(description.bottom() < heading.top() && heading.bottom() < first.top());
        assert!(plays.top() > last.bottom());
        for prefix in ["created ", "updated "] {
            assert!(account_ui_shapes(&output).iter().any(|shape| matches!(shape,egui::Shape::Text(text) if text.galley.text().starts_with(prefix))));
        }
        let creator = account_ui_text_rect(&output, "Creator group")
            .unwrap()
            .center();
        let publisher = crate::web_audio::PlaylistCreator {
            owner_id: -99,
            name: "Creator group".into(),
        };
        app.details.insert(
            MusicPage::Owner(publisher.clone()).detail_key().unwrap(),
            Arc::new(DetailPage::Owner(crate::web_audio::OwnerPage {
                creator: publisher.clone(),
                image_url: None,
                description: None,
                closed: None,
                playlists: Vec::new(),
                total: Some(0),
                offset: 0,
                next_offset: None,
                playlists_error: None,
                retry_offset: None,
                tracks: Vec::new(),
                track_total: None,
                tracks_error: None,
            })),
        );
        account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            seek_pointer(creator, true),
        );
        let released = account_ui_frame(
            &ctx,
            &mut app,
            size,
            &mut frame,
            seek_pointer(creator, false),
        );
        assert!(released.platform_output.commands.is_empty());
        assert!(app.page == MusicPage::Owner(publisher));
        assert_eq!(app.playing.as_ref().unwrap().id, 88);
        app.go_back(&ctx);
        assert!(matches!(&app.page, MusicPage::Playlist(found) if *found==reference));
        app.prepare_view_queue();
        assert_eq!(
            app.play_queue
                .as_ref()
                .unwrap()
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(app.library.tracks[0].id, 99);
        app.reset();
        let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        assert!(account_ui_text_rect(&output, "Library").is_none());
        assert!(account_ui_text_rect(&output, "Road playlist").is_none());
    }

    #[test]
    fn playlist_replies_are_account_bound_cancelable_and_not_retried_every_frame() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let reference = AlbumRef {
            owner_id: -99,
            id: 7,
            title: "Saved playlist".into(),
            access_key: None,
            cover_url: None,
        };
        let response = || {
            vec![crate::web_audio::UserPlaylist {
                release: Default::default(),
                kind: crate::web_audio::CollectionKind::Playlist,
                byline: String::new(),
                original: None,
                album: reference.clone(),
                subtitle: "Selection".into(),
                track_count: Some(2),
                can_add_tracks: false,
            }]
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        app.playlists_requested = true;
        app.playlist_request = Some(PlaylistRequest {
            owner: 42,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
        assert!(sender.send(Ok(response())).is_ok());
        app.poll_playlists(&ctx);
        assert_eq!(app.playlist_items[0].reference, reference);
        assert!(app.playlists_requested && app.playlist_request.is_none());
        app.poll_playlists(&ctx);
        assert!(app.workers.is_empty());
        app.playlist_items.clear();
        for (owner, canceled) in [(43, false), (42, true)] {
            let (sender, receiver) = mpsc::sync_channel(1);
            app.playlist_request = Some(PlaylistRequest {
                owner,
                canceled: Arc::new(AtomicBool::new(canceled)),
                receiver,
            });
            assert!(sender.send(Ok(response())).is_ok());
            app.poll_playlists(&ctx);
            assert!(app.playlist_items.is_empty());
        }
        let canceled = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::sync_channel(1);
        app.playlist_request = Some(PlaylistRequest {
            owner: 42,
            canceled: canceled.clone(),
            receiver,
        });
        app.playlist_error = Some(WebAudioError::Network);
        app.reset();
        assert!(canceled.load(Ordering::Acquire));
        assert!(sender.send(Ok(response())).is_err());
        assert!(!app.playlists_requested && app.playlist_error.is_none());
        app.poll_playlists(&ctx);
        assert!(app.playlist_items.is_empty());
    }

    #[test]
    fn playlists_wait_for_the_verified_library_before_starting_a_request() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.session.as_mut().unwrap().music = Some(WebAudioClient::synthetic());
        app.library.tracks = page(1, &[1]).items;
        assert!(
            !app.playlist_ready(),
            "Cached rows alone are not a verified bootstrap"
        );
        app.load_playlists(&ctx, false);
        assert!(
            !app.playlists_requested && app.playlist_request.is_none() && app.workers.is_empty()
        );
        app.library.offset = 100;
        assert!(app.playlist_ready());
        app.library.offset = 0;
        app.library.exhausted = true;
        assert!(
            app.playlist_ready(),
            "A verified empty library may still have playlists"
        );
        app.playlists_requested = true;
        app.load_playlists(&ctx, false);
        assert!(app.playlist_request.is_none() && app.workers.is_empty());
        app.session = None;
        assert!(!app.playlist_ready());
    }

    #[test]
    fn release_information_is_below_tracks_and_only_on_release_pages() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let album = AlbumRef {
            owner_id: -42,
            id: 7,
            title: "Release".into(),
            access_key: None,
            cover_url: None,
        };
        let artist = ArtistRef {
            id: "canonical".into(),
            name: "Artist".into(),
        };
        let mut tracks = page(3, &[1, 2, 3]).items;
        for (index, duration) in [114, 121, 142].into_iter().enumerate() {
            tracks[index].duration = duration;
            tracks[index].title = format!("Album track {}", index + 1);
        }
        app.details.insert(
            MusicPage::Album(album.clone()).detail_key().unwrap(),
            Arc::new(DetailPage::Album(crate::web_audio::AlbumPage {
                kind: Default::default(),
                album: album.clone(),
                artists: vec![artist.clone()],
                year: Some(2026),
                description: None,
                creator: None,
                tracks: tracks.clone(),
                total_tracks: None,
                stats: crate::web_audio::AlbumStats {
                    plays: Some(861),
                    created_at: Some(1785426660),
                    updated_at: Some(1785426660),
                },
            })),
        );
        app.details.insert(
            MusicPage::Artist(artist.clone()).detail_key().unwrap(),
            Arc::new(DetailPage::Artist(crate::web_audio::ArtistPage {
                artist: artist.clone(),
                image_url: None,
                tracks: tracks.clone(),
                popular_source: Default::default(),
                latest_releases: Vec::new(),
                discography: Vec::new(),
                releases_error: None,
                releases_pending: false,
                related: Vec::new(),
                featuring: Vec::new(),
            })),
        );
        app.navigate_music(&ctx, MusicPage::Album(album));
        let size = egui::vec2(1040.0, 1100.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let last_track = account_ui_text_rect(&output, "Album track 3").unwrap();
        let summary = account_ui_text_rect(&output, "3 tracks").unwrap();
        assert!(summary.top() > last_track.bottom());
        assert!(account_ui_text_rect(&output, "6 minutes 17 seconds").is_some());
        assert!(account_ui_text_rect(&output, "861 plays").is_some());
        for prefix in ["created ", "updated "] {
            assert!(account_ui_shapes(&output).iter().any(|shape| matches!(shape,egui::Shape::Text(text) if text.galley.text().starts_with(prefix))));
        }
        app.library.tracks = tracks.clone();
        app.library.exhausted = true;
        app.recent = tracks;
        for page in [
            MusicPage::Artist(artist),
            MusicPage::Library,
            MusicPage::Recent,
            MusicPage::Search(String::new()),
        ] {
            app.navigate_music(&ctx, page);
            let output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            assert!(account_ui_text_rect(&output, "3 tracks").is_none());
            assert!(account_ui_text_rect(&output, "861 plays").is_none());
        }
    }

    #[test]
    fn an_artist_page_opens_its_tracks_from_my_music_from_a_you_liked_entry() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let artist = ArtistRef {
            id: "liked-artist".into(),
            name: "Liked Artist".into(),
        };
        let mut popular = page(1, &[900]).items;
        popular[0].title = "Popular one".into();
        app.details.insert(
            MusicPage::Artist(artist.clone()).detail_key().unwrap(),
            Arc::new(DetailPage::Artist(crate::web_audio::ArtistPage {
                artist: artist.clone(),
                image_url: None,
                tracks: popular,
                popular_source: Default::default(),
                latest_releases: Vec::new(),
                discography: Vec::new(),
                releases_error: None,
                releases_pending: false,
                related: Vec::new(),
                featuring: Vec::new(),
            })),
        );
        let ids: Vec<i64> = (1..=9).collect();
        let mut library = page(9, &ids).items;
        for (index, track) in library.iter_mut().enumerate() {
            track.title = format!("Mine {index}");
            track.artists = vec![ArtistRef {
                id: "liked-artist".into(),
                name: "Liked Artist".into(),
            }];
        }
        // Another artist's track, and one credited only by name.
        library[7].title = "Not theirs".into();
        library[7].artists = vec![ArtistRef {
            id: "someone-else".into(),
            name: "Someone Else".into(),
        }];
        library[8].title = "By name".into();
        library[8].artists = Vec::new();
        library[8].artist = "Someone Else feat. Liked Artist".into();
        app.library.tracks = library.clone();
        app.library.exhausted = true;
        app.navigate_music(&ctx, MusicPage::Artist(artist));
        let size = egui::vec2(1040.0, 1100.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        let popular = account_ui_text_rect(&output, "Popular").unwrap();
        let entry = account_ui_text_rect(&output, "You liked").expect("the entry");
        assert!(entry.top() > popular.bottom(), "under Popular");
        assert!(
            account_ui_text_rect(&output, "8 songs").is_some(),
            "what it holds"
        );
        assert!(
            account_ui_text_rect(&output, "Mine 0").is_none(),
            "no list here"
        );
        account_ui_click(&ctx, &mut app, size, &mut frame, entry.center());
        assert!(
            matches!(&app.page, MusicPage::ArtistLibrary(opened) if opened.id == "liked-artist")
        );
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "You liked · Liked Artist").is_some());
        assert!(account_ui_text_rect(&output, "Not theirs").is_none());
        for title in ["Mine 0", "Mine 6", "By name"] {
            assert!(account_ui_text_rect(&output, title).is_some(), "{title}");
        }
        let row = account_ui_text_rect(&output, "Mine 1").unwrap();
        account_ui_click(&ctx, &mut app, size, &mut frame, row.center());
        // The page is the queue; this test has no session to play with.
        let queue: Vec<_> = app
            .play_queue
            .as_ref()
            .expect("the page's queue")
            .iter()
            .map(|track| track.title.clone())
            .collect();
        assert_eq!(
            queue,
            [
                "Mine 0", "Mine 1", "Mine 2", "Mine 3", "Mine 4", "Mine 5", "Mine 6", "By name"
            ]
        );
        assert_eq!(
            app.queue_origin.as_deref(),
            Some("artist-library:liked-artist")
        );
        app.go_back(&ctx);
        assert!(
            matches!(app.page, MusicPage::Artist(_)),
            "back to the artist"
        );
    }

    #[test]
    fn an_artist_page_shows_all_popular_in_heading_and_expands_on_the_left() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::Russian);
        let artist = ArtistRef {
            id: "pop-artist".into(),
            name: "Поп Исполнитель".into(),
        };
        let ids: Vec<i64> = (1..=10).collect();
        let mut popular = page(10, &ids).items;
        for (index, track) in popular.iter_mut().enumerate() {
            track.title = format!("Хит {index}");
        }
        app.details.insert(
            MusicPage::Artist(artist.clone()).detail_key().unwrap(),
            Arc::new(DetailPage::Artist(crate::web_audio::ArtistPage {
                artist: artist.clone(),
                image_url: None,
                tracks: popular.clone(),
                popular_source: crate::artist_catalog::PopularTracksSource {
                    total: Some(10),
                    ..Default::default()
                },
                latest_releases: Vec::new(),
                discography: Vec::new(),
                releases_error: None,
                releases_pending: false,
                related: Vec::new(),
                featuring: Vec::new(),
            })),
        );
        app.navigate_music(&ctx, MusicPage::Artist(artist));
        let size = egui::vec2(1040.0, 1100.0);
        let mut frame = 0;
        let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        // Collapsed shows 6 tracks, "Показать все" in the Popular heading on the right,
        // and "Развернуть" on the left under the tracks.
        assert!(account_ui_text_rect(&output, "Хит 5").is_some());
        assert!(account_ui_text_rect(&output, "Хит 6").is_none());
        let heading = account_ui_text_rect(&output, "Популярное").expect("popular heading");
        let show_all = account_ui_text_rect(&output, "Показать все").expect("show all button");
        let expand = account_ui_text_rect(&output, "Развернуть").expect("expand button");
        assert!(
            show_all.left() > heading.right() + 200.0
                && (show_all.center().y - heading.center().y).abs() < 6.0,
            "show all sits on the right side of the Popular heading"
        );
        assert!(
            (expand.left() - heading.left()).abs() < 2.0 && expand.top() > heading.bottom(),
            "expand button sits on the left under the tracks"
        );
        // Clicking "Развернуть" keeps the inline 6/30 expand behavior and switches to "Свернуть".
        account_ui_click(&ctx, &mut app, size, &mut frame, expand.center());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(matches!(app.page, MusicPage::Artist(_)));
        assert!(account_ui_text_rect(&output, "Хит 9").is_some());
        let collapse = account_ui_text_rect(&output, "Свернуть").expect("collapse button");
        account_ui_click(&ctx, &mut app, size, &mut frame, collapse.center());
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "Хит 6").is_none());
        // Clicking "Показать все" opens the full Popular list with search and back navigation.
        let show_all = account_ui_text_rect(&output, "Показать все").unwrap();
        account_ui_click(&ctx, &mut app, size, &mut frame, show_all.center());
        assert!(matches!(&app.page, MusicPage::ArtistPopular(opened) if opened.id == "pop-artist"));
        for _ in 0..3 {
            output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
        }
        assert!(account_ui_text_rect(&output, "Популярное · Поп Исполнитель").is_some());
        assert!(account_ui_text_rect(&output, "Хит 9").is_some());
        assert_eq!(app.view_queue_origin(), "artist-popular:pop-artist");
        app.go_back(&ctx);
        assert!(matches!(app.page, MusicPage::Artist(_)));
    }

    #[test]
    fn track_versions_are_gray_next_to_the_title_in_rows_and_player() {
        for title in ["Current single", "Current single (Slowed)"] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            app.demo = true;
            let mut track = page(1, &[1]).items.remove(0);
            track.title = title.into();
            track.subtitle = Some("Slowed".into());
            app.library.tracks.push(track.clone());
            app.playing = Some(track.clone());
            let mut frame = 0;
            let mut output = account_ui_frame(
                &ctx,
                &mut app,
                egui::vec2(1040.0, 720.0),
                &mut frame,
                Vec::new(),
            );
            for _ in 0..3 {
                output = account_ui_frame(
                    &ctx,
                    &mut app,
                    egui::vec2(1040.0, 720.0),
                    &mut frame,
                    Vec::new(),
                );
            }
            let labels: Vec<_> = account_ui_shapes(&output)
                .into_iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == track.display_title() => {
                        Some(text)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                labels.len(),
                2,
                "Version must appear in both the row and the player"
            );
            for text in labels {
                assert_eq!(text.galley.job.sections.len(), 2);
                let version = &text.galley.job.sections[1];
                assert_eq!(version.format.color, theme::muted());
                assert_eq!(
                    &text.galley.job.text[version.byte_range.start.0..version.byte_range.end.0],
                    " Slowed"
                );
                assert!(text.override_text_color.is_none());
            }
        }
    }

    #[test]
    fn compact_track_gutter_is_fixed_and_scrollbar_has_its_own_space() {
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            app.demo = true;
            let scroll_style = ctx.style_of(egui::Theme::Dark).spacing.scroll;
            assert!(!scroll_style.floating);
            assert_eq!(scroll_style.bar_width, 8.0);
            assert_eq!(scroll_style.handle_min_length, 28.0);
            let mut frame = 0;
            let mut previous_width: Option<f32> = None;
            for count in [2, 60] {
                app.library.tracks = page(count, &(1..=count as i64).collect::<Vec<_>>()).items;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..4 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let shapes = account_ui_shapes(&output);
                let row = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.rect.height() == 54.0 && rect.rect.width() > 200.0 =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Track row");
                let art = shapes
                    .iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Rect(rect)
                            if rect.rect.width() == 40.0
                                && rect.rect.height() == 40.0
                                && row.contains_rect(rect.rect) =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("Track artwork");
                assert!(
                    (art.left() - row.left() - 34.0).abs() < 0.5,
                    "Excessive left padding: {art:?} in {row:?}"
                );
                if let Some(width) = previous_width {
                    // The bar (8) and its gap to the rows (6); its gap to the
                    // window edge is the page's own padding.
                    assert!(
                        (width - row.width() - 14.0).abs() < 0.5,
                        "Only a visible scrollbar should reserve the right gutter"
                    );
                }
                if count == 2 {
                    assert!(
                        (size.x - row.right() - 8.0).abs() < 0.5,
                        "Empty scrollbar gutter must not offset short pages"
                    );
                }
                previous_width = Some(row.width());
                assert!(
                    (row.left() - 260.0).abs() < 0.5,
                    "Page left margin was not reduced"
                );
                let bar = shapes.iter().find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if (rect.rect.width() - 8.0).abs() < 0.5
                            && rect.rect.height() >= 27.5
                            && rect.rect.left() > row.right()
                            && rect.fill == crate::palette::current().scroll_handle =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                });
                if count == 2 {
                    assert!(bar.is_none(), "Scrollbar must be hidden without overflow");
                    continue;
                }
                let bar = bar.expect("Lighter scrollbar with a minimum thumb height");
                assert!(
                    bar.left() - row.right() >= 5.5,
                    "Scrollbar overlaps a track"
                );
                // The page's 8-point padding, as on the left.
                assert!(
                    (size.x - bar.right() - 8.0).abs() < 0.5,
                    "Scrollbar did not use the right margin"
                );
            }
        }
    }

    #[test]
    fn each_artist_in_track_rows_and_player_opens_its_own_page_without_playing() {
        for footer in [false, true] {
            for target in 0..2 {
                let ctx = egui::Context::default();
                let mut app = account_ui_app(&ctx, Language::English);
                app.demo = true;
                let artists = vec![
                    ArtistRef {
                        id: "canonical-one".into(),
                        name: "First, Artist".into(),
                    },
                    ArtistRef {
                        id: "canonical-two".into(),
                        name: "Second & Artist".into(),
                    },
                ];
                let mut track = page(1, &[1]).items.remove(0);
                track.artist = "First, Artist, Second & Artist".into();
                track.artists = artists.clone();
                app.library.tracks.push(track.clone());
                if footer {
                    app.playing = Some(track.clone());
                }
                let size = egui::vec2(1040.0, 720.0);
                let mut frame = 0;
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
                }
                let mut labels: Vec<_> = account_ui_shapes(&output)
                    .into_iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Text(text) if text.galley.text() == artists[target].name => {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .collect();
                labels.sort_by(|a, b| a.top().total_cmp(&b.top()));
                let position = if footer {
                    labels.last()
                } else {
                    labels.first()
                }
                .unwrap()
                .center();
                account_ui_click(&ctx, &mut app, size, &mut frame, position);
                assert!(
                    matches!(&app.page, MusicPage::Artist(artist) if *artist == artists[target])
                );
                assert!(app.selected.is_none(), "Artist link triggered row playback");
                assert!(app.playback_pending.is_none());
                assert_eq!(
                    app.playing.as_ref().map(Track::key),
                    footer.then_some(track.key())
                );
                app.go_back(&ctx);
                assert!(app.page == MusicPage::Library);
            }
        }
    }

    #[test]
    fn player_title_opens_the_exact_release_and_old_cached_titles_resolve_by_track_identity() {
        for known_album in [false, true] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            app.demo = true;
            let mut track = page(1, &[7]).items.remove(0);
            track.title = "Current single".into();
            let album = AlbumRef {
                id: 11,
                owner_id: -42,
                title: "Official release".into(),
                access_key: Some("synthetic".into()),
                cover_url: None,
            };
            track.album = known_album.then_some(album.clone());
            app.playing = Some(track.clone());
            app.play_queue = Some(vec![track.clone()]);
            let size = egui::vec2(1040.0, 720.0);
            let mut frame = 0;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let title = account_ui_text_rect(&output, &track.title)
                .unwrap()
                .center();
            account_ui_click(&ctx, &mut app, size, &mut frame, title);
            if known_album {
                assert!(matches!(&app.page, MusicPage::Album(value) if *value == album));
            } else {
                assert!(matches!(&app.page, MusicPage::TrackAlbum(key, _) if *key == track.key()));
            }
            assert_eq!(app.playing.as_ref().unwrap().key(), track.key());
            assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), track.key());
            assert!(app.playback_pending.is_none());
        }
    }

    fn detail_test_error(app: &mut MusicApp, owner: i64, key: String, error: WebAudioError) {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.send(Err(error)).ok().unwrap();
        app.detail_request = Some(DetailRequest {
            owner,
            key,
            canceled: Arc::new(AtomicBool::new(false)),
            receiver,
        });
    }

    #[test]
    fn unavailable_artist_opens_name_search_and_back_skips_the_failed_page() {
        for (id, error) in [
            ("canonical", WebAudioError::Format),
            ("canonical", WebAudioError::Rejected),
            ("artist-with-hyphens", WebAudioError::NoStream),
        ] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            let playing = page(1, &[99]).items.remove(0);
            app.playing = Some(playing.clone());
            app.play_queue = Some(vec![playing.clone()]);
            let artist = ArtistRef {
                id: id.into(),
                name: "Artist - without a page".into(),
            };
            app.navigate_music(&ctx, MusicPage::Artist(artist.clone()));
            let key = app.page.detail_key().unwrap();
            detail_test_error(&mut app, 42, key, error);
            app.poll_detail(&ctx);
            assert!(matches!(&app.page,MusicPage::Search(query) if query==&artist.name));
            assert_eq!(app.search.input, artist.name);
            assert!(app.search.category == SearchCategory::All);
            assert!(app.detail_error.is_none());
            assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
            assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), playing.key());
            assert!(app.workers.is_empty());
            app.go_back(&ctx);
            assert!(app.page == MusicPage::Library);
        }
    }

    #[test]
    fn artist_network_errors_and_playlist_or_stale_replies_never_redirect_to_search() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let artist = ArtistRef {
            id: "canonical".into(),
            name: "Artist".into(),
        };
        app.navigate_music(&ctx, MusicPage::Artist(artist.clone()));
        let key = app.page.detail_key().unwrap();
        detail_test_error(&mut app, 42, key.clone(), WebAudioError::Network);
        app.poll_detail(&ctx);
        assert!(app.page == MusicPage::Artist(artist.clone()));
        assert_eq!(app.detail_error, Some(WebAudioError::Network));
        app.detail_error = None;
        detail_test_error(&mut app, 42, "artist:another".into(), WebAudioError::Format);
        app.poll_detail(&ctx);
        assert!(app.page == MusicPage::Artist(artist));
        assert!(app.detail_error.is_none());
        let album = search_test_playlist(7).album;
        app.navigate_music(&ctx, MusicPage::Playlist(album.clone()));
        let key = app.page.detail_key().unwrap();
        detail_test_error(&mut app, 42, key, WebAudioError::Format);
        app.poll_detail(&ctx);
        assert!(app.page == MusicPage::Playlist(album));
        assert_eq!(app.detail_error, Some(WebAudioError::Format));
    }

    fn artist_test_page(artist: ArtistRef, releases_pending: bool) -> DetailPage {
        DetailPage::Artist(crate::web_audio::ArtistPage {
            artist,
            image_url: None,
            tracks: Vec::new(),
            popular_source: Default::default(),
            latest_releases: Vec::new(),
            discography: Vec::new(),
            releases_error: None,
            releases_pending,
            related: Vec::new(),
            featuring: Vec::new(),
        })
    }

    #[test]
    fn an_artist_page_left_before_its_discography_finished_loads_again() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        let artist = ArtistRef {
            id: "artist-7".into(),
            name: "Synthetic Artist".into(),
        };
        app.navigate_music(&ctx, MusicPage::Artist(artist.clone()));
        let key = app.page.data_key().unwrap();
        for (pending, loads) in [(true, true), (false, false)] {
            app.details.insert(
                key.clone(),
                Arc::new(artist_test_page(artist.clone(), pending)),
            );
            app.detail_request = None;
            // Stands for a request under way: only a new one clears it.
            app.detail_error = Some(WebAudioError::Network);
            app.ensure_detail(&ctx, false);
            assert_eq!(app.detail_error.is_none(), loads, "pending {pending}");
        }
        // A request failing after part of the page came stops its spinner.
        app.details.insert(
            key.clone(),
            Arc::new(artist_test_page(artist.clone(), true)),
        );
        let detail = app.page.detail_key().unwrap();
        detail_test_error(&mut app, 42, detail, WebAudioError::Network);
        app.poll_detail(&ctx);
        assert!(matches!(
            app.details.get(&key).map(|page| page.as_ref()),
            Some(DetailPage::Artist(page))
                if !page.releases_pending && page.releases_error == Some(WebAudioError::Network)
        ));
    }

    #[test]
    fn display_only_artist_names_open_the_exactly_named_artist_by_vk_id() {
        for (id, name) in [
            ("", "Artist With Spaces"),
            ("", "Artist - With Hyphens"),
            ("Artist With Spaces", "  Artist With Spaces  "),
            ("invalid/artist", "Artist – With A Dash"),
            ("0", "A, B & C"),
        ] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            let playing = page(1, &[99]).items.remove(0);
            app.playing = Some(playing.clone());
            app.play_queue = Some(vec![playing.clone()]);
            app.navigate_music(
                &ctx,
                MusicPage::Artist(ArtistRef {
                    id: id.into(),
                    name: name.into(),
                }),
            );
            // The name is looked up as an artist, not searched right away.
            let by_name = ArtistRef {
                id: String::new(),
                name: name.trim().into(),
            };
            assert!(app.page == MusicPage::Artist(by_name.clone()));
            assert!(app.workers.is_empty());
            // VK's exact match arrives first without, then with its discography.
            let found = ArtistRef {
                id: "canonical-7".into(),
                name: by_name.name.clone(),
            };
            let (sender, receiver) = mpsc::sync_channel(2);
            app.detail_request = Some(DetailRequest {
                owner: 42,
                key: app.page.detail_key().unwrap(),
                canceled: Arc::new(AtomicBool::new(false)),
                receiver,
            });
            sender
                .send(Ok(artist_test_page(found.clone(), true)))
                .unwrap();
            app.poll_detail(&ctx);
            assert!(app.page == MusicPage::Artist(found.clone()));
            assert_eq!(
                app.detail_request.as_ref().unwrap().key,
                "artist:canonical-7"
            );
            sender
                .send(Ok(artist_test_page(found.clone(), false)))
                .unwrap();
            app.poll_detail(&ctx);
            assert!(app.detail_request.is_none() && app.detail_error.is_none());
            assert!(matches!(
                app.details.get("artist:canonical-7").map(|page| page.as_ref()),
                Some(DetailPage::Artist(page)) if !page.releases_pending
            ));
            assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
            app.go_back(&ctx);
            assert!(app.page == MusicPage::Library);
        }
    }

    #[test]
    fn display_only_artist_names_without_an_exact_match_search_the_whole_name() {
        for (name, error) in [
            ("Artist With Spaces", WebAudioError::NoStream),
            ("  Artist - With Hyphens  ", WebAudioError::Format),
            ("A, B & C", WebAudioError::Rejected),
        ] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.search.category = SearchCategory::Albums;
            app.navigate_music(
                &ctx,
                MusicPage::Artist(ArtistRef {
                    id: String::new(),
                    name: name.into(),
                }),
            );
            let key = app.page.detail_key().unwrap();
            detail_test_error(&mut app, 42, key, error);
            app.poll_detail(&ctx);
            let query = name.trim();
            assert!(matches!(&app.page, MusicPage::Search(actual) if actual == query));
            assert_eq!(app.search.input, query);
            assert!(app.search.category == SearchCategory::All);
            assert!(app.detail_request.is_none() && app.detail_error.is_none());
            app.go_back(&ctx);
            assert!(app.page == MusicPage::Library);
        }
    }

    #[test]
    fn missing_releases_and_tracks_without_albums_search_the_title_and_skip_failed_history() {
        let album = AlbumRef {
            title: "Missing release - Extended Mix".into(),
            ..search_test_playlist(7).album
        };
        for (target, title) in [
            (MusicPage::Album(album.clone()), album.title.clone()),
            (
                MusicPage::TrackAlbum((42, 9), "Single without release - Slowed".into()),
                "Single without release - Slowed".into(),
            ),
        ] {
            for error in [
                WebAudioError::Format,
                WebAudioError::Rejected,
                WebAudioError::NoAlbum,
                WebAudioError::NoStream,
            ] {
                let ctx = egui::Context::default();
                let mut app = search_test_app(&ctx);
                let playing = page(1, &[99]).items.remove(0);
                app.playing = Some(playing.clone());
                app.play_queue = Some(vec![playing.clone()]);
                app.navigate_music(&ctx, target.clone());
                let key = app.page.detail_key().unwrap();
                detail_test_error(&mut app, 42, key, error);
                app.poll_detail(&ctx);
                assert!(matches!(&app.page, MusicPage::Search(query) if query == &title));
                assert_eq!(app.search.input, title);
                assert!(app.detail_error.is_none() && app.detail_request.is_none());
                assert!(app.search.category == SearchCategory::All && app.workers.is_empty());
                assert_eq!(app.playing.as_ref().unwrap().key(), playing.key());
                assert_eq!(app.play_queue.as_ref().unwrap()[0].key(), playing.key());
                app.go_back(&ctx);
                assert!(app.page == MusicPage::Library);
            }
        }
    }

    #[test]
    fn missing_unnamed_release_uses_its_source_track_or_opens_empty_search() {
        for has_source in [false, true] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            let mut album = search_test_playlist(7).album;
            album.title.clear();
            if has_source {
                let mut playing = page(1, &[99]).items.remove(0);
                playing.title = "Single - Slowed".into();
                playing.album = Some(album.clone());
                app.playing = Some(playing);
            }
            app.navigate_music(&ctx, MusicPage::Album(album));
            let key = app.page.detail_key().unwrap();
            detail_test_error(&mut app, 42, key, WebAudioError::NoAlbum);
            app.poll_detail(&ctx);
            let expected = if has_source { "Single - Slowed" } else { "" };
            assert!(matches!(&app.page, MusicPage::Search(query) if query == expected));
            assert_eq!(app.search.input, expected);
            assert!(app.detail_error.is_none() && app.workers.is_empty());
            app.go_back(&ctx);
            assert!(app.page == MusicPage::Library);
        }
    }

    #[test]
    fn valid_empty_release_and_playlist_pages_remain_open() {
        for playlist in [false, true] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            let album = search_test_playlist(7).album;
            let target = if playlist {
                MusicPage::Playlist(album.clone())
            } else {
                MusicPage::Album(album.clone())
            };
            app.navigate_music(&ctx, target.clone());
            let key = app.page.detail_key().unwrap();
            let data = crate::web_audio::AlbumPage {
                kind: Default::default(),
                album,
                artists: Vec::new(),
                year: None,
                description: None,
                creator: None,
                tracks: Vec::new(),
                total_tracks: None,
                stats: crate::web_audio::AlbumStats::default(),
            };
            let (sender, receiver) = mpsc::sync_channel(1);
            sender
                .send(Ok(if playlist {
                    DetailPage::Playlist(data)
                } else {
                    DetailPage::Album(data)
                }))
                .ok()
                .unwrap();
            app.detail_request = Some(DetailRequest {
                owner: 42,
                key: key.clone(),
                canceled: Arc::new(AtomicBool::new(false)),
                receiver,
            });
            app.poll_detail(&ctx);
            assert!(app.page == target);
            assert!(app.details.get(&key).unwrap().tracks().is_empty());
            assert!(app.detail_error.is_none() && app.search.input.is_empty());
        }
    }

    #[test]
    fn release_network_authentication_and_stale_errors_do_not_become_missing_page_searches() {
        let album = search_test_playlist(7).album;
        for target in [
            MusicPage::Artist(ArtistRef {
                id: "canonical-artist".into(),
                name: "Artist With Spaces".into(),
            }),
            MusicPage::Album(album),
            MusicPage::TrackAlbum((42, 9), "Track - Single".into()),
        ] {
            for error in [
                WebAudioError::Network,
                WebAudioError::Timeout,
                WebAudioError::Http(404),
                WebAudioError::Expired,
                WebAudioError::NoSession,
                WebAudioError::Unverified,
                WebAudioError::TooLarge,
                WebAudioError::Pagination,
            ] {
                let ctx = egui::Context::default();
                let mut app = search_test_app(&ctx);
                app.navigate_music(&ctx, target.clone());
                let key = app.page.detail_key().unwrap();
                detail_test_error(&mut app, 42, key, error.clone());
                app.poll_detail(&ctx);
                assert!(app.page == target);
                assert_eq!(app.detail_error, Some(error));
            }
            for (owner, canceled, settings) in
                [(43, false, false), (42, true, false), (42, false, true)]
            {
                let ctx = egui::Context::default();
                let mut app = search_test_app(&ctx);
                app.navigate_music(&ctx, target.clone());
                let key = app.page.detail_key().unwrap();
                app.settings_open = settings;
                detail_test_error(&mut app, owner, key, WebAudioError::Format);
                app.detail_request
                    .as_ref()
                    .unwrap()
                    .canceled
                    .store(canceled, Ordering::Release);
                app.poll_detail(&ctx);
                assert!(app.page == target);
                assert_eq!(app.settings_open, settings);
            }
        }
    }

    #[test]
    fn my_music_heading_shows_the_full_count_as_smaller_muted_text_while_rows_load() {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            let mut app = search_test_app(&ctx);
            app.language = language;
            app.library.refresh(page(638, &[1, 2]));
            let (_sender, receiver) = mpsc::sync_channel(1);
            app.pending = Some(receiver);
            let size = egui::vec2(1040.0, 720.0);
            let mut tick = 0;
            for extra in [None, Some(3)] {
                if let Some(id) = extra {
                    app.library.append(page(638, &[id]));
                }
                let mut output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
                for _ in 0..3 {
                    output = account_ui_frame(&ctx, &mut app, size, &mut tick, Vec::new());
                }
                let title = account_ui_shapes(&output)
                    .into_iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Text(text)
                            if text.galley.text() == language.text("Моя музыка", "My music")
                                && text.galley.job.sections[0].format.font_id.size == 26.0 =>
                        {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap();
                let badge = account_ui_shapes(&output)
                    .into_iter()
                    .find_map(|shape| match shape {
                        egui::Shape::Text(text) if text.galley.text() == "638" => Some(text),
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(badge.galley.job.sections[0].format.color, theme::muted());
                assert_eq!(badge.galley.job.sections[0].format.font_id.size, 16.0);
                assert!(badge.visual_bounding_rect().left() > title.right());
                assert!(badge.visual_bounding_rect().left() - title.right() < 14.0);
                assert!(
                    (badge.visual_bounding_rect().center().y - title.center().y).abs() < 3.0,
                    "title={title:?}, badge={:?}",
                    badge.visual_bounding_rect()
                );
                assert!(app.library.tracks.len() < 638);
            }
        }
    }

    #[test]
    fn library_count_ignores_stale_zero_and_clears_cached_rows_for_confirmed_empty_refresh() {
        let mut library = Library::from_cached(page(100, &[1, 2]).items);
        library.total = Some(0);
        library.append(AudioPage {
            count: None,
            items: page(1, &[3]).items,
            exhausted: Some(false),
        });
        assert_eq!(library.total, None);
        assert_eq!(library.tracks.len(), 3);
        library.refresh(page(0, &[]));
        assert_eq!(library.total, Some(0));
        assert!(library.tracks.is_empty() && library.exhausted);
    }

    #[test]
    fn detail_history_keeps_queue_and_cancels_a_different_pending_page_even_when_target_is_cached()
    {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let artist = ArtistRef {
            id: "canonical".into(),
            name: "Artist".into(),
        };
        let album = AlbumRef {
            id: 9,
            owner_id: -42,
            title: "Release".into(),
            access_key: None,
            cover_url: None,
        };
        let tracks = page(2, &[1, 2]).items;
        app.play_queue = Some(tracks.clone());
        app.playing = tracks.first().cloned();
        app.filter = "saved search".into();
        app.details.insert(
            MusicPage::Album(album.clone()).detail_key().unwrap(),
            Arc::new(DetailPage::Album(crate::web_audio::AlbumPage {
                kind: Default::default(),
                album: album.clone(),
                artists: vec![artist.clone()],
                year: Some(2026),
                description: None,
                creator: None,
                total_tracks: None,
                stats: Default::default(),
                tracks,
            })),
        );
        app.navigate_music(&ctx, MusicPage::Artist(artist));
        let canceled = Arc::new(AtomicBool::new(false));
        let (_sender, receiver) = mpsc::sync_channel(1);
        app.detail_request = Some(DetailRequest {
            owner: 42,
            key: app.page.detail_key().unwrap(),
            canceled: canceled.clone(),
            receiver,
        });
        app.detail_error = Some(WebAudioError::Network);
        app.navigate_music(&ctx, MusicPage::Album(album));
        assert!(canceled.load(Ordering::Acquire));
        assert!(app.detail_request.is_none());
        assert!(app.detail_error.is_none());
        assert_eq!(app.view_tracks().len(), 2);
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
        assert_eq!(app.playing.as_ref().unwrap().key(), (1, 1));
        let mut frame = 0;
        account_ui_frame(
            &ctx,
            &mut app,
            egui::vec2(1040.0, 720.0),
            &mut frame,
            Vec::new(),
        );
        app.go_back(&ctx);
        assert!(matches!(app.page, MusicPage::Artist(_)));
        account_ui_frame(
            &ctx,
            &mut app,
            egui::vec2(1040.0, 720.0),
            &mut frame,
            Vec::new(),
        );
        app.go_back(&ctx);
        assert!(app.page == MusicPage::Library);
        assert_eq!(app.filter, "saved search");
        assert_eq!(app.play_queue.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn reset_discards_detail_metadata_and_cancels_both_types_of_request() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let detail_cancel = Arc::new(AtomicBool::new(false));
        let metadata_cancel = Arc::new(AtomicBool::new(false));
        let (detail_sender, detail_receiver) = mpsc::sync_channel(1);
        let (metadata_sender, metadata_receiver) = mpsc::sync_channel(1);
        app.detail_request = Some(DetailRequest {
            owner: 42,
            key: "artist:old".into(),
            canceled: detail_cancel.clone(),
            receiver: detail_receiver,
        });
        app.metadata_request = Some(MetadataRequest {
            owner: 42,
            canceled: metadata_cancel.clone(),
            receiver: metadata_receiver,
        });
        app.metadata_attempted.insert((1, 1));
        app.reset();
        assert!(detail_cancel.load(Ordering::Acquire));
        assert!(metadata_cancel.load(Ordering::Acquire));
        assert!(app.metadata_attempted.is_empty());
        assert!(detail_sender.send(Err(WebAudioError::Network)).is_err());
        assert!(metadata_sender.send(Ok(page(1, &[1]).items)).is_err());
        app.poll_detail(&ctx);
        app.poll_metadata(&ctx);
        assert!(app.details.is_empty());
        assert!(app.library.tracks.is_empty());
    }

    #[test]
    fn missing_saved_session_leaves_the_sign_in_screen_idle() {
        let ctx = egui::Context::default();
        let mut app = MusicApp::new(&ctx, false, Language::Russian);
        let (sender, receiver) = mpsc::sync_channel(1);
        app.pending = Some(receiver);
        assert!(sender.send(Ok(Reply::NoSavedSession)).is_ok());
        app.poll(&ctx);
        assert!(!app.restoring);
        assert!(app.pending.is_none());
        assert!(app.session.is_none());
    }

    #[test]
    fn phone_code_input_is_available_before_the_optional_otp_status() {
        let ctx = egui::Context::default();
        let mut app = MusicApp::new(&ctx, false, Language::Russian);
        let (_sender, receiver) = mpsc::sync_channel(1);
        app.qr_pending = Some(receiver);
        app.qr_texture = qr_image(&ctx, "https://vk.ru/?synthetic=1");
        app.qr_expires = Some(Instant::now() + Duration::from_secs(60));
        for stage in [qr_auth::Stage::Scanned, qr_auth::Stage::Confirming] {
            app.qr_stage = stage;
            assert!(app.qr_accepts_code());
        }
        for stage in [qr_auth::Stage::Creating, qr_auth::Stage::Waiting] {
            app.qr_stage = stage;
            assert!(!app.qr_accepts_code());
        }
        app.qr_stage = qr_auth::Stage::Finishing;
        assert!(!app.qr_accepts_code());
        app.qr_stage = qr_auth::Stage::Scanned;
        app.qr_expires = Some(Instant::now() - Duration::from_secs(1));
        assert!(!app.qr_accepts_code());
        app.qr_expires = Some(Instant::now() + Duration::from_secs(60));
        app.cancel_qr();
        assert!(!app.qr_accepts_code());
    }

    #[test]
    fn qr_dialog_fits_without_scrolling_and_renders_confirmation_digits() {
        fn centered_labels(shape: &egui::Shape) -> bool {
            match shape {
                egui::Shape::Text(text)
                    if text.galley.text() == "Введите код"
                        || text.galley.text() == "Enter your code" =>
                {
                    text.galley.job.halign == Align::Center
                }
                egui::Shape::Vec(shapes) => shapes.iter().all(centered_labels),
                _ => true,
            }
        }
        fn blue_button(shape: &egui::Shape, target: egui::Rect) -> bool {
            match shape {
                egui::Shape::Rect(rect) => {
                    rect.fill == theme::primary()
                        && rect.rect.center().distance(target.center()) <= 1.0
                        && (rect.rect.width() - target.width()).abs() <= 2.0
                }
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| blue_button(shape, target)),
                _ => false,
            }
        }
        fn contains_text(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.text().contains(needle),
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains_text(shape, needle)),
                _ => false,
            }
        }
        for size in [egui::vec2(800.0, 540.0), egui::vec2(1040.0, 720.0)] {
            for language in [Language::Russian, Language::English] {
                let ctx = egui::Context::default();
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                let mut app = MusicApp::new(&ctx, false, language);
                let (_sender, receiver) = mpsc::sync_channel(1);
                app.qr_pending = Some(receiver);
                app.qr_open = true;
                app.qr_texture = qr_image(&ctx, "https://vk.ru/?synthetic=1");
                app.qr_expires = Some(Instant::now() + Duration::from_secs(60));
                app.qr_code_input = "012345".into();
                let mut frame = 0;
                let mut waiting_size = None;
                for stage in [
                    qr_auth::Stage::Waiting,
                    qr_auth::Stage::Scanned,
                    qr_auth::Stage::Confirming,
                    qr_auth::Stage::Finishing,
                    qr_auth::Stage::Creating,
                    qr_auth::Stage::Waiting,
                ] {
                    for show_error in [false, true] {
                        app.qr_stage = stage;
                        app.qr_texture = (stage != qr_auth::Stage::Creating)
                            .then(|| qr_image(&ctx, "https://vk.ru/?synthetic=1").unwrap());
                        app.qr_error =
                            show_error.then_some(UiError::QrCode(qr_auth::Error::Network));
                        let mut rects = None;
                        let mut rendered_code = false;
                        let mut shapes = Vec::new();
                        for _ in 0..4 {
                            frame += 1;
                            let mut output = ctx.run_ui(
                                egui::RawInput {
                                    screen_rect: Some(screen),
                                    time: Some(f64::from(frame) * 0.1),
                                    ..Default::default()
                                },
                                |ui| {
                                    rects = app.qr_window(ui.ctx());
                                },
                            );
                            rendered_code = output
                                .shapes
                                .iter()
                                .any(|shape| contains_text(&shape.shape, "012345"));
                            output.textures_delta.clear();
                            shapes = output.shapes;
                        }
                        let (window, content, confirmation, actions) = rects.unwrap();
                        if stage == qr_auth::Stage::Waiting && !show_error {
                            waiting_size.get_or_insert(window.size());
                        }
                        for label in [
                            language.text("Вход через QR", "Sign in via QR"),
                            language.text("Введите код", "Enter your code"),
                        ] {
                            if let Some(text) = shapes.iter().find_map(|shape| match &shape.shape {
                                egui::Shape::Text(text) if text.galley.text() == label => {
                                    Some(text)
                                }
                                _ => None,
                            }) {
                                let text_rect = text.galley.rect.translate(text.pos.to_vec2());
                                assert!(
                                    (text_rect.center().x - window.center().x).abs() <= 1.0,
                                    "QR label is off-center: {label} at {text_rect:?} in {window:?}"
                                );
                            }
                        }
                        assert!(
                            screen.shrink(4.0).contains_rect(window),
                            "QR window outside {size:?}: {window:?}"
                        );
                        assert!(
                            window.expand(1.0).contains_rect(content),
                            "Clipped QR contents {size:?}: {content:?} in {window:?}"
                        );
                        let control_center = if confirmation.is_some() {
                            window.center().x
                        } else {
                            actions[0].center().x
                        };
                        for controls in confirmation.into_iter().chain(std::iter::once(actions)) {
                            let actual = controls[0].union(controls[1]);
                            assert!(
                                (actual.center().x - control_center).abs() <= 1.0,
                                "QR controls are off-center: {actual:?} in {window:?}"
                            );
                            assert!(
                                (controls[0].width() - controls[1].width()).abs() <= 1.0,
                                "QR controls have different widths: {controls:?}"
                            );
                            assert!(content.expand(1.0).contains_rect(actual));
                            for control in controls {
                                assert!(
                                    (control.center().x - control_center).abs() <= 1.0,
                                    "QR control is not individually centered: {control:?}"
                                );
                            }
                        }
                        assert!(
                            (stage == qr_auth::Stage::Finishing && !show_error)
                                || actions[1].top() >= actions[0].bottom() + 4.0,
                            "Cancel is not stacked below Refresh: {actions:?}"
                        );
                        assert!(shapes.iter().all(|shape| centered_labels(&shape.shape)));
                        if let Some([field, button]) = confirmation {
                            let waiting = waiting_size.unwrap();
                            assert!(
                                (window.size() - waiting).length() <= 1.0,
                                "Dialog must not jump between steps: {window:?}, waiting {waiting:?}"
                            );
                            assert!(
                                button.top() >= field.bottom(),
                                "Confirmation is not below its field"
                            );
                            assert!((field.center().x - window.center().x).abs() <= 1.0);
                            assert!((button.center().x - window.center().x).abs() <= 1.0);
                            assert!(
                                actions[0].top() >= button.bottom() + 4.0,
                                "Refresh is not stacked below Confirm"
                            );
                            assert!((button.width() - actions[0].width()).abs() <= 1.0);
                            assert!(
                                shapes.iter().any(|shape| blue_button(&shape.shape, button)),
                                "Confirmation is not blue"
                            );
                        }
                        assert_eq!(
                            rendered_code,
                            matches!(stage, qr_auth::Stage::Scanned | qr_auth::Stage::Confirming)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn cancel_qr_discards_a_late_signed_in_session() {
        let ctx = egui::Context::default();
        let mut app = MusicApp::new(&ctx, false, Language::Russian);
        let (sender, receiver) = mpsc::sync_channel(1);
        app.qr_pending = Some(receiver);
        app.qr_control = Some(qr_auth::Control::default());
        app.qr_open = true;
        let tokens = crate::vk_tokens::TokenSession {
            access_token: zeroize::Zeroizing::new("vk1.a.synthetic".into()),
            exchange_token: None,
        };
        let music = WebAudioClient::new_token(tokens.clone()).unwrap();
        app.cancel_qr();
        assert!(
            sender
                .send(Ok(QrConnected {
                    resume: None,
                    cached: Vec::new(),
                    recent: Vec::new(),
                    profile: Profile {
                        id: 42,
                        first_name: "Test".into(),
                        last_name: String::new(),
                        avatar_url: None,
                    },
                    tokens,
                    music,
                    page: page(0, &[]),
                }))
                .is_err()
        );
        app.poll_qr(&ctx);
        assert!(app.session.is_none());
        assert!(!app.qr_open);
    }

    #[test]
    fn refresh_merges_new_tracks_and_updated_metadata_without_dropping_cached_tail() {
        let mut library = Library::from_cached(page(4, &[1, 2, 3, 4]).items);
        let mut fresh = page(6, &[9, 1]);
        fresh.exhausted = Some(false);
        fresh.items[1].title = "Updated title".into();
        library.refresh(fresh);
        assert_eq!(
            library
                .tracks
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [9, 1, 2, 3, 4]
        );
        assert_eq!(library.tracks[1].title, "Updated title");
        assert_eq!(library.offset, 2);
        assert_eq!(library.fresh_prefix, 2);
        let mut next = page(6, &[2, 8]);
        next.exhausted = Some(false);
        library.append(next);
        assert_eq!(
            library
                .tracks
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [9, 1, 2, 8, 3, 4]
        );
        assert_eq!(library.offset, 4);
        let mut refreshed = page(7, &[10, 9]);
        refreshed.exhausted = Some(false);
        library.refresh(refreshed);
        assert_eq!(
            library
                .tracks
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [10, 9, 1, 2, 8, 3, 4]
        );
        assert_eq!(library.offset, 2);
    }

    #[test]
    fn queued_library_snapshots_survive_reset_and_keep_their_account() {
        let ctx = egui::Context::default();
        let mut app = account_ui_app(&ctx, Language::English);
        let (sender, receiver) = mpsc::sync_channel(1);
        app.library_save_pending = Some(receiver);
        app.library_save_current = Some((42, Arc::new(page(1, &[1]).items)));
        app.library_save_queue
            .insert(42, Arc::new(page(3, &[1, 2, 3]).items));
        app.library_save_queue
            .insert(43, Arc::new(page(2, &[7, 8]).items));
        app.reset();
        assert_eq!(app.library_save_queue[&42].len(), 3);
        assert_eq!(app.library_save_queue[&43].len(), 2);
        assert_eq!(app.restored_library(42, Vec::new()).tracks.len(), 3);
        assert_eq!(app.restored_library(43, Vec::new()).tracks.len(), 2);
        sender.send(true).unwrap();
        app.poll_library_save(&ctx);
        assert!(app.session.is_none());
        assert!(app.library_save_pending.is_some());
        let (owner, snapshot) = app.library_save_current.as_ref().unwrap();
        assert!(matches!((*owner, snapshot.len()), (42, 3) | (43, 2)));
    }

    #[test]
    fn clicking_track_title_or_number_starts_playback_without_text_selection() {
        for label in ["T", "1"] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            app.session = Some(Session {
                profile: Profile {
                    id: 42,
                    first_name: "Test".into(),
                    last_name: "User".into(),
                    avatar_url: None,
                },
                music: None,
                cache_warning: false,
            });
            app.library.tracks = page(1, &[1]).items;
            app.library.exhausted = true;
            let mut frame = 0;
            let mut render = |app: &mut MusicApp, events| {
                frame += 1;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1040.0, 720.0),
                        )),
                        time: Some(f64::from(frame) * 0.1),
                        events,
                        ..Default::default()
                    },
                    |ui| app.render(ui),
                );
                output.textures_delta.clear();
                output
            };
            let mut output = render(&mut app, Vec::new());
            for _ in 0..3 {
                output = render(&mut app, Vec::new());
            }
            let position = account_ui_text_rect(&output, label).unwrap().center();
            render(&mut app, seek_pointer(position, true));
            render(&mut app, seek_pointer(position, false));
            assert_eq!(app.playing.as_ref().map(Track::key), Some((1, 1)));
            assert_eq!(app.selected, Some((1, 1)));
            assert!(app.playback_pending.is_some());
        }
    }

    #[test]
    fn overlapping_pages_do_not_duplicate_tracks_or_skip_the_next_offset() {
        let mut library = Library::default();
        library.append(page(5, &[1, 2]));
        library.append(page(5, &[2, 3]));
        assert_eq!(library.offset, 4);
        assert_eq!(library.tracks.len(), 3);
        assert!(!library.exhausted);
        library.append(page(5, &[]));
        assert!(library.exhausted);
    }

    #[test]
    fn long_detail_lists_only_build_visible_widgets_and_keep_the_last_row_reachable() {
        for columns in [1, 2] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            let mut tracks = page(1001, &(1..=1001).collect::<Vec<_>>()).items;
            for track in &mut tracks {
                track.title = format!("Visible track {}", track.id);
            }
            let expected_height = tracks.len().div_ceil(columns) as f32 * 58.0 - 4.0;
            let bottom_offset = expected_height - 720.0;
            let mut tick = 0;
            for offset in [0.0, 58.0 * 200.0, bottom_offset] {
                let mut content_height = 0.0;
                let mut output = egui::FullOutput::default();
                for _ in 0..3 {
                    tick += 1;
                    output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(1040.0, 720.0),
                            )),
                            time: Some(f64::from(tick) / 144.0),
                            ..Default::default()
                        },
                        |ui| {
                            let scroll = theme::scroll_area(
                                ui,
                                egui::ScrollArea::vertical()
                                    .id_salt("clipped-list-test")
                                    .vertical_scroll_offset(offset)
                                    .auto_shrink([false, false]),
                                |ui| {
                                    app.clipped_track_rows(
                                        ui,
                                        &tracks,
                                        columns,
                                        false,
                                        "test-rows",
                                        track_sort::Extra::default(),
                                        false,
                                    );
                                },
                            );
                            content_height = scroll.content_size.y;
                        },
                    );
                    output.textures_delta.clear();
                }
                assert!((content_height - expected_height).abs() < 1.0);
                let widgets = ctx.viewport(|viewport| {
                    viewport
                        .prev_pass
                        .widgets
                        .layers()
                        .map(|(_, widgets)| widgets.len())
                        .sum::<usize>()
                });
                assert!(widgets < 500, "Off-screen rows created widgets: {widgets}");
                let labels: Vec<_> = account_ui_shapes(&output)
                    .into_iter()
                    .filter_map(|shape| match shape {
                        egui::Shape::Text(text)
                            if text.galley.text().starts_with("Visible track ") =>
                        {
                            Some(text.galley.text().to_owned())
                        }
                        _ => None,
                    })
                    .collect();
                assert!(
                    !labels.is_empty(),
                    "No visible rows: columns={columns}, offset={offset}"
                );
                if offset == 0.0 {
                    assert!(labels.iter().any(|label| label == "Visible track 1"));
                } else if offset == bottom_offset {
                    assert!(labels.iter().any(|label| label == "Visible track 1001"));
                } else {
                    let expected = format!("Visible track {}", 200 * columns + 1);
                    assert!(
                        labels.contains(&expected),
                        "Incorrect row after scrolling: {labels:?}"
                    );
                }
            }
            assert!(app.workers.is_empty());
        }
    }

    #[test]
    fn reset_discards_late_results() {
        let ctx = egui::Context::default();
        let mut app = MusicApp::new(&ctx, false, Language::Russian);
        let (sender, receiver) = mpsc::sync_channel(1);
        app.pending = Some(receiver);
        app.reset();
        assert!(
            sender
                .send(Ok(Reply::Audio(page(1, &[1]), false, None)))
                .is_err()
        );
        app.poll(&ctx);
        assert!(app.library.tracks.is_empty());
    }

    #[test]
    fn clipped_track_row_ids_and_click_keys_survive_scrolling_with_a_header_in_both_layouts() {
        fn render(
            ctx: &egui::Context,
            app: &mut MusicApp,
            tracks: &[Track],
            columns: usize,
            offset: f32,
            events: Vec<egui::Event>,
            tick: &mut u32,
        ) -> (egui::FullOutput, Option<TrackAction>) {
            *tick += 1;
            let mut action = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1040.0, 720.0),
                    )),
                    time: Some(f64::from(*tick) / 144.0),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ui| {
                    theme::scroll_area(
                        ui,
                        egui::ScrollArea::vertical()
                            .id_salt("stable-detail-rows")
                            .vertical_scroll_offset(offset)
                            .auto_shrink([false, false]),
                        |ui| {
                            ui.allocate_space(egui::vec2(ui.available_width(), 120.0));
                            action = app.clipped_track_rows(
                                ui,
                                tracks,
                                columns,
                                false,
                                "stable-track-rows",
                                track_sort::Extra::default(),
                                false,
                            );
                        },
                    );
                },
            );
            output.textures_delta.clear();
            (output, action)
        }
        fn primary_row(
            ctx: &egui::Context,
            output: &egui::FullOutput,
            title: &str,
        ) -> (egui::Id, egui::Rect) {
            let title = account_ui_text_rect(output, title).expect("Visible target track");
            ctx.viewport(|viewport| {
                viewport
                    .prev_pass
                    .widgets
                    .layers()
                    .flat_map(|(_, widgets)| widgets.iter())
                    .find(|widget| {
                        widget.sense.senses_click()
                            && (widget.rect.height() - 54.0).abs() < 0.5
                            && widget.rect.contains(title.center())
                    })
                    .map(|widget| (widget.id, widget.rect))
                    .expect("Primary track row response")
            })
        }
        for columns in [1, 2] {
            let ctx = egui::Context::default();
            let mut app = account_ui_app(&ctx, Language::English);
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            let mut tracks = page(1001, &(1..=1001).collect::<Vec<_>>()).items;
            for track in &mut tracks {
                track.title = format!("Stable track {}", track.id);
            }
            let target = &tracks[203 * columns + columns - 1];
            let mut tick = 0;
            let first_offset = 120.0 + 58.0 * 200.0;
            let mut output = egui::FullOutput::default();
            for _ in 0..3 {
                output = render(
                    &ctx,
                    &mut app,
                    &tracks,
                    columns,
                    first_offset,
                    Vec::new(),
                    &mut tick,
                )
                .0;
            }
            let first = primary_row(&ctx, &output, &target.title);
            let second_offset = first_offset + 58.0;
            for _ in 0..3 {
                output = render(
                    &ctx,
                    &mut app,
                    &tracks,
                    columns,
                    second_offset,
                    Vec::new(),
                    &mut tick,
                )
                .0;
            }
            let second = primary_row(&ctx, &output, &target.title);
            assert_eq!(
                first.0, second.0,
                "Primary row ID moved at {columns} columns"
            );
            assert!(
                (first.1.width() - second.1.width()).abs() < 0.5,
                "Row width changed: {first:?} to {second:?}"
            );
            assert!((first.1.top() - second.1.top() - 58.0).abs() < 0.5);
            let point = account_ui_text_rect(&output, &target.title)
                .unwrap()
                .center();
            let (_, pressed) = render(
                &ctx,
                &mut app,
                &tracks,
                columns,
                second_offset,
                seek_pointer(point, true),
                &mut tick,
            );
            assert!(pressed.is_none());
            let (_, released) = render(
                &ctx,
                &mut app,
                &tracks,
                columns,
                second_offset,
                seek_pointer(point, false),
                &mut tick,
            );
            assert!(matches!(released, Some(TrackAction::Play(key)) if key == target.key()));
            assert!(app.playback_pending.is_none() && app.workers.is_empty());
        }
    }
    #[test]
    fn the_shuffle_row_has_as_much_room_below_as_above_on_every_list() {
        let ctx = egui::Context::default();
        let mut app = search_test_app(&ctx);
        app.library.tracks = page(4, &[1, 2, 3, 4]).items;
        app.library.exhausted = true;
        let reference = AlbumRef {
            owner_id: -99,
            id: 7,
            title: "Road playlist".into(),
            access_key: None,
            cover_url: None,
        };
        app.details.insert(
            MusicPage::Playlist(reference.clone()).detail_key().unwrap(),
            Arc::new(DetailPage::Playlist(crate::web_audio::AlbumPage {
                kind: Default::default(),
                album: reference.clone(),
                artists: Vec::new(),
                year: None,
                description: None,
                creator: None,
                tracks: page(2, &[1, 2]).items,
                total_tracks: None,
                stats: Default::default(),
            })),
        );
        let size = egui::vec2(1040.0, 900.0);
        let mut frame = 0;
        let mut gaps = Vec::new();
        for page in [MusicPage::Library, MusicPage::Playlist(reference)] {
            app.page = page;
            let mut output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            for _ in 0..3 {
                output = account_ui_frame(&ctx, &mut app, size, &mut frame, Vec::new());
            }
            let shapes = account_ui_shapes(&output);
            // The list's line, not the header's "Shuffle" button.
            let shuffle = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == "Shuffle" => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .max_by(|a, b| a.top().total_cmp(&b.top()))
                .expect("Shuffle over the tracks");
            let line = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::LineSegment { points, .. }
                        if points[0].y == points[1].y
                            && points[0].y < shuffle.top()
                            && points[0].y > shuffle.top() - 60.0 =>
                    {
                        Some(points[0].y)
                    }
                    _ => None,
                })
                .next()
                .expect("column header line");
            // The first track's cover.
            let cover_top = shapes
                .iter()
                .filter_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.size() == egui::vec2(40.0, 40.0)
                            && rect.rect.top() > shuffle.bottom() =>
                    {
                        Some(rect.rect.top())
                    }
                    _ => None,
                })
                .min_by(f32::total_cmp)
                .expect("first track's cover");
            let above = shuffle.top() - line;
            let below = cover_top - shuffle.bottom();
            assert!(
                (above - below).abs() <= 1.0,
                "{above} above Shuffle, {below} below it"
            );
            gaps.push(above);
        }
        assert!((gaps[0] - gaps[1]).abs() < 0.5, "{gaps:?}");
    }
}
