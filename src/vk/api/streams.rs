//! Playable streams: picking a server from `audio_streams`, decoding
//! VK's obfuscated links and resolving a track to its stream.

use super::*;
use crate::audio::quality::{self, Format, Quality};

// Per-track URL hashes are credentials for the private reload endpoint.
#[derive(Clone, Default)]
pub(super) struct StreamInfo {
    pub(super) reload_id: Option<Zeroizing<String>>,
    pub(super) original_url: Option<Zeroizing<String>>,
    pub(super) access_key: Option<Zeroizing<String>>,
    pub(super) track_code: Option<String>,
    /// VK's current delivery (`audio_streams`): the track's file on its main
    /// server and a fallback one. VK's site plays these; the older link (row
    /// index 2, `original_url`/`reload_id`) can point at a media proxy that
    /// answers 504 for a track the site plays fine.
    pub(super) servers: Option<MediaServers>,
}

/// The one file of `audio_streams` that suits the chosen quality. The rest
/// are not kept: after a change of the quality VK is asked again.
#[derive(Clone)]
pub(super) struct MediaServers {
    /// The quality it was picked for.
    pub(super) quality: Quality,
    pub(super) format: Format,
    pub(super) main: Zeroizing<String>,
    pub(super) fallback: Option<Zeroizing<String>>,
    /// The MP3 of a track served as FLAC (`AudioLink::twin`).
    pub(super) twin: Option<Zeroizing<String>>,
}

impl MediaServers {
    pub(super) fn link(&self, server: Server) -> Result<AudioLink, ApiError> {
        let (name, url) = match server {
            Server::Main => ("main", Some(&self.main)),
            Server::Fallback => ("fallback", self.fallback.as_ref()),
        };
        let url = validate_stream(url.ok_or(ApiError::NoStream)?)?;
        crate::diagnostics::event(
            "stream",
            &format!(
                "link: audio_streams {name} server; {}",
                self.format.vk_name()
            ),
        );
        Ok(AudioLink {
            url,
            format: self.format,
            twin: self.twin.clone(),
        })
    }
}

/// Where a track's audio is.
#[derive(Clone)]
pub struct AudioLink {
    pub url: String,
    pub format: Format,
    /// The same track as MP3, for a FLAC: its loudness is estimated from
    /// pieces of this much smaller file.
    pub twin: Option<Zeroizing<String>>,
}

/// Which link of a track to play.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Server {
    /// The first try: `audio_streams`' main server, else the older link.
    Main,
    /// One more try after the first failed: the fallback server, else the
    /// older link.
    Fallback,
}

/// How long a track asked for right after the start waits for the account to
/// be confirmed.
const VERIFICATION_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });

/// What VK's `audio_streams` has for the chosen quality: in a website row a
/// JSON string (or object) at index 12, in an object its own field or `extra`.
pub(super) fn media_servers(raw: &Value, quality: Quality) -> Option<MediaServers> {
    let extra = if let Some(row) = raw.as_array() {
        row.get(12)?
    } else if raw.get("audio_streams").is_some() {
        raw
    } else {
        raw.get("extra")?
    };
    let parsed;
    let extra = match extra {
        Value::String(text) if text.len() <= 65_536 => {
            parsed = serde_json::from_str::<Value>(text).ok()?;
            &parsed
        }
        other => other,
    };
    let streams = extra.get("audio_streams")?.as_array()?;
    let link = |format: Format, field| {
        streams
            .iter()
            .find(|stream| stream.get("type").and_then(Value::as_str) == Some(format.vk_name()))?
            .get(field)
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty() && url.len() <= 32_768)
            .and_then(|url| validate_stream(url).ok())
            .map(Zeroizing::new)
    };
    quality.formats().into_iter().find_map(|format| {
        Some(MediaServers {
            quality,
            format,
            main: link(format, "url")?,
            fallback: link(format, "fallback_url"),
            twin: (format == Format::Flac)
                .then(|| link(Format::Mp3, "url"))
                .flatten(),
        })
    })
}

