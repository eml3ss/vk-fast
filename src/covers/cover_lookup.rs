//! Covers for tracks VK has none for. VK hands such a track one of a few
//! shared stand-ins (a big music note); `cover_art` recognises them as
//! they load (`mark_placeholder`). A track with a stand-in or no cover at
//! all is then looked up by its title and main artist only: no VK data or
//! credentials leave. Drawn rows go first, then the rest of the open list
//! (`prefetch`), so covers are mostly there before a row scrolls into view.
//!
//! Sources, best first: Deezer's public search (six requests in flight,
//! within its limit); for what it lacks, side by side, iTunes Search on its
//! own slow lane (about 20 requests a minute) and SoundCloud
//! (`soundcloud`, where most uploads without a cover come from; only
//! confirmed covers), then NetEase. A cover from a better source replaces
//! one shown meanwhile. A result counts only with the same title, the same
//! main artist and a length within 5 % (at least 8 s). Answers, found or
//! not, are kept in a private file, so a track is asked about once; one
//! that was not found is asked again after a month (after an hour when a
//! source could not answer).
//!
//! The cover is swapped in where it is drawn (`cover`, `replacement`): VK's
//! data and its caches keep VK's own URL, and a real cover VK adds later
//! wins at once.
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    io::Read,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use reqwest::{blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{diagnostics::SendLogged, model::Track, ui::repaint_target::RepaintTarget};

mod soundcloud;

const DEEZER: &str = "https://api.deezer.com/search";
const ITUNES: &str = "https://itunes.apple.com/search";
const NETEASE: &str = "https://music.163.com/api/cloudsearch/pc";
/// NetEase publishes no limit; it is asked gently.
const NETEASE_GAP: Duration = Duration::from_millis(400);
/// After a refusal or no answer, NetEase is left alone this long.
const NETEASE_PAUSE: Duration = Duration::from_secs(10 * 60);
/// Deezer allows 50 requests in 5 s: at most 8 a second here.
const DEEZER_GAP: Duration = Duration::from_millis(125);
const DEEZER_WORKERS: usize = 6;
/// iTunes allows about 20 requests a minute.
const ITUNES_GAP: Duration = Duration::from_millis(3200);
/// Drawn rows waiting at most; the newest (drawn last) are asked first.
const MAX_QUEUE: usize = 200;
/// Tracks a frame may add to the queue.
const MAX_WANTED: usize = 64;
/// Tracks of the open list waiting at most, ahead of the view.
const MAX_AHEAD: usize = 120;
const MAX_RESPONSE: u64 = 512 * 1024;
const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
const MAX_PLACEHOLDERS: usize = 64;
/// A track Deezer did not have is asked about again after this long.
const MISSING_AGAIN: u64 = 30 * 24 * 60 * 60;
/// Saves are at most this frequent.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// No connection: no new lookups for a while.
const OFFLINE_PAUSE: Duration = Duration::from_secs(60);

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

#[derive(Default)]
struct State {
    enabled: bool,
    /// The saved answers have been read: before that nothing is asked.
    loaded: bool,
    /// VK's stand-in covers, by `image_id`.
    placeholders: HashSet<u64>,
    found: HashMap<(i64, i64), Found>,
    /// Waiting or being asked.
    asked: HashSet<(i64, i64)>,
    /// Drawn this frame.
    wanted: Vec<Query>,
    /// The open list's other tracks, top first.
    ahead: Vec<Query>,
    resume_at: Option<Instant>,
    unsaved: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Found {
    owner: i64,
    id: i64,
    /// `None`: no source had a matching track.
    #[serde(default)]
    url: Option<String>,
    at: u64,
    /// The sources asked (`SOURCES`); answers saved before this field are 0.
    #[serde(default)]
    sources: u8,
}

/// The set of sources tracks are looked up on, raised whenever a source is
/// added: a "not found" saved with fewer sources is asked again at the next
/// start, rather than keeping the new ones from it for a month.
/// 1: Deezer and iTunes. 2: also SoundCloud and NetEase.
const SOURCES: u8 = 2;

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    format_version: u8,
    #[serde(default)]
    placeholders: Vec<u64>,
    #[serde(default)]
    found: Vec<Found>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Query {
    key: (i64, i64),
    title: String,
    /// The main artist: what a match must name.
    artist: String,
    duration: u32,
}

impl Query {
    fn from_track(track: &Track) -> Option<Self> {
        let title = track.display_title().trim().to_owned();
        let artist = track
            .artists
            .iter()
            .map(|artist| artist.name.trim())
            .find(|name| !name.is_empty())
            .unwrap_or_else(|| track.artist.trim())
            .to_owned();
        (!title.is_empty() && !artist.is_empty()).then_some(Self {
            key: track.key(),
            title,
            artist,
            duration: track.duration,
        })
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Found(String),
    Missing,
    /// No source had it, but one could not answer: asked again soon.
    MissingForNow,
    /// Asked again later: no connection, or the service asked to slow down.
    Later(Duration),
}

enum Reply {
    Loaded(Stored),
    /// A cover shown at once while lower-ranked sources still answer.
    Better((i64, i64), String),
    Done((i64, i64), Outcome),
}

/// The part of a cover URL that names the picture: VK serves the same
/// stand-in from several hosts and with changing signatures.
fn image_id(url: &str) -> u64 {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.find('/').map_or("", |start| &rest[start..]);
    let path = path.split(['?', '#']).next().unwrap_or_default();
    // FNV-1a: stable between builds, unlike the standard hasher.
    path.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

impl State {
    fn replacement(&mut self, track: &Track) -> Option<String> {
        if !self.enabled || !self.loaded || !lookable(track) {
            return None;
        }
        if !self.stand_in(track) {
            return None;
        }
        self.found_or_wanted(track)
    }

    /// The found cover, or the track asked about when it was not yet.
    fn found_or_wanted(&mut self, track: &Track) -> Option<String> {
        if let Some(found) = self.found.get(&track.key()) {
            return found.url.clone();
        }
        if self.wanted.len() < MAX_WANTED
            && let Some(query) = self.query(track)
        {
            self.wanted.push(query);
        }
        None
    }

    /// VK's stand-in or no cover at all, on the row and on its album: a
    /// row without a picture whose album has one needs no lookup.
    fn stand_in(&self, track: &Track) -> bool {
        !self.real(track.cover_url.as_deref())
            && !self.real(
                track
                    .album
                    .as_ref()
                    .and_then(|album| album.cover_url.as_deref()),
            )
    }

    /// A picture that is not one of VK's recognised stand-ins.
    fn real(&self, url: Option<&str>) -> bool {
        url.is_some_and(|url| !self.placeholders.contains(&image_id(url)))
    }

    /// A lookup for a track not asked about yet; marks it asked.
    fn query(&mut self, track: &Track) -> Option<Query> {
        if self.resume_at.is_some_and(|at| Instant::now() < at) || self.asked.contains(&track.key())
        {
            return None;
        }
        let query = Query::from_track(track)?;
        self.asked.insert(query.key);
        Some(query)
    }

    fn prefetch(&mut self, tracks: &[Track]) {
        if !self.enabled || !self.loaded {
            return;
        }
        for track in tracks {
            if self.asked.len() >= MAX_AHEAD {
                break;
            }
            if lookable(track)
                && self.stand_in(track)
                && !self.found.contains_key(&track.key())
                && let Some(query) = self.query(track)
            {
                self.ahead.push(query);
            }
        }
    }

    fn remember(&mut self, key: (i64, i64), url: Option<String>, at: u64) {
        self.found.insert(
            key,
            Found {
                owner: key.0,
                id: key.1,
                url,
                at,
                sources: SOURCES,
            },
        );
        self.unsaved = true;
    }

    fn restore(&mut self, stored: Stored) {
        let oldest_missing = now().saturating_sub(MISSING_AGAIN);
        for found in stored.found {
            let valid = match &found.url {
                Some(url) => allowed_cover(url).is_some(),
                None => found.at >= oldest_missing && found.sources >= SOURCES,
            };
            if valid
                && (found.id > 0
                    || crate::audio::local_music::is_local_key((found.owner, found.id)))
            {
                self.found.entry((found.owner, found.id)).or_insert(found);
            }
        }
        self.placeholders.extend(stored.placeholders);
        self.loaded = true;
    }

    fn stored(&self) -> Stored {
        let mut found: Vec<Found> = self.found.values().cloned().collect();
        found.sort_by_key(|found| std::cmp::Reverse(found.at));
        found.truncate(MAX_ENTRIES);
        let mut placeholders: Vec<u64> = self.placeholders.iter().copied().collect();
        placeholders.sort_unstable();
        placeholders.truncate(MAX_PLACEHOLDERS);
        Stored {
            format_version: 1,
            placeholders,
            found,
        }
    }
}

/// Deezer's or iTunes' cover in place of VK's stand-in (or of no cover),
/// when one was found; `None` keeps the track's own cover. Looks up a
/// track not asked about yet.
pub(crate) fn replacement(track: &Track) -> Option<String> {
    STATE.with_borrow_mut(|state| state.replacement(track))
}

/// The cover to draw for a track: its row's picture, else its album's (VK
/// leaves some rows without one while the album has it), else a found one
/// in place of VK's stand-in.
pub(crate) fn cover(track: &Track) -> Option<Cow<'_, str>> {
    shown_cover(track, false)
}

/// The fullscreen cover: the album's own (it comes large) before the row's.
pub(crate) fn large_cover(track: &Track) -> Option<String> {
    shown_cover(track, true).map(Cow::into_owned)
}

fn shown_cover(track: &Track, album_first: bool) -> Option<Cow<'_, str>> {
    let row = track.cover_url.as_deref();
    let album = track
        .album
        .as_ref()
        .and_then(|album| album.cover_url.as_deref());
    let (first, second) = if album_first {
        (album, row)
    } else {
        (row, album)
    };
    STATE.with_borrow_mut(|state| {
        if let Some(found) = state.replacement(track) {
            return Some(Cow::Owned(found));
        }
        [first, second]
            .into_iter()
            .find(|url| state.real(*url))
            .flatten()
            .or(first)
            .or(second)
            .map(Cow::Borrowed)
    })
}

/// A cover others may fetch for a local file (Discord shows only public
/// pictures): its own embedded or folder cover stays on this computer, so
/// one is looked up by its tags as for a track without a cover.
pub(crate) fn public(track: &Track) -> Option<String> {
    if !crate::audio::local_music::is_local_key(track.key()) {
        return None;
    }
    STATE.with_borrow_mut(|state| {
        if !state.enabled || !state.loaded {
            return None;
        }
        state.found_or_wanted(track)
    })
}

/// VK's tracks and local files (by their tags); not VK's uploads without
/// an id.
fn lookable(track: &Track) -> bool {
    track.id > 0 || crate::audio::local_music::is_local_key(track.key())
}

/// `cover_art` recognised VK's stand-in in a loaded picture.
pub(crate) fn mark_placeholder(url: &str) {
    STATE.with_borrow_mut(|state| {
        if state.placeholders.len() < MAX_PLACEHOLDERS && state.placeholders.insert(image_id(url)) {
            state.unsaved = true;
            crate::diagnostics::event("cover", "vk stand-in recognised");
        }
    });
}

/// A found cover's address at about the size it is shown: the services
/// name the size in the address, so lists fetch 250 pixels (15–30 KiB)
/// rather than the 1000-pixel original (up to 640 KiB) only to shrink it.
/// `edge` is `cover_art`'s texture edge, flag bits included. Other
/// addresses (VK's own) are left as they are.
pub(crate) fn sized(url: &str, edge: u32) -> Cow<'_, str> {
    let edge = edge & !crate::covers::cover_cache::KEEP_ASPECT;
    let size = match edge {
        0..=256 => 250,
        257..=512 => 500,
        _ => return Cow::Borrowed(url),
    };
    let swaps = [
        ("/1000x1000-", format!("/{size}x{size}-")),
        ("/1000x1000bb.", format!("/{size}x{size}bb.")),
        ("param=1000y1000", format!("param={size}y{size}")),
    ];
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
        .unwrap_or_default();
    let on = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if on("sndcdn.com") && size == 250 {
        return Cow::Owned(url.replace("-t500x500.", "-t300x300."));
    }
    if !(on("dzcdn.net") || on("mzstatic.com") || on("music.126.net")) {
        return Cow::Borrowed(url);
    }
    swaps
        .iter()
        .find(|(from, _)| url.contains(from))
        .map_or(Cow::Borrowed(url), |(from, to)| {
            Cow::Owned(url.replacen(from, to, 1))
        })
}

/// The open list's tracks with VK's stand-in, looked up ahead of the view
/// a bounded number at a time. The app calls it now and then, not every
/// frame.
pub(crate) fn prefetch(tracks: &[Track]) {
    STATE.with_borrow_mut(|state| state.prefetch(tracks));
}

/// Only the image servers of Deezer, Apple, SoundCloud and NetEase, over
/// HTTPS.
fn allowed_cover(value: &str) -> Option<String> {
    let url = crate::model::valid_cover_url(value)?;
    let parsed = reqwest::Url::parse(&url).ok()?;
    let host = parsed.host_str()?;
    ["dzcdn.net", "mzstatic.com", "sndcdn.com", "music.126.net"]
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
        .then_some(url)
}

/// A length within 5 % (at least 8 s) of the track's, when both are known;
/// how far off it is.
fn length_off(length: f64, query: &Query) -> Option<f64> {
    let wanted = f64::from(query.duration);
    let off = (length - wanted).abs();
    (query.duration == 0 || (length > 0.0 && off <= (wanted * 0.05).max(8.0))).then_some(off)
}

/// The best matching result's cover: the same title and main artist, a
/// length within 5 % (at least 8 s), the closest length first.
fn pick(value: &Value, query: &Query) -> Result<Option<String>, Duration> {
    if let Some(error) = value.get("error") {
        // 4: "Quota limit exceeded".
        let wait = if error.get("code").and_then(Value::as_i64) == Some(4) {
            Duration::from_secs(10)
        } else {
            OFFLINE_PAUSE
        };
        return Err(wait);
    }
    let best = value
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| {
            let titled = ["title", "title_short"].iter().any(|field| {
                item.get(field)
                    .and_then(Value::as_str)
                    .is_some_and(|title| crate::lyrics::same_title(title, &query.title))
            });
            let by_artist = item
                .pointer("/artist/name")
                .and_then(Value::as_str)
                .is_some_and(|name| crate::lyrics::same_artist(name, &query.artist));
            titled && by_artist
        })
        .filter_map(|item| {
            let length = item.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
            let off = length_off(length, query)?;
            let cover = ["/album/cover_xl", "/album/cover_big"]
                .iter()
                .find_map(|field| item.pointer(field)?.as_str().and_then(allowed_cover))?;
            Some((off, cover))
        })
        .min_by(|left, right| left.0.total_cmp(&right.0));
    Ok(best.map(|(_, cover)| cover))
}

