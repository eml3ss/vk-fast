//! Music files from a folder on this computer, shown as the "Local tracks"
//! playlist in the sidebar library and played like any other track.
//!
//! A scan walks the chosen folder on a worker thread, reads each audio
//! file's tags and length with Symphonia (the decoder already in use, no
//! other library), and keeps its cover: the picture inside the file, or a
//! `cover.jpg`-like file beside it, copied into the app's cache so the cover
//! cache reads only from there (`cover_allowed`). Nothing is sent anywhere.
//!
//! A local track is a `Track` with owner 0 and a negative ID made from its
//! path: code talking to VK leaves such keys alone (VK's own are never so),
//! and the metadata caches do not keep them. Its link is the path behind
//! `PREFIX`, which the player opens as a file.

use crate::model::{ArtistRef, Track};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use symphonia::core::{
    formats::{FormatOptions, FormatReader, probe::Hint},
    io::MediaSourceStream,
    meta::{MetadataOptions, MetadataRevision, StandardTag, StandardVisualKey, Visual},
};

/// What a local track's link starts with; the rest is its file's path.
pub const PREFIX: &str = "local-file:";

/// Audio files the decoder plays, by extension.
const EXTENSIONS: &[&str] = &["mp3", "flac", "m4a", "aac", "ogg", "oga", "wav"];
/// Pictures beside the files that stand for their album's cover.
const COVER_FILES: &[&str] = &["cover", "folder", "front", "album", "albumart"];
const COVER_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];
/// A scan stops after this many files, or this deep.
const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 32;
/// The largest cover kept, in bytes.
const MAX_COVER_BYTES: usize = 16 * 1024 * 1024;
/// Text from tags is cut to this many characters.
const MAX_TEXT: usize = 512;

/// Whether `track` is a file from this computer.
pub fn is_local(track: &Track) -> bool {
    is_local_key(track.key())
}

pub fn is_local_key(key: (i64, i64)) -> bool {
    key.0 == 0 && key.1 < 0
}

/// The file a local track plays.
pub fn file_of(link: &str) -> Option<PathBuf> {
    let path = PathBuf::from(link.strip_prefix(PREFIX)?);
    path.is_absolute().then_some(path)
}

/// FNV-1a: the same on every run and platform, unlike std's hasher.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A local track's key: owner 0 and a negative ID from its path.
pub fn key_of(path: &str) -> (i64, i64) {
    (0, -((fnv(path.as_bytes()) >> 1) as i64) - 1)
}

/// Where covers of local files are kept: the only place the cover cache
/// reads a file from.
static COVERS: OnceLock<PathBuf> = OnceLock::new();

fn covers_dir() -> Option<&'static Path> {
    COVERS
        .get_or_init(|| {
            cache_base()
                .map(|dir| dir.join("local-music").join("covers"))
                .unwrap_or_default()
        })
        .to_str()
        .filter(|dir| !dir.is_empty())
        .map(Path::new)
}

/// A local file saved to My music: when, and above which of VK's tracks
/// (the one first in My music then), so it stays at that place among them
/// and newer likes come above it, as in VK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Like {
    pub key: (i64, i64),
    /// Unix seconds.
    pub at: i64,
    pub above: Option<(i64, i64)>,
    /// Below which of VK's tracks it was put, when none of VK's was below
    /// it (the end of what was loaded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<(i64, i64)>,
}

/// Where the local files playlist's own cover is kept: beside the
/// preferences, not in the cache, so clearing the cache keeps it.
static PLAYLIST_COVER: OnceLock<PathBuf> = OnceLock::new();

pub fn playlist_cover_dir() -> Option<&'static Path> {
    PLAYLIST_COVER
        .get_or_init(|| {
            if crate::TESTING {
                return std::env::temp_dir().join("vk-fast-test-local-playlist");
            }
            crate::storage::app_paths::config_dir()
                .map(|dir| dir.join("local-music"))
                .unwrap_or_default()
        })
        .to_str()
        .filter(|dir| !dir.is_empty())
        .map(Path::new)
}

