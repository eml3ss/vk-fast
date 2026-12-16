//! SoundCloud, where much of what VK has without a cover was first
//! uploaded. It has no open API: its website's own `client_id` is read
//! from the site's scripts with plain HTTP requests (no browser), kept in
//! memory and read again when SoundCloud rejects it (401/403); without one
//! SoundCloud is left alone for a few hours.
//!
//! Anyone can upload a song under its exact title and artist, often with
//! a picture of their own. So a cover counts only when it is confirmed: the
//! upload comes from the artist's own account (found once per artist among
//! SoundCloud's users), or at least two matching uploads carry the same
//! picture. Uploads that are slowed, sped up, remixed and the like (unless
//! the VK title says so too) or of another length never count.
use std::{collections::HashMap, sync::Mutex, time::Duration};

use reqwest::blocking::Client;
use serde_json::Value;

use super::{Lane, Query, Turn, allowed_cover, get_json, length_off, read_limited};
use crate::lyrics::{same_artist, same_title};

const SITE: &str = "https://soundcloud.com/";
const API: &str = "https://api-v2.soundcloud.com/";
/// The site's scripts are large; the key sits in one of them.
const MAX_SCRIPT: u64 = 8 * 1024 * 1024;
const MAX_PAGE: u64 = 2 * 1024 * 1024;
const MAX_THUMBNAIL: u64 = 64 * 1024;
/// No key could be read: SoundCloud is not asked for this long.
const NO_KEY_PAUSE: Duration = Duration::from_secs(6 * 60 * 60);
/// Matching uploads whose pictures are compared at most.
const COMPARED: usize = 5;
/// Bits two pictures' 8×8 brightness fingerprints may differ by.
const SAME_PICTURE: u32 = 10;

/// Words naming another version of a song.
const VERSIONS: [&str; 18] = [
    "slowed",
    "sped up",
    "speed up",
    "nightcore",
    "remix",
    "cover",
    "edit",
    "bass boosted",
    "8d",
    "loop",
    "extended",
    "snippet",
    "type beat",
    "reverb",
    "mashup",
    "instrumental",
    "acapella",
    "karaoke",
];

/// Accounts that collect others' songs, whatever their name says.
const COLLECTORS: [&str; 8] = [
    "archive",
    "unofficial",
    "reupload",
    "re upload",
    "rare",
    "fan",
    "leaks",
    "topic",
];

pub(super) struct SoundCloud {
    pub(super) turn: Turn,
    client_id: Mutex<Option<String>>,
    /// The artist's own account by normalised name; `None`: none stands out.
    artists: Mutex<HashMap<String, Option<u64>>>,
}

impl SoundCloud {
    pub(super) fn new() -> Self {
        Self {
            turn: Turn::new(Duration::from_millis(250)),
            client_id: Mutex::new(None),
            artists: Mutex::new(HashMap::new()),
        }
    }

    /// Every outcome goes to the log, with its reason and without names.
    pub(super) fn find(&self, client: &Client, query: &Query) -> Lane {
        let log = |what: &str| crate::diagnostics::event("cover", &format!("soundcloud {what}"));
        if self.turn.paused() {
            log("skipped (paused)");
            return Lane::Failed;
        }
        let term = format!("{} {}", query.artist, query.title);
        let Some(tracks) = self.api(client, "search/tracks", &[("q", &term), ("limit", "20")])
        else {
            log("failed (no answer)");
            return Lane::Failed;
        };
        let artist = self.artist_account(client, &query.artist);
        match select(&tracks, artist, query, |url| self.fingerprint(client, url)) {
            Ok((cover, how)) => {
                log(&format!("found ({how})"));
                Lane::Found(cover)
            }
            Err(why) => {
                log(&format!("not found ({why})"));
                Lane::Missing
            }
        }
    }

    /// The artist's own account, asked once per artist.
    fn artist_account(&self, client: &Client, artist: &str) -> Option<u64> {
        let name = normalised(artist);
        if let Some(known) = self.artists.lock().ok()?.get(&name) {
            return *known;
        }
        let users = self.api(client, "search/users", &[("q", artist), ("limit", "10")])?;
        let account = pick_artist(&users, artist);
        if let Ok(mut artists) = self.artists.lock()
            && artists.len() < 2000
        {
            artists.insert(name, account);
        }
        account
    }