/// Deezer's search syntax quotes the fields; quotes inside would end them.
fn field(text: &str) -> String {
    text.replace('"', " ")
}

/// iTunes' best match, as Deezer's: the same title and main artist, a
/// close length. Its 100-pixel artwork address names the size, and Apple
/// serves the same picture at 1000.
fn pick_itunes(value: &Value, query: &Query) -> Option<String> {
    value
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| {
            let titled = ["trackName", "trackCensoredName"].iter().any(|field| {
                item.get(field)
                    .and_then(Value::as_str)
                    .is_some_and(|title| crate::lyrics::same_title(title, &query.title))
            });
            let by_artist = item
                .get("artistName")
                .and_then(Value::as_str)
                .is_some_and(|name| crate::lyrics::same_artist(name, &query.artist));
            titled && by_artist
        })
        .filter_map(|item| {
            let millis = item.get("trackTimeMillis").and_then(Value::as_f64);
            let off = length_off(millis.unwrap_or(0.0) / 1000.0, query)?;
            let small = item.get("artworkUrl100")?.as_str()?;
            let large = small.replace("/100x100bb.", "/1000x1000bb.");
            Some((off, allowed_cover(&large)?))
        })
        .min_by(|left, right| left.0.total_cmp(&right.0))
        .map(|(_, cover)| cover)
}

