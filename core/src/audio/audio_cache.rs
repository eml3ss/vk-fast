//! Account-isolated, bounded audio cache. Each track has a folder named by a
//! hash of its identity: either the original compressed file from VK, in
//! numbered chunks (`media_*`, used for plain files such as MP3), or decoded
//! PCM ranges by frame offset (HLS). URLs and credentials are not stored.
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

use crate::audio::quality::Format;

pub const DEFAULT_LIMIT_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_CACHE_MB: u32 = 20 * 1024;
pub const MAX_LIMIT_BYTES: u64 = MAX_CACHE_MB as u64 * 1024 * 1024;
pub const BYTES_PER_FRAME: u64 = 8; // 48 kHz, stereo, little-endian f32.
const MAX_READ_FRAMES: usize = 48_000 * 30;
/// The original file is kept in chunks of this size: the same ranges the
/// player asks VK for, so each answer is stored as it arrives.
pub const MEDIA_CHUNK: u64 = 256 * 1024;
/// Larger files are not media from VK.
pub const MAX_MEDIA_BYTES: u64 = 512 * 1024 * 1024;
/// Set once the decoded PCM of earlier versions was removed: compressed files
/// take about a tenth of its room, and those tracks simply load again.
const MEDIA_FORMAT_MARKER: &str = ".media-v1";

/// Metadata duration is rounded by VK; a successful but implausibly short EOF
/// must never make a truncated track look permanently complete.
pub fn completed_duration_plausible(end_frame: u64, duration: u32) -> bool {
    end_frame > 0
        && (duration == 0 || end_frame.saturating_add(2 * 48_000) >= u64::from(duration) * 48_000)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub account_id: i64,
    pub owner_id: i64,
    pub track_id: i64,
    pub duration: u32,
    /// The file VK served: each format is a file of its own.
    pub format: Format,
}

