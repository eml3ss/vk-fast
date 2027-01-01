//! Native Rust decoding, transport and sample conversion. PCM remains 48 kHz
//! stereo f32 so complete existing audio caches remain directly reusable.
use std::{
    io::{self, Cursor, Read},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};
use symphonia::core::{
    codecs::audio::{AudioDecoder, AudioDecoderOptions},
    errors::{Error as DecodeError, SeekErrorKind},
    formats::{
        FormatOptions, FormatReader, SeekMode, SeekTo, TrackType,
        probe::{Hint, Probe},
    },
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    units::Time,
};
use zeroize::Zeroizing;
mod convert;
mod hls;
mod mp3;
pub(in crate::audio) mod mp4;
mod net;
mod source;
mod transport;
use net::{canceled, invalid};

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}
impl Cancellation {
    pub fn is_canceled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    /// The flag itself, for a VK request to give up on.
    pub fn flag(&self) -> &AtomicBool {
        &self.0
    }
}
pub struct Stream {
    pub reader: Box<dyn Read + Send>,
    pub cancellation: Cancellation,
    /// What the stream's packets measure while it decodes.
    pub heard: Heard,
    /// Whether it decodes a plain file rather than a playlist of parts.
    pub plain_file: PlainFile,
}

/// Whether a stream decodes a plain file of known size (from the cache or
/// VK, every piece checked against that size), rather than a playlist of
/// parts (HLS). Such a file cannot end early unnoticed: where it ends is
/// where the track ends, even if VK states a longer length. Known once the
/// stream has started.
#[derive(Clone, Default)]
pub struct PlainFile(Arc<AtomicBool>);
impl PlainFile {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    #[cfg(any(test, feature = "testing"))]
    pub fn known() -> Self {
        let plain = Self::default();
        plain.0.store(true, Ordering::Release);
        plain
    }
}

/// What a stream's sound is like, as its decoder finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    /// Its codec's usual name, such as "MP3".
    pub codec: &'static str,
    /// Average, in kbit/s, once a second of audio has been measured: VK gives
    /// none, so it is the compressed bytes over the time they play.
    pub kbps: Option<u32>,
    /// In Hz.
    pub rate: u32,
    /// Of a lossless sound; the others have none.
    pub bits: Option<u32>,
    pub channels: usize,
}
impl Sound {
    /// `codec` is the decoder's own short name for it.
    fn new(codec: &'static str, bits: Option<u32>, rate: u32, channels: usize) -> Self {
        let (codec, lossless) = match codec {
            "mp1" => ("MP1", false),
            "mp2" => ("MP2", false),
            "mp3" => ("MP3", false),
            "aac" => ("AAC", false),
            "vorbis" => ("Vorbis", false),
            "flac" => ("FLAC", true),
            "alac" => ("ALAC", true),
            pcm if pcm.starts_with("pcm") => ("PCM", true),
            other => (other, false),
        };
        Self {
            codec,
            kbps: None,
            rate,
            bits: bits.filter(|_| lossless),
            channels,
        }
    }
    pub fn lossless(&self) -> bool {
        matches!(self.codec, "FLAC" | "ALAC" | "PCM")
    }

    /// About how good the sound is, "320 MP3": the usual bitrate nearest to
    /// the measured one, and the codec. A lossless one needs no number.
    pub fn label(&self) -> Option<String> {
        if self.lossless() {
            return Some(self.codec.to_owned());
        }
        let kbps = self.kbps?;
        let usual = USUAL_KBPS
            .into_iter()
            .min_by_key(|usual| usual.abs_diff(kbps))
            // A file of the user's own may have any other.
            .filter(|usual| usual.abs_diff(kbps) * 8 <= *usual)
            .unwrap_or(kbps);
        Some(format!("{usual} {}", self.codec))
    }
}

/// The bitrates MP3 comes in, as people know them; AAC is named by the same.
const USUAL_KBPS: [u32; 14] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];