/// A cover file's name as kept: `cover<hex>.jpg`, nothing else.
pub fn valid_cover_name(name: &str) -> bool {
    name.len() <= 40
        && name
            .strip_prefix("cover")
            .and_then(|rest| rest.strip_suffix(".jpg"))
            .is_some_and(|hex| !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The address the cover cache reads the playlist's cover `name` from.
pub fn playlist_cover_url(name: &str) -> Option<String> {
    if !valid_cover_name(name) {
        return None;
    }
    reqwest::Url::from_file_path(playlist_cover_dir()?.join(name))
        .ok()
        .map(String::from)
}

/// Keeps `jpeg` as the playlist's cover in `dir` under a new name (the
/// cover cache knows images by address, so a new picture needs a new one),
/// written whole before it shows, and removes the covers before it.
pub fn save_playlist_cover(dir: &Path, jpeg: &[u8]) -> io::Result<String> {
    fs::create_dir_all(dir)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let name = format!("cover{:x}.jpg", stamp as u64);
    let part = dir.join(format!("{name}.part"));
    fs::write(&part, jpeg)?;
    fs::rename(&part, dir.join(&name))?;
    remove_playlist_covers(dir, Some(&name));
    Ok(name)
}

/// Removes the playlist's covers in `dir`, all but `keep`.
pub fn remove_playlist_covers(dir: &Path, keep: Option<&str>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if valid_cover_name(name) && Some(name) != keep {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The app's cache folder; tests keep to a temporary one.
fn cache_base() -> Option<PathBuf> {
    if crate::TESTING {
        return Some(std::env::temp_dir().join("vk-fast-test-local-music"));
    }
    crate::storage::app_paths::cache_dir().ok()
}

/// Whether the cover cache may read `url`: a file among the kept covers.
pub fn cover_allowed(url: &reqwest::Url) -> bool {
    if url.scheme() != "file" {
        return false;
    }
    let Ok(path) = url.to_file_path() else {
        return false;
    };
    let parent = path.parent();
    if parent.is_some() && parent == playlist_cover_dir() {
        return path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(valid_cover_name);
    }
    let Some(dir) = covers_dir() else {
        return false;
    };
    parent == Some(dir)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
            })
}

/// A cover the system's media controls may show: VK's (or a found one) over
/// HTTPS, or a local file's kept cover. Any other file stays private.
pub fn controls_cover(value: &str) -> Option<String> {
    crate::model::valid_cover_url(value).or_else(|| system_cover(value))
}

/// `value` as a cover the system's media controls may show: a file among
/// the kept covers, as its `file://` address.
pub fn system_cover(value: &str) -> Option<String> {
    let url = reqwest::Url::parse(value).ok()?;
    cover_allowed(&url).then(|| url.to_string())
}

/// A kept cover's bytes, for the cover cache.
pub fn read_cover(url: &reqwest::Url, limit: u64) -> Option<Vec<u8>> {
    if !cover_allowed(url) {
        return None;
    }
    let file = fs::File::open(url.to_file_path().ok()?).ok()?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

/// What a scan found.
pub struct Scan {
    pub tracks: Vec<Track>,
    /// The album tag of each track that has one, by its key: VK's
    /// `subtitle` is part of the title, and its album is VK's release.
    pub albums: Albums,
    /// Audio files it could not read.
    pub unreadable: usize,
    /// It stopped at `MAX_FILES`.
    pub capped: bool,
}

/// Files read before, by path, with the size and modification time they
/// had: a rescan reads again only what is new or changed.
pub type Memo = std::collections::HashMap<String, (u64, Option<std::time::SystemTime>, FileTrack)>;

/// A file as read: its track and album tag.
pub type FileTrack = (Track, Option<String>);

/// Album tags by track key.
pub type Albums = std::collections::HashMap<(i64, i64), String>;

/// Walks `root` for audio files and reads them, on the calling thread
/// (a worker's); `canceled` stops it between files. Files in `memo` that did
/// not change are not read again; `memo` is left with the files found.
pub fn scan(root: &Path, canceled: &AtomicBool, memo: &mut Memo) -> Scan {
    let covers = covers_dir();
    if let Some(covers) = covers {
        let _ = fs::create_dir_all(covers);
    }
    let mut files = Vec::new();
    let mut capped = false;
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if canceled.load(Ordering::Acquire) {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            // Hidden folders and files: trash, thumbnails, app data.
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            // Not followed through links: a link back up would loop.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if kind.is_file() && audio_extension(&path).is_some() {
                if files.len() >= MAX_FILES {
                    capped = true;
                    break;
                }
                files.push(path);
            }
        }
        if capped {
            break;
        }
    }
    // In the folder's own order: albums stay together, tracks in their order.
    files.sort_by_key(|path| path.to_string_lossy().to_lowercase());
    let mut tracks = Vec::with_capacity(files.len());
    let mut albums = Albums::new();
    let mut unreadable = 0;
    let mut kept = Memo::with_capacity(files.len());
    for path in files {
        if canceled.load(Ordering::Acquire) {
            // Cut short: what was known stays known.
            kept.extend(memo.drain());
            break;
        }
        let Some(text) = path.to_str() else {
            unreadable += 1;
            continue;
        };
        let stamp = fs::metadata(&path)
            .map(|meta| (meta.len(), meta.modified().ok()))
            .unwrap_or((0, None));
        let known = memo
            .remove(text)
            .filter(|(len, modified, _)| (*len, *modified) == stamp && modified.is_some());
        let track = match known {
            Some((.., track)) => Some(track),
            // A damaged file that trips the tag reader is skipped alone.
            None => std::panic::catch_unwind(|| read_track(&path, covers))
                .ok()
                .flatten(),
        };
        match track {
            Some((track, album)) => {
                if let Some(album) = &album {
                    albums.insert(track.key(), album.clone());
                }
                kept.insert(text.to_owned(), (stamp.0, stamp.1, (track.clone(), album)));
                tracks.push(track);
            }
            None => unreadable += 1,
        }
    }
    *memo = kept;
    Scan {
        tracks,
        albums,
        unreadable,
        capped,
    }
}

fn audio_extension(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    EXTENSIONS
        .contains(&extension.as_str())
        .then_some(extension)
}

/// What a file's tags say.
#[derive(Default, Debug, PartialEq)]
struct Tags {
    title: Option<String>,
    artist: Option<String>,
    album_artist: Option<String>,
    album: Option<String>,
}

impl Tags {
    fn read(&mut self, revision: &MetadataRevision) {
        let containers = std::iter::once(&revision.media)
            .chain(revision.per_track.iter().map(|track| &track.metadata));
        for container in containers {
            for tag in &container.tags {
                let (slot, value) = match &tag.std {
                    Some(StandardTag::TrackTitle(value)) => (&mut self.title, value),
                    Some(StandardTag::Artist(value)) => (&mut self.artist, value),
                    Some(StandardTag::AlbumArtist(value)) => (&mut self.album_artist, value),
                    Some(StandardTag::Album(value)) => (&mut self.album, value),
                    _ => continue,
                };
                if slot.is_none() {
                    *slot = clean(value);
                }
            }
        }
    }
}

/// Tag text made fit to show: no control characters, trimmed, bounded.
fn clean(value: &str) -> Option<String> {
    let text: String = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TEXT)
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The front cover among `visuals`, else the first.
fn best_visual(visuals: &[Visual]) -> Option<&Visual> {
    visuals
        .iter()
        .find(|visual| visual.usage == Some(StandardVisualKey::FrontCover))
        .or_else(|| visuals.first())
        .filter(|visual| !visual.data.is_empty() && visual.data.len() <= MAX_COVER_BYTES)
}

fn read_track(path: &Path, covers: Option<&Path>) -> Option<FileTrack> {
    // A path that is not text cannot travel as the track's link.
    let text = path.to_str()?;
    let extension = audio_extension(path)?;
    let file = fs::File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(&extension);
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;
    let mut tags = Tags::default();
    let mut cover = None;
    let mut metadata = format.metadata();
    let mut revisions = Vec::new();
    while let Some(revision) = metadata.pop() {
        revisions.push(revision);
    }
    if let Some(revision) = metadata.current() {
        revisions.push(revision.clone());
    }
    for revision in &revisions {
        tags.read(revision);
        if cover.is_none() {
            let visuals = std::iter::once(&revision.media)
                .chain(revision.per_track.iter().map(|track| &track.metadata))
                .flat_map(|container| container.visuals.iter())
                .cloned()
                .collect::<Vec<_>>();
            cover = best_visual(&visuals).map(|visual| visual.data.to_vec());
        }
    }
    let meta = fs::metadata(path).ok();
    let size = meta.as_ref().map_or(0, fs::Metadata::len);
    // When the file came into the folder: its creation time where the
    // system keeps one, else its last change.
    let added = meta
        .as_ref()
        .and_then(|meta| meta.created().or_else(|_| meta.modified()).ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_secs() as i64);
    let duration = duration(format.as_mut(), size);
    let cover_url = covers.and_then(|covers| {
        let bytes = cover.or_else(|| folder_cover(path))?;
        keep_cover(covers, &bytes)
    });
    let title = tags.title.unwrap_or_else(|| {
        path.file_stem()
            .and_then(|stem| clean(&stem.to_string_lossy()))
            .unwrap_or_default()
    });
    let artist = tags.artist.or(tags.album_artist).unwrap_or_default();
    let (owner_id, id) = key_of(text);
    let track = Track {
        id,
        owner_id,
        artists: split_artists(&artist)
            .into_iter()
            .map(|name| ArtistRef {
                id: String::new(),
                name,
            })
            .collect(),
        artist,
        title,
        subtitle: None,
        duration,
        url: Some(format!("{PREFIX}{text}")),
        cover_url,
        album: None,
        library_liked: None,
        release_key: None,
        library_source_key: None,
        unavailable: None,
        added,
        explicit: false,
    };
    Some((track, tags.album))
}

/// "A, B & C feat. D" and "A; B" (Vorbis keeps several in one) as names.
fn split_artists(artist: &str) -> Vec<String> {
    artist
        .split([';', '/'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .take(16)
        .collect()
}

/// The length in whole seconds: from the container, else estimated from
/// the first packets' size against the file's (a constant-bitrate MP3
/// without a header saying how long it is).
fn duration(format: &mut dyn FormatReader, size: u64) -> u32 {
    let Some(track) = format.default_track(symphonia::core::formats::TrackType::Audio) else {
        return 0;
    };
    let id = track.id;
    let base = track.time_base;
    if let Some(seconds) = base
        .zip(track.duration)
        .and_then(|(base, duration)| base.calc_duration(duration))
        .map(|time| time.as_secs_f64())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
    {
        return seconds.round().min(f64::from(u32::MAX)) as u32;
    }
    let Some(base) = base else {
        return 0;
    };
    let total = size as f64;
    let (mut bytes, mut seconds) = (0usize, 0.0);
    for _ in 0..64 {
        let Ok(Some(packet)) = format.next_packet() else {
            break;
        };
        if packet.track_id != id {
            continue;
        }
        bytes += packet.data.len();
        seconds += base
            .calc_duration(packet.dur)
            .map_or(0.0, |time| time.as_secs_f64());
    }
    if bytes == 0 || seconds <= 0.0 || total <= 0.0 {
        return 0;
    }
    (total / (bytes as f64 / seconds))
        .round()
        .min(f64::from(u32::MAX)) as u32
}

/// A picture beside the file standing for its album's cover.
fn folder_cover(path: &Path) -> Option<Vec<u8>> {
    let dir = path.parent()?;
    let entries = fs::read_dir(dir).ok()?;
    let mut found: Option<(usize, PathBuf)> = None;
    for entry in entries.flatten() {
        let candidate = entry.path();
        let (Some(stem), Some(extension)) = (
            candidate.file_stem().and_then(|stem| stem.to_str()),
            candidate.extension().and_then(|ext| ext.to_str()),
        ) else {
            continue;
        };
        let (stem, extension) = (stem.to_ascii_lowercase(), extension.to_ascii_lowercase());
        if !COVER_EXTENSIONS.contains(&extension.as_str()) {
            continue;
        }
        if let Some(rank) = COVER_FILES.iter().position(|name| *name == stem)
            && found.as_ref().is_none_or(|(best, _)| rank < *best)
        {
            found = Some((rank, candidate));
        }
    }
    let file = fs::File::open(found?.1).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_COVER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_COVER_BYTES).then_some(bytes)
}

/// Keeps a cover's bytes among the covers, named by their content (one
/// file for an album's tracks), and gives its address.
fn keep_cover(covers: &Path, bytes: &[u8]) -> Option<String> {
    let name = format!("{:016x}.img", fnv(bytes));
    let path = covers.join(name);
    if !path.exists() {
        // Written whole under another name first: a scan cut short never
        // leaves half a picture.
        let partial = path.with_extension("part");
        fs::write(&partial, bytes).ok()?;
        fs::rename(&partial, &path).ok()?;
    }
    reqwest::Url::from_file_path(&path)
        .ok()
        .map(|url| url.to_string())
}

/// How long the folder must stay still after a change before it is
/// scanned again: copying an album is many changes.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(1);

/// What the worker reports.
pub enum Update {
    Scanning,
    Done {
        tracks: std::sync::Arc<[Track]>,
        albums: std::sync::Arc<Albums>,
        unreadable: usize,
        capped: bool,
    },
    /// The folder is not there (or cannot be read).
    Missing,
}

/// The chosen folder, scanned on a worker and scanned again whenever the
/// system reports a change in it (inotify on Linux, ReadDirectoryChanges on
/// Windows, through `notify`; no polling). Dropping it stops both.
pub struct Library {
    updates: std::sync::mpsc::Receiver<Update>,
    canceled: std::sync::Arc<AtomicBool>,
    /// Wakes the worker, which sleeps until the folder changes.
    wake: std::sync::mpsc::Sender<()>,
}

impl Library {
    /// Starts on `root`; `repaint` wakes the window when an update is in.
    pub fn start(root: PathBuf, repaint: impl Fn() + Send + 'static) -> Option<Self> {
        Self::start_with(root, repaint, watch)
    }

    fn start_with(
        root: PathBuf,
        repaint: impl Fn() + Send + 'static,
        watch: impl FnOnce(&Path, std::sync::mpsc::Sender<()>) -> Option<notify::RecommendedWatcher>
        + Send
        + 'static,
    ) -> Option<Self> {
        use std::sync::{Arc, mpsc};
        let canceled = Arc::new(AtomicBool::new(false));
        let (changes, changed) = mpsc::channel::<()>();
        let (send, updates) = mpsc::channel();
        let wake = changes.clone();
        let worker_canceled = canceled.clone();
        std::thread::Builder::new()
            .name("vk-local-music".into())
            .spawn(move || {
                let mut memo = Memo::new();
                let _ = send.send(Update::Scanning);
                repaint();
                // Before the first scan, so no change is missed. On Linux
                // this walks every folder inside, so it takes a while.
                let watcher = watch(&root, changes);
                if watcher.is_none() {
                    crate::diagnostics::event("local music", "folder not watched");
                }
                loop {
                    let started = std::time::Instant::now();
                    let update = if root.is_dir() {
                        let scan = scan(&root, &worker_canceled, &mut memo);
                        crate::diagnostics::event(
                            "local music",
                            &format!(
                                "scan tracks={} unreadable={} capped={} ms={}",
                                scan.tracks.len(),
                                scan.unreadable,
                                scan.capped,
                                started.elapsed().as_millis()
                            ),
                        );
                        Update::Done {
                            tracks: scan.tracks.into(),
                            albums: std::sync::Arc::new(scan.albums),
                            unreadable: scan.unreadable,
                            capped: scan.capped,
                        }
                    } else {
                        crate::diagnostics::event("local music", "folder missing");
                        Update::Missing
                    };
                    if worker_canceled.load(Ordering::Acquire) || send.send(update).is_err() {
                        return;
                    }
                    repaint();
                    // Asleep until the system reports a change, then until
                    // the folder settles.
                    if watcher.is_none()
                        || changed.recv().is_err()
                        || worker_canceled.load(Ordering::Acquire)
                    {
                        return;
                    }
                    while changed.recv_timeout(SETTLE).is_ok() {}
                    if worker_canceled.load(Ordering::Acquire) {
                        return;
                    }
                    let _ = send.send(Update::Scanning);
                    repaint();
                }
            })
            .ok()?;
        Some(Self {
            updates,
            canceled,
            wake,
        })
    }

    /// The updates since the last call, oldest first.
    pub fn poll(&self) -> Vec<Update> {
        self.updates.try_iter().collect()
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
        let _ = self.wake.send(());
    }
}

/// Reports changes under `root` to `changes`; reading files (the scan's own
/// opens and access times) is not a change, or each scan would start the
/// next.
fn watch(root: &Path, changes: std::sync::mpsc::Sender<()>) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| changes_files(&event)) {
            let _ = changes.send(());
        }
    })
    .ok()?;
    watcher.watch(root, notify::RecursiveMode::Recursive).ok()?;
    Some(watcher)
}

