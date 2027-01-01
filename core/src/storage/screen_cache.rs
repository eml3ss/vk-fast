//! The last Home, Explore and library sidebar, shown at startup before VK answers and
//! replaced by the fresh pages as soon as they arrive. Only display metadata
//! is stored: no access keys or audio links, and of tracks only those a
//! friend's card and Explore show, as their title, artists, length and cover.
use std::io;

use serde::{Deserialize, Serialize};

use crate::{
    model::{AlbumRef, ArtistRef, Track, valid_cover_url},
    storage::library_cache::{cache_path, load_private_bytes, save_private_bytes},
    vk::api::{
        self, CatalogMix, EDITORIAL_ID, ExploreBlock, ExploreCard, ExploreItems, ExploreLook,
        ExploreTarget, FriendPlaylist, HomeCatalog, HomeCollection, MixTile, order_collections,
    },
};

const FORMAT_VERSION: u32 = 1;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub owner_id: i64,
    pub playlist_id: i64,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tile {
    pub id: String,
    pub title: String,
    /// `common` options, or empty with `entity_id` for an artist mix.
    pub options: Vec<(String, String)>,
    pub entity_id: Option<String>,
    /// VK's card picture; an older snapshot has none.
    #[serde(default)]
    pub image_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistMix {
    pub title: String,
    pub description: String,
    pub photo_url: Option<String>,
    pub entity_id: String,
    /// VK's card background; an older snapshot has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Friend {
    pub owner_id: i64,
    pub playlist_id: i64,
    pub title: String,
    pub cover_url: Option<String>,
    pub owner_name: String,
    pub owner_photo: Option<String>,
    pub match_percent: Option<u8>,
    pub color: Option<[u8; 3]>,
    /// The tracks on the card; an older snapshot has none.
    #[serde(default)]
    pub tracks: Vec<FriendTrack>,
}

/// A track as a friend's card shows it: no link, no access key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendTrack {
    pub owner_id: i64,
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub artist: String,
    #[serde(default)]
    pub artists: Vec<(String, String)>,
    pub duration: u32,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<Playlist>,
}
/// The most tracks a friend's card shows.
pub const FRIEND_TRACKS: usize = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Home {
    pub cards: Vec<Card>,
    pub genres: Vec<Tile>,
    pub moods: Vec<Tile>,
    pub artist_mixes: Vec<ArtistMix>,
    pub friends: Vec<Friend>,
    /// The album or playlist played lately; an older snapshot has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent: Option<Playlist>,
    /// VK's own picks of playlists; an older snapshot has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editorial: Option<Row>,
}

/// A named row of playlists.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub title: String,
    pub cards: Vec<Card>,
}

/// A shortcut on My music. Where it leads is VK's to tell anew.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcut {
    pub title: String,
    pub subtitle: String,
    pub image_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub owner_id: i64,
    pub playlist_id: i64,
    pub title: String,
    pub cover_url: Option<String>,
}

