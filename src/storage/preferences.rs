//! Small local preferences, kept separately from authentication credentials.

use crate::storage::small_file;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

use crate::audio::play_order::RepeatMode;
use crate::audio::quality::Quality;
use crate::i18n::Language;
#[cfg(test)]
use crate::ui::palette::Accent;
use crate::ui::palette::Theme;

const MAX_BYTES: u64 = 4096;
pub use crate::audio::audio_cache::MAX_CACHE_MB;
pub const DEFAULT_CACHE_MB: u32 = 1024;
/// How long a cached track may go unplayed: never removed for its age (0),
/// or after these many days.
pub const CACHE_AGE_CHOICES: [u16; 6] = [0, 7, 14, 30, 90, 180];
pub const DEFAULT_CACHE_AGE_DAYS: u16 = 90;
/// Hours between automatic update checks; only these are taken.
pub const UPDATE_CHECK_CHOICES: [u16; 5] = [1, 3, 6, 12, 24];
pub const DEFAULT_UPDATE_CHECK_HOURS: u16 = 6;
const DEFAULT_VOLUME: f32 = 0.7;
const DEFAULT_COMPACT_SEEK_BAR: bool = true;
const DEFAULT_DOUBLE_CLICK_TO_PLAY: bool = true;
const DEFAULT_SYSTEM_TITLEBAR: bool = false;
const DEFAULT_MINIMIZE_TO_TRAY: bool = false;
const DEFAULT_LOGGING_ENABLED: bool = false;
const DEFAULT_DISCORD_RPC_ENABLED: bool = true;
const DEFAULT_AUTO_UPDATES: bool = true;
const DEFAULT_MIX_AFTER_QUEUE: bool = true;
pub const DEFAULT_CROSSFADE_SECONDS: u8 = 6;
/// The interface scale in percent: 100 is egui's own size.
pub const DEFAULT_UI_SCALE: u16 = 100;
pub const UI_SCALE_RANGE: std::ops::RangeInclusive<u16> = 50..=250;
pub const MAX_CROSSFADE_SECONDS: u8 = 12;
const DEFAULT_EXPLICIT_BADGE: bool = true;
const DEFAULT_ANIMATED_BACKDROP: bool = true;
static WRITES: Mutex<()> = Mutex::new(());

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Preferences {
    #[serde(deserialize_with = "deserialize_off")]
    shuffle: bool,
    #[serde(deserialize_with = "deserialize_repeat")]
    repeat: RepeatMode,
    #[serde(deserialize_with = "deserialize_volume")]
    volume: f32,
    /// `volume` is the slider's position on the cubic loudness curve.
    /// Files from before it hold a linear gain and lack the key (false);
    /// `load_at` converts that gain to the position that plays as loud.
    #[serde(default, deserialize_with = "deserialize_off")]
    cubic_volume: bool,
    #[serde(deserialize_with = "deserialize_cache_limit")]
    cache_limit_mb: u32,
    /// Days a cached track may go unplayed before it is removed; 0 keeps it
    /// until the limit needs the room. Only `CACHE_AGE_CHOICES` are taken.
    #[serde(deserialize_with = "deserialize_cache_max_age")]
    cache_max_age_days: u16,
    #[serde(deserialize_with = "deserialize_language")]
    language: String,
    /// The appearance theme's code; empty for the default dark theme.
    #[serde(
        deserialize_with = "deserialize_theme",
        skip_serializing_if = "String::is_empty"
    )]
    theme: String,
    /// The accent colour's code; empty for the original blue.
    #[serde(
        deserialize_with = "deserialize_accent",
        skip_serializing_if = "String::is_empty"
    )]
    accent: String,
    #[serde(deserialize_with = "deserialize_on")]
    compact_seek_bar: bool,
    /// The player's right time counts down what is left of the track.
    #[serde(deserialize_with = "deserialize_off")]
    time_left: bool,
    #[serde(deserialize_with = "deserialize_off")]
    system_titlebar: bool,
    #[serde(deserialize_with = "deserialize_on")]
    double_click_to_play: bool,
    #[serde(deserialize_with = "deserialize_off")]
    minimize_to_tray: bool,
    #[serde(deserialize_with = "deserialize_off")]
    logging_enabled: bool,
    #[serde(deserialize_with = "deserialize_on")]
    discord_rpc_enabled: bool,
    /// Other devices of this network may be found and paired with.
    #[serde(deserialize_with = "deserialize_off")]
    local_remote: bool,
    #[serde(deserialize_with = "deserialize_on")]
    auto_updates: bool,
    #[serde(deserialize_with = "deserialize_update_channel")]
    update_channel: UpdateChannel,
    /// The page the window opens on.
    #[serde(deserialize_with = "deserialize_start_page")]
    start_page: StartPage,
    /// How VK Mix looks on Home.
    #[serde(deserialize_with = "deserialize_mix_style")]
    mix_style: MixStyle,
    /// AAC 256 from the first start on. Files from before there was a choice
    /// lack the key: their owners keep the MP3 they have been listening to.
    #[serde(
        default = "quality_before_choice",
        deserialize_with = "deserialize_quality"
    )]
    quality: Quality,
    /// What the user chose in "Configure VK Mix".
    #[serde(
        deserialize_with = "deserialize_vk_mix",
        skip_serializing_if = "Option::is_none"
    )]
    vk_mix: Option<SavedMix>,
    #[serde(deserialize_with = "deserialize_update_check_hours")]
    update_check_hours: u16,
    #[serde(deserialize_with = "deserialize_off")]
    middle_autoscroll: bool,
    #[serde(deserialize_with = "deserialize_on")]
    mix_after_queue: bool,
    /// Off unless turned on.
    #[serde(deserialize_with = "deserialize_off")]
    crossfade: bool,
    #[serde(deserialize_with = "deserialize_crossfade_seconds")]
    crossfade_seconds: u8,
    /// Off unless turned on: every track at about the same loudness. Not the
    /// removed `normalize_volume`, which old files may still carry.
    #[serde(deserialize_with = "deserialize_off")]
    loudness_normalization: bool,
    #[serde(deserialize_with = "deserialize_on")]
    explicit_badge: bool,
    /// The playing track's bitrate next to its title; off unless turned on.
    #[serde(deserialize_with = "deserialize_off")]
    show_bitrate: bool,
    /// On unless turned off: recent searches above the popular ones.
    #[serde(deserialize_with = "deserialize_on")]
    search_history: bool,
    /// On unless turned off: VK's popular searches on the empty search page.
    #[serde(deserialize_with = "deserialize_on")]
    popular_searches: bool,
    /// On unless turned off: covers from Deezer for tracks VK has none for.
    #[serde(deserialize_with = "deserialize_on")]
    deezer_covers: bool,
    /// The buttons beside a track, as `track_buttons::Set` bits.
    #[serde(deserialize_with = "deserialize_player_buttons")]
    track_buttons_player: u16,
    #[serde(deserialize_with = "deserialize_list_buttons")]
    track_buttons_lists: u16,
    /// Their order, where it is not `Button::ALL`.
    #[serde(
        deserialize_with = "crate::storage::choice_order::read",
        skip_serializing_if = "Vec::is_empty"
    )]
    track_button_order: Vec<crate::ui::track_buttons::Button>,
    /// Where downloaded tracks go; empty for the system's Downloads folder.
    #[serde(
        deserialize_with = "deserialize_download_dir",
        skip_serializing_if = "String::is_empty"
    )]
    download_dir: String,
    /// Off unless turned on: tracks from a folder on this computer.
    #[serde(deserialize_with = "deserialize_off")]
    local_music: bool,
    /// The folder local tracks come from; empty for the system's Music.
    #[serde(
        deserialize_with = "deserialize_download_dir",
        skip_serializing_if = "String::is_empty"
    )]
    local_music_dir: String,
    /// The local files playlist's own cover, a file name beside the
    /// preferences (`local_music::playlist_cover_dir`); empty for none.
    #[serde(
        deserialize_with = "deserialize_local_cover",
        skip_serializing_if = "String::is_empty"
    )]
    local_music_cover: String,
    #[serde(deserialize_with = "deserialize_ui_scale")]
    ui_scale: u16,
    /// Off unless turned on: the scale follows the monitor's resolution.
    #[serde(deserialize_with = "deserialize_off")]
    auto_ui_scale: bool,
    #[serde(deserialize_with = "deserialize_on")]
    animated_backdrop: bool,
    /// On unless turned off: the player's cover opens fullscreen lyrics
    /// instead of the album.
    #[serde(deserialize_with = "deserialize_on")]
    cover_opens_fullscreen: bool,
    /// Off unless turned on: fullscreen lyrics fill the window as it is
    /// instead of making it fullscreen.
    #[serde(deserialize_with = "deserialize_off")]
    fullscreen_in_window: bool,
    /// Off unless turned on: fullscreen lyrics without the player bar.
    #[serde(deserialize_with = "deserialize_off")]
    hide_player_in_fullscreen: bool,
    /// Off unless turned on: the mini player's controls stay over its cover.
    #[serde(deserialize_with = "deserialize_off")]
    mini_player_controls: bool,
    /// On unless turned off: the mini player stays above other windows.
    #[serde(deserialize_with = "deserialize_on")]
    mini_player_on_top: bool,
    /// Each newer animation on or off and its length (Settings → Animations);
    /// left out of the file while all are as by default.
    #[serde(skip_serializing_if = "crate::ui::animations::Settings::is_default")]
    animations: crate::ui::animations::Settings,
    /// Widths the Album and Date added columns of track lists were dragged
    /// to; left out of the file while both are as by default.
    #[serde(
        skip_serializing_if = "TrackColumns::is_default",
        deserialize_with = "deserialize_track_columns"
    )]
    track_columns: TrackColumns,
    /// Off unless turned on: it takes Ctrl + volume keys from the system.
    #[serde(deserialize_with = "deserialize_off")]
    volume_keys: bool,
    /// Off unless the user turns it on: VK is told what is listened to.
    #[serde(deserialize_with = "deserialize_off")]
    share_listening: bool,
    /// Off unless the user turns it on: it changes the account's page.
    #[serde(deserialize_with = "deserialize_off")]
    broadcast: bool,
    /// The browser that receives non-music links while VK Fast handles web
    /// links: a desktop entry id on Linux, a ProgId on Windows.
    #[serde(
        deserialize_with = "deserialize_link_browser",
        skip_serializing_if = "String::is_empty"
    )]
    link_browser: String,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            shuffle: false,
            repeat: RepeatMode::Off,
            volume: DEFAULT_VOLUME,
            cubic_volume: true,
            cache_limit_mb: DEFAULT_CACHE_MB,
            cache_max_age_days: DEFAULT_CACHE_AGE_DAYS,
            language: String::new(),
            theme: String::new(),
            accent: String::new(),
            compact_seek_bar: DEFAULT_COMPACT_SEEK_BAR,
            time_left: false,
            system_titlebar: DEFAULT_SYSTEM_TITLEBAR,
            double_click_to_play: DEFAULT_DOUBLE_CLICK_TO_PLAY,
            minimize_to_tray: DEFAULT_MINIMIZE_TO_TRAY,
            logging_enabled: DEFAULT_LOGGING_ENABLED,
            discord_rpc_enabled: DEFAULT_DISCORD_RPC_ENABLED,
            local_remote: false,
            auto_updates: DEFAULT_AUTO_UPDATES,
            update_channel: UpdateChannel::Stable,
            start_page: StartPage::default(),
            mix_style: MixStyle::default(),
            quality: Quality::default(),
            vk_mix: None,
            update_check_hours: DEFAULT_UPDATE_CHECK_HOURS,
            middle_autoscroll: false,
            mix_after_queue: DEFAULT_MIX_AFTER_QUEUE,
            crossfade: false,
            crossfade_seconds: DEFAULT_CROSSFADE_SECONDS,
            loudness_normalization: false,
            explicit_badge: DEFAULT_EXPLICIT_BADGE,
            show_bitrate: false,
            search_history: true,
            popular_searches: true,
            deezer_covers: true,
            track_buttons_player: crate::ui::track_buttons::Set::PLAYER.bits(),
            track_buttons_lists: crate::ui::track_buttons::Set::LISTS.bits(),
            track_button_order: Vec::new(),
            download_dir: String::new(),
            local_music: false,
            local_music_dir: String::new(),
            local_music_cover: String::new(),
            ui_scale: DEFAULT_UI_SCALE,
            auto_ui_scale: false,
            animated_backdrop: DEFAULT_ANIMATED_BACKDROP,
            cover_opens_fullscreen: true,
            fullscreen_in_window: false,
            hide_player_in_fullscreen: false,
            mini_player_controls: false,
            mini_player_on_top: true,
            animations: crate::ui::animations::Settings::default(),
            track_columns: TrackColumns::default(),
            volume_keys: false,
            share_listening: false,
            broadcast: false,
            link_browser: String::new(),
            extra: serde_json::Map::new(),
        }
    }
}