fn changes_files(event: &notify::Event) -> bool {
    use notify::{EventKind, event::ModifyKind};
    event.need_rescan()
        || matches!(
            event.kind,
            EventKind::Any
                | EventKind::Create(_)
                | EventKind::Remove(_)
                | EventKind::Modify(ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Name(_))
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use symphonia::core::meta::{MetadataBuilder, MetadataInfo, RawTag, Tag};

    /// Watching a folder walks all of it on Linux: seconds for a large one
    /// on a slow disk, and the interface thread starts the scan.
    #[test]
    fn starting_on_a_folder_never_waits_for_its_watch() {
        let root = tempfile::tempdir().unwrap();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (ended, end) = std::sync::mpsc::channel();
        let library = Library::start_with(
            root.path().into(),
            || {},
            move |_, _| {
                let released = held.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
                let _ = ended.send(released);
                None
            },
        );
        let _ = release.send(());
        assert!(end.recv().unwrap(), "the start waited for the watch");
        drop(library);
    }

    #[test]
    fn local_keys_are_stable_negative_and_apart_from_vk_ones() {
        let key = key_of("/music/album/01 track.flac");
        assert_eq!(key, key_of("/music/album/01 track.flac"));
        assert_ne!(key, key_of("/music/album/02 track.flac"));
        assert!(is_local_key(key));
        assert!(key.1 < 0);
        // VK's own: never owner 0 with a negative ID.
        assert!(!is_local_key((123, 456)));
        assert!(!is_local_key((-123, 456)));
        assert!(!is_local_key((0, 5)));
    }

    #[test]
    fn a_local_link_names_an_absolute_file_only() {
        let link = format!("{PREFIX}/music/a.mp3");
        assert_eq!(file_of(&link), Some(PathBuf::from("/music/a.mp3")));
        assert_eq!(file_of(&format!("{PREFIX}a.mp3")), None);
        assert_eq!(file_of("https://cdn.example.invalid/a.mp3"), None);
    }

    #[test]
    fn tags_fill_each_field_once_and_are_cleaned() {
        let tag = |std: StandardTag| Tag::new_std(RawTag::new("x", "x"), std);
        let mut builder = MetadataBuilder::new(MetadataInfo {
            metadata: symphonia::core::meta::MetadataId::new(symphonia::core::common::FourCc::new(
                *b"test",
            )),
            short_name: "test",
            long_name: "test",
        });
        builder
            .add_tag(tag(StandardTag::TrackTitle(Arc::new(
                "  Synthetic\ntitle ".into(),
            ))))
            .add_tag(tag(StandardTag::TrackTitle(Arc::new("Second".into()))))
            .add_tag(tag(StandardTag::AlbumArtist(Arc::new(
                "Synthetic Band".into(),
            ))))
            .add_tag(tag(StandardTag::Album(Arc::new("   ".into()))));
        let mut tags = Tags::default();
        tags.read(&builder.build());
        assert_eq!(
            tags,
            Tags {
                title: Some("Synthetic title".into()),
                artist: None,
                album_artist: Some("Synthetic Band".into()),
                album: None,
            }
        );
    }

    #[test]
    fn only_kept_covers_may_be_read() {
        let Some(dir) = covers_dir() else {
            return;
        };
        let kept = reqwest::Url::from_file_path(dir.join("0123456789abcdef.img")).unwrap();
        assert!(cover_allowed(&kept));
        for outside in [
            reqwest::Url::from_file_path(dir.join("..").join("0123456789abcdef.img")).unwrap(),
            reqwest::Url::from_file_path("/etc/passwd").unwrap(),
            reqwest::Url::parse("https://example.invalid/0123456789abcdef.img").unwrap(),
        ] {
            assert!(!cover_allowed(&outside), "{outside}");
        }
    }

    #[test]
    fn the_media_controls_get_kept_covers_and_no_other_file() {
        let Some(dir) = covers_dir() else {
            return;
        };
        let kept = reqwest::Url::from_file_path(dir.join("0123456789abcdef.img")).unwrap();
        assert_eq!(
            controls_cover(kept.as_str()).as_deref(),
            Some(kept.as_str())
        );
        assert!(controls_cover("file:///etc/passwd").is_none());
        let vk = "https://sun9-1.userapi.com/example/cover.jpg";
        assert_eq!(controls_cover(vk).as_deref(), Some(vk));
    }

    #[test]
    fn the_playlists_own_cover_is_kept_under_a_new_name_and_only_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let first = save_playlist_cover(dir.path(), b"first").unwrap();
        assert!(valid_cover_name(&first));
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = save_playlist_cover(dir.path(), b"second").unwrap();
        assert_ne!(first, second);
        assert!(!dir.path().join(&first).exists());
        assert_eq!(fs::read(dir.path().join(&second)).unwrap(), b"second");
        remove_playlist_covers(dir.path(), None);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        for name in [
            "cover.jpg",
            "coverzz.jpg",
            "cover1.png",
            "../cover1.jpg",
            "x1.jpg",
        ] {
            assert!(!valid_cover_name(name), "{name}");
        }
        let kept = playlist_cover_url("cover1f.jpg").unwrap();
        assert!(cover_allowed(&reqwest::Url::parse(&kept).unwrap()));
        let other =
            reqwest::Url::from_file_path(playlist_cover_dir().unwrap().join("notes.txt")).unwrap();
        assert!(!cover_allowed(&other));
        assert!(playlist_cover_url("../cover1f.jpg").is_none());
    }

    #[test]
    fn a_folder_is_scanned_for_audio_files_only() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir_all(folder.path().join("album")).unwrap();
        fs::create_dir_all(folder.path().join(".hidden")).unwrap();
        fs::write(folder.path().join("album/notes.txt"), "not audio").unwrap();
        fs::write(folder.path().join(".hidden/a.mp3"), "hidden").unwrap();
        // Named as audio but not: counted as unreadable, not as a track.
        fs::write(folder.path().join("album/broken.mp3"), "not an mp3").unwrap();
        let scan = scan(folder.path(), &AtomicBool::new(false), &mut Memo::new());
        assert!(scan.tracks.is_empty());
        assert_eq!(scan.unreadable, 1);
        assert!(!scan.capped);
    }

    #[test]
    fn several_artists_in_one_tag_are_split() {
        assert_eq!(split_artists("A; B / C"), vec!["A", "B", "C"]);
        assert!(split_artists("   ").is_empty());
    }

    #[test]
    fn reading_files_is_not_a_change_but_writing_and_renaming_are() {
        use notify::{
            Event, EventKind,
            event::{AccessKind, CreateKind, MetadataKind, ModifyKind, RenameMode},
        };
        let event = |kind| Event::new(kind).add_path(PathBuf::from("/music/a.mp3"));
        assert!(!changes_files(&event(EventKind::Access(AccessKind::Any))));
        assert!(!changes_files(&event(EventKind::Modify(
            ModifyKind::Metadata(MetadataKind::AccessTime)
        ))));
        assert!(changes_files(&event(EventKind::Create(CreateKind::File))));
        assert!(changes_files(&event(EventKind::Modify(ModifyKind::Name(
            RenameMode::Both
        )))));
    }

    #[test]
    fn an_unchanged_file_is_not_read_again() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.mp3");
        fs::write(&path, "not an mp3").unwrap();
        let text = path.to_str().unwrap().to_owned();
        let stamp = fs::metadata(&path).unwrap();
        let mut known = read_track_stub(&text);
        known.title = "Known before".into();
        let mut memo = Memo::new();
        memo.insert(
            text.clone(),
            (stamp.len(), stamp.modified().ok(), (known.clone(), None)),
        );
        // The file itself is not audio: only the memo makes it a track.
        let found = scan(folder.path(), &AtomicBool::new(false), &mut memo);
        assert_eq!(found.tracks.len(), 1);
        assert_eq!(found.tracks[0].title, "Known before");
        assert!(memo.contains_key(&text));
        // Changed since: read again (and, not being audio, dropped).
        fs::write(&path, "changed, still not an mp3").unwrap();
        let found = scan(folder.path(), &AtomicBool::new(false), &mut memo);
        assert!(found.tracks.is_empty());
        assert!(memo.is_empty());
    }

    fn read_track_stub(path: &str) -> Track {
        let (owner_id, id) = key_of(path);
        Track {
            id,
            owner_id,
            artist: String::new(),
            title: String::new(),
            subtitle: None,
            duration: 1,
            url: Some(format!("{PREFIX}{path}")),
            cover_url: None,
            artists: Vec::new(),
            album: None,
            library_liked: None,
            release_key: None,
            library_source_key: None,
            unavailable: None,
            added: None,
            explicit: false,
        }
    }

    /// An MP3 of about `seconds` of silence (MPEG-1 Layer III, 128 kbit/s,
    /// 44.1 kHz mono), its title and artist in an ID3v2.3 tag when given.
    fn synthetic_mp3(seconds: u32, title: &str, artist: &str) -> Vec<u8> {
        let mut frames = Vec::new();
        let frame = {
            let mut frame = vec![0u8; 417];
            frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0xc0]);
            frame
        };
        // 1152 samples a frame.
        for _ in 0..(seconds * 44_100).div_ceil(1152) {
            frames.extend_from_slice(&frame);
        }
        if title.is_empty() && artist.is_empty() {
            return frames;
        }
        let text_frame = |id: &[u8; 4], value: &str| {
            let mut body = vec![0u8]; // ISO-8859-1
            body.extend(value.as_bytes());
            let mut out = id.to_vec();
            out.extend((body.len() as u32).to_be_bytes());
            out.extend([0, 0]);
            out.extend(body);
            out
        };
        let mut tags = text_frame(b"TIT2", title);
        tags.extend(text_frame(b"TPE1", artist));
        tags.extend(text_frame(b"TALB", "Synthetic album"));
        let size = tags.len() as u32;
        let mut out = b"ID3\x03\x00\x00".to_vec();
        // Four 7-bit bytes.
        out.extend([
            (size >> 21 & 0x7f) as u8,
            (size >> 14 & 0x7f) as u8,
            (size >> 7 & 0x7f) as u8,
            (size & 0x7f) as u8,
        ]);
        out.extend(tags);
        out.extend(frames);
        out
    }

    #[test]
    fn a_files_tags_and_length_make_its_track() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("track.mp3");
        fs::write(
            &path,
            synthetic_mp3(3, "Synthetic title", "Synthetic artist"),
        )
        .unwrap();
        let found = scan(folder.path(), &AtomicBool::new(false), &mut Memo::new());
        assert_eq!(found.unreadable, 0);
        let track = &found.tracks[0];
        assert_eq!(track.title, "Synthetic title");
        assert_eq!(track.artist, "Synthetic artist");
        assert_eq!(track.duration, 3);
        // The date the file came in, for the list's date column.
        assert!(track.added.is_some_and(|added| added > 1_600_000_000));
        // The album tag apart from the title, which VK's subtitle extends.
        assert_eq!(track.subtitle, None);
        assert_eq!(
            found.albums.get(&track.key()).map(String::as_str),
            Some("Synthetic album")
        );
        assert!(is_local(track));
        assert_eq!(track.url.as_deref().and_then(file_of), Some(path.clone()));
        // Without tags, the file's name stands for its title.
        let bare = folder.path().join("Bare name.mp3");
        fs::write(&bare, synthetic_mp3(1, "", "")).unwrap();
        let found = scan(folder.path(), &AtomicBool::new(false), &mut Memo::new());
        assert!(found.tracks.iter().any(|track| track.title == "Bare name"));
    }
}