/// A stream's [`Sound`], shared so the player can read it while the decoder
/// runs.
#[derive(Clone, Default)]
pub struct Heard(Arc<(std::sync::OnceLock<Sound>, std::sync::atomic::AtomicU32)>);
impl Heard {
    /// None until something has been decoded.
    pub fn sound(&self) -> Option<Sound> {
        let kbps = Some(self.0.1.load(Ordering::Relaxed)).filter(|kbps| *kbps > 0);
        self.0.0.get().map(|sound| Sound { kbps, ..*sound })
    }
    fn set(&self, sound: Sound) {
        let _ = self.0.0.set(sound);
    }
    fn measure(&self, kbps: u32) {
        self.0.1.store(kbps, Ordering::Relaxed);
    }
    #[cfg(any(test, feature = "testing"))]
    pub fn found(sound: Sound) -> Self {
        let heard = Self::default();
        heard.set(sound);
        heard.measure(sound.kbps.unwrap_or(0));
        heard
    }
}

/// Packets measured until this much audio: enough to average a VBR start.
const BITRATE_SECONDS: f64 = 30.0;

pub fn open(url: &str, offset: f64) -> io::Result<Stream> {
    open_stored(Some(url), offset, None)
}
/// Decode a track whose original file the cache keeps (or fills): a file
/// stored whole plays from disk without `url`, otherwise chunks come from
/// disk where stored and from VK where not, and are stored as they arrive.
pub fn open_stored(
    url: Option<&str>,
    offset: f64,
    store: Option<crate::audio::audio_cache::MediaStore>,
) -> io::Result<Stream> {
    if !offset.is_finite() || offset < 0.0 {
        return Err(invalid());
    }
    if let Some(url) = url
        && !net::valid_url(&reqwest::Url::parse(url).map_err(|_| invalid())?)
    {
        return Err(invalid());
    }
    if url.is_none() && store.is_none() {
        return Err(invalid());
    }
    let cancellation = Cancellation::default();
    let heard = Heard::default();
    let plain_file = PlainFile::default();
    Ok(Stream {
        reader: Box::new(Lazy {
            url: url.map(|url| Zeroizing::new(url.into())),
            offset,
            canceled: cancellation.0.clone(),
            pipeline: None,
            store,
            file: None,
            heard: heard.clone(),
            plain_file: plain_file.clone(),
        }),
        cancellation,
        heard,
        plain_file,
    })
}
/// Decode a file on this computer (`local_music`), from `offset` seconds.
pub fn open_file(path: &std::path::Path, offset: f64) -> io::Result<Stream> {
    if !offset.is_finite() || offset < 0.0 || !path.is_absolute() {
        return Err(invalid());
    }
    let cancellation = Cancellation::default();
    let heard = Heard::default();
    let plain_file = PlainFile::default();
    Ok(Stream {
        reader: Box::new(Lazy {
            url: None,
            offset,
            canceled: cancellation.0.clone(),
            pipeline: None,
            store: None,
            file: Some(path.to_path_buf()),
            heard: heard.clone(),
            plain_file: plain_file.clone(),
        }),
        cancellation,
        heard,
        plain_file,
    })
}
/// Fetch the chunks of `url`'s file that the store lacks, on this thread,
/// until done, canceled, or the cache has no room or was changed.
pub fn download(
    url: &str,
    store: &crate::audio::audio_cache::MediaStore,
    cancellation: &Cancellation,
) -> io::Result<()> {
    if !net::valid_url(&reqwest::Url::parse(url).map_err(|_| invalid())?) {
        return Err(invalid());
    }
    source::download(net::Net::new(cancellation.0.clone())?, url, store)
}
/// Reads chunks of a track's file for measuring it: from the cache when
/// stored, otherwise from VK, keeping each one as it arrives (the same
/// chunks the player stores). One connection, opened on the first miss.
pub struct ChunkReader {
    url: Option<reqwest::Url>,
    net: Option<net::Net>,
    canceled: Arc<AtomicBool>,
}
impl ChunkReader {
    pub fn new(url: Option<&str>, cancellation: &Cancellation) -> io::Result<Self> {
        let url = url
            .map(|url| reqwest::Url::parse(url).map_err(|_| invalid()))
            .transpose()?;
        if url.as_ref().is_some_and(|url| !net::valid_url(url)) {
            return Err(invalid());
        }
        Ok(Self {
            url,
            net: None,
            canceled: cancellation.0.clone(),
        })
    }
    /// The file's size, asked of VK.
    pub fn size(&mut self) -> io::Result<u64> {
        let (net, url) = self.connect()?;
        source::file_size(net, url)
    }
    /// Chunk `index` of a file of `total` bytes; without a store it is
    /// fetched and not kept.
    pub fn read(
        &mut self,
        store: Option<&crate::audio::audio_cache::MediaStore>,
        total: u64,
        index: u64,
    ) -> io::Result<Vec<u8>> {
        if let Some(bytes) = store.and_then(|store| store.read(total, index)) {
            return Ok(bytes);
        }
        let (net, url) = self.connect()?;
        source::fetch_chunk(net, url, total, index, store)
    }
    fn connect(&mut self) -> io::Result<(&net::Net, &reqwest::Url)> {
        let url = self.url.as_ref().ok_or_else(|| invalid())?;
        if self.net.is_none() {
            self.net = Some(net::Net::new(self.canceled.clone())?);
        }
        let net = self.net.as_ref().ok_or_else(|| invalid())?;
        Ok((net, url))
    }
}
/// Recognises VK's files: the formats of Symphonia's default probe, but of the
/// tags only ID3v2, which comes before the sound. The default one also looks
/// for tags at the end of a file (ID3v1, APE), and over the network that
/// fetches the last chunk, and then the first one again, before any sound.
fn vk_probe() -> &'static Probe {
    static PROBE: LazyLock<Probe> = LazyLock::new(|| {
        use symphonia::default::{formats, meta};
        let mut probe = Probe::default();
        probe.register_format::<formats::AdtsReader<'_>>();
        probe.register_format::<formats::FlacReader<'_>>();
        probe.register_format::<formats::IsoMp4Reader<'_>>();
        probe.register_format::<formats::MpaReader<'_>>();
        probe.register_format::<formats::WavReader<'_>>();
        probe.register_format::<formats::OggReader<'_>>();
        probe.register_metadata::<meta::Id3v2Reader<'_>>();
        probe
    });
    &PROBE
}
/// Decodes a piece cut from the middle of an MP3 file, from its first whole
/// frame, into 48 kHz stereo PCM, without logging it as playback.
pub fn decode_part(bytes: &[u8], cancellation: &Cancellation) -> io::Result<Vec<f32>> {
    let start = crate::audio::loudness::first_frame(bytes).ok_or_else(|| invalid())?;
    decode_piece(bytes[start..].to_vec(), "mp3", cancellation)
}
/// The same for a piece cut at byte `at` of the MP4 file starting with
/// `head`: what of it decodes on its own.
pub fn decode_mp4_part(
    head: &[u8],
    at: u64,
    bytes: &[u8],
    cancellation: &Cancellation,
) -> io::Result<Vec<f32>> {
    let piece = mp4::Parts::of(head)
        .and_then(|parts| parts.whole_within(at, bytes))
        .ok_or_else(|| invalid())?;
    decode_piece(piece, "m4a", cancellation)
}
fn decode_piece(
    piece: Vec<u8>,
    extension: &str,
    cancellation: &Cancellation,
) -> io::Result<Vec<f32>> {
    let input = Box::new(Cursor::new(piece));
    let mut pipeline = Pipeline::quiet(input, cancellation.0.clone(), Some(extension), vk_probe())?;
    let mut pcm = Vec::new();
    drain(&mut pipeline, &mut |samples| pcm.extend_from_slice(samples))?;
    Ok(pcm)
}
/// Decodes a file the cache keeps whole into 48 kHz stereo PCM, handing it
/// to `each` piece by piece, without logging it as playback.
pub fn decode_stored(
    store: &crate::audio::audio_cache::MediaStore,
    cancellation: &Cancellation,
    mut each: impl FnMut(&[f32]),
) -> io::Result<()> {
    let input = source::stored_quietly(store.clone()).ok_or_else(|| invalid())?;
    let mut pipeline = Pipeline::quiet(input, cancellation.0.clone(), None, vk_probe())?;
    drain(&mut pipeline, &mut each)
}
/// Decodes a file on this computer from its start for measuring, with
/// nothing in the log: the same PCM as `decode_stored`.
pub fn decode_file(
    path: &std::path::Path,
    cancellation: &Cancellation,
    mut each: impl FnMut(&[f32]),
) -> io::Result<()> {
    let input: Box<dyn MediaSource> = Box::new(std::fs::File::open(path)?);
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let mut pipeline = Pipeline::quiet(
        input,
        cancellation.0.clone(),
        extension.as_deref(),
        symphonia::default::get_probe(),
    )?;
    drain(&mut pipeline, &mut each)
}
/// Reads a quiet decode to its end (at most an hour of audio).
fn drain(pipeline: &mut Pipeline, each: &mut dyn FnMut(&[f32])) -> io::Result<()> {
    const MOST: usize = 3600 * 48_000 * 2;
    let mut bytes = vec![0u8; 64 * 1024];
    let mut carry = 0;
    let mut samples = Vec::with_capacity(bytes.len() / 4);
    let mut decoded = 0;
    loop {
        let read = match pipeline.read(&mut bytes[carry..]) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let filled = carry + read;
        let whole = filled / 8 * 8;
        samples.clear();
        samples.extend(
            bytes[..whole]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|raw| f32::from_le_bytes(*raw)),
        );
        decoded += samples.len();
        if decoded > MOST {
            return Err(invalid());
        }
        each(&samples);
        bytes.copy_within(whole..filled, 0);
        carry = filled - whole;
    }
}
/// The most a saved track may weigh.
const MAX_SAVED_BYTES: u64 = 512 * 1024 * 1024;