    /// One API request with the site's key, read again once if rejected.
    fn api(&self, client: &Client, path: &str, params: &[(&str, &str)]) -> Option<Value> {
        for fresh in [false, true] {
            let key = self.key(client, fresh)?;
            let mut all = params.to_vec();
            all.push(("client_id", &key));
            self.turn.wait();
            match get_json(client, &format!("{API}{path}"), &all, "soundcloud search") {
                Ok(value) => return value,
                Err(Some(401 | 403)) if !fresh => {}
                Err(_) => return None,
            }
        }
        None
    }

    fn key(&self, client: &Client, fresh: bool) -> Option<String> {
        if !fresh && let Some(key) = self.client_id.lock().ok()?.clone() {
            return Some(key);
        }
        let key = read_client_id(client);
        match &key {
            Some(_) => crate::diagnostics::event("cover", "soundcloud key read"),
            None => {
                crate::diagnostics::event("cover", "soundcloud key not found");
                self.turn.pause(NO_KEY_PAUSE);
            }
        }
        if let Ok(mut stored) = self.client_id.lock() {
            stored.clone_from(&key);
        }
        key
    }

    fn fingerprint(&self, client: &Client, artwork: &str) -> Option<u64> {
        let small = artwork.replace("-large.", "-t67x67.");
        allowed_cover(&small)?;
        let response = client.get(&small).send().ok()?;
        if !response.status().is_success() {
            return None;
        }
        let bytes = read_limited(response, MAX_THUMBNAIL)?;
        let picture = image::load_from_memory(&bytes).ok()?;
        Some(fingerprint(&picture))
    }
}

/// The key from the site's own scripts, newest first.
fn read_client_id(client: &Client) -> Option<String> {
    let page = fetch_text(client, SITE, MAX_PAGE, "soundcloud page")?;
    script_urls(&page)
        .iter()
        .rev()
        .find_map(|url| client_id_in(&fetch_text(client, url, MAX_SCRIPT, "soundcloud script")?))
}

fn fetch_text(client: &Client, url: &str, limit: u64, what: &str) -> Option<String> {
    use crate::diagnostics::SendLogged;
    let response = client.get(url).send_logged("cover", what).ok()?;
    if !response.status().is_success() {
        return None;
    }
    String::from_utf8(read_limited(response, limit)?).ok()
}

/// The site's script files.
fn script_urls(page: &str) -> Vec<String> {
    const PREFIX: &str = "https://a-v2.sndcdn.com/assets/";
    let mut urls = Vec::new();
    let mut rest = page;
    while let Some(start) = rest.find(PREFIX) {
        let tail = &rest[start..];
        let end = tail.find(['"', '\'', ' ', '>']).unwrap_or(tail.len());
        let url = &tail[..end];
        if url.ends_with(".js") && !urls.iter().any(|known| known == url) && urls.len() < 32 {
            urls.push(url.to_owned());
        }
        rest = &tail[end..];
    }
    urls
}

/// `client_id:"…"` or `client_id=…` in a script.
fn client_id_in(script: &str) -> Option<String> {
    for marker in ["client_id:\"", "client_id=\"", "client_id="] {
        let mut rest = script;
        while let Some(start) = rest.find(marker) {
            let tail = &rest[start + marker.len()..];
            let id: String = tail
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            if (20..=40).contains(&id.len()) {
                return Some(id);
            }
            rest = tail;
        }
    }
    None
}

fn normalised(text: &str) -> String {
    let mut result = String::new();
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            result.push(ch);
        } else if !result.ends_with(' ') {
            result.push(' ');
        }
    }
    result.trim().to_owned()
}

fn has_phrase(text: &str, phrase: &str) -> bool {
    format!(" {text} ").contains(&format!(" {phrase} "))
}

/// Another version of the song than the VK title names.
fn other_version(title: &str, wanted: &str) -> bool {
    let (title, wanted) = (normalised(title), normalised(wanted));
    VERSIONS
        .iter()
        .any(|word| has_phrase(&title, word) && !has_phrase(&wanted, word))
}

