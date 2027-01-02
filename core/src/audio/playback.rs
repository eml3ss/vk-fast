//! Rust media decoding feeds a bounded, seekable PCM window. The native
//! output callback never waits for network, decoding or a mutex.
pub use crate::audio::audio_cache::completed_duration_plausible;
use crate::{
    audio::audio_cache::{AudioCache, CacheKey, CachePin, MediaStore},
    audio::audio_output::{self, CHANNELS, OutputStream, SAMPLE_RATE},
    audio::media_decoder::{Heard, Sound},
    i18n::Language,
};
use std::{
    collections::VecDeque,
    io::Read,
    mem::size_of,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
/// How often the controller looks at a track that loads, plays or fades.
const TICK: Duration = Duration::from_millis(20);
/// And at one that is paused or over, where only a command changes anything
/// at once. With no track at all it sleeps until a command.
const SETTLED_TICK: Duration = Duration::from_secs(1);
/// How often it looks at a playing track nobody watches
/// (`Player::set_watched`), until `UNWATCHED_END` seconds are left of it:
/// preloads, crossfades and the end keep their exact time.
const UNWATCHED_TICK: Duration = Duration::from_millis(200);
const UNWATCHED_END: f64 = 30.0;
/// How long the decoder sleeps once it is `BUFFER_SECONDS` ahead. The audio
/// callback cannot wake it, so it looks by itself for what was played; this
/// much less in the buffer still covers the longest crossfade.
const TOP_UP: Duration = Duration::from_millis(500);
const TOP_UP_PAUSED: Duration = Duration::from_secs(1);
/// Nothing played for this long: the sound device may sleep (PipeWire).
const DEVICE_SLEEP: Duration = Duration::from_secs(60);
/// How long an ended track's output stays open: the device still plays the
/// last samples it was given (WASAPI holds up to 100 ms of them).
const TAIL: Duration = Duration::from_millis(300);
/// How much of the playing track is left when the preloaded one gets its
/// output. Opened with the rest, it would stand in the system's volume mixer
/// as a second VK Fast near the end of every track.
const OUTPUT_AHEAD: Duration = Duration::from_secs(1);
const DEFAULT_VOLUME: f32 = 0.7;
const BUFFER_SECONDS: usize = 15;
/// Longest crossfade: the fading track plays out of its decoded buffer.
pub const MAX_CROSSFADE_SECONDS: f32 = 12.0;
const HISTORY_SECONDS: usize = 15;
const MAX_PCM_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackError {
    Worker,
    Device,
    /// VK's server did not give the track, or the connection to it broke.
    Load,
    Decoder,
    InvalidUrl,
    CacheMiss,
}
impl PlaybackError {
    /// The track itself failed, and another try may help.
    pub fn may_pass(&self) -> bool {
        matches!(self, Self::Load | Self::Decoder)
    }

    fn reading(error: &std::io::Error) -> Self {
        if crate::audio::media_decoder::not_delivered(error) {
            Self::Load
        } else {
            Self::Decoder
        }
    }

    pub fn localized(&self, language: Language) -> String {
        let message = match self {
            Self::Worker => language.text(
                "Не удалось запустить аудиоплеер.",
                "Could not start the audio player.",
            ),
            Self::Device => {
                #[cfg(windows)]
                {
                    language.text(
                        "Не удалось открыть аудиовыход WASAPI.",
                        "Could not open the WASAPI audio output.",
                    )
                }
                #[cfg(target_os = "macos")]
                {
                    language.text(
                        "Не удалось открыть аудиовыход Core Audio.",
                        "Could not open the Core Audio output.",
                    )
                }
                #[cfg(not(any(windows, target_os = "macos")))]
                {
                    language.text(
                        "Не удалось открыть аудиовыход PipeWire.",
                        "Could not open the PipeWire audio output.",
                    )
                }
            }
            Self::Load => language.text(
                "Не удалось загрузить трек с сервера VK. Попробуйте позже или выберите другой.",
                "Could not load this track from VK's server. Try later or choose another track.",
            ),
            Self::Decoder => language.text(
                "Не удалось декодировать этот трек. Попробуйте ещё раз или выберите другой.",
                "Could not decode this track. Try again or choose another track.",
            ),
            Self::InvalidUrl => language.text(
                "VK не вернул подходящую HTTPS-ссылку на аудио.",
                "VK did not return a suitable HTTPS audio URL.",
            ),
            Self::CacheMiss => language.text(
                "Этот участок трека ещё не сохранён. Подключитесь к VK для загрузки.",
                "This part of the track is not cached yet. Connect to VK to load it.",
            ),
        };
        message.into()
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Loading,
    Playing,
    Paused,
    Ended,
    Failed(PlaybackError),
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub state: PlaybackState,
    pub position: f64,
    /// Absolute media time up to which complete PCM frames are ready to play.
    pub buffered_until: f64,
    pub volume: f32,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            state: PlaybackState::Stopped,
            position: 0.0,
            buffered_until: 0.0,
            volume: DEFAULT_VOLUME,
        }
    }
}
#[derive(Clone, Copy, Default)]
struct Epoch {
    source: u64,
    revision: u64,
}
#[derive(Default)]
struct Control {
    source: AtomicU64,
    revision: AtomicU64,
    decoder_starts: AtomicU64,
    underruns: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    /// Called when a track ends or fails (`Player::on_end`).
    ended: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Nobody sees the position (`Player::set_watched`).
    unwatched: AtomicBool,
    /// How many times the controller looked at its track.
    #[cfg(any(test, feature = "testing"))]
    looks: AtomicU64,
}
impl Control {
    fn new_source(&self) -> Epoch {
        Epoch {
            source: self.source.fetch_add(1, Ordering::SeqCst) + 1,
            revision: self.revision.fetch_add(1, Ordering::SeqCst) + 1,
        }
    }
    fn seek(&self) -> Epoch {
        Epoch {
            source: self.source.load(Ordering::SeqCst),
            revision: self.revision.fetch_add(1, Ordering::SeqCst) + 1,
        }
    }
    fn current_source(&self, epoch: Epoch) -> bool {
        self.source.load(Ordering::SeqCst) == epoch.source
    }
    fn current(&self, epoch: Epoch) -> bool {
        self.current_source(epoch) && self.revision.load(Ordering::SeqCst) == epoch.revision
    }
}
enum Command {
    Play {
        epoch: Epoch,
        source: Source,
        offset: f64,
        /// Seconds the playing track fades out while this one fades in; 0
        /// switches at once.
        crossfade: f32,
    },
    /// Prepares the next track, paused and without an output yet, so it
    /// starts at once; `None` drops it.
    Preload(Option<Source>),
    Pause,
    Resume,
    Seek {
        epoch: Epoch,
        offset: f64,
    },
    Stop(Epoch),
    Shutdown,
}
/// What a test's player has been told, by name. Dropped, it fails the player
/// like a worker that is gone.
#[cfg(any(test, feature = "testing"))]
#[must_use]
pub struct TestCommands(Receiver<Command>);
#[cfg(any(test, feature = "testing"))]
impl TestCommands {
    /// The commands since the last call.
    pub fn names(&self) -> Vec<&'static str> {
        self.0
            .try_iter()
            .map(|command| match command {
                Command::Play { crossfade, .. } if crossfade > 0.0 => "crossfade",
                Command::Play { .. } => "play",
                Command::Preload(Some(_)) => "preload",
                Command::Preload(None) => "drop preload",
                Command::Pause => "pause",
                Command::Resume => "resume",
                Command::Seek { .. } => "seek",
                Command::Stop(_) => "stop",
                Command::Shutdown => "shutdown",
            })
            .collect()
    }
}
pub struct Player {
    commands: Sender<Command>,
    state: Arc<Mutex<Snapshot>>,
    volume: Arc<AtomicU32>,
    unmuted_volume: AtomicU32,
    equalizer: Arc<crate::audio::equalizer::Shared>,
    normalize: Arc<AtomicBool>,
    control: Arc<Control>,
    source_duration: Option<u32>,
    worker: Option<JoinHandle<()>>,
}
impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}
impl Player {
    #[cfg(any(test, feature = "testing"))]
    pub fn test_playing(duration: u32, position: f64) -> (Self, TestCommands) {
        let (player, control) = Self::test_paused(duration, position);
        player.control.paused.store(false, Ordering::Relaxed);
        player.state.lock().unwrap().state = PlaybackState::Playing;
        (player, control)
    }

