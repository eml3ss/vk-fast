//! Saving tracks to the user's folder: the system's Downloads folder unless
//! the user picks another, a file name from the track, and our own tag with
//! the title, artists, album and cover in place of whatever tag VK's file
//! came with (often only its encoder's name).
use crate::{
    audio::{
        audio_cache::{AudioCache, CacheKey, MediaStore},
        find::{self, Wanted},
        media_decoder::{self, Cancellation, PackedFlac},
        quality::{Format, Quality},
    },
    vk::api::{ApiClient, ApiError, AudioLink},
};
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

/// The system's Downloads folder: the XDG user directory on Linux (which
/// may be localized, e.g. "Загрузки"), the shell folder on Windows; the
/// `Downloads` folder in the home directory where neither says.
pub fn default_dir() -> PathBuf {
    user_dir(UserDir::Downloads)
}

/// A user folder the system names.
#[derive(Clone, Copy)]
pub enum UserDir {
    Downloads,
    Music,
}

impl UserDir {
    #[cfg(any(not(any(windows, target_os = "ios")), test))]
    fn xdg_key(self) -> &'static str {
        match self {
            Self::Downloads => "XDG_DOWNLOAD_DIR=",
            Self::Music => "XDG_MUSIC_DIR=",
        }
    }

    #[cfg_attr(target_os = "ios", allow(dead_code))]
    fn fallback(self) -> &'static str {
        match self {
            Self::Downloads => "Downloads",
            Self::Music => "Music",
        }
    }
}

/// The system's folder for `which`: the XDG user directory on Linux, the
/// shell folder on Windows; the English-named folder in the home directory
/// where neither says.
pub fn user_dir(which: UserDir) -> PathBuf {
    #[cfg(windows)]
    {
        windows_user_dir(which)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|home| PathBuf::from(home).join(which.fallback()))
            })
            .unwrap_or_else(|| PathBuf::from(which.fallback()))
    }
    // An iOS application may write only inside its container; its
    // `Documents` is the folder the Files app can show.
    #[cfg(target_os = "ios")]
    {
        let _ = which;
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .map_or_else(|| PathBuf::from("Documents"), |home| home.join("Documents"))
    }
    #[cfg(not(any(windows, target_os = "ios")))]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| home.as_ref().map(|home| home.join(".config")));
        config
            .and_then(|config| std::fs::read_to_string(config.join("user-dirs.dirs")).ok())
            .zip(home.clone())
            .and_then(|(text, home)| xdg_user_dir(&text, which, &home))
            .or_else(|| home.map(|home| home.join(which.fallback())))
            .unwrap_or_else(|| PathBuf::from(which.fallback()))
    }
}

/// `which` from a `user-dirs.dirs` file: `"$HOME/…"` or an absolute path; a
/// bare `$HOME` means no folder of its own.
#[cfg(any(not(any(windows, target_os = "ios")), test))]
fn xdg_user_dir(text: &str, which: UserDir, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix(which.xdg_key()))?;
    let value = value.trim().trim_matches('"');
    let path = if let Some(rest) = value.strip_prefix("$HOME") {
        let rest = rest.trim_start_matches('/');
        if rest.is_empty() {
            return None;
        }
        home.join(rest)
    } else {
        PathBuf::from(value)
    };
    path.is_absolute().then_some(path)
}

#[cfg(windows)]
fn windows_user_dir(which: UserDir) -> Option<PathBuf> {
    // The known folder as Explorer keeps it, %USERPROFILE% and all.
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders")
        .ok()?;
    let name = match which {
        UserDir::Downloads => "{374DE290-123F-4565-9164-39C4925E467B}",
        UserDir::Music => "My Music",
    };
    let value: String = key.get_value(name).ok()?;
    let expanded = match std::env::var("USERPROFILE") {
        Ok(home) => value.replace("%USERPROFILE%", &home),
        Err(_) => value,
    };
    let path = PathBuf::from(expanded);
    (path.is_absolute() && !path.to_string_lossy().contains('%')).then_some(path)
}

/// A file name from a track: "Artist — Title", with characters systems
/// refuse replaced, never empty, at most 150 characters before `extension`.
pub fn file_name(artist: &str, title: &str, extension: &str) -> String {
    let stem = match (artist.trim(), title.trim()) {
        ("", title) => title.to_owned(),
        (artist, "") => artist.to_owned(),
        (artist, title) => format!("{artist} — {title}"),
    };
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(150)
        .collect::<String>()
        .trim_matches(['.', ' '])
        .to_owned();
    let stem = if stem.is_empty() {
        "track".into()
    } else {
        stem
    };
    format!("{stem}.{extension}")
}