pub(super) fn stream_info(raw: &Value, key: (i64, i64)) -> StreamInfo {
    let (url, action_hash, url_hash) = if let Some(row) = raw.as_array() {
        let hashes: Vec<_> = row
            .get(13)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .split('/')
            .collect();
        (
            row.get(2).and_then(Value::as_str),
            hashes.get(2).copied(),
            hashes.get(5).copied(),
        )
    } else {
        (
            raw.get("url").and_then(Value::as_str),
            raw.get("actionHash").and_then(Value::as_str),
            raw.get("urlHash").and_then(Value::as_str),
        )
    };
    fn hash(value: Option<&str>) -> Option<&str> {
        value.filter(|s| {
            !s.is_empty()
                && s.len() <= 512
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
    }
    let reload_id = hash(action_hash)
        .zip(hash(url_hash))
        .map(|(a, u)| Zeroizing::new(format!("{}_{}_{}_{}", key.0, key.1, a, u)));
    let original_url = url
        .filter(|url| !url.is_empty() && url.len() <= 32_768)
        .map(|url| Zeroizing::new(url.to_owned()));
    StreamInfo {
        reload_id,
        original_url,
        servers: media_servers(raw, quality::current()),
        // These are request credentials/context, kept only in this verified
        // client's RAM. They are never serialized into Track or metadata caches.
        access_key: home_access(if let Some(row) = raw.as_array() {
            row.get(24)
        } else {
            raw.get("access_key").or_else(|| raw.get("accessKey"))
        })
        .or_else(|| hash(url_hash).map(|key| Zeroizing::new(key.to_owned()))),
        track_code: (if let Some(row) = raw.as_array() {
            row.get(20)
        } else {
            raw.get("track_code").or_else(|| raw.get("trackCode"))
        })
        .and_then(Value::as_str)
        .filter(|code| {
            !code.is_empty() && code.len() <= 8192 && !code.chars().any(char::is_control)
        })
        .map(str::to_owned),
    }
}

pub(super) const VK_ALPHABET: &[u8; 65] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMN0PQRSTUVWXYZO123456789+/=";

/// Decode VK's masked stream URL with the account-specific web transformations.
/// The transformations run in Rust; no website JavaScript is evaluated.
pub(super) fn decode_stream(url: &str, viewer: i64) -> Result<String, ApiError> {
    let result = decode_stream_inner(url, viewer);
    if result.is_err() {
        crate::diagnostics::event(
            "stream",
            if url.contains("audio_api_unavailable") {
                "decode_failed kind=masked"
            } else {
                "decode_failed kind=direct"
            },
        );
    }
    result
}

pub(super) fn decode_stream_inner(url: &str, viewer: i64) -> Result<String, ApiError> {
    if url.is_empty() || url.len() > 32_768 {
        return Err(ApiError::NoStream);
    }
    let decoded = if url.contains("audio_api_unavailable") {
        let extra = url.split_once("?extra=").ok_or(ApiError::NoStream)?.1;
        let (data, operations) = extra.split_once('#').ok_or(ApiError::NoStream)?;
        let mut data = decode_vk_base64(data)?;
        let operations = decode_vk_base64(operations)?;
        let commands: Vec<_> = operations
            .split(|b| *b == b'\t')
            .filter(|cmd| !cmd.is_empty())
            .collect();
        if commands.len() > 32 {
            return Err(ApiError::NoStream);
        }
        for command in commands.into_iter().rev() {
            let mut parts = command.split(|b| *b == 11);
            let op = parts.next().ok_or(ApiError::NoStream)?;
            let arg = parts.next();
            if parts.next().is_some() {
                return Err(ApiError::NoStream);
            }
            let integer = || -> Result<i64, ApiError> {
                std::str::from_utf8(arg.ok_or(ApiError::NoStream)?)
                    .ok()
                    .and_then(|s| s.parse::<i64>().ok())
                    .ok_or(ApiError::NoStream)
            };
            match op {
                b"v" => data.reverse(),
                b"x" => {
                    let key = *arg.and_then(|a| a.first()).ok_or(ApiError::NoStream)?;
                    for byte in &mut data {
                        *byte ^= key;
                    }
                }
                b"r" => {
                    let shift = integer()?;
                    for byte in &mut data {
                        if let Some(index) = VK_ALPHABET.iter().position(|b| b == byte) {
                            *byte = VK_ALPHABET[(index as i64 - shift).rem_euclid(65) as usize];
                        }
                    }
                }
                b"s" => shuffle(&mut data, integer()?)?,
                b"i" => {
                    crate::diagnostics::event(
                        "stream",
                        if viewer > i64::from(i32::MAX) {
                            "decode_operation=i bigint=true viewer_large=true"
                        } else {
                            "decode_operation=i bigint=true viewer_large=false"
                        },
                    );
                    // Current first-party audioUnmaskSource converts both
                    // operands to BigInt, unlike the separate numeric `s`
                    // operation. Truncating a newer VK account ID to i32
                    // corrupts every masked URL using this operation.
                    // parseInt and vk.id are JS Numbers before BigInt, so keep
                    // their IEEE integer rounding for values above 2^53 too.
                    let argument = (integer()? as f64) as i128;
                    let viewer = (viewer as f64) as i128;
                    shuffle_bigint(&mut data, argument ^ viewer);
                }
                _ => return Err(ApiError::NoStream),
            }
        }
        String::from_utf8(data).map_err(|_| ApiError::NoStream)?
    } else {
        url.to_owned()
    };
    validate_stream(&decoded)
}

pub(super) fn decode_vk_base64(input: &str) -> Result<Vec<u8>, ApiError> {
    if input.len() > 32_768 || input.len() % 4 == 1 {
        return Err(ApiError::NoStream);
    }
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0_u32;
    let mut count = 0;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        let value = VK_ALPHABET[..64]
            .iter()
            .position(|b| *b == byte)
            .ok_or(ApiError::NoStream)? as u32;
        buffer = (buffer << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            output.push(((buffer >> count) & 255) as u8);
        }
        buffer &= (1 << count) - 1;
    }
    Ok(output)
}

pub(super) fn shuffle(data: &mut [u8], seed: i64) -> Result<(), ApiError> {
    let len = data.len();
    if len == 0 {
        return Ok(());
    }
    let mut seed = seed.checked_abs().ok_or(ApiError::NoStream)?;
    let mut indices = vec![0; len];
    for position in (0..len).rev() {
        // JS bitwise XOR first converts both operands to signed 32-bit values.
        let lhs = (len * (position + 1)) as i32;
        let rhs = seed.wrapping_add(position as i64) as i32;
        seed = i64::from(lhs ^ rhs) % len as i64;
        indices[position] = if seed < 0 {
            (len as i64 + seed) as usize
        } else {
            seed as usize
        };
    }
    for position in 1..len {
        data.swap(position, indices[len - 1 - position]);
    }
    Ok(())
}

/// The native BigInt branch of `s` uses arbitrary-width XOR/addition until the
/// first modulo, after which the seed is smaller than the bounded URL length.
/// The inputs are bounded 64-bit numbers; u128 covers every intermediate here.
pub(super) fn shuffle_bigint(data: &mut [u8], seed: i128) {
    let len = data.len();
    if len == 0 {
        return;
    }
    let mut seed = seed.unsigned_abs();
    let mut indices = vec![0; len];
    for position in (0..len).rev() {
        seed = ((len as u128 * (position + 1) as u128) ^ (seed + position as u128)) % len as u128;
        indices[position] = seed as usize;
    }
    for position in 1..len {
        data.swap(position, indices[len - 1 - position]);
    }
}

pub(super) fn validate_stream(value: &str) -> Result<String, ApiError> {
    if value
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(ApiError::NoStream);
    }
    let url = reqwest::Url::parse(value).map_err(|_| ApiError::NoStream)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
        || url.fragment().is_some()
        || url.host_str().is_none_or(|host| {
            host == "localhost"
                || host.ends_with(".localhost")
                || host.ends_with(".local")
                || !host.contains('.')
                || host.parse::<std::net::IpAddr>().is_ok()
        })
        || value.contains("audio_api_unavailable")
    {
        return Err(ApiError::NoStream);
    }
    Ok(url.into())
}