fn deserialize_theme<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_str()
        .filter(|code| crate::ui::themes::valid_id(code))
        .unwrap_or_default()
        .to_owned())
}

fn deserialize_accent<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_str()
        .filter(|code| crate::ui::palette::parse_accent(code).is_some())
        .unwrap_or_default()
        .to_owned())
}

fn deserialize_link_browser<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_str()
        .filter(|id| crate::platform::link_router::valid_handler(id))
        .unwrap_or_default()
        .to_owned())
}

fn deserialize_repeat<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<RepeatMode, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn deserialize_volume<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_f64()
        .map(|volume| volume as f32)
        .filter(|volume| valid_volume(*volume))
        .unwrap_or(DEFAULT_VOLUME))
}

fn deserialize_cache_limit<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|limit| u32::try_from(limit).ok())
        .filter(|limit| *limit <= MAX_CACHE_MB)
        .unwrap_or(DEFAULT_CACHE_MB))
}

/// Widths dragged in a track list's column header, as shares of the room
/// for title, album and date, so they keep their proportions in any window.
/// `None` keeps a column's own width. The columns hidden from the header's
/// menu are here too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct TrackColumns {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<f32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_album: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_date: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_duration: bool,
}

impl TrackColumns {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Shares outside (0, 1) or not numbers read as unset.
    fn valid(self) -> Self {
        let share = |share: Option<f32>| {
            share.filter(|share| share.is_finite() && *share > 0.0 && *share < 1.0)
        };
        Self {
            album: share(self.album),
            date: share(self.date),
            ..self
        }
    }
}

fn deserialize_track_columns<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<TrackColumns, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value::<TrackColumns>(value)
        .map(TrackColumns::valid)
        .unwrap_or_default())
}

fn deserialize_update_check_hours<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u16, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|hours| u16::try_from(hours).ok())
        .filter(|hours| UPDATE_CHECK_CHOICES.contains(hours))
        .unwrap_or(DEFAULT_UPDATE_CHECK_HOURS))
}

fn deserialize_cache_max_age<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u16, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|days| u16::try_from(days).ok())
        .filter(|days| CACHE_AGE_CHOICES.contains(days))
        .unwrap_or(DEFAULT_CACHE_AGE_DAYS))
}

fn language_code(language: Language) -> &'static str {
    match language {
        Language::Russian => "ru",
        Language::English => "en",
    }
}

fn deserialize_language<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_str()
        .and_then(Language::from_code)
        .map(language_code)
        .unwrap_or_default()
        .to_owned())
}

fn valid_volume(volume: f32) -> bool {
    volume.is_finite() && (0.0..=1.0).contains(&volume)
}

/// Which Windows updates are offered: stable releases only, or GitHub's
/// pre-releases too (and stable ones whenever they are newer).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

/// The page the window opens on: Home unless another was chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StartPage {
    #[default]
    Home,
    Library,
}

impl StartPage {
    pub const ALL: [Self; 2] = [Self::Home, Self::Library];
}

/// How VK Mix looks on Home.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MixStyle {
    /// The big title over colours that run into the page.
    #[default]
    Gradient,
    /// A low strip across the page.
    Strip,
    /// A card among the shortcuts.
    Card,
    /// A strip with covers fanned out at its end.
    Fan,
}

impl MixStyle {
    pub const ALL: [Self; 4] = [Self::Gradient, Self::Strip, Self::Card, Self::Fan];
}

fn deserialize_mix_style<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<MixStyle, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn deserialize_start_page<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<StartPage, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn quality_before_choice() -> Quality {
    Quality::High
}

fn deserialize_quality<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Quality, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_else(|_| quality_before_choice()))
}

/// VK Mix settings, kept for the account that chose them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SavedMix {
    pub account_id: i64,
    pub mix_id: String,
    pub choices: Vec<crate::vk::api::MixChoice>,
}

impl SavedMix {
    /// Within the limits of what VK's settings themselves may hold.
    fn valid(&self) -> bool {
        let text = |text: &str| {
            !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
        };
        self.account_id > 0
            && text(&self.mix_id)
            && (1..=16).contains(&self.choices.len())
            && self
                .choices
                .iter()
                .all(|choice| text(&choice.category) && text(&choice.option) && text(&choice.title))
    }
}

fn deserialize_vk_mix<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SavedMix>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok().filter(SavedMix::valid))
}

fn deserialize_update_channel<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<UpdateChannel, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn deserialize_crossfade_seconds<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u8, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_u64()
        .filter(|seconds| (1..=u64::from(MAX_CROSSFADE_SECONDS)).contains(seconds))
        .map_or(DEFAULT_CROSSFADE_SECONDS, |seconds| seconds as u8))
}

fn deserialize_ui_scale<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u16, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_u64()
        .and_then(|scale| u16::try_from(scale).ok())
        .filter(|scale| UI_SCALE_RANGE.contains(scale))
        .unwrap_or(DEFAULT_UI_SCALE))
}

fn deserialize_track_buttons<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
    default: crate::ui::track_buttons::Set,
) -> Result<u16, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_u64()
        .and_then(|bits| u16::try_from(bits).ok())
        .map_or(default, crate::ui::track_buttons::Set::from_bits)
        .bits())
}

fn deserialize_player_buttons<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u16, D::Error> {
    deserialize_track_buttons(deserializer, crate::ui::track_buttons::Set::PLAYER)
}

fn deserialize_list_buttons<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u16, D::Error> {
    deserialize_track_buttons(deserializer, crate::ui::track_buttons::Set::LISTS)
}

/// An absolute folder of reasonable length, or empty (the default).
fn deserialize_download_dir<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_str()
        .filter(|path| valid_download_dir(path))
        .map(str::to_owned)
        .unwrap_or_default())
}

fn valid_download_dir(path: &str) -> bool {
    path.len() <= 4096 && !path.chars().any(char::is_control) && Path::new(path).is_absolute()
}

fn deserialize_local_cover<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_str()
        .filter(|name| crate::audio::local_music::valid_cover_name(name))
        .map(str::to_owned)
        .unwrap_or_default())
}

/// A switch that is on unless explicitly turned off.
fn deserialize_on<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_bool()
        .unwrap_or(true))
}

/// A switch that is off unless explicitly turned on.
fn deserialize_off<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_bool()
        .unwrap_or(false))
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid VK Fast preferences")
}

fn preferences_path() -> io::Result<PathBuf> {
    Ok(crate::storage::app_paths::config_dir()?.join("preferences.json"))
}

fn legacy_preferences_path() -> io::Result<PathBuf> {
    Ok(crate::storage::app_paths::state_dir()?.join("preferences.json"))
}

fn checked_parent(path: &Path, create: bool) -> io::Result<&Path> {
    let parent = path.parent().ok_or_else(invalid)?;
    if create {
        fs::create_dir_all(parent)?;
    }
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if create {
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        } else if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Preferences directory is not private",
            ));
        }
    }
    Ok(parent)
}

fn checked_target(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            Ok(Some(metadata))
        }
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn random_suffix() -> io::Result<String> {
    let mut bytes = [0_u8; 12];
    getrandom::fill(&mut bytes)
        .map_err(|_| io::Error::other("Preferences temporary file name unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

struct TemporaryFile(Option<PathBuf>);
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

fn write_at(path: &Path, preferences: &Preferences) -> io::Result<()> {
    write_mode_at(path, preferences, true).map(|_| ())
}

fn write_mode_at(path: &Path, preferences: &Preferences, replace: bool) -> io::Result<bool> {
    let bytes = serde_json::to_vec(preferences).map_err(|_| invalid())?;
    write_bytes_at(path, &bytes, MAX_BYTES, replace)
}

/// Publishes `bytes` as a private file at once: a fsynced temporary file
/// renamed (or, without `replace`, linked) into place.
fn write_bytes_at(path: &Path, bytes: &[u8], limit: u64, replace: bool) -> io::Result<bool> {
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    let parent = checked_parent(path, true)?;
    if checked_target(path)?.is_some() && !replace {
        return Ok(false);
    }
    let (mut file, mut temporary) = loop {
        let temporary_path = parent.join(format!(".preferences-{}.tmp", random_suffix()?));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temporary_path) {
            Ok(file) => break (file, TemporaryFile(Some(temporary_path))),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    let temporary_path = temporary.0.as_ref().ok_or_else(invalid)?;
    if replace {
        fs::rename(temporary_path, path)?;
    } else {
        // A same-directory hard link publishes an already-fsynced file without
        // replacing a config file another process created during migration.
        match fs::hard_link(temporary_path, path) {
            Ok(()) => fs::remove_file(temporary_path)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    temporary.0 = None;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(true)
}

fn read_bytes_at(path: &Path) -> io::Result<Option<Vec<u8>>> {
    read_limited_at(path, MAX_BYTES)
}

fn read_limited_at(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let Some(metadata) = checked_target(path)? else {
        return Ok(None);
    };
    checked_parent(path, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Preferences file is not private",
            ));
        }
    }
    if metadata.len() > limit {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    Ok(Some(bytes))
}

fn load_json_at(path: &Path) -> io::Result<Option<serde_json::Value>> {
    let Some(bytes) = read_bytes_at(path)? else {
        return Ok(None);
    };
    let preferences: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !preferences.is_object() {
        return Err(invalid());
    }
    Ok(Some(preferences))
}

fn load_preferences_at(path: &Path) -> io::Result<Option<Preferences>> {
    load_json_at(path)?
        .map(|json| serde_json::from_value(json).map_err(|_| invalid()))
        .transpose()
}

fn volume_from_json(json: &serde_json::Value) -> io::Result<Option<f32>> {
    let cubic = json.get("cubic_volume").and_then(|value| value.as_bool()) == Some(true);
    match json.get("volume") {
        Some(value) => value
            .as_f64()
            .map(|volume| volume as f32)
            .filter(|volume| valid_volume(*volume))
            // A linear gain saved before the cubic curve: the same loudness.
            .map(|volume| Some(if cubic { volume } else { volume.cbrt() }))
            .ok_or_else(invalid),
        None if json.get("cache_limit_mb").is_some()
            || json.get("language").is_some()
            || json.get("compact_seek_bar").is_some()
            || json.get("system_titlebar").is_some()
            || json.get("double_click_to_play").is_some()
            // Volume normalization was removed; old files still carry it.
            || json.get("normalize_volume").is_some()
            || json.get("minimize_to_tray").is_some()
            || json.get("logging_enabled").is_some()
            || json.get("discord_rpc_enabled").is_some()
            || json.get("auto_updates").is_some()
            || json.get("shuffle").is_some()
            || json.get("repeat").is_some() =>
        {
            Ok(Some(DEFAULT_VOLUME))
        }
        None => Err(invalid()),
    }
}

#[cfg(test)]
fn load_at(path: &Path) -> io::Result<Option<f32>> {
    let Some(json) = load_json_at(path)? else {
        return Ok(None);
    };
    volume_from_json(&json)
}

fn save_at(path: &Path, volume: f32) -> io::Result<()> {
    if !valid_volume(volume) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Volume must be finite and between zero and one",
        ));
    }
    update_at(path, |preferences| {
        preferences.volume = volume;
        preferences.cubic_volume = true;
    })
}

fn update_at(path: &Path, update: impl FnOnce(&mut Preferences)) -> io::Result<()> {
    let _guard = WRITES
        .lock()
        .map_err(|_| io::Error::other("Preferences writer unavailable"))?;
    let json = load_json_at(path)?;
    // Without a valid saved volume the default position is written, not an
    // old linear gain to convert later.
    let saved_volume = json
        .as_ref()
        .and_then(|json| json.get("volume")?.as_f64())
        .is_some_and(|volume| valid_volume(volume as f32));
    let mut preferences = json
        .map(|json| serde_json::from_value::<Preferences>(json).map_err(|_| invalid()))
        .transpose()?
        .unwrap_or_default();
    if !saved_volume {
        preferences.cubic_volume = true;
    }
    update(&mut preferences);
    write_at(path, &preferences)
}

fn save_cache_at(path: &Path, limit_mb: u32) -> io::Result<()> {
    if limit_mb > MAX_CACHE_MB {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Cache limit exceeds the five GiB maximum",
        ));
    }
    update_at(path, |preferences| preferences.cache_limit_mb = limit_mb)
}

fn save_language_at(path: &Path, language: Language) -> io::Result<()> {
    update_at(path, |preferences| {
        preferences.language = language_code(language).into();
    })
}

fn save_compact_seek_at(path: &Path, compact: bool) -> io::Result<()> {
    update_at(path, |preferences| preferences.compact_seek_bar = compact)
}

fn save_system_titlebar_at(path: &Path, system: bool) -> io::Result<()> {
    update_at(path, |preferences| preferences.system_titlebar = system)
}

fn save_double_click_at(path: &Path, double_click: bool) -> io::Result<()> {
    update_at(path, |preferences| {
        preferences.double_click_to_play = double_click
    })
}