/// A track to save as a file.
pub struct Save<'a> {
    pub cache: Option<&'a AudioCache>,
    /// The track's file in the cache, whatever its format.
    pub key: CacheKey,
    pub quality: Quality,
    pub client: Option<&'a ApiClient>,
    /// A link the track came with, for when VK gives none.
    pub own_url: Option<String>,
    pub dir: &'a Path,
    pub artist: &'a str,
    pub title: &'a str,
    pub album: Option<&'a str>,
}

impl Save<'_> {
    /// Saves the track into the folder; `stop` gives up on the way. `cover`
    /// is asked for once the sound is here. Call on a worker thread.
    pub fn run(
        self,
        cover: impl FnOnce() -> Option<Vec<u8>>,
        stop: &Cancellation,
    ) -> io::Result<PathBuf> {
        let Self {
            cache,
            key,
            quality,
            client,
            own_url,
            dir,
            artist,
            title,
            album,
        } = self;
        let track = (key.owner_id, key.track_id);
        let reachable = client
            .is_some_and(ApiClient::verified)
            .then_some(())
            .ok_or(ApiError::Unverified);
        let wanted = Wanted::to_save(quality);
        let (key, link) = find::find(cache, key, wanted, reachable, || {
            let asked =
                client.map(|client| client.resolve_to_save(track, quality, stop.flag(), false));
            match (asked, own_url) {
                (Some(Ok(link)), _) => Ok(link),
                (_, Some(url)) => Ok(AudioLink {
                    url,
                    format: Format::Mp3,
                    twin: None,
                }),
                _ => Err(ApiError::NoStream),
            }
        })
        .map_err(|_| io::Error::other("No stream"))?;
        let store = |key| cache.cloned().map(|cache| MediaStore::new(cache, key));
        let url = link.url;
        std::fs::create_dir_all(dir)?;
        let mut audio = tempfile::NamedTempFile::new_in(dir)?;
        let mut fetch = |url: Option<&str>, key: CacheKey| {
            let file = audio.as_file_mut();
            file.set_len(0)?;
            file.rewind()?;
            media_decoder::save_whole(url, store(key), stop, file)
        };
        let mut extension = match fetch(url.as_deref(), key) {
            Err(_) if url.is_some() && !stop.is_canceled() => {
                // The link may be old, as for a track that does not play.
                let fresh = client
                    .and_then(|client| {
                        client
                            .resolve_to_save(track, quality, stop.flag(), true)
                            .ok()
                    })
                    .ok_or_else(|| io::Error::other("No stream"))?;
                fetch(Some(&fresh.url), key.in_format(fresh.format))?
            }
            other => other?,
        };
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let source = audio.as_file_mut();
        source.rewind()?;
        // MP3 and AAC get our tag in place of VK's (which names only the
        // encoder), a FLAC becomes a file of its own with it, and another
        // M4A keeps its own atoms.
        let mut tags = Tags {
            title,
            artist,
            album,
            cover: None,
        };
        let picture;
        let (start, end) = if matches!(extension, "mp3" | "aac") {
            let range = audio_range(source)?;
            picture = cover();
            tags.cover = picture.as_deref();
            file.write_all(&id3(&tags))?;
            range
        } else if let Ok(copy) = source.try_clone()
            && let Ok(Some(packed)) = PackedFlac::open(copy)
        {
            extension = "flac";
            let mut out = io::BufWriter::new(file.as_file_mut());
            picture = cover();
            tags.cover = picture.as_deref();
            flac(packed, &tags, &mut out).and_then(|()| out.flush())?;
            (0, 0)
        } else {
            (0, source.seek(SeekFrom::End(0))?)
        };
        source.seek(SeekFrom::Start(start))?;
        io::copy(&mut (&mut *source).take(end - start), file.as_file_mut())?;
        file.as_file_mut().sync_all()?;
        place(file, dir, &file_name(artist, title, extension))
    }
}

