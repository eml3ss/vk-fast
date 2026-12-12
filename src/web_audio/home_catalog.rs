//! VK's catalog Home blocks that the legacy `al_audio.php` Home lacks: genre
//! and mood mixes, friends' playlists with a taste match, and artist mixes.
//! Blocks are identified by VK's own block metadata, never by header text.
use super::*;

const MAX_TILES: usize = 48;
const MAX_FRIENDS: usize = 24;
const MAX_OPTION_LEN: usize = 64;
/// A tile picture this wide stays sharp on a 2× screen; VK sends 608.
const TILE_IMAGE_WIDTH: i64 = 400;

/// A server-advertised stream mix started by `play_vk_mix` or a Home tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogMix {
    /// `mix_id=common` with the tile's options, e.g. `additionals: pop`.
    Common { options: Vec<(String, String)> },
    /// `mix_id=playlist_mix` with VK's generated genre/mood playlist id.
    Playlist { entity_id: String },
    /// `mix_id=artist_mix` with VK's artist id (numeric id or artist slug).
    Artist { entity_id: String },
}

impl CatalogMix {
    /// VK's player sends the tile options as `{"id":<session>,"key":[value]}`;
    /// the random session id stays the same for every batch of one mix.
    pub(super) fn params(&self, session: u64) -> Vec<(&'static str, String)> {
        match self {
            Self::Common { options } => {
                let mut json = format!("{{\"id\":{session}");
                for (key, value) in options {
                    json.push(',');
                    json.push_str(&Value::String(key.clone()).to_string());
                    json.push_str(":[");
                    json.push_str(&Value::String(value.clone()).to_string());
                    json.push(']');
                }
                json.push('}');
                vec![("mix_id", "common".into()), ("options", json)]
            }
            Self::Playlist { entity_id } => vec![
                ("mix_id", "playlist_mix".into()),
                ("entity_id", entity_id.clone()),
            ],
            Self::Artist { entity_id } => vec![
                ("mix_id", "artist_mix".into()),
                ("entity_id", entity_id.clone()),
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixTile {
    pub id: String,
    pub title: String,
    /// VK's own card picture: a colored band with artwork on its right.
    pub image_url: Option<String>,
    pub mix: CatalogMix,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtistMix {
    pub title: String,
    pub description: String,
    pub photo_url: Option<String>,
    /// VK's card background (the same blue picture for every artist), with
    /// the artist's photo laid over it.
    pub background_url: Option<String>,
    pub mix: CatalogMix,
}

#[derive(Clone)]
pub struct FriendPlaylist {
    pub playlist: AlbumRef,
    pub owner_name: String,
    pub owner_photo: Option<String>,
    /// VK's "match with your taste", 0–100.
    pub match_percent: Option<u8>,
    pub color: Option<[u8; 3]>,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Default)]
pub struct HomeCatalog {
    pub genres: Vec<MixTile>,
    pub moods: Vec<MixTile>,
    pub friends: Vec<FriendPlaylist>,
    pub artist_mixes: Vec<ArtistMix>,
}

#[cfg(test)]
impl HomeCatalog {
    pub fn is_empty(&self) -> bool {
        self.genres.is_empty()
            && self.moods.is_empty()
            && self.friends.is_empty()
            && self.artist_mixes.is_empty()
    }
}

fn option_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_OPTION_LEN
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

/// Mirrors VK's own check: an object whose values are arrays of strings. Only
/// the first value per option is sent, exactly like the first-party player.
fn mix_options(raw: &str) -> Option<Vec<(String, String)>> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    let mut options = Vec::new();
    for (key, values) in object {
        let first = values.as_array()?.first()?.as_str()?;
        if !option_value(key) || !option_value(first) || key == "id" {
            return None;
        }
        options.push((key.clone(), first.to_owned()));
    }
    (!options.is_empty() && options.len() <= 4).then_some(options)
}

fn text(value: &Value, key: &str, limit: usize) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.chars().take(limit).collect())
}

fn mix_actions(block: &Value) -> impl Iterator<Item = &Value> {
    block
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|action| {
            action.pointer("/action/type").and_then(Value::as_str) == Some("play_vk_mix")
        })
}

fn mix_tiles(block: &Value) -> Vec<MixTile> {
    let mut seen = HashSet::new();
    mix_actions(block)
        .filter(|action| action.get("mix_id").and_then(Value::as_str) == Some("common"))
        .filter_map(|action| {
            let id = text(action, "id", 64)?;
            let title = text(action, "title", 48)?;
            let options = mix_options(action.get("mix_options")?.as_str()?)?;
            seen.insert(id.clone()).then(|| MixTile {
                id,
                title,
                image_url: image_near(action.get("images"), TILE_IMAGE_WIDTH),
                mix: CatalogMix::Common { options },
            })
        })
        .take(MAX_TILES)
        .collect()
}