fn save_minimize_to_tray_at(path: &Path, enabled: bool) -> io::Result<()> {
    update_at(path, |preferences| preferences.minimize_to_tray = enabled)
}

fn save_logging_at(path: &Path, enabled: bool) -> io::Result<()> {
    update_at(path, |preferences| preferences.logging_enabled = enabled)
}

fn save_discord_rpc_at(path: &Path, enabled: bool) -> io::Result<()> {
    update_at(path, |preferences| {
        preferences.discord_rpc_enabled = enabled
    })
}

fn migrate_at(legacy: &Path, destination: &Path) -> io::Result<()> {
    let _guard = WRITES
        .lock()
        .map_err(|_| io::Error::other("Preferences writer unavailable"))?;
    if checked_target(destination)?.is_some() {
        return Ok(());
    }
    let Some(original) = read_bytes_at(legacy)? else {
        return Ok(());
    };
    let json: serde_json::Value = serde_json::from_slice(&original).map_err(|_| invalid())?;
    if !json.is_object() {
        return Err(invalid());
    }
    let preferences: Preferences = serde_json::from_value(json).map_err(|_| invalid())?;
    if !write_mode_at(destination, &preferences, false)? {
        return Ok(());
    }
    // Do not delete changes saved by an older running version after our read.
    // Such a file can remain as a legacy copy; the new config always takes priority.
    remove_legacy_if_unchanged(legacy, &original)
}

fn remove_legacy_if_unchanged(legacy: &Path, original: &[u8]) -> io::Result<()> {
    if read_bytes_at(legacy)?.as_deref() == Some(original) {
        fs::remove_file(legacy)?;
        #[cfg(unix)]
        File::open(legacy.parent().ok_or_else(invalid)?)?.sync_all()?;
    }
    Ok(())
}

/// The equalizer's file: its curve and the user's presets, beside the
/// preferences but on its own, since presets outgrow their size limit.
const EQUALIZER_BYTES: u64 = 16 * 1024;

fn equalizer_path() -> io::Result<PathBuf> {
    let preferences = preferences_path()?;
    Ok(preferences
        .parent()
        .ok_or_else(invalid)?
        .join("equalizer.json"))
}

fn load_equalizer_at(path: &Path) -> io::Result<crate::audio::equalizer::Settings> {
    let Some(bytes) = read_limited_at(path, EQUALIZER_BYTES)? else {
        return Ok(crate::audio::equalizer::Settings::default());
    };
    let json: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !json.is_object() {
        return Err(invalid());
    }
    serde_json::from_value::<crate::audio::equalizer::Settings>(json)
        .map(crate::audio::equalizer::Settings::cleaned)
        .map_err(|_| invalid())
}

fn save_equalizer_at(path: &Path, settings: &crate::audio::equalizer::Settings) -> io::Result<()> {
    let bytes = serde_json::to_vec(&settings.clone().cleaned()).map_err(|_| invalid())?;
    let _guard = WRITES
        .lock()
        .map_err(|_| io::Error::other("Preferences writer unavailable"))?;
    write_bytes_at(path, &bytes, EQUALIZER_BYTES, true).map(|_| ())
}

/// Off and flat when there is no file or it cannot be read.
pub fn load_equalizer() -> crate::audio::equalizer::Settings {
    equalizer_path()
        .map(|path| small_file::load(&path, load_equalizer_at))
        .unwrap_or_default()
}

pub fn save_equalizer(settings: &crate::audio::equalizer::Settings) -> io::Result<()> {
    save_equalizer_at(&equalizer_path()?, settings)
}

/// The locally blocked artists (`blocked_artists`), beside the preferences.
const BLOCKED_ARTISTS_BYTES: u64 = 512 * 1024;

fn blocked_artists_path() -> io::Result<PathBuf> {
    let preferences = preferences_path()?;
    Ok(preferences
        .parent()
        .ok_or_else(invalid)?
        .join("blocked-artists.json"))
}

fn load_blocked_artists_at(path: &Path) -> io::Result<crate::storage::blocked_artists::Blocked> {
    let Some(bytes) = read_limited_at(path, BLOCKED_ARTISTS_BYTES)? else {
        return Ok(crate::storage::blocked_artists::Blocked::default());
    };
    serde_json::from_slice::<crate::storage::blocked_artists::Blocked>(&bytes)
        .map(crate::storage::blocked_artists::Blocked::cleaned)
        .map_err(|_| invalid())
}

fn save_blocked_artists_at(
    path: &Path,
    blocked: &crate::storage::blocked_artists::Blocked,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(blocked).map_err(|_| invalid())?;
    let _guard = WRITES
        .lock()
        .map_err(|_| io::Error::other("Preferences writer unavailable"))?;
    write_bytes_at(path, &bytes, BLOCKED_ARTISTS_BYTES, true).map(|_| ())
}

/// None blocked when there is no file or it cannot be read.
pub fn load_blocked_artists() -> crate::storage::blocked_artists::Blocked {
    blocked_artists_path()
        .map(|path| small_file::load(&path, load_blocked_artists_at))
        .unwrap_or_default()
}

pub static BLOCKED_ARTISTS_SAVES: small_file::Saves = small_file::Saves::new();

pub fn save_blocked_artists(blocked: &crate::storage::blocked_artists::Blocked) -> io::Result<()> {
    save_blocked_artists_at(&blocked_artists_path()?, blocked)
}

/// Local tracks saved to My music (`local_music_app`), newest first, beside
/// the preferences: keys only, made from the files' paths.
const LOCAL_LIKES_BYTES: u64 = 1024 * 1024;
const LOCAL_LIKES_MAX: usize = 20_000;

fn local_likes_path() -> io::Result<PathBuf> {
    let preferences = preferences_path()?;
    Ok(preferences
        .parent()
        .ok_or_else(invalid)?
        .join("local-likes.json"))
}

fn load_local_likes_at(path: &Path) -> io::Result<Vec<crate::audio::local_music::Like>> {
    let Some(bytes) = read_limited_at(path, LOCAL_LIKES_BYTES)? else {
        return Ok(Vec::new());
    };
    // The first version kept only keys: those have no place yet.
    let likes: Vec<crate::audio::local_music::Like> = serde_json::from_slice(&bytes)
        .or_else(|_| {
            serde_json::from_slice::<Vec<(i64, i64)>>(&bytes).map(|keys| {
                keys.into_iter()
                    .map(|key| crate::audio::local_music::Like {
                        key,
                        at: 0,
                        above: None,
                        after: None,
                    })
                    .collect()
            })
        })
        .map_err(|_| invalid())?;
    let mut seen = std::collections::HashSet::new();
    Ok(likes
        .into_iter()
        .filter(|like| crate::audio::local_music::is_local_key(like.key) && seen.insert(like.key))
        .map(|mut like| {
            like.above = like
                .above
                .filter(|above| !crate::audio::local_music::is_local_key(*above));
            like.after = like
                .after
                .filter(|after| !crate::audio::local_music::is_local_key(*after));
            like
        })
        .take(LOCAL_LIKES_MAX)
        .collect())
}

fn save_local_likes_at(path: &Path, keys: &[crate::audio::local_music::Like]) -> io::Result<()> {
    let keys = &keys[..keys.len().min(LOCAL_LIKES_MAX)];
    let bytes = serde_json::to_vec(keys).map_err(|_| invalid())?;
    let _guard = WRITES
        .lock()
        .map_err(|_| io::Error::other("Preferences writer unavailable"))?;
    write_bytes_at(path, &bytes, LOCAL_LIKES_BYTES, true).map(|_| ())
}

/// None saved when there is no file or it cannot be read.
pub fn load_local_likes() -> Vec<crate::audio::local_music::Like> {
    local_likes_path()
        .map(|path| small_file::load(&path, load_local_likes_at))
        .unwrap_or_default()
}

pub static LOCAL_LIKES_SAVES: small_file::Saves = small_file::Saves::new();

pub fn save_local_likes(keys: &[crate::audio::local_music::Like]) -> io::Result<()> {
    save_local_likes_at(&local_likes_path()?, keys)
}

/// The local files' own order, set by dragging their rows: keys only,
/// beside the preferences.
fn local_order_path() -> io::Result<PathBuf> {
    let preferences = preferences_path()?;
    Ok(preferences
        .parent()
        .ok_or_else(invalid)?
        .join("local-order.json"))
}

fn load_local_order_at(path: &Path) -> io::Result<Vec<(i64, i64)>> {
    let Some(bytes) = read_limited_at(path, LOCAL_LIKES_BYTES)? else {
        return Ok(Vec::new());
    };
    let keys: Vec<(i64, i64)> = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let mut seen = std::collections::HashSet::new();
    Ok(keys
        .into_iter()
        .filter(|key| crate::audio::local_music::is_local_key(*key) && seen.insert(*key))
        .take(LOCAL_LIKES_MAX)
        .collect())
}

fn save_local_order_at(path: &Path, keys: &[(i64, i64)]) -> io::Result<()> {
    let keys = &keys[..keys.len().min(LOCAL_LIKES_MAX)];
    let bytes = serde_json::to_vec(keys).map_err(|_| invalid())?;
    let _guard = WRITES
        .lock()
        .map_err(|_| io::Error::other("Preferences writer unavailable"))?;
    write_bytes_at(path, &bytes, LOCAL_LIKES_BYTES, true).map(|_| ())
}

/// None saved when there is no file or it cannot be read.
pub fn load_local_order() -> Vec<(i64, i64)> {
    local_order_path()
        .map(|path| small_file::load(&path, load_local_order_at))
        .unwrap_or_default()
}

pub static LOCAL_ORDER_SAVES: small_file::Saves = small_file::Saves::new();

pub fn save_local_order(keys: &[(i64, i64)]) -> io::Result<()> {
    save_local_order_at(&local_order_path()?, keys)
}

#[derive(Default)]
pub struct Snapshot {
    prefs: Preferences,
    volume: Option<f32>,
}

impl Snapshot {
    fn from_path(path: &Path) -> Self {
        let Ok(Some(json)) = load_json_at(path) else {
            return Self::default();
        };
        let volume = volume_from_json(&json).ok().flatten();
        let prefs = serde_json::from_value(json).unwrap_or_default();
        Self { prefs, volume }
    }

    pub fn volume(&self) -> Option<f32> {
        self.volume
    }

    pub fn playback_modes(&self) -> (bool, RepeatMode) {
        if cfg!(test) {
            return (false, RepeatMode::Off);
        }
        (self.prefs.shuffle, self.prefs.repeat)
    }

    pub fn cache_limit_mb(&self) -> u32 {
        self.prefs.cache_limit_mb
    }

    pub fn cache_max_age_days(&self) -> u16 {
        self.prefs.cache_max_age_days
    }

    pub fn language(&self) -> Language {
        Language::from_code(&self.prefs.language).unwrap_or_else(Language::system)
    }

    pub fn theme(&self) -> Theme {
        Theme::from_code(&self.prefs.theme).unwrap_or_default()
    }

    pub fn accent(&self) -> eframe::egui::Color32 {
        crate::ui::palette::parse_accent(&self.prefs.accent)
            .unwrap_or(crate::ui::palette::THEME_ACCENT)
    }

    pub fn compact_seek_bar(&self) -> bool {
        self.prefs.compact_seek_bar
    }

    pub fn time_left(&self) -> bool {
        self.prefs.time_left
    }

    /// Never on macOS: the setting is hidden there (`settings_search`).
    pub fn system_titlebar(&self) -> bool {
        !cfg!(target_os = "macos") && self.prefs.system_titlebar
    }

    pub fn double_click_to_play(&self) -> bool {
        self.prefs.double_click_to_play
    }

    /// On macOS closing the window never quits, as with every Mac app: the
    /// app stays in the Dock until it is quit.
    pub fn minimize_to_tray(&self) -> bool {
        cfg!(target_os = "macos") || self.prefs.minimize_to_tray
    }

    pub fn logging_enabled(&self) -> bool {
        self.prefs.logging_enabled
    }

    pub fn local_remote(&self) -> bool {
        self.prefs.local_remote
    }

    pub fn discord_rpc_enabled(&self) -> bool {
        self.prefs.discord_rpc_enabled
    }

    pub fn mix_after_queue(&self) -> bool {
        self.prefs.mix_after_queue
    }

    pub fn crossfade(&self) -> (bool, u8) {
        (self.prefs.crossfade, self.prefs.crossfade_seconds)
    }

    pub fn loudness_normalization(&self) -> bool {
        self.prefs.loudness_normalization
    }

    pub fn ui_scale(&self) -> u16 {
        self.prefs.ui_scale
    }

    pub fn auto_ui_scale(&self) -> bool {
        self.prefs.auto_ui_scale
    }

    pub fn search_lists(&self) -> (bool, bool) {
        (self.prefs.search_history, self.prefs.popular_searches)
    }