/// The artist's own account among SoundCloud's users: a verified one, or
/// one whose address is the artist's name, or the one followed far more
/// than any other of that name. Archives and fan accounts never count.
fn pick_artist(users: &Value, artist: &str) -> Option<u64> {
    let wanted = normalised(artist);
    let slug: String = wanted.chars().filter(char::is_ascii_alphanumeric).collect();
    let mut named: Vec<(&Value, u64)> = users
        .get("collection")?
        .as_array()?
        .iter()
        .filter(|user| {
            let name = user.get("username").and_then(Value::as_str).unwrap_or("");
            let collector = COLLECTORS
                .iter()
                .any(|word| has_phrase(&normalised(name), word));
            !collector && same_artist(name, artist)
        })
        .map(|user| {
            let followers = user.get("followers_count").and_then(Value::as_u64);
            (user, followers.unwrap_or(0))
        })
        .collect();
    named.sort_by_key(|(_, followers)| std::cmp::Reverse(*followers));
    let id = |user: &Value| user.get("id").and_then(Value::as_u64);
    if let Some((user, _)) = named
        .iter()
        .find(|(user, _)| user.get("verified").and_then(Value::as_bool) == Some(true))
    {
        return id(user);
    }
    if !slug.is_empty()
        && let Some((user, _)) = named.iter().find(|(user, _)| {
            user.get("permalink")
                .and_then(Value::as_str)
                .is_some_and(|permalink| {
                    permalink
                        .chars()
                        .filter(char::is_ascii_alphanumeric)
                        .collect::<String>()
                        .eq_ignore_ascii_case(&slug)
                })
        })
    {
        return id(user);
    }
    match named.as_slice() {
        [(user, _)] => id(user),
        [(user, first), (_, second), ..] if *first >= second.saturating_mul(2).max(1) => id(user),
        _ => None,
    }
}

/// An upload of this song: "Artist - Title", or the title alone from an
/// account or label naming the artist.
fn names_song(track: &Value, query: &Query, artist_account: Option<u64>) -> bool {
    let title = track.get("title").and_then(Value::as_str).unwrap_or("");
    if other_version(title, &query.title) {
        return false;
    }
    for dash in [" - ", " – ", " — "] {
        if let Some((left, right)) = title.split_once(dash)
            && same_artist(left, &query.artist)
            && same_title(right, &query.title)
        {
            return true;
        }
    }
    if !same_title(title, &query.title) {
        return false;
    }
    let uploader = track.pointer("/user/username").and_then(Value::as_str);
    let label = track
        .pointer("/publisher_metadata/artist")
        .and_then(Value::as_str);
    artist_account.is_some() && track.pointer("/user/id").and_then(Value::as_u64) == artist_account
        || uploader.is_some_and(|name| same_artist(name, &query.artist))
        || label.is_some_and(|name| same_artist(name, &query.artist))
}