impl ApiClient {
    pub(super) fn commit_home_streams(
        &self,
        owner: i64,
        generation: u64,
        streams: HashMap<(i64, i64), StreamInfo>,
        canceled: &AtomicBool,
    ) -> Result<(), ApiError> {
        let mut state = self.state.lock().map_err(|_| ApiError::Unverified)?;
        if canceled.load(Ordering::Acquire) {
            return Err(ApiError::Canceled);
        }
        if state.verified_owner != Some(owner) || state.generation != generation {
            return Err(ApiError::Unverified);
        }
        for (key, info) in streams {
            if let Some(existing) = state.streams.get_mut(&key) {
                // Home can contain metadata-only previews. They must not erase
                // playable credentials already obtained from the library.
                if info.reload_id.is_some() {
                    existing.reload_id = info.reload_id;
                }
                if info.original_url.is_some() {
                    existing.original_url = info.original_url;
                }
                if info.access_key.is_some() {
                    existing.access_key = info.access_key;
                }
                if info.track_code.is_some() {
                    existing.track_code = info.track_code;
                }
                if info.servers.is_some() {
                    existing.servers = info.servers;
                }
            } else {
                state.streams.insert(key, info);
            }
        }
        Ok(())
    }

    /// Restore volatile playback information for a persisted metadata row.
    /// Current VK code uses the plural metadata reload before the hash-protected
    /// singular stream reload. No private hashes are read from or written to disk.
    pub fn resolve_cached(
        &self,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<AudioLink, ApiError> {
        self.resolve_with(key, canceled, false)
    }

    /// The link for one more try after the media server failed the first:
    /// `audio_streams`' fallback server. A track known without
    /// `audio_streams` is asked of VK again (`reload_audios` gives them),
    /// and its main server is tried. Without them, the older link once more.
    pub fn resolve_retry(
        &self,
        key: (i64, i64),
        canceled: &AtomicBool,
    ) -> Result<AudioLink, ApiError> {
        self.resolve_with(key, canceled, true)
    }

    /// The link to save the track's file by, in `quality`: a better one than
    /// tracks play in is asked of VK for this file alone.
    pub fn resolve_to_save(
        &self,
        key: (i64, i64),
        quality: Quality,
        canceled: &AtomicBool,
        retry: bool,
    ) -> Result<AudioLink, ApiError> {
        if quality == quality::current() {
            return self.resolve_with(key, canceled, retry);
        }
        let lookup = CatalogLookup {
            canceled,
            deadline: Instant::now() + LOOKUP_BUDGET,
        };
        let (owner, generation) = {
            let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
            let owner = state.verified_owner.ok_or(ApiError::Unverified)?;
            (owner, state.generation)
        };
        let value = self.request_metadata(owner, generation, key, &lookup)?;
        let row = parse_audio_get_by_id_row(&value, key)?;
        match media_servers(row, quality) {
            Some(servers) if retry => servers
                .link(Server::Fallback)
                .or_else(|_| servers.link(Server::Main)),
            Some(servers) => servers.link(Server::Main),
            None => self.resolve_with(key, canceled, retry),
        }
    }

    /// Whether the account is confirmed, so that VK can be asked at once.
    pub fn verified(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| state.verified_owner.is_some())
    }