    /// A player whose track failed to load: the decoder gave up.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_failed(duration: u32, position: f64) -> (Self, impl Send) {
        let (player, control) = Self::test_paused(duration, position);
        player.control.paused.store(false, Ordering::Relaxed);
        player.update_failure(PlaybackError::Decoder);
        (player, control)
    }

    /// A player whose track has played to its end.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_ended(duration: u32) -> (Self, TestCommands) {
        let (player, commands) = Self::test_paused(duration, f64::from(duration));
        player.control.paused.store(false, Ordering::Relaxed);
        player.state.lock().unwrap().state = PlaybackState::Ended;
        (player, commands)
    }

    /// Has a test's player say that it does `state` at `position`.
    #[cfg(test)]
    pub(crate) fn test_says(&self, state: PlaybackState, position: f64) {
        let mut snapshot = self.state.lock().unwrap();
        snapshot.state = state;
        snapshot.position = position;
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn test_paused(duration: u32, position: f64) -> (Self, TestCommands) {
        let (commands, receiver) = mpsc::channel();
        let control = Arc::new(Control::default());
        control.new_source();
        control.paused.store(true, Ordering::Relaxed);
        (
            Self {
                commands,
                state: Arc::new(Mutex::new(Snapshot {
                    state: PlaybackState::Paused,
                    position: seek_position(position, duration),
                    buffered_until: f64::from(duration),
                    volume: DEFAULT_VOLUME,
                })),
                volume: Arc::new(AtomicU32::new(DEFAULT_VOLUME.to_bits())),
                unmuted_volume: AtomicU32::new(DEFAULT_VOLUME.to_bits()),
                equalizer: Arc::default(),
                normalize: Arc::default(),
                control,
                source_duration: Some(duration),
                worker: None,
            },
            TestCommands(receiver),
        )
    }

    /// Creating a player does not open an audio output or start decoding.
    pub fn new() -> Self {
        Self::create(None)
    }
    pub fn with_cache(cache: AudioCache) -> Self {
        Self::create(Some(cache))
    }
    fn create(cache: Option<AudioCache>) -> Self {
        let sleep_after = cfg!(target_os = "linux").then_some(DEVICE_SLEEP);
        Self::with_device(cache, Arc::new(open_device), sleep_after)
    }
    fn with_device(
        cache: Option<AudioCache>,
        device: Device,
        sleep_after: Option<Duration>,
    ) -> Self {
        let (commands, receiver) = mpsc::channel();
        let state = Arc::new(Mutex::new(Snapshot::default()));
        let volume = Arc::new(AtomicU32::new(DEFAULT_VOLUME.to_bits()));
        let control = Arc::new(Control::default());
        let equalizer = Arc::new(crate::audio::equalizer::Shared::default());
        let (ws, wv, wc) = (state.clone(), volume.clone(), control.clone());
        let normalize = Arc::new(AtomicBool::new(false));
        let output = Output {
            volume: wv,
            equalizer: equalizer.clone(),
            normalize: normalize.clone(),
            levels: cache
                .as_ref()
                .map(|_| Arc::new(crate::audio::loudness::Levels::user())),
            device,
            sleep_after,
        };
        let worker = thread::Builder::new()
            .name("vk-audio".into())
            .spawn(move || controller(receiver, ws, output, wc, cache))
            .ok();
        let player = Self {
            commands,
            state,
            volume,
            unmuted_volume: AtomicU32::new(DEFAULT_VOLUME.to_bits()),
            equalizer,
            normalize,
            control,
            source_duration: None,
            worker,
        };
        if player.worker.is_none() {
            player.update_failure(PlaybackError::Worker);
        }
        player
    }
    /// Calls `wake` from the player's thread whenever a track has ended or
    /// failed, so the next one starts without waiting for a poll. Set once.
    pub fn on_end(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.control.ended.set(Box::new(wake));
    }
    /// Whether the position is shown anywhere. While it is not (the window is
    /// in the tray), a playing track is looked at less often; its sound and
    /// its end stay as they are.
    pub fn set_watched(&self, watched: bool) {
        self.control.unwatched.store(!watched, Ordering::Relaxed);
    }
    fn update_failure(&self, error: PlaybackError) {
        if let Ok(mut s) = self.state.lock() {
            s.state = PlaybackState::Failed(error);
        }
    }
    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            self.update_failure(PlaybackError::Worker);
        }
    }
    pub fn play(&mut self, url: String, duration: u32, offset: f64) {
        self.play_source(Source::new(Some(url), duration, None), offset);
    }
    pub fn play_cached(&mut self, key: CacheKey, link: impl Into<Link>, offset: f64) {
        self.play_source(Source::new(link, key.duration, Some(key)), offset);
    }

    /// Starts the next track while the playing one fades out over
    /// `seconds`: the new one only starts loading now, and the old one fades
    /// once the new one is heard (sooner if it ends first).
    pub fn crossfade_cached(&mut self, key: CacheKey, link: impl Into<Link>, seconds: f32) {
        self.play_source_with(Source::new(link, key.duration, Some(key)), 0.0, seconds);
    }

    /// Prepares the next track and decodes its first seconds, so it starts at
    /// once: by a crossfade (`crossfade_cached` with the same key)
    /// or after the playing one's end (`play_cached`).
    pub fn preload_cached(&mut self, key: CacheKey, link: impl Into<Link>) {
        self.send(Command::Preload(Some(Source::new(
            link,
            key.duration,
            Some(key),
        ))));
    }

    /// Drops a preloaded next track.
    pub fn drop_preload(&mut self) {
        self.send(Command::Preload(None));
    }

    fn play_source(&mut self, source: Source, offset: f64) {
        self.play_source_with(source, offset, 0.0);
    }

    fn play_source_with(&mut self, source: Source, offset: f64, crossfade: f32) {
        self.source_duration = Some(source.duration);
        let epoch = self.control.new_source();
        self.control.paused.store(false, Ordering::Release);
        if let Ok(mut s) = self.state.lock() {
            s.state = PlaybackState::Loading;
            s.position = seek_position(offset, source.duration);
            s.buffered_until = s.position;
        }
        self.send(Command::Play {
            epoch,
            source,
            offset,
            crossfade: if crossfade.is_finite() {
                crossfade.clamp(0.0, MAX_CROSSFADE_SECONDS)
            } else {
                0.0
            },
        });
    }
    pub fn pause(&self) {
        self.control.paused.store(true, Ordering::Release);
        if let Ok(mut s) = self.state.lock()
            && matches!(s.state, PlaybackState::Playing | PlaybackState::Loading)
        {
            s.state = PlaybackState::Paused;
        }
        self.send(Command::Pause);
    }
    pub fn resume(&self) {
        self.control.paused.store(false, Ordering::Release);
        if let Ok(mut s) = self.state.lock()
            && s.state == PlaybackState::Paused
        {
            s.state = PlaybackState::Loading;
        }
        self.send(Command::Resume);
    }
    pub fn seek(&mut self, offset: f64) {
        let Some(duration) = self.source_duration else {
            return;
        };
        let offset = seek_position(offset, duration);
        // Suppress stale Ended while queued, without invalidating the decoder.
        let epoch = self.control.seek();
        if let Ok(mut s) = self.state.lock() {
            // A seek outside the PCM/disk window may have to stop its old pump
            // before the controller can publish again. Keep the requested
            // position visible during that interval, just as play_source does.
            // publish() rejects older revisions under this same mutex.
            s.position = offset;
            s.buffered_until = s.buffered_until.max(offset);
            if matches!(
                s.state,
                PlaybackState::Ended | PlaybackState::Stopped | PlaybackState::Failed(_)
            ) {
                s.state = PlaybackState::Loading;
            }
        }
        self.send(Command::Seek { epoch, offset });
    }
    pub fn stop(&mut self) {
        self.source_duration = None;
        let epoch = self.control.new_source();
        self.control.paused.store(false, Ordering::Release);
        if let Ok(mut s) = self.state.lock() {
            s.state = PlaybackState::Stopped;
            s.position = 0.0;
            s.buffered_until = 0.0;
        }
        self.send(Command::Stop(epoch));
    }
    #[cfg(any(test, feature = "testing"))]
    pub fn equalizer(&self) -> (bool, crate::audio::equalizer::Gains) {
        self.equalizer.current()
    }
    /// Applies to the playing track at once, from the next audio quantum.
    pub fn set_equalizer(&self, enabled: bool, gains: &crate::audio::equalizer::Gains) {
        self.equalizer.set(enabled, gains);
    }
    /// Volume normalization: off at once, on from the next track.
    pub fn set_normalization(&self, enabled: bool) {
        self.normalize.store(enabled, Ordering::Relaxed);
    }
    pub fn set_volume(&self, volume: f32) {
        let volume = normal_volume(volume);
        if volume > 0.0 {
            self.unmuted_volume
                .store(volume.to_bits(), Ordering::Relaxed);
        }
        self.volume.store(volume.to_bits(), Ordering::Relaxed);
    }
    pub fn toggle_mute(&self) {
        let volume = f32::from_bits(self.volume.load(Ordering::Relaxed));
        self.set_volume(if volume > 0.0 {
            0.0
        } else {
            f32::from_bits(self.unmuted_volume.load(Ordering::Relaxed))
        });
    }
    /// Diagnostic counter: cached seeks never spawn another decoder.
    pub fn decoder_starts(&self) -> u64 {
        self.control.decoder_starts.load(Ordering::Relaxed)
    }
    /// Cumulative starvation bursts after playback is primed. Startup, pause,
    /// requested seeks and finite EOF tails do not count as underruns.
    pub fn underruns(&self) -> u64 {
        self.control.underruns.load(Ordering::Relaxed)
    }
    pub fn snapshot(&self) -> Snapshot {
        let mut s = self.state.lock().map(|s| s.clone()).unwrap_or(Snapshot {
            state: PlaybackState::Failed(PlaybackError::Worker),
            ..Snapshot::default()
        });
        s.volume = f32::from_bits(self.volume.load(Ordering::Relaxed));
        s
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.control.new_source();
        let _ = self.commands.send(Command::Shutdown);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
/// The gain a volume setting plays at. Hearing follows decibels, so a linear
/// slider crowded the audible range into its first fifth; the cube (as in
/// PipeWire's own volume) spreads it out: half the slider is −18 dB.
fn volume_gain(volume: f32) -> f32 {
    volume * volume * volume
}
fn normal_volume(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        DEFAULT_VOLUME
    }
}
fn seek_position(v: f64, duration: u32) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        v.max(0.0).min(if duration > 0 {
            f64::from(duration)
        } else {
            86_400.0
        })
    }
}
fn valid_url(v: &str) -> bool {
    v.len() <= 16_384
        && !v.chars().any(char::is_control)
        && reqwest::Url::parse(v).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.port_or_known_default() == Some(443)
        })
}
/// Where a track plays from: its address, or none for one the cache keeps
/// whole.
#[derive(Clone, Default)]
pub struct Link {
    pub url: Option<String>,
    /// Its MP3 when it plays as FLAC, to estimate its loudness by.
    pub twin: Option<Zeroizing<String>>,
}
impl From<Option<String>> for Link {
    fn from(url: Option<String>) -> Self {
        Self { url, twin: None }
    }
}
#[derive(Clone)]
struct Source {
    url: Option<Zeroizing<String>>,
    twin: Option<Zeroizing<String>>,
    duration: u32,
    key: Option<CacheKey>,
    /// A plain file (MP3) is cached as VK's original file and decoded on
    /// each play; without one, a playlist (HLS) caches its decoded PCM.
    store: Option<MediaStore>,
    /// The track's normalization level, the same through its seeks.
    gain: Arc<crate::audio::loudness::TrackGain>,
    /// A file on this computer (`local_music`): played from disk as it is,
    /// with no cache, download or loudness measure.
    file: Option<std::path::PathBuf>,
}
impl Source {
    /// A track's audio at `url`; a local file's link (`local_music`) plays
    /// that file.
    fn new(link: impl Into<Link>, duration: u32, key: Option<CacheKey>) -> Self {
        let Link { url, twin } = link.into();
        let file = url.as_deref().and_then(crate::audio::local_music::file_of);
        Self {
            url: url.filter(|_| file.is_none()).map(Zeroizing::new),
            twin,
            duration,
            key,
            store: None,
            gain: Arc::default(),
            file,
        }
    }
}
/// Give `source` its normalization level: the measured one when known, a
/// careful one until measured, none when normalization is off.
fn prepare_gain(mut source: Source, output: &Output) -> Source {
    let normalize = output.normalize.load(Ordering::Relaxed);
    source.gain = Arc::new(match (&output.levels, source.key, &source.file) {
        // A local file's level is kept by the file itself, not by a VK key.
        (Some(levels), _, Some(path)) if normalize => crate::audio::loudness::TrackGain::new(
            crate::audio::loudness::file_id(path)
                .and_then(|id| levels.get_file(&id))
                .map_or(crate::audio::loudness::FALLBACK_DB, |level| level.gain_db()),
        ),
        (Some(levels), Some(key), None) if normalize => crate::audio::loudness::TrackGain::new(
            levels
                .get(key)
                .map_or(crate::audio::loudness::FALLBACK_DB, |level| level.gain_db()),
        ),
        _ => crate::audio::loudness::TrackGain::unity(),
    });
    source
}
/// Give `source` its original-file store when it is a plain file: a link
/// that is not an HLS playlist, or, without a link, a file stored whole.
fn attach_store(mut source: Source, cache: Option<&AudioCache>) -> Source {
    let (Some(cache), Some(key), None) = (cache, source.key, &source.file) else {
        return source;
    };
    let store = MediaStore::new(cache.clone(), key);
    let plain = match source.url.as_deref() {
        Some(url) => !playlist_url(url),
        None => store.complete().is_some(),
    };
    if plain {
        source.store = Some(store);
    }
    source
}
fn playlist_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| url.path().ends_with(".m3u8"))
}
/// Fetches the rest of a plain file into its store while it plays, so seeks
/// and later plays need no network; the counterpart of `Prefetch` for PCM.
struct Download {
    cancellation: crate::audio::media_decoder::Cancellation,
    worker: Option<JoinHandle<()>>,
}
impl Download {
    fn start(url: &str, store: &MediaStore) -> Option<Self> {
        let store = store.at_current_revision().ok()?;
        let url = Zeroizing::new(url.to_owned());
        let cancellation = crate::audio::media_decoder::Cancellation::default();
        let worker_cancellation = cancellation.clone();
        let worker = thread::Builder::new()
            .name("vk-track-download".into())
            .spawn(move || {
                match crate::audio::media_decoder::download(&url, &store, &worker_cancellation) {
                    Ok(()) if store.complete().is_some() => {
                        crate::diagnostics::event("decoder", "download_complete");
                    }
                    Ok(()) => crate::diagnostics::event("decoder", "download_stopped no_room"),
                    Err(_) if worker_cancellation.is_canceled() => {}
                    Err(error) => log_decoder_io_error("download_failed", &error),
                }
            })
            .ok()?;
        Some(Self {
            cancellation,
            worker: Some(worker),
        })
    }
}
impl Drop for Download {
    fn drop(&mut self) {
        self.cancellation.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
// Relative frames use 48 bits (more than every u32-second 48 kHz track);
// the remaining bits version refills so an in-flight callback cannot overwrite
// the position of a seek, including a seek to the same sample position.
const PCM_FRAME_MASK: u64 = (1_u64 << 48) - 1;
const PCM_EPOCH_STEP: u64 = 1_u64 << 48;

/// Producer-only bookkeeping. The audio callback never locks this mutex.
struct PcmWindow {
    start_frame: u64,
    end_frame: u64,
}
impl PcmWindow {
    fn sample_len(&self, pcm: &Pcm) -> usize {
        self.end_frame.saturating_sub(self.start_frame) as usize * pcm.channels
    }
    fn writable(&mut self, pcm: &Pcm) -> usize {
        let read = pcm.cursor.load(Ordering::Acquire) & PCM_FRAME_MASK;
        self.start_frame = self
            .start_frame
            .max(read.saturating_sub(pcm.history_frames as u64));
        pcm.start_frame.store(self.start_frame, Ordering::Release);
        let ahead = self.end_frame.saturating_sub(read) as usize * pcm.channels;
        pcm.capacity
            .saturating_sub(self.sample_len(pcm))
            .min(pcm.ahead_capacity.saturating_sub(ahead))
    }
    fn append(&mut self, pcm: &Pcm, bytes: &[u8]) {
        let frame_bytes = pcm.channels * size_of::<f32>();
        let frames = bytes.len() / frame_bytes;
        let capacity_frames = pcm.capacity / pcm.channels;
        for (index, frame) in bytes[..frames * frame_bytes]
            .chunks_exact(frame_bytes)
            .enumerate()
        {
            let slot =
                ((self.end_frame + index as u64) % capacity_frames as u64) as usize * pcm.channels;
            for (channel, raw) in frame.as_chunks::<4>().0.iter().enumerate() {
                let value = f32::from_le_bytes(*raw);
                let value = if value.is_finite() {
                    value.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                pcm.samples[slot + channel].store(value.to_bits(), Ordering::Relaxed);
            }
        }
        self.end_frame += frames as u64;
        // Publishing the complete frames after their samples makes them visible
        // to the callback as one ordered append, without a callback-side lock.
        pcm.end_frame.store(self.end_frame, Ordering::Release);
    }
}
struct Pcm {
    window: Mutex<PcmWindow>,
    samples: Box<[AtomicU32]>,
    cursor: AtomicU64,
    start_frame: AtomicU64,
    end_frame: AtomicU64,
    primed: AtomicU64,
    underruns: Arc<AtomicU64>,
    space: Condvar,
    capacity: usize,
    ahead_capacity: usize,
    history_frames: usize,
    channels: usize,
    sample_rate: u32,
    canceled: AtomicBool,
    paused: AtomicBool,
    /// Shared with `Player::pause`/`resume`: read directly by the audio
    /// callback so pause/resume takes effect on the next quantum without
    /// waiting for the controller thread or disk-cache locks.
    control_paused: Arc<AtomicBool>,
    eof: AtomicBool,
    /// The source was a plain file, read to its last byte.
    read_out: AtomicBool,
    read_failed: AtomicBool,
    device_failed: AtomicBool,
    started: AtomicBool,
    volume: Arc<AtomicU32>,
    equalizer: Arc<crate::audio::equalizer::Shared>,
    /// Frames this stream fades in over from its first frame (0: none).
    /// Frames count from where the stream started, not from the track's start.
    /// A seek or pause sets it to 0: the crossfade is over at once.
    fade_in_len: AtomicU64,
    /// Frame where a crossfade out starts (`NO_FADE`: none) and its length.
    fade_out_from: AtomicU64,
    fade_out_len: AtomicU64,
    /// The track's normalization level and whether normalization is on.
    track_gain: Arc<crate::audio::loudness::TrackGain>,
    normalize: Arc<AtomicBool>,
}
const NO_FADE: u64 = u64::MAX;
impl Pcm {
    fn new(channels: u16, sample_rate: u32, volume: Arc<AtomicU32>, paused: bool) -> Self {
        let channels = usize::from(channels).max(1);
        let max_frames = MAX_PCM_BYTES / size_of::<f32>() / channels;
        let ahead_frames = (sample_rate as usize * BUFFER_SECONDS).min(max_frames / 2);
        let history_frames =
            (sample_rate as usize * HISTORY_SECONDS).min(max_frames - ahead_frames);
        let capacity = (ahead_frames + history_frames).max(1) * channels;
        Self {
            window: Mutex::new(PcmWindow {
                start_frame: 0,
                end_frame: 0,
            }),
            samples: (0..capacity)
                .map(|_| AtomicU32::new(0))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            cursor: AtomicU64::new(0),
            start_frame: AtomicU64::new(0),
            end_frame: AtomicU64::new(0),
            primed: AtomicU64::new(0),
            underruns: Arc::new(AtomicU64::new(0)),
            space: Condvar::new(),
            capacity,
            ahead_capacity: ahead_frames * channels,
            history_frames,
            channels,
            sample_rate,
            canceled: AtomicBool::new(false),
            paused: AtomicBool::new(paused),
            control_paused: Arc::default(),
            eof: AtomicBool::new(false),
            read_out: AtomicBool::new(false),
            read_failed: AtomicBool::new(false),
            device_failed: AtomicBool::new(false),
            started: AtomicBool::new(false),
            volume,
            equalizer: Arc::default(),
            fade_in_len: AtomicU64::new(0),
            fade_out_from: AtomicU64::new(NO_FADE),
            fade_out_len: AtomicU64::new(0),
            track_gain: Arc::default(),
            normalize: Arc::default(),
        }
    }
    /// Has `push_pcm` look again at what it waits for: call it after setting a
    /// flag that ends the wait. Taking the lock first keeps the call from
    /// falling between that look and the sleep, where it would be lost.
    fn wake_producer(&self) {
        drop(self.window.lock());
        self.space.notify_all();
    }
    /// Plays at full level from now on, whatever fade-in was under way.
    fn end_fade_in(&self) {
        self.fade_in_len.store(0, Ordering::Release);
    }
    /// Nothing more is decoded: the track ended or could not be read on.
    fn decoded_out(&self) -> bool {
        self.eof.load(Ordering::Acquire) || self.read_failed.load(Ordering::Acquire)
    }
    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire) || self.control_paused.load(Ordering::Acquire)
    }

    fn is_primed(&self) -> bool {
        let epoch = self.cursor.load(Ordering::Acquire) & !PCM_FRAME_MASK;
        self.primed.load(Ordering::Acquire) == (epoch | 1)
    }
    fn mark_primed(&self, cursor: u64) {
        let previous = self.primed.load(Ordering::Acquire);
        let epoch = cursor & !PCM_FRAME_MASK;
        if self.cursor.load(Ordering::Acquire) & !PCM_FRAME_MASK == epoch {
            // A controller seek may publish its own priming token between these
            // reads. Never overwrite that new token with an old callback's one.
            let _ = self.primed.compare_exchange(
                previous,
                epoch | 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }
    fn buffered_range(&self, offset: f64, duration: u32) -> (f64, f64, bool) {
        let cursor = self.cursor.load(Ordering::Acquire);
        let read = cursor & PCM_FRAME_MASK;
        let end = self.end_frame.load(Ordering::Acquire);
        if (self.cursor.load(Ordering::Acquire) ^ cursor) & !PCM_FRAME_MASK != 0 {
            return (offset, offset, false);
        }
        let limit = |time: f64| {
            if duration > 0 {
                time.min(f64::from(duration))
            } else {
                time
            }
        };
        let position = limit(offset + read as f64 / f64::from(self.sample_rate));
        let end_time = limit(offset + end as f64 / f64::from(self.sample_rate));
        (position, end_time.max(position), end > read)
    }
    fn seek_cached(&self, target: f64, offset: f64, duration: u32) -> bool {
        let frame = (seek_position(target, duration) - offset) * f64::from(self.sample_rate);
        if !frame.is_finite() || frame < 0.0 || frame >= PCM_FRAME_MASK as f64 {
            return false;
        }
        let frame = (frame + 1e-6).floor() as u64;
        // Serialize with producer eviction, never with the callback.
        let Ok(window) = self.window.lock() else {
            return false;
        };
        if frame < window.start_frame || frame > window.end_frame {
            return false;
        }
        let mut cursor = self.cursor.load(Ordering::Acquire);
        loop {
            let next = (cursor.wrapping_add(PCM_EPOCH_STEP) & !PCM_FRAME_MASK) | frame;
            match self.cursor.compare_exchange_weak(
                cursor,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(current) => cursor = current,
            }
        }
        let epoch = self.cursor.load(Ordering::Acquire) & !PCM_FRAME_MASK;
        self.primed.store(
            if self.started.load(Ordering::Acquire) && frame < window.end_frame {
                epoch | 1
            } else {
                0
            },
            Ordering::Release,
        );
        drop(window);
        self.space.notify_one();
        true
    }
}
/// Smoothstep: 0 to 1 with a flat start and end.
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
#[cfg(test)]
fn render(output: &mut [f32], pcm: &Pcm) {
    render_equalized(output, pcm, &mut crate::audio::equalizer::Processor::new());
}
fn render_equalized(
    output: &mut [f32],
    pcm: &Pcm,
    equalizer: &mut crate::audio::equalizer::Processor,
) {
    output.fill(0.0);
    if pcm.canceled.load(Ordering::Acquire) || pcm.is_paused() {
        return;
    }
    let cursor = pcm.cursor.load(Ordering::Acquire);
    let read = cursor & PCM_FRAME_MASK;
    let start = pcm.start_frame.load(Ordering::Acquire);
    let end = pcm.end_frame.load(Ordering::Acquire);
    if read < start || read > end {
        return;
    }
    let available = end.saturating_sub(read) as usize;
    let finished = pcm.decoded_out();
    let startup = (pcm.sample_rate as usize / 2).max(1);
    let primed = (cursor & !PCM_FRAME_MASK) | 1;
    if pcm.primed.load(Ordering::Acquire) != primed && !finished && available < startup {
        return;
    }
    let requested = output.len() / pcm.channels;
    let frames = requested.min(available);
    let volume = volume_gain(f32::from_bits(pcm.volume.load(Ordering::Relaxed)));
    let fade_in_len = pcm.fade_in_len.load(Ordering::Acquire);
    let fade_out_from = pcm.fade_out_from.load(Ordering::Acquire);
    let fade_out_len = pcm.fade_out_len.load(Ordering::Relaxed).max(1);
    let capacity_frames = pcm.capacity / pcm.channels;
    // The track's normalization level eases to its target, then holds.
    let normalize = pcm.normalize.load(Ordering::Relaxed);
    let (mut level, level_target) = pcm.track_gain.load();
    let ease =
        1.0 / (crate::audio::loudness::EASE_SECONDS as f32 * pcm.sample_rate as f32).max(1.0);
    for (index, output) in output[..frames * pcm.channels]
        .chunks_exact_mut(pcm.channels)
        .enumerate()
    {
        let at = read + index as u64;
        let slot = (at % capacity_frames as u64) as usize * pcm.channels;
        // Equal-power crossfade (the tracks' sum keeps its loudness) along
        // an S-curve: both ends are gentle, so the new track does not pop in
        // and the old one does not drop out, and a longer crossfade changes
        // the level more slowly throughout.
        let mut gain = volume;
        if normalize {
            level += (level_target - level) * ease;
            gain *= level;
        }
        if at < fade_in_len {
            let t = smooth(at as f32 / fade_in_len as f32);
            gain *= (t * std::f32::consts::FRAC_PI_2).sin();
        }
        if at >= fade_out_from {
            let t = smooth(((at - fade_out_from) as f32 / fade_out_len as f32).min(1.0));
            gain *= (t * std::f32::consts::FRAC_PI_2).cos().max(0.0);
        }
        for (channel, sample) in output.iter_mut().enumerate() {
            let raw = f32::from_bits(pcm.samples[slot + channel].load(Ordering::Relaxed));
            *sample = raw * gain;
        }
    }
    if normalize && frames > 0 {
        let freeze = (crate::audio::loudness::FREEZE_SECONDS * f64::from(pcm.sample_rate)) as u64;
        pcm.track_gain.store(level, read + frames as u64 >= freeze);
    }
    let played = &mut output[..frames * pcm.channels];
    equalizer.process(&pcm.equalizer, played, pcm.channels);
    for sample in played {
        *sample = sample.clamp(-1.0, 1.0);
    }
    let next = (cursor & !PCM_FRAME_MASK) | ((read + frames as u64) & PCM_FRAME_MASK);
    if pcm
        .cursor
        .compare_exchange(cursor, next, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        // Only an explicit seek/refill changes the cursor outside this callback.
        // Discard this obsolete quantum instead of advancing the new timeline.
        output.fill(0.0);
        return;
    }
    if frames > 0 {
        pcm.started.store(true, Ordering::Release);
        pcm.mark_primed(cursor);
    }
    if frames < requested
        && !finished
        && pcm.cursor.load(Ordering::Acquire) & !PCM_FRAME_MASK == cursor & !PCM_FRAME_MASK
        && !pcm.is_paused()
        && !pcm.canceled.load(Ordering::Acquire)
    {
        pcm.underruns.fetch_add(1, Ordering::Relaxed);
        let _ = pcm
            .primed
            .compare_exchange(primed, 0, Ordering::AcqRel, Ordering::Acquire);
    }
    // No mutex, allocation, I/O, or futex wake occurs on the RT thread. A
    // bounded producer wait rechecks the atomic cursor when space becomes free.
}
#[cfg(test)]
fn feed(mut input: impl Read, pcm: &Pcm) {
    let mut bytes = [0_u8; 16_387];
    let mut carry = 0;
    let frame_bytes = pcm.channels * size_of::<f32>();
    loop {
        if pcm.canceled.load(Ordering::Acquire) {
            break;
        }
        let count = match input.read(&mut bytes[carry..16_384]) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                pcm.read_failed.store(true, Ordering::Release);
                break;
            }
        };
        let available = carry + count;
        let complete = available / frame_bytes * frame_bytes;
        if !push_pcm(&bytes[..complete], pcm, &AtomicBool::new(false)) {
            break;
        }
        carry = available - complete;
        bytes.copy_within(complete..available, 0);
    }
    if carry != 0 && !pcm.canceled.load(Ordering::Acquire) {
        pcm.read_failed.store(true, Ordering::Release);
    }
    pcm.eof.store(true, Ordering::Release);
}
const FRAME_BYTES: usize = CHANNELS as usize * size_of::<f32>();
const DISK_READ_FRAMES: usize = 4_096;

#[derive(Clone)]
struct CacheBinding {
    cache: AudioCache,
    key: CacheKey,
}
impl CacheBinding {
    fn read(&self, frame: u64) -> Vec<u8> {
        self.cache
            .read_contiguous(&self.key, frame, DISK_READ_FRAMES)
            .unwrap_or_default()
    }
    fn complete(&self) -> Option<u64> {
        self.cache
            .complete_frames(&self.key)
            .ok()
            .flatten()
            .filter(|end| completed_duration_plausible(*end, self.key.duration))
    }
    fn next_range(&self, frame: u64) -> Option<u64> {
        self.cache
            .ranges(&self.key)
            .ok()?
            .into_iter()
            .filter_map(|(start, _)| (start > frame).then_some(start))
            .min()
    }
}
fn binding(source: &Source, cache: Option<&AudioCache>) -> Option<CacheBinding> {
    // A local file is on disk already: no decoded copy of it is kept.
    if source.file.is_some() {
        return None;
    }
    Some(CacheBinding {
        cache: cache?.clone(),
        key: source.key?,
    })
}
// Commit sizeable contiguous writes rather than fsyncing each decoded block.
// Drop flushes the tail on pause/seek/stop so played audio remains reusable.
struct CacheWriter {
    cache: Option<CacheBinding>,
    start: u64,
    bytes: Vec<u8>,
    revision: Option<u64>,
}
impl CacheWriter {
    fn new(cache: Option<&CacheBinding>) -> Self {
        Self {
            cache: cache.cloned(),
            start: 0,
            bytes: Vec::with_capacity(256 * 1024),
            revision: None,
        }
    }
    fn append(&mut self, frame: u64, bytes: &[u8]) -> bool {
        if self.cache.is_none() {
            return true;
        }
        let mut saved = true;
        if self.bytes.is_empty() {
            self.start = frame;
        } else if self.start + (self.bytes.len() / FRAME_BYTES) as u64 != frame {
            saved = self.flush();
            self.start = frame;
        }
        self.bytes.extend_from_slice(bytes);
        if self.bytes.len() >= 256 * 1024 {
            saved &= self.flush();
        }
        saved
    }
    fn flush(&mut self) -> bool {
        let mut saved = true;
        if !self.bytes.is_empty() {
            if let Some(cache) = &self.cache {
                let result = match self.revision {
                    Some(revision) => {
                        cache
                            .cache
                            .write_at_revision(&cache.key, self.start, &self.bytes, revision)
                    }
                    None => cache.cache.write_range(&cache.key, self.start, &self.bytes),
                };
                saved = result.is_ok_and(|frames| frames == self.bytes.len() / FRAME_BYTES);
            }
            self.bytes.clear();
        }
        saved
    }
}
impl Drop for CacheWriter {
    fn drop(&mut self) {
        self.flush();
    }
}
fn frame_at(time: f64) -> u64 {
    (time.max(0.0) * f64::from(SAMPLE_RATE)).floor() as u64
}
fn frame_time(frame: u64) -> f64 {
    frame as f64 / f64::from(SAMPLE_RATE)
}
fn push_pcm(bytes: &[u8], pcm: &Pcm, canceled: &AtomicBool) -> bool {
    let frame_bytes = pcm.channels * size_of::<f32>();
    if !bytes.len().is_multiple_of(frame_bytes) {
        return false;
    }
    let mut cursor = 0;
    while cursor < bytes.len()
        && !canceled.load(Ordering::Acquire)
        && !pcm.canceled.load(Ordering::Acquire)
    {
        let Ok(mut window) = pcm.window.lock() else {
            return false;
        };
        let mut writable = window.writable(pcm);
        while writable < pcm.channels
            && !canceled.load(Ordering::Acquire)
            && !pcm.canceled.load(Ordering::Acquire)
        {
            // Resuming needs no wake: a second less is still plenty.
            let nap = if pcm.is_paused() {
                TOP_UP_PAUSED
            } else {
                TOP_UP
            };
            let Ok((guard, _)) = pcm.space.wait_timeout(window, nap) else {
                return false;
            };
            window = guard;
            writable = window.writable(pcm);
        }
        if canceled.load(Ordering::Acquire) || pcm.canceled.load(Ordering::Acquire) {
            return false;
        }
        let frames = ((bytes.len() - cursor) / frame_bytes).min(writable / pcm.channels);
        let count = frames * frame_bytes;
        window.append(pcm, &bytes[cursor..cursor + count]);
        cursor += count;
    }
    cursor == bytes.len()
}
fn prefill(pcm: &Pcm, bytes: &[u8], was_started: bool) {
    if let Ok(mut window) = pcm.window.lock() {
        window.start_frame = 0;
        window.end_frame = 0;
        pcm.end_frame.store(0, Ordering::Release);
        pcm.start_frame.store(0, Ordering::Release);
        pcm.primed.store(0, Ordering::Release);
        pcm.eof.store(false, Ordering::Release);
        pcm.read_out.store(false, Ordering::Release);
        pcm.read_failed.store(false, Ordering::Release);
        pcm.started
            .store(was_started && !bytes.is_empty(), Ordering::Release);
        let previous = pcm.cursor.load(Ordering::Acquire);
        let epoch = previous.wrapping_add(PCM_EPOCH_STEP) & !PCM_FRAME_MASK;
        pcm.cursor.store(epoch, Ordering::Release);
        let maximum = bytes.len().min(pcm.ahead_capacity * size_of::<f32>());
        window.append(pcm, &bytes[..maximum]);
        pcm.primed.store(
            if was_started && maximum > 0 {
                epoch | 1
            } else {
                0
            },
            Ordering::Release,
        );
    }
}
type DecoderFactory = fn(&str, f64) -> std::io::Result<crate::audio::media_decoder::Stream>;
type DecoderSlot = Arc<Mutex<Option<crate::audio::media_decoder::Cancellation>>>;
/// Each track's sound as its decoders find it, by cache key: playing,
/// prefetching or preloading, they read the same file. A new decoder (a
/// seek, a replay) starts from nothing, so what the last one found stays
/// shown until it has measured its own.
static HEARD: Mutex<VecDeque<(CacheKey, Heard, Option<Sound>)>> = Mutex::new(VecDeque::new());
const HEARD_KEPT: usize = 32;

/// `new`, or `last` until `new` has a bitrate too.
fn heard_last(new: &Heard, last: Option<Sound>) -> Option<Sound> {
    let new = new.sound();
    new.filter(|sound| sound.kbps.is_some()).or(last).or(new)
}

fn watch_sound(key: CacheKey, heard: Heard) {
    let Ok(mut watched) = HEARD.lock() else {
        return;
    };
    let last = watched
        .iter()
        .position(|(watched, ..)| *watched == key)
        .and_then(|at| watched.remove(at))
        .and_then(|(_, old, last)| heard_last(&old, last));
    watched.push_front((key, heard, last));
    watched.truncate(HEARD_KEPT);
}

#[cfg(any(test, feature = "testing"))]
pub fn heard_for_test(key: CacheKey, sound: Sound) {
    watch_sound(key, Heard::found(sound));
}

/// The sound of the track with this cache key in the format it last played
/// in; in the one before while the new one is not measured yet, and `None`
/// until a decoder has begun.
pub fn sound(key: CacheKey) -> Option<Sound> {
    let watched = HEARD.lock().ok()?;
    let mut found = watched
        .iter()
        .filter(|(watched, ..)| watched.in_format(key.format) == key)
        .filter_map(|(_, heard, last)| heard_last(heard, *last))
        .peekable();
    let newest = found.peek().copied();
    found.find(|sound| sound.kbps.is_some()).or(newest)
}

fn spawn_decoder(url: &str, offset: f64) -> std::io::Result<crate::audio::media_decoder::Stream> {
    crate::audio::media_decoder::open(url, offset)
}
fn log_decoder_io_error(stage: &str, error: &std::io::Error) {
    // Decoder errors carry fixed reasons and code lines; a temporary file's
    // own error may append its path, which stays out of the log.
    let reason = error.to_string();
    let reason = reason.split(" at path").next().unwrap_or_default();
    crate::diagnostics::event(
        "decoder",
        &format!("{stage} kind={:?} reason={reason}", error.kind()),
    );
}
fn log_stream(event: &str, frame: u64, duration: u32) {
    crate::diagnostics::event(
        "decoder",
        &format!("{event} at_s={:.2} track_s={duration}", frame_time(frame)),
    );
}
fn finish_decoder(
    slot: &DecoderSlot,
    canceled: &AtomicBool,
    force: bool,
) -> Result<(), PlaybackError> {
    if let Some(handle) = slot.lock().map_err(|_| PlaybackError::Worker)?.take()
        && (force || canceled.load(Ordering::Acquire))
    {
        handle.cancel();
    }
    Ok(())
}
fn pump(
    source: &Source,
    cache: Option<&CacheBinding>,
    frame: u64,
    pcm: &Pcm,
    canceled: &AtomicBool,
    decoder_slot: &DecoderSlot,
    control: &Control,
) -> Result<(), PlaybackError> {
    pump_mode(
        source,
        cache,
        frame,
        Some(pcm),
        canceled,
        decoder_slot,
        control,
        None,
        None,
        None,
        spawn_decoder,
    )
}

#[expect(clippy::too_many_arguments)]
fn pump_mode(
    source: &Source,
    cache: Option<&CacheBinding>,
    mut frame: u64,
    pcm: Option<&Pcm>,
    canceled: &AtomicBool,
    decoder_slot: &DecoderSlot,
    control: &Control,
    revision: Option<u64>,
    stop_at: Option<u64>,
    eof_frame: Option<&AtomicU64>,
    decoder: DecoderFactory,
) -> Result<(), PlaybackError> {
    let first_frame = frame;
    let mut writer = CacheWriter::new(cache);
    writer.revision = revision;
    loop {
        if canceled.load(Ordering::Relaxed) {
            return Ok(());
        }
        if revision.is_some_and(|revision| {
            cache
                .and_then(|cache| cache.cache.policy().ok())
                .is_none_or(|(_, current)| current != revision)
        }) {
            return Err(PlaybackError::CacheMiss);
        }
        if stop_at.is_some_and(|end| frame >= end) {
            return Ok(());
        }
        if let Some(cache) = cache {
            let bytes = cache.read(frame);
            if !bytes.is_empty() {
                if pcm.is_some_and(|pcm| !push_pcm(&bytes, pcm, canceled)) {
                    return Ok(());
                }
                frame += (bytes.len() / FRAME_BYTES) as u64;
                continue;
            }
            if let Some(end) = cache.complete()
                && frame >= end
            {
                log_stream("cache_end", end, source.duration);
                if let Some(eof_frame) = eof_frame {
                    eof_frame.store(end, Ordering::Release);
                }
                return Ok(());
            }
        }
        let url = source.url.as_deref();
        if source.store.is_none() && url.is_none() && source.file.is_none() {
            return Err(PlaybackError::CacheMiss);
        }
        if url.is_some_and(|url| !valid_url(url)) {
            return Err(PlaybackError::InvalidUrl);
        }
        let next_cached = cache
            .and_then(|cache| cache.next_range(frame))
            .into_iter()
            .chain(stop_at)
            .min();
        log_stream(
            if pcm.is_some() {
                "decode_start"
            } else {
                "prefetch_decode_start"
            },
            frame,
            source.duration,
        );
        let stream = match (&source.store, url) {
            // A file on this computer.
            _ if source.file.is_some() => source.file.as_deref().map_or_else(
                || Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
                |path| crate::audio::media_decoder::open_file(path, frame_time(frame)),
            ),
            // The original file: from disk where stored, from VK otherwise.
            (Some(store), url) => crate::audio::media_decoder::open_stored(
                url.map(String::as_str),
                frame_time(frame),
                Some(store.clone()),
            ),
            (None, Some(url)) => decoder(url, frame_time(frame)),
            (None, None) => return Err(PlaybackError::CacheMiss),
        }
        .map_err(|error| {
            log_decoder_io_error("open_failed", &error);
            PlaybackError::reading(&error)
        })?;
        control.decoder_starts.fetch_add(1, Ordering::Relaxed);
        if let Some(key) = source.key {
            watch_sound(key, stream.heard);
        }
        *decoder_slot.lock().map_err(|_| PlaybackError::Worker)? = Some(stream.cancellation);
        let plain_file = stream.plain_file;
        let mut input = stream.reader;
        if canceled.load(Ordering::Relaxed) {
            let _ = finish_decoder(decoder_slot, canceled, true);
            return Ok(());
        }
        let mut bytes = [0_u8; 32_775];
        let mut carry = 0;
        let reached_eof = loop {
            if canceled.load(Ordering::Relaxed) {
                let _ = finish_decoder(decoder_slot, canceled, true);
                return Ok(());
            }
            let n = match input.read(&mut bytes[carry..32_768]) {
                Ok(0) => break true,
                Ok(n) => n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    log_stream("stream_read_failed_at", frame, source.duration);
                    log_decoder_io_error("stream_read_failed", &error);
                    let _ = finish_decoder(decoder_slot, canceled, true);
                    return Err(PlaybackError::reading(&error));
                }
            };
            let available = carry + n;
            let complete = available / FRAME_BYTES * FRAME_BYTES;
            let frames = (complete / FRAME_BYTES) as u64;
            let take_frames =
                next_cached.map_or(frames, |end| frames.min(end.saturating_sub(frame)));
            let take_bytes = take_frames as usize * FRAME_BYTES;
            if take_bytes > 0 {
                let mut saved = writer.append(frame, &bytes[..take_bytes]);
                if revision.is_some() && frame == first_frame {
                    // Make the initial seek position audible immediately; later
                    // commits stay batched for background throughput.
                    saved &= writer.flush();
                }
                if !saved && revision.is_some() {
                    let _ = finish_decoder(decoder_slot, canceled, true);
                    return Err(PlaybackError::CacheMiss);
                }
                if pcm.is_some_and(|pcm| !push_pcm(&bytes[..take_bytes], pcm, canceled)) {
                    let _ = finish_decoder(decoder_slot, canceled, true);
                    return Ok(());
                }
                frame += take_frames;
            }
            if next_cached.is_some_and(|end| frame >= end) {
                break false;
            }
            carry = available - complete;
            bytes.copy_within(complete..available, 0);
        };
        if reached_eof {
            if carry != 0 {
                log_stream("output_incomplete_frame", frame, source.duration);
                let _ = finish_decoder(decoder_slot, canceled, true);
                return Err(PlaybackError::Decoder);
            }
            finish_decoder(decoder_slot, canceled, false)?;
            if canceled.load(Ordering::Relaxed) {
                return Ok(());
            }
            if !writer.flush() && revision.is_some() {
                return Err(PlaybackError::CacheMiss);
            }
            if let Some(pcm) = pcm {
                pcm.read_out.store(plain_file.get(), Ordering::Release);
            }
            if !completed_duration_plausible(frame, source.duration) {
                // A plain file read to its last byte ends where the track
                // ends: VK's stated length is sometimes seconds off, and
                // such a track used to fail just before its real end. Only
                // a playlist of parts could have been cut short unnoticed.
                if !plain_file.get() {
                    log_stream("output_duration_incomplete", frame, source.duration);
                    return Err(PlaybackError::Decoder);
                }
                log_stream("output_shorter_than_vk", frame, source.duration);
            }
            log_stream("decode_end", frame, source.duration);
            if let Some(eof_frame) = eof_frame {
                eof_frame.store(frame, Ordering::Release);
            } else if let Some(cache) = cache {
                let _ = cache.cache.mark_complete(&cache.key, frame);
            }
            return Ok(());
        }
        // This missing interval is filled. Continue directly from the next
        // existing PCM range instead of fetching/decoding that range again.
        let _ = finish_decoder(decoder_slot, canceled, true);
        if !writer.flush() && revision.is_some() {
            return Err(PlaybackError::CacheMiss);
        }
    }
}
/// The source downloader is independent of the bounded audible PCM window.
/// Cached seeks replace only their disk-to-RAM feeder, not this downloader.
struct Prefetch {
    canceled: Arc<AtomicBool>,
    disabled: AtomicBool,
    decoder_slot: DecoderSlot,
    reader: Mutex<Option<JoinHandle<()>>>,
    result: Arc<Mutex<Option<Result<(), PlaybackError>>>>,
    changed: Arc<Condvar>,
    eof: Arc<AtomicU64>,
    revision: u64,
}
impl Prefetch {
    fn new(
        source: &Source,
        cache: &CacheBinding,
        first_frame: u64,
        control: Arc<Control>,
    ) -> Result<Option<Arc<Self>>, PlaybackError> {
        Self::with_decoder(source, cache, first_frame, control, spawn_decoder)
    }
    fn with_decoder(
        source: &Source,
        cache: &CacheBinding,
        first_frame: u64,
        control: Arc<Control>,
        decoder: DecoderFactory,
    ) -> Result<Option<Arc<Self>>, PlaybackError> {
        let (limit, revision) = cache.cache.policy().map_err(|_| PlaybackError::CacheMiss)?;
        // Metadata may round the duration; leave two seconds of headroom. The
        // actual write count remains authoritative if the budget later changes.
        let required = u64::from(source.duration)
            .saturating_add(2)
            .saturating_mul(u64::from(SAMPLE_RATE))
            .saturating_mul(FRAME_BYTES as u64);
        if source.duration == 0
            || source.url.is_none()
            || limit < required
            || cache.complete().is_some()
        {
            return Ok(None);
        }
        let canceled = Arc::new(AtomicBool::new(false));
        let decoder_slot = Arc::new(Mutex::new(None));
        let result = Arc::new(Mutex::new(None));
        let changed = Arc::new(Condvar::new());
        let eof = Arc::new(AtomicU64::new(0));
        let worker_eof = eof.clone();
        let (worker_cancel, worker_decoder, worker_result, worker_changed) = (
            canceled.clone(),
            decoder_slot.clone(),
            result.clone(),
            changed.clone(),
        );
        let source = source.clone();
        let cache = cache.clone();
        let reader = thread::Builder::new()
            .name("vk-track-prefetch".into())
            .spawn(move || {
                // Prioritize the requested seek position, then fill its prefix.
                let status = pump_mode(
                    &source,
                    Some(&cache),
                    first_frame,
                    None,
                    &worker_cancel,
                    &worker_decoder,
                    &control,
                    Some(revision),
                    None,
                    Some(&worker_eof),
                    decoder,
                )
                .and_then(|()| {
                    if worker_cancel.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let end = worker_eof.load(Ordering::Acquire);
                    if !completed_duration_plausible(end, source.duration) {
                        log_stream("prefetch_duration_incomplete", end, source.duration);
                        return Err(PlaybackError::Decoder);
                    }
                    if first_frame > 0 {
                        pump_mode(
                            &source,
                            Some(&cache),
                            0,
                            None,
                            &worker_cancel,
                            &worker_decoder,
                            &control,
                            Some(revision),
                            Some(first_frame),
                            Some(&AtomicU64::new(0)),
                            decoder,
                        )?;
                    }
                    if worker_cancel.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    cache
                        .cache
                        .mark_complete_at_revision(&cache.key, end, revision)
                        .map_err(|_| PlaybackError::CacheMiss)?;
                    Ok(())
                });
                match &status {
                    Ok(()) if !worker_cancel.load(Ordering::Acquire) => {
                        crate::diagnostics::event("decoder", "prefetch_complete");
                    }
                    Err(error) => crate::diagnostics::event(
                        "decoder",
                        &format!("prefetch_failed error={error:?}"),
                    ),
                    Ok(()) => {}
                }
                if let Ok(mut result) = worker_result.lock() {
                    *result = Some(status);
                }
                worker_changed.notify_all();
            })
            .map_err(|_| PlaybackError::Worker)?;
        Ok(Some(Arc::new(Self {
            canceled,
            disabled: AtomicBool::new(false),
            decoder_slot,
            reader: Mutex::new(Some(reader)),
            result,
            changed,
            eof,
            revision,
        })))
    }
    fn stop(&self) {
        self.disabled.store(true, Ordering::Release);
        self.canceled.store(true, Ordering::Release);
        self.changed.notify_all();
        if let Ok(mut guard) = self.decoder_slot.lock()
            && let Some(process) = guard.as_mut()
        {
            process.cancel();
        }
        let reader = self.reader.lock().ok().and_then(|mut reader| reader.take());
        if let Some(reader) = reader {
            let _ = reader.join();
        }
        if let Ok(mut guard) = self.decoder_slot.lock()
            && let Some(process) = guard.take()
        {
            process.cancel();
        }
    }
}
impl Drop for Prefetch {
    fn drop(&mut self) {
        self.stop();
    }
}

