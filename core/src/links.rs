//! Links to VK Music tracks, releases, playlists and artists.
use reqwest::Url;

use crate::model::{AlbumRef, ArtistRef};

/// VK Fast's own link scheme: `vkfast://vk.ru/music/album/...` or
/// `vkfast://open?url=<link>`.
pub const SCHEME: &str = "vkfast";
pub const MAX_URL: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A track page; the application plays the track.
    Track(TrackLink),
    Album(AlbumRef),
    Playlist(AlbumRef),
    Artist(ArtistRef),
}

/// A shared track: `<owner>_<id>` and the hash VK appends to it. VK gives
/// a track of a closed profile only with that hash, as its site does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackLink {
    pub key: (i64, i64),
    pub access_key: Option<String>,
}

/// Recognise a VK Music link. Anything else, including other VK pages, is
/// `None` and belongs to the browser.
pub fn parse(text: &str) -> Option<Target> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_URL {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let url = match url.scheme() {
        "https" | "http" => url,
        SCHEME if url.host_str() == Some("open") => {
            let inner = url
                .query_pairs()
                .find(|(key, _)| key == "url")?
                .1
                .into_owned();
            let inner = Url::parse(&inner).ok()?;
            if !matches!(inner.scheme(), "https" | "http") {
                return None;
            }
            inner
        }
        SCHEME => Url::parse(&format!("https://{}", text.get(SCHEME.len() + 3..)?)).ok()?,
        _ => return None,
    };
    let host = url.host_str()?.to_ascii_lowercase();
    if !matches!(
        host.as_str(),
        "vk.ru" | "vk.com" | "www.vk.ru" | "www.vk.com" | "m.vk.ru" | "m.vk.com"
    ) {
        return None;
    }
    // A release or track opened over another page: `?z=audio_playlist…`.
    for (key, value) in url.query_pairs() {
        if key == "z" || key == "act" {
            if let Some(target) = value
                .strip_prefix("audio_playlist")
                .and_then(|id| release(id, false))
            {
                return Some(target);
            }
            if let Some(track) = value.strip_prefix("audio").and_then(track_key) {
                return Some(Target::Track(track));
            }
        }
    }
    let segments: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        ["music", "album", id] => release(id, true),
        ["music", "playlist", id] => release(id, false),
        ["artist", id, ..] if crate::model::valid_artist_id(id) => {
            Some(Target::Artist(ArtistRef {
                id: (*id).to_owned(),
                name: (*id).to_owned(),
            }))
        }
        [single] => {
            if let Some(id) = single.strip_prefix("audio_playlist") {
                release(id, false)
            } else {
                single
                    .strip_prefix("audio")
                    .and_then(track_key)
                    .map(Target::Track)
            }
        }
        _ => None,
    }
}

fn number(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || digits.len() > 19 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn access_key(text: &str) -> Option<String> {
    (!text.is_empty() && text.len() <= 64 && text.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| text.to_owned())
}

/// `<owner>_<id>` with an optional `_<hash>` VK appends to shared tracks.
fn track_key(text: &str) -> Option<TrackLink> {
    let mut parts = text.split('_');
    let owner = number(parts.next()?).filter(|owner| *owner != 0)?;
    let id = number(parts.next()?).filter(|id| *id > 0)?;
    let access_key = match (parts.next(), parts.next()) {
        (None, _) => None,
        (Some(hash), None) => Some(access_key(hash)?),
        _ => return None,
    };
    Some(TrackLink {
        key: (owner, id),
        access_key,
    })
}

/// `<owner>_<id>` with an optional access key after `_` or `/`.
fn release(text: &str, album: bool) -> Option<Target> {
    let text = text.replace('/', "_");
    let mut parts = text.split('_');
    let owner = number(parts.next()?).filter(|owner| *owner != 0)?;
    let id = number(parts.next()?).filter(|id| *id > 0)?;
    let key = match (parts.next(), parts.next()) {
        (None, _) => None,
        (Some(key), None) => Some(access_key(key)?),
        _ => return None,
    };
    let reference = AlbumRef {
        id,
        owner_id: owner,
        title: String::new(),
        access_key: key,
        cover_url: None,
    };
    Some(if album {
        Target::Album(reference)
    } else {
        Target::Playlist(reference)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(owner: i64, id: i64, key: Option<&str>) -> Target {
        Target::Track(TrackLink {
            key: (owner, id),
            access_key: key.map(str::to_owned),
        })
    }

    fn album(owner: i64, id: i64, key: Option<&str>) -> AlbumRef {
        AlbumRef {
            id,
            owner_id: owner,
            title: String::new(),
            access_key: key.map(str::to_owned),
            cover_url: None,
        }
    }

    #[test]
    fn vk_music_links_are_recognised_and_everything_else_goes_to_the_browser() {
        for (link, expected) in [
            ("https://vk.ru/audio-2001_123", track(-2001, 123, None)),
            ("https://vk.com/audio42_7_0a1b", track(42, 7, Some("0a1b"))),
            (
                "https://vk.ru/music/album/-2000123_456_abc123",
                Target::Album(album(-2000123, 456, Some("abc123"))),
            ),
            (
                "https://m.vk.com/music/playlist/12_34",
                Target::Playlist(album(12, 34, None)),
            ),
            (
                "https://vk.ru/audios42?z=audio_playlist-2000_77%2Fdeadbeef",
                Target::Playlist(album(-2000, 77, Some("deadbeef"))),
            ),
            (
                "https://vk.ru/audio_playlist5_6_ff",
                Target::Playlist(album(5, 6, Some("ff"))),
            ),
            (
                "https://www.vk.ru/artist/synthetic_artist",
                Target::Artist(ArtistRef {
                    id: "synthetic_artist".into(),
                    name: "synthetic_artist".into(),
                }),
            ),
            (
                "vkfast://vk.ru/music/album/-1_2",
                Target::Album(album(-1, 2, None)),
            ),
            (
                "vkfast://open?url=https%3A%2F%2Fvk.ru%2Faudio1_2",
                track(1, 2, None),
            ),
        ] {
            assert_eq!(parse(link), Some(expected), "{link}");
        }
        for link in [
            "https://vk.ru/",
            "https://vk.ru/id1",
            "https://vk.ru/audios42",
            "https://vk.ru/audio0_5",
            "https://vk.ru/audio1_0",
            "https://vk.ru/audio1_2_bad/key",
            "https://vk.ru/music/album/1_2_a_b",
            "https://vk.ru/artist/..",
            "https://vk.ru.evil.test/audio1_2",
            "https://evil.test/?u=https://vk.ru/audio1_2",
            "ftp://vk.ru/audio1_2",
            "vkfast://open?url=javascript:alert(1)",
            "https://example.com",
        ] {
            assert_eq!(parse(link), None, "{link}");
        }
        assert_eq!(
            parse(&format!("https://vk.ru/audio1_2?{}", "a".repeat(MAX_URL))),
            None
        );
    }
}