/// Prefer a square image near the card's on-screen size.
fn image_near(images: Option<&Value>, edge: i64) -> Option<String> {
    let mut best: Option<(i64, String)> = None;
    for image in images.and_then(Value::as_array).into_iter().flatten() {
        let Some(url) = image
            .get("url")
            .and_then(Value::as_str)
            .and_then(valid_cover_url)
        else {
            continue;
        };
        let width = image.get("width").and_then(number).unwrap_or(0);
        let score = if width >= edge {
            width - edge
        } else {
            (edge - width) * 4
        };
        if best.as_ref().is_none_or(|(current, _)| score < *current) {
            best = Some((score, url));
        }
    }
    best.map(|(_, url)| url)
}

/// An artist mix card's background: VK sends one, 320×392.
const BACKGROUND_WIDTH: i64 = 320;

fn artist_mixes(block: &Value) -> Vec<ArtistMix> {
    let mut seen = HashSet::new();
    mix_actions(block)
        .filter(|action| action.get("mix_id").and_then(Value::as_str) == Some("artist_mix"))
        .filter_map(|action| {
            let entity_id = text(action, "entity_id", 64).filter(|id| option_value(id))?;
            let title = text(action, "title", 96)?;
            seen.insert(entity_id.clone()).then(|| ArtistMix {
                title,
                description: text(action, "description", 160).unwrap_or_default(),
                photo_url: image_near(action.get("foreground_images"), 240),
                background_url: image_near(action.get("images"), BACKGROUND_WIDTH),
                mix: CatalogMix::Artist { entity_id },
            })
        })
        .take(MAX_TILES)
        .collect()
}

fn pair(value: &str) -> Option<(i64, i64)> {
    let (owner, id) = value.split_once('_')?;
    Some((owner.parse().ok()?, id.parse().ok()?))
}

fn color(value: &str) -> Option<[u8; 3]> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let channel = |range| u8::from_str_radix(hex.get(range)?, 16).ok();
    Some([channel(0..2)?, channel(2..4)?, channel(4..6)?])
}

fn owner_identity(value: &Value, owner: i64) -> (String, Option<String>) {
    let (collection, id) = if owner > 0 {
        ("profiles", owner)
    } else {
        ("groups", -owner)
    };
    let Some(entry) = value
        .get(collection)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|entry| entry.get("id").and_then(number) == Some(id))
    else {
        return (String::new(), None);
    };
    let name = if owner > 0 {
        [text(entry, "first_name", 64), text(entry, "last_name", 64)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        text(entry, "name", 128).unwrap_or_default()
    };
    let photo = ["photo_50", "photo_100"].into_iter().find_map(|key| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .and_then(valid_cover_url)
    });
    (name, photo)
}

fn lookup<'a>(list: &[&'a Value], key: (i64, i64)) -> Option<&'a Value> {
    list.iter().copied().find(|entry| {
        entry.get("owner_id").and_then(number) == Some(key.0)
            && entry.get("id").and_then(number) == Some(key.1)
    })
}

