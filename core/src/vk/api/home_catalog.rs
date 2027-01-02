//! VK's catalog Home blocks that the legacy `al_audio.php` Home lacks: genre
//! and mood mixes, friends' playlists with a taste match, and artist mixes.
//! Blocks are identified by VK's own block metadata, never by header text.
use super::*;

const MAX_TILES: usize = 48;
const MAX_FRIENDS: usize = 24;
const MAX_OPTION_LEN: usize = 64;
/// A tile picture this wide stays sharp on a 2× screen; VK sends 608.
const TILE_IMAGE_WIDTH: i64 = 400;

/// A server-advertised stream mix started by `play_vk_mix`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogMix {
    /// `mix_id=common` with the tile's options, e.g. `additionals: pop`.
    Common { options: Vec<(String, String)> },
    /// `mix_id=artist_mix` with VK's opaque artist-mix entity.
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
    /// VK's page with more of them.
    pub friends_all: Option<ExploreSource>,
    pub artist_mixes: Vec<ArtistMix>,
    /// The album or playlist VK shows as listened to lately.
    pub recent: Option<AlbumRef>,
    /// «Собрано редакцией», drawn as on Explore.
    pub editorial: Option<ExploreBlock>,
    /// «Похоже на прослушанное»: tracks like one of those played lately.
    pub similar: Option<ExploreBlock>,
}