/// A response body of at most `limit` bytes.
fn read_limited(response: reqwest::blocking::Response, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    response.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

/// One search request's JSON (`None`: not JSON or too large). `Err` holds
/// the HTTP status, or `None` without an answer.
fn get_json(
    client: &Client,
    url: &str,
    params: &[(&str, &str)],
    what: &str,
) -> Result<Option<Value>, Option<u16>> {
    let response = client
        .get(url)
        .query(params)
        .header("Accept", "application/json")
        .send_logged("cover", what)
        .map_err(|_| None)?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(Some(status));
    }
    let bytes = read_limited(response, MAX_RESPONSE).ok_or(None)?;
    Ok(serde_json::from_slice(&bytes).ok())
}

fn deezer(client: &Client, query: &Query, shared: &Shared) -> Outcome {
    let strict = format!(
        "artist:\"{}\" track:\"{}\"",
        field(&query.artist),
        field(&query.title)
    );
    let loose = format!("{} {}", query.artist, query.title);
    // The plain search finds more (and faster); the field search catches a
    // song lost among others' results.
    for (what, text) in [("deezer search", loose), ("deezer search fields", strict)] {
        shared.deezer.wait();
        let value = match get_json(client, DEEZER, &[("q", &text), ("limit", "15")], what) {
            Ok(value) => value,
            Err(_) => return Outcome::Later(OFFLINE_PAUSE),
        };
        match value.as_ref().map(|value| pick(value, query)) {
            Some(Ok(Some(cover))) => return Outcome::Found(cover),
            Some(Err(wait)) => return Outcome::Later(wait),
            _ => {}
        }
    }
    Outcome::Missing
}

/// `Err`: asked again after this long.
fn itunes(client: &Client, query: &Query) -> Result<Lane, Duration> {
    let term = format!("{} {}", query.artist, query.title);
    let params = [
        ("term", term.as_str()),
        ("media", "music"),
        ("entity", "song"),
        ("limit", "15"),
    ];
    match get_json(client, ITUNES, &params, "itunes search") {
        Ok(value) => Ok(value
            .and_then(|value| pick_itunes(&value, query))
            .map_or(Lane::Missing, Lane::Found)),
        Err(_) => Err(OFFLINE_PAUSE),
    }
}

/// NetEase's best match, as the others': its search names the album's
/// cover, served at any size.
fn pick_netease(value: &Value, query: &Query) -> Option<String> {
    value
        .pointer("/result/songs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|song| {
            let titled = song
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|title| crate::lyrics::same_title(title, &query.title));
            let by_artist = song
                .get("ar")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|artist| artist.get("name")?.as_str())
                .any(|name| crate::lyrics::same_artist(name, &query.artist));
            titled && by_artist
        })
        .filter_map(|song| {
            let millis = song.get("dt").and_then(Value::as_f64).unwrap_or(0.0);
            let off = length_off(millis / 1000.0, query)?;
            let picture = song.pointer("/al/picUrl")?.as_str()?;
            let picture = picture
                .strip_prefix("http://")
                .map_or_else(|| picture.to_owned(), |rest| format!("https://{rest}"));
            Some((off, allowed_cover(&format!("{picture}?param=1000y1000"))?))
        })
        .min_by(|left, right| left.0.total_cmp(&right.0))
        .map(|(_, cover)| cover)
}

fn netease(client: &Client, query: &Query, turn: &Turn) -> Lane {
    if turn.paused() {
        return Lane::Failed;
    }
    turn.wait();
    let term = format!("{} {}", query.artist, query.title);
    let params = [("s", term.as_str()), ("type", "1"), ("limit", "20")];
    let response = client
        .get(NETEASE)
        .query(&params)
        .header("Accept", "application/json")
        .header("Referer", "https://music.163.com/")
        .send_logged("cover", "netease search");
    let value = response
        .ok()
        .filter(|response| response.status().as_u16() == 200)
        .and_then(|response| read_limited(response, MAX_RESPONSE))
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|value| value.get("code").and_then(Value::as_i64) == Some(200));
    match value {
        Some(value) => pick_netease(&value, query).map_or(Lane::Missing, Lane::Found),
        None => {
            // No answer or a refusal: left alone for a while.
            turn.pause(NETEASE_PAUSE);
            Lane::Failed
        }
    }
}