/// Moves the finished `file` into `dir` as `name`, as "name (2)" and so on
/// when that is taken: an existing file is never replaced.
pub fn place(file: tempfile::NamedTempFile, dir: &Path, name: &str) -> io::Result<PathBuf> {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let mut file = file;
    for attempt in 1..=999 {
        let candidate = if attempt == 1 {
            name.to_owned()
        } else if extension.is_empty() {
            format!("{stem} ({attempt})")
        } else {
            format!("{stem} ({attempt}).{extension}")
        };
        let path = dir.join(candidate);
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                file = error.file;
            }
            Err(error) => return Err(error.error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No free file name",
    ))
}

/// What a saved file's tag says.
pub struct Tags<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: Option<&'a str>,
    /// A JPEG or PNG picture: the front cover.
    pub cover: Option<&'a [u8]>,
}

/// An ID3v2.3 tag: text in UTF-16 (which every player reads), the cover as
/// an attached picture.
pub fn id3(tags: &Tags<'_>) -> Vec<u8> {
    fn frame(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(id);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(body);
    }
    fn text(out: &mut Vec<u8>, id: &[u8; 4], value: &str) {
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        let mut body = vec![1, 0xff, 0xfe];
        for unit in value.encode_utf16() {
            body.extend_from_slice(&unit.to_le_bytes());
        }
        frame(out, id, &body);
    }
    let mut frames = Vec::new();
    text(&mut frames, b"TIT2", tags.title);
    text(&mut frames, b"TPE1", tags.artist);
    if let Some(album) = tags.album {
        text(&mut frames, b"TALB", album);
    }
    if let Some(cover) = tags.cover {
        let mut body = vec![0];
        body.extend_from_slice(cover_mime(cover));
        // A zero after the type, picture type 3 (front cover), no description.
        body.extend_from_slice(&[0, 3, 0]);
        body.extend_from_slice(cover);
        frame(&mut frames, b"APIC", &body);
    }
    let size = frames.len() as u32;
    let mut tag = b"ID3\x03\x00\x00".to_vec();
    // The tag's size, seven bits a byte.
    tag.extend_from_slice(&[
        ((size >> 21) & 0x7f) as u8,
        ((size >> 14) & 0x7f) as u8,
        ((size >> 7) & 0x7f) as u8,
        (size & 0x7f) as u8,
    ]);
    tag.extend_from_slice(&frames);
    tag
}

/// Writes a FLAC that VK keeps inside an MP4 as a plain `.flac` file with our
/// tags: the same frames, which any player reads.
pub fn flac(mut packed: PackedFlac, tags: &Tags<'_>, out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"fLaC")?;
    let mut blocks = vec![(0, packed.info.to_vec()), (4, vorbis_comment(tags))];
    if let Some(cover) = tags.cover {
        blocks.push((6, flac_picture(cover)));
    }
    // A block states its size in 24 bits.
    blocks.retain(|(_, body)| body.len() < 1 << 24);
    let last = blocks.len() - 1;
    for (at, (kind, body)) in blocks.iter().enumerate() {
        let kind = if at == last { kind | 0x80 } else { *kind };
        out.write_all(&[kind])?;
        out.write_all(&(body.len() as u32).to_be_bytes()[1..])?;
        out.write_all(body)?;
    }
    while let Some(frame) = packed.frame()? {
        out.write_all(&frame)?;
    }
    Ok(())
}

/// The body of a FLAC's tag block.
fn vorbis_comment(tags: &Tags<'_>) -> Vec<u8> {
    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }
    let fields: Vec<_> = [
        ("TITLE", Some(tags.title)),
        ("ARTIST", Some(tags.artist)),
        ("ALBUM", tags.album),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?.trim())))
    .filter(|(_, value)| !value.is_empty())
    .map(|(name, value)| format!("{name}={value}"))
    .collect();
    let mut body = Vec::new();
    text(&mut body, "VK Fast");
    body.extend_from_slice(&(fields.len() as u32).to_le_bytes());
    for field in fields {
        text(&mut body, &field);
    }
    body
}

/// The body of a FLAC's picture block: the front cover.
fn flac_picture(cover: &[u8]) -> Vec<u8> {
    let mime = cover_mime(cover);
    let mut body = 3_u32.to_be_bytes().to_vec();
    body.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    body.extend_from_slice(mime);
    // No description; its size and colours are left for the reader to see.
    body.extend_from_slice(&[0; 4 * 5]);
    body.extend_from_slice(&(cover.len() as u32).to_be_bytes());
    body.extend_from_slice(cover);
    body
}