#[cfg(any(test, feature = "testing"))]
impl HomeCatalog {
    pub fn is_empty(&self) -> bool {
        self.genres.is_empty()
            && self.moods.is_empty()
            && self.friends.is_empty()
            && self.artist_mixes.is_empty()
            && self.recent.is_none()
            && self.editorial.is_none()
            && self.similar.is_none()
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

pub(super) fn mix_tiles(block: &Value) -> Vec<MixTile> {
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
pub(super) fn image_near(images: Option<&Value>, edge: i64) -> Option<String> {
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

pub(super) fn artist_mixes(block: &Value) -> Vec<ArtistMix> {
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

/// A shortcut's cover on Home at a 2× scale.
const SHORTCUT_IMAGE_WIDTH: i64 = 300;

/// VK's shortcuts at the top of its Home are links: the year's results, My
/// music, the recent tracks and the album or playlist played lately. Only
/// the last is taken; the application has its own cards for the lists.
fn recent_playlist(value: &Value, block: &Value) -> Option<AlbumRef> {
    use crate::links::{Target, parse};
    let links = value.get("links")?.as_array()?;
    block
        .get("links_ids")?
        .as_array()?
        .iter()
        .filter_map(|id| links.iter().find(|link| link.get("id") == Some(id)))
        .filter(|link| link.get("analytic_name").and_then(Value::as_str) == Some("recent"))
        .find_map(|link| {
            let (Target::Album(mut playlist) | Target::Playlist(mut playlist)) =
                parse(link.get("url")?.as_str()?)?
            else {
                return None;
            };
            playlist.title = text(link, "title", 128)?;
            playlist.cover_url = image_near(link.get("image"), SHORTCUT_IMAGE_WIDTH);
            Some(playlist)
        })
}

pub(super) fn owner_identity(value: &Value, owner: i64) -> (String, Option<String>) {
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
    // The VK app's API sends only `photo_base`, the whole avatar crop.
    let photo = ["photo_50", "photo_100", "photo_base"]
        .into_iter()
        .find_map(|key| {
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
        .collect()
}

fn photo_cover(object: &Value) -> Option<String> {
    // Prefer `photo_1200`: for `recomms_slider` it is the uncropped 594×720
    // tall card (exact 3× of COLLECTION_SIZE) rather than square-cropped thumbs.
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

pub(super) fn playlist_cover(playlist: &Value) -> Option<String> {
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

pub(super) fn parse_home_catalog(value: &Value) -> Result<(HomeCatalog, StreamMap), ApiError> {
    let sections = value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    let default = value
        .pointer("/catalog/default_section")
        .and_then(Value::as_str);
    let section = sections
        .iter()
        .find(|section| default.is_some() && section.get("id").and_then(Value::as_str) == default)
        .or_else(|| sections.first())
        .ok_or(ApiError::Format)?;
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
    let mut catalog = HomeCatalog {
        editorial: explore::editorial(value, section),
        similar: explore::similar(value, section),
        ..Default::default()
    };
    let blocks = section.get("blocks").and_then(Value::as_array);
    let blocks = blocks.map_or(&[][..], Vec::as_slice);
    for (at, block) in blocks.iter().enumerate() {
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
            (Some("action"), Some("vibes"), _) if catalog.moods.is_empty() => {
                catalog.moods = mix_tiles(block);
            }
            (Some("music_recommended_playlists"), _, _) if catalog.friends.is_empty() => {
                catalog.friends = friends(value, block, &tracks);
                catalog.friends.truncate(MAX_FRIENDS);
                catalog.friends_all = explore::rest_of(blocks, at);
            }
            (Some("links"), _, _) if catalog.recent.is_none() => {
                catalog.recent = recent_playlist(value, block);
            }
            _ => {}
        }
    }
    Ok((catalog, streams))
}

pub(super) fn parse_home_collection(playlist: &Value) -> Option<HomeCollection> {
    let owner_id = playlist
        .get("owner_id")
        .and_then(number)
        .filter(|id| *id != 0)?;
    let playlist_id = playlist.get("id").and_then(number).filter(|id| *id != 0)?;
    let title = text(playlist, "title", 128)?;
    let subtitle = text(playlist, "subtitle", 160)
        .or_else(|| text(playlist, "description", 160))
        .unwrap_or_default();
    let cover_url = playlist_cover(playlist);
    let access_key = home_access(playlist.get("access_key"));
    Some(HomeCollection {
        id: format!("{owner_id}_{playlist_id}"),
        owner_id,
        playlist_id,
        title,
        subtitle,
        cover_url,
        access_key,
    })
}

pub(super) fn parse_home_collections(value: &Value) -> Result<ParsedHome, ApiError> {
    let sections = value
        .pointer("/catalog/sections")
        .and_then(Value::as_array)
        .ok_or(ApiError::Format)?;
    let default = value
        .pointer("/catalog/default_section")
        .and_then(Value::as_str);
    let section = sections
        .iter()
        .find(|section| default.is_some() && section.get("id").and_then(Value::as_str) == default)
        .or_else(|| sections.first())
        .ok_or(ApiError::Format)?;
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
        if let Some(collection) = parse_home_collection(playlist)
            && seen.insert((collection.owner_id, collection.playlist_id))
        {
            collections.push(collection);
        }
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

const FOR_YOU_PLAYLIST_ID: i64 = -21;
const NEW_YEAR_PLAYLIST_ID: i64 = -41;
/// What VK shows all year round: «Для вас», the new releases, discoveries
/// and the daily playlists.
const USUAL_PLAYLIST_IDS: std::ops::RangeInclusive<i64> = -29..=-21;

/// Puts the New Year's collection first, after it any other seasonal one VK
/// leads with, and then «Для вас»; the rest keeps VK's order. Without them
/// nothing moves. Home saved before is put in the same order as VK's reply,
/// so the cards do not change places when it comes.
pub fn order_collections(collections: &mut Vec<HomeCollection>) {
    let personal = |item: &HomeCollection| item.owner_id > 0 && item.playlist_id < 0;
    let is = |item: &HomeCollection, id: i64| personal(item) && item.playlist_id == id;
    collections.sort_by_key(|item| !is(item, NEW_YEAR_PLAYLIST_ID));
    let Some(at) = collections
        .iter()
        .position(|item| is(item, FOR_YOU_PLAYLIST_ID))
    else {
        return;
    };
    let for_you = collections.remove(at);
    let place = collections
        .iter()
        .take_while(|item| personal(item) && !USUAL_PLAYLIST_IDS.contains(&item.playlist_id))
        .count();
    collections.insert(place, for_you);
}

pub(super) type StreamMap = HashMap<(i64, i64), StreamInfo>;

impl ApiClient {
    /// VK's Home from one `catalog.getAudio`. Its genres, moods, friends and
    /// artist mixes go to `catalog` as soon as VK answers; the collections
    /// are returned after them, with VK's personal «Для вас» playlist
    /// (`playlist_id=-21`) added when modern Android `recomms_slider` omits
    /// it, in the order of `order_collections`. Preview tracks become playable like Home rows.
    ///
    /// `canceled` stops only the collections; the reply both parts share is
    /// given up with `reply_canceled`.
    pub fn home(
        &self,
        expected_owner: i64,
        reply_canceled: &AtomicBool,
        canceled: &AtomicBool,
        catalog: impl FnOnce(Result<HomeCatalog, ApiError>),
    ) -> Result<Vec<HomeCollection>, ApiError> {
        self.home_with(
            expected_owner,
            reply_canceled,
            canceled,
            catalog,
            |generation, method, params, canceled| {
                self.detail_request(expected_owner, generation, method, params, canceled)
            },
        )
    }

    pub(super) fn home_with(
        &self,
        expected_owner: i64,
        reply_canceled: &AtomicBool,
        canceled: &AtomicBool,
        catalog: impl FnOnce(Result<HomeCatalog, ApiError>),
        mut request: impl FnMut(
            u64,
            &'static str,
            Vec<(&'static str, String)>,
            &AtomicBool,
        ) -> Result<Value, ApiError>,
    ) -> Result<Vec<HomeCollection>, ApiError> {
        let reply = self
            .home_owner(expected_owner, reply_canceled)
            .and_then(|generation| {
                request(
                    generation,
                    "catalog.getAudio",
                    vec![("need_blocks", "1".into())],
                    reply_canceled,
                )
                .map(|value| (generation, value))
            });
        catalog(
            reply
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|(generation, value)| {
                    let (catalog, streams) = home_catalog::parse_home_catalog(value)?;
                    self.commit_home_streams(expected_owner, *generation, streams, reply_canceled)?;
                    Ok(catalog)
                }),
        );
        if canceled.load(Ordering::Acquire) {
            return Err(ApiError::Canceled);
        }
        let (generation, value) = reply?;
        let mut parsed = home_catalog::parse_home_collections(&value)?;
        let has_for_you = parsed
            .collections
            .iter()
            .any(|item| item.owner_id == expected_owner && item.playlist_id == FOR_YOU_PLAYLIST_ID);
        if !has_for_you
            && let Ok(playlist) = request(
                generation,
                "audio.getPlaylistById",
                vec![
                    ("owner_id", expected_owner.to_string()),
                    ("playlist_id", FOR_YOU_PLAYLIST_ID.to_string()),
                ],
                canceled,
            )
            && let Some(collection) = home_catalog::parse_home_collection(&playlist)
            && collection.owner_id == expected_owner
            && collection.playlist_id == FOR_YOU_PLAYLIST_ID
        {
            parsed.collections.push(collection);
        }
        order_collections(&mut parsed.collections);
        self.commit_home_streams(expected_owner, generation, parsed.streams, canceled)?;
        Ok(parsed.collections)
    }

    pub(super) fn home_owner(
        &self,
        expected_owner: i64,
        canceled: &AtomicBool,
    ) -> Result<u64, ApiError> {
        if expected_owner <= 0 {
            return Err(ApiError::WrongAccount);
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if canceled.load(Ordering::Acquire) {
                return Err(ApiError::Canceled);
            }
            {
                let state = self.state.lock().map_err(|_| ApiError::Unverified)?;
                if let Some(owner) = state.verified_owner {
                    return if owner == expected_owner {
                        Ok(state.generation)
                    } else {
                        Err(ApiError::WrongAccount)
                    };
                }
            }
            if Instant::now() >= deadline {
                return Err(ApiError::Unverified);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

#[cfg(test)]
mod tests;