#[expect(clippy::too_many_arguments)]
fn pump_from_prefetch(
    source: &Source,
    cache: &CacheBinding,
    mut frame: u64,
    pcm: &Pcm,
    canceled: &AtomicBool,
    decoder_slot: &DecoderSlot,
    control: &Control,
    prefetch: &Prefetch,
) -> Result<(), PlaybackError> {
    loop {
        if canceled.load(Ordering::Acquire) || pcm.canceled.load(Ordering::Acquire) {
            return Ok(());
        }
        let bytes = cache.read(frame);
        if !bytes.is_empty() {
            if !push_pcm(&bytes, pcm, canceled) {
                return Ok(());
            }
            frame += (bytes.len() / FRAME_BYTES) as u64;
            continue;
        }
        // A requested tail can finish before the downloader backfills the
        // missing prefix. This validated natural EOF belongs to audible media,
        // independently of whether the entire track is ready for offline reuse.
        let end = prefetch.eof.load(Ordering::Acquire);
        if end > 0 && frame >= end {
            log_stream("prefetch_end", end, source.duration);
            return Ok(());
        }
        if let Some(end) = cache.complete().filter(|end| frame >= *end) {
            log_stream("cache_end", end, source.duration);
            return Ok(());
        }
        let policy_changed = !cache
            .cache
            .policy()
            .is_ok_and(|(_, revision)| revision == prefetch.revision);
        let result = prefetch
            .result
            .lock()
            .map_err(|_| PlaybackError::Worker)?
            .clone();
        if policy_changed
            || prefetch.disabled.load(Ordering::Acquire)
            || matches!(result, Some(Ok(())) | Some(Err(PlaybackError::CacheMiss)))
        {
            // Explicit cache changes and insufficient writes downgrade to the
            // bounded streaming path. Stop the downloader before a new decode stream.
            prefetch.stop();
            return pump(
                source,
                Some(cache),
                frame,
                pcm,
                canceled,
                decoder_slot,
                control,
            );
        }
        if let Some(Err(error)) = result {
            crate::diagnostics::event(
                "decoder",
                &format!(
                    "playback_stopped_by_prefetch at_s={:.2} error={error:?}",
                    frame_time(frame)
                ),
            );
            return Err(error);
        }
        let result = prefetch.result.lock().map_err(|_| PlaybackError::Worker)?;
        let _ = prefetch.changed.wait_timeout(result, TICK);
    }
}

struct Pump {
    canceled: Arc<AtomicBool>,
    decoder_slot: DecoderSlot,
    reader: Option<JoinHandle<()>>,
    error: Arc<Mutex<Option<PlaybackError>>>,
    pcm: Arc<Pcm>,
}
impl Pump {
    fn new(
        source: Source,
        cache: Option<CacheBinding>,
        frame: u64,
        pcm: Arc<Pcm>,
        control: Arc<Control>,
        prefetch: Option<Arc<Prefetch>>,
    ) -> Result<Self, PlaybackError> {
        let canceled = Arc::new(AtomicBool::new(false));
        let decoder_slot = Arc::new(Mutex::new(None));
        let error = Arc::new(Mutex::new(None));
        let (reader_canceled, reader_decoder, reader_error, reader_pcm) = (
            canceled.clone(),
            decoder_slot.clone(),
            error.clone(),
            pcm.clone(),
        );
        let reader = thread::Builder::new()
            .name("vk-pcm-source".into())
            .spawn(move || {
                let result = match (prefetch.as_deref(), cache.as_ref()) {
                    (Some(prefetch), Some(cache)) => pump_from_prefetch(
                        &source,
                        cache,
                        frame,
                        &reader_pcm,
                        &reader_canceled,
                        &reader_decoder,
                        &control,
                        prefetch,
                    ),
                    _ => pump(
                        &source,
                        cache.as_ref(),
                        frame,
                        &reader_pcm,
                        &reader_canceled,
                        &reader_decoder,
                        &control,
                    ),
                };
                if !reader_canceled.load(Ordering::Relaxed) {
                    match result {
                        Ok(()) => reader_pcm.eof.store(true, Ordering::Release),
                        Err(failure) => {
                            crate::diagnostics::event(
                                "decoder",
                                &format!("source_failed error={failure:?}"),
                            );
                            if let Ok(mut error) = reader_error.lock() {
                                *error = Some(failure);
                            }
                            reader_pcm.read_failed.store(true, Ordering::Relaxed);
                        }
                    }
                }
            })
            .map_err(|_| PlaybackError::Worker)?;
        Ok(Self {
            canceled,
            decoder_slot,
            reader: Some(reader),
            error,
            pcm,
        })
    }
    fn failure(&self) -> Option<PlaybackError> {
        self.error.lock().ok()?.clone()
    }
}
impl Drop for Pump {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
        self.pcm.wake_producer();
        if let Ok(mut guard) = self.decoder_slot.lock()
            && let Some(decoder_slot) = guard.as_mut()
        {
            decoder_slot.cancel();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Ok(mut guard) = self.decoder_slot.lock()
            && let Some(decoder_slot) = guard.take()
        {
            decoder_slot.cancel();
        }
    }
}
struct Running {
    pump: Option<Pump>,
    /// None for a preloaded track until its turn is near.
    stream: Option<OutputStream>,
    /// The stream asks for no audio, so that the device can sleep.
    asleep: bool,
    /// Outputs opened again in a row, and where the last one took over.
    output_recoveries: u8,
    recovered_at: f64,
    pcm: Arc<Pcm>,
    offset: f64,
    duration: u32,
    cache: Option<CacheBinding>,
    prefetch: Option<Arc<Prefetch>>,
    store: Option<MediaStore>,
    _download: Option<Download>,
    /// The track's loudness measurement, stopped with it.
    _loudness: Option<crate::audio::loudness::Job>,
    _pin: Option<CachePin>,
}
impl Running {
    /// A new output for a track whose device is gone: unplugged, asleep with
    /// the computer, or its sound server restarted.
    fn recover_output(&mut self, device: &Device, control: &Control) -> Result<(), PlaybackError> {
        if self.output_recoveries >= 2 {
            return Err(PlaybackError::Device);
        }
        self.output_recoveries += 1;
        crate::diagnostics::event(
            OUTPUT_LOG,
            &format!("output_recovery attempt={}", self.output_recoveries),
        );
        // Join the old callbacks before clearing their error flag. The PCM
        // cursor, decoder, cache and pause intent belong to this same track.
        self.stream = None;
        self.stream = Some(connect_output(
            &self.pcm,
            control,
            RECOVERY_ATTEMPTS,
            |pcm| device(pcm),
        )?);
        self.asleep = false;
        self.recovered_at = self.progress().0;
        Ok(())
    }

