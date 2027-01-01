//! Volume normalization: every track plays at about the same loudness.
//!
//! The level is one number per track, known before (or within the first two
//! seconds of) playback and fixed for the rest of it: a measurement made on
//! the fly while the track played changed the level in the middle of it.
//!
//! * A track measured before plays at its level from its first sample: the
//!   measurements are kept on disk (`levels.json` in the cache folder, by a
//!   hash of the track, no IDs).
//! * A track never measured starts at once at a careful level (`FALLBACK_DB`,
//!   turned down as most tracks are loud, never up). Meanwhile a few 256 KiB
//!   pieces of its file, from the middle first, are fetched three at a time
//!   (they are the same chunks the player stores anyway) and decoded; each
//!   one refines the level, eased over a fraction of a second, but only during
//!   the first two seconds of playback (`FREEZE_SECONDS`) and only by 1 dB or
//!   more. After that the level stays put whatever comes later.
//!   A FLAC's pieces come from the same track's MP3 instead, not kept: a
//!   piece of it is worth four of the FLAC's, and it is as loud.
//! * Once the whole file is in the audio cache it is measured whole, and that
//!   exact level is stored for the next time, for every format of the track.
//!
//! Loudness is ITU-R BS.1770-4 / EBU R128 integrated loudness (K-weighting,
//! 400 ms blocks every 100 ms, absolute and relative gates), own code.
use crate::{
    audio::audio_cache::{CacheKey, MEDIA_CHUNK, MediaStore},
    audio::media_decoder::{Cancellation, ChunkReader},
    audio::quality::Format,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// The loudness every track is brought to, as Spotify's and YouTube's.
pub const TARGET_LUFS: f64 = -14.0;
/// A track not measured yet: most are mastered loud (about −8 LUFS), so it
/// is turned down; a quiet one just plays a little quieter until measured.
pub const FALLBACK_DB: f64 = -6.0;
/// A quiet track is turned up at most this much, and only as far as its peak
/// stays under `CEILING_DB`.
const MAX_BOOST_DB: f64 = 9.0;
const CEILING_DB: f64 = -1.0;
/// Refinements smaller than this are not worth an audible change.
const MIN_CHANGE_DB: f64 = 1.0;
/// Playback time after which a track's level no longer changes.
pub const FREEZE_SECONDS: f64 = 2.0;
/// The level eases to a refined value with this time constant.
pub const EASE_SECONDS: f64 = 0.1;
/// Waiting longer than this for the first chunk means a slow network: the
/// pieces would compete with the track's own start, so none are fetched.
const START_WAIT: Duration = Duration::from_millis(2500);
/// Where the pieces come from, as parts of the file: the middle first, as
/// it shows a track's loudness best.
const PLACES: [f64; 6] = [0.5, 0.3, 0.7, 0.15, 0.85, 0.4];
const PARALLEL: usize = 3;
/// Leading PCM of a piece left out: the filters settle and the MP3 bit
/// reservoir of its first frames is missing.
const PIECE_SKIP_FRAMES: usize = 4800;
const RATE: usize = 48_000;
const SUBBLOCK: usize = RATE / 10;
/// Most levels kept on disk; the oldest go first.
const MAX_LEVELS: usize = 20_000;
const MAX_FILE: u64 = 4 * 1024 * 1024;

pub fn db_to_gain(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

/// The gain in dB that brings a track of `lufs` (None: silence) with a peak
/// of `peak_db` to the target: down as far as needed, up within the limits.
pub fn gain_db(lufs: Option<f64>, peak_db: f64) -> f64 {
    let Some(lufs) = lufs.filter(|lufs| lufs.is_finite()) else {
        return 0.0;
    };
    let wanted = TARGET_LUFS - lufs;
    if wanted <= 0.0 {
        wanted
    } else {
        wanted
            .min(MAX_BOOST_DB)
            .min((CEILING_DB - peak_db).max(0.0))
    }
}

/// The level of the track a stream plays, read by the audio callback: it
/// eases `current` toward `target` until `frozen`, then keeps it. Atomics
/// only, so the callback neither locks nor waits.
pub struct TrackGain {
    target: AtomicU32,
    current: AtomicU32,
    frozen: AtomicBool,
}
impl Default for TrackGain {
    fn default() -> Self {
        Self::unity()
    }
}
impl TrackGain {
    pub fn new(gain_db: f64) -> Self {
        let gain = db_to_gain(gain_db).to_bits();
        Self {
            target: AtomicU32::new(gain),
            current: AtomicU32::new(gain),
            frozen: AtomicBool::new(false),
        }
    }
    pub fn unity() -> Self {
        Self::new(0.0)
    }
    /// Moves the level to `gain_db`, unless the track has played past its
    /// first seconds or the change is too small to be worth hearing.
    pub fn refine(&self, gain_db: f64) -> bool {
        if self.frozen.load(Ordering::Acquire) || !gain_db.is_finite() {
            return false;
        }
        let target = f64::from(f32::from_bits(self.target.load(Ordering::Relaxed)));
        if (20.0 * target.max(1e-6).log10() - gain_db).abs() < MIN_CHANGE_DB {
            return false;
        }
        self.target
            .store(db_to_gain(gain_db).to_bits(), Ordering::Relaxed);
        true
    }
    /// For the audio callback: the level now and the one it eases to.
    pub fn load(&self) -> (f32, f32) {
        (
            f32::from_bits(self.current.load(Ordering::Relaxed)),
            f32::from_bits(self.target.load(Ordering::Relaxed)),
        )
    }
    /// For the audio callback, after a quantum: where the level got, and
    /// whether the track has played long enough to keep it.
    pub fn store(&self, current: f32, freeze: bool) {
        self.current.store(current.to_bits(), Ordering::Relaxed);
        if freeze {
            self.frozen.store(true, Ordering::Release);
        }
    }
    pub fn target_db(&self) -> f64 {
        20.0 * f64::from(f32::from_bits(self.target.load(Ordering::Relaxed))).log10()
    }
    #[cfg(any(test, feature = "testing"))]
    pub fn frozen(&self) -> bool {
        self.frozen.load(Ordering::Acquire)
    }
}

/// K-weighting filters for one channel at 48 kHz (BS.1770-4 coefficients).
#[derive(Clone, Copy, Default)]
struct KWeight {
    shelf: [f64; 4],
    high: [f64; 4],
}
impl KWeight {
    fn process(&mut self, x: f64) -> f64 {
        let y = biquad(
            &mut self.shelf,
            x,
            [
                1.535_124_859_586_97,
                -2.691_696_189_406_38,
                1.198_392_810_852_85,
            ],
            [-1.690_659_293_182_41, 0.732_480_774_215_85],
        );
        biquad(
            &mut self.high,
            y,
            [1.0, -2.0, 1.0],
            [-1.990_047_454_833_98, 0.990_072_250_366_21],
        )
    }
}
fn biquad(state: &mut [f64; 4], x: f64, b: [f64; 3], a: [f64; 2]) -> f64 {
    let [x1, x2, y1, y2] = *state;
    let y = b[0] * x + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
    let _ = y2;
    *state = [x, x1, y, y1];
    y
}

/// The 100 ms energies and the peak of the audio measured so far, in runs:
/// a run is one continuous stretch (a piece, or the whole file), and a
/// 400 ms block never spans two runs.
#[derive(Default)]
pub struct Meter {
    blocks: Vec<f64>,
    peak: f32,
}
/// One continuous stretch being measured.
pub struct Run<'a> {
    meter: &'a mut Meter,
    filters: [KWeight; 2],
    skip: usize,
    sum: f64,
    frames: usize,
    subblocks: [f64; 3],
    seen: usize,
}
impl Meter {
    /// Starts a stretch whose first `skip` frames only settle the filters.
    pub fn run(&mut self, skip: usize) -> Run<'_> {
        Run {
            meter: self,
            filters: [KWeight::default(); 2],
            skip,
            sum: 0.0,
            frames: 0,
            subblocks: [0.0; 3],
            seen: 0,
        }
    }
    /// Gated integrated loudness in LUFS; None for silence or nothing.
    pub fn loudness(&self) -> Option<f64> {
        let absolute = 10f64.powf((-70.0 + 0.691) / 10.0);
        let loud: Vec<f64> = self
            .blocks
            .iter()
            .copied()
            .filter(|energy| *energy > absolute)
            .collect();
        if loud.is_empty() {
            return None;
        }
        let relative = loud.iter().sum::<f64>() / loud.len() as f64 / 10.0;
        let gated: Vec<f64> = loud.into_iter().filter(|e| *e > relative).collect();
        let mean = gated.iter().sum::<f64>() / gated.len().max(1) as f64;
        (mean > 0.0).then(|| -0.691 + 10.0 * mean.log10())
    }
    pub fn peak_db(&self) -> f64 {
        20.0 * f64::from(self.peak.max(1e-6)).log10()
    }
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}
impl Run<'_> {
    /// Adds 48 kHz stereo interleaved samples.
    pub fn add(&mut self, pcm: &[f32]) {
        for frame in pcm.as_chunks::<2>().0 {
            let left = self.filters[0].process(f64::from(frame[0]));
            let right = self.filters[1].process(f64::from(frame[1]));
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            self.meter.peak = self.meter.peak.max(frame[0].abs()).max(frame[1].abs());
            self.sum += left * left + right * right;
            self.frames += 1;
            if self.frames == SUBBLOCK {
                let energy = self.sum / SUBBLOCK as f64;
                if self.seen >= 3 {
                    let block = (self.subblocks.iter().sum::<f64>() + energy) / 4.0;
                    self.meter.blocks.push(block);
                }
                self.subblocks = [self.subblocks[1], self.subblocks[2], energy];
                self.seen += 1;
                self.sum = 0.0;
                self.frames = 0;
            }
        }
    }
}