fn path() -> std::io::Result<PathBuf> {
    Ok(crate::storage::app_paths::cache_dir()?
        .join("cover-lookup")
        .join("covers.json"))
}

fn load() -> Stored {
    path()
        .and_then(|path| crate::storage::library_cache::load_private_bytes(&path, MAX_FILE))
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
        .filter(|stored| stored.format_version == 1)
        .unwrap_or_default()
}

fn save(stored: &Stored) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(stored).map_err(std::io::Error::other)?;
    crate::storage::library_cache::save_private_bytes(&path()?, &bytes, MAX_FILE)
}

fn client() -> Option<Client> {
    Client::builder()
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(6))
        .redirect(Policy::none())
        .user_agent("VK Fast (+https://github.com/eml3ss/vk-fast)")
        .build()
        .ok()
}

/// One source's answer about a track.
#[derive(Debug, PartialEq)]
enum Lane {
    Found(String),
    Missing,
    /// No answer (no connection, a refusal): not a "not found".
    Failed,
}

/// The sources after Deezer, best first: a cover from an earlier one wins.
const ITUNES_RANK: u8 = 1;
const SOUNDCLOUD_RANK: u8 = 2;
const NETEASE_RANK: u8 = 3;

/// Requests to one service at most this often, shared by the threads, and
/// a pause after it refused.
pub(super) struct Turn {
    gap: Duration,
    next: Mutex<Instant>,
    paused_until: Mutex<Option<Instant>>,
}

impl Turn {
    fn new(gap: Duration) -> Self {
        Self {
            gap,
            next: Mutex::new(Instant::now()),
            paused_until: Mutex::new(None),
        }
    }

    /// Waits for this thread's turn.
    fn wait(&self) {
        let wait = self.next.lock().map_or(Duration::ZERO, |mut next| {
            let now = Instant::now();
            let at = (*next).max(now);
            *next = at + self.gap;
            at - now
        });
        thread::sleep(wait);
    }

    fn pause(&self, length: Duration) {
        if let Ok(mut until) = self.paused_until.lock() {
            *until = Some(Instant::now() + length);
        }
    }

    fn paused(&self) -> bool {
        self.paused_until
            .lock()
            .is_ok_and(|until| until.is_some_and(|until| Instant::now() < until))
    }
}

#[derive(Default)]
struct Queue {
    /// Drawn rows: the newest last, asked first.
    now: Vec<Query>,
    /// Deezer had no match: SoundCloud, then NetEase.
    niche: VecDeque<Query>,
    /// The open list ahead of the view, top first.
    ahead: VecDeque<Query>,
    /// Deezer had no match: iTunes, on its own slow lane.
    itunes: VecDeque<Query>,
    closed: bool,
}

/// A track Deezer had no cover for, while the other sources answer.
struct Pending {
    best: Option<(u8, String)>,
    waiting: u8,
    failed: bool,
}

/// What the lookup threads share.
struct Shared {
    /// One HTTP client for every lookup thread: one runtime thread, one
    /// connection pool (requests to a service reuse its connections) and one
    /// set of root certificates, rather than one each. Built lazily off UI.
    client: OnceLock<Option<Client>>,
    queue: Mutex<Queue>,
    ready: Condvar,
    pending: Mutex<HashMap<(i64, i64), Pending>>,
    deezer: Turn,
    netease: Turn,
    soundcloud: soundcloud::SoundCloud,
    replies: Mutex<Sender<Reply>>,
    repaint: RepaintTarget,
}

impl Shared {
    fn http_client(&self) -> Option<&Client> {
        self.client.get_or_init(client).as_ref()
    }

    /// The next query from `take`, waiting for one; `None` once closed.
    fn next<T>(&self, take: impl Fn(&mut Queue) -> Option<T>) -> Option<T> {
        let mut queue = self.queue.lock().ok()?;
        loop {
            if queue.closed {
                return None;
            }
            if let Some(query) = take(&mut queue) {
                return Some(query);
            }
            queue = self.ready.wait(queue).ok()?;
        }
    }

    fn reply(&self, reply: Reply) {
        if let Ok(replies) = self.replies.lock() {
            let _ = replies.send(reply);
        }
        self.repaint.request_repaint();
    }

    /// Deezer had nothing: iTunes and the niche sources are asked side by
    /// side, so the slow iTunes lane holds nothing up.
    fn after_deezer(&self, query: Query) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(
                query.key,
                Pending {
                    best: None,
                    waiting: 2,
                    failed: false,
                },
            );
        }
        if let Ok(mut queue) = self.queue.lock() {
            queue.itunes.push_back(query.clone());
            queue.niche.push_back(query);
        }
        self.ready.notify_all();
    }

    /// One lane's answer: a better cover is shown at once; the last lane
    /// settles the track.
    fn settle(&self, key: (i64, i64), rank: u8, lane: Lane) {
        let Ok(mut pending) = self.pending.lock() else {
            return;
        };
        let Some(entry) = pending.get_mut(&key) else {
            return;
        };
        match lane {
            Lane::Found(url) if entry.best.as_ref().is_none_or(|(best, _)| rank < *best) => {
                entry.best = Some((rank, url.clone()));
                self.reply(Reply::Better(key, url));
            }
            Lane::Failed => entry.failed = true,
            _ => {}
        }
        entry.waiting = entry.waiting.saturating_sub(1);
        if entry.waiting > 0 {
            return;
        }
        let Some(entry) = pending.remove(&key) else {
            return;
        };
        drop(pending);
        let outcome = match (entry.best, entry.failed) {
            (Some((_, url)), _) => Outcome::Found(url),
            (None, true) => Outcome::MissingForNow,
            (None, false) => Outcome::Missing,
        };
        self.reply(Reply::Done(key, outcome));
    }
}

impl Shared {
    /// iTunes does not answer for now: what waits for it goes on without it
    /// and is asked about again later, once drawn.
    fn itunes_refused(&self, key: (i64, i64)) {
        let waiting = self
            .queue
            .lock()
            .map(|mut queue| std::mem::take(&mut queue.itunes))
            .unwrap_or_default();
        for key in std::iter::once(key).chain(waiting.iter().map(|query| query.key)) {
            self.settle(key, ITUNES_RANK, Lane::Failed);
        }
    }
}

fn deezer_worker(shared: Arc<Shared>) {
    // Drawn rows first, then tracks Deezer lacked, then the list ahead.
    while let Some((query, niche)) = shared.next(|queue| {
        queue
            .now
            .pop()
            .map(|query| (query, false))
            .or_else(|| queue.niche.pop_front().map(|query| (query, true)))
            .or_else(|| queue.ahead.pop_front().map(|query| (query, false)))
    }) {
        let Some(client) = shared.http_client() else {
            return;
        };
        if niche {
            let (rank, lane) = match shared.soundcloud.find(client, &query) {
                found @ Lane::Found(_) => (SOUNDCLOUD_RANK, found),
                other => match netease(client, &query, &shared.netease) {
                    Lane::Missing if other == Lane::Failed => (NETEASE_RANK, Lane::Failed),
                    lane => (NETEASE_RANK, lane),
                },
            };
            shared.settle(query.key, rank, lane);
            continue;
        }
        let outcome = deezer(client, &query, &shared);
        match outcome {
            Outcome::Missing => {
                shared.after_deezer(query);
                continue;
            }
            Outcome::Later(_) => {
                // Asked again once drawn after the pause.
                if let Ok(mut queue) = shared.queue.lock() {
                    queue.now.clear();
                    queue.ahead.clear();
                }
            }
            _ => {}
        }
        shared.reply(Reply::Done(query.key, outcome));
    }
}