/// «Обзор» of VK's catalog as it was last answered.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Explore {
    /// The language its names are in.
    pub russian: bool,
    pub blocks: Vec<SavedBlock>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBlock {
    pub title: String,
    pub subtitle: String,
    /// In full, down the page.
    pub list: bool,
    pub items: SavedItems,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedItems {
    Tracks(Vec<FriendTrack>),
    Cards(Look, Vec<SavedCard>),
    Mixes(Vec<Tile>),
    ArtistMixes(Vec<ArtistMix>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    Cover,
    Poster,
    Banner,
    Round,
    Chip,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedCard {
    pub title: String,
    pub subtitle: String,
    pub image_url: Option<String>,
    pub target: SavedTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedTarget {
    Album(Playlist),
    Playlist(Playlist),
    Artist {
        id: String,
        name: String,
    },
    Owner {
        id: i64,
        name: String,
    },
    Library,
    Recent,
    Recommendations,
    /// VK's own page: its id is not kept.
    Later,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidebarItem {
    pub owner_id: i64,
    pub id: i64,
    pub title: String,
    pub cover_url: Option<String>,
    pub album: bool,
    /// "single" or "ep" for such an album; nothing for the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    pub subtitle: String,
    pub can_edit: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidebarArtist {
    pub id: String,
    pub name: String,
    pub image_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    pub playlists: Vec<SidebarItem>,
    pub artists: Vec<SidebarArtist>,
    /// An older snapshot has none.
    #[serde(default)]
    pub shortcuts: Vec<Shortcut>,
}

/// "Date added" of tracks in the account's own playlists, by playlist:
/// `"owner_id"_"playlist_id"` -> (track owner, track id, Unix seconds).
pub type PlaylistDates = std::collections::HashMap<String, Vec<(i64, i64, i64)>>;

/// What a saved screen keeps of a track.
pub fn saved_track(track: &Track) -> FriendTrack {
    FriendTrack {
        owner_id: track.owner_id,
        id: track.id,
        title: track.title.clone(),
        subtitle: track.subtitle.clone(),
        artist: track.artist.clone(),
        artists: track
            .artists
            .iter()
            .map(|artist| (artist.id.clone(), artist.name.clone()))
            .collect(),
        duration: track.duration,
        cover_url: track.cover_url.clone(),
        explicit: track.explicit,
        album: track.album.as_ref().map(|album| Playlist {
            owner_id: album.owner_id,
            playlist_id: album.id,
            title: album.title.clone(),
            cover_url: album.cover_url.clone(),
        }),
    }
}

/// A track from the snapshot: what is shown of it and no link; VK's fresh
/// answer replaces it.
pub fn friend_track(track: FriendTrack) -> Track {
    Track {
        id: track.id,
        owner_id: track.owner_id,
        artist: track.artist,
        title: track.title,
        subtitle: track.subtitle,
        duration: track.duration,
        url: None,
        cover_url: track.cover_url,
        artists: track
            .artists
            .into_iter()
            .map(|(id, name)| ArtistRef { id, name })
            .collect(),
        album: track.album.map(|album| AlbumRef {
            id: album.playlist_id,
            owner_id: album.owner_id,
            title: album.title,
            access_key: None,
            cover_url: album.cover_url,
        }),
        library_liked: None,
        release_key: None,
        library_source_key: None,
        unavailable: None,
        added: None,
        explicit: track.explicit,
    }
}

fn playlist_key(reference: &AlbumRef) -> String {
    format!("{}_{}", reference.owner_id, reference.id)
}

pub fn tile(tile: &MixTile) -> Tile {
    let (options, entity_id) = match &tile.mix {
        CatalogMix::Common { options } => (options.clone(), None),
        CatalogMix::Artist { entity_id } => (Vec::new(), Some(entity_id.clone())),
    };
    Tile {
        id: tile.id.clone(),
        title: tile.title.clone(),
        options,
        entity_id,
        image_url: tile.image_url.clone(),
    }
}

pub fn mix_tile(tile: Tile) -> MixTile {
    MixTile {
        id: tile.id,
        title: tile.title,
        image_url: tile.image_url.and_then(|url| valid_cover_url(&url)),
        mix: match tile.entity_id {
            Some(entity_id) => CatalogMix::Artist { entity_id },
            None => CatalogMix::Common {
                options: tile.options,
            },
        },
    }
}

fn editorial_row(block: &ExploreBlock) -> Option<Row> {
    let ExploreItems::Cards(_, cards) = &block.items else {
        return None;
    };
    Some(Row {
        title: block.title.clone(),
        cards: cards
            .iter()
            .filter_map(|card| match &card.target {
                ExploreTarget::Playlist(playlist) => Some(Card {
                    id: playlist_key(playlist),
                    owner_id: playlist.owner_id,
                    playlist_id: playlist.id,
                    title: card.title.clone(),
                    subtitle: card.subtitle.clone(),
                    cover_url: card.image_url.clone(),
                }),
                _ => None,
            })
            .collect(),
    })
}

fn editorial_block(row: Row) -> ExploreBlock {
    let cards = row.cards.into_iter().map(|card| {
        let image_url = card.cover_url.and_then(|url| valid_cover_url(&url));
        ExploreCard {
            title: card.title.clone(),
            subtitle: card.subtitle,
            image_url: image_url.clone(),
            target: ExploreTarget::Playlist(AlbumRef {
                id: card.playlist_id,
                owner_id: card.owner_id,
                title: card.title,
                access_key: None,
                cover_url: image_url,
            }),
        }
    });
    ExploreBlock {
        id: EDITORIAL_ID.into(),
        title: row.title,
        subtitle: String::new(),
        all: None,
        list: false,
        items: ExploreItems::Cards(ExploreLook::Cover, cards.collect()),
    }
}

impl Home {
    /// What is kept of a page VK gave.
    pub fn of(catalog: &HomeCatalog, collections: &[HomeCollection]) -> Self {
        Self {
            editorial: catalog.editorial.as_ref().and_then(editorial_row),
            recent: catalog.recent.as_ref().map(|playlist| Playlist {
                owner_id: playlist.owner_id,
                playlist_id: playlist.id,
                title: playlist.title.clone(),
                cover_url: playlist.cover_url.clone(),
            }),
            cards: collections
                .iter()
                .map(|source| Card {
                    id: source.id.clone(),
                    owner_id: source.owner_id,
                    playlist_id: source.playlist_id,
                    title: source.title.clone(),
                    subtitle: source.subtitle.clone(),
                    cover_url: source.cover_url.clone(),
                })
                .collect(),
            genres: catalog.genres.iter().map(tile).collect(),
            moods: catalog.moods.iter().map(tile).collect(),
            artist_mixes: catalog
                .artist_mixes
                .iter()
                .filter_map(|mix| match &mix.mix {
                    CatalogMix::Artist { entity_id } => Some(ArtistMix {
                        title: mix.title.clone(),
                        description: mix.description.clone(),
                        photo_url: mix.photo_url.clone(),
                        entity_id: entity_id.clone(),
                        background_url: mix.background_url.clone(),
                    }),
                    CatalogMix::Common { .. } => None,
                })
                .collect(),
            friends: catalog
                .friends
                .iter()
                .map(|friend| Friend {
                    owner_id: friend.playlist.owner_id,
                    playlist_id: friend.playlist.id,
                    title: friend.playlist.title.clone(),
                    cover_url: friend.playlist.cover_url.clone(),
                    owner_name: friend.owner_name.clone(),
                    owner_photo: friend.owner_photo.clone(),
                    match_percent: friend.match_percent,
                    color: friend.color,
                    tracks: friend
                        .tracks
                        .iter()
                        .take(FRIEND_TRACKS)
                        .map(saved_track)
                        .collect(),
                })
                .collect(),
        }
    }

    /// The page as it was, without access keys: they come with VK's answer.
    pub fn restore(self) -> (HomeCatalog, Vec<HomeCollection>) {
        let mut collections = self
            .cards
            .into_iter()
            .map(|card| HomeCollection {
                id: card.id,
                owner_id: card.owner_id,
                playlist_id: card.playlist_id,
                title: card.title,
                subtitle: card.subtitle,
                cover_url: card.cover_url,
                access_key: None,
            })
            .collect();
        order_collections(&mut collections);
        let catalog = HomeCatalog {
            recent: self.recent.map(|playlist| AlbumRef {
                id: playlist.playlist_id,
                owner_id: playlist.owner_id,
                title: playlist.title,
                access_key: None,
                cover_url: playlist.cover_url,
            }),
            editorial: self.editorial.map(editorial_block),
            genres: self.genres.into_iter().map(mix_tile).collect(),
            moods: self.moods.into_iter().map(mix_tile).collect(),
            artist_mixes: self
                .artist_mixes
                .into_iter()
                .map(|mix| api::ArtistMix {
                    title: mix.title,
                    description: mix.description,
                    photo_url: mix.photo_url,
                    background_url: mix.background_url.and_then(|url| valid_cover_url(&url)),
                    mix: CatalogMix::Artist {
                        entity_id: mix.entity_id,
                    },
                })
                .collect(),
            friends: self
                .friends
                .into_iter()
                .map(|friend| FriendPlaylist {
                    playlist: AlbumRef {
                        id: friend.playlist_id,
                        owner_id: friend.owner_id,
                        title: friend.title,
                        access_key: None,
                        cover_url: friend.cover_url,
                    },
                    owner_name: friend.owner_name,
                    owner_photo: friend.owner_photo,
                    match_percent: friend.match_percent,
                    color: friend.color,
                    tracks: friend.tracks.into_iter().map(friend_track).collect(),
                })
                .collect(),
            friends_all: None,
        };
        (catalog, collections)
    }
}

/// The card of the listener's own music, as the phone's Home shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryCard {
    pub count: Option<usize>,
    pub cover_url: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Stored<T> {
    format_version: u32,
    account_id: i64,
    data: T,
}

fn path(account_id: i64, name: &str) -> io::Result<std::path::PathBuf> {
    Ok(cache_path(account_id)?.with_extension(format!("{name}.json")))
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid screen cache")
}

fn load<T: for<'de> Deserialize<'de>>(account_id: i64, name: &str) -> io::Result<Option<T>> {
    let Some(bytes) = load_private_bytes(&path(account_id, name)?, MAX_BYTES)? else {
        return Ok(None);
    };
    let stored: Stored<T> = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if stored.format_version != FORMAT_VERSION || stored.account_id != account_id {
        return Err(invalid());
    }
    Ok(Some(stored.data))
}

fn save<T: Serialize>(account_id: i64, name: &str, data: &T) -> io::Result<()> {
    let stored = Stored {
        format_version: FORMAT_VERSION,
        account_id,
        data,
    };
    let bytes = serde_json::to_vec(&stored).map_err(|_| invalid())?;
    save_private_bytes(&path(account_id, name)?, &bytes, MAX_BYTES)
}

/// Read off the UI thread.
pub fn load_home(account_id: i64) -> io::Result<Option<Home>> {
    load(account_id, "home")
}

/// Write off the UI thread.
pub fn save_home(account_id: i64, home: &Home) -> io::Result<()> {
    save(account_id, "home", home)
}

/// Read off the UI thread.
pub fn load_library_card(account_id: i64) -> io::Result<Option<LibraryCard>> {
    load(account_id, "card")
}

/// Write off the UI thread.
pub fn save_library_card(account_id: i64, card: &LibraryCard) -> io::Result<()> {
    save(account_id, "card", card)
}

/// Album and release names by album: (owner_id, album_id, title). Only
/// display names: no access keys.
pub type AlbumNames = Vec<(i64, i64, String)>;

/// The most album names kept, within the file size limit.
pub const MAX_ALBUM_NAMES: usize = 20_000;

/// Read off the UI thread; malformed names are dropped one by one.
pub fn load_album_names(account_id: i64) -> io::Result<Option<AlbumNames>> {
    Ok(load::<AlbumNames>(account_id, "albums")?.map(|mut names| {
        for (_, _, title) in &mut names {
            let cleaned = crate::model::clean_album_title(title);
            if cleaned.len() != title.len() {
                *title = cleaned.to_owned();
            }
        }
        names.retain(|(owner, id, title)| valid_album_name(*owner, *id, title));
        names.truncate(MAX_ALBUM_NAMES);
        names
    }))
}

/// Write off the UI thread.
pub fn save_album_names(account_id: i64, names: &AlbumNames) -> io::Result<()> {
    if names.len() > MAX_ALBUM_NAMES
        || !names
            .iter()
            .all(|(owner, id, title)| valid_album_name(*owner, *id, title))
    {
        return Err(invalid());
    }
    save(account_id, "albums", names)
}

fn valid_album_name(owner: i64, id: i64, title: &str) -> bool {
    owner != 0
        && id > 0
        && !title.trim().is_empty()
        && title.len() <= 512
        && !title.chars().any(char::is_control)
}

pub fn load_playlist_dates(account_id: i64) -> io::Result<Option<PlaylistDates>> {
    load(account_id, "dates")
}

pub fn save_playlist_dates(account_id: i64, dates: &PlaylistDates) -> io::Result<()> {
    save(account_id, "dates", dates)
}

pub fn load_library(account_id: i64) -> io::Result<Option<Library>> {
    load(account_id, "sidebar")
}

pub fn save_library(account_id: i64, library: &Library) -> io::Result<()> {
    save(account_id, "sidebar", library)
}

pub fn load_explore(account_id: i64) -> io::Result<Option<Explore>> {
    load(account_id, "explore")
}

pub fn save_explore(account_id: i64, explore: &Explore) -> io::Result<()> {
    save(account_id, "explore", explore)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_roundtrip_and_hold_no_access_keys() {
        let home = Home {
            cards: vec![Card {
                id: "for-you".into(),
                owner_id: -1,
                playlist_id: 7,
                title: "Synthetic".into(),
                ..Default::default()
            }],
            genres: vec![Tile {
                id: "rock".into(),
                title: "Rock".into(),
                options: vec![("additionals".into(), "rock".into())],
                entity_id: None,
                image_url: Some("https://example.com/rock.png".into()),
            }],
            recent: Some(Playlist {
                owner_id: -1,
                playlist_id: 8,
                title: "Synthetic album".into(),
                cover_url: None,
            }),
            editorial: Some(Row {
                title: "Synthetic picks".into(),
                cards: vec![Card::default()],
            }),
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&Stored {
            format_version: FORMAT_VERSION,
            account_id: 42,
            data: &home,
        })
        .unwrap();
        let restored: Stored<Home> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.data, home);
        assert_eq!(restored.account_id, 42);
        assert!(!String::from_utf8(bytes).unwrap().contains("access"));
    }

    #[test]
    fn a_page_comes_back_as_it_was_but_for_its_keys() {
        let playlist = |id: i64, access_key: Option<&str>| AlbumRef {
            id,
            owner_id: -7,
            title: format!("Playlist {id}"),
            access_key: access_key.map(str::to_owned),
            cover_url: Some("https://example.com/cover.jpg".into()),
        };
        let mix = CatalogMix::Common {
            options: vec![("additionals".into(), "rock".into())],
        };
        let catalog = HomeCatalog {
            recent: Some(playlist(3, Some("secret"))),
            genres: vec![MixTile {
                id: "1".into(),
                title: "Rock".into(),
                image_url: None,
                mix: mix.clone(),
            }],
            ..HomeCatalog::default()
        };
        let collections = [HomeCollection {
            id: "-7_4".into(),
            owner_id: -7,
            playlist_id: 4,
            title: "Synthetic".into(),
            subtitle: "About".into(),
            cover_url: None,
            access_key: Some("secret".to_owned().into()),
        }];
        let saved = Home::of(&catalog, &collections);
        assert!(!serde_json::to_string(&saved).unwrap().contains("secret"));
        let (catalog, collections) = saved.clone().restore();
        let recent = catalog.recent.as_ref().unwrap();
        assert_eq!((recent.id, recent.title.as_str()), (3, "Playlist 3"));
        assert!(recent.access_key.is_none() && collections[0].access_key.is_none());
        assert_eq!(catalog.genres[0].mix, mix);
        assert_eq!(Home::of(&catalog, &collections), saved);
    }

    #[test]
    fn friends_keep_their_card_tracks_without_links_and_old_snapshots_still_load() {
        let home = Home {
            friends: vec![Friend {
                owner_id: 7,
                playlist_id: 3,
                title: "Synthetic friend list".into(),
                tracks: vec![FriendTrack {
                    owner_id: 7,
                    id: 11,
                    title: "Synthetic track".into(),
                    artist: "Synthetic artist".into(),
                    artists: vec![("1".into(), "Synthetic artist".into())],
                    duration: 120,
                    explicit: true,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&Stored {
            format_version: FORMAT_VERSION,
            account_id: 42,
            data: &home,
        })
        .unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(!text.contains("url\":\"http") && !text.contains("access"));
        let restored: Stored<Home> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.data, home);
        // A snapshot from before card tracks were kept.
        let old = r#"{"format_version":1,"account_id":42,"data":{"cards":[],"genres":[],
            "moods":[],"artist_mixes":[],"friends":[{"owner_id":7,"playlist_id":3,
            "title":"T","cover_url":null,"owner_name":"N","owner_photo":null,
            "match_percent":90,"color":null}]}}"#;
        let restored: Stored<Home> = serde_json::from_str(old).unwrap();
        assert!(restored.data.friends[0].tracks.is_empty());
        assert!(restored.data.recent.is_none() && restored.data.editorial.is_none());
        let old = r#"{"format_version":1,"account_id":42,"data":{"playlists":[],"artists":[]}}"#;
        let restored: Stored<Library> = serde_json::from_str(old).unwrap();
        assert!(restored.data.shortcuts.is_empty());
    }

    #[test]
    fn album_names_keep_only_plain_titles() {
        assert!(valid_album_name(
            -2000928961,
            28928961,
            "BANANATEKK (Versions)"
        ));
        for (owner, id, title) in [
            (0, 1, "Album"),
            (-1, 0, "Album"),
            (-1, 1, "  "),
            (-1, 1, "Line\nbreak"),
        ] {
            assert!(!valid_album_name(owner, id, title));
        }
        assert!(!valid_album_name(-1, 1, &"x".repeat(513)));
    }
}