/// Writes a track's whole file to `out`, for saving: the original file
/// (from the cache when stored whole, otherwise from VK, storing what it
/// fetches) or, for HLS, its audio stream joined. Returns the extension
/// its content calls for: `mp3`, `aac` or `m4a`. Call on a worker thread.
pub fn save_whole(
    url: Option<&str>,
    store: Option<crate::audio::audio_cache::MediaStore>,
    cancellation: &Cancellation,
    out: &mut dyn io::Write,
) -> io::Result<&'static str> {
    let stored = store.clone().and_then(|store| source::stored(store, 0.0));
    let mut source = match (stored, url) {
        (Some((stored, _)), _) => stored,
        (None, Some(url)) => {
            let parsed = reqwest::Url::parse(url).map_err(|_| invalid())?;
            if !net::valid_url(&parsed) {
                return Err(invalid());
            }
            let net = net::Net::new(cancellation.0.clone())?;
            source::from_net(net, parsed, 0.0, store)?.0
        }
        (None, None) => return Err(invalid()),
    };
    let mut buffer = vec![0; 256 * 1024];
    let mut head = Vec::new();
    let mut written = 0u64;
    loop {
        if cancellation.is_canceled() {
            return Err(canceled());
        }
        let read = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        written += read as u64;
        if written > MAX_SAVED_BYTES {
            return Err(invalid());
        }
        if head.len() < 16 {
            head.extend_from_slice(&buffer[..read.min(16 - head.len())]);
        }
        out.write_all(&buffer[..read])?;
    }
    audio_extension(&head).ok_or_else(invalid)
}