fn itunes_worker(shared: Arc<Shared>) {
    while let Some(query) = shared.next(|queue| queue.itunes.pop_front()) {
        let Some(client) = shared.http_client() else {
            return;
        };
        match itunes(client, &query) {
            Ok(lane) => {
                shared.settle(query.key, ITUNES_RANK, lane);
                thread::sleep(ITUNES_GAP);
            }
            Err(wait) => {
                shared.itunes_refused(query.key);
                thread::sleep(wait);
            }
        }
    }
}

/// The app's end of the lookups: hands over what drawn rows and the open
/// list want and takes in answers. Without it (tests, demo) nothing is
/// ever asked.
pub(crate) struct Lookup {
    shared: Option<Arc<Shared>>,
    replies: Receiver<Reply>,
    saved_at: Option<Instant>,
    /// Answers came in since the open list was last looked through.
    answered: bool,
    prefetched_at: Option<Instant>,
}

impl Drop for Lookup {
    fn drop(&mut self) {
        if let Some(shared) = &self.shared {
            if let Ok(mut queue) = shared.queue.lock() {
                queue.closed = true;
            }
            shared.ready.notify_all();
        }
    }
}

impl Lookup {
    pub(crate) fn new(repaint: RepaintTarget, active: bool) -> Self {
        let (reply_sender, replies) = mpsc::channel();
        let shared = active.then(|| {
            let loaded = reply_sender.clone();
            let wake = repaint.clone();
            let _ = thread::Builder::new()
                .name("cover-lookup-load".into())
                .spawn(move || {
                    if loaded.send(Reply::Loaded(load())).is_ok() {
                        wake.request_repaint();
                    }
                });
            let shared = Arc::new(Shared {
                client: OnceLock::new(),
                queue: Mutex::new(Queue::default()),
                ready: Condvar::new(),
                pending: Mutex::new(HashMap::new()),
                deezer: Turn::new(DEEZER_GAP),
                netease: Turn::new(NETEASE_GAP),
                soundcloud: soundcloud::SoundCloud::new(),
                replies: Mutex::new(reply_sender),
                repaint,
            });
            for index in 0..DEEZER_WORKERS {
                let shared = shared.clone();
                let _ = thread::Builder::new()
                    .name(format!("cover-lookup-{index}"))
                    .spawn(move || deezer_worker(shared));
            }
            let worker = shared.clone();
            let _ = thread::Builder::new()
                .name("cover-lookup-itunes".into())
                .spawn(move || itunes_worker(worker));
            shared
        });
        Self {
            shared,
            replies,
            saved_at: None,
            answered: false,
            prefetched_at: None,
        }
    }

    /// Time to look through the open list again (`prefetch`): answers came
    /// in, freeing room, or a second passed (a new list was opened).
    pub(crate) fn prefetch_due(&mut self) -> bool {
        let due = self.shared.is_some()
            && (self.answered
                || self
                    .prefetched_at
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(1)));
        if due {
            self.answered = false;
            self.prefetched_at = Some(Instant::now());
        }
        due
    }

    /// Once a frame (and on wakeups): the setting, answers, new lookups
    /// and a save now and then.
    pub(crate) fn poll(&mut self, enabled: bool) {
        let Some(shared) = &self.shared else {
            STATE.with_borrow_mut(|state| state.enabled = false);
            return;
        };
        // Found by Deezer, iTunes, SoundCloud, NetEase; not found.
        let mut counts = [0; 5];
        let snapshot = STATE.with_borrow_mut(|state| {
            state.enabled = enabled;
            while let Ok(reply) = self.replies.try_recv() {
                match reply {
                    Reply::Loaded(stored) => state.restore(stored),
                    Reply::Better(key, url) => {
                        state.remember(key, Some(url), now());
                    }
                    Reply::Done(_, Outcome::Later(wait)) => {
                        state.resume_at = Some(Instant::now() + wait);
                        state.wanted.clear();
                        state.ahead.clear();
                        // Waiting lookups were dropped: asked again later.
                        state.asked.clear();
                    }
                    Reply::Done(key, outcome) => {
                        self.answered = true;
                        state.asked.remove(&key);
                        let (url, at) = match outcome {
                            Outcome::Found(url) => {
                                counts[source(&url)] += 1;
                                (Some(url), now())
                            }
                            Outcome::MissingForNow => {
                                counts[4] += 1;
                                // Kept until the next start, then asked
                                // again after an hour.
                                (None, now().saturating_sub(MISSING_AGAIN - 60 * 60))
                            }
                            _ => {
                                counts[4] += 1;
                                (None, now())
                            }
                        };
                        state.remember(key, url, at);
                    }
                }
            }
            if !enabled {
                state.wanted.clear();
                state.ahead.clear();
            }
            if !state.wanted.is_empty() || !state.ahead.is_empty() {
                if let Ok(mut queue) = shared.queue.lock() {
                    queue.now.append(&mut state.wanted);
                    queue.ahead.extend(state.ahead.drain(..));
                    if queue.now.len() > MAX_QUEUE {
                        let dropped = queue.now.len() - MAX_QUEUE;
                        for old in queue.now.drain(..dropped) {
                            state.asked.remove(&old.key);
                        }
                    }
                }
                shared.ready.notify_all();
            }
            let due = self.saved_at.is_none_or(|at| at.elapsed() >= SAVE_EVERY);
            (state.unsaved && state.loaded && due).then(|| {
                state.unsaved = false;
                state.stored()
            })
        });
        if counts.iter().sum::<u32>() > 0 {
            let [deezer, itunes, soundcloud, netease, missing] = counts;
            crate::diagnostics::event(
                "cover",
                &format!(
                    "lookups deezer={deezer} itunes={itunes} soundcloud={soundcloud} netease={netease} missing={missing}"
                ),
            );
        }
        if let Some(stored) = snapshot {
            self.saved_at = Some(Instant::now());
            let _ = thread::Builder::new()
                .name("cover-lookup-save".into())
                .spawn(move || {
                    if save(&stored).is_err() {
                        crate::diagnostics::event("cover", "cover lookups not saved");
                    }
                });
        }
    }
}

/// Which source a found cover came from, for the log.
fn source(url: &str) -> usize {
    if url.contains("mzstatic.com") {
        1
    } else if url.contains("sndcdn.com") {
        2
    } else if url.contains("music.126.net") {
        3
    } else {
        0
    }
}

