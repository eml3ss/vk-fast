//! Which file a track plays from: one the cache keeps whole, or VK's link.
use std::sync::atomic::AtomicBool;

use crate::{
    audio::{
        audio_cache::{AudioCache, CacheKey},
        playback::Link,
        quality::{Format, Quality},
    },
    vk::api::{ApiClient, ApiError, AudioLink},
};

/// Which file of a track to take, and what stands in for it.
#[derive(Clone, Copy)]
pub struct Wanted {
    /// The formats in the order they suit.
    pub formats: [Format; 4],
    /// Those that need no question to VK once they are stored whole.
    pub enough: &'static [Format],
}

impl Wanted {
    pub fn to_play(quality: Quality) -> Self {
        Self {
            formats: quality.formats(),
            enough: quality.stored(),
        }
    }

    /// A file to keep is the wanted one, not merely one as good.
    pub fn to_save(quality: Quality) -> Self {
        Self {
            formats: quality.formats(),
            enough: match quality {
                Quality::Lossless => &[Format::Flac],
                Quality::High | Quality::Medium | Quality::Low => &[Format::Mp3],
            },
        }
    }
}

/// Where the track `key` plays from. A stored file that will do plays from
/// disk; otherwise `ask` gives VK's link, unless that very file is stored.
/// When VK cannot be asked now (`reachable` tells why) or does not answer,
/// any stored file of the track plays, whatever its quality.
pub fn find<E>(
    cache: Option<&AudioCache>,
    key: CacheKey,
    wanted: Wanted,
    reachable: Result<(), E>,
    ask: impl FnOnce() -> Result<AudioLink, E>,
) -> Result<(CacheKey, Link), E> {
    let stored = |formats: &[Format]| {
        let whole = |key: &CacheKey| cache?.media_complete(key).ok().flatten();
        formats
            .iter()
            .map(|format| key.in_format(*format))
            .find(|key| whole(key).is_some())
    };
    if let Some(key) = stored(wanted.enough) {
        crate::diagnostics::event("playback", "resolve: complete_media_cache");
        return Ok((key, Link::default()));
    }
    let other = stored(&wanted.formats);
    let link = match (reachable, other) {
        (Err(away), Some(_)) => Err(away),
        _ => {
            crate::diagnostics::event("playback", "resolve: vk_session");
            ask()
        }
    };
    match (link, other) {
        (Ok(link), _) => {
            let key = key.in_format(link.format);
            if stored(&[link.format]).is_some() {
                crate::diagnostics::event("playback", "resolve: complete_media_cache");
                return Ok((key, Link::default()));
            }
            Ok((
                key,
                Link {
                    url: Some(link.url),
                    twin: link.twin,
                },
            ))
        }
        (Err(_), Some(key)) => {
            crate::diagnostics::event("playback", "resolve: cache_in_another_quality");
            Ok((key, Link::default()))
        }
        (Err(error), None) => Err(error),
    }
}

/// The decoded audio of `key`, when the cache keeps all of it: how tracks VK
/// gives as playlists are stored.
pub fn decoded_whole(cache: &AudioCache, key: &CacheKey) -> bool {
    cache
        .complete_frames(key)
        .ok()
        .flatten()
        .is_some_and(|frames| {
            crate::audio::audio_cache::completed_duration_plausible(frames, key.duration)
                && cache.contains_range(key, 0, frames).unwrap_or(false)
        })
}

/// VK's link to the track `key` of the account `owner`; `again` after the
/// last one did not work.
pub fn ask_vk(
    client: &ApiClient,
    owner: i64,
    key: (i64, i64),
    again: bool,
    canceled: &AtomicBool,
) -> Result<AudioLink, ApiError> {
    let first = if again {
        client.resolve_retry(key, canceled)
    } else {
        client.resolve_cached(key, canceled)
    };
    match first {
        // VK may want the sign-in renewed first: the viewer page renews it as
        // a browser would, and a session confirmed alive gets one more try.
        Err(ApiError::Expired) => match client.confirm_expired(owner, ApiError::Expired) {
            ApiError::Temporary => {
                crate::diagnostics::event("playback", "resolve: session_confirmed; retry");
                client.resolve_cached(key, canceled)
            }
            error => Err(error),
        },
        result => result,
    }
}