impl CacheKey {
    /// The same track in another format.
    pub fn in_format(self, format: Format) -> Self {
        Self { format, ..self }
    }
    fn name(self) -> io::Result<String> {
        self.hashed(b"vk-fast-pcm-v1-48000-stereo-f32le")
    }
    /// The folder of the track's original file, apart from its PCM.
    fn media_name(self) -> io::Result<String> {
        self.hashed(match self.format {
            // The only one before the quality could be chosen.
            Format::Mp3 => b"vk-fast-media-v1-chunks-256k",
            Format::Flac => b"vk-fast-media-v1-chunks-256k-flac",
            Format::Aac => b"vk-fast-media-v1-chunks-256k-aac",
            Format::AacLow => b"vk-fast-media-v1-chunks-256k-aac-low",
        })
    }
    /// The track's name among the measured loudness levels: every format of
    /// it is as loud.
    pub(crate) fn loudness_id(self) -> io::Result<String> {
        Ok(self.hashed(b"vk-fast-loudness-v1")?[..16].to_owned())
    }
    fn hashed(self, domain: &[u8]) -> io::Result<String> {
        if self.account_id <= 0 || self.owner_id == 0 || self.track_id <= 0 {
            return Err(invalid());
        }
        let mut hash = Sha256::new();
        hash.update(domain);
        hash.update(self.account_id.to_le_bytes());
        hash.update(self.owner_id.to_le_bytes());
        hash.update(self.track_id.to_le_bytes());
        hash.update(self.duration.to_le_bytes());
        Ok(hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect())
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CacheStats {
    pub used_bytes: u64,
    pub limit_bytes: u64,
}

#[derive(Default)]
struct CacheIndex {
    tracks: HashMap<String, IndexedTrack>,
    total_bytes: u64,
    clock: u64,
}
impl CacheIndex {
    fn from_scanned(tracks: &[TrackEntry]) -> Self {
        let mut index = Self {
            tracks: HashMap::with_capacity(tracks.len()),
            total_bytes: 0,
            clock: 0,
        };
        for track in tracks {
            index.total_bytes = index.total_bytes.saturating_add(track.bytes);
            index.tracks.insert(
                track.name.clone(),
                IndexedTrack {
                    bytes: track.bytes,
                    used: track.used,
                    seq: 0,
                },
            );
        }
        index
    }
    fn next_seq(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }
    fn upsert(&mut self, name: &str, bytes: u64, used: SystemTime) {
        let seq = self.next_seq();
        match self.tracks.get_mut(name) {
            Some(entry) => {
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(entry.bytes)
                    .saturating_add(bytes);
                entry.bytes = bytes;
                entry.used = used;
                entry.seq = seq;
            }
            None => {
                self.tracks
                    .insert(name.to_owned(), IndexedTrack { bytes, used, seq });
                self.total_bytes = self.total_bytes.saturating_add(bytes);
            }
        }
    }
    fn add_bytes(&mut self, name: &str, delta: u64, used: SystemTime) {
        let seq = self.next_seq();
        match self.tracks.get_mut(name) {
            Some(entry) => {
                entry.bytes = entry.bytes.saturating_add(delta);
                entry.used = used;
                entry.seq = seq;
            }
            None => {
                self.tracks.insert(
                    name.to_owned(),
                    IndexedTrack {
                        bytes: delta,
                        used,
                        seq,
                    },
                );
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(delta);
    }
    fn sub_bytes(&mut self, name: &str, delta: u64) {
        if let Some(entry) = self.tracks.get_mut(name) {
            let removed = delta.min(entry.bytes);
            entry.bytes -= removed;
            self.total_bytes = self.total_bytes.saturating_sub(removed);
        }
    }
    fn touch(&mut self, name: &str, used: SystemTime) {
        let seq = self.next_seq();
        if let Some(entry) = self.tracks.get_mut(name) {
            entry.used = used;
            entry.seq = seq;
        }
    }
    fn remove(&mut self, name: &str) {
        if let Some(entry) = self.tracks.remove(name) {
            self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
        }
    }
}
struct IndexedTrack {
    bytes: u64,
    used: SystemTime,
    seq: u64,
}
struct State {
    limit: u64,
    revision: u64,
    pins: HashMap<String, usize>,
    index: Option<CacheIndex>,
    needs_startup: bool,
    /// What each original file read so far has on disk.
    media: HashMap<String, MediaInfo>,
}
/// What one track's original file has on disk, read from its folder once
/// and then kept in step by every change made here (only one instance of the
/// app runs): the player asks about 50 times a second while a track plays,
/// and each answer used to cost a lock file, the file's size and a check of
/// every chunk on disk.
#[derive(Default)]
struct MediaInfo {
    total: Option<u64>,
    present: HashSet<u64>,
}
impl MediaInfo {
    fn has(&self, total: u64, index: u64) -> bool {
        self.total == Some(total) && self.present.contains(&index)
    }
    fn contiguous_end(&self, byte: u64) -> u64 {
        let Some(total) = self.total else {
            return byte;
        };
        let mut index = byte / MEDIA_CHUNK;
        while self.present.contains(&index) {
            index += 1;
        }
        (index * MEDIA_CHUNK).min(total).max(byte)
    }
    fn complete(&self) -> Option<u64> {
        let total = self.total?;
        (0..total.div_ceil(MEDIA_CHUNK))
            .all(|index| self.present.contains(&index))
            .then_some(total)
    }
}
/// Folders taken out of the cache under its lock and deleted after it is
/// released, so a slow delete never holds up playback.
type Trash = Vec<PathBuf>;
fn empty_trash(trash: Trash) {
    for path in trash {
        let _ = fs::remove_dir_all(path);
    }
}
struct Inner {
    root: PathBuf,
    state: Mutex<State>,
}

#[derive(Clone)]
pub struct AudioCache(Arc<Inner>);

/// Protects this track from ordinary LRU eviction. Explicit clear and reducing
/// the limit still remove disk data when necessary to respect the user's limit.
pub struct CachePin {
    inner: Arc<Inner>,
    name: Option<String>,
}
impl Drop for CachePin {
    fn drop(&mut self) {
        if let Some(name) = &self.name
            && let Ok(mut state) = self.inner.state.lock()
            && let Some(count) = state.pins.get_mut(name)
        {
            *count -= 1;
            if *count == 0 {
                state.pins.remove(name);
            }
        }
    }
}

struct ProcessLock(File);
impl Drop for ProcessLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Clone)]
struct Segment {
    start: u64,
    frames: u64,
    path: PathBuf,
}
impl Segment {
    fn end(&self) -> u64 {
        self.start + self.frames
    }
}
struct TrackEntry {
    name: String,
    bytes: u64,
    used: SystemTime,
    has_pcm: bool,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid audio cache data")
}
fn locked() -> io::Error {
    io::Error::other("Audio cache lock unavailable")
}
fn validate_limit(limit: u64) -> io::Result<()> {
    if limit > MAX_LIMIT_BYTES {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Audio cache limit exceeds 20 GiB",
        ))
    } else {
        Ok(())
    }
}
pub fn root_path() -> io::Result<PathBuf> {
    let root = crate::storage::app_paths::cache_dir()?;
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent)?;
    }
    private_dir(&root, true)?;
    Ok(root.join("audio"))
}
fn private_dir(path: &Path, create: bool) -> io::Result<()> {
    if create {
        match fs::create_dir(path) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if create {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        } else if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Audio cache directory is not private",
            ));
        }
    }
    Ok(())
}
fn private_file(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o077 != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Audio cache file is not private",
                    ));
                }
            }
            Ok(Some(metadata))
        }
        Ok(_) => Err(invalid()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn options() -> OpenOptions {
    let options = OpenOptions::new();
    #[cfg(unix)]
    let options = {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = options;
        options.mode(0o600);
        options
    };
    options
}
fn suffix() -> io::Result<String> {
    let mut bytes = [0_u8; 12];
    getrandom::fill(&mut bytes)
        .map_err(|_| io::Error::other("Cache temporary name unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
/// What this run's unfinished chunks are called: only those of an earlier,
/// crashed run are leftovers.
static CHUNK_PREFIX: LazyLock<String> =
    LazyLock::new(|| format!(".chunk-{}.", suffix().unwrap_or_default()));

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    private_file(path)?;
    let parent = path.parent().ok_or_else(invalid)?;
    let temporary = parent.join(format!(".range-{}.tmp", suffix()?));
    let outcome = (|| {
        let mut file = options().write(true).create_new(true).open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_data()?;
        drop(file);
        fs::rename(&temporary, path)?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if outcome.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    outcome
}
fn segments(path: &Path) -> io::Result<Vec<Segment>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    private_dir(path, false)?;
    let mut output = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(".range-") && name.ends_with(".tmp") {
            // Called under the process lock; no active writer owns this file.
            if private_file(&entry.path())?.is_some() {
                fs::remove_file(entry.path())?;
            }
            continue;
        }
        let Some(start) = name
            .strip_suffix(".pcm")
            .filter(|s| s.len() == 20 && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        let metadata = private_file(&entry.path())?.ok_or_else(invalid)?;
        // Only a separately committed prefix is visible. If a process dies
        // during append, even complete but uncommitted frames stay hidden.
        let marker = entry.path().with_extension("frames");
        let frames = if private_file(&marker)?.is_some_and(|m| m.len() == 8) {
            let mut bytes = [0_u8; 8];
            File::open(marker)?.read_exact(&mut bytes)?;
            u64::from_le_bytes(bytes).min(metadata.len() / BYTES_PER_FRAME)
        } else {
            0
        };
        start.checked_add(frames).ok_or_else(invalid)?;
        output.push(Segment {
            start,
            frames,
            path: entry.path(),
        });
    }
    output.sort_by_key(|segment| segment.start);
    for pair in output.windows(2) {
        if pair[0].end() > pair[1].start {
            return Err(invalid());
        }
    }
    Ok(output)
}
fn range_end(segments: &[Segment], start: u64) -> u64 {
    let mut end = start;
    for segment in segments {
        if segment.start > end {
            break;
        }
        if segment.end() > end {
            end = segment.end();
        }
    }
    end
}

/// The length of chunk `index` of a `total`-byte file, if it has one.
fn chunk_len(total: u64, index: u64) -> Option<u64> {
    let start = index.checked_mul(MEDIA_CHUNK)?;
    (start < total).then(|| (total - start).min(MEDIA_CHUNK))
}
fn chunk_path(folder: &Path, index: u64) -> PathBuf {
    folder.join(format!("{index:08}.chunk"))
}
fn read_total(folder: &Path) -> io::Result<Option<u64>> {
    let path = folder.join(".total");
    if !private_file(&path)?.is_some_and(|metadata| metadata.len() == 8) {
        return Ok(None);
    }
    let mut bytes = [0_u8; 8];
    File::open(path)?.read_exact(&mut bytes)?;
    let total = u64::from_le_bytes(bytes);
    Ok((1..=MAX_MEDIA_BYTES).contains(&total).then_some(total))
}
enum ChunkStatus {
    Present,
    Missing,
    Dropped(u64),
}
/// Whether chunk `index` is stored whole. A first chunk that does not open
/// like audio is dropped on the spot, so it is fetched again: once one held
/// a picture and other bytes, and the track played seconds short from then on.
fn has_chunk(folder: &Path, total: u64, index: u64) -> io::Result<ChunkStatus> {
    let Some(len) = chunk_len(total, index) else {
        return Ok(ChunkStatus::Missing);
    };
    let path = chunk_path(folder, index);
    if !private_file(&path)?.is_some_and(|metadata| metadata.len() == len) {
        return Ok(ChunkStatus::Missing);
    }
    if index == 0 {
        let mut head = [0_u8; AUDIO_HEAD];
        let read = File::open(&path)?.read(&mut head)?;
        if !starts_like_audio(&head[..read]) {
            crate::diagnostics::event("cache", "media_chunk_dropped not_audio");
            fs::remove_file(&path)?;
            return Ok(ChunkStatus::Dropped(len));
        }
    }
    Ok(ChunkStatus::Present)
}
fn check_dir_entry_private(entry: &fs::DirEntry, expect_dir: bool) -> io::Result<fs::Metadata> {
    let file_type = entry.file_type()?;
    if file_type.is_symlink()
        || (expect_dir && !file_type.is_dir())
        || (!expect_dir && !file_type.is_file())
    {
        return Err(if expect_dir {
            invalid()
        } else {
            io::Error::new(io::ErrorKind::InvalidData, "Invalid audio cache entry")
        });
    }
    let metadata = entry.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                if expect_dir {
                    "Audio cache directory is not private"
                } else {
                    "Audio cache file is not private"
                },
            ));
        }
    }
    Ok(metadata)
}
fn is_pcm_name(name: &str) -> bool {
    name.strip_suffix(".pcm")
        .is_some_and(|s| s.len() == 20 && s.bytes().all(|b| b.is_ascii_digit()))
}
/// A folder's size, last use and whether it holds decoded sound. With
/// `sweep` a write a crash cut short is deleted; without it one is an error,
/// as it may also be a write going on right now.
fn scan_track_dir(path: &Path, sweep: bool) -> io::Result<(u64, SystemTime, bool)> {
    let mut bytes = 0_u64;
    let mut used = UNIX_EPOCH;
    let mut has_pcm = false;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.starts_with(".range-") && name.ends_with(".tmp") {
            if !sweep {
                return Err(locked());
            }
            if check_dir_entry_private(&entry, false).is_ok() {
                fs::remove_file(entry.path())?;
            }
        } else if name.ends_with(".chunk") {
            let metadata = check_dir_entry_private(&entry, false)?;
            bytes = bytes.saturating_add(metadata.len());
        } else if name == ".used" {
            let metadata = check_dir_entry_private(&entry, false)?;
            used = metadata.modified().ok().unwrap_or(UNIX_EPOCH);
        } else if is_pcm_name(name) {
            let metadata = check_dir_entry_private(&entry, false)?;
            bytes = bytes.saturating_add(metadata.len());
            has_pcm = true;
        }
    }
    Ok((bytes, used, has_pcm))
}
/// How many bytes `starts_like_audio` looks at.
const AUDIO_HEAD: usize = 12;
/// Whether a file opens the way the ones VK serves do: an ID3 tag, an MPEG
/// frame (MP3, or AAC in ADTS), an MP4 box, or another audio container.
pub(crate) fn starts_like_audio(head: &[u8]) -> bool {
    match head {
        [b'I', b'D', b'3', ..] => true,
        [0xff, second, ..] if second & 0xe0 == 0xe0 => true,
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => true,
        _ => [&b"fLaC"[..], b"OggS", b"RIFF", b"ADIF"]
            .iter()
            .any(|magic| head.starts_with(magic)),
    }
}
/// One track's original file in the cache, as the media decoder reads and
/// fills it. Writes from a background download carry the cache's revision,
/// so a clear or a new limit stops them.
#[derive(Clone)]
pub struct MediaStore {
    cache: AudioCache,
    key: CacheKey,
    revision: Option<u64>,
}
impl MediaStore {
    pub fn new(cache: AudioCache, key: CacheKey) -> Self {
        Self {
            cache,
            key,
            revision: None,
        }
    }
    /// The same store for a background download: it stops at a cache change.
    pub fn at_current_revision(&self) -> io::Result<Self> {
        let (_, revision) = self.cache.policy()?;
        Ok(Self {
            revision: Some(revision),
            ..self.clone()
        })
    }
    /// Whether the cache has room for a whole file, by its policy.
    pub fn fits(&self, total: u64) -> bool {
        self.cache
            .policy()
            .is_ok_and(|(limit, _)| limit >= total.saturating_add(MEDIA_CHUNK))
    }
    pub fn pin(&self) -> CachePin {
        self.cache.pin_media(&self.key)
    }
    /// The file's size once every chunk is stored.
    pub fn complete(&self) -> Option<u64> {
        self.cache.media_complete(&self.key).ok().flatten()
    }
    pub fn total(&self) -> Option<u64> {
        self.cache.media_total(&self.key).ok().flatten()
    }
    pub fn read(&self, total: u64, index: u64) -> Option<Vec<u8>> {
        self.cache
            .read_media_chunk(&self.key, total, index)
            .ok()
            .flatten()
    }
    /// Store one chunk; false when it was not stored (no room, a changed
    /// cache, a disk error). The player goes on either way.
    pub fn write(&self, total: u64, index: u64, bytes: &[u8]) -> bool {
        self.cache
            .write_media_chunk(&self.key, total, index, bytes, self.revision)
            .unwrap_or(false)
    }
    /// How far the stored chunks run on, without a gap, from `byte`.
    pub fn contiguous_end(&self, byte: u64) -> u64 {
        self.cache
            .media_contiguous_end(&self.key, byte)
            .unwrap_or(byte)
    }
    /// Whether the chunk holding `byte` is stored.
    pub fn has_byte(&self, byte: u64) -> bool {
        self.contiguous_end(byte) > byte
    }
    pub fn revision_current(&self) -> bool {
        self.revision.is_none_or(|revision| {
            self.cache
                .policy()
                .is_ok_and(|(_, current)| current == revision)
        })
    }
}