/// The file kind of audio starting with `head`: MP3 (an ID3 tag or an MPEG
/// audio frame), AAC in ADTS frames, or MP4.
fn audio_extension(head: &[u8]) -> Option<&'static str> {
    match head {
        [b'I', b'D', b'3', ..] => Some("mp3"),
        [_, _, _, _, b'f', b't', b'y', b'p', ..]
        | [_, _, _, _, b's', b't', b'y', b'p', ..]
        | [_, _, _, _, b'm', b'o', b'o', b'f', ..] => Some("m4a"),
        // ADTS has layer 00 where MPEG audio layers are 01–11.
        [0xff, second, ..] if second & 0xf6 == 0xf0 => Some("aac"),
        [0xff, second, ..] if second & 0xe0 == 0xe0 && second & 0x06 != 0 => Some("mp3"),
        _ => None,
    }
}

/// A FLAC inside an MP4, as VK serves it: what a plain `.flac` file is made of.
pub struct PackedFlac {
    format: Box<dyn FormatReader>,
    track: u32,
    /// The contents of its STREAMINFO block.
    pub info: Box<[u8]>,
}
impl PackedFlac {
    /// None for an MP4 with another sound inside.
    pub fn open(file: std::fs::File) -> io::Result<Option<Self>> {
        let input = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("m4a");
        let format = vk_probe()
            .probe(
                &hint,
                input,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(map_error)?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| invalid())?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .ok_or_else(|| invalid())?;
        if params.codec != symphonia::core::codecs::audio::well_known::CODEC_ID_FLAC {
            return Ok(None);
        }
        let info = params.extra_data.clone().ok_or_else(|| invalid())?;
        let track = track.id;
        Ok(Some(Self {
            format,
            track,
            info,
        }))
    }
    /// The next FLAC frame, as it is.
    pub fn frame(&mut self) -> io::Result<Option<Box<[u8]>>> {
        while let Some(packet) = self.format.next_packet().map_err(map_error)? {
            if packet.track_id == self.track {
                return Ok(Some(packet.data));
            }
        }
        Ok(None)
    }
}

