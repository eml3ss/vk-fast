//! VK's Home, and the playlists its cards open.
use std::collections::HashMap;

use vk_fast_core::{
    model::{AlbumRef, Track},
    vk::api::{
        AlbumPage, ArtistMix, CatalogMix, ExploreItems, ExploreTarget, HomeCatalog, HomeCollection,
        MixTile,
    },
};

use crate::{Failure, VkFast, account::lock, player::Song, say};

/// A playlist or an album on a card.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
}

/// A genre or a mood: VK's picture, and a mix behind it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Tile {
    pub id: String,
    pub title: String,
    pub image_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ArtistTile {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub photo_url: Option<String>,
}

/// A friend's playlist.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FriendCard {
    pub card: Card,
    pub friend_photo: Option<String>,
    /// "87%": how well it matches the listener's taste.
    pub matches: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Home {
    pub recent: Option<Card>,
    pub collections: Vec<Card>,
    pub genres: Vec<Tile>,
    pub moods: Vec<Tile>,
    pub artist_mixes: Vec<ArtistTile>,
    pub friends: Vec<FriendCard>,
    pub editorial_title: String,
    pub editorial: Vec<Card>,
}

/// An opened playlist or album.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
    pub songs: Vec<Song>,
}

/// What the ids given to the screens stand for. Access keys stay here.
#[derive(Default)]
pub(crate) struct Kept {
    playlists: HashMap<String, AlbumRef>,
    mixes: HashMap<String, CatalogMix>,
    /// The tracks of the opened pages, to play from any of them.
    pages: HashMap<String, Vec<Track>>,
}

/// Opened pages remembered at once.
const PAGES: usize = 16;

impl Kept {
    pub fn mix(&self, id: &str) -> Option<CatalogMix> {
        self.mixes.get(id).cloned()
    }

    pub fn playlist(&self, id: &str) -> Option<AlbumRef> {
        self.playlists.get(id).cloned()
    }

    pub fn page(&self, id: &str) -> Option<Vec<Track>> {
        self.pages.get(id).cloned()
    }

    pub fn keep_page(&mut self, id: &str, tracks: Vec<Track>) {
        if self.pages.len() >= PAGES && !self.pages.contains_key(id) {
            self.pages.clear();
        }
        self.pages.insert(id.to_owned(), tracks);
    }

    fn card(&mut self, playlist: AlbumRef, subtitle: String) -> Card {
        let id = format!("playlist:{}_{}", playlist.owner_id, playlist.id);
        let card = Card {
            id: id.clone(),
            title: playlist.title.clone(),
            subtitle,
            cover_url: playlist.cover_url.clone(),
        };
        self.playlists.insert(id, playlist);
        card
    }

    fn tiles(&mut self, kind: &str, tiles: Vec<MixTile>) -> Vec<Tile> {
        tiles
            .into_iter()
            .map(|tile| {
                let id = format!("{kind}:{}", tile.id);
                self.mixes.insert(id.clone(), tile.mix);
                Tile {
                    id,
                    title: tile.title,
                    image_url: tile.image_url,
                }
            })
            .collect()
    }

    fn artists(&mut self, mixes: Vec<ArtistMix>) -> Vec<ArtistTile> {
        mixes
            .into_iter()
            .enumerate()
            .map(|(index, mix)| {
                let id = match &mix.mix {
                    CatalogMix::Artist { entity_id } => format!("artist-mix:{entity_id}"),
                    CatalogMix::Common { .. } => format!("artist-mix:{index}"),
                };
                self.mixes.insert(id.clone(), mix.mix);
                ArtistTile {
                    id,
                    title: mix.title,
                    subtitle: mix.description,
                    photo_url: mix.photo_url,
                }
            })
            .collect()
    }

    /// Takes VK's answer apart: what the screen shows, and what stays here.
    pub fn take(&mut self, catalog: HomeCatalog, collections: Vec<HomeCollection>) -> Home {
        let recent = catalog
            .recent
            .map(|playlist| self.card(playlist, say("Недавно слушали", "Recently played")));
        let collections = collections
            .into_iter()
            .map(|collection| self.card(collection.playlist(), collection.subtitle))
            .collect();
        let genres = self.tiles("genre", catalog.genres);
        let moods = self.tiles("mood", catalog.moods);
        let artist_mixes = self.artists(catalog.artist_mixes);
        let friends = catalog
            .friends
            .into_iter()
            .map(|friend| FriendCard {
                card: self.card(friend.playlist, friend.owner_name),
                friend_photo: friend.owner_photo,
                matches: friend.match_percent.map(|percent| format!("{percent}%")),
            })
            .collect();
        let (editorial_title, cards) = match catalog.editorial {
            Some(block) => (block.title, block.items),
            None => (String::new(), ExploreItems::Tracks(Vec::new())),
        };
        // The cards that lead to VK's other pages wait for those pages here.
        let editorial = match cards {
            ExploreItems::Cards(_, cards) => cards
                .into_iter()
                .filter_map(|card| match card.target {
                    ExploreTarget::Album(playlist) | ExploreTarget::Playlist(playlist) => {
                        let mut shown = self.card(playlist, card.subtitle);
                        shown.title = card.title;
                        shown.cover_url = card.image_url.or(shown.cover_url);
                        Some(shown)
                    }
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        Home {
            recent,
            collections,
            genres,
            moods,
            artist_mixes,
            friends,
            editorial_title,
            editorial,
        }
    }
}

fn page_subtitle(page: &AlbumPage) -> String {
    let artists: Vec<_> = page
        .artists
        .iter()
        .map(|artist| artist.name.as_str())
        .collect();
    let by = if artists.is_empty() {
        page.creator
            .as_ref()
            .map(|creator| creator.name.clone())
            .unwrap_or_default()
    } else {
        artists.join(", ")
    };
    match (by.is_empty(), page.year) {
        (false, Some(year)) => format!("{by} · {year}"),
        (true, Some(year)) => year.to_string(),
        (_, None) => by,
    }
}

#[uniffi::export]
impl VkFast {
    pub async fn home(&self) -> Result<Home, Failure> {
        self.with_account("vk-home", |signed| {
            let mut catalog = None;
            let collections = signed.ask(|client, owner, canceled| {
                client.home(owner, canceled, canceled, |answer| catalog = answer.ok())
            });
            // The collections take one more request: Home does without them.
            let (catalog, collections) = match (catalog, collections) {
                (None, Err(error)) => return Err(error),
                (catalog, collections) => {
                    (catalog.unwrap_or_default(), collections.unwrap_or_default())
                }
            };
            Ok(lock(&signed.home).take(catalog, collections))
        })
        .await
    }

    /// Opens the playlist or the album of a card.
    pub async fn open_page(&self, id: String) -> Result<Page, Failure> {
        self.with_account("vk-page", move |signed| {
            let (playlist, page) = signed.load_page(&id)?;
            let songs = page.tracks.iter().map(|track| signed.song(track)).collect();
            Ok(Page {
                id,
                title: if page.album.title.is_empty() {
                    playlist.title
                } else {
                    page.album.title.clone()
                },
                subtitle: page_subtitle(&page),
                cover_url: page.album.cover_url.clone().or(playlist.cover_url),
                songs,
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests;