/// A measured level, kept on disk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub lufs: Option<f64>,
    pub peak_db: f64,
    /// Measured on the whole file, not estimated from pieces.
    pub exact: bool,
}
impl Level {
    pub fn gain_db(&self) -> f64 {
        gain_db(self.lufs, self.peak_db)
    }
    fn of(meter: &Meter, exact: bool) -> Option<Self> {
        (!meter.is_empty()).then(|| Self {
            lufs: meter.loudness(),
            peak_db: meter.peak_db(),
            exact,
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    format_version: u32,
    /// Track hash → [loudness (or null), peak dB, exact (0/1), order].
    levels: HashMap<String, (Option<f32>, f32, u8, u64)>,
}

/// The levels measured so far, loaded from disk on first use (on the audio
/// controller thread, never the interface).
pub struct Levels {
    path: Option<PathBuf>,
    inner: Mutex<Option<Stored>>,
}
impl Levels {
    pub fn user() -> Self {
        #[cfg(any(test, feature = "testing"))]
        let path = None;
        #[cfg(not(any(test, feature = "testing")))]
        let path = crate::audio::audio_cache::root_path()
            .ok()
            .and_then(|root| Some(root.parent()?.join("loudness").join("levels.json")));
        Self {
            path,
            inner: Mutex::new(None),
        }
    }
    #[cfg(any(test, feature = "testing"))]
    pub fn at(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            inner: Mutex::new(None),
        }
    }
    fn with<T>(&self, use_it: impl FnOnce(&mut Stored) -> T) -> Option<T> {
        let mut inner = self.inner.lock().ok()?;
        let stored = inner.get_or_insert_with(|| {
            self.path
                .as_ref()
                .and_then(|path| {
                    crate::storage::library_cache::load_private_bytes(path, MAX_FILE).ok()
                })
                .flatten()
                .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
                .filter(|stored| stored.format_version == 1)
                .unwrap_or(Stored {
                    format_version: 1,
                    levels: HashMap::new(),
                })
        });
        Some(use_it(stored))
    }
    pub fn get(&self, key: CacheKey) -> Option<Level> {
        self.get_id(&key.loudness_id().ok()?)
    }
    /// A local file's level, kept by `file_id`.
    pub fn get_file(&self, id: &str) -> Option<Level> {
        self.get_id(id)
    }
    fn get_id(&self, id: &str) -> Option<Level> {
        self.with(|stored| {
            stored.levels.get(id).map(|(lufs, peak, exact, _)| Level {
                lufs: lufs.map(f64::from),
                peak_db: f64::from(*peak),
                exact: *exact == 1,
            })
        })
        .flatten()
    }
    /// Keeps `level` and writes the file (never an estimate over an exact one).
    pub fn put(&self, key: CacheKey, level: Level) {
        if let Ok(id) = key.loudness_id() {
            self.put_id(id, level);
        }
    }
    pub fn put_file(&self, id: String, level: Level) {
        self.put_id(id, level);
    }
    fn put_id(&self, id: String, level: Level) {
        let bytes = self.with(|stored| {
            if !level.exact
                && stored
                    .levels
                    .get(&id)
                    .is_some_and(|(_, _, exact, _)| *exact == 1)
            {
                return None;
            }
            let order = stored
                .levels
                .values()
                .map(|(_, _, _, order)| *order)
                .max()
                .map_or(0, |order| order + 1);
            stored.levels.insert(
                id,
                (
                    level.lufs.map(|lufs| lufs as f32),
                    level.peak_db as f32,
                    u8::from(level.exact),
                    order,
                ),
            );
            if stored.levels.len() > MAX_LEVELS {
                let mut orders: Vec<u64> = stored.levels.values().map(|v| v.3).collect();
                orders.sort_unstable();
                let cut = orders[stored.levels.len() - MAX_LEVELS];
                stored.levels.retain(|_, value| value.3 >= cut);
            }
            serde_json::to_vec(stored).ok()
        });
        if let (Some(Some(bytes)), Some(path)) = (bytes, &self.path)
            && crate::storage::library_cache::save_private_bytes(path, &bytes, MAX_FILE).is_err()
        {
            crate::diagnostics::event("loudness", "save failed");
        }
    }
}

/// A track's measurement in the background; dropping it stops it without
/// waiting, so the next track never waits for it.
pub struct Job {
    cancellation: Cancellation,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}
/// A local file's id among the levels: a hash of its path, size and
/// modification time, so a changed file is measured again; the path itself
/// is never kept.
pub fn file_id(path: &std::path::Path) -> Option<String> {
    use sha2::Digest;
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let mut hash = sha2::Sha256::new();
    hash.update(b"vk-fast-loudness-file-v1");
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update(meta.len().to_le_bytes());
    hash.update(modified.as_nanos().to_le_bytes());
    let digest = hash.finalize();
    Some(
        digest
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

impl Job {
    /// Measures a local file whole, straight from the disk, and refines
    /// `gain` with what it finds; nothing to do once its level is known.
    pub fn start_file(
        levels: Arc<Levels>,
        id: String,
        path: PathBuf,
        gain: Arc<TrackGain>,
    ) -> Option<Self> {
        if levels.get_file(&id).is_some_and(|level| level.exact) {
            return None;
        }
        let cancellation = Cancellation::default();
        let canceled = cancellation.clone();
        thread::Builder::new()
            .name("vk-loudness".into())
            .spawn(move || {
                let started = Instant::now();
                let mut meter = Meter::default();
                let result = {
                    let mut run = meter.run(0);
                    crate::audio::media_decoder::decode_file(&path, &canceled, |pcm| run.add(pcm))
                };
                match result {
                    Ok(()) => {
                        if let Some(level) = Level::of(&meter, true) {
                            let refined = gain.refine(level.gain_db());
                            levels.put_file(id, level);
                            crate::diagnostics::event(
                                "loudness",
                                &format!(
                                    "local file lufs={:.1} gain_db={:.1} applied={refined} ms={}",
                                    level.lufs.unwrap_or(-99.0),
                                    level.gain_db(),
                                    started.elapsed().as_millis()
                                ),
                            );
                        }
                    }
                    Err(_) if canceled.is_canceled() => {}
                    Err(error) => crate::diagnostics::event(
                        "loudness",
                        &format!("local file failed kind={:?}", error.kind()),
                    ),
                }
            })
            .ok()?;
        Some(Self { cancellation })
    }

    /// Measures the track `store` keeps (fetching from `url` what it lacks,
    /// or pieces of its MP3 from `twin`) and refines `gain` with what it
    /// finds. Nothing to do for a track whose exact level is known.
    pub fn start(
        levels: Arc<Levels>,
        key: CacheKey,
        url: Option<Zeroizing<String>>,
        twin: Option<Zeroizing<String>>,
        store: MediaStore,
        gain: Arc<TrackGain>,
    ) -> Option<Self> {
        let known = levels.get(key);
        if known.is_some_and(|level| level.exact) {
            return None;
        }
        let cancellation = Cancellation::default();
        let canceled = cancellation.clone();
        thread::Builder::new()
            .name("vk-loudness".into())
            .spawn(move || {
                let pieces = match key.format {
                    Format::Mp3 => Some(Pieces::Mp3(url, Some(&store))),
                    Format::Aac | Format::AacLow => Some(Pieces::Mp4(url, &store)),
                    Format::Flac => twin.map(|twin| Pieces::Mp3(Some(twin), None)),
                };
                // An estimate from before needs no second one.
                let pieces = pieces.filter(|_| known.is_none());
                measure(&levels, key, pieces.as_ref(), &store, &gain, &canceled);
            })
            .ok()?;
        Some(Self { cancellation })
    }
}

/// Where the pieces to estimate a track by come from: a link, and the store
/// its chunks are in and go to.
enum Pieces<'a> {
    /// An MP3; without a store, the one of a track that plays as FLAC.
    Mp3(Option<Zeroizing<String>>, Option<&'a MediaStore>),
    Mp4(Option<Zeroizing<String>>, &'a MediaStore),
}
impl Pieces<'_> {
    fn reader(&self, canceled: &Cancellation) -> std::io::Result<ChunkReader> {
        let (Self::Mp3(url, _) | Self::Mp4(url, _)) = self;
        ChunkReader::new(url.as_deref().map(String::as_str), canceled)
    }
    /// Its file's size, when the playing one, `total` long, is another.
    fn total(&self, total: u64, canceled: &Cancellation) -> std::io::Result<u64> {
        match self {
            Self::Mp3(_, None) => self.reader(canceled)?.size(),
            _ => Ok(total),
        }
    }
    /// The sound of chunk `index` of its file, `total` bytes long.
    fn decode(
        &self,
        reader: &mut ChunkReader,
        total: u64,
        index: u64,
        canceled: &Cancellation,
    ) -> std::io::Result<Vec<f32>> {
        use crate::audio::media_decoder::{decode_mp4_part, decode_part};
        match self {
            Self::Mp3(_, store) => decode_part(&reader.read(*store, total, index)?, canceled),
            Self::Mp4(_, store) => {
                let head = reader.read(Some(store), total, 0)?;
                let bytes = reader.read(Some(store), total, index)?;
                decode_mp4_part(&head, index * MEDIA_CHUNK, &bytes, canceled)
            }
        }
    }
}

fn measure(
    levels: &Levels,
    key: CacheKey,
    pieces: Option<&Pieces<'_>>,
    store: &MediaStore,
    gain: &TrackGain,
    canceled: &Cancellation,
) {
    let started = Instant::now();
    if let Some(pieces) = pieces {
        let total = store.complete().or_else(|| {
            // The first chunk arriving tells the size; waiting long for it
            // means the network is slow, and pieces would only slow the start.
            while started.elapsed() < START_WAIT && !canceled.is_canceled() {
                if let Some(total) = store.total() {
                    return Some(total);
                }
                thread::sleep(Duration::from_millis(25));
            }
            None
        });
        match total {
            Some(total) => {
                if let Ok(total) = pieces.total(total, canceled)
                    && let Some(level) = sample(pieces, total, gain, canceled, started)
                    && !canceled.is_canceled()
                {
                    levels.put(key, level);
                }
            }
            None if !canceled.is_canceled() => {
                crate::diagnostics::event("loudness", "pieces skipped (slow start)");
            }
            None => {}
        }
    }
    // The player downloads the whole file meanwhile; measured whole, its
    // exact level is kept for the next time.
    while !canceled.is_canceled() {
        if store.complete().is_some() {
            let begun = Instant::now();
            let mut meter = Meter::default();
            let result = {
                let mut run = meter.run(0);
                crate::audio::media_decoder::decode_stored(store, canceled, |pcm| run.add(pcm))
            };
            match result {
                Ok(()) => {
                    if let Some(level) = Level::of(&meter, true) {
                        let refined = gain.refine(level.gain_db());
                        levels.put(key, level);
                        crate::diagnostics::event(
                            "loudness",
                            &format!(
                                "exact lufs={:.1} gain_db={:.1} applied={refined} ms={}",
                                level.lufs.unwrap_or(-99.0),
                                level.gain_db(),
                                begun.elapsed().as_millis()
                            ),
                        );
                    }
                }
                Err(_) if canceled.is_canceled() => {}
                Err(error) => crate::diagnostics::event(
                    "loudness",
                    &format!("exact failed kind={:?}", error.kind()),
                ),
            }
            return;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

/// The chunk indices to measure: the places, each once, without the first
/// chunk (tags, the track's quiet start) when there are others.
fn pieces(total: u64) -> Vec<u64> {
    let chunks = total.div_ceil(MEDIA_CHUNK).max(1);
    let mut indices = Vec::new();
    for place in PLACES {
        let index = ((total as f64 * place) as u64 / MEDIA_CHUNK).min(chunks - 1);
        let index = if index == 0 && chunks > 1 { 1 } else { index };
        if !indices.contains(&index) {
            indices.push(index);
        }
    }
    indices
}

/// The level to play after `measured` of `pieces` pieces, which together
/// ask for `wanted_db`. The first pieces may all be quiet parts of a loud
/// track: until most of them are in, the level only goes down from
/// `start_db`, so a track is never loud for a moment and then turned down.
fn piece_gain_db(wanted_db: f64, start_db: f64, measured: usize, pieces: usize) -> f64 {
    if measured >= pieces.div_ceil(2).max(1) {
        wanted_db
    } else {
        wanted_db.min(start_db)
    }
}

/// Fetches and measures the pieces, refining `gain` after each one.
fn sample(
    source: &Pieces<'_>,
    total: u64,
    gain: &TrackGain,
    canceled: &Cancellation,
    started: Instant,
) -> Option<Level> {
    let indices = pieces(total);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (sender, receiver) = mpsc::channel();
    let mut meter = Meter::default();
    let mut measured = 0;
    let mut refined = 0;
    let start_db = gain.target_db();
    let step = |level: &Level, measured: usize, refined: &mut usize| {
        let wanted = piece_gain_db(level.gain_db(), start_db, measured, indices.len());
        if gain.refine(wanted) {
            *refined += 1;
            crate::diagnostics::event(
                "loudness",
                &format!("step pieces={measured} gain_db={wanted:.1}"),
            );
        }
    };
    thread::scope(|scope| {
        for _ in 0..PARALLEL.min(indices.len()) {
            let sender = sender.clone();
            let (next, indices) = (&next, &indices);
            scope.spawn(move || {
                let Ok(mut reader) = source.reader(canceled) else {
                    return;
                };
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(index) = indices.get(at) else {
                        break;
                    };
                    if canceled.is_canceled() {
                        break;
                    }
                    let pcm = source.decode(&mut reader, total, *index, canceled);
                    if sender.send(pcm).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        for pcm in receiver {
            let Ok(pcm) = pcm else {
                continue;
            };
            meter.run(PIECE_SKIP_FRAMES).add(&pcm);
            measured += 1;
            if let Some(level) = Level::of(&meter, false) {
                step(&level, measured, &mut refined);
            }
        }
    });
    let level = Level::of(&meter, false)?;
    crate::diagnostics::event(
        "loudness",
        &format!(
            "estimate pieces={measured}/{} lufs={:.1} gain_db={:.1} changes={refined} ms={}",
            indices.len(),
            level.lufs.unwrap_or(-99.0),
            level.gain_db(),
            started.elapsed().as_millis()
        ),
    );
    Some(level)
}

/// Where the first whole MP3 frame starts in `bytes` cut from the middle of
/// a file: a Layer III header followed by three more where its length says.
pub fn first_frame(bytes: &[u8]) -> Option<usize> {
    (0..bytes.len().saturating_sub(4)).find(|&start| {
        let Some(first) = frame(&bytes[start..]) else {
            return false;
        };
        let mut at = start + first.length;
        for _ in 0..3 {
            match bytes.get(at..).and_then(frame) {
                Some(next) if next.kind == first.kind => at += next.length,
                _ => return false,
            }
        }
        true
    })
}
/// An MP3 frame, as its header describes it.
pub struct Frame {
    /// Its size in bytes, padding included.
    pub length: usize,
    /// Version and sample rate bits: the same along one stream.
    pub kind: (u8, u8),
    /// Its sample rate, and its size without rounding times that rate.
    pub hz: usize,
    pub bits: usize,
    /// Samples it plays per channel.
    pub samples: usize,
}
/// The Layer III frame whose header `bytes` start with.
pub fn frame(bytes: &[u8]) -> Option<Frame> {
    let [a, b, c, ..] = *bytes else {
        return None;
    };
    if a != 0xff || b & 0xe0 != 0xe0 {
        return None;
    }
    let version = (b >> 3) & 3;
    let layer = (b >> 1) & 3;
    let bitrate = usize::from(c >> 4);
    let rate = usize::from((c >> 2) & 3);
    if version == 1 || layer != 1 || bitrate == 0 || bitrate == 15 || rate == 3 {
        return None;
    }
    const MPEG1: [usize; 15] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const MPEG2: [usize; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let (kbps, hz, factor) = match version {
        3 => (MPEG1[bitrate], [44_100, 48_000, 32_000][rate], 144_000),
        2 => (MPEG2[bitrate], [22_050, 24_000, 16_000][rate], 72_000),
        _ => (MPEG2[bitrate], [11_025, 12_000, 8_000][rate], 72_000),
    };
    let padding = usize::from((c >> 1) & 1);
    Some(Frame {
        length: factor * kbps / hz + padding,
        kind: (version, rate as u8),
        hz,
        bits: factor * kbps,
        samples: if version == 3 { 1152 } else { 576 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amplitude: f32, seconds: f32) -> Vec<f32> {
        let frames = (seconds * RATE as f32) as usize;
        (0..frames)
            .flat_map(|i| {
                let value = amplitude
                    * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / RATE as f32).sin();
                [value, value]
            })
            .collect()
    }

    #[test]
    fn a_stereo_tone_at_minus_23_dbfs_measures_minus_23_lufs() {
        // EBU Tech 3341, test 1.
        let mut meter = Meter::default();
        meter.run(0).add(&sine(db_to_gain(-23.0), 20.0));
        let lufs = meter.loudness().unwrap();
        assert!((lufs + 23.0).abs() < 0.1, "{lufs}");
        assert!((meter.peak_db() + 23.0).abs() < 0.1);
    }

    #[test]
    fn silence_is_gated_out_and_pieces_add_up() {
        let mut meter = Meter::default();
        meter.run(0).add(&vec![0.0; RATE * 2 * 5]);
        assert_eq!(meter.loudness(), None);
        meter.run(0).add(&sine(db_to_gain(-20.0), 5.0));
        meter
            .run(PIECE_SKIP_FRAMES)
            .add(&sine(db_to_gain(-20.0), 5.0));
        let lufs = meter.loudness().unwrap();
        assert!((lufs + 20.0).abs() < 0.1, "{lufs}");
    }

    #[test]
    fn loud_tracks_go_down_and_quiet_ones_up_only_within_their_peak() {
        assert!((gain_db(Some(-8.0), -0.1) + 6.0).abs() < 1e-9);
        assert!((gain_db(Some(-20.0), -10.0) - 6.0).abs() < 1e-9);
        assert!((gain_db(Some(-20.0), -3.0) - 2.0).abs() < 1e-9);
        assert!((gain_db(Some(-40.0), -20.0) - MAX_BOOST_DB).abs() < 1e-9);
        assert_eq!(gain_db(Some(-20.0), 0.5), 0.0);
        assert_eq!(gain_db(None, -90.0), 0.0);
    }

    #[test]
    fn refinements_under_a_decibel_or_after_the_first_seconds_are_ignored() {
        let gain = TrackGain::new(FALLBACK_DB);
        assert!(!gain.refine(FALLBACK_DB + 0.5));
        assert!(gain.refine(-2.0));
        assert!((gain.target_db() + 2.0).abs() < 1e-4);
        let (current, target) = gain.load();
        assert!(current < target, "The level eases, it does not jump");
        gain.store(target, true);
        assert!(gain.frozen());
        assert!(!gain.refine(-9.0));
        assert!((gain.target_db() + 2.0).abs() < 1e-4);
    }

    #[test]
    fn early_pieces_only_turn_a_track_down() {
        // One or two quiet pieces of six would boost the track: not yet.
        assert_eq!(piece_gain_db(9.0, FALLBACK_DB, 1, 6), FALLBACK_DB);
        assert_eq!(piece_gain_db(4.0, FALLBACK_DB, 2, 6), FALLBACK_DB);
        // Turning down is never held back.
        assert_eq!(piece_gain_db(-9.0, FALLBACK_DB, 1, 6), -9.0);
        // With half of them in, a quiet track gets its boost.
        assert_eq!(piece_gain_db(4.0, FALLBACK_DB, 3, 6), 4.0);
        assert_eq!(piece_gain_db(4.0, FALLBACK_DB, 1, 1), 4.0);
    }

    #[test]
    fn pieces_start_in_the_middle_skip_the_first_chunk_and_never_repeat() {
        let total = 40 * MEDIA_CHUNK;
        let indices = pieces(total);
        assert_eq!(indices[0], 20);
        assert_eq!(indices.len(), PLACES.len());
        assert!(!indices.contains(&0));
        assert_eq!(pieces(MEDIA_CHUNK / 2), [0]);
        let small = pieces(2 * MEDIA_CHUNK);
        assert_eq!(small, [1]);
    }

    #[test]
    fn the_first_whole_frame_is_found_after_garbage() {
        // MPEG-1 Layer III, 128 kbit/s, 44.1 kHz, no padding: 417 bytes.
        let header = [0xff, 0xfb, 0x90, 0x00];
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&header);
        let mut bytes = vec![0x12, 0xff, 0xfb, 0x90, 0x55, 0x00];
        for _ in 0..5 {
            bytes.extend_from_slice(&frame);
        }
        assert_eq!(first_frame(&bytes), Some(6));
        assert_eq!(first_frame(&bytes[..6 + 417 * 2]), None);
        assert_eq!(first_frame(&[0u8; 2000]), None);
    }

    /// A 16-bit stereo WAV file of `pcm` at the meter's rate.
    fn wav(pcm: &[f32]) -> Vec<u8> {
        let data: Vec<u8> = pcm
            .iter()
            .flat_map(|sample| ((sample * 32767.0).round() as i16).to_le_bytes())
            .collect();
        let mut out = b"RIFF".to_vec();
        out.extend((36 + data.len() as u32).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes()); // PCM
        out.extend(2u16.to_le_bytes());
        out.extend((RATE as u32).to_le_bytes());
        out.extend((RATE as u32 * 4).to_le_bytes());
        out.extend(4u16.to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn a_local_file_is_measured_whole_and_kept_by_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("tone.wav");
        std::fs::write(&file, wav(&sine(db_to_gain(-23.0), 6.0))).unwrap();
        let levels = Arc::new(Levels::at(directory.path().join("loudness/levels.json")));
        let id = file_id(&file).unwrap();
        let gain = Arc::new(TrackGain::new(FALLBACK_DB));
        let job = Job::start_file(levels.clone(), id.clone(), file.clone(), gain.clone());
        assert!(job.is_some());
        let started = Instant::now();
        // Known at once, and written down a moment later.
        let kept = directory.path().join("loudness/levels.json");
        while levels.get_file(&id).is_none() || !kept.exists() {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "Never measured"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let level = levels.get_file(&id).unwrap();
        assert!(level.exact);
        assert!((level.lufs.unwrap() + 23.0).abs() < 0.2, "{level:?}");
        // The quiet tone is turned up as far as the rules allow.
        assert!((gain.target_db() - level.gain_db()).abs() < 1e-6);
        assert!(gain.target_db() > 0.0);
        // Known exactly: no second measurement.
        assert!(Job::start_file(levels.clone(), id.clone(), file.clone(), gain).is_none());
        // The path is never kept, and a changed file is measured anew.
        let text = std::fs::read_to_string(kept).unwrap();
        assert!(!text.contains("tone"));
        std::fs::write(&file, wav(&sine(db_to_gain(-10.0), 3.0))).unwrap();
        assert_ne!(file_id(&file), Some(id));
    }

    #[test]
    fn levels_are_kept_and_an_estimate_never_replaces_an_exact_level() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("loudness/levels.json");
        let key = CacheKey {
            account_id: 1,
            owner_id: 2,
            track_id: 3,
            duration: 180,
            format: Format::Mp3,
        };
        let exact = Level {
            lufs: Some(-9.0),
            peak_db: -0.2,
            exact: true,
        };
        Levels::at(path.clone()).put(key, exact);
        let levels = Levels::at(path.clone());
        assert_eq!(
            levels.get(key),
            Some(Level {
                lufs: Some(-9.0),
                peak_db: -0.2f32 as f64,
                exact: true
            })
        );
        levels.put(
            key,
            Level {
                lufs: Some(-12.0),
                peak_db: -1.0,
                exact: false,
            },
        );
        assert_eq!(levels.get(key).unwrap().lufs, Some(-9.0));
        // Kept by a hash of the track, not by its IDs.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&key.loudness_id().unwrap()));
    }

    #[test]
    fn a_track_kept_whole_is_estimated_then_measured_exactly_from_disk() {
        let directory = tempfile::tempdir().unwrap();
        let cache = crate::audio::audio_cache::AudioCache::test_at(
            directory.path().join("audio"),
            64 << 20,
        )
        .unwrap();
        let key = CacheKey {
            account_id: 1,
            owner_id: 2,
            track_id: 3,
            duration: 80,
            format: Format::Mp3,
        };
        let store = MediaStore::new(cache, key);
        let bytes = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/audio/tone.mp3"),
        )
        .unwrap()
        .repeat(8);
        let total = bytes.len() as u64;
        for (index, chunk) in bytes.chunks(MEDIA_CHUNK as usize).enumerate() {
            assert!(store.write(total, index as u64, chunk));
        }
        assert_eq!(store.complete(), Some(total));
        let levels = Arc::new(Levels::at(directory.path().join("levels.json")));
        let gain = Arc::new(TrackGain::new(FALLBACK_DB));
        let job = Job::start(levels.clone(), key, None, None, store.clone(), gain.clone()).unwrap();
        let started = Instant::now();
        let level = loop {
            if let Some(level) = levels.get(key).filter(|level| level.exact) {
                break level;
            }
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "Never measured"
            );
            thread::sleep(Duration::from_millis(20));
        };
        drop(job);
        assert!((gain.target_db() - level.gain_db()).abs() < MIN_CHANGE_DB);
        // Known exactly, a track is not measured again.
        assert!(Job::start(levels, key, None, None, store, gain).is_none());
    }

    #[test]
    fn pieces_of_an_mp4_are_read_through_its_index_and_a_flac_needs_its_mp3() {
        let directory = tempfile::tempdir().unwrap();
        let cache = crate::audio::audio_cache::AudioCache::test_at(
            directory.path().join("audio"),
            64 * 1024 * 1024,
        )
        .unwrap();
        let key = CacheKey {
            account_id: 1,
            owner_id: 2,
            track_id: 3,
            duration: 12,
            format: Format::AacLow,
        };
        let store = MediaStore::new(cache.clone(), key);
        let file = crate::audio::media_decoder::mp4::tests::flac_mp4(8, 0);
        let total = file.len() as u64;
        for (index, chunk) in file.chunks(MEDIA_CHUNK as usize).enumerate() {
            assert!(store.write(total, index as u64, chunk));
        }
        let canceled = Cancellation::default();
        let pieces = Pieces::Mp4(None, &store);
        assert_eq!(pieces.total(total, &canceled).unwrap(), total);
        let mut reader = pieces.reader(&canceled).unwrap();
        // These parts are a little larger than a chunk, so none lies whole in
        // one: such a piece is left out, and never read as an MP3.
        assert!(pieces.decode(&mut reader, total, 3, &canceled).is_err());

        // Measured whole, it is known for the track in every format.
        let levels = Arc::new(Levels::at(directory.path().join("levels.json")));
        let flac = key.in_format(Format::Flac);
        let gain = Arc::new(TrackGain::new(FALLBACK_DB));
        measure(&levels, key, None, &store, &gain, &canceled);
        let level = levels.get(flac).expect("known by the track");
        assert!(level.exact);
        assert!(level.lufs.is_some_and(|lufs| (-14.0..-6.0).contains(&lufs)));
        let store = MediaStore::new(cache, flac);
        assert!(Job::start(levels, flac, None, None, store, gain).is_none());
    }

    #[test]
    fn a_piece_from_the_middle_of_an_mp3_measures_like_the_whole_file() {
        let bytes = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/audio/tone.mp3"),
        )
        .unwrap();
        let canceled = Cancellation::default();
        let piece = &bytes[bytes.len() / 3..bytes.len() * 2 / 3];
        let pcm = crate::audio::media_decoder::decode_part(piece, &canceled).unwrap();
        assert!(pcm.len() > RATE * 2);
        let mut part = Meter::default();
        part.run(PIECE_SKIP_FRAMES).add(&pcm);
        let whole_pcm = crate::audio::media_decoder::decode_part(&bytes, &canceled).unwrap();
        let mut whole = Meter::default();
        whole.run(0).add(&whole_pcm);
        let (part, whole) = (part.loudness().unwrap(), whole.loudness().unwrap());
        assert!((part - whole).abs() < 1.0, "{part} vs {whole}");
    }
}