impl AudioCache {
    #[cfg(any(test, feature = "testing"))]
    pub fn test_at(root: PathBuf, limit: u64) -> io::Result<Self> {
        Self::at(root, limit)
    }
    #[cfg(any(test, feature = "testing"))]
    pub fn test_at_lazy(root: PathBuf, limit: u64) -> io::Result<Self> {
        Self::at_lazy(root, limit)
    }

    pub fn new(limit_bytes: u64) -> io::Result<Self> {
        Self::at(root_path()?, limit_bytes)
    }
    /// The user's cache: a test never gets it.
    pub fn open_lazy(limit_bytes: u64) -> io::Result<Self> {
        if crate::TESTING {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Self::at_lazy(root_path()?, limit_bytes)
    }
    fn at(root: PathBuf, limit: u64) -> io::Result<Self> {
        validate_limit(limit)?;
        private_dir(&root, true)?;
        let cache = Self(Arc::new(Inner {
            root,
            state: Mutex::new(State {
                limit,
                revision: 0,
                pins: HashMap::new(),
                index: None,
                needs_startup: false,
                media: HashMap::new(),
            }),
        }));
        cache.forget_pcm_once()?;
        cache.set_limit(limit)?;
        Ok(cache)
    }
    fn at_lazy(root: PathBuf, limit: u64) -> io::Result<Self> {
        validate_limit(limit)?;
        private_dir(&root, true)?;
        Ok(Self(Arc::new(Inner {
            root,
            state: Mutex::new(State {
                limit,
                revision: 0,
                pins: HashMap::new(),
                index: None,
                needs_startup: true,
                media: HashMap::new(),
            }),
        })))
    }
    pub fn needs_startup(&self) -> bool {
        self.0.state.lock().is_ok_and(|state| state.needs_startup)
    }
    pub fn maintain_startup(&self, max_age: Option<Duration>) -> io::Result<(usize, CacheStats)> {
        // A full cache has tens of thousands of files, and a slow disk takes
        // a while to list them: tracks already stored must play meanwhile,
        // so the cache is not locked for it.
        let scanned = self.scan_tracks(false).ok();
        let mut trash = Trash::new();
        let result = self.maintain_startup_locked(max_age, scanned, &mut trash);
        empty_trash(trash);
        self.remove_leftovers();
        result
    }
    fn maintain_startup_locked(
        &self,
        max_age: Option<Duration>,
        scanned: Option<Vec<TrackEntry>>,
        trash: &mut Trash,
    ) -> io::Result<(usize, CacheStats)> {
        let mut state = self.0.state.lock().map_err(|_| locked())?;
        let _lock = self.process_lock()?;
        let marker = self.0.root.join(MEDIA_FORMAT_MARKER);
        let old_pcm = private_file(&marker)?.is_none();
        // Whatever changed the cache since `scanned` read the folders itself.
        let mut tracks = match &state.index {
            Some(index) if !old_pcm => index
                .tracks
                .iter()
                .map(|(name, track)| TrackEntry {
                    name: name.clone(),
                    bytes: track.bytes,
                    used: track.used,
                    has_pcm: false,
                })
                .collect(),
            None if !old_pcm && scanned.is_some() => scanned.unwrap_or_default(),
            _ => self.scan_tracks(true)?,
        };
        if old_pcm {
            let mut removed_pcm = 0_u64;
            let mut retained = Vec::with_capacity(tracks.len());
            for track in tracks {
                if track.has_pcm {
                    removed_pcm = removed_pcm.saturating_add(track.bytes);
                    self.discard(&mut state, &track.name, trash)?;
                } else {
                    retained.push(track);
                }
            }
            tracks = retained;
            crate::diagnostics::event(
                "cache",
                &format!(
                    "old_pcm_removed mib={:.0}",
                    removed_pcm as f64 / 1_048_576.0
                ),
            );
            atomic_write(&marker, &[1])?;
        }
        let mut removed = 0;
        if let Some(max_age) = max_age
            && let Some(before) = SystemTime::now().checked_sub(max_age)
        {
            let mut retained = Vec::with_capacity(tracks.len());
            for track in tracks {
                if track.used < before && !state.pins.contains_key(&track.name) {
                    self.discard(&mut state, &track.name, trash)?;
                    removed += 1;
                } else {
                    retained.push(track);
                }
            }
            tracks = retained;
        }
        state.index = Some(CacheIndex::from_scanned(&tracks));
        let limit = state.limit;
        let used = self.prune_indexed(&mut state, limit, None, limit == 0, trash)?;
        state.needs_startup = false;
        Ok((
            removed,
            CacheStats {
                used_bytes: used,
                limit_bytes: limit,
            },
        ))
    }
    /// Folders and chunk files a crash left between being taken out of the
    /// cache (or written) and being deleted (or put in place).
    fn remove_leftovers(&self) {
        let Ok(entries) = fs::read_dir(&self.0.root) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if name.starts_with(".trash-") && kind.is_dir() {
                let _ = fs::remove_dir_all(entry.path());
            } else if name.starts_with(".chunk-")
                && !name.starts_with(CHUNK_PREFIX.as_str())
                && name.ends_with(".tmp")
                && kind.is_file()
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    /// Takes a track's folder out of the cache at once; it is deleted from
    /// `trash` once the lock is released.
    fn discard(&self, state: &mut State, name: &str, trash: &mut Trash) -> io::Result<()> {
        state.media.remove(name);
        if let Some(index) = &mut state.index {
            index.remove(name);
        }
        let path = self.0.root.join(name);
        let target = self.0.root.join(format!(".trash-{}", suffix()?));
        match fs::rename(&path, &target) {
            Ok(()) => trash.push(target),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            // Where a folder cannot be moved, it goes right away as before.
            Err(_) => match fs::remove_dir_all(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            },
        }
        Ok(())
    }
    /// Remove the decoded PCM of earlier versions, once: it filled the limit
    /// ten times faster than the original files that replace it.
    fn forget_pcm_once(&self) -> io::Result<()> {
        let marker = self.0.root.join(MEDIA_FORMAT_MARKER);
        if private_file(&marker)?.is_some() {
            return Ok(());
        }
        let mut trash = Trash::new();
        let result = (|| {
            let mut state = self.0.state.lock().map_err(|_| locked())?;
            let _lock = self.process_lock()?;
            let mut removed = 0_u64;
            let mut retained = Vec::new();
            for track in self.scan_tracks(true)? {
                if track.has_pcm {
                    removed = removed.saturating_add(track.bytes);
                    self.discard(&mut state, &track.name, &mut trash)?;
                } else {
                    retained.push(track);
                }
            }
            state.index = Some(CacheIndex::from_scanned(&retained));
            crate::diagnostics::event(
                "cache",
                &format!("old_pcm_removed mib={:.0}", removed as f64 / 1_048_576.0),
            );
            atomic_write(&marker, &[1])
        })();
        empty_trash(trash);
        result
    }
    fn process_lock(&self) -> io::Result<ProcessLock> {
        private_dir(&self.0.root, false)?;
        let path = self.0.root.join(".lock");
        private_file(&path)?;
        let file = options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.lock()?;
        Ok(ProcessLock(file))
    }
    fn scan_tracks(&self, sweep: bool) -> io::Result<Vec<TrackEntry>> {
        let mut output = Vec::new();
        for entry in fs::read_dir(&self.0.root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            }) else {
                continue;
            };
            check_dir_entry_private(&entry, true)?;
            let (bytes, used, has_pcm) = scan_track_dir(&entry.path(), sweep)?;
            output.push(TrackEntry {
                name: name.to_owned(),
                bytes,
                used,
                has_pcm,
            });
        }
        Ok(output)
    }
    fn ensure_index(&self, state: &mut State) -> io::Result<()> {
        if state.index.is_none() {
            let scanned = self.scan_tracks(true)?;
            state.index = Some(CacheIndex::from_scanned(&scanned));
        }
        Ok(())
    }
    fn prune_indexed(
        &self,
        state: &mut State,
        target: u64,
        protect: Option<&str>,
        force: bool,
        trash: &mut Trash,
    ) -> io::Result<u64> {
        self.ensure_index(state)?;
        let total = state.index.as_ref().map_or(0, |index| index.total_bytes);
        if total <= target && !(force && target == 0) {
            return Ok(total);
        }
        let mut candidates: Vec<(String, u64, bool, SystemTime, u64)> = state
            .index
            .as_ref()
            .map(|index| {
                index
                    .tracks
                    .iter()
                    .map(|(name, track)| {
                        (
                            name.clone(),
                            track.bytes,
                            state.pins.contains_key(name),
                            track.used,
                            track.seq,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        candidates.sort_by_key(|candidate| (candidate.2, candidate.3, candidate.4));
        let mut used = total;
        for (name, bytes, pinned, _, _) in candidates {
            if used <= target && !(force && target == 0) {
                break;
            }
            if !force && (pinned || protect == Some(name.as_str())) {
                continue;
            }
            self.discard(state, &name, trash)?;
            used = used.saturating_sub(bytes);
        }
        Ok(state.index.as_ref().map_or(used, |index| index.total_bytes))
    }
    /// Marks a track as just used. Only the file's time counts, so after
    /// the first time only that changes: rewriting it cost two disk syncs.
    fn touch(path: &Path) -> io::Result<()> {
        let used_path = path.join(".used");
        let Some(metadata) = private_file(&used_path)? else {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            return atomic_write(&used_path, &stamp.to_le_bytes());
        };
        if metadata
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|elapsed| elapsed.as_secs() < 1)
        {
            return Ok(());
        }
        options()
            .write(true)
            .open(&used_path)?
            .set_modified(SystemTime::now())
    }
    pub fn pin(&self, key: &CacheKey) -> CachePin {
        let name = key.name().ok();
        if let Some(name) = &name
            && let Ok(mut state) = self.0.state.lock()
        {
            *state.pins.entry(name.clone()).or_default() += 1;
        }
        CachePin {
            inner: self.0.clone(),
            name,
        }
    }
    pub fn pin_media(&self, key: &CacheKey) -> CachePin {
        let name = key.media_name().ok();
        if let Some(name) = &name
            && let Ok(mut state) = self.0.state.lock()
        {
            *state.pins.entry(name.clone()).or_default() += 1;
        }
        CachePin {
            inner: self.0.clone(),
            name,
        }
    }
    /// What the cache has of a file, read from its folder the first time.
    /// It takes the lock file itself, so callers must not hold it.
    fn media_info<'a>(&self, state: &'a mut State, name: &str) -> io::Result<&'a mut MediaInfo> {
        if !state.media.contains_key(name) {
            let _lock = self.process_lock()?;
            let path = self.0.root.join(name);
            let mut info = MediaInfo::default();
            if path.exists() {
                private_dir(&path, false)?;
                info.total = read_total(&path)?;
                if let Some(total) = info.total {
                    let mut dropped = 0_u64;
                    for entry in fs::read_dir(&path)? {
                        let entry = entry?;
                        let Some(index) = entry
                            .file_name()
                            .to_str()
                            .and_then(|file| file.strip_suffix(".chunk"))
                            .filter(|digits| {
                                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                            })
                            .and_then(|digits| digits.parse::<u64>().ok())
                        else {
                            continue;
                        };
                        match has_chunk(&path, total, index)? {
                            ChunkStatus::Present => {
                                info.present.insert(index);
                            }
                            ChunkStatus::Missing => {}
                            ChunkStatus::Dropped(len) => dropped = dropped.saturating_add(len),
                        }
                    }
                    if dropped > 0
                        && let Some(index) = &mut state.index
                    {
                        index.sub_bytes(name, dropped);
                    }
                }
            }
            state.media.insert(name.to_owned(), info);
        }
        state.media.get_mut(name).ok_or_else(invalid)
    }
    pub fn media_total(&self, key: &CacheKey) -> io::Result<Option<u64>> {
        let name = key.media_name()?;
        let mut state = self.0.state.lock().map_err(|_| locked())?;
        Ok(self.media_info(&mut state, &name)?.total)
    }
    /// The file's size when every one of its chunks is stored.
    pub fn media_complete(&self, key: &CacheKey) -> io::Result<Option<u64>> {
        let name = key.media_name()?;
        let mut state = self.0.state.lock().map_err(|_| locked())?;
        Ok(self.media_info(&mut state, &name)?.complete())
    }
    pub fn media_contiguous_end(&self, key: &CacheKey, byte: u64) -> io::Result<u64> {
        let name = key.media_name()?;
        let mut state = self.0.state.lock().map_err(|_| locked())?;
        Ok(self.media_info(&mut state, &name)?.contiguous_end(byte))
    }
    pub fn read_media_chunk(
        &self,
        key: &CacheKey,
        total: u64,
        index: u64,
    ) -> io::Result<Option<Vec<u8>>> {
        let name = key.media_name()?;
        let Some(len) = chunk_len(total, index) else {
            return Err(invalid());
        };
        let mut state = self.0.state.lock().map_err(|_| locked())?;
        if !self.media_info(&mut state, &name)?.has(total, index) {
            return Ok(None);
        }
        let path = self.0.root.join(&name);
        let mut bytes = vec![0; len as usize];
        let read =
            File::open(chunk_path(&path, index)).and_then(|mut file| file.read_exact(&mut bytes));
        if read.is_err() {
            // Gone from under the cache: it is fetched again.
            if let Some(info) = state.media.get_mut(&name) {
                info.present.remove(&index);
            }
            return Ok(None);
        }
        Self::touch(&path)?;
        if let Some(idx) = &mut state.index {
            idx.touch(&name, SystemTime::now());
        }
        Ok(Some(bytes))
    }
    /// Store chunk `index` of a `total`-byte file. A file of another size
    /// replaces what was kept (VK changed it); a full budget evicts older
    /// tracks, and when that is not enough the chunk is not stored. The
    /// chunk is written and synced to disk before the cache is locked, and
    /// only put in place under the lock.
    pub fn write_media_chunk(
        &self,
        key: &CacheKey,
        total: u64,
        index: u64,
        bytes: &[u8],
        revision: Option<u64>,
    ) -> io::Result<bool> {
        let name = key.media_name()?;
        if !(1..=MAX_MEDIA_BYTES).contains(&total)
            || chunk_len(total, index) != Some(bytes.len() as u64)
        {
            return Err(invalid());
        }
        if index == 0 && !starts_like_audio(bytes) {
            // Not the start of the track: playback streams it instead.
            crate::diagnostics::event("cache", "media_chunk_refused not_audio");
            return Ok(false);
        }
        {
            let mut state = self.0.state.lock().map_err(|_| locked())?;
            if revision.is_some_and(|revision| revision != state.revision) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Audio cache policy changed",
                ));
            }
            if state.limit == 0 {
                return Ok(false);
            }
            if self.media_info(&mut state, &name)?.has(total, index) {
                let path = self.0.root.join(&name);
                Self::touch(&path)?;
                if let Some(idx) = &mut state.index {
                    idx.touch(&name, SystemTime::now());
                }
                return Ok(true);
            }
        }
        private_dir(&self.0.root, false)?;
        let temporary = self
            .0
            .root
            .join(format!("{}{}.tmp", *CHUNK_PREFIX, suffix()?));
        let mut trash = Trash::new();
        let result = (|| {
            let mut file = options().write(true).create_new(true).open(&temporary)?;
            file.write_all(bytes)?;
            file.sync_data()?;
            drop(file);
            self.place_media_chunk(&name, total, index, &temporary, revision, &mut trash)
        })();
        let _ = fs::remove_file(&temporary);
        empty_trash(trash);
        if result.as_ref().is_ok_and(|stored| *stored) {
            // The rename itself reaches the disk outside the lock too.
            #[cfg(unix)]
            if let Ok(folder) = File::open(self.0.root.join(&name)) {
                let _ = folder.sync_all();
            }
        }
        result
    }
    fn place_media_chunk(
        &self,
        name: &str,
        total: u64,
        index: u64,
        temporary: &Path,
        revision: Option<u64>,
        trash: &mut Trash,
    ) -> io::Result<bool> {
        let mut state = self.0.state.lock().map_err(|_| locked())?;
        if revision.is_some_and(|revision| revision != state.revision) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Audio cache policy changed",
            ));
        }
        if state.limit == 0 {
            return Ok(false);
        }
        let known = self.media_info(&mut state, name)?.total;
        let _lock = self.process_lock()?;
        let path = self.0.root.join(name);
        private_dir(&path, true)?;
        if known != Some(total) {
            if known.is_some() {
                let mut removed = 0_u64;
                for entry in fs::read_dir(&path)? {
                    let entry = entry?;
                    if entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.ends_with(".chunk"))
                    {
                        let meta = check_dir_entry_private(&entry, false)?;
                        removed = removed.saturating_add(meta.len());
                        fs::remove_file(entry.path())?;
                    }
                }
                if removed > 0
                    && let Some(idx) = &mut state.index
                {
                    idx.sub_bytes(name, removed);
                }
            }
            atomic_write(&path.join(".total"), &total.to_le_bytes())?;
            state.media.insert(
                name.to_owned(),
                MediaInfo {
                    total: Some(total),
                    present: HashSet::new(),
                },
            );
        }
        if state
            .media
            .get(name)
            .is_some_and(|info| info.has(total, index))
        {
            Self::touch(&path)?;
            if let Some(idx) = &mut state.index {
                idx.touch(name, SystemTime::now());
            }
            return Ok(true);
        }
        let length = chunk_len(total, index).ok_or_else(invalid)?;
        let target = state.limit.saturating_sub(length.min(state.limit));
        let used = self.prune_indexed(&mut state, target, Some(name), false, trash)?;
        if state.limit.saturating_sub(used) < length {
            return Ok(false);
        }
        let destination = chunk_path(&path, index);
        private_file(&destination)?;
        fs::rename(temporary, &destination)?;
        if let Some(info) = state.media.get_mut(name) {
            info.present.insert(index);
        }
        Self::touch(&path)?;
        if let Some(idx) = &mut state.index {
            idx.add_bytes(name, length, SystemTime::now());
        }
        Ok(true)
    }
    pub fn stats(&self) -> CacheStats {
        let Ok(mut state) = self.0.state.lock() else {
            return CacheStats::default();
        };
        if let Some(index) = &state.index {
            return CacheStats {
                used_bytes: index.total_bytes,
                limit_bytes: state.limit,
            };
        }
        let used = self
            .process_lock()
            .and_then(|_lock| {
                self.ensure_index(&mut state)?;
                Ok(state.index.as_ref().map_or(0, |index| index.total_bytes))
            })
            .unwrap_or(0);
        CacheStats {
            used_bytes: used,
            limit_bytes: state.limit,
        }
    }
    pub fn set_limit(&self, bytes: u64) -> io::Result<()> {
        validate_limit(bytes)?;
        let mut trash = Trash::new();
        let result = (|| {
            let mut state = self.0.state.lock().map_err(|_| locked())?;
            let _lock = self.process_lock()?;
            self.prune_indexed(&mut state, bytes, None, true, &mut trash)?;
            state.limit = bytes;
            state.revision = state.revision.wrapping_add(1);
            Ok(())
        })();
        empty_trash(trash);
        result
    }
    /// Remove the tracks not played for `max_age`, unless one is playing
    /// or held; the limit is not touched. Returns how many went.
    pub fn remove_unused_for(&self, max_age: Duration) -> io::Result<usize> {
        let Some(before) = SystemTime::now().checked_sub(max_age) else {
            return Ok(0);
        };
        let mut trash = Trash::new();
        let result = (|| {
            let mut state = self.0.state.lock().map_err(|_| locked())?;
            let _lock = self.process_lock()?;
            let mut removed = 0;
            let mut retained = Vec::new();
            for track in self.scan_tracks(true)? {
                if track.used < before && !state.pins.contains_key(&track.name) {
                    self.discard(&mut state, &track.name, &mut trash)?;
                    removed += 1;
                } else {
                    retained.push(track);
                }
            }
            state.index = Some(CacheIndex::from_scanned(&retained));
            Ok(removed)
        })();
        empty_trash(trash);
        result
    }
    pub fn clear(&self) -> io::Result<()> {
        let mut trash = Trash::new();
        let result = (|| {
            let mut state = self.0.state.lock().map_err(|_| locked())?;
            let _lock = self.process_lock()?;
            state.revision = state.revision.wrapping_add(1);
            for track in self.scan_tracks(true)? {
                self.discard(&mut state, &track.name, &mut trash)?;
            }
            state.media.clear();
            state.index = Some(CacheIndex::default());
            Ok(())
        })();
        empty_trash(trash);
        result
    }
    /// Writes only missing frames, appending to adjacent ranges. A full budget
    /// returns a short count (possibly zero), never grows beyond the limit.
    pub fn write_range(&self, key: &CacheKey, start: u64, bytes: &[u8]) -> io::Result<usize> {
        self.write_checked(key, start, bytes, None)
    }
    /// Cheap in-process policy snapshot; unlike stats this never scans disk.
    pub(crate) fn policy(&self) -> io::Result<(u64, u64)> {
        let state = self.0.state.lock().map_err(|_| locked())?;
        Ok((state.limit, state.revision))
    }
    pub(crate) fn write_at_revision(
        &self,
        key: &CacheKey,
        start: u64,
        bytes: &[u8],
        revision: u64,
    ) -> io::Result<usize> {
        self.write_checked(key, start, bytes, Some(revision))
    }
    fn write_checked(
        &self,
        key: &CacheKey,
        start: u64,
        bytes: &[u8],
        revision: Option<u64>,
    ) -> io::Result<usize> {
        let mut trash = Trash::new();
        let result = self.write_checked_locked(key, start, bytes, revision, &mut trash);
        empty_trash(trash);
        result
    }
    fn write_checked_locked(
        &self,
        key: &CacheKey,
        start: u64,
        bytes: &[u8],
        revision: Option<u64>,
        trash: &mut Trash,
    ) -> io::Result<usize> {
        let name = key.name()?;
        if !bytes.len().is_multiple_of(BYTES_PER_FRAME as usize) {
            return Err(invalid());
        }
        let frames = (bytes.len() / BYTES_PER_FRAME as usize) as u64;
        let end = start.checked_add(frames).ok_or_else(invalid)?;
        let mut state = self.0.state.lock().map_err(|_| locked())?;
        if revision.is_some_and(|revision| revision != state.revision) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Audio cache policy changed",
            ));
        }
        let _lock = self.process_lock()?;
        if state.limit == 0 || frames == 0 {
            return Ok(0);
        }
        let path = self.0.root.join(&name);
        private_dir(&path, true)?;
        let mut cursor = start;
        while cursor < end {
            let parts = segments(&path)?;
            if let Some(existing) = parts
                .iter()
                .find(|part| part.start <= cursor && part.end() > cursor)
            {
                cursor = end.min(existing.end());
                continue;
            }
            let next = parts
                .iter()
                .find(|part| part.start > cursor)
                .map_or(end, |part| part.start.min(end));
            let requested = (next - cursor)
                .checked_mul(BYTES_PER_FRAME)
                .ok_or_else(invalid)?;
            let target = state.limit.saturating_sub(requested.min(state.limit));
            let used = self.prune_indexed(&mut state, target, Some(&name), false, trash)?;
            let available = state.limit.saturating_sub(used) / BYTES_PER_FRAME;
            let count = (next - cursor).min(available);
            if count == 0 {
                break;
            }
            let begin = usize::try_from(cursor - start)
                .map_err(|_| invalid())?
                .checked_mul(BYTES_PER_FRAME as usize)
                .ok_or_else(invalid)?;
            let length = usize::try_from(count)
                .map_err(|_| invalid())?
                .checked_mul(BYTES_PER_FRAME as usize)
                .ok_or_else(invalid)?;
            if let Some(previous) = parts.iter().find(|part| part.end() == cursor) {
                private_file(&previous.path)?.ok_or_else(invalid)?;
                let mut file = options().write(true).open(&previous.path)?;
                let committed = previous.frames * BYTES_PER_FRAME;
                file.set_len(committed)?; // Discard an interrupted partial frame.
                file.seek(SeekFrom::Start(committed))?;
                file.write_all(&bytes[begin..begin + length])?;
                file.sync_data()?;
                atomic_write(
                    &previous.path.with_extension("frames"),
                    &(previous.frames + count).to_le_bytes(),
                )?;
            } else {
                let segment = path.join(format!("{cursor:020}.pcm"));
                atomic_write(&segment, &bytes[begin..begin + length])?;
                atomic_write(&segment.with_extension("frames"), &count.to_le_bytes())?;
            }
            if let Some(idx) = &mut state.index {
                let (track_bytes, used, _) = scan_track_dir(&path, true)?;
                idx.upsert(&name, track_bytes, used);
            }
            cursor += count;
        }
        Self::touch(&path)?;
        if let Some(idx) = &mut state.index {
            idx.touch(&name, SystemTime::now());
        }
        Ok((cursor - start) as usize)
    }
    pub fn ranges(&self, key: &CacheKey) -> io::Result<Vec<(u64, u64)>> {
        let name = key.name()?;
        let _state = self.0.state.lock().map_err(|_| locked())?;
        let _lock = self.process_lock()?;
        let mut ranges: Vec<(u64, u64)> = Vec::new();
        for part in segments(&self.0.root.join(name))? {
            if part.frames == 0 {
                continue;
            }
            if let Some(last) = ranges.last_mut()
                && last.1 == part.start
            {
                last.1 = part.end();
            } else {
                ranges.push((part.start, part.end()));
            }
        }
        Ok(ranges)
    }
    pub fn contiguous_end(&self, key: &CacheKey, start: u64) -> io::Result<u64> {
        let name = key.name()?;
        let _state = self.0.state.lock().map_err(|_| locked())?;
        let _lock = self.process_lock()?;
        Ok(range_end(&segments(&self.0.root.join(name))?, start))
    }
    pub fn contains_range(&self, key: &CacheKey, start: u64, end: u64) -> io::Result<bool> {
        Ok(end >= start && self.contiguous_end(key, start)? >= end)
    }
    pub fn read_contiguous(
        &self,
        key: &CacheKey,
        start: u64,
        max_frames: usize,
    ) -> io::Result<Vec<u8>> {
        let name = key.name()?;
        let mut state = self.0.state.lock().map_err(|_| locked())?;
        let _lock = self.process_lock()?;
        let path = self.0.root.join(&name);
        let parts = segments(&path)?;
        let end = range_end(&parts, start)
            .min(start.saturating_add(max_frames.min(MAX_READ_FRAMES) as u64));
        let mut output = Vec::new();
        let mut cursor = start;
        while cursor < end {
            let part = parts
                .iter()
                .find(|part| part.start <= cursor && part.end() > cursor)
                .ok_or_else(invalid)?;
            let count = (part.end().min(end) - cursor) * BYTES_PER_FRAME;
            let mut file = File::open(&part.path)?;
            file.seek(SeekFrom::Start((cursor - part.start) * BYTES_PER_FRAME))?;
            let previous = output.len();
            output.resize(previous + count as usize, 0);
            file.read_exact(&mut output[previous..])?;
            cursor += count / BYTES_PER_FRAME;
        }
        if !output.is_empty() {
            Self::touch(&path)?;
            if let Some(idx) = &mut state.index {
                idx.touch(&name, SystemTime::now());
            }
        }
        Ok(output)
    }
    pub fn mark_complete(&self, key: &CacheKey, end_frame: u64) -> io::Result<()> {
        self.mark_complete_checked(key, end_frame, None)
    }
    pub(crate) fn mark_complete_at_revision(
        &self,
        key: &CacheKey,
        end_frame: u64,
        revision: u64,
    ) -> io::Result<()> {
        self.mark_complete_checked(key, end_frame, Some(revision))
    }
    fn mark_complete_checked(
        &self,
        key: &CacheKey,
        end_frame: u64,
        revision: Option<u64>,
    ) -> io::Result<()> {
        let name = key.name()?;
        let state = self.0.state.lock().map_err(|_| locked())?;
        if revision.is_some_and(|revision| revision != state.revision) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Audio cache policy changed",
            ));
        }
        let _lock = self.process_lock()?;
        if state.limit == 0 || !completed_duration_plausible(end_frame, key.duration) {
            return Err(invalid());
        }
        let path = self.0.root.join(name);
        if range_end(&segments(&path)?, 0) < end_frame {
            return Err(invalid());
        }
        atomic_write(&path.join(".complete"), &end_frame.to_le_bytes())
    }
    pub fn complete_frames(&self, key: &CacheKey) -> io::Result<Option<u64>> {
        let name = key.name()?;
        let _state = self.0.state.lock().map_err(|_| locked())?;
        let _lock = self.process_lock()?;
        let path = self.0.root.join(name);
        let Some(metadata) = private_file(&path.join(".complete"))? else {
            return Ok(None);
        };
        if metadata.len() != 8 {
            return Ok(None);
        }
        let mut bytes = [0_u8; 8];
        File::open(path.join(".complete"))?.read_exact(&mut bytes)?;
        let end = u64::from_le_bytes(bytes);
        Ok((completed_duration_plausible(end, key.duration)
            && range_end(&segments(&path)?, 0) >= end)
            .then_some(end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct TestDirectory(PathBuf);
    impl TestDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("vk-fast-audio-cache-test-{}", suffix().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn cache(&self, limit: u64) -> AudioCache {
            AudioCache::at(self.0.join("audio"), limit).unwrap()
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn key(track: i64) -> CacheKey {
        CacheKey {
            account_id: 42,
            owner_id: -77,
            track_id: track,
            // Raw frame-range tests intentionally use a tiny, unknown-duration stream.
            duration: 0,
            format: Format::Mp3,
        }
    }
    fn bytes(start: u64, count: usize) -> Vec<u8> {
        (start..start + count as u64)
            .flat_map(u64::to_le_bytes)
            .collect()
    }

    #[test]
    fn every_format_is_a_file_of_its_own_and_as_loud() {
        let mp3 = key(7);
        let formats = [Format::Flac, Format::Mp3, Format::Aac, Format::AacLow];
        let names: HashSet<_> = formats
            .iter()
            .map(|format| mp3.in_format(*format).media_name().unwrap())
            .collect();
        assert_eq!(names.len(), formats.len());
        // Files stored before there was a choice are found under their names.
        let old = mp3.hashed(b"vk-fast-media-v1-chunks-256k").unwrap();
        assert_eq!(mp3.media_name().unwrap(), old);
        for format in formats {
            let same = mp3.in_format(format);
            assert_eq!(same.loudness_id().unwrap(), mp3.loudness_id().unwrap());
        }
    }

    #[test]
    fn implausible_eof_is_rejected_even_for_an_old_complete_marker() {
        let directory = TestDirectory::new();
        let cache = directory.cache(1024 * 1024);
        let mut key = key(1);
        key.duration = 24;
        cache.write_range(&key, 0, &bytes(0, 48_000)).unwrap();
        assert!(cache.mark_complete(&key, 48_000).is_err());
        let path = cache.0.root.join(key.name().unwrap()).join(".complete");
        atomic_write(&path, &48_000_u64.to_le_bytes()).unwrap();
        assert!(cache.complete_frames(&key).unwrap().is_none());
        assert_eq!(cache.contiguous_end(&key, 0).unwrap(), 48_000);
    }

    #[test]
    fn reopens_partial_ranges_without_filling_gaps_or_mixing_accounts() {
        let directory = TestDirectory::new();
        let cache = directory.cache(4096);
        assert_eq!(cache.write_range(&key(1), 0, &bytes(0, 4)).unwrap(), 4);
        cache.write_range(&key(1), 8, &bytes(8, 4)).unwrap();
        assert_eq!(cache.read_contiguous(&key(1), 0, 12).unwrap(), bytes(0, 4));
        assert_eq!(
            cache.read_contiguous(&key(1), 4, 12).unwrap(),
            Vec::<u8>::new()
        );
        cache.write_range(&key(1), 4, &bytes(4, 4)).unwrap();
        cache.mark_complete(&key(1), 12).unwrap();
        drop(cache);
        let cache = directory.cache(4096);
        assert_eq!(cache.read_contiguous(&key(1), 1, 11).unwrap(), bytes(1, 11));
        assert_eq!(cache.complete_frames(&key(1)).unwrap(), Some(12));
        let mut other = key(1);
        other.account_id += 1;
        assert!(cache.read_contiguous(&other, 0, 12).unwrap().is_empty());
        other = key(1);
        other.duration += 1;
        assert!(cache.read_contiguous(&other, 0, 12).unwrap().is_empty());
        assert_eq!(cache.ranges(&key(1)).unwrap(), vec![(0, 12)]);
    }
    #[test]
    fn budget_eviction_pins_lowering_and_clear_never_grow_past_limit() {
        let directory = TestDirectory::new();
        let cache = directory.cache(64);
        cache.write_range(&key(1), 0, &bytes(0, 4)).unwrap();
        let pin = cache.pin(&key(1));
        cache.write_range(&key(2), 0, &bytes(0, 4)).unwrap();
        cache.write_range(&key(3), 0, &bytes(0, 4)).unwrap();
        assert!(cache.contains_range(&key(1), 0, 4).unwrap());
        assert!(!cache.contains_range(&key(2), 0, 4).unwrap());
        assert!(cache.stats().used_bytes <= 64);
        assert_eq!(cache.write_range(&key(1), 4, &bytes(4, 20)).unwrap(), 4);
        assert_eq!(cache.stats().used_bytes, 64);
        cache.set_limit(16).unwrap();
        assert!(cache.stats().used_bytes <= 16);
        drop(pin);
        cache.set_limit(0).unwrap();
        assert_eq!(cache.write_range(&key(1), 0, &bytes(0, 2)).unwrap(), 0);
        assert_eq!(cache.stats().used_bytes, 0);
        cache.set_limit(64).unwrap();
        cache.write_range(&key(1), 0, &bytes(0, 2)).unwrap();
        cache.clear().unwrap();
        assert_eq!(cache.stats().used_bytes, 0);
        assert!(cache.set_limit(MAX_LIMIT_BYTES + 1).is_err());
    }
    #[test]
    fn interrupted_partial_frame_is_ignored_and_completed_safely() {
        let directory = TestDirectory::new();
        let cache = directory.cache(1024);
        cache.write_range(&key(1), 0, &bytes(0, 2)).unwrap();
        let path = cache
            .0
            .root
            .join(key(1).name().unwrap())
            .join("00000000000000000000.pcm");
        let mut file = options().append(true).open(&path).unwrap();
        // A crash can leave complete frames plus a partial frame after the
        // committed prefix; neither is readable until its marker is committed.
        file.write_all(&bytes(99, 1)).unwrap();
        file.write_all(&[1, 2, 3]).unwrap();
        drop(file);
        assert_eq!(cache.read_contiguous(&key(1), 0, 10).unwrap(), bytes(0, 2));
        cache.write_range(&key(1), 2, &bytes(2, 2)).unwrap();
        assert_eq!(cache.read_contiguous(&key(1), 0, 10).unwrap(), bytes(0, 4));
        assert!(cache.mark_complete(&key(1), 10).is_err());
        assert!(cache.write_range(&key(1), 0, &[1]).is_err());
    }
    /// A chunk of a synthetic file, which opens with an ID3 tag like VK's.
    fn chunk(index: u64, total: u64) -> Vec<u8> {
        let len = chunk_len(total, index).unwrap();
        let mut bytes: Vec<u8> = (0..len).map(|byte| (byte + index) as u8).collect();
        if index == 0 {
            bytes[..3].copy_from_slice(b"ID3");
        }
        bytes
    }

    #[test]
    fn tracks_left_unplayed_too_long_are_removed_unless_playing() {
        let directory = TestDirectory::new();
        let cache = directory.cache(8 * MEDIA_CHUNK);
        let total = MEDIA_CHUNK;
        let stores: Vec<_> = (1..=3)
            .map(|track| MediaStore::new(cache.clone(), key(track)))
            .collect();
        for store in &stores {
            assert!(store.write(total, 0, &chunk(0, total)));
        }
        // The first two were last played 40 days ago; the second plays now.
        let long_ago = SystemTime::now() - Duration::from_secs(40 * 86_400);
        for track in [1, 2] {
            let used = directory
                .0
                .join("audio")
                .join(key(track).media_name().unwrap())
                .join(".used");
            File::options()
                .write(true)
                .open(used)
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(long_ago))
                .unwrap();
        }
        let playing = stores[1].pin();
        let month = Duration::from_secs(30 * 86_400);
        assert_eq!(cache.remove_unused_for(month).unwrap(), 1);
        assert!(stores[0].complete().is_none());
        assert_eq!(stores[1].complete(), Some(total));
        assert_eq!(stores[2].complete(), Some(total));
        // Once it stops, it goes too; what was played lately stays.
        drop(playing);
        assert_eq!(cache.remove_unused_for(month).unwrap(), 1);
        assert!(stores[1].complete().is_none());
        assert_eq!(cache.remove_unused_for(month).unwrap(), 0);
        assert_eq!(stores[2].complete(), Some(total));
    }

    #[test]
    fn a_first_chunk_that_is_not_audio_is_never_kept() {
        let directory = TestDirectory::new();
        let cache = directory.cache(4 * MEDIA_CHUNK);
        let total = MEDIA_CHUNK + 100;
        let store = MediaStore::new(cache.clone(), key(1));
        // A picture where the track should start is refused...
        let mut picture = chunk(0, total);
        picture[..4].copy_from_slice(&[0xff, 0xd8, 0xff, 0xe0]);
        let (stored, log) =
            crate::diagnostics::capture_for_test(|| store.write(total, 0, &picture));
        assert!(!stored);
        assert!(log.contains("media_chunk_refused not_audio"), "{log}");
        assert!(store.write(total, 1, &chunk(1, total)));
        assert!(store.complete().is_none());
        // ...and one already on disk (left by an older version) is dropped
        // when the cache next opens, so the track is fetched again.
        let folder = directory.0.join("audio").join(key(1).media_name().unwrap());
        atomic_write(&chunk_path(&folder, 0), &picture).unwrap();
        drop((store, cache));
        let cache = directory.cache(4 * MEDIA_CHUNK);
        let store = MediaStore::new(cache.clone(), key(1));
        let (complete, log) = crate::diagnostics::capture_for_test(|| store.complete());
        assert!(complete.is_none());
        assert!(log.contains("media_chunk_dropped not_audio"), "{log}");
        assert!(!chunk_path(&folder, 0).exists());
        assert!(store.write(total, 0, &chunk(0, total)));
        assert_eq!(store.complete(), Some(total));
        assert_eq!(store.read(total, 0), Some(chunk(0, total)));
    }

    #[test]
    fn the_starts_of_audio_files_are_known() {
        for head in [
            &b"ID3\x04\x00"[..],
            &[0xff, 0xfb, 0x90, 0x64],
            &[0xff, 0xf1, 0x50, 0x80],
            b"\x00\x00\x00\x20ftypM4A ",
            b"fLaC",
            b"OggS",
        ] {
            assert!(starts_like_audio(head), "{head:?}");
        }
        for head in [
            &[0xff, 0xd8, 0xff, 0xe0][..],
            b"\x89PNG",
            b"<html>",
            b"#EXTM3U",
            &[0, 0, 0, 0],
            &[],
        ] {
            assert!(!starts_like_audio(head), "{head:?}");
        }
    }

    #[test]
    fn media_chunks_store_a_whole_file_and_a_new_size_replaces_it() {
        let directory = TestDirectory::new();
        let cache = directory.cache(4 * MEDIA_CHUNK);
        let total = 2 * MEDIA_CHUNK + 100;
        let store = MediaStore::new(cache.clone(), key(1));
        assert!(store.total().is_none() && store.complete().is_none());
        assert!(store.write(total, 0, &chunk(0, total)));
        assert!(store.write(total, 2, &chunk(2, total)));
        assert_eq!(store.total(), Some(total));
        assert!(store.complete().is_none());
        assert_eq!(store.contiguous_end(0), MEDIA_CHUNK);
        assert!(store.has_byte(2 * MEDIA_CHUNK + 50) && !store.has_byte(MEDIA_CHUNK));
        assert!(store.read(total, 1).is_none());
        assert!(store.write(total, 1, &chunk(1, total)));
        assert_eq!(store.complete(), Some(total));
        assert_eq!(store.read(total, 2), Some(chunk(2, total)));
        assert_eq!(store.contiguous_end(10), total);
        // A wrong length, or a chunk past the end, is refused.
        assert!(!store.write(total, 1, &chunk(0, total)[..10]));
        assert!(!store.write(total, 3, &[1]));
        // The same file under another account or length is another track.
        let mut other = key(1);
        other.account_id += 1;
        assert!(MediaStore::new(cache.clone(), other).total().is_none());
        // VK sends a file of another size: what was kept goes.
        assert!(store.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        assert_eq!(store.complete(), Some(MEDIA_CHUNK));
        assert!(store.read(total, 2).is_none());
        // The PCM of the same track lives apart and is untouched.
        cache.write_range(&key(1), 0, &bytes(0, 4)).unwrap();
        assert_eq!(store.complete(), Some(MEDIA_CHUNK));
        assert_eq!(cache.ranges(&key(1)).unwrap(), vec![(0, 4)]);
    }

    #[test]
    fn media_chunks_share_the_limit_eviction_and_pins_with_pcm() {
        let directory = TestDirectory::new();
        let cache = directory.cache(2 * MEDIA_CHUNK);
        let total = MEDIA_CHUNK;
        let first = MediaStore::new(cache.clone(), key(1));
        let second = MediaStore::new(cache.clone(), key(2));
        let third = MediaStore::new(cache.clone(), key(3));
        assert!(first.write(total, 0, &chunk(0, total)));
        let pin = first.pin();
        assert!(second.write(total, 0, &chunk(0, total)));
        // Full: the oldest unpinned track makes room, the pinned one stays.
        assert!(third.write(total, 0, &chunk(0, total)));
        assert!(first.complete().is_some() && second.complete().is_none());
        assert!(third.complete().is_some());
        assert!(cache.stats().used_bytes <= 2 * MEDIA_CHUNK);
        drop(pin);
        cache.set_limit(MEDIA_CHUNK / 2).unwrap();
        assert!(cache.stats().used_bytes <= MEDIA_CHUNK / 2);
        // A chunk larger than the whole limit is not stored at all.
        assert!(!first.write(total, 0, &chunk(0, total)));
        cache.set_limit(2 * MEDIA_CHUNK).unwrap();
        assert!(first.write(total, 0, &chunk(0, total)));
        // A clear stops a download that started before it.
        let download = first.at_current_revision().unwrap();
        cache.clear().unwrap();
        assert_eq!(cache.stats().used_bytes, 0);
        assert!(!download.write(total, 0, &chunk(0, total)));
        assert!(first.write(total, 0, &chunk(0, total)));
    }

    #[test]
    fn old_decoded_pcm_is_removed_once_and_original_files_stay() {
        let directory = TestDirectory::new();
        let root = directory.0.join("audio");
        let cache = directory.cache(4 * MEDIA_CHUNK);
        let store = MediaStore::new(cache.clone(), key(2));
        assert!(store.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        cache.write_range(&key(1), 0, &bytes(0, 4)).unwrap();
        // As an older version left it: PCM, and no marker yet.
        fs::remove_file(root.join(MEDIA_FORMAT_MARKER)).unwrap();
        drop(cache);
        let cache = directory.cache(4 * MEDIA_CHUNK);
        assert!(cache.ranges(&key(1)).unwrap().is_empty());
        assert_eq!(store.complete(), Some(MEDIA_CHUNK));
        // Later PCM (an HLS track) is kept on the next start.
        cache.write_range(&key(1), 0, &bytes(0, 4)).unwrap();
        drop(cache);
        let cache = directory.cache(4 * MEDIA_CHUNK);
        assert_eq!(cache.ranges(&key(1)).unwrap(), vec![(0, 4)]);
    }

    #[test]
    fn lazy_open_defers_maintenance_until_maintain_startup_runs_in_one_pass() {
        let directory = TestDirectory::new();
        let root = directory.0.join("audio");
        let cache = AudioCache::test_at(root.clone(), 4 * MEDIA_CHUNK).unwrap();
        let fresh = MediaStore::new(cache.clone(), key(1));
        let stale = MediaStore::new(cache.clone(), key(2));
        let newest = MediaStore::new(cache.clone(), key(3));
        assert!(fresh.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        assert!(stale.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        assert!(newest.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        cache.write_range(&key(4), 0, &bytes(0, 4)).unwrap();

        let long_ago = SystemTime::now() - Duration::from_secs(40 * 86_400);
        let stale_used = root.join(key(2).media_name().unwrap()).join(".used");
        File::options()
            .write(true)
            .open(stale_used)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(long_ago))
            .unwrap();
        // Force startup to also run the one-time PCM cleanup alongside age & limit pruning.
        fs::remove_file(root.join(MEDIA_FORMAT_MARKER)).unwrap();
        drop(cache);

        let lazy = AudioCache::test_at_lazy(root.clone(), MEDIA_CHUNK).unwrap();
        assert!(lazy.needs_startup());
        // Opening lazily must not touch or remove existing files synchronously.
        assert!(!root.join(MEDIA_FORMAT_MARKER).exists());
        assert_eq!(fresh.complete(), Some(MEDIA_CHUNK));
        assert_eq!(stale.complete(), Some(MEDIA_CHUNK));
        assert_eq!(newest.complete(), Some(MEDIA_CHUNK));
        assert_eq!(lazy.ranges(&key(4)).unwrap(), vec![(0, 4)]);

        let (removed_expired, stats) = lazy
            .maintain_startup(Some(Duration::from_secs(30 * 86_400)))
            .unwrap();
        assert!(!lazy.needs_startup());
        assert_eq!(removed_expired, 1);
        assert!(root.join(MEDIA_FORMAT_MARKER).exists());
        assert!(lazy.ranges(&key(4)).unwrap().is_empty());
        assert_eq!(MediaStore::new(lazy.clone(), key(2)).complete(), None);
        assert_eq!(
            MediaStore::new(lazy.clone(), key(3)).complete(),
            Some(MEDIA_CHUNK)
        );
        assert_eq!(stats.limit_bytes, MEDIA_CHUNK);
        assert!(stats.used_bytes <= MEDIA_CHUNK);
        assert_eq!(lazy.stats().used_bytes, stats.used_bytes);
    }

    #[test]
    fn the_player_s_questions_are_answered_from_memory_after_the_first() {
        let directory = TestDirectory::new();
        let cache = directory.cache(4 * MEDIA_CHUNK);
        let total = 2 * MEDIA_CHUNK;
        let store = MediaStore::new(cache.clone(), key(1));
        assert!(store.write(total, 0, &chunk(0, total)));
        assert!(store.write(total, 1, &chunk(1, total)));
        // A chunk gone from under the cache is still believed stored...
        let folder = directory.0.join("audio").join(key(1).media_name().unwrap());
        fs::remove_file(chunk_path(&folder, 1)).unwrap();
        assert_eq!(store.contiguous_end(0), total);
        assert_eq!(store.total(), Some(total));
        // ...until reading it fails: then it is fetched again.
        assert!(store.read(total, 1).is_none());
        assert_eq!(store.contiguous_end(0), MEDIA_CHUNK);
        assert!(store.write(total, 1, &chunk(1, total)));
        assert_eq!(store.read(total, 1), Some(chunk(1, total)));
        // A new instance reads what is on disk.
        let reopened = MediaStore::new(directory.cache(4 * MEDIA_CHUNK), key(1));
        assert_eq!(reopened.complete(), Some(total));
    }

    #[test]
    fn evicted_folders_and_chunk_files_never_stay_behind() {
        let directory = TestDirectory::new();
        let root = directory.0.join("audio");
        let cache = directory.cache(2 * MEDIA_CHUNK);
        for track in 1..=4 {
            let store = MediaStore::new(cache.clone(), key(track));
            assert!(store.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        }
        let leftovers = |root: &Path| {
            fs::read_dir(root)
                .unwrap()
                .flatten()
                .filter(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    name.starts_with(".trash-") || name.starts_with(".chunk-")
                })
                .count()
        };
        assert_eq!(leftovers(&root), 0);
        assert_eq!(cache.stats().used_bytes, 2 * MEDIA_CHUNK);
        cache.clear().unwrap();
        assert_eq!(leftovers(&root), 0);
        // What a crash left between taking out and deleting goes at start.
        let crashed = root.join(".trash-crashed");
        private_dir(&crashed, true).unwrap();
        atomic_write(&crashed.join("00000000.chunk"), &[1]).unwrap();
        atomic_write(&root.join(".chunk-crashed.tmp"), &[1]).unwrap();
        drop(cache);
        let lazy = AudioCache::test_at_lazy(root.clone(), 2 * MEDIA_CHUNK).unwrap();
        // One this run is still writing stays.
        let writing = root.join(format!("{}now.tmp", *CHUNK_PREFIX));
        atomic_write(&writing, &[1]).unwrap();
        lazy.maintain_startup(None).unwrap();
        assert_eq!(leftovers(&root), 1);
        assert!(writing.exists());
    }

    #[test]
    fn in_memory_index_tracks_media_chunks_replacements_dropped_bad_chunks_and_evictions() {
        let directory = TestDirectory::new();
        let root = directory.0.join("audio");
        let cache = AudioCache::test_at(root.clone(), 4 * MEDIA_CHUNK).unwrap();
        let total = 2 * MEDIA_CHUNK + 100;
        let first = MediaStore::new(cache.clone(), key(1));
        assert!(first.write(total, 0, &chunk(0, total)));
        assert!(first.write(total, 2, &chunk(2, total)));
        assert_eq!(cache.stats().used_bytes, MEDIA_CHUNK + 100);

        // Size change deletes the old chunks and updates the cached byte total.
        assert!(first.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        assert_eq!(cache.stats().used_bytes, MEDIA_CHUNK);

        // A corrupt 0.chunk found when the cache next opens is dropped, and
        // its length leaves the index too.
        let folder = root.join(key(1).media_name().unwrap());
        let mut picture = chunk(0, MEDIA_CHUNK);
        picture[..4].copy_from_slice(&[0xff, 0xd8, 0xff, 0xe0]);
        atomic_write(&chunk_path(&folder, 0), &picture).unwrap();
        drop((first, cache));
        let cache = AudioCache::test_at(root.clone(), 4 * MEDIA_CHUNK).unwrap();
        let first = MediaStore::new(cache.clone(), key(1));
        assert!(first.complete().is_none());
        assert_eq!(cache.stats().used_bytes, 0);

        // Filling, evicting, lowering limit, and clearing keep stats identical to disk.
        let second = MediaStore::new(cache.clone(), key(2));
        let third = MediaStore::new(cache.clone(), key(3));
        assert!(first.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        assert!(second.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        assert!(third.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        assert_eq!(cache.stats().used_bytes, 3 * MEDIA_CHUNK);
        cache.set_limit(MEDIA_CHUNK).unwrap();
        assert_eq!(cache.stats().used_bytes, MEDIA_CHUNK);
        cache.clear().unwrap();
        assert_eq!(cache.stats().used_bytes, 0);
    }

    #[cfg(unix)]
    #[test]
    fn private_files_and_symlink_rejection() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = TestDirectory::new();
        let cache = directory.cache(1024);
        cache.write_range(&key(1), 0, &bytes(0, 2)).unwrap();
        let track = cache.0.root.join(key(1).name().unwrap());
        let segment = track.join("00000000000000000000.pcm");
        assert_eq!(
            fs::metadata(&track).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&segment).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let alias = track.join("00000000000000000100.pcm");
        symlink(&segment, &alias).unwrap();
        assert!(cache.read_contiguous(&key(1), 100, 1).is_err());
    }

    #[test]
    fn stored_tracks_are_read_while_the_cache_is_listed_at_start() {
        let directory = TestDirectory::new();
        let cache = directory.cache(4 * MEDIA_CHUNK);
        let store = MediaStore::new(cache.clone(), key(1));
        assert!(store.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        let folder = cache.0.root.join(key(1).media_name().unwrap());
        let cache = AudioCache::test_at_lazy(cache.0.root.clone(), 4 * MEDIA_CHUNK).unwrap();
        // Another thread has the cache: listing it does not wait.
        let state = cache.0.state.lock().unwrap();
        let listed = cache.scan_tracks(false).unwrap();
        assert_eq!(
            listed.iter().map(|track| track.bytes).sum::<u64>(),
            MEDIA_CHUNK
        );
        drop(state);

        // What is stored after the listing counts, too.
        let second = MediaStore::new(cache.clone(), key(2));
        assert!(second.write(MEDIA_CHUNK, 0, &chunk(0, MEDIA_CHUNK)));
        let mut trash = Trash::new();
        let (_, stats) = cache
            .maintain_startup_locked(None, Some(listed), &mut trash)
            .unwrap();
        assert_eq!(stats.used_bytes, 2 * MEDIA_CHUNK);

        // An unfinished write may be going on: only a locked start removes it.
        let unfinished = folder.join(".range-unfinished.tmp");
        atomic_write(&unfinished, &[0]).unwrap();
        let cache = AudioCache::test_at_lazy(cache.0.root.clone(), 4 * MEDIA_CHUNK).unwrap();
        assert!(cache.scan_tracks(false).is_err());
        assert!(unfinished.exists());
        let (_, stats) = cache.maintain_startup(None).unwrap();
        assert_eq!(stats.used_bytes, 2 * MEDIA_CHUNK);
        assert!(!unfinished.exists());
    }
}