fn cover_mime(cover: &[u8]) -> &'static [u8] {
    if cover.starts_with(b"\x89PNG") {
        b"image/png"
    } else {
        b"image/jpeg"
    }
}

/// Where the audio of an MP3 or AAC file lies: after any ID3v2 tags at
/// its start and before an ID3v1 tag at its end. VK's files carry a tag
/// naming only the encoder, which players show as an unknown artist.
pub fn audio_range<R: Read + Seek>(source: &mut R) -> io::Result<(u64, u64)> {
    let length = source.seek(SeekFrom::End(0))?;
    let mut start = 0;
    // Each ID3v2 tag: "ID3", version, flags, then a size in seven-bit bytes.
    loop {
        source.seek(SeekFrom::Start(start))?;
        let mut header = [0; 10];
        if source.read_exact(&mut header).is_err()
            || &header[..3] != b"ID3"
            || header[6..10].iter().any(|byte| byte & 0x80 != 0)
        {
            break;
        }
        let size = header[6..10]
            .iter()
            .fold(0u64, |size, byte| (size << 7) | u64::from(*byte));
        // A footer repeats the header after the frames.
        let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
        let next = start + 10 + size + footer;
        if next >= length {
            break;
        }
        start = next;
    }
    let mut end = length;
    if length >= start + 128 {
        source.seek(SeekFrom::Start(length - 128))?;
        let mut tag = [0; 3];
        if source.read_exact(&mut tag).is_ok() && &tag == b"TAG" {
            end = length - 128;
        }
    }
    source.seek(SeekFrom::Start(start))?;
    Ok((start, end))
}

/// The shape VK's stand-in cover for a track without one has (a big
/// music note, in one of several colours): its 8×8 brightness, centred and
/// scaled to unit spread. Colours differ, the shape does not.
const PLACEHOLDER_SHAPE: [f32; 64] = [
    -0.87, -0.78, -0.34, -0.44, -0.95, -1.36, -1.47, -1.46, -0.45, -0.31, 0.30, 0.22, -0.19, -0.74,
    -1.01, -1.37, 0.01, 0.23, 1.03, 0.31, 0.04, -0.00, -0.23, -1.26, 0.72, 0.98, 1.80, 0.78, 0.48,
    0.48, 0.22, -1.18, 0.64, 1.41, 2.08, 1.24, 1.05, 1.02, 0.46, -1.14, 0.26, 0.96, 1.52, 1.56,
    1.30, 0.55, -0.53, -1.38, -0.53, 0.24, 0.86, 1.66, 0.62, -0.29, -1.19, -1.47, -1.27, -0.77,
    0.38, 1.87, -0.24, -1.16, -1.46, -1.47,
];

/// VK's stand-in cover rather than a real one: its brightness follows the
/// note's shape (VK's six stand-ins match it by 0.78 or more), and it is
/// one bright colour throughout. The shape alone also matches some real
/// covers (a photo lit from one side, a dark one-colour picture), so all
/// three must hold; checked on 2500 cached covers.
pub fn vk_placeholder(bytes: &[u8]) -> bool {
    image::load_from_memory(bytes).is_ok_and(|picture| note_stand_in(&picture.into_rgba8()))
}

/// The same check on the pixels of a picture already decoded for the screen:
/// its size and four bytes for each.
pub fn vk_placeholder_pixels([width, height]: [usize; 2], rgba: &[u8]) -> bool {
    image::RgbaImage::from_raw(width as u32, height as u32, rgba.to_vec())
        .is_some_and(|rgba| note_stand_in(&rgba))
}

fn note_stand_in(picture: &image::RgbaImage) -> bool {
    use image::imageops::{FilterType, resize};
    if picture.width() == 0 || picture.height() == 0 {
        return false;
    }
    let small = image::DynamicImage::ImageRgba8(resize(picture, 8, 8, FilterType::Triangle));
    note_shaped(&small.into_luma8())
        && one_bright_colour(&resize(picture, 16, 16, FilterType::Triangle))
}