/// A confirmed cover among the search results (see the module notes) and
/// how it was confirmed, or why there is none.
fn select(
    tracks: &Value,
    artist_account: Option<u64>,
    query: &Query,
    fingerprint: impl Fn(&str) -> Option<u64>,
) -> Result<(String, &'static str), &'static str> {
    let results = tracks
        .get("collection")
        .and_then(Value::as_array)
        .ok_or("unreadable answer")?;
    let mut matching: Vec<(&Value, String, u64)> = results
        .iter()
        .filter(|track| names_song(track, query, artist_account))
        .filter(|track| {
            let millis = track.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
            length_off(millis / 1000.0, query).is_some()
        })
        .filter_map(|track| {
            let artwork = track.get("artwork_url")?.as_str()?.to_owned();
            let plays = track.get("playback_count").and_then(Value::as_u64);
            Some((track, artwork, plays.unwrap_or(0)))
        })
        .collect();
    if matching.is_empty() {
        return Err(if results.is_empty() {
            "no results"
        } else {
            "no matching upload"
        });
    }
    matching.sort_by_key(|(_, _, plays)| std::cmp::Reverse(*plays));
    let large = |artwork: &str| allowed_cover(&artwork.replace("-large.", "-t500x500."));
    if let Some((_, artwork, _)) = matching.iter().find(|(track, _, _)| {
        artist_account.is_some()
            && track.pointer("/user/id").and_then(Value::as_u64) == artist_account
    }) {
        return large(artwork)
            .map(|cover| (cover, "artist account"))
            .ok_or("unusable picture address");
    }
    let prints: Vec<(&str, Option<u64>)> = matching
        .iter()
        .take(COMPARED)
        .map(|(_, artwork, _)| (artwork.as_str(), fingerprint(artwork)))
        .collect();
    let shared = prints
        .iter()
        .enumerate()
        .find_map(|(index, (artwork, print))| {
            let print = (*print)?;
            let confirmed = prints.iter().enumerate().any(|(other, (_, second))| {
                other != index
                    && second.is_some_and(|second| (print ^ second).count_ones() <= SAME_PICTURE)
            });
            confirmed.then(|| large(artwork)).flatten()
        });
    match shared {
        Some(cover) => Ok((cover, "shared picture")),
        None if matching.len() == 1 => Err("one upload, not confirmed"),
        None => Err("uploads disagree, not confirmed"),
    }
}

/// Which of a picture's 8×8 cells are brighter than its average.
fn fingerprint(picture: &image::DynamicImage) -> u64 {
    let small = image::imageops::resize(
        &picture.to_luma8(),
        8,
        8,
        image::imageops::FilterType::Triangle,
    );
    let values: Vec<u32> = small.pixels().map(|pixel| u32::from(pixel.0[0])).collect();
    let mean = values.iter().sum::<u32>() / 64;
    values
        .iter()
        .enumerate()
        .filter(|(_, value)| **value > mean)
        .fold(0, |bits, (index, _)| bits | (1 << index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn query() -> Query {
        Query {
            key: (1, 1),
            title: "Bright Morning".into(),
            artist: "Some Artist".into(),
            duration: 200,
        }
    }

    fn upload(id: u64, user: &str, title: &str, seconds: u64, art: &str, plays: u64) -> Value {
        json!({"title": title, "duration": seconds * 1000, "playback_count": plays,
            "user": {"id": id, "username": user},
            "artwork_url": format!("https://i1.sndcdn.com/artworks-{art}-large.jpg")})
    }

    fn large(art: &str) -> String {
        format!("https://i1.sndcdn.com/artworks-{art}-t500x500.jpg")
    }

    #[test]
    fn the_key_is_read_from_the_sites_scripts() {
        let page = r#"<script crossorigin src="https://a-v2.sndcdn.com/assets/0-abc.js"></script>
            <script src="https://a-v2.sndcdn.com/assets/55-def.js"></script>
            <img src="https://a-v2.sndcdn.com/assets/logo.png">"#;
        assert_eq!(
            script_urls(page),
            [
                "https://a-v2.sndcdn.com/assets/0-abc.js",
                "https://a-v2.sndcdn.com/assets/55-def.js"
            ]
        );
        let script =
            r#"x={client_id:"short"},y={client_id:"AbCdEfGhIjKlMnOpQrStUvWxYz123456",env:1}"#;
        assert_eq!(
            client_id_in(script).as_deref(),
            Some("AbCdEfGhIjKlMnOpQrStUvWxYz123456")
        );
        assert_eq!(client_id_in("no key here"), None);
    }

    #[test]
    fn the_artists_own_account_stands_out_from_archives_and_namesakes() {
        let user = |id: u64, name: &str, followers: u64, permalink: &str| {
            json!({"id": id, "username": name, "followers_count": followers,
                "permalink": permalink, "verified": false})
        };
        let users = json!({"collection": [
            user(1, "Some Artist Rare Music Archive", 9000, "sa-archive"),
            user(2, "Some Artist / Other Name", 90000, "artist-main"),
            user(3, "Some Artist (Unofficial 1)", 1800, "sa-unofficial-1"),
            user(4, "Some Artist Fan", 500, "sa-fan"),
        ]});
        assert_eq!(pick_artist(&users, "Some Artist"), Some(2));
        // Two accounts followed alike: neither is known to be the artist.
        let even = json!({"collection": [
            user(5, "Some Artist", 1000, "one"),
            user(6, "Some Artist Music", 900, "two"),
        ]});
        assert_eq!(pick_artist(&even, "Some Artist"), None);
        // The address naming the artist settles it.
        let addressed = json!({"collection": [
            user(5, "Some Artist", 1000, "one"),
            user(6, "Some Artist Music", 900, "some-artist"),
        ]});
        assert_eq!(pick_artist(&addressed, "Some Artist"), Some(6));
    }

    #[test]
    fn an_upload_from_the_artists_account_is_taken_over_popular_reuploads() {
        let tracks = json!({"collection": [
            upload(9, "Reuploader", "Some Artist - Bright Morning", 200, "fake", 900_000),
            upload(2, "Some Artist / Other Name", "Bright Morning", 201, "real", 50_000),
        ]});
        assert_eq!(
            select(&tracks, Some(2), &query(), |_| None),
            Ok((large("real"), "artist account"))
        );
    }

    #[test]
    fn without_the_artists_account_two_uploads_must_share_the_picture() {
        let tracks = json!({"collection": [
            upload(7, "Some Artist (Unofficial 1)", "Some Artist - Bright Morning", 200, "collage", 90_000),
            upload(8, "Listener", "Some Artist - Bright Morning", 202, "real-a", 50_000),
            upload(9, "Another", "Some Artist - Bright Morning", 199, "real-b", 10_000),
            upload(10, "Slow Fan", "Some Artist - Bright Morning (slowed)", 200, "real-c", 99_000),
            upload(11, "Odd", "somethings off. bright morning by some artist", 200, "anime", 80_000),
        ]});
        let prints = |url: &str| {
            Some(if url.contains("real") {
                0xF0F0_F0F0_F0F0_F0F0
            } else {
                0x0F0F_0F0F_0F0F_0F0F
            })
        };
        assert_eq!(
            select(&tracks, None, &query(), prints),
            Ok((large("real-a"), "shared picture"))
        );
        // One upload alone, not confirmed by any other: no cover.
        let alone = json!({"collection": [
            upload(7, "Listener", "Some Artist - Bright Morning", 200, "only", 90_000),
        ]});
        assert_eq!(
            select(&alone, None, &query(), prints),
            Err("one upload, not confirmed")
        );
    }

    #[test]
    fn other_versions_and_lengths_never_count() {
        assert!(other_version(
            "Bright Morning (Slowed + Reverb)",
            "Bright Morning"
        ));
        assert!(other_version(
            "Bright Morning [Nightcore]",
            "Bright Morning"
        ));
        assert!(!other_version(
            "Bright Morning (slowed)",
            "Bright Morning (Slowed)"
        ));
        assert!(!other_version("Bright Morning", "Bright Morning"));
        let q = query();
        let long = upload(2, "Some Artist", "Bright Morning", 260, "x", 1);
        let tracks = json!({ "collection": [long] });
        assert_eq!(
            select(&tracks, Some(2), &q, |_| None),
            Err("no matching upload")
        );
    }

    #[test]
    fn the_same_picture_gives_close_fingerprints_and_another_does_not() {
        let picture = image::RgbImage::from_fn(67, 67, |x, y| {
            image::Rgb(if x * 2 > y * 3 {
                [240, 60, 120]
            } else {
                [30, 220, 200]
            })
        });
        let other = image::RgbImage::from_fn(67, 67, |x, _| {
            image::Rgb(if x < 33 {
                [250, 240, 200]
            } else {
                [20, 20, 30]
            })
        });
        let smaller =
            image::imageops::resize(&picture, 40, 40, image::imageops::FilterType::Triangle);
        let print = |image: image::RgbImage| fingerprint(&image::DynamicImage::ImageRgb8(image));
        let (a, b, c) = (print(picture), print(smaller), print(other));
        assert!((a ^ b).count_ones() <= SAME_PICTURE);
        assert!((a ^ c).count_ones() > SAME_PICTURE);
    }
}