    /// Gives a preloaded track its output, once. One try is enough: after a
    /// failure the track starts the usual way, with all of its tries.
    fn open_output(&mut self, device: &Device, control: &Control) -> Result<(), PlaybackError> {
        if self.stream.is_none() {
            self.stream = Some(connect_output(&self.pcm, control, 1, |pcm| device(pcm))?);
        }
        Ok(())
    }

    /// Lets the device sleep under this track, or wakes it.
    fn set_asleep(&mut self, asleep: bool) {
        let Some(stream) = &self.stream else {
            return;
        };
        if self.asleep == asleep {
            return;
        }
        self.asleep = asleep;
        crate::diagnostics::event(
            "playback",
            if asleep {
                "output: asleep"
            } else {
                "output: awake"
            },
        );
        stream.set_active(!asleep);
    }

    fn seek_disk(
        &mut self,
        source: &Source,
        offset: f64,
        paused: bool,
        control: Arc<Control>,
    ) -> Result<bool, PlaybackError> {
        if self.cache.is_none()
            && let Some(store) = &self.store
        {
            return self.seek_stored(store.clone(), source, offset, paused, control);
        }
        let Some(cache) = &self.cache else {
            return Ok(false);
        };
        let frame = frame_at(offset);
        let bytes = cache.read(frame);
        if bytes.is_empty() && cache.complete().is_none_or(|end| frame < end) {
            return Ok(false);
        }
        // Keep PipeWire's stream, stop only the old source pump, refill from
        // disk off the audio callback and then continue from the local range.
        self.pcm.paused.store(true, Ordering::Relaxed);
        self.pump = None;
        let was_started = self.pcm.started.load(Ordering::Relaxed);
        prefill(&self.pcm, &bytes, was_started);
        self.offset = frame_time(frame);
        self.pump = Some(Pump::new(
            source.clone(),
            self.cache.clone(),
            frame + (bytes.len() / FRAME_BYTES) as u64,
            self.pcm.clone(),
            control,
            self.prefetch.clone(),
        )?);
        self.pcm.paused.store(paused, Ordering::Relaxed);
        Ok(true)
    }
    /// A seek into a stored part of the original file: the output stays, a
    /// new decoder starts there from disk. Elsewhere the track restarts as
    /// for any stream (false).
    fn seek_stored(
        &mut self,
        store: MediaStore,
        source: &Source,
        offset: f64,
        paused: bool,
        control: Arc<Control>,
    ) -> Result<bool, PlaybackError> {
        let Some(byte) = stored_byte(&store, offset, self.duration) else {
            return Ok(false);
        };
        if !store.has_byte(byte) {
            return Ok(false);
        }
        self.pcm.paused.store(true, Ordering::Relaxed);
        self.pump = None;
        let was_started = self.pcm.started.load(Ordering::Relaxed);
        prefill(&self.pcm, &[], was_started);
        let frame = frame_at(offset);
        self.offset = frame_time(frame);
        self.pump = Some(Pump::new(
            source.clone(),
            None,
            frame,
            self.pcm.clone(),
            control,
            None,
        )?);
        self.pcm.paused.store(paused, Ordering::Relaxed);
        Ok(true)
    }
    fn progress(&self) -> (f64, f64, bool) {
        let (position, mut end, ready) = self.pcm.buffered_range(self.offset, self.duration);
        if let Some(store) = &self.store
            && let Some(total) = store.total()
            && let Some(byte) = stored_byte(store, position, self.duration)
        {
            // Bytes stand for time in proportion: close enough for the bar.
            let stored = store.contiguous_end(byte) as f64 / total as f64;
            end = end.max(stored * f64::from(self.duration));
        }
        if let Some(cache) = &self.cache
            && let Ok(cached) = cache.cache.contiguous_end(&cache.key, frame_at(position))
        {
            let disk_end = frame_time(cached);
            end = end.max(if self.duration > 0 {
                disk_end.min(f64::from(self.duration))
            } else {
                disk_end
            });
        }
        (position, end, ready)
    }
}
/// Where `offset` falls in the stored file, in proportion to the duration.
fn stored_byte(store: &MediaStore, offset: f64, duration: u32) -> Option<u64> {
    let total = store.total()?;
    if duration == 0 {
        return None;
    }
    let share = (offset / f64::from(duration)).clamp(0.0, 1.0);
    Some(((total as f64 * share) as u64).min(total.saturating_sub(1)))
}
impl Running {
    /// Still playing out loud: worth fading rather than cutting.
    fn audible(&self) -> bool {
        let pcm = &self.pcm;
        let read = pcm.cursor.load(Ordering::Acquire) & PCM_FRAME_MASK;
        pcm.started.load(Ordering::Acquire)
            && !pcm.is_paused()
            && !pcm.canceled.load(Ordering::Acquire)
            && !pcm.device_failed.load(Ordering::Acquire)
            && !(pcm.decoded_out() && read >= pcm.end_frame.load(Ordering::Acquire))
    }

    /// Every sample was handed to the device.
    fn played_out(&self) -> bool {
        let pcm = &self.pcm;
        pcm.eof.load(Ordering::Acquire)
            && pcm.cursor.load(Ordering::Acquire) & PCM_FRAME_MASK
                >= pcm.end_frame.load(Ordering::Acquire)
    }

    /// Plays its last `OUTPUT_AHEAD`, as counted to the end of its audio.
    fn ending(&self) -> bool {
        let pcm = &self.pcm;
        let read = pcm.cursor.load(Ordering::Acquire) & PCM_FRAME_MASK;
        let left = pcm.end_frame.load(Ordering::Acquire).saturating_sub(read);
        pcm.eof.load(Ordering::Acquire)
            && !pcm.is_paused()
            && !self.failed()
            && (1..=frame_at(OUTPUT_AHEAD.as_secs_f64())).contains(&left)
    }

    /// Lost its decoder or its device.
    fn failed(&self) -> bool {
        self.pcm.read_failed.load(Ordering::Acquire)
            || self.pcm.device_failed.load(Ordering::Acquire)
    }
}

/// The next track, prepared ahead of its start: paused, without an output
/// until the playing track is about to end.
struct Preloaded {
    key: Option<CacheKey>,
    /// Whether it was given a normalization level.
    normalized: bool,
    running: Running,
}
impl Preloaded {
    /// Whether playing `key` from `offset` can take this track as it is.
    fn serves(&self, key: Option<CacheKey>, offset: f64, normalize: bool) -> bool {
        offset == 0.0
            && key.is_some()
            && self.key == key
            && self.normalized == normalize
            && !self.running.failed()
    }
}

/// Whether the device may sleep: nothing has played since `quiet_since` for
/// `after`. Any sound starts the count anew.
fn rests(
    quiet_since: &mut Option<Instant>,
    quiet: bool,
    now: Instant,
    after: Option<Duration>,
) -> bool {
    if !quiet {
        *quiet_since = None;
        return false;
    }
    let since = *quiet_since.get_or_insert(now);
    after.is_some_and(|after| now.saturating_duration_since(since) >= after)
}

/// One controller tick of a crossfade's outgoing track: once the new track is
/// `heard`, its fade starts where it is, over `frames` or what is left of it.
/// The stream's frames count from `offset`, where it started in the track.
/// True when it is silent and can be dropped.
fn crossfade_step(pcm: &Pcm, offset: f64, duration: u32, frames: u64, heard: bool) -> bool {
    let read = pcm.cursor.load(Ordering::Acquire) & PCM_FRAME_MASK;
    let mut from = pcm.fade_out_from.load(Ordering::Acquire);
    if from == NO_FADE && heard {
        let left = frame_at((f64::from(duration) - offset).max(0.0)).saturating_sub(read);
        let len = frames.min(left).max(1);
        pcm.fade_out_len.store(len, Ordering::Relaxed);
        pcm.fade_out_from.store(read, Ordering::Release);
        crate::diagnostics::event(
            "playback",
            &format!(
                "crossfade: fading out at {:.1}s of {duration}s over {:.1}s",
                offset + frame_time(read),
                frame_time(len)
            ),
        );
        from = read;
    }
    let faded =
        from != NO_FADE && read >= from.saturating_add(pcm.fade_out_len.load(Ordering::Relaxed));
    let ended = pcm.decoded_out() && read >= pcm.end_frame.load(Ordering::Acquire);
    faded || ended || pcm.device_failed.load(Ordering::Acquire)
}

impl Drop for Running {
    fn drop(&mut self) {
        self.pcm.canceled.store(true, Ordering::Release);
        self.pcm.wake_producer();
        self.pump = None;
    }
}

/// Opens an output that plays a track's buffer: the system's, except in tests.
type Device = Arc<dyn Fn(&Arc<Pcm>) -> Result<OutputStream, ()> + Send + Sync>;

fn open_device(pcm: &Arc<Pcm>) -> Result<OutputStream, ()> {
    let render_pcm = pcm.clone();
    let errors = pcm.clone();
    let mut equalizer = crate::audio::equalizer::Processor::new();
    audio_output::open(
        move |data| render_equalized(data, &render_pcm, &mut equalizer),
        move || {
            errors.device_failed.store(true, Ordering::Relaxed);
        },
    )
}

const OUTPUT_LOG: &str = if cfg!(windows) { "wasapi" } else { "output" };
/// Tries, 200 ms apart, to open a lost output again. Without a device
/// PipeWire refuses at once, and takes a second or two to restart.
const RECOVERY_ATTEMPTS: u8 = if cfg!(windows) { 3 } else { 12 };

fn open_output(
    pcm: &Arc<Pcm>,
    device: &Device,
    control: &Control,
) -> Result<OutputStream, PlaybackError> {
    let attempts = if cfg!(windows) { 3 } else { 1 };
    connect_output(pcm, control, attempts, |pcm| device(pcm))
}

fn connect_output<T>(
    pcm: &Arc<Pcm>,
    control: &Control,
    attempts: u8,
    mut connect: impl FnMut(&Arc<Pcm>) -> Result<T, ()>,
) -> Result<T, PlaybackError> {
    let revision = control.revision.load(Ordering::SeqCst);
    for attempt in 1..=attempts {
        if control.revision.load(Ordering::SeqCst) != revision {
            return Err(PlaybackError::Worker);
        }
        pcm.device_failed.store(false, Ordering::Relaxed);
        if let Ok(stream) = connect(pcm) {
            if control.revision.load(Ordering::SeqCst) != revision {
                return Err(PlaybackError::Worker);
            }
            return Ok(stream);
        }
        if attempt < attempts {
            crate::diagnostics::event(
                OUTPUT_LOG,
                &format!("output_open_retry attempt={}", attempt + 1),
            );
            thread::sleep(Duration::from_millis(200));
        }
    }
    Err(PlaybackError::Device)
}

/// What every opened output plays through: the volume and the equalizer.
#[derive(Clone)]
struct Output {
    volume: Arc<AtomicU32>,
    equalizer: Arc<crate::audio::equalizer::Shared>,
    /// Volume normalization; turning it off takes effect at once, on for
    /// the next track.
    normalize: Arc<AtomicBool>,
    /// Measured loudness levels; none without an audio cache.
    levels: Option<Arc<crate::audio::loudness::Levels>>,
    device: Device,
    /// How long nothing plays before the device may sleep; `None`: never.
    sleep_after: Option<Duration>,
}

fn start(
    source: &Source,
    offset: f64,
    output: Output,
    fade_in: u64,
    // Only prepared: paused, with no output (`Running::open_output`).
    ahead: bool,
    control: Arc<Control>,
    cache: Option<&AudioCache>,
) -> Result<Running, PlaybackError> {
    // A plain file keeps its original bytes, not decoded PCM.
    let cache = if source.store.is_some() {
        None
    } else {
        binding(source, cache)
    };
    let pin = match &source.store {
        Some(store) => Some(store.pin()),
        None => cache.as_ref().map(|cache| cache.cache.pin(&cache.key)),
    };
    let frame = frame_at(offset);
    let bytes = cache
        .as_ref()
        .map_or_else(Vec::new, |cache| cache.read(frame));
    if bytes.is_empty()
        && source.url.is_none()
        && source.store.is_none()
        && source.file.is_none()
        && cache
            .as_ref()
            .and_then(CacheBinding::complete)
            .is_none_or(|end| frame < end)
    {
        return Err(PlaybackError::CacheMiss);
    }
    let normalize = output.normalize.load(Ordering::Relaxed);
    let loudness = match (&output.levels, source.key, &source.store, &source.file) {
        (Some(levels), _, _, Some(path)) if normalize => crate::audio::loudness::file_id(path)
            .and_then(|id| {
                crate::audio::loudness::Job::start_file(
                    levels.clone(),
                    id,
                    path.clone(),
                    source.gain.clone(),
                )
            }),
        (Some(levels), Some(key), Some(store), None) if normalize => {
            crate::audio::loudness::Job::start(
                levels.clone(),
                key,
                source.url.clone(),
                source.twin.clone(),
                store.clone(),
                source.gain.clone(),
            )
        }
        _ => None,
    };
    let pcm = Arc::new(Pcm {
        underruns: control.underruns.clone(),
        control_paused: control.paused.clone(),
        equalizer: output.equalizer,
        fade_in_len: AtomicU64::new(fade_in),
        track_gain: source.gain.clone(),
        normalize: output.normalize,
        ..Pcm::new(CHANNELS, SAMPLE_RATE, output.volume, ahead)
    });
    prefill(&pcm, &bytes, false);
    let stream = if ahead {
        None
    } else {
        Some(open_output(&pcm, &output.device, &control)?)
    };
    let prefetch = match &cache {
        Some(cache) => Prefetch::new(source, cache, frame, control.clone())?,
        None => None,
    };
    let pump = Pump::new(
        source.clone(),
        cache.clone(),
        frame + (bytes.len() / FRAME_BYTES) as u64,
        pcm.clone(),
        control,
        prefetch.clone(),
    )?;
    let download = match (&source.store, source.url.as_deref()) {
        (Some(store), Some(url)) if store.complete().is_none() => Download::start(url, store),
        _ => None,
    };
    Ok(Running {
        pump: Some(pump),
        stream,
        asleep: false,
        output_recoveries: 0,
        recovered_at: 0.0,
        pcm,
        offset: frame_time(frame),
        duration: source.duration,
        cache,
        prefetch,
        store: source.store.clone(),
        _download: download,
        _loudness: loudness,
        _pin: pin,
    })
}
fn publish(
    state: &Mutex<Snapshot>,
    control: &Control,
    epoch: Epoch,
    playback: PlaybackState,
    range: (f64, f64),
) {
    let over = matches!(playback, PlaybackState::Ended | PlaybackState::Failed(_));
    let changed = {
        let Ok(mut s) = state.lock() else {
            return;
        };
        if !control.current(epoch) {
            return;
        }
        let changed = s.state != playback;
        s.state = playback;
        s.position = range.0;
        s.buffered_until = range.1.max(range.0);
        changed
    };
    // With the state unlocked: whoever is woken reads it.
    if over
        && changed
        && let Some(ended) = control.ended.get()
    {
        ended();
    }
}

fn completion_state(
    started: bool,
    paused: bool,
    offset: f64,
    position: f64,
    duration: u32,
    read_out: bool,
) -> PlaybackState {
    // A user can seek straight to decoded EOF while still paused, before any
    // sample has reached the device. That is a completed seek, not a decoder
    // failure. VK rounds the length it states, sometimes by seconds, so the
    // file may end a little before it: a start past that point is a completed
    // seek too. A genuinely empty decode before the end still fails.
    let at_end = duration > 0 && completed_duration_plausible(frame_at(offset), duration);
    if started || position > offset || at_end || (read_out && offset > 0.0) {
        if paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Ended
        }
    } else {
        PlaybackState::Failed(PlaybackError::Decoder)
    }
}

