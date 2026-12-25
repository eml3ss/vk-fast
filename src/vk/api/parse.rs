//! Shared parsers of VK's track rows and home lists.

use super::*;

pub(super) fn home_text(value: &str, limit: usize) -> String {
    let mut plain = String::new();
    let mut inside = false;
    for character in value.chars().take(16_384) {
        match character {
            '<' => {
                inside = true;
                plain.push(' ');
            }
            '>' => inside = false,
            _ if !inside => plain.push(character),
            _ => (),
        }
    }
    html_escape::decode_html_entities(&plain)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

pub(super) fn home_access(value: Option<&Value>) -> Option<Zeroizing<String>> {
    value
        .and_then(Value::as_str)
        .filter(|key| {
            !key.is_empty()
                && key.len() <= 1024
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        })
        .map(|key| Zeroizing::new(key.to_owned()))
}

pub(super) fn home_tracks(list: &[Value]) -> Result<HomeTracks, ApiError> {
    if list.len() > MAX_QUEUED_TRACKS {
        return Err(ApiError::TooLarge);
    }
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    let mut streams = HashMap::new();
    for raw in list {
        // One odd row must not take the whole list away.
        let Ok(track) = parse_track(raw) else {
            continue;
        };
        streams.insert(track.key(), stream_info(raw, track.key()));
        if seen.insert(track.key()) {
            tracks.push(track);
        }
    }
    if tracks.is_empty() && !list.is_empty() {
        return Err(ApiError::Format);
    }
    Ok((tracks, streams))
}

pub(super) fn parse_audio_get_page(
    value: &Value,
    offset: usize,
) -> Result<(AudioPage, home_catalog::StreamMap), ApiError> {
    let total = value
        .get("count")
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
        .ok_or(ApiError::Format)?;
    let rows = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    let raw_count = rows.len();
    let (mut tracks, streams) = home_tracks(rows)?;
    for track in &mut tracks {
        track.url = None;
    }
    let exhausted = raw_count == 0 || offset.saturating_add(raw_count) >= total;
    Ok((
        AudioPage {
            count: Some(total),
            items: tracks,
            exhausted: Some(exhausted),
        },
        streams,
    ))
}

pub(super) fn parse_audio_get_by_id_row(
    value: &Value,
    key: (i64, i64),
) -> Result<&Value, ApiError> {
    let items = value
        .as_array()
        .or_else(|| value.get("items").and_then(Value::as_array))
        .ok_or(ApiError::Format)?;
    items
        .iter()
        .find(|item| {
            item.get("owner_id").and_then(number) == Some(key.0)
                && item.get("id").and_then(number) == Some(key.1)
        })
        .ok_or(ApiError::NoStream)
}

pub(super) fn number(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

/// The addresses in a row's cover field, which VK joins with commas. An
/// address has commas of its own (`crop=8,0,1483,1483`), so the field is cut
/// only where the next address begins: cut at every comma, the row kept
/// `…&crop=8` without its signature, and VK answered 403.
pub(super) fn cover_urls(urls: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(urls);
    std::iter::from_fn(move || {
        let text = rest?;
        let cut = text
            .match_indices(',')
            .map(|(at, _)| at)
            .find(|&at| text[at + 1..].trim_start().starts_with("https://"));
        match cut {
            Some(at) => {
                rest = Some(text[at + 1..].trim_start());
                Some(&text[..at])
            }
            None => {
                rest = None;
                Some(text)
            }
        }
    })
}

pub(super) fn parse_track(value: &Value) -> Result<Track, ApiError> {
    let (id, owner, title, artist, duration, url) = if let Some(a) = value.as_array() {
        (a.first(), a.get(1), a.get(3), a.get(4), a.get(5), a.get(2))
    } else if value.is_object() {
        (
            value.get("id"),
            value.get("owner_id"),
            value.get("title"),
            value.get("artist").or_else(|| value.get("performer")),
            value.get("duration"),
            value.get("url"),
        )
    } else {
        return Err(ApiError::Format);
    };
    let id = id
        .and_then(number)
        .filter(|id| *id > 0)
        .ok_or(ApiError::Format)?;
    let owner_id = owner
        .and_then(number)
        .filter(|id| *id != 0)
        .ok_or(ApiError::Format)?;
    let duration = duration
        .and_then(number)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(ApiError::Format)?;
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| s.len() <= 16_384)
            .map(|s| html_escape::decode_html_entities(s).into_owned())
            .ok_or(ApiError::Format)
    };
    // The encoded placeholder requires a separate resolution request; do not
    // advertise it as a playable stream in the metadata-only library.
    let url = url
        .and_then(Value::as_str)
        .filter(|s| {
            s.starts_with("https://") && !s.contains("audio_api_unavailable") && s.len() <= 16_384
        })
        .map(str::to_owned);
    // The audio tuple's index 14 contains small and player cover URLs.
    // Prefer the player image so the same texture also works in now-playing.
    let cover_url = if let Some(row) = value.as_array() {
        row.get(14).and_then(Value::as_str).and_then(|urls| {
            let mut pair = cover_urls(urls);
            let small = pair.next();
            let player = pair.next();
            player
                .and_then(valid_cover_url)
                .or_else(|| small.and_then(valid_cover_url))
        })
    } else {
        cover_from_object(value)
    };
    // VK's current EAudioTupleIndex: MAIN_ARTISTS=17, FEAT_ARTISTS=18,
    // ALBUM=19. These are canonical independent references, never name splits.
    let references = value.as_array().map(|row| {
        let album = row.get(19).and_then(Value::as_array).map(|album| {
            serde_json::json!({
                "owner_id":album.first(), "id":album.get(1), "access_key":album.get(2), "title":"",
                "cover_url":cover_url,
            })
        });
        serde_json::json!({"main_artists":row.get(17),"featured_artists":row.get(18),"album":album,
            "extra":row.get(12),"release_audio_id":row.get(26)})
    });
    let metadata = references.as_ref().unwrap_or(value);
    let mut artists = artists_from_object(metadata);
    for artist in &mut artists {
        artist.name = html_escape::decode_html_entities(&artist.name).into_owned();
    }
    Ok(Track {
        added: value.get("date").and_then(number).filter(|date| *date > 0),
        id,
        owner_id,
        title: text(title)?,
        // First-party EAudioTupleIndex.SUBTITLE = 16; objectToApiAudio maps
        // website subTitle to the API's subtitle without changing TITLE.
        subtitle: subtitle_from_value(if let Some(row) = value.as_array() {
            row.get(16)
        } else {
            value.get("subtitle").or_else(|| value.get("subTitle"))
        }),
        artist: text(artist)?,
        duration,
        url,
        cover_url,
        artists,
        album: album_from_object(metadata),
        library_liked: library_liked_from_object(metadata),
        release_key: release_key_from_object(metadata),
        library_source_key: None,
        unavailable: if let Some(row) = value.as_array() {
            audio_unavailable_from_fields(row.get(21), None, row.get(10), None, None)
        } else {
            audio_unavailable_from_object(value)
        },
        explicit: if let Some(row) = value.as_array() {
            row.get(10)
                .and_then(Value::as_u64)
                .is_some_and(|flags| flags & crate::model::TUPLE_EXPLICIT_FLAG != 0)
        } else {
            crate::model::explicit_from_value(
                value.get("is_explicit").or_else(|| value.get("isExplicit")),
            )
        },
    })
}