/// Seconds decoded before the wanted moment and dropped, so that the codec
/// and the resampler have settled by then.
const PREROLL: f64 = 2.0;

struct Lazy {
    url: Option<Zeroizing<String>>,
    offset: f64,
    canceled: Arc<AtomicBool>,
    pipeline: Option<Pipeline>,
    store: Option<crate::audio::audio_cache::MediaStore>,
    /// A file on this computer, opened as it is.
    file: Option<std::path::PathBuf>,
    heard: Heard,
    plain_file: PlainFile,
}
impl Read for Lazy {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.canceled.load(Ordering::Acquire) {
            return Err(canceled());
        }
        if self.pipeline.is_none() {
            let stored = self
                .store
                .clone()
                .and_then(|store| source::stored(store, self.offset));
            let local = match &self.file {
                Some(path) => {
                    crate::diagnostics::event("decoder", "source=local file");
                    let file: Box<dyn MediaSource> = Box::new(std::fs::File::open(path)?);
                    Some((file, 0.0))
                }
                None => None,
            };
            let (source, origin) = match (local.or(stored), &self.url) {
                (Some(stored), _) => stored,
                (None, Some(url)) => {
                    source::open(url, self.offset, self.canceled.clone(), self.store.clone())?
                }
                (None, None) => {
                    crate::diagnostics::event("decoder", "cache_incomplete_without_url");
                    return Err(invalid());
                }
            };
            // A playlist has no size in bytes; a file always does.
            if source.byte_len().is_some() {
                self.plain_file.0.store(true, Ordering::Release);
            }
            let probe = match self.file {
                Some(_) => symphonia::default::get_probe(),
                None => vk_probe(),
            };
            let mut pipeline =
                Pipeline::new(source, origin, self.offset, self.canceled.clone(), probe)?;
            pipeline.heard = self.heard.clone();
            self.pipeline = Some(pipeline);
        }
        let pipeline = self.pipeline.as_mut().ok_or_else(|| invalid())?;
        pipeline.read(out)
    }
}