    pub(super) fn resolve_with(
        &self,
        key: (i64, i64),
        canceled: &AtomicBool,
        retry: bool,
    ) -> Result<AudioLink, ApiError> {
        let lookup = CatalogLookup {
            canceled,
            deadline: Instant::now() + LOOKUP_BUDGET,
        };
        lookup.check()?;
        let verification_deadline = Instant::now() + VERIFICATION_WAIT;
        // A link picked for another quality is only good for when VK does not
        // answer.
        let (owner, generation, mut known, stale) = loop {
            lookup.check()?;
            {
                let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
                if let Some(owner) = state.verified_owner {
                    let info = state.streams.get(&key);
                    let stale = info
                        .and_then(|info| info.servers.as_ref())
                        .is_some_and(|servers| servers.quality != quality::current());
                    break (owner, state.generation, info.is_some() && !stale, stale);
                }
            }
            if Instant::now() >= verification_deadline {
                return Err(ApiError::Unverified);
            }
            thread::sleep(Duration::from_millis(25));
        };
        if key.0 == 0 || key.1 <= 0 {
            return Err(ApiError::NoStream);
        }
        if known {
            let mut server = Server::Main;
            if retry {
                // The link may be old: VK is asked for the track again.
                let failed = self.main_server(key)?;
                if let Err(ApiError::Canceled) =
                    self.reload_metadata(owner, generation, key, &lookup)
                {
                    return Err(ApiError::Canceled);
                }
                server = self.server_after(key, failed.as_deref().map(String::as_str))?;
            }
            let result = self.resolve_on(key, server);
            lookup.check()?;
            match result {
                Ok(link) => return Ok(link),
                // Catalog placeholders and expired per-track metadata can be
                // refreshed without discarding the library's logical cursor.
                Err(ApiError::NoStream) => known = false,
                Err(error) => return Err(error),
            }
        }
        if !known {
            match self.reload_metadata(owner, generation, key, &lookup) {
                Err(error) if !stale || error == ApiError::Canceled => return Err(error),
                _ => {}
            }
        }
        lookup.check()?;
        let result = self.resolve(key);
        lookup.check()?;
        result
    }