fn friends(
    value: &Value,
    block: &Value,
    tracks: &HashMap<(i64, i64), Track>,
) -> Vec<FriendPlaylist> {
    let entries: Vec<&Value> = value
        .get("recommended_playlists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let playlists: Vec<&Value> = value
        .get("playlists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let mut seen = HashSet::new();
    block
        .get("playlists_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(pair)
        .filter(|key| key.0 != 0 && key.1 > 0 && seen.insert(*key))
        .filter_map(|key| {
            let entry = lookup(&entries, key)?;
            let playlist = lookup(&playlists, key);
            let title = playlist.and_then(|playlist| text(playlist, "title", 128))?;
            let (owner_name, owner_photo) = owner_identity(value, key.0);
            let preview = entry
                .get("audios")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(pair)
                .filter_map(|audio| tracks.get(&audio).cloned())
                .take(3)
                .collect();
            Some(FriendPlaylist {
                playlist: AlbumRef {
                    id: key.1,
                    owner_id: key.0,
                    title,
                    access_key: playlist.and_then(|playlist| text(playlist, "access_key", 128)),
                    cover_url: entry
                        .get("cover")
                        .and_then(Value::as_str)
                        .and_then(valid_cover_url),
                },
                owner_name,
                owner_photo,
                match_percent: entry
                    .get("percentage")
                    .and_then(Value::as_f64)
                    .filter(|share| share.is_finite() && (0.0..=1.0).contains(share))
                    .map(|share| (share * 100.0).round() as u8),
                color: entry.get("color").and_then(Value::as_str).and_then(color),
                tracks: preview,
            })
        })
        .take(MAX_FRIENDS)
        .collect()
}

fn photo_cover(object: &Value) -> Option<String> {
    // Prefer `photo_1200`: for `recomms_slider` it is the uncropped 594×720
    // tall card (exact 3× of COLLECTION_SIZE), and for genre/mood tiles it is
    // the full 1200×290 wide banner rather than the square-cropped thumbs.
    [
        "photo_1200",
        "photo_600",
        "photo_300",
        "photo_270",
        "photo_135",
        "photo_68",
    ]
    .into_iter()
    .find_map(|key| {
        object
            .get(key)
            .and_then(Value::as_str)
            .and_then(valid_cover_url)
    })
}

fn playlist_cover(playlist: &Value) -> Option<String> {
    playlist
        .get("photo")
        .and_then(photo_cover)
        .or_else(|| cover_from_object(playlist))
        .or_else(|| {
            playlist
                .get("thumbs")
                .and_then(Value::as_array)
                .and_then(|thumbs| thumbs.first())
                .and_then(photo_cover)
        })
}

fn playlist_mix_tiles(value: &Value, block: &Value) -> Vec<MixTile> {
    let playlists: Vec<&Value> = value
        .get("playlists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let mut seen = HashSet::new();
    block
        .get("playlists_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(pair)
        .filter(|key| key.0 != 0 && key.1 != 0 && seen.insert(*key))
        .filter_map(|key| {
            let playlist = lookup(&playlists, key)?;
            let title = text(playlist, "title", 48)?;
            let entity_id = format!("{}_{}", key.0, key.1);
            Some(MixTile {
                id: entity_id.clone(),
                title,
                image_url: playlist_cover(playlist),
                mix: CatalogMix::Playlist { entity_id },
            })
        })
        .take(MAX_TILES)
        .collect()
}

fn is_vk_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "vk.com" | "vk.ru" | "m.vk.com" | "m.vk.ru"
    )
}

fn artist_slug_from_url(raw: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(raw).ok()?;
    if parsed.scheme() != "https" || !parsed.host_str().is_some_and(is_vk_host) {
        return None;
    }
    let mut segments = parsed.path_segments()?;
    if segments.next()? != "artist" {
        return None;
    }
    let slug = segments.next()?.trim();
    option_value(slug).then(|| slug.to_owned())
}

pub(super) fn recoms_section_id(value: &Value) -> Option<String> {
    value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)?
        .iter()
        .find(|section| {
            section
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(|url| url.contains("section=recoms"))
        })
        .and_then(|section| text(section, "id", 256))
}

pub(super) fn recommended_artists_section_id(value: &Value) -> Option<String> {
    value
        .pointer("/section/blocks")
        .and_then(Value::as_array)?
        .iter()
        .flat_map(|block| {
            block
                .get("actions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .find(|action| {
            action.pointer("/action/type").and_then(Value::as_str) == Some("open_section")
                && action
                    .pointer("/action/url")
                    .and_then(Value::as_str)
                    .is_some_and(|url| url.contains("section=artist_recoms"))
        })
        .and_then(|action| text(action, "section_id", 256))
}

pub(super) fn parse_recommended_artist_mixes(value: &Value) -> Vec<ArtistMix> {
    let links: Vec<&Value> = value
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let ordered_ids: Vec<&str> = value
        .pointer("/section/blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| {
            block.get("data_type").and_then(Value::as_str) == Some("links")
                && block
                    .get("url")
                    .and_then(Value::as_str)
                    .is_none_or(|url| url.contains("artist_recoms"))
        })
        .flat_map(|block| {
            block
                .get("links_ids")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
        })
        .collect();
    let ordered_links: Vec<&Value> = if ordered_ids.is_empty() {
        links
    } else {
        ordered_ids
            .into_iter()
            .filter_map(|id| {
                links
                    .iter()
                    .copied()
                    .find(|link| link.get("id").and_then(Value::as_str) == Some(id))
            })
            .collect()
    };
    let mut seen = HashSet::new();
    ordered_links
        .into_iter()
        .filter(|link| link.pointer("/meta/content_type").and_then(Value::as_str) == Some("artist"))
        .filter_map(|link| {
            let slug = artist_slug_from_url(link.get("url")?.as_str()?)?;
            let title = text(link, "title", 96)?;
            seen.insert(slug.clone()).then(|| ArtistMix {
                title,
                description: text(link, "subtitle", 160).unwrap_or_default(),
                photo_url: image_near(link.get("image"), 240),
                background_url: None,
                mix: CatalogMix::Artist { entity_id: slug },
            })
        })
        .take(MAX_TILES)
        .collect()
}

pub(super) fn parse_home_catalog(value: &Value) -> Result<(HomeCatalog, StreamMap), WebAudioError> {
    let sections = value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    let default = value
        .pointer("/catalog/default_section")
        .and_then(Value::as_str);
    let section = sections
        .iter()
        .find(|section| default.is_some() && section.get("id").and_then(Value::as_str) == default)
        .or_else(|| sections.first())
        .ok_or(WebAudioError::Format)?;
    // One unavailable or unusual row must not hide every other Home block.
    let mut tracks = HashMap::new();
    let mut streams = StreamMap::new();
    for raw in value
        .get("audios")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(MAX_QUEUED_TRACKS)
    {
        if let Ok(track) = parse_track(raw) {
            streams.insert(track.key(), stream_info(raw, track.key()));
            tracks.entry(track.key()).or_insert(track);
        }
    }
    let mut catalog = HomeCatalog::default();
    for block in section
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let data_type = block.get("data_type").and_then(Value::as_str);
        let anchor = block.pointer("/meta/anchor").and_then(Value::as_str);
        let style = block.pointer("/layout/style").and_then(Value::as_str);
        match (data_type, anchor, style) {
            (Some("action"), _, Some("artist_mix")) if catalog.artist_mixes.is_empty() => {
                catalog.artist_mixes = artist_mixes(block);
            }
            (Some("action"), Some("genres"), _) if catalog.genres.is_empty() => {
                catalog.genres = mix_tiles(block);
            }
            (Some("music_playlists"), Some("genres"), _) if catalog.genres.is_empty() => {
                catalog.genres = playlist_mix_tiles(value, block);
            }
            (Some("action"), Some("vibes"), _) if catalog.moods.is_empty() => {
                catalog.moods = mix_tiles(block);
            }
            (Some("music_playlists"), Some("vibes"), _) if catalog.moods.is_empty() => {
                catalog.moods = playlist_mix_tiles(value, block);
            }
            (Some("music_recommended_playlists"), _, _) if catalog.friends.is_empty() => {
                catalog.friends = friends(value, block, &tracks);
            }
            _ => {}
        }
    }
    Ok((catalog, streams))
}

pub(super) fn parse_home_collections(value: &Value) -> Result<ParsedHome, WebAudioError> {
    let sections = value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .ok_or(WebAudioError::Format)?;
    let default = value
        .pointer("/catalog/default_section")
        .and_then(Value::as_str);
    let section = sections
        .iter()
        .find(|section| default.is_some() && section.get("id").and_then(Value::as_str) == default)
        .or_else(|| sections.first())
        .ok_or(WebAudioError::Format)?;
    let mut streams = StreamMap::new();
    for raw in value
        .get("audios")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(MAX_QUEUED_TRACKS)
    {
        if let Ok(track) = parse_track(raw) {
            streams.insert(track.key(), stream_info(raw, track.key()));
        }
    }
    let playlists: Vec<&Value> = value
        .get("playlists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let friend_keys: HashSet<(i64, i64)> = value
        .get("recommended_playlists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let owner = entry.get("owner_id").and_then(number)?;
            let id = entry.get("id").and_then(number)?;
            Some((owner, id))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut collections = Vec::new();
    let mut try_push = |collections: &mut Vec<HomeCollection>, playlist: &Value| {
        let Some(owner_id) = playlist
            .get("owner_id")
            .and_then(number)
            .filter(|id| *id != 0)
        else {
            return;
        };
        let Some(playlist_id) = playlist.get("id").and_then(number).filter(|id| *id != 0) else {
            return;
        };
        if !seen.insert((owner_id, playlist_id)) {
            return;
        }
        let Some(title) = text(playlist, "title", 128) else {
            return;
        };
        let subtitle = text(playlist, "subtitle", 160)
            .or_else(|| text(playlist, "description", 160))
            .unwrap_or_default();
        let cover_url = playlist_cover(playlist);
        let access_key = home_access(playlist.get("access_key"));
        collections.push(HomeCollection {
            id: format!("{owner_id}_{playlist_id}"),
            owner_id,
            playlist_id,
            title,
            subtitle,
            cover_url,
            access_key,
            tracks: Vec::new(),
        });
    };
    let blocks: Vec<&Value> = section
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let has_recomms_slider = blocks.iter().any(|block| {
        block.get("data_type").and_then(Value::as_str) == Some("music_playlists")
            && block.pointer("/layout/name").and_then(Value::as_str) == Some("recomms_slider")
    });
    for block in &blocks {
        if block.get("data_type").and_then(Value::as_str) != Some("music_playlists") {
            continue;
        }
        let anchor = block.pointer("/meta/anchor").and_then(Value::as_str);
        if matches!(anchor, Some("vibes" | "genres" | "listenothers")) {
            continue;
        }
        if has_recomms_slider
            && block.pointer("/layout/name").and_then(Value::as_str) != Some("recomms_slider")
        {
            continue;
        }
        for key in block
            .get("playlists_ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(pair)
        {
            if let Some(playlist) = lookup(&playlists, key) {
                if !has_recomms_slider
                    && playlist.get("type").and_then(Value::as_str) == Some("album")
                {
                    continue;
                }
                try_push(&mut collections, playlist);
            }
        }
    }
    if collections.is_empty() {
        for playlist in &playlists {
            if playlist.get("type").and_then(Value::as_str) == Some("album") {
                continue;
            }
            if let (Some(owner), Some(id)) = (
                playlist.get("owner_id").and_then(number),
                playlist.get("id").and_then(number),
            ) && friend_keys.contains(&(owner, id))
            {
                continue;
            }
            try_push(&mut collections, playlist);
        }
    }
    Ok(ParsedHome {
        collections,
        streams,
    })
}

pub(super) type StreamMap = HashMap<(i64, i64), StreamInfo>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn audio(owner: i64, id: i64, title: &str) -> Value {
        json!({
            "owner_id": owner, "id": id, "title": title, "artist": "Synthetic Artist",
            "duration": 120, "url": format!("https://audio.example.test/{owner}_{id}.mp3"),
            "access_key": "synthetic"
        })
    }

    fn catalog() -> Value {
        json!({
            "audios": [audio(7, 1, "First"), audio(7, 2, "Second"), audio(7, 3, "Third"), audio(7, 4, "Fourth")],
            "playlists": [{"owner_id": 7, "id": 36, "title": "Friend list", "access_key": "synthetic-key"}],
            "profiles": [{"id": 7, "first_name": "Synthetic", "last_name": "Friend",
                          "photo_50": "https://images.example.test/friend.jpg"}],
            "recommended_playlists": [{
                "owner_id": 7, "id": 36, "percentage": 0.96, "color": "#3681FF",
                "cover": "https://images.example.test/cover.png",
                "audios": ["7_1", "7_2", "7_3", "7_4"]
            }],
            "catalog": {
                "default_section": "home",
                "sections": [
                    {"id": "other", "blocks": []},
                    {"id": "home", "blocks": [
                        {"data_type": "none", "layout": {"name": "header_extended", "title": "Anything"}},
                        {"data_type": "action", "meta": {"anchor": "genres"}, "layout": {"name": "crop_slider"},
                         "actions": [
                            {"action": {"type": "play_vk_mix"}, "id": "pop_genre", "title": "Поп",
                             "mix_id": "common", "mix_options": "{\"additionals\":[\"pop\"]}"},
                            {"action": {"type": "play_vk_mix"}, "id": "pop_genre", "title": "Duplicate",
                             "mix_id": "common", "mix_options": "{\"additionals\":[\"pop\"]}"},
                            {"action": {"type": "open_url"}, "id": "link", "title": "Not a mix",
                             "mix_id": "common", "mix_options": "{\"additionals\":[\"x\"]}"},
                            {"action": {"type": "play_vk_mix"}, "id": "bad", "title": "Injected",
                             "mix_id": "common", "mix_options": "{\"additionals\":[\"a\\\"b\"]}"}
                         ]},
                        {"data_type": "action", "meta": {"anchor": "vibes"}, "layout": {"name": "crop_slider"},
                         "actions": [{"action": {"type": "play_vk_mix"}, "id": "happy_vibe", "title": "Радостно",
                                      "mix_id": "common", "mix_options": "{\"vibes\":[\"happy\"]}",
                                      "images": [{"url": "http://example.com/plain.png", "width": 608, "height": 145},
                                                 {"url": "https://example.com/small.png", "width": 150, "height": 36},
                                                 {"url": "https://example.com/card.png", "width": 608, "height": 145}]}]},
                        {"data_type": "music_recommended_playlists", "meta": {"anchor": "listenothers"},
                         "playlists_ids": ["7_36", "7_99"]},
                        {"data_type": "action", "layout": {"name": "large_slider", "style": "artist_mix"},
                         "actions": [{"action": {"type": "play_vk_mix", "style": "artist_mix"},
                                      "entity_id": "3424231346320955355", "title": "Synthetic Artist",
                                      "description": "A, B, C", "mix_id": "artist_mix",
                                      "images": [{"width": 320, "height": 392, "url": "https://images.example.test/background.jpg"}],
                                      "foreground_images": [
                                        {"width": 72, "height": 72, "url": "https://images.example.test/72.jpg"},
                                        {"width": 240, "height": 240, "url": "https://images.example.test/240.jpg"},
                                        {"width": 1080, "height": 1080, "url": "https://images.example.test/1080.jpg"}]}]}
                    ]}
                ]
            }
        })
    }

    #[test]
    fn catalog_blocks_are_recognized_by_vk_metadata_and_validated() {
        let (catalog, streams) = parse_home_catalog(&catalog()).unwrap();
        assert_eq!(
            catalog.genres,
            [MixTile {
                id: "pop_genre".into(),
                title: "Поп".into(),
                image_url: None,
                mix: CatalogMix::Common {
                    options: vec![("additionals".into(), "pop".into())]
                },
            }]
        );
        assert_eq!(catalog.moods.len(), 1);
        assert_eq!(catalog.moods[0].title, "Радостно");
        assert_eq!(
            catalog.moods[0].image_url.as_deref(),
            Some("https://example.com/card.png"),
            "the sharp HTTPS picture, not a plain HTTP or tiny one"
        );
        let friend = &catalog.friends[..];
        assert_eq!(friend.len(), 1, "an unknown playlist id is skipped");
        assert_eq!(friend[0].playlist.title, "Friend list");
        assert_eq!(
            friend[0].playlist.access_key.as_deref(),
            Some("synthetic-key")
        );
        assert_eq!(friend[0].owner_name, "Synthetic Friend");
        assert_eq!(friend[0].match_percent, Some(96));
        assert_eq!(friend[0].color, Some([0x36, 0x81, 0xFF]));
        assert_eq!(
            friend[0].tracks.iter().map(Track::key).collect::<Vec<_>>(),
            [(7, 1), (7, 2), (7, 3)]
        );
        assert_eq!(catalog.artist_mixes.len(), 1);
        assert_eq!(
            catalog.artist_mixes[0].photo_url.as_deref(),
            Some("https://images.example.test/240.jpg")
        );
        assert_eq!(
            catalog.artist_mixes[0].background_url.as_deref(),
            Some("https://images.example.test/background.jpg")
        );
        assert!(streams.contains_key(&(7, 1)));
    }

    #[test]
    fn mix_requests_match_the_first_party_player() {
        let genre = CatalogMix::Common {
            options: vec![("additionals".into(), "pop".into())],
        };
        assert_eq!(
            genre.params(3_342_033_616_310),
            [
                ("mix_id", "common".to_owned()),
                (
                    "options",
                    r#"{"id":3342033616310,"additionals":["pop"]}"#.to_owned()
                )
            ]
        );
        let artist = CatalogMix::Artist {
            entity_id: "3424231346320955355".into(),
        };
        assert_eq!(
            artist.params(1),
            [
                ("mix_id", "artist_mix".to_owned()),
                ("entity_id", "3424231346320955355".to_owned())
            ]
        );
        assert_eq!(mix_options(r#"{"id":["x"]}"#), None);
        assert_eq!(mix_options(r#"{"vibes":"happy"}"#), None);
        assert_eq!(mix_options("[]"), None);
    }

    #[test]
    fn a_catalog_without_sections_is_a_format_error() {
        assert!(matches!(
            parse_home_catalog(&json!({"audios": []})),
            Err(WebAudioError::Format)
        ));
        let (empty, _) =
            parse_home_catalog(&json!({"catalog": {"sections": [{"id": "x", "blocks": []}]}}))
                .unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn home_collections_extract_catalog_playlists_and_skip_friend_duplicates() {
        let mut data = catalog();
        data["playlists"].as_array_mut().unwrap().push(json!({
            "owner_id": -2000123,
            "id": 99,
            "title": "Daily Mix",
            "subtitle": "Updated today",
            "access_key": "synthetic-key-99",
            "photo": {"photo_300": "https://images.example.test/daily.jpg"}
        }));
        data["catalog"]["sections"][1]["blocks"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "data_type": "music_playlists",
                "playlists_ids": ["-2000123_99"]
            }));
        let parsed = parse_home_collections(&data).expect("home collections");
        assert_eq!(parsed.collections.len(), 1);
        let first = &parsed.collections[0];
        assert_eq!(first.owner_id, -2000123);
        assert_eq!(first.playlist_id, 99);
        assert_eq!(first.title, "Daily Mix");
        assert_eq!(first.subtitle, "Updated today");
        assert_eq!(
            first.access_key.as_deref().map(String::as_str),
            Some("synthetic-key-99")
        );
        assert!(first.cover_url.is_some());
        assert!(parsed.streams.contains_key(&(7, 1)));
    }

    #[test]
    fn mobile_home_picks_only_recomms_slider_and_parses_playlist_backed_genres_and_vibes() {
        let data = json!({
            "playlists": [
                {
                    "owner_id": 7, "id": -21, "title": "Для вас", "subtitle": "обновлён сегодня",
                    "type": "generated", "access_key": "k21",
                    "photo": {
                        "photo_600": "https://images.example.test/for-you-600.jpg",
                        "photo_1200": "https://images.example.test/for-you-1200.jpg"
                    }
                },
                {
                    "owner_id": -2000100, "id": 500, "title": "New Album", "type": "album",
                    "photo": {"photo_1200": "https://images.example.test/album.jpg"}
                },
                {
                    "owner_id": -2000200, "id": 600, "title": "Editorial", "type": "ugc",
                    "photo": {"photo_1200": "https://images.example.test/editorial.jpg"}
                },
                {
                    "owner_id": 7, "id": -34, "title": "Радостно", "type": "generated",
                    "photo": {
                        "photo_600": "https://images.example.test/happy-600.jpg",
                        "photo_1200": "https://images.example.test/happy-1200.jpg"
                    }
                },
                {
                    "owner_id": 7, "id": -45, "title": "Поп", "type": "generated",
                    "photo": {
                        "photo_600": "https://images.example.test/pop-600.jpg",
                        "photo_1200": "https://images.example.test/pop-1200.jpg"
                    }
                }
            ],
            "catalog": {
                "default_section": "main",
                "sections": [{
                    "id": "main",
                    "blocks": [
                        {"data_type": "music_playlists", "layout": {"name": "large_slider"}, "playlists_ids": ["-2000100_500"]},
                        {"data_type": "music_playlists", "layout": {"name": "recomms_slider"}, "playlists_ids": ["7_-21"]},
                        {"data_type": "music_playlists", "meta": {"anchor": "vibes"}, "layout": {"name": "crop_slider"}, "playlists_ids": ["7_-34"]},
                        {"data_type": "music_playlists", "meta": {"anchor": "genres"}, "layout": {"name": "crop_slider"}, "playlists_ids": ["7_-45"]},
                        {"data_type": "music_playlists", "layout": {"name": "large_slider"}, "playlists_ids": ["-2000200_600"]}
                    ]
                }]
            }
        });
        let parsed = parse_home_collections(&data).expect("collections");
        assert_eq!(parsed.collections.len(), 1);
        assert_eq!(parsed.collections[0].title, "Для вас");
        assert_eq!(
            parsed.collections[0].cover_url.as_deref(),
            Some("https://images.example.test/for-you-1200.jpg"),
            "photo_1200 keeps the tall 594x720 card aspect ratio"
        );
        let (catalog, _) = parse_home_catalog(&data).expect("catalog");
        assert_eq!(
            catalog.genres,
            [MixTile {
                id: "7_-45".into(),
                title: "Поп".into(),
                image_url: Some("https://images.example.test/pop-1200.jpg".into()),
                mix: CatalogMix::Playlist {
                    entity_id: "7_-45".into()
                },
            }]
        );
        assert_eq!(
            catalog.moods,
            [MixTile {
                id: "7_-34".into(),
                title: "Радостно".into(),
                image_url: Some("https://images.example.test/happy-1200.jpg".into()),
                mix: CatalogMix::Playlist {
                    entity_id: "7_-34".into()
                },
            }]
        );
        assert_eq!(
            catalog.genres[0].mix.params(1),
            [
                ("mix_id", "playlist_mix".to_owned()),
                ("entity_id", "7_-45".to_owned()),
            ]
        );
    }

    #[test]
    fn recommended_artists_fallback_extracts_validated_vk_artist_mixes() {
        let root = json!({
            "catalog": {
                "sections": [
                    {"id": "s_all", "url": "https://vk.ru/audios7?section=all"},
                    {"id": "s_recoms", "url": "https://vk.ru/audios7?section=recoms"}
                ]
            }
        });
        assert_eq!(recoms_section_id(&root).as_deref(), Some("s_recoms"));
        let recoms = json!({
            "section": {
                "blocks": [
                    {
                        "data_type": "none",
                        "actions": [{
                            "action": {
                                "type": "open_section",
                                "url": "https://vk.ru/audios7?section=artist_recoms"
                            },
                            "section_id": "s_artists_all"
                        }]
                    },
                    {
                        "data_type": "links",
                        "url": "https://vk.ru/audios7?section=artist_recoms",
                        "links_ids": ["l1", "l_dup", "l_bad_host", "l_non_artist"]
                    }
                ]
            },
            "links": [
                {
                    "id": "l1",
                    "title": "Synthetic Artist",
                    "subtitle": "",
                    "url": "https://vk.ru/artist/synthetic_artist",
                    "meta": {"content_type": "artist"},
                    "image": [{"width": 270, "height": 270, "url": "https://images.example.test/a.jpg"}]
                },
                {
                    "id": "l_dup",
                    "title": "Duplicate",
                    "url": "https://vk.ru/artist/synthetic_artist",
                    "meta": {"content_type": "artist"}
                },
                {
                    "id": "l_bad_host",
                    "title": "Evil",
                    "url": "https://evil.example.test/artist/bad",
                    "meta": {"content_type": "artist"}
                },
                {
                    "id": "l_non_artist",
                    "title": "Curator",
                    "url": "https://vk.ru/artist/curator",
                    "meta": {"content_type": "curator"}
                }
            ]
        });
        assert_eq!(
            recommended_artists_section_id(&recoms).as_deref(),
            Some("s_artists_all")
        );
        let mixes = parse_recommended_artist_mixes(&recoms);
        assert_eq!(
            mixes,
            [ArtistMix {
                title: "Synthetic Artist".into(),
                description: String::new(),
                photo_url: Some("https://images.example.test/a.jpg".into()),
                background_url: None,
                mix: CatalogMix::Artist {
                    entity_id: "synthetic_artist".into()
                },
            }]
        );
    }

    /// Opt-in, read-only check of Home collections, genres, moods, friends and
    /// artist mixes against VK; prints only counts and non-sensitive flags.
    #[test]
    #[ignore = "requires a saved VK Fast session; reads Home catalog only"]
    fn home_and_catalog_readonly() {
        let (profile, tokens) = crate::music_session_store::restore_session()
            .expect("saved session should be readable")
            .expect("requires a saved session");
        let client = WebAudioClient::new_token(tokens).expect("valid token session");
        client.verify_owner(profile.id).expect("verify owner");
        let canceled = AtomicBool::new(false);
        let collections = client.home(profile.id, &canceled).expect("home");
        let catalog = client
            .home_catalog(profile.id, &canceled)
            .expect("home_catalog");
        println!(
            "collections={} (first_has_cover={}), genres={} (first_has_img={}), moods={} (first_has_img={}), friends={}, artist_mixes={} (first_has_photo={})",
            collections.len(),
            collections
                .first()
                .is_some_and(|item| item.cover_url.is_some()),
            catalog.genres.len(),
            catalog
                .genres
                .first()
                .is_some_and(|item| item.image_url.is_some()),
            catalog.moods.len(),
            catalog
                .moods
                .first()
                .is_some_and(|item| item.image_url.is_some()),
            catalog.friends.len(),
            catalog.artist_mixes.len(),
            catalog
                .artist_mixes
                .first()
                .is_some_and(|item| item.photo_url.is_some()),
        );
        assert!(!collections.is_empty());
        assert!(!catalog.genres.is_empty());
        assert!(!catalog.moods.is_empty());
        assert!(!catalog.artist_mixes.is_empty());
        let genre_mix = client
            .catalog_mix(profile.id, &catalog.genres[0].mix, 1, &canceled)
            .expect("genre mix should start");
        assert!(!genre_mix.tracks.is_empty());
        let artist_mix = client
            .catalog_mix(profile.id, &catalog.artist_mixes[0].mix, 2, &canceled)
            .expect("artist mix should resolve slug and start");
        assert!(!artist_mix.tracks.is_empty());
        println!(
            "mix playback verified: genre_batch={}, artist_batch={}",
            genre_mix.tracks.len(),
            artist_mix.tracks.len()
        );
    }
}