    pub fn track_buttons(&self) -> (crate::ui::track_buttons::Set, crate::ui::track_buttons::Set) {
        (
            crate::ui::track_buttons::Set::from_bits(self.prefs.track_buttons_player),
            crate::ui::track_buttons::Set::from_bits(self.prefs.track_buttons_lists),
        )
    }

    pub fn track_button_order(&self) -> crate::ui::track_buttons::Order {
        crate::storage::choice_order::complete(
            self.prefs.track_button_order.iter().copied(),
            crate::ui::track_buttons::Button::ALL,
        )
    }

    pub fn download_dir(&self) -> String {
        self.prefs.download_dir.clone()
    }

    pub fn local_music(&self) -> (bool, String) {
        (self.prefs.local_music, self.prefs.local_music_dir.clone())
    }

    pub fn local_cover(&self) -> String {
        self.prefs.local_music_cover.clone()
    }

    pub fn explicit_badge(&self) -> bool {
        self.prefs.explicit_badge
    }

    pub fn show_bitrate(&self) -> bool {
        self.prefs.show_bitrate
    }

    pub fn deezer_covers(&self) -> bool {
        self.prefs.deezer_covers
    }

    pub fn volume_keys(&self) -> bool {
        self.prefs.volume_keys
    }

    pub fn animated_backdrop(&self) -> bool {
        self.prefs.animated_backdrop
    }

    pub fn cover_opens_fullscreen(&self) -> bool {
        self.prefs.cover_opens_fullscreen
    }

    pub fn animations(&self) -> crate::ui::animations::Settings {
        self.prefs.animations
    }

    pub fn track_columns(&self) -> TrackColumns {
        self.prefs.track_columns
    }

    pub fn fullscreen_in_window(&self) -> bool {
        self.prefs.fullscreen_in_window
    }

    pub fn hide_player_in_fullscreen(&self) -> bool {
        self.prefs.hide_player_in_fullscreen
    }

    pub fn mini_player_controls(&self) -> bool {
        self.prefs.mini_player_controls
    }

    pub fn mini_player_on_top(&self) -> bool {
        self.prefs.mini_player_on_top
    }

    pub fn share_listening(&self) -> bool {
        self.prefs.share_listening
    }

    pub fn broadcast(&self) -> bool {
        self.prefs.broadcast
    }

    pub fn middle_autoscroll(&self) -> bool {
        self.prefs.middle_autoscroll
    }

    #[cfg(any(windows, target_os = "macos", test))]
    pub fn auto_updates(&self) -> bool {
        self.prefs.auto_updates
    }

    #[cfg(any(windows, target_os = "macos", test))]
    pub fn update_check_hours(&self) -> u16 {
        self.prefs.update_check_hours
    }

    pub fn vk_mix(&self) -> Option<SavedMix> {
        self.prefs.vk_mix.clone()
    }

    pub fn quality(&self) -> Quality {
        self.prefs.quality
    }

    pub fn start_page(&self) -> StartPage {
        self.prefs.start_page
    }

    pub fn mix_style(&self) -> MixStyle {
        self.prefs.mix_style
    }

    #[cfg(any(windows, target_os = "macos", test))]
    pub fn update_channel(&self) -> UpdateChannel {
        self.prefs.update_channel
    }
}

pub fn load_snapshot() -> Snapshot {
    preferences_path()
        .map(|path| Snapshot::from_path(&path))
        .unwrap_or_default()
}

pub fn save_playback_modes(shuffle: bool, repeat: RepeatMode) -> io::Result<()> {
    save_playback_modes_at(&preferences_path()?, shuffle, repeat)
}

fn save_playback_modes_at(path: &Path, shuffle: bool, repeat: RepeatMode) -> io::Result<()> {
    update_at(path, |prefs| {
        prefs.shuffle = shuffle;
        prefs.repeat = repeat;
    })
}

pub fn save_volume(volume: f32) -> io::Result<()> {
    save_at(&preferences_path()?, volume)
}

pub fn save_cache_limit_mb(limit_mb: u32) -> io::Result<()> {
    save_cache_at(&preferences_path()?, limit_mb)
}

pub fn save_cache_max_age_days(days: u16) -> io::Result<()> {
    save_cache_age_at(&preferences_path()?, days)
}

fn save_cache_age_at(path: &Path, days: u16) -> io::Result<()> {
    if !CACHE_AGE_CHOICES.contains(&days) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Not one of the cache age choices",
        ));
    }
    update_at(path, |preferences| preferences.cache_max_age_days = days)
}

pub fn save_language(language: Language) -> io::Result<()> {
    save_language_at(&preferences_path()?, language)
}

pub fn save_theme(theme: Theme) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.theme = theme.code().to_owned()
    })
}

pub fn save_accent(accent: eframe::egui::Color32) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.accent = crate::ui::palette::accent_code(accent)
    })
}

pub fn save_compact_seek_bar(compact: bool) -> io::Result<()> {
    save_compact_seek_at(&preferences_path()?, compact)
}

pub fn save_time_left(left: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.time_left = left
    })
}

pub fn save_system_titlebar(system: bool) -> io::Result<()> {
    save_system_titlebar_at(&preferences_path()?, system)
}

pub fn save_double_click_to_play(double_click: bool) -> io::Result<()> {
    save_double_click_at(&preferences_path()?, double_click)
}

pub fn save_minimize_to_tray(enabled: bool) -> io::Result<()> {
    save_minimize_to_tray_at(&preferences_path()?, enabled)
}

pub fn save_logging_enabled(enabled: bool) -> io::Result<()> {
    save_logging_at(&preferences_path()?, enabled)
}

pub fn save_local_remote(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.local_remote = enabled
    })
}

pub fn save_discord_rpc_enabled(enabled: bool) -> io::Result<()> {
    save_discord_rpc_at(&preferences_path()?, enabled)
}

pub fn save_crossfade(enabled: bool, seconds: u8) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.crossfade = enabled;
        preferences.crossfade_seconds = seconds.clamp(1, MAX_CROSSFADE_SECONDS);
    })
}

pub fn save_loudness_normalization(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.loudness_normalization = enabled
    })
}

pub fn save_auto_ui_scale(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.auto_ui_scale = enabled;
    })
}

pub fn save_ui_scale(scale: u16) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.ui_scale = scale.clamp(*UI_SCALE_RANGE.start(), *UI_SCALE_RANGE.end());
    })
}

pub fn save_mix_after_queue(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.mix_after_queue = enabled
    })
}

pub fn save_search_lists(history: bool, popular: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.search_history = history;
        preferences.popular_searches = popular;
    })
}

pub fn save_track_buttons(
    player: crate::ui::track_buttons::Set,
    lists: crate::ui::track_buttons::Set,
) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.track_buttons_player = player.bits();
        preferences.track_buttons_lists = lists.bits();
    })
}

pub fn save_track_button_order(order: crate::ui::track_buttons::Order) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.track_button_order = if order == crate::ui::track_buttons::Button::ALL {
            Vec::new()
        } else {
            order.to_vec()
        };
    })
}

pub fn save_download_dir(path: &str) -> io::Result<()> {
    if !path.is_empty() && !valid_download_dir(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid folder",
        ));
    }
    update_at(&preferences_path()?, |preferences| {
        preferences.download_dir = path.to_owned()
    })
}

pub fn save_local_cover(name: &str) -> io::Result<()> {
    if !name.is_empty() && !crate::audio::local_music::valid_cover_name(name) {
        return Err(invalid());
    }
    update_at(&preferences_path()?, |preferences| {
        preferences.local_music_cover = name.to_owned()
    })
}

pub fn save_local_music(enabled: bool, path: &str) -> io::Result<()> {
    if !path.is_empty() && !valid_download_dir(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid folder",
        ));
    }
    update_at(&preferences_path()?, |preferences| {
        preferences.local_music = enabled;
        preferences.local_music_dir = path.to_owned();
    })
}

pub fn save_explicit_badge(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.explicit_badge = enabled
    })
}

pub fn save_show_bitrate(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.show_bitrate = enabled
    })
}

pub fn save_deezer_covers(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.deezer_covers = enabled
    })
}

pub fn save_volume_keys(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.volume_keys = enabled
    })
}

pub fn save_animated_backdrop(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.animated_backdrop = enabled
    })
}

pub fn save_cover_opens_fullscreen(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.cover_opens_fullscreen = enabled
    })
}

pub fn save_animations(animations: crate::ui::animations::Settings) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.animations = animations
    })
}

pub fn save_track_columns(columns: TrackColumns) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.track_columns = columns.valid()
    })
}

pub fn save_fullscreen_in_window(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.fullscreen_in_window = enabled
    })
}

pub fn save_hide_player_in_fullscreen(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.hide_player_in_fullscreen = enabled
    })
}

pub fn save_mini_player_controls(stay: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.mini_player_controls = stay
    })
}

pub fn save_mini_player_on_top(on_top: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.mini_player_on_top = on_top
    })
}

pub fn save_share_listening(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.share_listening = enabled
    })
}

pub fn save_broadcast(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.broadcast = enabled
    })
}

pub fn save_middle_autoscroll(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.middle_autoscroll = enabled
    })
}

#[cfg(any(windows, target_os = "macos", test))]
pub fn save_auto_updates(enabled: bool) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.auto_updates = enabled
    })
}

#[cfg(any(windows, target_os = "macos", test))]
pub fn save_update_check_hours(hours: u16) -> io::Result<()> {
    if !UPDATE_CHECK_CHOICES.contains(&hours) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid update check interval",
        ));
    }
    update_at(&preferences_path()?, |preferences| {
        preferences.update_check_hours = hours
    })
}

pub fn save_vk_mix(mix: Option<SavedMix>) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| preferences.vk_mix = mix)
}

pub fn save_quality(quality: Quality) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.quality = quality
    })
}

pub fn save_mix_style(style: MixStyle) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.mix_style = style
    })
}

pub fn save_start_page(page: StartPage) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.start_page = page
    })
}

#[cfg(any(windows, target_os = "macos", test))]
pub fn save_update_channel(channel: UpdateChannel) -> io::Result<()> {
    update_at(&preferences_path()?, |preferences| {
        preferences.update_channel = channel
    })
}

pub fn load_link_browser() -> Option<String> {
    if cfg!(test) {
        return None;
    }
    preferences_path()
        .ok()
        .and_then(|path| load_preferences_at(&path).ok().flatten())
        .map(|preferences| preferences.link_browser)
        .filter(|id| crate::platform::link_router::valid_handler(id))
}

pub fn save_link_browser(id: &str) -> io::Result<()> {
    if !crate::platform::link_router::valid_handler(id) {
        return Err(invalid());
    }
    update_at(&preferences_path()?, |preferences| {
        preferences.link_browser = id.to_owned()
    })
}

