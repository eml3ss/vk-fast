use super::{
    PREROLL,
    hls::Hls,
    mp3, mp4,
    net::{Initial, Net, Reply, invalid},
};
use crate::audio::audio_cache::{MAX_MEDIA_BYTES, MEDIA_CHUNK as CHUNK, MediaStore};
use reqwest::Url;
use std::{
    io::{self, Cursor, Read, Seek, SeekFrom},
    sync::{Arc, atomic::AtomicBool},
};
use symphonia::core::io::MediaSource;

pub(super) fn open(
    url: &str,
    offset: f64,
    canceled: Arc<AtomicBool>,
    store: Option<MediaStore>,
) -> io::Result<(Box<dyn MediaSource>, f64)> {
    let url = Url::parse(url).map_err(|_| invalid())?;
    let net = Net::new(canceled)?;
    from_net(net, url, offset, store)
}
/// A file kept whole in the cache plays from disk alone.
pub(super) fn stored(store: MediaStore, offset: f64) -> Option<(Box<dyn MediaSource>, f64)> {
    let total = store.complete()?;
    log_source("cache", total, offset);
    let head = store.read(total, 0).unwrap_or_default();
    let origin = origin(&head);
    Some((
        Box::new(Stored {
            store,
            total,
            position: 0,
            start: 0,
            buffer: head,
        }),
        origin,
    ))
}
/// When the first sample of the file starting with `head` plays. Symphonia
/// itself drops an MP3's encoder delay, but not an MP4's.
fn origin(head: &[u8]) -> f64 {
    mp4::Parts::of(head).map_or(0.0, |parts| parts.origin())
}
/// The same, for measuring: nothing in the log.
pub(super) fn stored_quietly(store: MediaStore) -> Option<Box<dyn MediaSource>> {
    let total = store.complete()?;
    Some(Box::new(Stored {
        store,
        total,
        position: 0,
        start: 0,
        buffer: Vec::new(),
    }))
}
/// The size of a plain file on VK's server.
pub(super) fn file_size(net: &Net, url: &Url) -> io::Result<u64> {
    let reply = net.get("loudness", url, Some((0, 1)), 2)?;
    reply
        .total
        .filter(|total| reply.ranged && (1..=MAX_MEDIA_BYTES).contains(total))
        .ok_or_else(|| invalid())
}
/// One whole chunk of a plain file from VK, kept as it arrives.
pub(super) fn fetch_chunk(
    net: &Net,
    url: &Url,
    total: u64,
    index: u64,
    store: Option<&MediaStore>,
) -> io::Result<Vec<u8>> {
    let start = index
        .checked_mul(CHUNK)
        .filter(|start| *start < total)
        .ok_or_else(|| invalid())?;
    let end = (start + CHUNK).min(total) - 1;
    let reply = net.get("loudness", url, Some((start, end)), CHUNK as usize)?;
    if !reply.ranged || reply.total != Some(total) || reply.data.len() as u64 != end - start + 1 {
        return Err(invalid());
    }
    keep(store, total, start, &reply.data);
    Ok(reply.data)
}
/// Fetch every chunk of a plain file the store lacks, in order, on the
/// calling thread. A playlist (HLS) is left alone: its parts are not files.
pub(super) fn download(net: Net, url: &str, store: &MediaStore) -> io::Result<()> {
    let url = Url::parse(url).map_err(|_| invalid())?;
    let total = match store.total() {
        Some(total) => total,
        None => match net.initial(&url, CHUNK)? {
            Initial::Bytes(reply) if reply.ranged && !is_playlist(&reply.data) => {
                let total = reply
                    .total
                    .filter(|n| (1..=MAX_MEDIA_BYTES).contains(n))
                    .ok_or_else(|| invalid())?;
                keep(Some(store), total, 0, &reply.data);
                total
            }
            _ => return Ok(()),
        },
    };
    // A file larger than the whole cache would only evict the rest of it.
    if !store.fits(total) {
        return Ok(());
    }
    for index in 0..total.div_ceil(CHUNK) {
        if !store.revision_current() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Audio cache policy changed",
            ));
        }
        let start = index * CHUNK;
        if store.has_byte(start) {
            continue;
        }
        let end = (start + CHUNK).min(total) - 1;
        let reply = net.get("download", &url, Some((start, end)), CHUNK as usize)?;
        if !reply.ranged || reply.total != Some(total) || reply.data.len() as u64 != end - start + 1
        {
            return Err(invalid());
        }
        if !store.write(total, index, &reply.data) {
            // No room, or the cache was cleared: playback goes on streaming.
            return Ok(());
        }
    }
    Ok(())
}
fn is_playlist(data: &[u8]) -> bool {
    data.starts_with(b"#EXTM3U") || data.starts_with(b"\xef\xbb\xbf#EXTM3U")
}
/// Store a whole chunk as it arrives; a short answer is not one.
fn keep(store: Option<&MediaStore>, total: u64, start: u64, data: &[u8]) {
    if let Some(store) = store
        && start.is_multiple_of(CHUNK)
        && data.len() as u64 == (total - start).min(CHUNK)
    {
        store.write(total, start / CHUNK, data);
    }
}
pub(super) fn from_net(
    net: Net,
    url: Url,
    offset: f64,
    store: Option<MediaStore>,
) -> io::Result<(Box<dyn MediaSource>, f64)> {
    let net = match jump_from_stored(net, &url, offset, store.as_ref()) {
        Ok(jumped) => return Ok(jumped),
        Err(net) => net,
    };
    let first = net.initial(&url, CHUNK)?;
    match first {
        Initial::File(mut file) => {
            let bytes = file.seek(SeekFrom::End(0))?;
            file.seek(SeekFrom::Start(0))?;
            log_source("whole_file", bytes, offset);
            Ok((Box::new(Spool(file)), 0.0))
        }
        Initial::Bytes(mut reply) if is_playlist(&reply.data) => {
            if reply
                .total
                .is_some_and(|total| total > reply.data.len() as u64)
            {
                reply = net.get("playlist", &reply.url, None, 1024 * 1024)?;
            }
            let stream = Hls::new(net, reply.url, reply.data, offset)?;
            let origin = stream.origin;
            Ok((Box::new(stream), origin))
        }
        Initial::Bytes(reply) if !reply.ranged => {
            log_source("small_file", reply.data.len() as u64, offset);
            Ok((Box::new(Cursor::new(reply.data)), 0.0))
        }
        Initial::Bytes(reply) => {
            let total = reply
                .total
                .filter(|n| (1..=MAX_MEDIA_BYTES).contains(n))
                .ok_or_else(|| invalid())?;
            log_source("ranges", total, offset);
            keep(store.as_ref(), total, 0, &reply.data);
            let mut http = Http {
                net,
                url: reply.url,
                total,
                position: 0,
                start: 0,
                buffer: reply.data,
                store,
            };
            let origin = origin(&http.buffer);
            if let Some(layout) = far_layout(&http.buffer, offset)
                && let Some((head, origin)) = http.jump(&layout, offset)?
            {
                return Ok((Box::new(Tail::new(head, http)), origin));
            }
            // Read from the start again, whatever a refused jump left.
            http.position = 0;
            Ok((Box::new(http), origin))
        }
    }
}
/// What tells where a moment lies in a file.
enum Layout {
    Frames(mp3::Grid),
    Parts(mp4::Parts),
}
impl Layout {
    /// The first byte to read for a start `PREROLL` before `offset`.
    fn byte(&self, offset: f64, total: u64) -> Option<u64> {
        match self {
            Self::Frames(grid) => Some(grid.landing(offset - PREROLL, total)?.window),
            Self::Parts(parts) => parts.landing(offset - PREROLL, total),
        }
    }
}
/// The layout of the file starting with `head`, for a start at `offset`
/// seconds that is worth computing.
fn far_layout(head: &[u8], offset: f64) -> Option<Layout> {
    if offset <= PREROLL {
        return None;
    }
    mp4::Parts::of(head)
        .map(Layout::Parts)
        .or_else(|| mp3::Grid::of(head).map(Layout::Frames))
}
/// A start far into a file whose first chunk is stored asks VK for that
/// place alone. Only when the chunk there has to be fetched: its answer
/// shows that the file is still the stored one. Otherwise gives `net` back.
fn jump_from_stored(
    net: Net,
    url: &Url,
    offset: f64,
    store: Option<&MediaStore>,
) -> Result<(Box<dyn MediaSource>, f64), Net> {
    let Some((store, total, head, layout)) = store.and_then(|store| {
        let total = store.total().filter(|_| offset > PREROLL)?;
        let head = store.read(total, 0)?;
        let layout = far_layout(&head, offset)?;
        let byte = layout.byte(offset, total)?;
        (!store.has_byte(byte)).then_some((store, total, head, layout))
    }) else {
        return Err(net);
    };
    let mut http = Http {
        net,
        url: url.clone(),
        total,
        position: 0,
        start: 0,
        buffer: head,
        store: Some(store.clone()),
    };
    match http.jump(&layout, offset) {
        Ok(Some((head, origin))) => {
            log_source("ranges", total, offset);
            Ok((Box::new(Tail::new(head, http)), origin))
        }
        // The usual way tells what is wrong, if anything is.
        _ => Err(http.net),
    }
}
fn log_source(kind: &str, bytes: u64, offset: f64) {
    crate::diagnostics::event(
        "decoder",
        &format!(
            "source kind={kind} mib={:.2} offset_s={offset:.2}",
            bytes as f64 / 1048576.0
        ),
    );
}
struct Spool(tempfile::NamedTempFile);
impl Read for Spool {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}
impl Seek for Spool {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.0.seek(from)
    }
}
impl MediaSource for Spool {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        self.0.as_file().metadata().ok().map(|m| m.len())
    }
}
/// A file read in chunk-aligned ranges: from the cache when a chunk is
/// there, otherwise from VK, keeping each whole chunk that arrives.
struct Http {
    net: Net,
    url: Url,
    total: u64,
    position: u64,
    start: u64,
    buffer: Vec<u8>,
    store: Option<MediaStore>,
}
impl Http {
    /// Move to what plays just before `offset` seconds, and tell what goes
    /// before it for a reader and when it plays; none when it is in the first
    /// chunk anyway or not where the layout puts it.
    fn jump(&mut self, layout: &Layout, offset: f64) -> io::Result<Option<(Vec<u8>, f64)>> {
        let landed = match layout {
            Layout::Frames(grid) => self
                .jump_to_frame(grid, offset)?
                .map(|seconds| (Vec::new(), seconds)),
            Layout::Parts(parts) => self
                .jump_to_part(parts, offset)?
                .map(|seconds| (parts.init().to_vec(), seconds)),
        };
        if let Some((_, seconds)) = &landed {
            crate::diagnostics::event(
                "decoder",
                &format!(
                    "jump to_s={:.2} landed_s={seconds:.2} at_mib={:.2}",
                    offset - PREROLL,
                    self.position as f64 / 1048576.0
                ),
            );
        }
        Ok(landed)
    }
    fn jump_to_part(&mut self, parts: &mp4::Parts, offset: f64) -> io::Result<Option<f64>> {
        let Some(start) = parts
            .landing(offset - PREROLL, self.total)
            .filter(|start| *start >= CHUNK)
        else {
            return Ok(None);
        };
        // The part's own header states its exact time.
        const HEADER: u64 = 4096;
        self.position = start;
        let mut header = Vec::with_capacity(HEADER as usize);
        self.by_ref().take(HEADER).read_to_end(&mut header)?;
        self.position = start;
        let seconds = parts.plays_at(&header);
        if seconds.is_none() {
            crate::diagnostics::event("decoder", "jump_refused no_part");
        }
        Ok(seconds)
    }
    fn jump_to_frame(&mut self, grid: &mp3::Grid, offset: f64) -> io::Result<Option<f64>> {
        let Some(landing) = grid
            .landing(offset - PREROLL, self.total)
            .filter(|landing| landing.window >= CHUNK)
        else {
            return Ok(None);
        };
        self.position = landing.window;
        let mut window = Vec::with_capacity(mp3::WINDOW);
        self.by_ref()
            .take(mp3::WINDOW as u64)
            .read_to_end(&mut window)?;
        let Some(start) = grid.locate(&window) else {
            crate::diagnostics::event("decoder", "jump_refused uneven_frames");
            return Ok(None);
        };
        self.position = landing.window + start as u64;
        Ok(Some(landing.seconds))
    }
}
impl Read for Http {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.position >= self.total {
            return Ok(0);
        }
        if self.position < self.start || self.position >= self.start + self.buffer.len() as u64 {
            let index = self.position / CHUNK;
            let start = index * CHUNK;
            if let Some(data) = self
                .store
                .as_ref()
                .and_then(|store| store.read(self.total, index))
            {
                self.start = start;
                self.buffer = data;
            } else {
                let end = (start + CHUNK - 1).min(self.total - 1);
                let Reply {
                    data,
                    total,
                    ranged,
                    ..
                } = self
                    .net
                    .get("range", &self.url, Some((start, end)), CHUNK as usize)?;
                if !ranged
                    || total != Some(self.total)
                    || (data.len() as u64) <= self.position - start
                    || data.len() as u64 > end - start + 1
                {
                    return Err(invalid());
                }
                keep(self.store.as_ref(), self.total, start, &data);
                self.start = start;
                self.buffer = data;
            }
        }
        let at = (self.position - self.start) as usize;
        let count = out.len().min(self.buffer.len() - at);
        out[..count].copy_from_slice(&self.buffer[at..at + count]);
        self.position += count as u64;
        Ok(count)
    }
}
impl Seek for Http {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let next = match from {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::End(n) => i128::from(self.total) + i128::from(n),
            SeekFrom::Current(n) => i128::from(self.position) + i128::from(n),
        };
        if !(0..=i128::from(self.total)).contains(&next) {
            return Err(invalid());
        }
        self.position = next as u64;
        Ok(self.position)
    }
}
impl MediaSource for Http {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.total)
    }
}
/// The rest of a file from the place `Http::jump` found, after the header its
/// reader needs. It reads on from there only: its bytes no longer tell the
/// time from the file's start.
struct Tail {
    head: Cursor<Vec<u8>>,
    rest: Http,
}
impl Tail {
    fn new(head: Vec<u8>, rest: Http) -> Self {
        Self {
            head: Cursor::new(head),
            rest,
        }
    }
}
impl Read for Tail {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self.head.read(out)? {
            0 => self.rest.read(out),
            count => Ok(count),
        }
    }
}
impl Seek for Tail {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Streaming media source",
        ))
    }
}
impl MediaSource for Tail {
    fn is_seekable(&self) -> bool {
        false
    }
    fn byte_len(&self) -> Option<u64> {
        self.rest.byte_len()
    }
}
/// A file kept whole in the cache. A chunk that went missing since (the
/// cache was cleared) ends the stream with an error, as a lost network would.
struct Stored {
    store: MediaStore,
    total: u64,
    position: u64,
    start: u64,
    buffer: Vec<u8>,
}
impl Read for Stored {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.position >= self.total {
            return Ok(0);
        }
        if self.position < self.start || self.position >= self.start + self.buffer.len() as u64 {
            let index = self.position / CHUNK;
            self.buffer = self.store.read(self.total, index).ok_or_else(|| {
                crate::diagnostics::event("decoder", "cache_chunk_missing");
                invalid()
            })?;
            self.start = index * CHUNK;
        }
        let at = (self.position - self.start) as usize;
        let count = out.len().min(self.buffer.len() - at);
        out[..count].copy_from_slice(&self.buffer[at..at + count]);
        self.position += count as u64;
        Ok(count)
    }
}
impl Seek for Stored {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let next = match from {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::End(n) => i128::from(self.total) + i128::from(n),
            SeekFrom::Current(n) => i128::from(self.position) + i128::from(n),
        };
        if !(0..=i128::from(self.total)).contains(&next) {
            return Err(invalid());
        }
        self.position = next as u64;
        Ok(self.position)
    }
}
impl MediaSource for Stored {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.total)
    }
}