struct Pipeline {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    time_base: Option<symphonia::core::units::TimeBase>,
    origin: f64,
    target: u64,
    position: Option<i64>,
    converter: Option<convert::Converter>,
    bytes: Cursor<Vec<u8>>,
    canceled: Arc<AtomicBool>,
    eof: bool,
    failures: usize,
    packets: u64,
    skipped: u64,
    heard: Heard,
    /// Compressed bytes and the seconds they play, measured so far.
    measured: (u64, f64),
    /// A decode for measuring, not playback: it writes nothing to the log.
    quiet: bool,
}
impl Pipeline {
    fn new(
        input: Box<dyn MediaSource>,
        origin: f64,
        offset: f64,
        canceled: Arc<AtomicBool>,
        probe: &Probe,
    ) -> io::Result<Self> {
        Self::open(input, origin, offset, canceled, None, probe)
    }
    /// A quiet decode for measuring, from the start; `extension` hints the
    /// format of a piece cut from a file.
    fn quiet(
        input: Box<dyn MediaSource>,
        canceled: Arc<AtomicBool>,
        extension: Option<&str>,
        probe: &Probe,
    ) -> io::Result<Self> {
        let extension = Some(extension.unwrap_or(""));
        Self::open(input, 0.0, 0.0, canceled, extension, probe)
    }
    fn open(
        input: Box<dyn MediaSource>,
        origin: f64,
        offset: f64,
        canceled: Arc<AtomicBool>,
        quiet: Option<&str>,
        probe: &Probe,
    ) -> io::Result<Self> {
        let seekable = input.is_seekable();
        let mss = MediaSourceStream::new(input, Default::default());
        let options = FormatOptions::default();
        let mut hint = Hint::new();
        if let Some(extension) = quiet.filter(|extension| !extension.is_empty()) {
            hint.with_extension(extension);
        }
        let mut format = probe
            .probe(&hint, mss, options, MetadataOptions::default())
            .map_err(map_error)?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| invalid())?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| invalid())?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(map_error)?;
        let id = track.id;
        let time_base = track.time_base;
        let length = time_base
            .zip(track.duration)
            .and_then(|(base, duration)| base.calc_duration(duration))
            .map_or_else(|| "unknown".into(), |t| format!("{:.2}", t.as_secs_f64()));
        let event = |category: &str, line: &str| {
            if quiet.is_none() {
                crate::diagnostics::event(category, line);
            }
        };
        event(
            "decoder",
            &format!(
                "format {} codec={} rate_khz={} channels={} length_s={length} delay={} padding={} \
                 seekable={seekable} origin_s={origin:.2} offset_s={offset:.2}",
                format.format_info().short_name,
                decoder.codec_info().short_name,
                params.sample_rate.map_or_else(
                    || "unknown".into(),
                    |rate| format!("{:.3}", f64::from(rate) / 1000.0)
                ),
                params.channels.as_ref().map_or(0, |c| c.count()),
                track.delay.unwrap_or(0),
                track.padding.unwrap_or(0),
            ),
        );
        let mut eof = false;
        if seekable && offset > PREROLL {
            let seeked = format.seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time: Time::try_from_secs_f64(offset - PREROLL).ok_or_else(|| invalid())?,
                    track_id: Some(id),
                },
            );
            match seeked {
                Ok(seeked) => {
                    let landed = time_base
                        .and_then(|base| base.calc_time(seeked.actual_ts))
                        .map_or(-1.0, |t| t.as_secs_f64());
                    event(
                        "decoder",
                        &format!("seek to_s={:.2} landed_s={landed:.2}", offset - PREROLL),
                    );
                }
                // The file is shorter than the length VK states: nothing is
                // left to play there, which is no failure.
                Err(DecodeError::SeekError(SeekErrorKind::OutOfRange)) => {
                    event(
                        "decoder",
                        &format!("seek to_s={:.2} past_the_end", offset - PREROLL),
                    );
                    eof = true;
                }
                Err(error) => {
                    let error = map_error(error);
                    event("decoder", &format!("seek_failed reason={error}"));
                    return Err(error);
                }
            }
        }
        Ok(Self {
            format,
            decoder,
            track: id,
            time_base,
            origin,
            target: (offset * 48000.0).floor() as u64,
            position: None,
            converter: None,
            bytes: Cursor::new(Vec::new()),
            canceled,
            eof,
            failures: 0,
            packets: 0,
            skipped: 0,
            heard: Heard::default(),
            measured: (0, 0.0),
            quiet: quiet.is_some(),
        })
    }
    fn event(&self, line: &str) {
        if !self.quiet {
            crate::diagnostics::event("decoder", line);
        }
    }
    fn chunk(&mut self) -> io::Result<bool> {
        loop {
            if self.canceled.load(Ordering::Acquire) {
                return Err(canceled());
            }
            if self.eof {
                return Ok(false);
            }
            let packet = self
                .format
                .next_packet()
                .map_err(map_error)
                .inspect_err(|error| self.log_failure("demux", error))?;
            let Some(packet) = packet else {
                self.eof = true;
                self.event(&format!(
                    "stream_end at_s={:.2} packets={} skipped={}",
                    self.seconds(),
                    self.packets,
                    self.skipped
                ));
                let tail = self
                    .converter
                    .as_mut()
                    .map(|c| c.finish())
                    .transpose()?
                    .unwrap_or_default();
                return self.publish(tail);
            };
            if packet.track_id != self.track {
                continue;
            }
            self.packets += 1;
            self.measure(&packet);
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    self.failures = 0;
                    decoded
                }
                Err(DecodeError::DecodeError(reason)) if self.failures < 32 => {
                    self.failures += 1;
                    self.skipped += 1;
                    // The first few name the reason; a long broken run is
                    // summed up at the end of the stream instead.
                    if self.skipped <= 5 {
                        self.event(&format!(
                            "packet_skipped at_s={:.2} reason={reason} in_a_row={}",
                            self.seconds(),
                            self.failures
                        ));
                    }
                    continue;
                }
                Err(error) => {
                    let error = map_error(error);
                    self.log_failure("decode", &error);
                    return Err(error);
                }
            };
            if decoded.frames() > 1024 * 1024 || decoded.spec().channels().count() > 32 {
                let at = self.position.unwrap_or(0) as f64 / 48000.0;
                if !self.quiet {
                    crate::diagnostics::event(
                        "decoder",
                        &format!(
                            "packet_too_large at_s={at:.2} frames={} channels={}",
                            decoded.frames(),
                            decoded.spec().channels().count()
                        ),
                    );
                }
                return Err(invalid());
            }
            let spec = decoded.spec().clone();
            let mut samples = vec![0.0f32; decoded.samples_interleaved()];
            decoded.copy_to_slice_interleaved(&mut samples);
            if self.converter.as_ref().is_none_or(|c| c.spec() != &spec) {
                if let Some(converter) = &self.converter {
                    self.event(&format!(
                        "format_changed at_s={:.2} rate_khz={:.3}->{:.3} channels={}->{}",
                        self.seconds(),
                        f64::from(converter.spec().rate()) / 1000.0,
                        f64::from(spec.rate()) / 1000.0,
                        converter.spec().channels().count(),
                        spec.channels().count()
                    ));
                    return Err(invalid());
                }
                self.converter = Some(convert::Converter::new(&spec, 48000)?);
                self.heard.set(Sound::new(
                    self.decoder.codec_info().short_name,
                    self.decoder.codec_params().bits_per_sample,
                    spec.rate(),
                    spec.channels().count(),
                ));
            }
            if self.position.is_none() {
                let time = self
                    .time_base
                    .and_then(|tb| tb.calc_time(packet.pts))
                    .map_or(0.0, |t| t.as_secs_f64());
                // The codec has already removed priming samples. Packet PTS
                // still includes them, so the valid buffer starts after trim.
                let time =
                    self.origin + time + packet.trim_start.get() as f64 / f64::from(spec.rate());
                let frame = (time * f64::from(spec.rate())).round() as i64;
                let period = spec.rate() / convert::common_divisor(spec.rate(), 48000);
                let padding = frame.rem_euclid(i64::from(period)) as usize;
                self.position = Some(
                    ((i128::from(frame) - padding as i128) * 48000 / i128::from(spec.rate()))
                        as i64,
                );
                if padding > 0 {
                    let prefix = self
                        .converter
                        .as_mut()
                        .ok_or_else(|| invalid())?
                        .push(&vec![0.0; padding * spec.channels().count()])?;
                    self.publish(prefix)?;
                }
            }
            let converted = self
                .converter
                .as_mut()
                .ok_or_else(|| invalid())?
                .push(&samples)?;
            if self.publish(converted)? {
                return Ok(true);
            }
        }
    }
    /// Decoded position on the track timeline, for the log.
    fn measure(&mut self, packet: &symphonia::core::packet::Packet) {
        let (bytes, seconds) = &mut self.measured;
        if *seconds >= BITRATE_SECONDS {
            return;
        }
        let Some(played) = self
            .time_base
            .and_then(|base| base.calc_duration(packet.dur))
            .map(|played| played.as_secs_f64())
            .filter(|played| *played > 0.0)
        else {
            return;
        };
        *bytes += packet.data.len() as u64;
        *seconds += played;
        if *seconds >= 1.0 {
            let kbps = (*bytes as f64 * 8.0 / *seconds / 1000.0).round();
            if (1.0..=10_000.0).contains(&kbps) {
                self.heard.measure(kbps as u32);
            }
        }
    }
    fn seconds(&self) -> f64 {
        self.position.unwrap_or(0) as f64 / 48000.0
    }
    fn log_failure(&self, stage: &str, error: &io::Error) {
        self.event(&format!(
            "{stage}_failed at_s={:.2} packets={} skipped={} kind={:?} reason={error}",
            self.seconds(),
            self.packets,
            self.skipped,
            error.kind()
        ));
    }
    fn publish(&mut self, samples: Vec<f32>) -> io::Result<bool> {
        let position = self.position.unwrap_or(0);
        let frames = samples.len() / 2;
        self.position = Some(position.saturating_add(frames as i64));
        let skip = (self.target as i128 - i128::from(position)).clamp(0, frames as i128) as usize;
        if skip == frames {
            return Ok(false);
        }
        let mut bytes = Vec::with_capacity((frames - skip) * 8);
        for sample in &samples[skip * 2..] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        self.bytes = Cursor::new(bytes);
        Ok(true)
    }
}
impl Read for Pipeline {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            let count = self.bytes.read(out)?;
            if count > 0 {
                return Ok(count);
            }
            if !self.chunk()? && self.eof {
                return Ok(0);
            }
        }
    }
}
/// Symphonia's own reasons are static strings from the library, never stream
/// data, so they go into the error text that the playback log records.
fn map_error(error: DecodeError) -> io::Error {
    match error {
        DecodeError::IoError(error) => {
            let reason = error.to_string();
            io::Error::new(error.kind(), format!("media read failed: {reason}"))
        }
        DecodeError::Unsupported(reason) => io::Error::new(
            io::ErrorKind::Unsupported,
            format!("unsupported audio: {reason}"),
        ),
        DecodeError::DecodeError(reason) => io::Error::new(
            io::ErrorKind::InvalidData,
            format!("malformed audio: {reason}"),
        ),
        DecodeError::SeekError(kind) => {
            io::Error::new(io::ErrorKind::InvalidData, format!("seek failed: {kind:?}"))
        }
        DecodeError::LimitError(reason) => io::Error::new(
            io::ErrorKind::InvalidData,
            format!("decoder limit: {reason}"),
        ),
        DecodeError::ResetRequired => io::Error::new(
            io::ErrorKind::InvalidData,
            "decoder reset required (stream parameters changed)",
        ),
        error => io::Error::new(
            io::ErrorKind::InvalidData,
            format!("decoder failed: {error}"),
        ),
    }
}

#[cfg(test)]
mod tests;