/// Every pixel bright, nearly all of them coloured, and in one hue.
fn one_bright_colour(picture: &image::RgbaImage) -> bool {
    let (mut x, mut y, mut coloured) = (0.0_f32, 0.0_f32, 0_u32);
    for pixel in picture.pixels() {
        let [red, green, blue, _] = pixel.0.map(f32::from);
        let max = red.max(green).max(blue);
        let chroma = max - red.min(green).min(blue);
        if max < 102.0 {
            return false;
        }
        if chroma / max <= 0.15 {
            continue;
        }
        let sector = if max == red {
            ((green - blue) / chroma).rem_euclid(6.0)
        } else if max == green {
            (blue - red) / chroma + 2.0
        } else {
            (red - green) / chroma + 4.0
        };
        let hue = sector * std::f32::consts::FRAC_PI_3;
        x += hue.cos();
        y += hue.sin();
        coloured += 1;
    }
    let pixels = picture.width() * picture.height();
    coloured * 10 >= pixels * 9 && x.hypot(y) >= 0.97 * coloured as f32
}

fn note_shaped(small: &image::GrayImage) -> bool {
    let values: Vec<f32> = small.pixels().map(|pixel| f32::from(pixel.0[0])).collect();
    if values.len() != 64 {
        return false;
    }
    let mean = values.iter().sum::<f32>() / 64.0;
    let spread = (values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f32>()
        / 64.0)
        .sqrt();
    if spread < 1.0 {
        return false;
    }
    let likeness = values
        .iter()
        .zip(PLACEHOLDER_SHAPE)
        .map(|(value, shape)| (value - mean) / spread * shape)
        .sum::<f32>()
        / 64.0;
    likeness >= 0.75
}