fn controller(
    commands: Receiver<Command>,
    state: Arc<Mutex<Snapshot>>,
    output: Output,
    control: Arc<Control>,
    cache: Option<AudioCache>,
) {
    let mut source: Option<Source> = None;
    let mut running: Option<Running> = None;
    let mut active = Epoch::default();
    // The track fading out under a crossfade, and the fade's length.
    let mut fading: Option<(Running, u64)> = None;
    // The next track, prepared ahead of its start.
    let mut ready: Option<Preloaded> = None;
    // An ended track, and until when its output stays open.
    let mut leaving: Option<(Running, Instant)> = None;
    // Since when nothing plays.
    let mut quiet_since: Option<Instant> = None;
    // Where the track stood at the last look, if it was paused or over.
    let mut still = None;
    // How long to sleep unless a command comes; `None`: until one does.
    let mut wait = Some(TICK);
    loop {
        let command = match wait {
            Some(wait) => commands.recv_timeout(wait),
            None => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        #[cfg(any(test, feature = "testing"))]
        control.looks.fetch_add(1, Ordering::Relaxed);
        // The next look is soon, unless this one finds nothing under way.
        wait = Some(TICK);
        match command {
            Ok(Command::Play {
                epoch,
                source: selected,
                offset,
                crossfade,
            }) => {
                if !control.current_source(epoch) {
                    continue;
                }
                // The preloaded next track, when this is it, starts at once.
                // Without an output yet, it gets one before anything changes:
                // the playing track plays on meanwhile. If it gets none, the
                // usual start below tries anew and tells why.
                let normalize = output.normalize.load(Ordering::Relaxed);
                let preloaded = ready.take().and_then(|mut next| {
                    let fits =
                        control.current(epoch) && next.serves(selected.key, offset, normalize);
                    let opened = fits && next.running.open_output(&output.device, &control).is_ok();
                    opened.then_some(next)
                });
                let duration = selected.duration;
                source = Some(prepare_gain(
                    attach_store(selected, cache.as_ref()),
                    &output,
                ));
                // A crossfade keeps the audible track playing on its own
                // output until the new one is heard; anything else stops it,
                // but an ended track is not cut short in the device.
                let frames = (f64::from(crossfade) * f64::from(SAMPLE_RATE)) as u64;
                fading = None;
                if let Some(old) = running.take() {
                    if frames > 0 && old.audible() {
                        fading = Some((old, frames));
                    } else if old.played_out() {
                        leaving = Some((old, Instant::now() + TAIL));
                    }
                }
                let fade_in = if fading.is_some() { frames } else { 0 };
                quiet_since = None;
                active = epoch;
                let paused = control.paused.load(Ordering::Acquire);
                if !control.current(epoch) {
                    continue;
                }
                let offset = seek_position(offset, duration);
                publish(
                    &state,
                    &control,
                    active,
                    if paused {
                        PlaybackState::Paused
                    } else {
                        PlaybackState::Loading
                    },
                    (offset, offset),
                );
                if let Some(Preloaded {
                    running: mut new, ..
                }) = preloaded
                {
                    crate::diagnostics::event("playback", "preloaded track starts");
                    new.set_asleep(false);
                    // Its level was measured while it waited; seeks keep it.
                    if let Some(source) = &mut source {
                        source.gain = new.pcm.track_gain.clone();
                    }
                    new.pcm.fade_in_len.store(fade_in, Ordering::Release);
                    new.pcm.paused.store(false, Ordering::Release);
                    running = Some(new);
                    continue;
                }
                match start(
                    source.as_ref().unwrap(),
                    offset,
                    output.clone(),
                    fade_in,
                    false,
                    control.clone(),
                    cache.as_ref(),
                ) {
                    Ok(new) => running = Some(new),
                    Err(e) => publish(
                        &state,
                        &control,
                        active,
                        PlaybackState::Failed(e),
                        (offset, offset),
                    ),
                }
            }
            Ok(Command::Preload(next)) => {
                let normalized = output.normalize.load(Ordering::Relaxed);
                let next =
                    next.map(|next| prepare_gain(attach_store(next, cache.as_ref()), &output));
                ready = next.and_then(|next| {
                    match start(
                        &next,
                        0.0,
                        output.clone(),
                        0,
                        true,
                        control.clone(),
                        cache.as_ref(),
                    ) {
                        Ok(new) => {
                            crate::diagnostics::event("playback", "next track preloaded");
                            Some(Preloaded {
                                key: next.key,
                                normalized,
                                running: new,
                            })
                        }
                        Err(_) => {
                            crate::diagnostics::event("playback", "preload failed");
                            None
                        }
                    }
                });
            }
            Ok(Command::Pause | Command::Resume) => {
                quiet_since = None;
                if control.paused.load(Ordering::Acquire) {
                    // A pause ends a crossfade outright: the old track is gone
                    // and the new one resumes at full level.
                    fading = None;
                    if let Some(r) = &running {
                        r.pcm.end_fade_in();
                    }
                }
            }
            Ok(Command::Seek { epoch, offset }) => {
                if !control.current(epoch) {
                    continue;
                }
                quiet_since = None;
                // A seek ends a crossfade outright, both its sides.
                fading = None;
                if let Some(r) = &mut running {
                    r.pcm.end_fade_in();
                    if !control.paused.load(Ordering::Acquire) {
                        // The device wakes while the place is being found.
                        r.set_asleep(false);
                    }
                }
                active = epoch;
                let Some(source) = &source else {
                    publish(&state, &control, active, PlaybackState::Stopped, (0.0, 0.0));
                    continue;
                };
                let offset = seek_position(offset, source.duration);
                let paused = control.paused.load(Ordering::Acquire);
                let cached = running
                    .as_ref()
                    .is_some_and(|r| r.pcm.seek_cached(offset, r.offset, r.duration));
                let disk_cached = if !cached {
                    if let Some(playing) = &mut running {
                        match playing.seek_disk(source, offset, false, control.clone()) {
                            Ok(cached) => cached,
                            Err(error) => {
                                running = None;
                                publish(
                                    &state,
                                    &control,
                                    active,
                                    PlaybackState::Failed(error),
                                    (offset, offset),
                                );
                                continue;
                            }
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                if !cached && !disk_cached {
                    running = None;
                    publish(
                        &state,
                        &control,
                        active,
                        if paused {
                            PlaybackState::Paused
                        } else {
                            PlaybackState::Loading
                        },
                        (offset, offset),
                    );
                    match start(
                        source,
                        offset,
                        output.clone(),
                        0,
                        false,
                        control.clone(),
                        cache.as_ref(),
                    ) {
                        Ok(new) => running = Some(new),
                        Err(e) => publish(
                            &state,
                            &control,
                            active,
                            PlaybackState::Failed(e),
                            (offset, offset),
                        ),
                    }
                }
            }
            Ok(Command::Stop(epoch)) => {
                if !control.current_source(epoch) {
                    continue;
                }
                active = epoch;
                if let Some(old) = running.take()
                    && old.played_out()
                {
                    leaving = Some((old, Instant::now() + TAIL));
                }
                fading = None;
                ready = None;
                source = None;
                publish(&state, &control, active, PlaybackState::Stopped, (0.0, 0.0));
            }
            Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => (),
        }
        if let Some((old, frames)) = &fading {
            let heard = running
                .as_ref()
                .is_some_and(|new| new.pcm.started.load(Ordering::Acquire));
            if crossfade_step(&old.pcm, old.offset, old.duration, *frames, heard) {
                fading = None;
            }
        }
        if leaving
            .as_ref()
            .is_some_and(|(_, until)| Instant::now() >= *until)
        {
            leaving = None;
        }
        // Paused, over or without a track for long, no output needs the
        // device; anything about to play has it woken first.
        let quiet = fading.is_none()
            && running
                .as_ref()
                .is_none_or(|r| r.pcm.is_paused() || r.played_out());
        let asleep = rests(&mut quiet_since, quiet, Instant::now(), output.sleep_after);
        for track in running
            .iter_mut()
            .chain(ready.iter_mut().map(|next| &mut next.running))
        {
            track.set_asleep(asleep);
        }
        let resting = fading.is_none() && leaving.is_none();
        let Some(r) = &mut running else {
            if resting {
                // Only a command starts anything now.
                wait = ready.is_some().then_some(SETTLED_TICK);
            }
            continue;
        };
        if r.ending()
            && let Some(next) = &mut ready
            && !next.running.failed()
            && let Err(error) = next.running.open_output(&output.device, &control)
            // A command came meanwhile: the track may still have its turn.
            && error != PlaybackError::Worker
        {
            crate::diagnostics::event("playback", "preload dropped: no output");
            ready = None;
        }
        let (position, buffered_until, buffered) = r.progress();
        if r.output_recoveries > 0 && position > r.recovered_at + 1.0 {
            // It plays: the next loss is another one.
            r.output_recoveries = 0;
        }
        let failure = if r.pcm.device_failed.load(Ordering::Relaxed) {
            if control.current(active) && r.recover_output(&output.device, &control).is_ok() {
                continue;
            }
            Some(PlaybackError::Device)
        } else if r.pcm.read_failed.load(Ordering::Relaxed) && !buffered {
            // What was decoded before is heard first.
            Some(
                r.pump
                    .as_ref()
                    .and_then(Pump::failure)
                    .unwrap_or(PlaybackError::Decoder),
            )
        } else {
            None
        };
        if let Some(e) = failure {
            running = None;
            publish(
                &state,
                &control,
                active,
                PlaybackState::Failed(e),
                (position, position),
            );
            continue;
        }
        let eof = r.pcm.eof.load(Ordering::Acquire);
        let finished = eof && !buffered;
        // Paused with enough to start from, or over, and not a frame further
        // than at the last look: the callback is done with it too.
        let place = (finished || (r.pcm.is_paused() && (eof || buffered_until - position >= 0.5)))
            .then(|| r.pcm.cursor.load(Ordering::Acquire));
        if resting && place.is_some() && place == still {
            wait = Some(SETTLED_TICK);
        }
        still = place;
        let started = r.pcm.started.load(Ordering::Relaxed);
        if finished {
            // Keep EOF history and stream so backward seek can reuse decoded PCM.
            let completed = completion_state(
                started,
                r.pcm.is_paused(),
                r.offset,
                position,
                r.duration,
                r.pcm.read_out.load(Ordering::Acquire),
            );
            if matches!(completed, PlaybackState::Failed(_))
                && control.current(active)
                && !state
                    .lock()
                    .is_ok_and(|s| matches!(s.state, PlaybackState::Failed(_)))
            {
                // The stream ended without a single sample after the start
                // point: nothing to play there, which counts as a decode failure.
                crate::diagnostics::event(
                    "decoder",
                    &format!(
                        "empty_output start_s={:.2} position_s={position:.2} track_s={}",
                        r.offset, r.duration
                    ),
                );
            }
            publish(&state, &control, active, completed, (position, position));
        } else {
            let paused = r.pcm.is_paused();
            if paused {
                fading = None;
                r.pcm.end_fade_in();
            }
            let s = if paused {
                PlaybackState::Paused
            } else if started && buffered && r.pcm.is_primed() {
                PlaybackState::Playing
            } else {
                PlaybackState::Loading
            };
            if resting
                && !eof
                && s == PlaybackState::Playing
                && f64::from(r.duration) - position > UNWATCHED_END
                && control.unwatched.load(Ordering::Relaxed)
            {
                wait = Some(UNWATCHED_TICK);
            }
            publish(&state, &control, active, s, (position, buffered_until));
        }
    }
    drop(running);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn seed_pcm(pcm: &Pcm, start: u64, samples: impl IntoIterator<Item = f32>) {
        let bytes: Vec<_> = samples.into_iter().flat_map(f32::to_le_bytes).collect();
        let mut window = pcm.window.lock().unwrap();
        window.start_frame = start;
        window.end_frame = start;
        pcm.start_frame.store(start, Ordering::Release);
        pcm.end_frame.store(start, Ordering::Release);
        let epoch = pcm.cursor.load(Ordering::Acquire) & !PCM_FRAME_MASK;
        pcm.cursor.store(epoch | start, Ordering::Release);
        window.append(pcm, &bytes);
        pcm.primed.store(epoch | 1, Ordering::Release);
    }
    #[test]
    fn a_new_decoder_shows_the_last_sound_until_it_has_measured_its_own() {
        use crate::audio::quality::Format;
        let key = CacheKey {
            account_id: 1,
            owner_id: 987_001,
            track_id: 1,
            duration: 200,
            format: Format::Mp3,
        };
        let mp3 = Sound {
            codec: "MP3",
            kbps: Some(320),
            rate: 44_100,
            bits: None,
            channels: 2,
        };
        let aac = |kbps| Sound {
            codec: "AAC",
            kbps,
            ..mp3
        };
        assert_eq!(sound(key), None);
        heard_for_test(key, mp3);
        assert_eq!(sound(key.in_format(Format::Aac)), Some(mp3));
        // A seek: its decoder has found nothing, then all but the bitrate.
        watch_sound(key, Heard::default());
        assert_eq!(sound(key), Some(mp3));
        heard_for_test(key, Sound { kbps: None, ..mp3 });
        assert_eq!(sound(key), Some(mp3));
        // Another quality takes its place once it is measured.
        heard_for_test(key.in_format(Format::Aac), aac(None));
        assert_eq!(sound(key), Some(mp3));
        heard_for_test(key.in_format(Format::Aac), aac(Some(251)));
        assert_eq!(sound(key), Some(aac(Some(251))));
        // Another track is none of it.
        assert_eq!(sound(CacheKey { track_id: 2, ..key }), None);
    }

    #[test]
    fn normalization_eases_to_the_measured_level_and_holds_it_after_two_seconds() {
        let gain = Arc::new(crate::audio::loudness::TrackGain::new(-6.0));
        let p = Pcm {
            track_gain: gain.clone(),
            normalize: Arc::new(AtomicBool::new(true)),
            ..Pcm::new(1, 100, Arc::new(AtomicU32::new(1.0_f32.to_bits())), false)
        };
        seed_pcm(&p, 0, std::iter::repeat_n(0.5, 400));
        let careful = 0.5 * crate::audio::loudness::db_to_gain(-6.0);
        let mut output = vec![0.0; 50];
        render(&mut output, &p);
        assert!(output.iter().all(|sample| (sample - careful).abs() < 1e-4));
        // A measurement in the first seconds: eased in, not a jump.
        assert!(gain.refine(0.0));
        let mut output = vec![0.0; 100];
        render(&mut output, &p);
        // At 100 frames a second a frame is 10 ms: a tenth of the way.
        assert!(output[0] < careful + 0.03, "The level jumped");
        assert!(output.windows(2).all(|pair| pair[1] >= pair[0]));
        assert!(output[99] > 0.499, "The level never got there");
        // Past two seconds of playback the level holds.
        let mut output = vec![0.0; 100];
        render(&mut output, &p);
        assert!(gain.frozen() && !gain.refine(-6.0));
        // Turned off, the track plays as it is at once.
        p.normalize.store(false, Ordering::Relaxed);
        let mut output = vec![0.0; 50];
        render(&mut output, &p);
        assert!(output.iter().all(|sample| *sample == 0.5));
    }

    #[test]
    fn ending_a_fade_in_plays_at_full_level_at_once_even_after_a_refill() {
        let p = Pcm {
            fade_in_len: AtomicU64::new(1_000),
            ..Pcm::new(1, 100, Arc::new(AtomicU32::new(1.0_f32.to_bits())), false)
        };
        seed_pcm(&p, 0, std::iter::repeat_n(1.0, 400));
        let mut output = vec![0.0; 100];
        render(&mut output, &p);
        assert!(output[50] < 0.2, "still fading in");
        // A seek refills from frame 0; ended, the fade never starts again.
        p.end_fade_in();
        seed_pcm(&p, 0, std::iter::repeat_n(1.0, 400));
        let mut output = vec![0.0; 100];
        render(&mut output, &p);
        assert!(output.iter().all(|sample| *sample == 1.0));
    }

    #[test]
    fn a_stream_started_mid_track_without_a_crossfade_plays_at_full_level() {
        // After a seek a stream starts at its own frame 0 with no fade in.
        let p = Pcm::new(2, 10, Arc::new(AtomicU32::new(0.5_f32.to_bits())), false);
        seed_pcm(&p, 0, [0.5, -0.5, 0.25, -0.25]);
        p.eof.store(true, Ordering::Release);
        let mut output = [0.0; 4];
        render(&mut output, &p);
        // Volume 0.5 is a gain of 0.125 on the cubic curve.
        assert_eq!(output, [0.0625, -0.0625, 0.03125, -0.03125]);
    }

    #[test]
    fn a_crossfade_raises_the_new_track_and_lowers_the_old_with_equal_power() {
        // 100 frames a second keeps the arithmetic readable.
        let volume = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let new = Pcm {
            fade_in_len: AtomicU64::new(100),
            ..Pcm::new(1, 100, volume.clone(), false)
        };
        seed_pcm(&new, 0, std::iter::repeat_n(1.0, 300));
        let mut output = vec![0.0; 200];
        render(&mut output, &new);
        assert!(output[0] < 0.02, "starts silent: {}", output[0]);
        // A gentle start: about 1 % of the level a twentieth of the way in.
        assert!(output[5] < 0.02, "{}", output[5]);
        assert!((output[50] - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.02);
        assert!(
            output[100..]
                .iter()
                .all(|sample| (*sample - 1.0).abs() < 1e-6)
        );
        // The old track: nothing changes until the new one is heard.
        let old = Pcm::new(1, 100, volume, false);
        seed_pcm(&old, 0, std::iter::repeat_n(1.0, 1_000));
        old.eof.store(true, Ordering::Release);
        old.started.store(true, Ordering::Release);
        assert!(!crossfade_step(&old, 0.0, 10, 300, false));
        assert_eq!(old.fade_out_from.load(Ordering::Acquire), NO_FADE);
        let mut output = vec![0.0; 100];
        render(&mut output, &old);
        assert!(output.iter().all(|sample| *sample == 1.0));
        // Heard: it fades from where it is, over the fade or what is left.
        assert!(!crossfade_step(&old, 0.0, 10, 300, true));
        assert_eq!(old.fade_out_from.load(Ordering::Acquire), 100);
        assert_eq!(old.fade_out_len.load(Ordering::Acquire), 300);
        let mut output = vec![0.0; 300];
        render(&mut output, &old);
        assert!((output[150] - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.02);
        assert!(output.windows(2).all(|pair| pair[1] <= pair[0] + 1e-6));
        assert!(crossfade_step(&old, 0.0, 10, 300, true), "silent: dropped");
        // Less left than the fade: it reaches silence as the track ends.
        let short = Pcm::new(1, 100, Arc::new(AtomicU32::new(1.0_f32.to_bits())), false);
        // A stream started at 9 s of a 10 s track: its frames count from 9 s,
        // at the output rate.
        seed_pcm(&short, frame_at(1.0) - 100, std::iter::repeat_n(1.0, 100));
        assert!(!crossfade_step(&short, 9.0, 10, 300, true));
        assert_eq!(short.fade_out_len.load(Ordering::Acquire), 100);
    }

    fn retained_samples(pcm: &Pcm) -> Vec<f32> {
        let window = pcm.window.lock().unwrap();
        let frames = pcm.capacity / pcm.channels;
        (window.start_frame..window.end_frame)
            .flat_map(|frame| {
                let slot = frame as usize % frames * pcm.channels;
                (0..pcm.channels).map(move |channel| {
                    f32::from_bits(pcm.samples[slot + channel].load(Ordering::Relaxed))
                })
            })
            .collect()
    }
    fn read_frame(pcm: &Pcm) -> u64 {
        pcm.cursor.load(Ordering::Acquire) & PCM_FRAME_MASK
    }
    /// Plays at volume 0.5: a gain of 0.125.
    fn pcm(channels: u16) -> Pcm {
        Pcm::new(
            channels,
            48_000,
            Arc::new(AtomicU32::new(0.5_f32.to_bits())),
            false,
        )
    }
    fn numbered_pcm() -> Pcm {
        let p = Pcm::new(2, 10, Arc::new(AtomicU32::new(1.0_f32.to_bits())), false);
        seed_pcm(
            &p,
            0,
            (0..20).flat_map(|i| [i as f32 / 20.0, -(i as f32) / 20.0]),
        );
        p
    }

    #[test]
    fn output_retries_preserve_pcm_position_pause_volume_and_buffer() {
        let pcm = Arc::new(numbered_pcm());
        pcm.paused.store(true, Ordering::Relaxed);
        assert!(pcm.seek_cached(0.5, 0.0, 2));
        let cursor = pcm.cursor.load(Ordering::Acquire);
        let samples = retained_samples(&pcm);
        let control = Control::default();
        control.new_source();
        let mut calls = 0;
        let result = connect_output(&pcm, &control, 3, |pcm| {
            calls += 1;
            assert!(!pcm.device_failed.load(Ordering::Relaxed));
            if calls == 1 {
                pcm.device_failed.store(true, Ordering::Relaxed);
                Err(())
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Ok(()));
        assert_eq!(calls, 2);
        assert_eq!(pcm.cursor.load(Ordering::Acquire), cursor);
        assert!(pcm.paused.load(Ordering::Relaxed));
        assert_eq!(f32::from_bits(pcm.volume.load(Ordering::Relaxed)), 1.0);
        assert_eq!(retained_samples(&pcm), samples);
    }

    #[test]
    fn output_retries_are_bounded_and_cancel_stale_track_or_seek_requests() {
        let pcm = Arc::new(numbered_pcm());
        let control = Control::default();
        control.new_source();
        let mut calls = 0;
        let result: Result<(), _> = connect_output(&pcm, &control, 3, |_| {
            calls += 1;
            Err(())
        });
        assert_eq!(result, Err(PlaybackError::Device));
        assert_eq!(calls, 3);
        for succeeds in [false, true] {
            let mut calls = 0;
            let result = connect_output(&pcm, &control, 3, |_| {
                calls += 1;
                control.seek();
                succeeds.then_some(()).ok_or(())
            });
            assert_eq!(result, Err(PlaybackError::Worker));
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn callback_scales_frames_and_freezes_when_paused_or_empty() {
        let p = pcm(2);
        seed_pcm(&p, 0, [0.8, -0.4, 0.2]);
        let mut output = [9.0; 6];
        render(&mut output, &p);
        assert_eq!(output, [0.1, -0.05, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(read_frame(&p), 1);
        p.paused.store(true, Ordering::Relaxed);
        render(&mut output, &p);
        assert_eq!(output, [0.0; 6]);
        assert_eq!(read_frame(&p), 1);
        assert!((p.buffered_range(12.0, 60).0 - (12.0 + 1.0 / 48_000.0)).abs() < 1e-9);
    }
    #[test]
    fn callback_does_not_drop_ready_audio_when_producer_metadata_is_locked() {
        let p = pcm(2);
        seed_pcm(&p, 0, [0.8, -0.4, 0.2, -0.2]);
        let _guard = p.window.lock().unwrap();
        let mut output = [1.0; 4];
        render(&mut output, &p);
        assert_eq!(output, [0.1, -0.05, 0.025, -0.025]);
        assert_eq!(read_frame(&p), 2);
        assert_eq!(p.underruns.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn startup_and_rebuffer_wait_for_half_a_second_but_short_eof_plays_immediately() {
        let p = Pcm::new(2, 100, Arc::new(AtomicU32::new(1.0_f32.to_bits())), false);
        let bytes = |frames: usize| {
            vec![0.25_f32; frames * 2]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        assert!(push_pcm(&bytes(10), &p, &AtomicBool::new(false)));
        let mut output = [1.0; 20];
        render(&mut output, &p);
        assert_eq!(output, [0.0; 20]);
        assert_eq!(read_frame(&p), 0);
        assert_eq!(p.underruns.load(Ordering::Relaxed), 0);
        assert!(push_pcm(&bytes(40), &p, &AtomicBool::new(false)));
        for _ in 0..5 {
            render(&mut output, &p);
            assert_eq!(output, [0.25; 20]);
        }
        render(&mut output, &p);
        assert_eq!(output, [0.0; 20]);
        assert_eq!(p.underruns.load(Ordering::Relaxed), 1);
        assert!(push_pcm(&bytes(10), &p, &AtomicBool::new(false)));
        render(&mut output, &p);
        assert_eq!(output, [0.0; 20]);
        p.eof.store(true, Ordering::Release);
        render(&mut output, &p);
        assert_eq!(output, [0.25; 20]);
        assert_eq!(read_frame(&p), 60);
        assert_eq!(p.underruns.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn cached_same_position_seek_and_refill_reject_old_callback_cursor_commits() {
        let p = numbered_pcm();
        let old = p.cursor.load(Ordering::Acquire);
        assert!(p.seek_cached(10.0, 10.0, 60));
        let seek = p.cursor.load(Ordering::Acquire);
        assert_ne!(seek & !PCM_FRAME_MASK, old & !PCM_FRAME_MASK);
        assert_eq!(seek & PCM_FRAME_MASK, old & PCM_FRAME_MASK);
        assert!(
            p.cursor
                .compare_exchange(old, old + 2, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        );
        let bytes: Vec<_> = [0.3_f32; 8]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        prefill(&p, &bytes, true);
        p.mark_primed(old);
        assert!(
            p.is_primed(),
            "old callbacks must not erase the new seek's priming token"
        );
        assert!(
            p.cursor
                .compare_exchange(seek, seek + 2, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        );
        let mut output = [0.0; 4];
        render(&mut output, &p);
        assert_eq!(output, [0.3; 4]);
        assert_eq!(read_frame(&p), 2);
    }

    #[test]
    fn pipewire_quantum_stays_continuous_during_producer_and_controller_contention() {
        use std::sync::{Barrier, atomic::AtomicUsize};
        let p = Arc::new(Pcm::new(
            2,
            48_000,
            Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            false,
        ));
        let initial: Vec<_> = vec![0.25_f32; 48_000 * 2 * 8]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        prefill(&p, &initial, false);
        let barrier = Arc::new(Barrier::new(3));
        let done = Arc::new(AtomicBool::new(false));
        let holds = Arc::new(AtomicUsize::new(0));
        let writer_pcm = p.clone();
        let writer_barrier = barrier.clone();
        let writer = thread::spawn(move || {
            let bytes: Vec<_> = vec![0.25_f32; 48_000 * 2 * 8]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect();
            writer_barrier.wait();
            assert!(push_pcm(&bytes, &writer_pcm, &AtomicBool::new(false)));
        });
        let observer_pcm = p.clone();
        let observer_barrier = barrier.clone();
        let observer_done = done.clone();
        let observer_holds = holds.clone();
        let observer = thread::spawn(move || {
            observer_barrier.wait();
            while !observer_done.load(Ordering::Acquire) {
                let guard = observer_pcm.window.lock().unwrap();
                observer_holds.fetch_add(1, Ordering::Relaxed);
                thread::sleep(Duration::from_micros(100));
                drop(guard);
                let _ = observer_pcm.buffered_range(0.0, 30);
                thread::yield_now();
            }
        });
        barrier.wait();
        wait_until(|| holds.load(Ordering::Relaxed) > 0);
        let mut output = [0.0; 1024 * 2];
        for quantum in 0..300 {
            render(&mut output, &p);
            assert!(
                output.iter().all(|sample| *sample == 0.25),
                "artificial gap at quantum {quantum}"
            );
            if quantum % 7 == 0 {
                thread::yield_now();
            }
        }
        done.store(true, Ordering::Release);
        observer.join().unwrap();
        writer.join().unwrap();
        assert_eq!(read_frame(&p), 300 * 1024);
        assert_eq!(p.underruns.load(Ordering::Relaxed), 0);
        assert!(holds.load(Ordering::Relaxed) > 0);
        assert!(p.samples.len() * size_of::<AtomicU32>() <= MAX_PCM_BYTES);
    }

    #[test]
    fn atomic_history_wrap_keeps_exact_frame_order_across_a_cached_backward_seek() {
        let p = Arc::new(Pcm::new(
            2,
            100,
            Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            false,
        ));
        let value = |frame: u64| 0.125 + (frame % 8) as f32 / 16.0;
        let bytes = |start: u64, end: u64| {
            (start..end)
                .flat_map(|frame| [value(frame), -value(frame)])
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        prefill(&p, &bytes(0, 1000), false);
        let writer_pcm = p.clone();
        let writer = thread::spawn(move || {
            let bytes: Vec<_> = (1000_u64..10_000)
                .flat_map(|frame| {
                    let value = 0.125 + (frame % 8) as f32 / 16.0;
                    [value, -value]
                })
                .flat_map(f32::to_le_bytes)
                .collect();
            assert!(push_pcm(&bytes, &writer_pcm, &AtomicBool::new(false)));
            writer_pcm.eof.store(true, Ordering::Release);
        });
        let mut sought = false;
        loop {
            let read = read_frame(&p);
            if read == 10_000 {
                break;
            }
            let count = (10_000 - read).min(32) as usize;
            wait_until(|| p.end_frame.load(Ordering::Acquire).saturating_sub(read) >= count as u64);
            let mut output = vec![0.0; count * 2];
            render(&mut output, &p);
            // Played far faster than real time, the writer cannot sleep.
            p.space.notify_one();
            for (index, frame) in output.as_chunks::<2>().0.iter().enumerate() {
                assert_eq!(
                    *frame,
                    [value(read + index as u64), -value(read + index as u64)]
                );
            }
            if !sought && read_frame(&p) >= 5_000 {
                let target = read_frame(&p) - 100;
                assert!(p.seek_cached(target as f64 / 100.0, 0.0, 100));
                sought = true;
            }
        }
        writer.join().unwrap();
        assert!(sought);
        assert_eq!(p.underruns.load(Ordering::Relaxed), 0);
        assert!(p.start_frame.load(Ordering::Acquire) > p.capacity as u64 / p.channels as u64);
    }

    #[test]
    fn cached_forward_and_backward_seeks_reuse_exact_pcm_samples() {
        let p = numbered_pcm();
        let mut output = [0.0; 4];
        render(&mut output, &p);
        assert_eq!(output, [0.0, 0.0, 0.05, -0.05]);
        assert!(p.seek_cached(11.0, 10.0, 60));
        render(&mut output, &p);
        assert_eq!(output, [0.5, -0.5, 0.55, -0.55]);
        assert_eq!(p.buffered_range(10.0, 60), (11.2, 12.0, true));
        assert!(p.seek_cached(10.1, 10.0, 60));
        render(&mut output, &p);
        assert_eq!(output, [0.05, -0.05, 0.1, -0.1]);
        assert_eq!(retained_samples(&p).len(), 40);
        assert!(p.started.load(Ordering::Relaxed));
    }
    #[test]
    fn cached_seek_preserves_pause_and_finite_eof_boundary() {
        let p = numbered_pcm();
        p.paused.store(true, Ordering::Relaxed);
        p.eof.store(true, Ordering::Release);
        assert!(p.seek_cached(11.5, 10.0, 12));
        let mut output = [1.0; 4];
        render(&mut output, &p);
        assert_eq!(output, [0.0; 4]);
        assert_eq!(p.buffered_range(10.0, 12), (11.5, 12.0, true));
        assert!(p.eof.load(Ordering::Acquire));
        assert!(p.seek_cached(12.0, 10.0, 12));
        assert_eq!(p.buffered_range(10.0, 12), (12.0, 12.0, false));
        assert!(p.seek_cached(10.0, 10.0, 12));
        assert!(!p.seek_cached(9.9, 10.0, 12));
        assert!(!p.seek_cached(12.2, 10.0, 60));
        assert_eq!(
            completion_state(false, false, 10.0, 12.0, 12, false),
            PlaybackState::Ended
        );
        assert_eq!(
            completion_state(false, false, 10.0, 10.0, 60, false),
            PlaybackState::Failed(PlaybackError::Decoder)
        );
        // The file ends a little before the length VK rounded up...
        assert_eq!(
            completion_state(false, false, 59.64, 59.64, 60, false),
            PlaybackState::Ended
        );
        // ...or seconds before it, and was read to its last byte.
        assert_eq!(
            completion_state(false, false, 55.0, 55.0, 60, true),
            PlaybackState::Ended
        );
        // A file without any sound at all is still broken.
        assert_eq!(
            completion_state(false, false, 0.0, 0.0, 60, true),
            PlaybackState::Failed(PlaybackError::Decoder)
        );
        assert_eq!(
            completion_state(false, true, 10.0, 12.0, 12, false),
            PlaybackState::Paused
        );
    }
    #[test]
    fn eviction_preserves_cursor_and_future_after_backward_seek() {
        let p = Pcm {
            history_frames: 5,
            ahead_capacity: 30,
            capacity: 40,
            ..numbered_pcm()
        };
        {
            let mut window = p.window.lock().unwrap();
            p.cursor.store(18, Ordering::Release);
            assert_eq!(window.writable(&p), 26);
            assert_eq!(
                (window.start_frame, read_frame(&p), window.end_frame),
                (13, 18, 20)
            );
            p.cursor.store(13, Ordering::Release);
            assert_eq!(window.writable(&p), 16);
            assert_eq!(window.start_frame, 13);
        }
        assert!(!p.seek_cached(11.2, 10.0, 60));
        assert!(p.seek_cached(11.3, 10.0, 60));
    }
    #[test]
    fn buffered_endpoint_counts_complete_frames_and_retains_history() {
        let p = pcm(2);
        seed_pcm(&p, 48_000, std::iter::repeat_n(0.2, 9_601));
        assert_eq!(p.buffered_range(10.0, 60), (11.0, 11.1, true));
        let mut output = [0.0; 960];
        render(&mut output, &p);
        assert_eq!(p.buffered_range(10.0, 60), (11.01, 11.1, true));
        p.paused.store(true, Ordering::Relaxed);
        render(&mut output, &p);
        assert_eq!(p.buffered_range(10.0, 60), (11.01, 11.1, true));
        assert_eq!(p.buffered_range(10.0, 11), (11.0, 11.0, true));
        assert_eq!(retained_samples(&p).len(), 9_600);
    }
    #[test]
    fn capacity_targets_fifteen_seconds_each_way_with_absolute_limit() {
        let p = pcm(2);
        assert_eq!(p.ahead_capacity, 48_000 * 2 * 15);
        assert_eq!(p.history_frames, 48_000 * 15);
        assert_eq!(p.capacity, 48_000 * 2 * 30);
        let surround = Pcm::new(8, 192_000, p.volume.clone(), false);
        assert!(surround.capacity * size_of::<f32>() <= MAX_PCM_BYTES);
        assert_eq!(surround.capacity % 8, 0);
        assert_eq!(surround.buffered_range(45.0, 120), (45.0, 45.0, false));
    }
    #[test]
    fn seek_revision_suppresses_old_end_without_invalidating_source() {
        let c = Control::default();
        let source = c.new_source();
        let seek = c.seek();
        assert!(c.current_source(source));
        assert!(!c.current(source));
        assert!(c.current(seek));
        let state = Mutex::new(Snapshot {
            state: PlaybackState::Paused,
            position: 5.0,
            buffered_until: 20.0,
            ..Snapshot::default()
        });
        publish(&state, &c, source, PlaybackState::Ended, (10.0, 10.0));
        assert_eq!(state.lock().unwrap().state, PlaybackState::Paused);
        publish(&state, &c, seek, PlaybackState::Paused, (7.0, 20.0));
        assert_eq!(state.lock().unwrap().position, 7.0);
        c.new_source();
        assert!(!c.current_source(seek));
    }
    #[test]
    fn the_equalizer_shapes_what_the_output_plays_and_still_clamps() {
        let p = Pcm::new(2, 10, Arc::new(AtomicU32::new(1.0_f32.to_bits())), false);
        let equalizer = Arc::new(crate::audio::equalizer::Shared::default());
        let p = Pcm {
            equalizer: equalizer.clone(),
            ..p
        };
        let samples = [0.5_f32, -0.5, 0.25, -0.25];
        for (slot, value) in p.samples.iter().zip(samples) {
            slot.store(value.to_bits(), Ordering::Relaxed);
        }
        p.end_frame.store(2, Ordering::Release);
        p.eof.store(true, Ordering::Release);
        let mut processor = crate::audio::equalizer::Processor::new();
        let mut output = [0.0; 4];
        render_equalized(&mut output, &p, &mut processor);
        assert_eq!(output, samples, "off: untouched");
        // Turned on mid-track: a cut lowers the next quantum.
        p.cursor.store(0, Ordering::Release);
        equalizer.set(true, &[-12.0; 10]);
        let mut output = [0.0; 4];
        render_equalized(&mut output, &p, &mut processor);
        assert!(
            output
                .iter()
                .zip(samples)
                .all(|(out, raw)| out.abs() < raw.abs())
        );
        assert!(output.iter().all(|sample| sample.abs() <= 1.0));
    }

    fn queued_player(snapshot: Snapshot, duration: Option<u32>) -> (Player, Receiver<Command>) {
        let (commands, receiver) = mpsc::channel();
        let player = Player {
            commands,
            state: Arc::new(Mutex::new(snapshot)),
            volume: Arc::new(AtomicU32::new(DEFAULT_VOLUME.to_bits())),
            unmuted_volume: AtomicU32::new(DEFAULT_VOLUME.to_bits()),
            equalizer: Arc::default(),
            normalize: Arc::default(),
            control: Arc::new(Control::default()),
            source_duration: duration,
            worker: None,
        };
        (player, receiver)
    }
    #[test]
    fn the_volume_slider_follows_loudness_not_amplitude() {
        let db = |volume: f32| 20.0 * volume_gain(volume).log10();
        assert_eq!(volume_gain(1.0), 1.0);
        assert_eq!(volume_gain(0.0), 0.0);
        assert!((db(0.5) + 18.06).abs() < 0.01);
        // Equal steps of the slider are comparable steps of loudness.
        assert!(db(0.75) - db(0.5) > 10.0);
        assert!(db(1.0) - db(0.75) > 7.0);
    }

    #[test]
    fn mute_restores_the_last_nonzero_volume_without_changing_transport() {
        let (player, commands) = queued_player(
            Snapshot {
                state: PlaybackState::Paused,
                position: 27.0,
                ..Snapshot::default()
            },
            Some(200),
        );
        for volume in [0.001, 0.35, 1.0] {
            player.set_volume(volume);
            player.toggle_mute();
            assert_eq!(player.snapshot().volume, 0.0);
            player.toggle_mute();
            let snapshot = player.snapshot();
            assert_eq!(snapshot.volume, volume);
            assert_eq!(snapshot.state, PlaybackState::Paused);
            assert_eq!(snapshot.position, 27.0);
        }
        player.toggle_mute();
        player.set_volume(0.42); // A slider, shortcut or system media command.
        player.set_volume(0.0);
        player.toggle_mute();
        assert_eq!(player.snapshot().volume, 0.42);
        assert!(commands.try_recv().is_err());

        let (silent, _commands) = queued_player(Snapshot::default(), None);
        silent.set_volume(0.0);
        silent.toggle_mute();
        assert_eq!(silent.snapshot().volume, DEFAULT_VOLUME);
    }

    #[test]
    fn seek_publishes_the_requested_position_and_keeps_ready_buffer_metadata() {
        let (mut p, _receiver) = queued_player(
            Snapshot {
                state: PlaybackState::Paused,
                position: 5.0,
                buffered_until: 20.0,
                volume: DEFAULT_VOLUME,
            },
            Some(60),
        );
        p.seek(12.0);
        let s = p.snapshot();
        assert_eq!(s.state, PlaybackState::Paused);
        assert_eq!((s.position, s.buffered_until), (12.0, 20.0));
        p.stop();
        let s = p.snapshot();
        assert_eq!(s.state, PlaybackState::Stopped);
        assert_eq!((s.position, s.buffered_until), (0.0, 0.0));
    }
    #[test]
    fn queued_uncached_seeks_never_roll_the_requested_position_back_to_an_old_snapshot() {
        let (mut player, receiver) = queued_player(
            Snapshot {
                state: PlaybackState::Playing,
                position: 5.0,
                buffered_until: 20.0,
                ..Snapshot::default()
            },
            Some(60),
        );
        let old_epoch = Epoch::default();
        player.seek(45.0);
        let Command::Seek {
            epoch: forward_epoch,
            offset,
        } = receiver.try_recv().unwrap()
        else {
            panic!("Expected queued seek")
        };
        assert_eq!(offset, 45.0);
        assert_eq!(
            (player.snapshot().position, player.snapshot().buffered_until),
            (45.0, 45.0)
        );
        publish(
            &player.state,
            &player.control,
            old_epoch,
            PlaybackState::Playing,
            (5.1, 20.0),
        );
        assert_eq!(player.snapshot().position, 45.0);

        player.seek(3.0);
        let Command::Seek {
            epoch: backward_epoch,
            offset,
        } = receiver.try_recv().unwrap()
        else {
            panic!("Expected queued seek")
        };
        assert_eq!(offset, 3.0);
        publish(
            &player.state,
            &player.control,
            forward_epoch,
            PlaybackState::Loading,
            (45.0, 45.0),
        );
        assert_eq!(player.snapshot().position, 3.0);
        // The controller can acknowledge the latest target normally. It never
        // needs a UI timeout, and older completion packets cannot auto-advance.
        publish(
            &player.state,
            &player.control,
            backward_epoch,
            PlaybackState::Playing,
            (3.25, 18.0),
        );
        publish(
            &player.state,
            &player.control,
            forward_epoch,
            PlaybackState::Ended,
            (60.0, 60.0),
        );
        assert_eq!(player.snapshot().position, 3.25);
        assert_eq!(player.snapshot().state, PlaybackState::Playing);
    }
    #[test]
    fn immediate_seek_clamps_to_the_selected_source_and_stop_disables_late_seeks() {
        let (mut player, receiver) = queued_player(Snapshot::default(), None);
        player.seek(25.0);
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        assert_eq!(player.snapshot().position, 0.0);

        player.play("https://audio.example.test/first.mp3".into(), 60, 0.0);
        let Command::Play {
            epoch: first_source,
            ..
        } = receiver.try_recv().unwrap()
        else {
            panic!("Expected queued play")
        };
        player.seek(100.0);
        let Command::Seek {
            epoch: first_seek,
            offset,
        } = receiver.try_recv().unwrap()
        else {
            panic!("Expected queued seek")
        };
        assert_eq!(offset, 60.0);
        publish(
            &player.state,
            &player.control,
            first_source,
            PlaybackState::Loading,
            (0.0, 0.0),
        );
        assert_eq!(player.snapshot().position, 60.0);

        player.play("https://audio.example.test/second.mp3".into(), 10, 0.0);
        let Command::Play { .. } = receiver.try_recv().unwrap() else {
            panic!("Expected queued play")
        };
        publish(
            &player.state,
            &player.control,
            first_seek,
            PlaybackState::Playing,
            (60.0, 60.0),
        );
        assert_eq!(player.snapshot().position, 0.0);
        for (requested, expected) in [(100.0, 10.0), (-1.0, 0.0), (f64::NAN, 0.0)] {
            player.seek(requested);
            let Command::Seek { offset, .. } = receiver.try_recv().unwrap() else {
                panic!("Expected queued seek")
            };
            assert_eq!(offset, expected);
            assert_eq!(player.snapshot().position, expected);
        }
        player.stop();
        assert!(matches!(receiver.try_recv(), Ok(Command::Stop(_))));
        player.seek(4.0);
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        assert_eq!(player.snapshot().position, 0.0);
        assert_eq!(player.snapshot().state, PlaybackState::Stopped);
    }
    #[test]
    fn feeder_handles_partial_reads_and_invalid_samples() {
        struct ByteReader {
            bytes: VecDeque<u8>,
        }
        impl Read for ByteReader {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                match self.bytes.pop_front() {
                    Some(b) => {
                        out[0] = b;
                        Ok(1)
                    }
                    None => Ok(0),
                }
            }
        }
        let input = [0.25_f32, f32::NAN, -2.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let p = pcm(1);
        feed(ByteReader { bytes: input }, &p);
        assert_eq!(retained_samples(&p), [0.25, 0.0, -1.0]);
        assert!(p.eof.load(Ordering::Acquire));
        assert!(!p.read_failed.load(Ordering::Relaxed));
    }
    #[test]
    fn persistent_pcm_reopens_and_plays_without_url_or_decoder() {
        let directory = CacheDirectory::new();
        let key = cache_key(1);
        let bytes: Vec<_> = std::iter::repeat_n(0.25_f32, 48_000 * 2)
            .flat_map(f32::to_le_bytes)
            .collect();
        {
            let cache = AudioCache::test_at(directory.0.join("audio"), 4 * 1024 * 1024).unwrap();
            assert_eq!(cache.write_range(&key, 0, &bytes).unwrap(), 48_000);
            cache.mark_complete(&key, 48_000).unwrap();
        }
        let cache = AudioCache::test_at(directory.0.join("audio"), 4 * 1024 * 1024).unwrap();
        let source = Source {
            url: None,
            twin: None,
            duration: key.duration,
            key: Some(key),
            store: None,
            gain: Arc::default(),
            file: None,
        };
        let pcm = pcm(2);
        let control = Control::default();
        let decoder_slot = Arc::new(Mutex::new(None));
        pump(
            &source,
            Some(&CacheBinding { cache, key }),
            0,
            &pcm,
            &AtomicBool::new(false),
            &decoder_slot,
            &control,
        )
        .unwrap();
        assert_eq!(control.decoder_starts.load(Ordering::Relaxed), 0);
        assert!(decoder_slot.lock().unwrap().is_none());
        assert_eq!(retained_samples(&pcm).len(), 96_000);
        assert_eq!(pcm.buffered_range(0.0, 1), (0.0, 1.0, true));
        let mut output = [0.0; 4];
        render(&mut output, &pcm);
        assert_eq!(output, [0.03125; 4]);
    }

    #[test]
    fn local_cache_gap_is_not_reported_as_complete_audio() {
        let directory = CacheDirectory::new();
        let cache = AudioCache::test_at(directory.0.join("audio"), 4 * 1024 * 1024).unwrap();
        let key = cache_key(5);
        let bytes: Vec<_> = std::iter::repeat_n(0.25_f32, 200)
            .flat_map(f32::to_le_bytes)
            .collect();
        cache.write_range(&key, 0, &bytes).unwrap();
        let source = Source {
            url: None,
            twin: None,
            duration: key.duration,
            key: Some(key),
            store: None,
            gain: Arc::default(),
            file: None,
        };
        let pcm = pcm(2);
        let control = Control::default();
        let result = pump(
            &source,
            Some(&CacheBinding { cache, key }),
            0,
            &pcm,
            &AtomicBool::new(false),
            &Arc::new(Mutex::new(None)),
            &control,
        );
        assert_eq!(result, Err(PlaybackError::CacheMiss));
        assert!(!pcm.eof.load(Ordering::Acquire));
        assert_eq!(control.decoder_starts.load(Ordering::Relaxed), 0);
        assert_eq!(retained_samples(&pcm).len(), 200);
    }

    #[test]
    fn disabled_disk_cache_does_not_prevent_decoded_pcm_from_playing() {
        let directory = CacheDirectory::new();
        let cache = AudioCache::test_at(directory.0.join("audio"), 0).unwrap();
        let key = cache_key(1);
        let bytes: Vec<_> = [0.2_f32, -0.2]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let binding = CacheBinding {
            cache: cache.clone(),
            key,
        };
        let mut writer = CacheWriter::new(Some(&binding));
        writer.append(0, &bytes);
        writer.flush();
        assert_eq!(cache.contiguous_end(&key, 0).unwrap(), 0);
        let pcm = pcm(2);
        assert!(push_pcm(&bytes, &pcm, &AtomicBool::new(false)));
        pcm.eof.store(true, Ordering::Release); // one-frame finite fixture
        let mut output = [0.0; 2];
        render(&mut output, &pcm);
        assert_eq!(output, [0.025, -0.025]);
    }

    struct SyntheticReader {
        remaining: usize,
        realtime: bool,
        cancellation: crate::audio::media_decoder::Cancellation,
    }
    impl Read for SyntheticReader {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            if self.cancellation.is_canceled() {
                return Err(std::io::Error::other("Canceled test source"));
            }
            let count = output.len().min(self.remaining);
            if self.realtime {
                let deadline =
                    std::time::Instant::now() + Duration::from_secs_f64(count as f64 / 384000.0);
                while std::time::Instant::now() < deadline {
                    if self.cancellation.is_canceled() {
                        return Err(std::io::Error::other("Canceled test source"));
                    }
                    thread::sleep(Duration::from_millis(2));
                }
            }
            output[..count].fill(0);
            self.remaining -= count;
            Ok(count)
        }
    }
    fn synthetic_stream(
        seconds: f64,
        realtime: bool,
    ) -> std::io::Result<crate::audio::media_decoder::Stream> {
        let cancellation = crate::audio::media_decoder::Cancellation::default();
        Ok(crate::audio::media_decoder::Stream {
            reader: Box::new(SyntheticReader {
                remaining: (frame_at(seconds) as usize) * FRAME_BYTES,
                realtime,
                cancellation: cancellation.clone(),
            }),
            cancellation,
            heard: Heard::default(),
            plain_file: Default::default(),
        })
    }
    fn synthetic_decoder(
        _url: &str,
        offset: f64,
    ) -> std::io::Result<crate::audio::media_decoder::Stream> {
        synthetic_stream((24.0 - offset).max(0.0), false)
    }
    fn realtime_synthetic_decoder(
        _url: &str,
        _offset: f64,
    ) -> std::io::Result<crate::audio::media_decoder::Stream> {
        synthetic_stream(24.0, true)
    }
    fn wait_until(mut ready: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(
                std::time::Instant::now() < deadline,
                "synthetic decoder did not finish"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn preload_fixture(directory: &CacheDirectory) -> (Source, CacheBinding, Arc<Control>) {
        let key = cache_key(24);
        let cache = AudioCache::test_at(directory.0.join("audio"), 16 * 1024 * 1024).unwrap();
        let source = Source {
            url: Some(Zeroizing::new("https://example.test/synthetic".into())),
            twin: None,
            duration: 24,
            key: Some(key),
            store: None,
            gain: Arc::default(),
            file: None,
        };
        (
            source,
            CacheBinding { cache, key },
            Arc::new(Control::default()),
        )
    }

    #[test]
    fn full_track_prefetch_finishes_while_paused_without_growing_pcm_or_restarting_cached_seek() {
        let directory = CacheDirectory::new();
        let (source, cache, control) = preload_fixture(&directory);
        let prefetch =
            Prefetch::with_decoder(&source, &cache, 0, control.clone(), synthetic_decoder)
                .unwrap()
                .unwrap();
        let pcm = Arc::new(Pcm::new(
            2,
            48_000,
            Arc::new(AtomicU32::new(0.7_f32.to_bits())),
            true,
        ));
        let pump = Pump::new(
            source.clone(),
            Some(cache.clone()),
            0,
            pcm.clone(),
            control.clone(),
            Some(prefetch.clone()),
        )
        .unwrap();
        let end = 24 * u64::from(SAMPLE_RATE);
        wait_until(|| cache.complete() == Some(end));
        assert!(cache.cache.contains_range(&cache.key, 0, end).unwrap());
        let window = pcm.window.lock().unwrap();
        assert_eq!(read_frame(&pcm), 0);
        assert!(window.sample_len(&pcm) <= pcm.ahead_capacity);
        assert!(pcm.samples.len() * size_of::<AtomicU32>() <= MAX_PCM_BYTES);
        drop(window);
        assert_eq!(control.decoder_starts.load(Ordering::Relaxed), 1);
        drop(pump);
        // This is the same disk-to-RAM pump replacement used by a far cached seek.
        let offset = 18.0;
        let bytes = cache.read(frame_at(offset));
        prefill(&pcm, &bytes, false);
        let pump = Pump::new(
            source,
            Some(cache.clone()),
            frame_at(offset) + (bytes.len() / FRAME_BYTES) as u64,
            pcm.clone(),
            control.clone(),
            Some(prefetch.clone()),
        )
        .unwrap();
        wait_until(|| pcm.eof.load(Ordering::Acquire));
        assert_eq!(control.decoder_starts.load(Ordering::Relaxed), 1);
        assert_eq!(pcm.buffered_range(offset, 24), (18.0, 24.0, true));
        drop(pump);
        drop(prefetch);
    }

    #[test]
    fn seek_prefetch_prioritizes_the_requested_tail_then_backfills_a_complete_prefix() {
        let directory = CacheDirectory::new();
        let (source, cache, control) = preload_fixture(&directory);
        let prefetch = Prefetch::with_decoder(
            &source,
            &cache,
            frame_at(18.0),
            control.clone(),
            synthetic_decoder,
        )
        .unwrap()
        .unwrap();
        wait_until(|| cache.complete() == Some(24 * u64::from(SAMPLE_RATE)));
        assert!(
            cache
                .cache
                .contains_range(&cache.key, 0, frame_at(24.0))
                .unwrap()
        );
        // Tail and prefix use sequential decoders, never one per playback window.
        assert_eq!(control.decoder_starts.load(Ordering::Relaxed), 2);
        assert!(prefetch.decoder_slot.lock().unwrap().is_none());
    }

    fn tail_then_slow_prefix_decoder(
        url: &str,
        offset: f64,
    ) -> std::io::Result<crate::audio::media_decoder::Stream> {
        if offset > 0.0 {
            synthetic_decoder(url, offset)
        } else {
            realtime_synthetic_decoder(url, offset)
        }
    }
    fn tail_then_failed_prefix_decoder(
        url: &str,
        offset: f64,
    ) -> std::io::Result<crate::audio::media_decoder::Stream> {
        if offset > 0.0 {
            synthetic_decoder(url, offset)
        } else {
            Err(std::io::Error::other("Synthetic decoding failure"))
        }
    }

    #[test]
    fn decoded_tail_finishes_before_a_slow_or_failed_prefix_backfill() {
        for decoder in [
            tail_then_slow_prefix_decoder as DecoderFactory,
            tail_then_failed_prefix_decoder,
        ] {
            let directory = CacheDirectory::new();
            let (source, cache, control) = preload_fixture(&directory);
            let prefetch =
                Prefetch::with_decoder(&source, &cache, frame_at(18.0), control.clone(), decoder)
                    .unwrap()
                    .unwrap();
            wait_until(|| prefetch.eof.load(Ordering::Acquire) == frame_at(24.0));
            let pcm = Arc::new(Pcm::new(
                2,
                48_000,
                Arc::new(AtomicU32::new(0.7_f32.to_bits())),
                true,
            ));
            let pump = Pump::new(
                source,
                Some(cache.clone()),
                frame_at(18.0),
                pcm.clone(),
                control,
                Some(prefetch.clone()),
            )
            .unwrap();
            wait_until(|| pcm.eof.load(Ordering::Acquire));
            assert!(!pcm.read_failed.load(Ordering::Acquire));
            assert!(pump.failure().is_none());
            assert!(cache.complete().is_none());
            assert_eq!(pcm.buffered_range(18.0, 24), (18.0, 24.0, true));
            prefetch.stop();
            assert!(pump.failure().is_none());
            assert!(cache.complete().is_none());
            assert!(prefetch.decoder_slot.lock().unwrap().is_none());
        }
    }

    #[test]
    fn canceled_prefetch_stops_native_decoding_and_never_marks_partial_audio_complete() {
        let directory = CacheDirectory::new();
        let (source, cache, control) = preload_fixture(&directory);
        let prefetch =
            Prefetch::with_decoder(&source, &cache, 0, control, realtime_synthetic_decoder)
                .unwrap()
                .unwrap();
        wait_until(|| cache.cache.contiguous_end(&cache.key, 0).unwrap() > 0);
        let stopped = std::time::Instant::now();
        prefetch.stop();
        assert!(stopped.elapsed() < Duration::from_secs(2));
        assert!(prefetch.decoder_slot.lock().unwrap().is_none());
        assert!(prefetch.reader.lock().unwrap().is_none());
        assert!(cache.complete().is_none());
        assert_eq!(prefetch.eof.load(Ordering::Acquire), 0);
        assert!(cache.cache.contiguous_end(&cache.key, 0).unwrap() < frame_at(24.0));
    }

    #[test]
    fn cache_policy_changes_reject_stale_prefetch_commits_and_small_budgets_stay_streaming() {
        for limit in [0, 64] {
            let directory = CacheDirectory::new();
            let (source, cache, control) = preload_fixture(&directory);
            cache.cache.set_limit(limit).unwrap();
            assert!(
                Prefetch::with_decoder(&source, &cache, 0, control.clone(), synthetic_decoder)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(control.decoder_starts.load(Ordering::Relaxed), 0);
        }
        let directory = CacheDirectory::new();
        let (_, cache, _) = preload_fixture(&directory);
        let (_, revision) = cache.cache.policy().unwrap();
        let mut writer = CacheWriter::new(Some(&cache));
        writer.revision = Some(revision);
        assert!(writer.append(0, &[0; 64]));
        assert!(writer.flush());
        cache.cache.clear().unwrap();
        assert!(writer.append(8, &[0; 64]));
        assert!(!writer.flush());
        assert_eq!(cache.cache.contiguous_end(&cache.key, 0).unwrap(), 0);
        assert!(
            cache
                .cache
                .mark_complete_at_revision(&cache.key, 16, revision)
                .is_err()
        );
        assert!(cache.complete().is_none());
    }

    #[test]
    fn cleared_offline_cache_never_waits_for_a_finished_downloader() {
        let directory = CacheDirectory::new();
        let (mut source, cache, control) = preload_fixture(&directory);
        source.url = None;
        let (_, revision) = cache.cache.policy().unwrap();
        let prefetch = Arc::new(Prefetch {
            canceled: Arc::new(AtomicBool::new(false)),
            disabled: AtomicBool::new(false),
            decoder_slot: Arc::new(Mutex::new(None)),
            reader: Mutex::new(None),
            result: Arc::new(Mutex::new(Some(Ok(())))),
            changed: Arc::new(Condvar::new()),
            eof: Arc::new(AtomicU64::new(0)),
            revision,
        });
        cache.cache.clear().unwrap();
        let pcm = Arc::new(pcm(2));
        let pump = Pump::new(
            source,
            Some(cache),
            0,
            pcm.clone(),
            control.clone(),
            Some(prefetch.clone()),
        )
        .unwrap();
        wait_until(|| pcm.read_failed.load(Ordering::Acquire));
        assert_eq!(pump.failure(), Some(PlaybackError::CacheMiss));
        assert!(prefetch.disabled.load(Ordering::Acquire));
        assert_eq!(control.decoder_starts.load(Ordering::Relaxed), 0);
    }

    fn short_synthetic_decoder(
        _url: &str,
        _offset: f64,
    ) -> std::io::Result<crate::audio::media_decoder::Stream> {
        synthetic_stream(1.0, false)
    }
    #[test]
    fn premature_successful_eof_keeps_partial_audio_without_poisoning_full_cache() {
        let directory = CacheDirectory::new();
        let (source, cache, control) = preload_fixture(&directory);
        let prefetch =
            Prefetch::with_decoder(&source, &cache, 0, control.clone(), short_synthetic_decoder)
                .unwrap()
                .unwrap();
        wait_until(|| prefetch.result.lock().unwrap().is_some());
        assert_eq!(
            prefetch.result.lock().unwrap().clone(),
            Some(Err(PlaybackError::Decoder))
        );
        assert!(cache.cache.contiguous_end(&cache.key, 0).unwrap() > 0);
        assert!(cache.cache.complete_frames(&cache.key).unwrap().is_none());
        assert_eq!(prefetch.eof.load(Ordering::Acquire), 0);
        drop(prefetch);
        // The ordinary bounded-streaming path applies the same validation,
        // and the log says where the stream ended against VK's length.
        let pcm = pcm(2);
        let (status, log) = crate::diagnostics::capture_for_test(|| {
            pump_mode(
                &source,
                Some(&cache),
                0,
                Some(&pcm),
                &AtomicBool::new(false),
                &Arc::new(Mutex::new(None)),
                &control,
                None,
                None,
                None,
                short_synthetic_decoder,
            )
        });
        assert_eq!(status, Err(PlaybackError::Decoder));
        // The prefix comes from the cache; the stream decoded after it ends
        // at 2 s of a 24 s track.
        let expected = format!(
            "output_duration_incomplete at_s=2.00 track_s={}",
            source.duration
        );
        assert!(log.contains(&expected), "{log}");
        assert!(cache.cache.complete_frames(&cache.key).unwrap().is_none());
        assert!(!completed_duration_plausible(frame_at(1.0), 24));
        assert!(completed_duration_plausible(frame_at(23.0), 24));
        assert!(completed_duration_plausible(frame_at(1.0), 0));
        assert!(!completed_duration_plausible(0, 0));
    }

    #[test]
    fn a_track_the_server_does_not_give_is_not_called_undecodable() {
        fn fails(kind: std::io::ErrorKind) -> std::io::Result<crate::audio::media_decoder::Stream> {
            Err(std::io::Error::new(kind, "synthetic"))
        }
        type Open = fn(&str, f64) -> std::io::Result<crate::audio::media_decoder::Stream>;
        let cases: [(Open, PlaybackError); 3] = [
            (
                |_, _| fails(std::io::ErrorKind::ConnectionRefused),
                PlaybackError::Load,
            ),
            (
                |_, _| fails(std::io::ErrorKind::ConnectionAborted),
                PlaybackError::Load,
            ),
            (
                |_, _| fails(std::io::ErrorKind::InvalidData),
                PlaybackError::Decoder,
            ),
        ];
        let directory = CacheDirectory::new();
        let (source, _, control) = preload_fixture(&directory);
        for (open, expected) in cases {
            let pcm = pcm(2);
            let status = pump_mode(
                &source,
                None,
                0,
                Some(&pcm),
                &AtomicBool::new(false),
                &Arc::new(Mutex::new(None)),
                &control,
                None,
                None,
                None,
                open,
            );
            assert!(expected.may_pass(), "it is tried once more");
            assert_eq!(status, Err(expected));
        }
    }

    fn short_plain_file_decoder(
        _url: &str,
        _offset: f64,
    ) -> std::io::Result<crate::audio::media_decoder::Stream> {
        let mut stream = synthetic_stream(1.0, false)?;
        stream.plain_file = crate::audio::media_decoder::PlainFile::known();
        Ok(stream)
    }
    #[test]
    fn a_plain_file_shorter_than_vk_says_plays_to_its_end() {
        // VK states 24 s; the file itself holds 1 s. Read to its last
        // byte, the file ends where the track ends, instead of failing
        // seconds before.
        let directory = CacheDirectory::new();
        let (source, _, control) = preload_fixture(&directory);
        let pcm = pcm(2);
        let eof = AtomicU64::new(0);
        let (status, log) = crate::diagnostics::capture_for_test(|| {
            pump_mode(
                &source,
                None,
                0,
                Some(&pcm),
                &AtomicBool::new(false),
                &Arc::new(Mutex::new(None)),
                &control,
                None,
                None,
                Some(&eof),
                short_plain_file_decoder,
            )
        });
        assert_eq!(status, Ok(()));
        assert!(pcm.read_out.load(Ordering::Acquire));
        assert_eq!(eof.load(Ordering::Acquire), frame_at(1.0));
        assert!(
            log.contains("output_shorter_than_vk at_s=1.00 track_s=24"),
            "{log}"
        );
        // A stream not known to be a plain file still counts as cut short.
        let (status, _) = crate::diagnostics::capture_for_test(|| {
            pump_mode(
                &source,
                None,
                0,
                Some(&pcm),
                &AtomicBool::new(false),
                &Arc::new(Mutex::new(None)),
                &control,
                None,
                None,
                Some(&AtomicU64::new(0)),
                short_synthetic_decoder,
            )
        });
        assert_eq!(status, Err(PlaybackError::Decoder));
    }

    struct CacheDirectory(std::path::PathBuf);
    impl CacheDirectory {
        fn new() -> Self {
            let mut suffix = [0_u8; 12];
            getrandom::fill(&mut suffix).unwrap();
            let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
            let path = std::env::temp_dir().join(format!("vk-fast-playback-disk-{suffix}"));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for CacheDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn cache_key(duration: u32) -> CacheKey {
        CacheKey {
            account_id: 42,
            owner_id: 42,
            track_id: 7,
            duration,
            format: crate::audio::quality::Format::Mp3,
        }
    }

    #[test]
    fn plain_files_keep_their_original_bytes_and_playlists_keep_pcm() {
        let directory = CacheDirectory::new();
        let cache = AudioCache::test_at(directory.0.join("audio"), 4 * 1024 * 1024).unwrap();
        let key = cache_key(30);
        let source = |url: Option<&str>| Source {
            twin: None,
            url: url.map(|url| Zeroizing::new(url.into())),
            duration: key.duration,
            key: Some(key),
            store: None,
            gain: Arc::default(),
            file: None,
        };
        let mp3 = attach_store(
            source(Some("https://cs.example.test/audios/a.mp3?extra=1")),
            Some(&cache),
        );
        assert!(mp3.store.is_some());
        let hls = attach_store(
            source(Some("https://cs.example.test/a/index.m3u8?extra=1")),
            Some(&cache),
        );
        assert!(hls.store.is_none());
        // Without a link, only a file stored whole plays from its store.
        assert!(attach_store(source(None), Some(&cache)).store.is_none());
        let store = MediaStore::new(cache.clone(), key);
        let total = crate::audio::audio_cache::MEDIA_CHUNK + 10;
        let mut first = vec![1; crate::audio::audio_cache::MEDIA_CHUNK as usize];
        first[..3].copy_from_slice(b"ID3");
        assert!(store.write(total, 0, &first));
        assert!(attach_store(source(None), Some(&cache)).store.is_none());
        assert!(store.write(total, 1, &[2; 10]));
        assert!(attach_store(source(None), Some(&cache)).store.is_some());
        // No cache, or no key: nothing to keep.
        assert!(
            attach_store(source(Some("https://cs.example.test/a.mp3")), None)
                .store
                .is_none()
        );
        // Time maps onto the file in proportion.
        assert_eq!(stored_byte(&store, 0.0, 30), Some(0));
        assert_eq!(stored_byte(&store, 15.0, 30), Some(total / 2));
        assert_eq!(stored_byte(&store, 99.0, 30), Some(total - 1));
        assert_eq!(stored_byte(&store, 5.0, 0), None);
    }

    #[test]
    fn playback_url_and_seek_limits_are_enforced() {
        assert!(!valid_url("file:///etc/passwd"));
        assert!(!valid_url("https://user:password@example.com/a"));
        assert!(!valid_url("https://example.com:8443/a"));
        assert!(valid_url("https://example.com/a.m3u8"));
        assert_eq!(seek_position(f64::NAN, 60), 0.0);
        assert_eq!(seek_position(75.0, 60), 60.0);
        assert_eq!(seek_position(-5.0, 60), 0.0);
    }

    #[test]
    fn stopping_a_waiting_producer_cannot_miss_its_wakeup() {
        assert!(
            BUFFER_SECONDS as f32 - TOP_UP.max(TOP_UP_PAUSED).as_secs_f32()
                > MAX_CROSSFADE_SECONDS + 1.0,
            "a crossfade needs its whole length decoded ahead"
        );
        let pcm = Arc::new(numbered_pcm());
        // The producer is between its look at the flags and its sleep: it
        // holds the window. A wakeup sent now would be lost.
        let window = pcm.window.lock().unwrap();
        let (sender, woken) = mpsc::channel();
        let stopper = pcm.clone();
        let worker = thread::spawn(move || {
            stopper.canceled.store(true, Ordering::Release);
            stopper.wake_producer();
            sender.send(()).unwrap();
        });
        assert!(
            woken.recv_timeout(Duration::from_millis(200)).is_err(),
            "the wakeup must wait until the producer sleeps"
        );
        // What going to sleep does: it lets go of the window.
        drop(window);
        woken.recv_timeout(Duration::from_secs(30)).unwrap();
        worker.join().unwrap();
        // A producer asleep on a full, paused buffer ends when told to.
        let pcm = Arc::new(Pcm {
            ahead_capacity: 40,
            capacity: 40,
            ..numbered_pcm()
        });
        pcm.paused.store(true, Ordering::Release);
        let canceled = Arc::new(AtomicBool::new(false));
        let (producer_pcm, producer_canceled) = (pcm.clone(), canceled.clone());
        let producer = thread::spawn(move || push_pcm(&[0; 64], &producer_pcm, &producer_canceled));
        canceled.store(true, Ordering::Release);
        pcm.wake_producer();
        assert!(!producer.join().unwrap());
        assert_eq!(pcm.end_frame.load(Ordering::Acquire), 20);
    }

    #[test]
    fn the_device_may_sleep_only_after_a_minute_without_any_sound() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut since = None;
        let mut look = |seconds, quiet| rests(&mut since, quiet, at(seconds), Some(DEVICE_SLEEP));
        assert!(!look(0, false));
        assert!(!look(10, true));
        assert!(!look(69, true));
        assert!(look(70, true));
        assert!(look(500, true));
        // Playing wakes it, and the next pause waits its own minute.
        assert!(!look(501, false));
        assert!(!look(502, true));
        assert!(!look(561, true));
        // Resumed and paused again just before the minute is over.
        assert!(!look(561, false));
        assert!(!look(562, true));
        assert!(!look(621, true));
        assert!(look(622, true));
        // Never, where the system's output has no such state.
        assert!(!rests(&mut Some(start), true, at(9_999), None));
    }

    /// Outputs a test plays by hand, numbered as they were opened.
    #[derive(Clone, Default)]
    struct Outputs {
        opened: Arc<Mutex<Vec<Arc<Pcm>>>>,
        asked: Arc<Mutex<Vec<Asked>>>,
        /// How many of the next outputs fail to open.
        failures: Arc<AtomicU64>,
    }
    /// The output's number and what it was asked: `set_active`, or `None`
    /// when it closed.
    type Asked = (usize, Option<bool>, Instant);
    impl Outputs {
        fn player(&self, sleep_after: Option<Duration>) -> Player {
            let outputs = self.clone();
            let device: Device = Arc::new(move |pcm| {
                let failures = outputs.failures.load(Ordering::Acquire);
                if failures > 0 {
                    outputs.failures.store(failures - 1, Ordering::Release);
                    return Err(());
                }
                let mut opened = outputs.opened.lock().unwrap();
                let (number, asked) = (opened.len(), outputs.asked.clone());
                opened.push(pcm.clone());
                Ok(OutputStream::fake(move |request| {
                    let mut asked = asked.lock().unwrap();
                    asked.push((number, request, Instant::now()));
                }))
            });
            let player = Player::with_device(None, device, sleep_after);
            player.set_volume(1.0);
            player
        }
        fn count(&self) -> usize {
            self.opened.lock().unwrap().len()
        }
        /// The output `number`, once it is open and all of its track decoded.
        fn decoded(&self, number: usize) -> Arc<Pcm> {
            wait_until(|| self.count() > number);
            let pcm = self.opened.lock().unwrap()[number].clone();
            wait_until(|| pcm.eof.load(Ordering::Acquire));
            pcm
        }
        fn asked(&self, number: usize) -> Vec<Option<bool>> {
            let asked = self.asked.lock().unwrap();
            asked
                .iter()
                .filter(|(output, ..)| *output == number)
                .map(|(_, request, _)| *request)
                .collect()
        }
        fn closed_at(&self, number: usize) -> Option<Instant> {
            let asked = self.asked.lock().unwrap();
            asked
                .iter()
                .find(|(output, request, _)| *output == number && request.is_none())
                .map(|(.., at)| *at)
        }
    }
    /// One quantum of the left channel.
    fn quantum(pcm: &Pcm) -> Vec<f32> {
        let mut output = [0.0; 1024 * 2];
        render(&mut output, pcm);
        output.iter().step_by(2).copied().collect()
    }
    /// A one-second file on disk whose frames are `sample`, as a local track.
    fn local_track(
        directory: &CacheDirectory,
        number: i64,
        sample: impl Fn(u32) -> i16,
    ) -> (CacheKey, String) {
        long_local_track(directory, number, 1, sample)
    }
    fn long_local_track(
        directory: &CacheDirectory,
        number: i64,
        seconds: u32,
        sample: impl Fn(u32) -> i16,
    ) -> (CacheKey, String) {
        let frames = 48_000 * seconds;
        let size = frames * 4;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + size).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        for value in [1_u16, 2] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(48_000_u32.to_le_bytes());
        bytes.extend((48_000_u32 * 4).to_le_bytes());
        for value in [4_u16, 16] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(b"data");
        bytes.extend(size.to_le_bytes());
        for frame in 0..frames {
            let sample = sample(frame).to_le_bytes();
            bytes.extend(sample);
            bytes.extend(sample);
        }
        let path = directory.0.join(format!("{number}.wav"));
        std::fs::write(&path, bytes).unwrap();
        let key = CacheKey {
            account_id: 0,
            owner_id: 0,
            track_id: -number,
            duration: seconds,
            format: crate::audio::quality::Format::Mp3,
        };
        let prefix = crate::audio::local_music::PREFIX;
        (key, format!("{prefix}{}", path.to_str().unwrap()))
    }

    #[test]
    fn an_ended_track_hands_over_to_the_preloaded_one_without_a_cut_or_an_overlap() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let mut player = outputs.player(None);
        let ends = Arc::new(AtomicU64::new(0));
        let counted = ends.clone();
        player.on_end(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        });
        let (first, first_link) = local_track(&directory, 1, |_| 8_192);
        let (next, next_link) = local_track(&directory, 2, |_| 16_384);
        player.play_cached(first, Some(first_link), 0.0);
        let playing = outputs.decoded(0);
        player.preload_cached(next, Some(next_link.clone()));
        let waiting = outputs.decoded(1);
        // What is heard: both outputs together, a quantum at a time.
        let mut heard = Vec::new();
        let mut play_on = |player: &Player, ended: u64| {
            wait_until(|| {
                let (old, new) = (quantum(&playing), quantum(&waiting));
                assert!(
                    old.iter().all(|sample| *sample == 0.0)
                        || new.iter().all(|sample| *sample == 0.0),
                    "both tracks at once"
                );
                heard.extend(old.iter().zip(&new).map(|(old, new)| old + new));
                ends.load(Ordering::Relaxed) == ended
            });
            assert_eq!(player.snapshot().state, PlaybackState::Ended);
        };
        play_on(&player, 1);
        assert_eq!(read_frame(&waiting), 0, "the next track waits for its turn");
        let handed_over = Instant::now();
        player.play_cached(next, Some(next_link), 0.0);
        play_on(&player, 2);
        heard.retain(|sample| *sample != 0.0);
        assert_eq!(heard.len(), 96_000);
        assert!(heard[..48_000].iter().all(|sample| *sample == 0.25));
        assert!(heard[48_000..].iter().all(|sample| *sample == 0.5));
        assert_eq!(outputs.count(), 2, "nothing was opened anew");
        // The device still holds the first track's last samples.
        wait_until(|| outputs.closed_at(0).is_some());
        assert!(outputs.closed_at(0).unwrap() - handed_over >= TAIL);
    }

    #[test]
    fn a_list_plays_to_its_end_by_itself() {
        use crate::audio::conductor::{Conductor, Source};
        struct Files;
        impl Source for Files {
            fn find(
                &self,
                track: &crate::model::Track,
                _: bool,
                _: &AtomicBool,
            ) -> Result<(CacheKey, Link), crate::vk::api::ApiError> {
                let key = CacheKey {
                    account_id: 0,
                    owner_id: track.owner_id,
                    track_id: track.id,
                    duration: track.duration,
                    format: crate::audio::quality::Format::Mp3,
                };
                Ok((key, track.url.clone().into()))
            }
        }
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let tracks: Vec<_> = (1..=3)
            .map(|number| {
                let (key, link) = local_track(&directory, number, |_| 8_192);
                let mut track = crate::audio::conductor::test_track(key.owner_id, key.track_id);
                track.duration = key.duration;
                track.url = Some(link);
                track
            })
            .collect();
        let last = tracks[2].key();
        let conductor = Conductor::new(outputs.player(None), Files, || {}).unwrap();
        conductor.play(tracks, Some(0), false);
        let mut heard = 0;
        // The device alone asks for sound; nobody touches the list.
        wait_until(|| {
            for pcm in outputs.opened.lock().unwrap().iter() {
                let sound = quantum(pcm);
                heard += sound.iter().filter(|sample| **sample != 0.0).count();
            }
            let now = conductor.now();
            now.state == PlaybackState::Ended && now.track.is_some_and(|track| track.key() == last)
        });
        assert_eq!(heard, 3 * 96_000 / 2, "all three, whole");
    }

    /// A three-second track playing by hand on output 0, and a one-second
    /// one prepared to follow it, both decoded.
    fn preloaded_after_a_long_track(
        directory: &CacheDirectory,
        outputs: &Outputs,
        sleep_after: Option<Duration>,
    ) -> (Player, Arc<Pcm>, CacheKey, String) {
        let mut player = outputs.player(sleep_after);
        let (first, first_link) = long_local_track(directory, 1, 3, |_| 8_192);
        let (next, next_link) = local_track(directory, 2, |_| 16_384);
        player.play_cached(first, Some(first_link), 0.0);
        let playing = outputs.decoded(0);
        player.preload_cached(next, Some(next_link.clone()));
        wait_until(|| player.decoder_starts() == 2);
        (player, playing, next, next_link)
    }
    /// Lets the controller look at its tracks a few more times.
    fn more_looks(player: &Player) {
        let looks = || player.control.looks.load(Ordering::Relaxed);
        let before = looks();
        wait_until(|| looks() >= before + 3);
    }

    /// The queue changes right before a crossfade: the next track is chosen,
    /// but its command waits behind the dropped preparation.
    #[test]
    fn the_playing_track_sounds_until_the_command_for_the_next_one_arrives() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let (player, playing, ..) =
            preloaded_after_a_long_track(&directory, &outputs, Some(Duration::ZERO));
        quantum(&playing);
        player.control.new_source();
        more_looks(&player);
        assert!(outputs.closed_at(0).is_none(), "nothing replaced it yet");
    }

    /// The network goes away with seconds of the track still decoded: they
    /// are heard, and only then the track fails.
    #[test]
    fn a_failed_read_does_not_cut_what_is_already_decoded() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let (player, playing, ..) =
            preloaded_after_a_long_track(&directory, &outputs, Some(Duration::ZERO));
        quantum(&playing);
        playing.eof.store(false, Ordering::Release);
        playing.read_failed.store(true, Ordering::Release);
        more_looks(&player);
        assert_eq!(player.snapshot().state, PlaybackState::Playing);
        while read_frame(&playing) < playing.end_frame.load(Ordering::Acquire) {
            quantum(&playing);
        }
        wait_until(|| matches!(player.snapshot().state, PlaybackState::Failed(_)));
    }

    #[test]
    fn a_preloaded_track_gets_its_output_only_in_the_last_second() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let (mut player, playing, next, next_link) =
            preloaded_after_a_long_track(&directory, &outputs, Some(Duration::ZERO));
        // Up to just before the last second there is one output only.
        while read_frame(&playing) + 1024 < 2 * 48_000 {
            quantum(&playing);
        }
        more_looks(&player);
        assert_eq!(player.snapshot().state, PlaybackState::Playing);
        assert_eq!(outputs.count(), 1);
        // Paused in the last second, the track waits for its turn too.
        player.pause();
        player.seek(2.5);
        more_looks(&player);
        assert_eq!(player.snapshot().state, PlaybackState::Paused);
        assert_eq!(outputs.count(), 1);
        player.resume();
        let waiting = outputs.decoded(1);
        more_looks(&player);
        assert_eq!(player.snapshot().state, PlaybackState::Playing);
        assert!(quantum(&waiting).iter().all(|sample| *sample == 0.0));
        assert_eq!(read_frame(&waiting), 0);
        // The pause before did not leave it asleep; the next one takes both.
        assert!(outputs.asked(1).is_empty());
        player.pause();
        wait_until(|| outputs.asked(1) == [Some(false)]);
        player.resume();
        // It starts on that output at the end.
        wait_until(|| {
            quantum(&playing);
            player.snapshot().state == PlaybackState::Ended
        });
        player.play_cached(next, Some(next_link), 0.0);
        wait_until(|| quantum(&waiting).contains(&0.5));
        assert_eq!((outputs.count(), player.decoder_starts()), (2, 2));
    }

    #[test]
    fn a_crossfade_opens_the_preloaded_track_at_once_under_the_playing_one() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let (mut player, playing, next, next_link) =
            preloaded_after_a_long_track(&directory, &outputs, None);
        assert!(quantum(&playing).iter().all(|sample| *sample == 0.25));
        assert_eq!(outputs.count(), 1);
        player.crossfade_cached(next, Some(next_link), 1.0);
        let new = outputs.decoded(1);
        // The playing track has not lost its output, nor a sample.
        assert!(outputs.closed_at(0).is_none());
        assert!(quantum(&playing).iter().all(|sample| *sample == 0.25));
        // It leaves once the new one has been heard and it has faded out.
        wait_until(|| {
            quantum(&new);
            quantum(&playing);
            outputs.closed_at(0).is_some()
        });
        assert!(read_frame(&new) > 0);
        assert_eq!((outputs.count(), player.decoder_starts()), (2, 2));
    }

    #[test]
    fn a_preloaded_track_without_an_output_starts_the_usual_way() {
        let directory = CacheDirectory::new();
        // No output in the last second: the preload is dropped, once.
        let outputs = Outputs::default();
        let (mut player, playing, next, next_link) =
            preloaded_after_a_long_track(&directory, &outputs, None);
        outputs.failures.store(1, Ordering::Release);
        player.seek(2.5);
        wait_until(|| outputs.failures.load(Ordering::Acquire) == 0);
        more_looks(&player);
        assert_eq!(outputs.count(), 1);
        wait_until(|| {
            quantum(&playing);
            player.snapshot().state == PlaybackState::Ended
        });
        player.play_cached(next, Some(next_link), 0.0);
        let opened = outputs.decoded(1);
        assert!(quantum(&opened).iter().all(|sample| *sample == 0.5));
        assert_eq!(player.decoder_starts(), 3);

        // None at the crossfade: the playing track still fades under the
        // usual start.
        let outputs = Outputs::default();
        let (mut player, playing, next, next_link) =
            preloaded_after_a_long_track(&directory, &outputs, None);
        quantum(&playing);
        outputs.failures.store(1, Ordering::Release);
        player.crossfade_cached(next, Some(next_link), 1.0);
        outputs.decoded(1);
        assert!(outputs.closed_at(0).is_none());
        assert_eq!(player.decoder_starts(), 3);

        // None at all: the usual start says so.
        let outputs = Outputs::default();
        let (mut player, _playing, next, next_link) =
            preloaded_after_a_long_track(&directory, &outputs, None);
        outputs.failures.store(u64::MAX, Ordering::Release);
        player.play_cached(next, Some(next_link), 0.0);
        let failed = PlaybackState::Failed(PlaybackError::Device);
        wait_until(|| player.snapshot().state == failed);
        assert_eq!(outputs.count(), 1);
    }

    #[test]
    fn a_preloaded_track_that_no_longer_fits_is_opened_anew() {
        let directory = CacheDirectory::new();
        let (first, first_link) = local_track(&directory, 1, |_| 8_192);
        let (next, next_link) = local_track(&directory, 2, |_| 16_384);
        type Change = fn(&mut Player, &Pcm);
        let changes: [Change; 3] = [
            // Its level was chosen when it was opened.
            |player, _| player.set_normalization(true),
            |_, waiting| waiting.device_failed.store(true, Ordering::Release),
            |player, _| player.drop_preload(),
        ];
        for change in changes {
            let outputs = Outputs::default();
            let mut player = outputs.player(None);
            player.play_cached(first, Some(first_link.clone()), 0.0);
            outputs.decoded(0);
            player.preload_cached(next, Some(next_link.clone()));
            let waiting = outputs.decoded(1);
            change(&mut player, &waiting);
            player.play_cached(next, Some(next_link.clone()), 0.0);
            let opened = outputs.decoded(2);
            assert!(quantum(&opened).iter().all(|sample| *sample == 0.5));
            wait_until(|| outputs.closed_at(1).is_some());
        }
    }

    #[test]
    fn the_controller_sleeps_until_a_command_and_seldom_looks_at_a_settled_track() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let mut player = outputs.player(None);
        let control = player.control.clone();
        let looks = move || control.looks.load(Ordering::Relaxed);
        // Nothing to play: not a single look more.
        wait_until(|| looks() > 0);
        let before = looks();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(looks(), before);
        // A paused track with its audio ready, then one that has ended.
        // Looking every 20 ms would make some thirty looks in this time.
        let seldom = || {
            thread::sleep(Duration::from_millis(200));
            let before = looks();
            thread::sleep(Duration::from_millis(600));
            assert!(looks() - before <= 6, "{} looks", looks() - before);
        };
        let (key, link) = local_track(&directory, 1, |_| 8_192);
        player.play_cached(key, Some(link), 0.0);
        let pcm = outputs.decoded(0);
        player.pause();
        seldom();
        assert_eq!(player.snapshot().state, PlaybackState::Paused);
        // Commands are answered at once all the same.
        player.resume();
        wait_until(|| {
            quantum(&pcm);
            player.snapshot().state == PlaybackState::Ended
        });
        seldom();
        player.seek(0.0);
        wait_until(|| {
            quantum(&pcm);
            player.snapshot().state == PlaybackState::Playing
        });
        // Stopped, it sleeps again.
        player.stop();
        wait_until(|| outputs.closed_at(0).is_some());
        seldom();
    }

    #[test]
    fn a_playing_track_nobody_watches_is_looked_at_seldom_until_its_end_nears() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let mut player = outputs.player(None);
        let control = player.control.clone();
        let looks = |time| {
            let before = control.looks.load(Ordering::Relaxed);
            thread::sleep(Duration::from_millis(time));
            control.looks.load(Ordering::Relaxed) - before
        };
        let (key, link) = long_local_track(&directory, 1, 60, |_| 8_192);
        player.play_cached(key, Some(link), 0.0);
        wait_until(|| outputs.count() > 0);
        let pcm = outputs.opened.lock().unwrap()[0].clone();
        wait_until(|| {
            quantum(&pcm);
            player.snapshot().state == PlaybackState::Playing
        });
        player.set_watched(false);
        thread::sleep(Duration::from_millis(100));
        let seldom = looks(600);
        assert!((1..=5).contains(&seldom), "{seldom} looks");
        // Seen again, it is followed closely at once.
        player.set_watched(true);
        thread::sleep(Duration::from_millis(250));
        assert!(looks(600) > seldom * 2);
        // So is its end, seen or not.
        player.set_watched(false);
        player.seek(40.0);
        wait_until(|| {
            for pcm in outputs.opened.lock().unwrap().iter() {
                quantum(pcm);
            }
            let snapshot = player.snapshot();
            snapshot.state == PlaybackState::Playing && snapshot.position >= 40.0
        });
        assert!(looks(600) > seldom * 2);
    }

    #[test]
    fn a_long_pause_lets_the_device_sleep_and_playing_on_loses_nothing() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        // The minute is over at once.
        let mut player = outputs.player(Some(Duration::ZERO));
        // Every frame differs from the one before it, and none is silent.
        let ramp = |frame: u32| 1_000 + (frame % 20_000) as i16;
        let (first, first_link) = local_track(&directory, 1, ramp);
        let (next, next_link) = local_track(&directory, 2, |_| 16_384);
        player.play_cached(first, Some(first_link), 0.0);
        let pcm = outputs.decoded(0);
        player.preload_cached(next, Some(next_link.clone()));
        let waiting = outputs.decoded(1);
        let mut heard = quantum(&pcm);
        assert!(outputs.asked(0).is_empty() && outputs.asked(1).is_empty());
        player.pause();
        wait_until(|| outputs.asked(1) == [Some(false)]);
        assert_eq!(outputs.asked(0), [Some(false)]);
        assert_eq!(player.snapshot().state, PlaybackState::Paused);
        assert_eq!(read_frame(&pcm), 1024);
        player.resume();
        wait_until(|| outputs.asked(1) == [Some(false), Some(true)]);
        assert_eq!(outputs.asked(0), [Some(false), Some(true)]);
        heard.extend(quantum(&pcm));
        for (frame, sample) in heard.iter().enumerate() {
            assert_eq!(*sample, f32::from(ramp(frame as u32)) / 32_768.0);
        }
        // Over, it sleeps too, and playing from an earlier place wakes it.
        wait_until(|| {
            quantum(&pcm);
            player.snapshot().state == PlaybackState::Ended && outputs.asked(0).len() == 3
        });
        player.seek(0.5);
        wait_until(|| outputs.asked(0).len() == 4);
        assert_eq!(outputs.asked(0)[2..], [Some(false), Some(true)]);
        assert_eq!(
            quantum(&pcm)[0],
            f32::from(ramp(24_000)) / 32_768.0,
            "exactly where the seek asked"
        );
        // The preloaded track is woken before it plays.
        player.pause();
        wait_until(|| outputs.asked(1).last() == Some(&Some(false)));
        player.play_cached(next, Some(next_link), 0.0);
        wait_until(|| quantum(&waiting).iter().any(|sample| *sample != 0.0));
        assert_eq!(outputs.asked(1).last(), Some(&Some(true)));
    }

    #[test]
    fn pause_and_resume_toggle_immediately_while_loading_without_stacking() {
        let (mut player, _commands) = Player::test_paused(180, 0.0);
        player.play("https://audio.example.test/track.mp3".into(), 180, 0.0);
        assert_eq!(player.snapshot().state, PlaybackState::Loading);
        assert!(!player.control.paused.load(Ordering::Acquire));

        // Even before the audio controller finishes starting the track,
        // pause/resume immediately updates state so repeated clicks toggle
        // cleanly instead of queuing multiple pauses.
        player.pause();
        assert_eq!(player.snapshot().state, PlaybackState::Paused);
        assert!(player.control.paused.load(Ordering::Acquire));

        player.resume();
        assert_eq!(player.snapshot().state, PlaybackState::Loading);
        assert!(!player.control.paused.load(Ordering::Acquire));

        // Repeated pauses followed by a single resume always leave the latest intent active.
        player.pause();
        player.pause();
        player.pause();
        assert_eq!(player.snapshot().state, PlaybackState::Paused);
        player.resume();
        assert_eq!(player.snapshot().state, PlaybackState::Loading);
        assert!(!player.control.paused.load(Ordering::Acquire));
    }

    /// The sound server restarts, or headphones go: the track goes on where
    /// it was, on a new output, as often as that happens.
    #[test]
    fn a_lost_output_is_opened_again_and_the_track_goes_on() {
        let directory = CacheDirectory::new();
        let outputs = Outputs::default();
        let mut player = outputs.player(None);
        let (key, link) = long_local_track(&directory, 1, 8, |_| 8_192);
        player.play_cached(key, Some(link), 0.0);
        let pcm = outputs.decoded(0);
        for lost in 1..=4 {
            for _ in 0..70 {
                quantum(&pcm);
            }
            more_looks(&player);
            let place = read_frame(&pcm);
            // It takes a moment to come back.
            outputs.failures.store(2, Ordering::Release);
            pcm.device_failed.store(true, Ordering::Release);
            wait_until(|| outputs.count() == lost + 1);
            more_looks(&player);
            assert_eq!(player.snapshot().state, PlaybackState::Playing);
            assert_eq!(read_frame(&pcm), place);
        }
    }
}