    fn main_server(&self, key: (i64, i64)) -> Result<Option<Zeroizing<String>>, ApiError> {
        let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
        let servers = state
            .streams
            .get(&key)
            .and_then(|info| info.servers.as_ref());
        Ok(servers.map(|servers| servers.main.clone()))
    }

    /// Which server to ask once `failed`, the main server's link, did not
    /// play: the same one with a new link, or the other one.
    pub(super) fn server_after(
        &self,
        key: (i64, i64),
        failed: Option<&str>,
    ) -> Result<Server, ApiError> {
        let now = self.main_server(key)?;
        Ok(match (failed, now) {
            (Some(failed), Some(now)) if now.as_str() == failed => Server::Fallback,
            _ => Server::Main,
        })
    }

    pub(super) fn reload_metadata(
        &self,
        owner: i64,
        generation: u64,
        key: (i64, i64),
        lookup: &CatalogLookup<'_>,
    ) -> Result<(), ApiError> {
        let value = self.request_metadata(owner, generation, key, lookup)?;
        let row = parse_audio_get_by_id_row(&value, key)?;
        lookup.check()?;
        self.commit_reload_metadata(owner, generation, key, row)
    }

    fn request_metadata(
        &self,
        owner: i64,
        generation: u64,
        key: (i64, i64),
        lookup: &CatalogLookup<'_>,
    ) -> Result<Value, ApiError> {
        lookup.check()?;
        let access_key = self
            .state
            .lock()
            .ok()
            .and_then(|state| state.streams.get(&key)?.access_key.clone());
        let audio_id = match access_key {
            Some(access_key) => format!("{}_{}_{}", key.0, key.1, access_key.as_str()),
            None => format!("{}_{}", key.0, key.1),
        };
        self.detail_request(
            owner,
            generation,
            "audio.getById",
            vec![("audios", audio_id)],
            lookup.canceled,
        )
    }

    pub(super) fn commit_reload_metadata(
        &self,
        owner: i64,
        generation: u64,
        key: (i64, i64),
        row: &Value,
    ) -> Result<(), ApiError> {
        let mut info = stream_info(row, key);
        if info.reload_id.is_none() && info.original_url.is_none() && info.servers.is_none() {
            return Err(ApiError::NoStream);
        }
        let mut state = self.state.lock().map_err(|_| ApiError::Unverified)?;
        if state.verified_owner != Some(owner) || state.generation != generation {
            return Err(ApiError::Unverified);
        }
        if info.access_key.is_none()
            && let Some(existing) = state.streams.get(&key)
        {
            info.access_key = existing.access_key.clone();
        }
        state.streams.insert(key, info);
        Ok(())
    }

    /// Resolve one track already returned by this verified session.
    /// The short-lived media URL is returned to the decoder, never logged.
    pub fn resolve(&self, key: (i64, i64)) -> Result<AudioLink, ApiError> {
        self.resolve_on(key, Server::Main)
    }

    /// Returns the track's VK `access_key` when known in this verified session,
    /// sanitized to the alphanumeric format accepted in `https://vk.ru/audio<owner>_<id>_<key>`
    /// links (`link_router`).
    pub fn track_access_key(&self, key: (i64, i64)) -> Option<String> {
        let state = self.state.lock().ok()?;
        let access = state.streams.get(&key)?.access_key.as_deref()?;
        (!access.is_empty()
            && access.len() <= 64
            && access.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| access.to_owned())
    }

    pub(super) fn resolve_on(
        &self,
        key: (i64, i64),
        server: Server,
    ) -> Result<AudioLink, ApiError> {
        let (viewer, info) = {
            let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
            let viewer = state.verified_owner.ok_or(ApiError::Unverified)?;
            let info = state.streams.get(&key).cloned().ok_or(ApiError::NoStream)?;
            (viewer, info)
        };
        match info.servers.map(|servers| servers.link(server)) {
            None | Some(Err(ApiError::NoStream)) => {}
            Some(link) => return link,
        }
        crate::diagnostics::event("stream", "link: older link");
        Ok(AudioLink {
            url: decode_stream(
                info.original_url
                    .as_deref()
                    .map(|s| s.as_str())
                    .ok_or(ApiError::NoStream)?,
                viewer,
            )?,
            format: Format::Mp3,
            twin: None,
        })
    }
}