/// A cover every player shows: JPEG and PNG as they are, anything else
/// (VK also serves WebP) turned into a JPEG. `None` if it is no picture.
pub fn tag_cover(bytes: Vec<u8>) -> Option<Vec<u8>> {
    match image::guess_format(&bytes).ok()? {
        image::ImageFormat::Jpeg | image::ImageFormat::Png => Some(bytes),
        _ => {
            let picture = image::load_from_memory(&bytes).ok()?.into_rgb8();
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
                .encode_image(&picture)
                .ok()?;
            Some(jpeg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_downloads_folder_follows_the_users_xdg_setting() {
        let home = Path::new("/home/someone");
        let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Рабочий стол\"\nXDG_DOWNLOAD_DIR=\"$HOME/Загрузки\"\n";
        let downloads = UserDir::Downloads;
        assert_eq!(
            xdg_user_dir(text, downloads, home),
            Some(home.join("Загрузки"))
        );
        assert_eq!(
            xdg_user_dir("XDG_DOWNLOAD_DIR=\"/data/dl\"", downloads, home),
            Some(PathBuf::from("/data/dl"))
        );
        assert_eq!(
            xdg_user_dir("XDG_DOWNLOAD_DIR=\"$HOME/\"", downloads, home),
            None
        );
        assert_eq!(
            xdg_user_dir("XDG_MUSIC_DIR=\"$HOME/Music\"", downloads, home),
            None
        );
        assert_eq!(
            xdg_user_dir("XDG_MUSIC_DIR=\"$HOME/Музыка\"", UserDir::Music, home),
            Some(home.join("Музыка"))
        );
    }

    /// What a `.flac` file consists of: its blocks and where its sound starts.
    fn flac_blocks(file: &[u8]) -> (Vec<(u8, &[u8])>, usize) {
        assert!(file.starts_with(b"fLaC"));
        let (mut at, mut blocks) = (4, Vec::new());
        loop {
            let size = u32::from_be_bytes([0, file[at + 1], file[at + 2], file[at + 3]]) as usize;
            blocks.push((file[at] & 0x7f, &file[at + 4..at + 4 + size]));
            let last = file[at] & 0x80 != 0;
            at += 4 + size;
            if last {
                return (blocks, at);
            }
        }
    }

    #[test]
    fn a_flac_is_saved_as_a_file_of_its_own_with_its_names_and_cover() {
        use crate::audio::media_decoder::{Cancellation, decode_file, mp4::tests::flac_mp4};
        let directory = tempfile::tempdir().unwrap();
        let packed = directory.path().join("track.m4a");
        std::fs::write(&packed, flac_mp4(2, 0)).unwrap();
        let open = || {
            let file = std::fs::File::open(&packed).unwrap();
            PackedFlac::open(file).unwrap().expect("a FLAC inside")
        };
        let cover = b"\x89PNG synthetic".to_vec();
        let mut saved = Vec::new();
        let tags = Tags {
            title: "Песня",
            artist: "Кто-то, Someone",
            album: Some("Альбом"),
            cover: Some(&cover),
        };
        flac(open(), &tags, &mut saved).unwrap();
        let (blocks, _) = flac_blocks(&saved);
        let kinds: Vec<_> = blocks.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, [0, 4, 6]);
        assert_eq!(blocks[0].1.len(), 34);
        for text in ["TITLE=Песня", "ARTIST=Кто-то, Someone", "ALBUM=Альбом"] {
            let size = (text.len() as u32).to_le_bytes();
            let field = [&size[..], text.as_bytes()].concat();
            let written = blocks[1].1.windows(field.len()).any(|bytes| bytes == field);
            assert!(written, "{text}");
        }
        assert!(blocks[2].1.ends_with(&cover));
        assert!(blocks[2].1.windows(9).any(|bytes| bytes == b"image/png"));

        // Without an album and a cover neither is mentioned.
        let mut plain = Vec::new();
        let tags = Tags {
            album: None,
            cover: None,
            ..tags
        };
        flac(open(), &tags, &mut plain).unwrap();
        let (blocks, _) = flac_blocks(&plain);
        assert_eq!(blocks.len(), 2);
        assert!(!blocks[1].1.windows(5).any(|bytes| bytes == b"ALBUM"));

        // It sounds the same as what VK sent, sample for sample.
        let file = directory.path().join("track.flac");
        std::fs::write(&file, saved).unwrap();
        let sound = |path: &Path| {
            let mut pcm = Vec::new();
            decode_file(path, &Cancellation::default(), |part| {
                pcm.extend_from_slice(part)
            })
            .unwrap();
            pcm
        };
        let (saved, original) = (sound(&file), sound(&packed));
        assert!(saved.len() > 2 * 48_000);
        assert!(saved == original);
    }

    #[test]
    fn a_track_file_is_named_after_it_and_never_replaces_another() {
        assert_eq!(
            file_name("A/B", "Song: Live?", "mp3"),
            "A B — Song Live.mp3"
        );
        assert_eq!(file_name("", "  ", "mp3"), "track.mp3");
        assert_eq!(file_name("Artist", "", "m4a"), "Artist.m4a");
        let dir = tempfile::tempdir().unwrap();
        let first = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        std::fs::write(first.path(), b"one").unwrap();
        let second = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        std::fs::write(second.path(), b"two").unwrap();
        let a = place(first, dir.path(), "x.mp3").unwrap();
        let b = place(second, dir.path(), "x.mp3").unwrap();
        assert_eq!(a.file_name().unwrap(), "x.mp3");
        assert_eq!(b.file_name().unwrap(), "x (2).mp3");
        assert_eq!(std::fs::read(a).unwrap(), b"one");
    }

    #[test]
    fn vks_own_tags_are_left_out_and_only_the_audio_is_kept() {
        // An ID3v2.4 tag naming only the encoder, the audio, an ID3v1 tag.
        let mut file = b"ID3\x04\x00\x00\x00\x00\x00\x0aTSSE..Lavf".to_vec();
        file.extend_from_slice(b"\xff\xfbAUDIO-FRAMES");
        let mut v1 = b"TAG".to_vec();
        v1.resize(128, 0);
        file.extend_from_slice(&v1);
        let (start, end) = audio_range(&mut io::Cursor::new(&file)).unwrap();
        assert_eq!(&file[start as usize..end as usize], b"\xff\xfbAUDIO-FRAMES");
        // Untagged audio stays whole.
        let plain = b"\xff\xfbONLY-AUDIO".to_vec();
        assert_eq!(
            audio_range(&mut io::Cursor::new(&plain)).unwrap(),
            (0, plain.len() as u64)
        );
        // Two tags in a row, the first with a footer.
        let mut two = b"ID3\x04\x00\x10\x00\x00\x00\x02ab3DI\x04\x00\x10\x00\x00\x00\x02".to_vec();
        two.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x01x");
        two.extend_from_slice(b"\xff\xfbREST");
        let (start, end) = audio_range(&mut io::Cursor::new(&two)).unwrap();
        assert_eq!(&two[start as usize..end as usize], b"\xff\xfbREST");
    }

    #[test]
    fn vks_note_stand_in_is_told_from_a_real_cover_in_any_colour() {
        let encode = |picture: image::RgbImage| {
            let mut png = Vec::new();
            image::DynamicImage::ImageRgb8(picture)
                .write_to(&mut io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            png
        };
        // The note's shape drawn large in two colours, as VK does.
        for tint in [[230_u8, 130, 90], [60, 110, 240]] {
            let note = image::RgbImage::from_fn(240, 240, |x, y| {
                let shade = PLACEHOLDER_SHAPE[(y / 30 * 8 + x / 30) as usize];
                let light = (0.8 + shade * 0.1).clamp(0.0, 1.0);
                image::Rgb(tint.map(|channel| (f32::from(channel) * light) as u8))
            });
            // Decoded for the screen (and made smaller), it is still told.
            let screen =
                image::imageops::resize(&note, 96, 96, image::imageops::FilterType::Triangle);
            let decoded = image::DynamicImage::ImageRgb8(screen).into_rgba8();
            assert!(
                vk_placeholder_pixels([96, 96], decoded.as_raw()),
                "{tint:?}"
            );
            assert!(vk_placeholder(&encode(note)), "{tint:?}");
        }
        // A real picture: a diagonal split and a flat one; and no picture.
        let split = image::RgbImage::from_fn(240, 240, |x, y| {
            image::Rgb(if x > y { [20, 20, 30] } else { [220, 200, 180] })
        });
        // The note's shape, but dark, or in several hues: real pictures.
        let note = |colour: &dyn Fn(u32, f32) -> [u8; 3]| {
            image::RgbImage::from_fn(240, 240, |x, y| {
                let cell = (y / 30 * 8 + x / 30) as usize;
                image::Rgb(colour(x / 30, PLACEHOLDER_SHAPE[cell]))
            })
        };
        let dark = note(&|_, shade| {
            let light = (0.3 + shade * 0.1).clamp(0.0, 1.0);
            [200, 40, 30].map(|channel: u8| (f32::from(channel) * light) as u8)
        });
        assert!(!vk_placeholder(&encode(dark)));
        let hues = [
            [230_u8, 60, 60],
            [60, 230, 60],
            [60, 60, 230],
            [230, 230, 60],
        ];
        let many = note(&|column, shade| {
            let light = (0.8 + shade * 0.1).clamp(0.0, 1.0);
            hues[column as usize % 4].map(|channel| (f32::from(channel) * light) as u8)
        });
        assert!(!vk_placeholder(&encode(many)));
        let decoded = image::DynamicImage::ImageRgb8(split.clone()).into_rgba8();
        assert!(!vk_placeholder_pixels([240, 240], decoded.as_raw()));
        assert!(!vk_placeholder(&encode(split)));
        let flat = image::RgbImage::from_pixel(64, 64, image::Rgb([90, 90, 90]));
        assert!(!vk_placeholder(&encode(flat)));
        assert!(!vk_placeholder(b"not a picture"));
    }

    #[test]
    fn a_webp_cover_becomes_a_jpeg_and_jpeg_and_png_stay_as_they_are() {
        let picture = image::RgbImage::from_pixel(4, 4, image::Rgb([200, 40, 90]));
        let mut webp = Vec::new();
        image::DynamicImage::ImageRgb8(picture)
            .write_to(&mut io::Cursor::new(&mut webp), image::ImageFormat::WebP)
            .unwrap();
        let cover = tag_cover(webp).unwrap();
        assert_eq!(
            image::guess_format(&cover).unwrap(),
            image::ImageFormat::Jpeg
        );
        let jpeg = b"\xff\xd8\xff\xe0 synthetic".to_vec();
        assert_eq!(tag_cover(jpeg.clone()), Some(jpeg));
        assert_eq!(tag_cover(b"not a picture".to_vec()), None);
    }

    #[test]
    fn the_id3_tag_carries_the_names_and_cover_in_its_declared_size() {
        let tag = id3(&Tags {
            title: "Песня",
            artist: "Artist",
            album: Some("Album"),
            cover: Some(b"\xff\xd8\xff synthetic jpeg"),
        });
        assert!(tag.starts_with(b"ID3\x03\x00\x00"));
        let size = tag[6..10]
            .iter()
            .fold(0usize, |size, byte| (size << 7) | usize::from(*byte));
        assert_eq!(size, tag.len() - 10);
        for id in [b"TIT2", b"TPE1", b"TALB", b"APIC"] {
            assert!(tag.windows(4).any(|window| window == id), "{id:?}");
        }
        let title: Vec<u8> = "Песня".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(tag.windows(title.len()).any(|window| window == title));
    }
}