#[cfg(test)]
pub(crate) fn reset_for_test() {
    STATE.with_borrow_mut(|state| *state = State::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const STAND_IN: &str =
        "https://sun9-1.vkuserphoto.ru/impg/AAAA/stand-in.jpg?size=300x300&sign=one&type=audio";

    fn track(cover: Option<&str>) -> Track {
        let mut track: Track = serde_json::from_value(json!({
            "id": 7, "owner_id": -5, "artist": "Some Artist",
            "title": "Bright Morning", "duration": 200,
        }))
        .unwrap();
        track.cover_url = cover.map(str::to_owned);
        track
    }

    fn query() -> Query {
        Query::from_track(&track(None)).unwrap()
    }

    fn result(title: &str, artist: &str, duration: u32, cover: &str) -> Value {
        json!({"title": title, "title_short": title, "duration": duration,
            "artist": {"name": artist}, "album": {"cover_xl": cover}})
    }

    fn ready() {
        reset_for_test();
        STATE.with_borrow_mut(|state| {
            state.enabled = true;
            state.loaded = true;
        });
    }

    #[test]
    fn local_files_are_looked_up_by_their_tags_and_discord_gets_a_public_cover() {
        ready();
        let local = |cover: Option<&str>| {
            let mut track = track(cover);
            track.owner_id = 0;
            track.id = -77;
            track
        };
        // VK's tracks with a cover give Discord nothing new.
        let real = "https://sun9-1.vkuserphoto.ru/impg/CCCC/real.jpg?sign=x";
        assert_eq!(public(&track(Some(real))), None);
        // Without its own cover a file is looked up and shown everywhere.
        assert_eq!(replacement(&local(None)), None);
        let wanted = STATE.with_borrow(|state| state.wanted.clone());
        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].key, (0, -77));
        // With its own, only Discord asks, once.
        let own = "file:///tmp/vk-fast-test/covers/0123456789abcdef.img";
        assert_eq!(replacement(&local(Some(own))), None);
        assert_eq!(public(&local(Some(own))), None);
        assert_eq!(STATE.with_borrow(|state| state.wanted.len()), 1);
        let deezer = "https://cdn-images.dzcdn.net/images/cover/abc/1000x1000-000000-80-0-0.jpg";
        STATE.with_borrow_mut(|state| state.remember((0, -77), Some(deezer.into()), now()));
        assert_eq!(public(&local(Some(own))).as_deref(), Some(deezer));
        assert_eq!(cover(&local(Some(own))).as_deref(), Some(own));
        assert_eq!(cover(&local(None)).as_deref(), Some(deezer));
        // Kept between runs, by the key alone.
        let stored = STATE.with_borrow(State::stored);
        ready();
        STATE.with_borrow_mut(|state| state.restore(stored));
        assert_eq!(cover(&local(None)).as_deref(), Some(deezer));
        reset_for_test();
    }

    #[test]
    fn a_stand_in_is_known_by_its_picture_whatever_the_host_or_signature() {
        let other = "https://sun9-77.vkuserphoto.ru/impg/AAAA/stand-in.jpg?size=600x600&sign=two&type=audio";
        assert_eq!(image_id(STAND_IN), image_id(other));
        assert_ne!(
            image_id(STAND_IN),
            image_id("https://sun9-1.vkuserphoto.ru/impg/BBBB/real.jpg?sign=one")
        );
    }

    #[test]
    fn only_a_stand_in_or_a_missing_cover_is_looked_up_and_then_replaced() {
        ready();
        let real = "https://sun9-1.vkuserphoto.ru/impg/CCCC/real.jpg?sign=x";
        assert_eq!(replacement(&track(Some(real))), None);
        assert_eq!(replacement(&track(Some(STAND_IN))), None);
        assert!(STATE.with_borrow(|state| state.wanted.is_empty()));

        mark_placeholder(STAND_IN);
        assert_eq!(replacement(&track(Some(STAND_IN))), None);
        assert_eq!(replacement(&track(Some(STAND_IN))), None);
        let wanted = STATE.with_borrow(|state| state.wanted.clone());
        assert_eq!(wanted, vec![query()], "asked once");

        let deezer = "https://cdn-images.dzcdn.net/images/cover/abc/1000x1000-000000-80-0-0.jpg";
        STATE.with_borrow_mut(|state| {
            state.found.insert(
                (-5, 7),
                Found {
                    owner: -5,
                    id: 7,
                    url: Some(deezer.into()),
                    sources: SOURCES,
                    at: now(),
                },
            );
        });
        assert_eq!(replacement(&track(Some(STAND_IN))).as_deref(), Some(deezer));
        assert_eq!(cover(&track(None)).as_deref(), Some(deezer));
        // A real cover VK adds later wins.
        assert_eq!(cover(&track(Some(real))).as_deref(), Some(real));
        // Off: VK's own cover.
        STATE.with_borrow_mut(|state| state.enabled = false);
        assert_eq!(cover(&track(Some(STAND_IN))).as_deref(), Some(STAND_IN));
        reset_for_test();
    }

    #[test]
    fn a_row_without_a_picture_shows_its_albums_and_is_not_looked_up() {
        ready();
        let album_cover = "https://sun9-1.vkuserphoto.ru/impg/DDDD/album.jpg?size=1200x1200&sign=y";
        let row_cover = "https://sun9-1.vkuserphoto.ru/impg/EEEE/row.jpg?size=300x300&sign=z";
        let with_album = |row: Option<&str>, album: Option<&str>| {
            let mut track = track(row);
            track.album = Some(crate::model::AlbumRef {
                id: 3,
                owner_id: -5,
                title: "Album".into(),
                access_key: None,
                cover_url: album.map(str::to_owned),
            });
            track
        };
        // The player and lists show the album's picture; fullscreen too.
        let bare = with_album(None, Some(album_cover));
        assert_eq!(cover(&bare).as_deref(), Some(album_cover));
        assert_eq!(large_cover(&bare).as_deref(), Some(album_cover));
        assert!(
            STATE.with_borrow(|state| state.wanted.is_empty()),
            "no lookup"
        );
        // A row's own picture stays in lists; fullscreen takes the album's.
        let both = with_album(Some(row_cover), Some(album_cover));
        assert_eq!(cover(&both).as_deref(), Some(row_cover));
        assert_eq!(large_cover(&both).as_deref(), Some(album_cover));
        // VK's stand-in on the row gives way to the album's real picture.
        mark_placeholder(STAND_IN);
        let stand_in = with_album(Some(STAND_IN), Some(album_cover));
        assert_eq!(cover(&stand_in).as_deref(), Some(album_cover));
        assert!(
            STATE.with_borrow(|state| state.wanted.is_empty()),
            "no lookup"
        );
        // And the stand-in on the album gives way to the row's picture.
        let album_stand_in = with_album(Some(row_cover), Some(STAND_IN));
        assert_eq!(large_cover(&album_stand_in).as_deref(), Some(row_cover));
        // Stand-ins on both: looked up, the stand-in shown meanwhile.
        let neither = with_album(Some(STAND_IN), Some(STAND_IN));
        assert_eq!(cover(&neither).as_deref(), Some(STAND_IN));
        assert_eq!(STATE.with_borrow(|state| state.wanted.len()), 1);
        reset_for_test();
    }

    #[test]
    fn nothing_is_asked_before_saved_answers_are_read_or_while_offline() {
        ready();
        STATE.with_borrow_mut(|state| state.loaded = false);
        assert_eq!(replacement(&track(None)), None);
        STATE.with_borrow_mut(|state| {
            state.loaded = true;
            state.resume_at = Some(Instant::now() + OFFLINE_PAUSE);
        });
        assert_eq!(replacement(&track(None)), None);
        assert!(STATE.with_borrow(|state| state.wanted.is_empty()));
        reset_for_test();
    }

    #[test]
    fn a_match_needs_the_title_main_artist_and_a_close_length() {
        let cover = "https://cdn-images.dzcdn.net/images/cover/a/1000x1000.jpg";
        let close = "https://cdn-images.dzcdn.net/images/cover/b/1000x1000.jpg";
        let value = json!({"data": [
            result("Bright Morning", "Another Artist", 200, cover),
            result("Dark Evening", "Some Artist", 200, cover),
            result("Bright Morning", "Some Artist", 260, cover),
            result("Bright Morning", "Some Artist", 207, cover),
            result("Bright Morning (feat. Friend)", "Some Artist", 201, close),
            result("Bright Morning", "Some Artist", 199, "https://evil.example/cover.jpg"),
        ]});
        assert_eq!(pick(&value, &query()), Ok(Some(close.into())));
        let none = json!({"data": [result("Bright Morning", "Some Artist", 260, cover)]});
        assert_eq!(pick(&none, &query()), Ok(None));
        assert_eq!(
            pick(&json!({"error": {"code": 4, "message": "Quota"}}), &query()),
            Err(Duration::from_secs(10))
        );
    }

    #[test]
    fn saved_answers_drop_old_misses_and_foreign_urls() {
        reset_for_test();
        let fresh = now();
        let stored = Stored {
            format_version: 1,
            placeholders: vec![image_id(STAND_IN)],
            found: vec![
                Found {
                    owner: 1,
                    id: 1,
                    url: None,
                    sources: SOURCES,
                    at: fresh,
                },
                Found {
                    owner: 1,
                    id: 2,
                    url: None,
                    sources: SOURCES,
                    at: fresh - MISSING_AGAIN - 10,
                },
                Found {
                    owner: 1,
                    id: 3,
                    url: Some("https://evil.example/cover.jpg".into()),
                    sources: SOURCES,
                    at: fresh,
                },
                Found {
                    owner: 1,
                    id: 4,
                    url: Some("https://cdn-images.dzcdn.net/images/cover/c/1.jpg".into()),
                    sources: SOURCES,
                    at: fresh,
                },
                // Not found before the newer sources existed: asked again.
                Found {
                    owner: 1,
                    id: 5,
                    url: None,
                    sources: SOURCES - 1,
                    at: fresh,
                },
                // A cover found then is kept, whichever sources were asked.
                Found {
                    owner: 1,
                    id: 6,
                    url: Some("https://cdn-images.dzcdn.net/images/cover/d/1.jpg".into()),
                    sources: 0,
                    at: fresh,
                },
            ],
        };
        STATE.with_borrow_mut(|state| state.restore(stored));
        let (keys, placeholders) = STATE.with_borrow(|state| {
            let mut keys: Vec<_> = state.found.keys().copied().collect();
            keys.sort_unstable();
            (keys, state.placeholders.clone())
        });
        assert_eq!(keys, vec![(1, 1), (1, 4), (1, 6)]);
        assert!(placeholders.contains(&image_id(STAND_IN)));
        let saved_before: Found =
            serde_json::from_str(r#"{"owner":1,"id":7,"url":null,"at":5}"#).unwrap();
        assert_eq!(saved_before.sources, 0);
        reset_for_test();
    }

    /// Asks the real Deezer, iTunes and NetEase about a well-known song;
    /// run by hand.
    #[test]
    #[ignore]
    fn deezer_itunes_and_netease_find_a_known_song() {
        let client = client().unwrap();
        let (shared, _replies) = shared();
        let query = Query {
            key: (1, 1),
            title: "One More Time".into(),
            artist: "Daft Punk".into(),
            duration: 320,
        };
        let Outcome::Found(cover) = deezer(&client, &query, &shared) else {
            panic!("not on Deezer");
        };
        assert!(allowed_cover(&cover).is_some(), "{cover}");
        let Ok(Lane::Found(cover)) = itunes(&client, &query) else {
            panic!("not on iTunes");
        };
        assert!(allowed_cover(&cover).is_some(), "{cover}");
        let Lane::Found(cover) = netease(&client, &query, &shared.netease) else {
            panic!("not on NetEase");
        };
        assert!(allowed_cover(&cover).is_some(), "{cover}");
        let missing = Query {
            title: "Zzqx Nonexistent Title".into(),
            ..query
        };
        assert_eq!(deezer(&client, &missing, &shared), Outcome::Missing);
        assert_eq!(itunes(&client, &missing), Ok(Lane::Missing));
    }

    #[test]
    fn an_itunes_match_is_checked_the_same_way_and_asks_for_large_art() {
        let art =
            |name: &str| format!("https://is1-ssl.mzstatic.com/image/thumb/{name}/100x100bb.jpg");
        let song = |title: &str, artist: &str, millis: u32, artwork: String| {
            json!({"trackName": title, "artistName": artist,
                "trackTimeMillis": millis, "artworkUrl100": artwork})
        };
        let value = json!({"results": [
            song("Bright Morning", "Another Artist", 200_000, art("a")),
            song("Bright Morning", "Some Artist", 290_000, art("b")),
            song("Bright Morning", "Some Artist", 199_000, "https://evil.example/100x100bb.jpg".into()),
            song("Bright Morning", "Some Artist", 203_000, art("c")),
        ]});
        assert_eq!(
            pick_itunes(&value, &query()).as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/thumb/c/1000x1000bb.jpg")
        );
        assert_eq!(pick_itunes(&json!({"results": []}), &query()), None);
    }

    #[test]
    fn the_open_list_is_looked_up_ahead_a_bounded_number_at_a_time() {
        ready();
        mark_placeholder(STAND_IN);
        let real = "https://sun9-1.vkuserphoto.ru/impg/CCCC/real.jpg?sign=x";
        let list: Vec<Track> = (1..=2 * MAX_AHEAD as i64 + 30)
            .map(|id| {
                let mut track = track(Some(if id % 2 == 0 { real } else { STAND_IN }));
                track.id = id;
                track
            })
            .collect();
        STATE.with_borrow_mut(|state| {
            state.found.insert(
                (-5, 1),
                Found {
                    owner: -5,
                    id: 1,
                    url: None,
                    sources: SOURCES,
                    at: now(),
                },
            );
        });
        prefetch(&list);
        let ahead: Vec<i64> =
            STATE.with_borrow(|state| state.ahead.iter().map(|q| q.key.1).collect());
        // Answered and real covers are left out; the top of the list first.
        assert_eq!(&ahead[..3], &[3, 5, 7]);
        assert_eq!(ahead.len(), MAX_AHEAD);
        // Asked once.
        prefetch(&list);
        assert_eq!(STATE.with_borrow(|state| state.ahead.len()), MAX_AHEAD);
        reset_for_test();
    }

    #[test]
    fn lists_fetch_small_copies_of_found_covers_and_leave_vks_alone() {
        let deezer = "https://cdn-images.dzcdn.net/images/cover/abc/1000x1000-000000-80-0-0.jpg";
        assert_eq!(
            sized(deezer, 96),
            "https://cdn-images.dzcdn.net/images/cover/abc/250x250-000000-80-0-0.jpg"
        );
        assert_eq!(
            sized(deezer, 512),
            "https://cdn-images.dzcdn.net/images/cover/abc/500x500-000000-80-0-0.jpg"
        );
        assert_eq!(sized(deezer, 2048), deezer, "fullscreen takes the original");
        assert_eq!(
            sized(
                "https://is1-ssl.mzstatic.com/image/thumb/a/b.jpg/1000x1000bb.jpg",
                160
            ),
            "https://is1-ssl.mzstatic.com/image/thumb/a/b.jpg/250x250bb.jpg"
        );
        assert_eq!(
            sized("https://p1.music.126.net/x.jpg?param=1000y1000", 256),
            "https://p1.music.126.net/x.jpg?param=250y250"
        );
        assert_eq!(
            sized("https://i1.sndcdn.com/artworks-x-t500x500.jpg", 96),
            "https://i1.sndcdn.com/artworks-x-t300x300.jpg"
        );
        let vk = "https://sun9-1.vkuserphoto.ru/impg/1000x1000-x.jpg?size=1000x1000";
        assert_eq!(sized(vk, 96), vk);
        // A card painted to fill keeps its flag bit out of the size.
        assert_eq!(
            sized(deezer, 512 | crate::covers::cover_cache::KEEP_ASPECT),
            "https://cdn-images.dzcdn.net/images/cover/abc/500x500-000000-80-0-0.jpg"
        );
    }

    #[test]
    fn a_netease_match_is_checked_the_same_way_over_https() {
        let song = |name: &str, artist: &str, millis: u32, picture: &str| {
            json!({"name": name, "ar": [{"name": "Friend"}, {"name": artist}], "dt": millis,
                "al": {"picUrl": format!("http://p1.music.126.net/{picture}.jpg")}})
        };
        let value = json!({"code": 200, "result": {"songs": [
            song("Bright Morning", "Another Artist", 200_000, "a"),
            song("Bright Morning", "Some Artist", 300_000, "b"),
            song("Bright Morning", "Some Artist", 201_000, "c"),
        ]}});
        assert_eq!(
            pick_netease(&value, &query()).as_deref(),
            Some("https://p1.music.126.net/c.jpg?param=1000y1000")
        );
    }

    fn shared() -> (Shared, Receiver<Reply>) {
        let (sender, receiver) = mpsc::channel();
        let shared = Shared {
            client: OnceLock::new(),
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
            pending: Mutex::new(HashMap::new()),
            deezer: Turn::new(DEEZER_GAP),
            netease: Turn::new(NETEASE_GAP),
            soundcloud: soundcloud::SoundCloud::new(),
            replies: Mutex::new(sender),
            repaint: RepaintTarget::default(),
        };
        (shared, receiver)
    }

    fn replies(receiver: &Receiver<Reply>) -> Vec<String> {
        receiver
            .try_iter()
            .map(|reply| match reply {
                Reply::Better(_, url) => format!("better {url}"),
                Reply::Done(_, outcome) => format!("done {outcome:?}"),
                Reply::Loaded(_) => "loaded".into(),
            })
            .collect()
    }

    #[test]
    fn a_better_source_wins_whichever_answers_first() {
        let (shared, receiver) = shared();
        shared.after_deezer(query());
        let queued = shared
            .queue
            .lock()
            .map(|queue| (queue.itunes.len(), queue.niche.len()))
            .unwrap();
        assert_eq!(queued, (1, 1), "iTunes and the niche sources side by side");
        let key = query().key;
        // SoundCloud answers first and is shown; iTunes, ranked higher, wins.
        shared.settle(key, SOUNDCLOUD_RANK, Lane::Found("sc".into()));
        shared.settle(key, ITUNES_RANK, Lane::Found("it".into()));
        assert_eq!(
            replies(&receiver),
            ["better sc", "better it", "done Found(\"it\")"]
        );
        // iTunes first: a lower-ranked cover does not replace it.
        shared.after_deezer(query());
        shared.settle(key, ITUNES_RANK, Lane::Found("it".into()));
        shared.settle(key, NETEASE_RANK, Lane::Found("ne".into()));
        assert_eq!(replies(&receiver), ["better it", "done Found(\"it\")"]);
        // Nothing found, but a source could not answer: asked again soon.
        shared.after_deezer(query());
        shared.settle(key, ITUNES_RANK, Lane::Missing);
        shared.settle(key, NETEASE_RANK, Lane::Failed);
        assert_eq!(replies(&receiver), ["done MissingForNow"]);
        shared.after_deezer(query());
        shared.settle(key, ITUNES_RANK, Lane::Missing);
        shared.settle(key, NETEASE_RANK, Lane::Missing);
        assert_eq!(replies(&receiver), ["done Missing"]);
    }

    #[test]
    fn a_source_that_refuses_holds_no_track_back() {
        let (shared, receiver) = shared();
        shared.after_deezer(query());
        let mut other = query();
        other.key = (other.key.0, other.key.1 + 1);
        shared.after_deezer(other.clone());
        let first = shared.queue.lock().unwrap().itunes.pop_front().unwrap();
        shared.itunes_refused(first.key);
        assert!(shared.queue.lock().unwrap().itunes.is_empty());
        shared.settle(query().key, SOUNDCLOUD_RANK, Lane::Missing);
        shared.settle(other.key, SOUNDCLOUD_RANK, Lane::Found("sc".into()));
        assert_eq!(
            replies(&receiver),
            ["done MissingForNow", "better sc", "done Found(\"sc\")"]
        );
    }

    #[test]
    fn without_a_worker_nothing_is_enabled() {
        ready();
        let mut lookup = Lookup::new(RepaintTarget::default(), false);
        lookup.poll(true);
        assert!(!STATE.with_borrow(|state| state.enabled));
        reset_for_test();
    }
}