/// Explicit startup migration. Loaders never create, move, or remove files.
pub fn migrate_legacy() -> io::Result<()> {
    let destination = preferences_path()?;
    if checked_target(&destination)?.is_some() {
        return Ok(());
    }
    migrate_at(&legacy_preferences_path()?, &destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);
    impl TestDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "vk-fast-preferences-test-{}",
                random_suffix().unwrap()
            ));
            fs::create_dir(&path).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            Self(path)
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn update_checks_run_every_six_hours_unless_another_choice_was_saved() {
        for json in [
            r#"{}"#,
            r#"{"update_check_hours":5}"#,
            r#"{"update_check_hours":"1"}"#,
            r#"{"update_check_hours":-1}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.update_check_hours, DEFAULT_UPDATE_CHECK_HOURS);
        }
        for hours in UPDATE_CHECK_CHOICES {
            let preferences: Preferences =
                serde_json::from_str(&format!(r#"{{"update_check_hours":{hours}}}"#)).unwrap();
            assert_eq!(preferences.update_check_hours, hours);
        }
        assert!(save_update_check_hours(5).is_err());
    }

    #[test]
    fn a_first_start_plays_aac_and_an_update_keeps_mp3_until_another_is_chosen() {
        for json in [r#"{}"#, r#"{"quality":"hires"}"#, r#"{"quality":1}"#] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.quality, Quality::High);
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        // No file yet: the first start, and saving something else keeps it.
        assert_eq!(Snapshot::from_path(&path).quality(), Quality::Medium);
        save_at(&path, 0.375).unwrap();
        assert_eq!(Snapshot::from_path(&path).quality(), Quality::Medium);
        for quality in Quality::ALL {
            update_at(&path, |preferences| preferences.quality = quality).unwrap();
            assert_eq!(Snapshot::from_path(&path).quality(), quality);
        }
        update_at(&path, |preferences| preferences.quality = Quality::Lossless).unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains(r#""quality":"lossless""#)
        );
    }

    #[test]
    fn the_start_page_is_home_unless_another_was_chosen() {
        // "search" was one before the search page went.
        for json in [
            r#"{}"#,
            r#"{"start_page":"queue"}"#,
            r#"{"start_page":"search"}"#,
            r#"{"start_page":3}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.start_page, StartPage::Home);
        }
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for page in StartPage::ALL {
            update_at(&path, |preferences| preferences.start_page = page).unwrap();
            assert_eq!(Snapshot::from_path(&path).start_page(), page);
        }
        update_at(&path, |preferences| {
            preferences.start_page = StartPage::Library
        })
        .unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains(r#""start_page":"library""#)
        );
    }

    #[test]
    fn vk_mix_settings_are_kept_and_broken_ones_are_dropped() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        let mix = SavedMix {
            account_id: 42,
            mix_id: "common".into(),
            choices: vec![crate::vk::api::MixChoice {
                category: "mood".into(),
                option: "active".into(),
                title: "Активно".into(),
            }],
        };
        update_at(&path, |preferences| preferences.vk_mix = Some(mix.clone())).unwrap();
        assert_eq!(Snapshot::from_path(&path).vk_mix(), Some(mix));
        update_at(&path, |preferences| preferences.vk_mix = None).unwrap();
        assert_eq!(Snapshot::from_path(&path).vk_mix(), None);
        for json in [
            r#"{"vk_mix":7}"#,
            r#"{"vk_mix":{"account_id":42,"mix_id":"common","choices":[]}}"#,
            r#"{"vk_mix":{"account_id":0,"mix_id":"common",
                "choices":[{"category":"a","option":"b","title":"c"}]}}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.vk_mix, None);
        }
    }

    #[test]
    fn the_update_channel_is_stable_unless_beta_was_chosen() {
        for json in [
            r#"{}"#,
            r#"{"update_channel":"nightly"}"#,
            r#"{"update_channel":7}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.update_channel, UpdateChannel::Stable);
        }
        let preferences: Preferences =
            serde_json::from_str(r#"{"update_channel":"beta"}"#).unwrap();
        assert_eq!(preferences.update_channel, UpdateChannel::Beta);
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        update_at(&path, |preferences| {
            preferences.update_channel = UpdateChannel::Beta
        })
        .unwrap();
        save_at(&path, 0.4).unwrap();
        assert_eq!(
            Snapshot::from_path(&path).update_channel(),
            UpdateChannel::Beta
        );
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains(r#""update_channel":"beta""#)
        );
    }

    #[test]
    fn automatic_updates_default_on_and_explicit_opt_out_survives_other_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [
            r#"{}"#,
            r#"{"volume":0.2}"#,
            r#"{"auto_updates":"invalid"}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert!(preferences.auto_updates);
        }
        update_at(&path, |preferences| preferences.auto_updates = false).unwrap();
        save_at(&path, 0.375).unwrap();
        save_playback_modes_at(&path, true, RepeatMode::All).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(!restored.auto_updates);
        assert_eq!(restored.volume, 0.375);
        assert!(restored.shuffle);
    }

    #[test]
    fn a_linear_volume_from_before_the_cubic_curve_keeps_its_loudness() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.25).unwrap();
        fs::write(&path, r#"{"volume":0.125,"shuffle":true}"#).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(0.5));
        // Other settings keep the old gain unconverted until volume is saved.
        save_playback_modes_at(&path, false, RepeatMode::Off).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(0.5));
        save_at(&path, 0.5).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(0.5));

        // A file that never held a volume starts from the default position.
        fs::write(&path, r#"{"shuffle":true}"#).unwrap();
        save_playback_modes_at(&path, false, RepeatMode::Off).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
        fs::remove_file(&path).unwrap();
        save_playback_modes_at(&path, false, RepeatMode::Off).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
    }

    #[test]
    fn crossfade_is_off_at_six_seconds_by_default_and_keeps_a_valid_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vk-fast/preferences.json");
        for json in [
            r#"{}"#,
            r#"{"crossfade":"yes","crossfade_seconds":0}"#,
            r#"{"crossfade_seconds":99}"#,
            r#"{"crossfade_seconds":-3}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert!(!preferences.crossfade);
            assert_eq!(preferences.crossfade_seconds, DEFAULT_CROSSFADE_SECONDS);
        }
        update_at(&path, |preferences| {
            preferences.crossfade = true;
            preferences.crossfade_seconds = 9;
        })
        .unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(restored.crossfade);
        assert_eq!(restored.crossfade_seconds, 9);
    }

    #[test]
    fn equalizer_settings_round_trip_beside_the_preferences_and_bad_files_read_as_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vk-fast/equalizer.json");
        assert_eq!(
            load_equalizer_at(&path).unwrap(),
            crate::audio::equalizer::Settings::default()
        );
        let mut settings = crate::audio::equalizer::Settings {
            enabled: true,
            gains: crate::audio::equalizer::Builtin::Rock.gains(),
            presets: Vec::new(),
        };
        for index in 0..crate::audio::equalizer::MAX_PRESETS {
            assert!(
                settings.save_preset(
                    &"Длинное имя пресета "
                        .repeat(3)
                        .replace("пресета", &index.to_string())
                )
            );
        }
        save_equalizer_at(&path, &settings).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        }
        assert_eq!(load_equalizer_at(&path).unwrap(), settings);
        for bad in [&b"[]"[..], b"{\"gains\":[1,2]}", b"not json"] {
            fs::write(&path, bad).unwrap();
            assert!(load_equalizer_at(&path).is_err());
        }
        fs::write(
            &path,
            br#"{"enabled":true,"gains":[99,0,0,0,0,0,0,0,0,0],"future":1}"#,
        )
        .unwrap();
        let loaded = load_equalizer_at(&path).unwrap();
        assert!(loaded.enabled);
        assert_eq!(loaded.gains[0], crate::audio::equalizer::MAX_DB);
    }

    #[test]
    fn vk_mix_keeps_its_look_and_an_unknown_one_reads_as_the_usual() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        for json in ["{}", r#"{"mix_style":"tile"}"#, r#"{"mix_style":7}"#] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.mix_style, MixStyle::Gradient, "{json}");
        }
        for style in MixStyle::ALL {
            update_at(&path, |preferences| preferences.mix_style = style).unwrap();
            let loaded = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(loaded.mix_style, style);
        }
    }

    #[test]
    fn dragged_track_columns_are_kept_and_bad_widths_read_as_unset() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        for json in [
            r#"{}"#,
            r#"{"track_columns":"invalid"}"#,
            r#"{"track_columns":{"album":1.5,"date":-0.1}}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.track_columns, TrackColumns::default(), "{json}");
        }
        let columns = TrackColumns {
            album: Some(0.3),
            hide_date: true,
            ..Default::default()
        };
        update_at(&path, |preferences| preferences.track_columns = columns).unwrap();
        assert_eq!(
            load_preferences_at(&path).unwrap().unwrap().track_columns,
            columns
        );
        update_at(&path, |preferences| {
            preferences.track_columns = TrackColumns::default()
        })
        .unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("track_columns")
        );
    }

    #[test]
    fn the_animations_are_all_on_by_default_and_their_choices_are_kept() {
        use crate::ui::animations::{Kind, Setting, Settings};
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [r#"{}"#, r#"{"animations":"invalid"}"#] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.animations, Settings::default());
        }
        let mut animations = Settings::default();
        animations.set(
            Kind::AlbumCover,
            Setting {
                on: false,
                ms: 1200,
            },
        );
        update_at(&path, |preferences| preferences.animations = animations).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert_eq!(restored.animations, animations);
    }

    #[test]
    fn the_cover_opens_fullscreen_unless_turned_off() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [
            r#"{}"#,
            r#"{"cover_opens_fullscreen":"invalid","fullscreen_in_window":"invalid","hide_player_in_fullscreen":"invalid","mini_player_controls":"invalid","mini_player_on_top":"invalid"}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert!(preferences.cover_opens_fullscreen);
            assert!(!preferences.fullscreen_in_window);
            assert!(!preferences.hide_player_in_fullscreen);
            assert!(!preferences.mini_player_controls);
            assert!(preferences.mini_player_on_top);
        }
        update_at(&path, |preferences| {
            preferences.cover_opens_fullscreen = false;
            preferences.fullscreen_in_window = true;
            preferences.hide_player_in_fullscreen = true;
            preferences.mini_player_controls = true;
            preferences.mini_player_on_top = false;
        })
        .unwrap();
        save_at(&path, 0.375).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(
            !restored.cover_opens_fullscreen
                && restored.fullscreen_in_window
                && restored.hide_player_in_fullscreen
                && restored.mini_player_controls
                && !restored.mini_player_on_top
        );
        assert_eq!(restored.volume, 0.375);
    }

    #[test]
    fn volume_keys_default_off_and_turning_them_on_survives_other_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [r#"{}"#, r#"{"volume_keys":"invalid"}"#] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert!(!preferences.volume_keys);
        }
        update_at(&path, |preferences| preferences.volume_keys = true).unwrap();
        save_at(&path, 0.375).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(restored.volume_keys);
        assert_eq!(restored.volume, 0.375);
    }

    #[test]
    fn animated_backdrop_defaults_on_and_turning_it_off_survives_other_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [r#"{}"#, r#"{"animated_backdrop":"invalid"}"#] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert!(preferences.animated_backdrop);
        }
        update_at(&path, |preferences| preferences.animated_backdrop = false).unwrap();
        save_at(&path, 0.375).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(!restored.animated_backdrop);
        assert_eq!(restored.volume, 0.375);
    }

    #[test]
    fn theme_defaults_to_dark_and_a_chosen_theme_survives_other_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [
            r#"{}"#,
            r#"{"theme":"white"}"#,
            r#"{"theme":7}"#,
            r#"{"theme":null}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(Theme::from_code(&preferences.theme), None);
        }
        // The default theme writes nothing new to an old file.
        assert!(
            !serde_json::to_string(&Preferences::default())
                .unwrap()
                .contains("theme")
        );
        for code in Theme::all().map(Theme::code).chain(["night-drive"]) {
            update_at(&path, |preferences| preferences.theme = code.to_owned()).unwrap();
            save_at(&path, 0.375).unwrap();
            let restored = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(restored.theme, code);
            assert_eq!(restored.volume, 0.375);
        }
        let restored: Preferences = serde_json::from_str(r#"{"theme":"oled"}"#).unwrap();
        assert_eq!(restored.theme, "oled");
    }

    #[test]
    fn accent_defaults_to_blue_and_a_chosen_accent_survives_theme_and_other_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [
            r#"{}"#,
            r#"{"accent":"gold"}"#,
            r#"{"accent":3}"#,
            r##"{"accent":"#12345"}"##,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(crate::ui::palette::parse_accent(&preferences.accent), None);
        }
        let custom: Preferences = serde_json::from_str(r##"{"accent":"#e01f7a"}"##).unwrap();
        assert_eq!(
            crate::ui::palette::parse_accent(&custom.accent),
            Some(eframe::egui::Color32::from_rgb(0xe0, 0x1f, 0x7a))
        );
        assert!(
            !serde_json::to_string(&Preferences::default())
                .unwrap()
                .contains("accent")
        );
        update_at(&path, |preferences| preferences.theme = "oled".to_owned()).unwrap();
        for accent in Accent::ALL {
            update_at(&path, |preferences| {
                preferences.accent = accent.code().to_owned()
            })
            .unwrap();
            save_at(&path, 0.375).unwrap();
            let restored = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(Accent::from_code(&restored.accent), Some(accent));
            assert_eq!(restored.theme, "oled");
            assert_eq!(restored.volume, 0.375);
        }
    }

    #[test]
    fn ui_scale_defaults_to_100_and_ignores_values_out_of_range() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [
            r#"{}"#,
            r#"{"ui_scale":"big"}"#,
            r#"{"ui_scale":10}"#,
            r#"{"ui_scale":900}"#,
            r#"{"ui_scale":-5}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(preferences.ui_scale, DEFAULT_UI_SCALE, "{json}");
        }
        update_at(&path, |preferences| preferences.ui_scale = 125).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert_eq!(restored.ui_scale, 125);
        // Following the monitor is off unless turned on, and kept apart.
        assert!(!restored.auto_ui_scale);
        let odd: Preferences = serde_json::from_str(r#"{"auto_ui_scale":"yes"}"#).unwrap();
        assert!(!odd.auto_ui_scale);
        update_at(&path, |preferences| preferences.auto_ui_scale = true).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(restored.auto_ui_scale && restored.ui_scale == 125);
    }

    #[test]
    fn blocked_artists_round_trip_and_a_broken_file_blocks_nobody() {
        let directory = TestDirectory::new();
        let path = directory.0.join("blocked-artists.json");
        assert!(load_blocked_artists_at(&path).unwrap().is_empty());
        let mut blocked = crate::storage::blocked_artists::Blocked::default();
        blocked.toggle(&crate::model::ArtistRef {
            id: "101".into(),
            name: "Synthetic Artist".into(),
        });
        save_blocked_artists_at(&path, &blocked).unwrap();
        assert_eq!(load_blocked_artists_at(&path).unwrap(), blocked);
        std::fs::write(&path, b"not json").unwrap();
        assert!(load_blocked_artists_at(&path).is_err());
    }

    #[test]
    fn track_buttons_and_the_download_folder_have_defaults_and_survive_bad_values() {
        let preferences: Preferences = serde_json::from_str(
            r#"{"track_buttons_player":"x","track_buttons_lists":70000,"download_dir":"relative/dir","track_button_order":["mix","unknown",3,"mix"]}"#,
        )
        .unwrap();
        assert_eq!(
            preferences.track_buttons_player,
            crate::ui::track_buttons::Set::PLAYER.bits()
        );
        assert_eq!(
            preferences.track_buttons_lists,
            crate::ui::track_buttons::Set::LISTS.bits()
        );
        use crate::ui::track_buttons::Button;
        assert_eq!(preferences.track_button_order, [Button::Mix, Button::Mix]);
        let order =
            crate::storage::choice_order::complete(preferences.track_button_order, Button::ALL);
        assert_eq!(order[..3], [Button::Mix, Button::Like, Button::Dislike]);
        let default = crate::ui::track_buttons::Set::PLAYER.bits();
        assert!(preferences.download_dir.is_empty());
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        let folder = directory.0.join("music").to_string_lossy().into_owned();
        update_at(&path, |preferences| {
            preferences.track_buttons_lists = 0x209;
            preferences.download_dir = folder.clone();
        })
        .unwrap();
        save_at(&path, 0.5).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert_eq!(restored.track_buttons_lists, 0x209);
        assert_eq!(restored.track_buttons_player, default);
        assert_eq!(restored.download_dir, folder);
    }

    #[test]
    fn local_likes_round_trip_and_keep_only_local_keys() {
        let directory = TestDirectory::new();
        let path = directory.0.join("local-likes.json");
        assert!(load_local_likes_at(&path).unwrap().is_empty());
        let like = |id, above| crate::audio::local_music::Like {
            key: (0, id),
            at: 1_700_000_000,
            above,
            after: None,
        };
        let likes = [like(-5, Some((42, 9))), like(-7, None)];
        save_local_likes_at(&path, &likes).unwrap();
        assert_eq!(load_local_likes_at(&path).unwrap(), likes);
        // The first version's keys still load, with no place yet.
        std::fs::write(&path, b"[[0,-5],[42,7],[0,-5],[0,3]]").unwrap();
        let old = load_local_likes_at(&path).unwrap();
        assert_eq!(old.len(), 1);
        assert_eq!((old[0].key, old[0].above), ((0, -5), None));
        std::fs::write(&path, b"not json").unwrap();
        assert!(load_local_likes_at(&path).is_err());
    }

    #[test]
    fn the_local_order_round_trips_with_local_keys_only() {
        let directory = TestDirectory::new();
        let path = directory.0.join("local-order.json");
        assert!(load_local_order_at(&path).unwrap().is_empty());
        save_local_order_at(&path, &[(0, -5), (0, -7)]).unwrap();
        assert_eq!(load_local_order_at(&path).unwrap(), [(0, -5), (0, -7)]);
        std::fs::write(&path, b"[[0,-5],[42,7],[0,-5],[0,3],[0,-2]]").unwrap();
        assert_eq!(load_local_order_at(&path).unwrap(), [(0, -5), (0, -2)]);
        std::fs::write(&path, b"not json").unwrap();
        assert!(load_local_order_at(&path).is_err());
    }

    #[test]
    fn local_music_is_off_by_default_and_keeps_only_an_absolute_folder() {
        let preferences: Preferences = serde_json::from_str(r#"{}"#).unwrap();
        assert!(!preferences.local_music && preferences.local_music_dir.is_empty());
        let preferences: Preferences =
            serde_json::from_str(r#"{"local_music":true,"local_music_dir":"relative"}"#).unwrap();
        assert!(preferences.local_music && preferences.local_music_dir.is_empty());
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        let folder = directory.0.join("songs").to_string_lossy().into_owned();
        update_at(&path, |preferences| {
            preferences.local_music = true;
            preferences.local_music_dir = folder.clone();
        })
        .unwrap();
        save_at(&path, 0.5).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(restored.local_music);
        assert_eq!(restored.local_music_dir, folder);
    }

    #[test]
    fn search_lists_default_on_and_turning_one_off_survives_other_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [
            r#"{}"#,
            r#"{"search_history":"invalid","popular_searches":null}"#,
        ] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert!(preferences.search_history && preferences.popular_searches);
        }
        update_at(&path, |preferences| preferences.search_history = false).unwrap();
        save_at(&path, 0.5).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(!restored.search_history);
        assert!(restored.popular_searches);
    }

    #[test]
    fn explicit_badge_defaults_on_and_turning_it_off_survives_other_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        for json in [r#"{}"#, r#"{"explicit_badge":"invalid"}"#] {
            let preferences: Preferences = serde_json::from_str(json).unwrap();
            assert!(preferences.explicit_badge);
        }
        update_at(&path, |preferences| preferences.explicit_badge = false).unwrap();
        save_at(&path, 0.375).unwrap();
        let restored = load_preferences_at(&path).unwrap().unwrap();
        assert!(!restored.explicit_badge);
        assert_eq!(restored.volume, 0.375);
    }

    #[test]
    fn playback_modes_roundtrip_without_overwriting_other_preferences() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.375).unwrap();
        for (shuffle, repeat) in [
            (true, RepeatMode::All),
            (false, RepeatMode::One),
            (true, RepeatMode::Off),
        ] {
            save_playback_modes_at(&path, shuffle, repeat).unwrap();
            let restored = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!((restored.shuffle, restored.repeat), (shuffle, repeat));
            assert_eq!(restored.volume, 0.375);
            let order = crate::audio::play_order::PlaybackOrder::with_modes(
                restored.shuffle,
                restored.repeat,
            );
            assert_eq!(order.shuffle(), shuffle);
            assert_eq!(order.repeat(), repeat);
        }
        let legacy: Preferences = serde_json::from_str(r#"{"volume":0.25}"#).unwrap();
        assert_eq!((legacy.shuffle, legacy.repeat), (false, RepeatMode::Off));
        let invalid: Preferences =
            serde_json::from_str(r#"{"volume":0.25,"shuffle":"invalid","repeat":"invalid"}"#)
                .unwrap();
        assert_eq!((invalid.shuffle, invalid.repeat), (false, RepeatMode::Off));
        assert_eq!(invalid.volume, 0.25);
    }

    #[test]
    fn logging_is_opt_in_and_its_atomic_updates_preserve_existing_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        assert!(!Preferences::default().logging_enabled);
        save_at(&path, 0.375).unwrap();
        let mut value = serde_json::json!({"volume":0.375,"volume_keys":true,"compact_seek_bar":false,"future_setting":{"keep":true}});
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(!load_preferences_at(&path).unwrap().unwrap().logging_enabled);
        for enabled in [true, false] {
            save_logging_at(&path, enabled).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.logging_enabled, enabled);
            assert_eq!(preferences.volume, 0.375);
            assert!(preferences.volume_keys && !preferences.compact_seek_bar);
            assert_eq!(preferences.extra["future_setting"]["keep"], true);
        }
        for malformed in [
            serde_json::json!(null),
            serde_json::json!("true"),
            serde_json::json!(42),
        ] {
            value["logging_enabled"] = malformed;
            fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            assert!(!load_preferences_at(&path).unwrap().unwrap().logging_enabled);
        }
        fs::write(&path, br#"{"logging_enabled":true}"#).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
    }

    #[test]
    fn discord_rpc_defaults_to_enabled_and_preserves_disabled_choices_during_updates_and_migration()
    {
        let directory = TestDirectory::new();
        let legacy = directory.0.join("state/preferences.json");
        let destination = directory.0.join("config/preferences.json");
        assert!(Preferences::default().discord_rpc_enabled);
        assert!(load_preferences_at(&legacy).unwrap().is_none());
        assert!(
            !legacy.exists(),
            "Loading defaults must not create settings"
        );
        save_at(&legacy, 0.375).unwrap();
        fs::write(
            &legacy,
            serde_json::to_vec(&serde_json::json!({
                "volume":0.375, "cache_limit_mb":384, "language":"en",
                "compact_seek_bar":false, "double_click_to_play":false,
                "system_titlebar":true, "volume_keys":true,
                "minimize_to_tray":true, "logging_enabled":true,
                "future_setting":{"keep":true}
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(
            load_preferences_at(&legacy)
                .unwrap()
                .unwrap()
                .discord_rpc_enabled
        );
        for enabled in [false, true, false] {
            save_discord_rpc_at(&legacy, enabled).unwrap();
            let preferences = load_preferences_at(&legacy).unwrap().unwrap();
            assert_eq!(preferences.discord_rpc_enabled, enabled);
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert_eq!(preferences.language, "en");
            assert!(!preferences.compact_seek_bar && !preferences.double_click_to_play);
            assert!(preferences.system_titlebar && preferences.volume_keys);
            assert!(preferences.minimize_to_tray && preferences.logging_enabled);
            assert_eq!(preferences.extra["future_setting"]["keep"], true);
        }
        save_at(&legacy, 0.625).unwrap();
        save_language_at(&legacy, Language::Russian).unwrap();
        save_cache_at(&legacy, 512).unwrap();
        migrate_at(&legacy, &destination).unwrap();
        let preferences = load_preferences_at(&destination).unwrap().unwrap();
        assert!(!preferences.discord_rpc_enabled && preferences.logging_enabled);
        assert_eq!(preferences.volume, 0.625);
        assert_eq!(preferences.cache_limit_mb, 512);
        assert_eq!(preferences.language, "ru");
        assert_eq!(preferences.extra["future_setting"]["keep"], true);
        assert!(!legacy.exists());
    }

    #[test]
    fn malformed_discord_rpc_values_recover_independently_and_single_flag_keeps_volume() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.375).unwrap();
        for malformed in [
            serde_json::json!(null),
            serde_json::json!("true"),
            serde_json::json!(0),
            serde_json::json!(1),
            serde_json::json!(1.5),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            fs::write(
                &path,
                serde_json::to_vec(&serde_json::json!({
                    "volume":0.375, "language":"en", "logging_enabled":true,
                    "volume_keys":true, "minimize_to_tray":true,
                    "discord_rpc_enabled":malformed, "future_setting":"kept"
                }))
                .unwrap(),
            )
            .unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(preferences.discord_rpc_enabled);
            assert!(
                preferences.logging_enabled
                    && preferences.volume_keys
                    && preferences.minimize_to_tray
            );
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.language, "en");
            save_discord_rpc_at(&path, false).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(!preferences.discord_rpc_enabled && preferences.logging_enabled);
            assert_eq!(preferences.extra["future_setting"], "kept");
        }
        for enabled in [false, true] {
            fs::write(
                &path,
                serde_json::to_vec(&serde_json::json!({"discord_rpc_enabled":enabled})).unwrap(),
            )
            .unwrap();
            assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
            assert_eq!(
                load_preferences_at(&path)
                    .unwrap()
                    .unwrap()
                    .discord_rpc_enabled,
                enabled
            );
        }
    }

    #[test]
    fn fresh_profiles_enable_compact_seek_and_double_click_with_custom_titlebar() {
        let directory = TestDirectory::new();
        let missing = directory.0.join("config/preferences.json");
        assert!(load_preferences_at(&missing).unwrap().is_none());
        for preferences in [
            Preferences::default(),
            serde_json::from_value(serde_json::json!({})).unwrap(),
        ] {
            assert!(preferences.compact_seek_bar && preferences.double_click_to_play);
            assert!(!preferences.system_titlebar);
            assert!(!preferences.volume_keys && !preferences.minimize_to_tray);
            assert!(preferences.discord_rpc_enabled);
            assert_eq!(preferences.volume, DEFAULT_VOLUME);
        }
        assert!(
            !missing.exists(),
            "Reading defaults must not create settings"
        );
    }

    #[test]
    fn new_feature_toggles_preserve_explicit_old_choices_and_migrate_together() {
        let directory = TestDirectory::new();
        let legacy = directory.0.join("state/preferences.json");
        let destination = directory.0.join("config/preferences.json");
        save_at(&legacy, 0.375).unwrap();
        fs::write(
            &legacy,
            serde_json::to_vec(&serde_json::json!({
                "volume":0.375, "cache_limit_mb":384, "language":"en",
                "compact_seek_bar":false, "double_click_to_play":false,
                "system_titlebar":true, "future_setting":{"enabled":true}
            }))
            .unwrap(),
        )
        .unwrap();
        for (keys, tray) in [(true, false), (false, true), (true, true)] {
            update_at(&legacy, |preferences| preferences.volume_keys = keys).unwrap();
            save_minimize_to_tray_at(&legacy, tray).unwrap();
            let preferences = load_preferences_at(&legacy).unwrap().unwrap();
            assert_eq!(preferences.volume_keys, keys);
            assert_eq!(preferences.minimize_to_tray, tray);
            assert!(!preferences.compact_seek_bar && !preferences.double_click_to_play);
            assert!(preferences.system_titlebar);
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert_eq!(preferences.language, "en");
            assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        }
        save_at(&legacy, 0.625).unwrap();
        save_cache_at(&legacy, 512).unwrap();
        migrate_at(&legacy, &destination).unwrap();
        let preferences = load_preferences_at(&destination).unwrap().unwrap();
        assert!(preferences.volume_keys && preferences.minimize_to_tray);
        assert!(!preferences.compact_seek_bar && !preferences.double_click_to_play);
        assert!(preferences.system_titlebar);
        assert_eq!(preferences.volume, 0.625);
        assert_eq!(preferences.cache_limit_mb, 512);
        assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        assert!(!legacy.exists());
        assert_eq!(
            fs::read_dir(destination.parent().unwrap()).unwrap().count(),
            1
        );
    }

    #[test]
    fn malformed_feature_toggles_recover_independently_and_single_flag_files_keep_volume() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.375).unwrap();
        for bad in [
            serde_json::json!(null),
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            fs::write(
                &path,
                serde_json::to_vec(&serde_json::json!({
                    "volume":0.375, "cache_limit_mb":384, "language":"en",
                    "compact_seek_bar":"invalid", "double_click_to_play":[],
                    "system_titlebar":true, "volume_keys":bad,
                    "minimize_to_tray":bad, "future_setting":"kept"
                }))
                .unwrap(),
            )
            .unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(preferences.compact_seek_bar && preferences.double_click_to_play);
            assert!(preferences.system_titlebar);
            assert!(!preferences.volume_keys && !preferences.minimize_to_tray);
            assert_eq!(preferences.volume, 0.375);
            update_at(&path, |preferences| preferences.volume_keys = true).unwrap();
            save_minimize_to_tray_at(&path, true).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(preferences.volume_keys && preferences.minimize_to_tray);
            assert_eq!(preferences.extra["future_setting"], "kept");
        }
        // A file from before volume normalization was removed still counts.
        for key in ["normalize_volume", "minimize_to_tray"] {
            fs::write(
                &path,
                serde_json::to_vec(&serde_json::json!({key:true})).unwrap(),
            )
            .unwrap();
            assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
        }
    }

    #[test]
    fn volume_survives_reopening_and_atomic_replacement_privately() {
        let directory = TestDirectory::new();
        let path = directory.0.join("state/preferences.json");
        assert!(load_at(&path).unwrap().is_none());
        save_at(&path, 0.375).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(0.375));
        save_at(&path, 0.0).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(0.0));
        save_at(&path, 1.0).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(1.0));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(path.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
    }

    #[test]
    fn malformed_oversized_and_out_of_range_preferences_are_rejected() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.5).unwrap();
        for volume in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.01, 1.01] {
            assert!(save_at(&path, volume).is_err());
            assert_eq!(load_at(&path).unwrap(), Some(0.5));
        }
        for text in [
            "not JSON",
            "{}",
            r#"{"volume":null}"#,
            r#"{"volume":"0.5"}"#,
            r#"{"volume":-0.1}"#,
            r#"{"volume":1.1}"#,
            r#"{"volume":1e1000}"#,
        ] {
            fs::write(&path, text).unwrap();
            assert!(load_at(&path).is_err());
        }
        fs::write(&path, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(load_at(&path).is_err());
    }

    #[test]
    fn the_cache_age_takes_only_its_choices_and_keeps_other_fields() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.25).unwrap();
        let preferences = load_preferences_at(&path).unwrap().unwrap();
        assert_eq!(preferences.cache_max_age_days, DEFAULT_CACHE_AGE_DAYS);
        for days in CACHE_AGE_CHOICES {
            save_cache_age_at(&path, days).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.cache_max_age_days, days);
            assert_eq!(preferences.volume, 0.25);
        }
        assert!(save_cache_age_at(&path, 45).is_err());
        assert_eq!(
            load_preferences_at(&path)
                .unwrap()
                .unwrap()
                .cache_max_age_days,
            180
        );
        for stored in [
            r#"{"cache_max_age_days":45}"#,
            r#"{"cache_max_age_days":"x"}"#,
        ] {
            fs::write(&path, stored).unwrap();
            assert_eq!(
                load_preferences_at(&path)
                    .unwrap()
                    .unwrap()
                    .cache_max_age_days,
                DEFAULT_CACHE_AGE_DAYS
            );
        }
    }

    #[test]
    fn cache_limit_migrates_old_volume_and_both_saves_preserve_other_field() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.25).unwrap();
        fs::write(&path, r#"{"volume":0.375,"cubic_volume":true}"#).unwrap();
        let preferences = load_preferences_at(&path).unwrap().unwrap();
        assert_eq!(preferences.volume, 0.375);
        assert_eq!(preferences.cache_limit_mb, DEFAULT_CACHE_MB);
        save_cache_at(&path, 256).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(0.375));
        save_at(&path, 0.625).unwrap();
        let preferences = load_preferences_at(&path).unwrap().unwrap();
        assert_eq!(preferences.volume, 0.625);
        assert_eq!(preferences.cache_limit_mb, 256);
        for limit in [0, MAX_CACHE_MB] {
            save_cache_at(&path, limit).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.cache_limit_mb, limit);
            assert_eq!(preferences.volume, 0.625);
        }
        assert!(save_cache_at(&path, MAX_CACHE_MB + 1).is_err());
        assert_eq!(
            load_preferences_at(&path).unwrap().unwrap().cache_limit_mb,
            MAX_CACHE_MB
        );
        fs::write(&path, r#"{"cache_limit_mb":128}"#).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
    }

    #[test]
    fn malformed_optional_fields_recover_independently() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.25).unwrap();
        for limit in [
            serde_json::json!(null),
            serde_json::json!("256"),
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!(MAX_CACHE_MB + 1),
            serde_json::json!(true),
            serde_json::json!({}),
        ] {
            let value =
                serde_json::json!({"volume":0.375,"cubic_volume":true,"cache_limit_mb":limit});
            fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, DEFAULT_CACHE_MB);
            assert_eq!(load_at(&path).unwrap(), Some(0.375));
            save_at(&path, 0.625).unwrap();
            assert_eq!(
                load_preferences_at(&path).unwrap().unwrap().cache_limit_mb,
                DEFAULT_CACHE_MB
            );
        }
        fs::write(&path, r#"{"volume":"invalid","cache_limit_mb":384}"#).unwrap();
        let preferences = load_preferences_at(&path).unwrap().unwrap();
        assert_eq!(preferences.volume, DEFAULT_VOLUME);
        assert_eq!(preferences.cache_limit_mb, 384);
        save_cache_at(&path, 512).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
        assert_eq!(
            load_preferences_at(&path).unwrap().unwrap().cache_limit_mb,
            512
        );
    }

    #[test]
    fn language_is_optional_recovers_independently_and_all_saves_preserve_fields() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.25).unwrap();
        for language in [
            serde_json::json!(null),
            serde_json::json!(12),
            serde_json::json!("fr"),
            serde_json::json!("EN"),
            serde_json::json!({}),
        ] {
            let value = serde_json::json!({
                "volume":0.375,"cache_limit_mb":384,"language":language,
                "future_setting":{"enabled":true}
            });
            fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert!(preferences.language.is_empty());
            save_language_at(&path, Language::English).unwrap();
            save_at(&path, 0.625).unwrap();
            save_cache_at(&path, 512).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.volume, 0.625);
            assert_eq!(preferences.cache_limit_mb, 512);
            assert_eq!(preferences.language, "en");
            assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        }
        fs::write(&path, r#"{"volume":0.5,"cache_limit_mb":256}"#).unwrap();
        assert!(
            load_preferences_at(&path)
                .unwrap()
                .unwrap()
                .language
                .is_empty()
        );
    }

    #[test]
    fn compact_seek_bar_is_optional_and_each_layout_survives_reopening() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        assert!(load_preferences_at(&path).unwrap().is_none());
        save_at(&path, 0.375).unwrap();
        fs::write(
            &path,
            r#"{"volume":0.375,"cache_limit_mb":384,"language":"en","future_setting":{"enabled":true}}"#,
        )
        .unwrap();
        assert!(
            load_preferences_at(&path)
                .unwrap()
                .unwrap()
                .compact_seek_bar
        );
        for compact in [true, false, true] {
            save_compact_seek_at(&path, compact).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.compact_seek_bar, compact);
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert_eq!(preferences.language, "en");
            assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        }
        save_at(&path, 0.625).unwrap();
        save_cache_at(&path, 512).unwrap();
        save_language_at(&path, Language::Russian).unwrap();
        let preferences = load_preferences_at(&path).unwrap().unwrap();
        assert!(preferences.compact_seek_bar);
        assert_eq!(preferences.volume, 0.625);
        assert_eq!(preferences.cache_limit_mb, 512);
        assert_eq!(preferences.language, "ru");
        assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn malformed_compact_seek_bar_recovers_without_discarding_valid_preferences() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.5).unwrap();
        for compact in [
            serde_json::json!(null),
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!(-1),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            fs::write(
                &path,
                serde_json::to_vec(&serde_json::json!({
                    "volume":0.375,"cache_limit_mb":384,"language":"en",
                    "compact_seek_bar":compact,"future_setting":"preserved"
                }))
                .unwrap(),
            )
            .unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(preferences.compact_seek_bar);
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert_eq!(preferences.language, "en");
            save_compact_seek_at(&path, true).unwrap();
            assert!(
                load_preferences_at(&path)
                    .unwrap()
                    .unwrap()
                    .compact_seek_bar
            );
            assert_eq!(
                load_preferences_at(&path).unwrap().unwrap().extra["future_setting"],
                "preserved"
            );
        }
        fs::write(&path, r#"{"compact_seek_bar":true}"#).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
    }

    #[test]
    fn titlebar_choice_defaults_to_custom_and_survives_other_preference_updates() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        assert!(load_preferences_at(&path).unwrap().is_none());
        save_at(&path, 0.375).unwrap();
        fs::write(
            &path,
            r#"{"volume":0.375,"cache_limit_mb":384,"language":"en","compact_seek_bar":true,"future_setting":{"enabled":true}}"#,
        )
        .unwrap();
        assert!(!load_preferences_at(&path).unwrap().unwrap().system_titlebar);
        for system in [true, false, true] {
            save_system_titlebar_at(&path, system).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.system_titlebar, system);
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert_eq!(preferences.language, "en");
            assert!(preferences.compact_seek_bar);
            assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        }
        save_at(&path, 0.625).unwrap();
        save_cache_at(&path, 512).unwrap();
        save_language_at(&path, Language::Russian).unwrap();
        save_compact_seek_at(&path, false).unwrap();
        let preferences = load_preferences_at(&path).unwrap().unwrap();
        assert!(preferences.system_titlebar);
        assert_eq!(preferences.volume, 0.625);
        assert_eq!(preferences.cache_limit_mb, 512);
        assert_eq!(preferences.language, "ru");
        assert!(!preferences.compact_seek_bar);
        assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn malformed_titlebar_choice_recovers_without_discarding_other_preferences() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.5).unwrap();
        for system in [
            serde_json::json!(null),
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!(-1),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            fs::write(
                &path,
                serde_json::to_vec(&serde_json::json!({
                    "volume":0.375,"cache_limit_mb":384,"language":"en",
                    "compact_seek_bar":true,"system_titlebar":system,
                    "future_setting":"preserved"
                }))
                .unwrap(),
            )
            .unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(!preferences.system_titlebar);
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert_eq!(preferences.language, "en");
            assert!(preferences.compact_seek_bar);
            save_system_titlebar_at(&path, true).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(preferences.system_titlebar);
            assert_eq!(preferences.extra["future_setting"], "preserved");
        }
        fs::write(&path, r#"{"system_titlebar":true}"#).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
        assert!(load_preferences_at(&path).unwrap().unwrap().system_titlebar);
    }

    #[test]
    fn track_click_mode_defaults_to_double_and_persists_without_losing_other_settings() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        assert!(Preferences::default().double_click_to_play);
        save_at(&path, 0.375).unwrap();
        fs::write(
            &path,
            r#"{"volume":0.375,"cache_limit_mb":384,"language":"en","compact_seek_bar":true,"system_titlebar":true,"future_setting":{"enabled":true}}"#,
        )
        .unwrap();
        assert!(
            load_preferences_at(&path)
                .unwrap()
                .unwrap()
                .double_click_to_play
        );
        for double_click in [true, false, true] {
            save_double_click_at(&path, double_click).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert_eq!(preferences.double_click_to_play, double_click);
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert_eq!(preferences.language, "en");
            assert!(preferences.compact_seek_bar && preferences.system_titlebar);
            assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        }
        save_at(&path, 0.625).unwrap();
        save_cache_at(&path, 512).unwrap();
        save_language_at(&path, Language::Russian).unwrap();
        save_compact_seek_at(&path, false).unwrap();
        save_system_titlebar_at(&path, false).unwrap();
        let preferences = load_preferences_at(&path).unwrap().unwrap();
        assert!(preferences.double_click_to_play);
        assert_eq!(preferences.volume, 0.625);
        assert_eq!(preferences.cache_limit_mb, 512);
        assert_eq!(preferences.language, "ru");
        assert!(!preferences.compact_seek_bar && !preferences.system_titlebar);
        assert_eq!(preferences.extra["future_setting"]["enabled"], true);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn malformed_track_click_mode_recovers_without_discarding_other_preferences() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.5).unwrap();
        for mode in [
            serde_json::json!(null),
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!(-1),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            fs::write(
                &path,
                serde_json::to_vec(&serde_json::json!({
                    "volume":0.375,"cache_limit_mb":384,"language":"en",
                    "compact_seek_bar":true,"system_titlebar":true,
                    "double_click_to_play":mode,"future_setting":"preserved"
                }))
                .unwrap(),
            )
            .unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(preferences.double_click_to_play);
            assert_eq!(preferences.volume, 0.375);
            assert_eq!(preferences.cache_limit_mb, 384);
            assert_eq!(preferences.language, "en");
            assert!(preferences.compact_seek_bar && preferences.system_titlebar);
            save_double_click_at(&path, true).unwrap();
            let preferences = load_preferences_at(&path).unwrap().unwrap();
            assert!(preferences.double_click_to_play);
            assert_eq!(preferences.extra["future_setting"], "preserved");
        }
        fs::write(&path, r#"{"double_click_to_play":true}"#).unwrap();
        assert_eq!(load_at(&path).unwrap(), Some(DEFAULT_VOLUME));
        assert!(
            load_preferences_at(&path)
                .unwrap()
                .unwrap()
                .double_click_to_play
        );
    }

    #[test]
    fn explicit_migration_moves_only_preferences_and_loaders_do_not_create_config() {
        let directory = TestDirectory::new();
        let legacy = directory.0.join("state/vk-fast/preferences.json");
        let config = directory.0.join("config/vk-fast/preferences.json");
        save_at(&legacy, 0.375).unwrap();
        save_cache_at(&legacy, 256).unwrap();
        save_language_at(&legacy, Language::English).unwrap();
        save_compact_seek_at(&legacy, true).unwrap();
        save_system_titlebar_at(&legacy, true).unwrap();
        save_double_click_at(&legacy, true).unwrap();
        update_at(&legacy, |preferences| preferences.volume_keys = true).unwrap();
        save_minimize_to_tray_at(&legacy, true).unwrap();
        let unrelated = legacy.parent().unwrap().join("unrelated.json");
        fs::write(&unrelated, b"synthetic unrelated state").unwrap();
        assert!(load_preferences_at(&config).unwrap().is_none());
        assert!(!config.exists());
        assert!(legacy.exists());
        migrate_at(&legacy, &config).unwrap();
        assert!(!legacy.exists());
        let preferences = load_preferences_at(&config).unwrap().unwrap();
        assert_eq!(preferences.volume, 0.375);
        assert_eq!(preferences.cache_limit_mb, 256);
        assert_eq!(preferences.language, "en");
        assert!(preferences.compact_seek_bar);
        assert!(preferences.system_titlebar);
        assert!(preferences.double_click_to_play);
        assert!(preferences.volume_keys && preferences.minimize_to_tray);
        assert_eq!(fs::read(&unrelated).unwrap(), b"synthetic unrelated state");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&config).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(config.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
    }

    #[test]
    fn migration_never_replaces_existing_config_or_removes_changed_legacy_data() {
        let directory = TestDirectory::new();
        let legacy = directory.0.join("state/preferences.json");
        let config = directory.0.join("config/preferences.json");
        save_at(&legacy, 0.25).unwrap();
        save_language_at(&legacy, Language::English).unwrap();
        save_at(&config, 0.75).unwrap();
        save_cache_at(&config, 512).unwrap();
        let original_legacy = fs::read(&legacy).unwrap();
        let original_config = fs::read(&config).unwrap();
        migrate_at(&legacy, &config).unwrap();
        assert_eq!(fs::read(&legacy).unwrap(), original_legacy);
        assert_eq!(fs::read(&config).unwrap(), original_config);
        assert!(!write_mode_at(&config, &Preferences::default(), false).unwrap());
        assert_eq!(fs::read(&config).unwrap(), original_config);
        save_at(&legacy, 0.875).unwrap();
        remove_legacy_if_unchanged(&legacy, &original_legacy).unwrap();
        assert_eq!(load_at(&legacy).unwrap(), Some(0.875));
    }

    #[test]
    fn invalid_legacy_file_is_preserved_without_creating_new_preferences() {
        let directory = TestDirectory::new();
        let legacy = directory.0.join("state/preferences.json");
        let config = directory.0.join("config/preferences.json");
        save_at(&legacy, 0.5).unwrap();
        fs::write(&legacy, b"malformed preferences").unwrap();
        assert!(migrate_at(&legacy, &config).is_err());
        assert!(!config.exists());
        assert_eq!(fs::read(&legacy).unwrap(), b"malformed preferences");
        // The old format had no language field; malformed optional language
        // must not discard otherwise valid volume and cache settings either.
        fs::write(
            &legacy,
            r#"{"volume":0.25,"cache_limit_mb":384,"language":"unsupported"}"#,
        )
        .unwrap();
        migrate_at(&legacy, &config).unwrap();
        let preferences = load_preferences_at(&config).unwrap().unwrap();
        assert_eq!(preferences.volume, 0.25);
        assert_eq!(preferences.cache_limit_mb, 384);
        assert!(preferences.language.is_empty());
        assert!(!legacy.exists());
    }

    #[test]
    fn concurrent_volume_cache_and_language_updates_preserve_each_other() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");
        save_at(&path, 0.5).unwrap();
        let volume_path = path.clone();
        let volume = std::thread::spawn(move || {
            for value in [0.1, 0.2, 0.375] {
                save_at(&volume_path, value).unwrap();
            }
        });
        let cache_path = path.clone();
        let cache = std::thread::spawn(move || {
            for limit in [128, 256, 384] {
                save_cache_at(&cache_path, limit).unwrap();
            }
        });
        let language_path = path.clone();
        let language = std::thread::spawn(move || {
            for language in [Language::English, Language::Russian, Language::English] {
                save_language_at(&language_path, language).unwrap();
            }
        });
        let compact_path = path.clone();
        let compact = std::thread::spawn(move || {
            for compact in [true, false, true] {
                save_compact_seek_at(&compact_path, compact).unwrap();
            }
        });
        let titlebar_path = path.clone();
        let titlebar = std::thread::spawn(move || {
            for system in [true, false, true] {
                save_system_titlebar_at(&titlebar_path, system).unwrap();
            }
        });
        let click_path = path.clone();
        let click = std::thread::spawn(move || {
            for double_click in [true, false, true] {
                save_double_click_at(&click_path, double_click).unwrap();
            }
        });
        let keys_path = path.clone();
        let keys = std::thread::spawn(move || {
            for enabled in [true, false, true] {
                update_at(&keys_path, |preferences| preferences.volume_keys = enabled).unwrap();
            }
        });
        let tray_path = path.clone();
        let tray = std::thread::spawn(move || {
            for enabled in [true, false, true] {
                save_minimize_to_tray_at(&tray_path, enabled).unwrap();
            }
        });
        let discord_path = path.clone();
        let discord = std::thread::spawn(move || {
            for enabled in [false, true, false] {
                save_discord_rpc_at(&discord_path, enabled).unwrap();
            }
        });
        volume.join().unwrap();
        cache.join().unwrap();
        language.join().unwrap();
        compact.join().unwrap();
        titlebar.join().unwrap();
        click.join().unwrap();
        keys.join().unwrap();
        tray.join().unwrap();
        discord.join().unwrap();
        let preferences = load_preferences_at(&path).unwrap().unwrap();
        assert_eq!(preferences.volume, 0.375);
        assert_eq!(preferences.cache_limit_mb, 384);
        assert_eq!(preferences.language, "en");
        assert!(preferences.compact_seek_bar);
        assert!(preferences.system_titlebar);
        assert!(preferences.double_click_to_play);
        assert!(preferences.volume_keys && preferences.minimize_to_tray);
        assert!(!preferences.discord_rpc_enabled);
    }

    #[cfg(unix)]
    #[test]
    fn preference_symlinks_and_unsafe_permissions_are_rejected() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = TestDirectory::new();
        let target = directory.0.join("real.json");
        let alias = directory.0.join("preferences.json");
        save_at(&target, 0.5).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_at(&target).is_err());
        symlink(&target, &alias).unwrap();
        assert!(load_at(&alias).is_err());
        assert!(save_at(&alias, 0.5).is_err());
        let real_parent = directory.0.join("real-parent");
        fs::create_dir(&real_parent).unwrap();
        let linked_parent = directory.0.join("linked-parent");
        symlink(&real_parent, &linked_parent).unwrap();
        assert!(save_at(&linked_parent.join("preferences.json"), 0.5).is_err());
    }

    #[test]
    fn snapshot_reads_defaults_custom_values_and_legacy_volume_in_one_pass() {
        let directory = TestDirectory::new();
        let path = directory.0.join("preferences.json");

        let missing = Snapshot::from_path(&path);
        assert_eq!(missing.volume(), None);
        assert_eq!(missing.cache_limit_mb(), DEFAULT_CACHE_MB);
        assert_eq!(missing.cache_max_age_days(), DEFAULT_CACHE_AGE_DAYS);
        assert_eq!(missing.compact_seek_bar(), DEFAULT_COMPACT_SEEK_BAR);
        assert_eq!(missing.system_titlebar(), DEFAULT_SYSTEM_TITLEBAR);
        assert_eq!(missing.double_click_to_play(), DEFAULT_DOUBLE_CLICK_TO_PLAY);
        assert_eq!(missing.minimize_to_tray(), DEFAULT_MINIMIZE_TO_TRAY);
        assert_eq!(missing.logging_enabled(), DEFAULT_LOGGING_ENABLED);
        assert_eq!(missing.discord_rpc_enabled(), DEFAULT_DISCORD_RPC_ENABLED);
        assert_eq!(missing.mix_after_queue(), DEFAULT_MIX_AFTER_QUEUE);
        assert_eq!(missing.crossfade(), (false, DEFAULT_CROSSFADE_SECONDS));
        assert_eq!(missing.ui_scale(), DEFAULT_UI_SCALE);
        assert_eq!(missing.search_lists(), (true, true));
        assert_eq!(missing.explicit_badge(), DEFAULT_EXPLICIT_BADGE);
        assert!(missing.deezer_covers());
        assert_eq!(missing.animated_backdrop(), DEFAULT_ANIMATED_BACKDROP);
        assert_eq!(missing.auto_updates(), DEFAULT_AUTO_UPDATES);

        fs::write(
            &path,
            r#"{
                "volume": 0.125,
                "cache_limit_mb": 2048,
                "cache_max_age_days": 30,
                "language": "en",
                "theme": "tokyo-night",
                "system_titlebar": true,
                "minimize_to_tray": true,
                "logging_enabled": true,
                "discord_rpc_enabled": false,
                "crossfade": true,
                "crossfade_seconds": 9,
                "loudness_normalization": true,
                "ui_scale": 125,
                "auto_ui_scale": true,
                "search_history": false,
                "popular_searches": true,
                "local_music": true,
                "local_music_cover": "cover0123abcd.jpg",
                "show_bitrate": true,
                "deezer_covers": false,
                "volume_keys": true,
                "broadcast": true,
                "share_listening": true,
                "time_left": true,
                "middle_autoscroll": true,
                "auto_updates": false
            }"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let custom = Snapshot::from_path(&path);
        assert_eq!(custom.volume(), Some(0.5));
        assert_eq!(custom.cache_limit_mb(), 2048);
        assert_eq!(custom.cache_max_age_days(), 30);
        assert_eq!(custom.language(), Language::English);
        assert_eq!(custom.theme().code(), "tokyo-night");
        assert!(custom.system_titlebar());
        assert!(custom.minimize_to_tray());
        assert!(custom.logging_enabled());
        assert!(!custom.discord_rpc_enabled());
        assert_eq!(custom.crossfade(), (true, 9));
        assert!(custom.loudness_normalization());
        assert_eq!(custom.ui_scale(), 125);
        assert!(custom.auto_ui_scale());
        assert_eq!(custom.search_lists(), (false, true));
        assert_eq!(custom.local_music(), (true, String::new()));
        assert_eq!(custom.local_cover(), "cover0123abcd.jpg");
        assert!(custom.show_bitrate());
        assert!(!custom.deezer_covers());
        assert!(custom.volume_keys());
        assert!(custom.broadcast());
        assert!(custom.share_listening());
        assert!(custom.time_left());
        assert!(custom.middle_autoscroll());
        assert!(!custom.auto_updates());
    }
}
