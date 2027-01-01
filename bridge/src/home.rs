//! VK's Home, and the playlists its cards open.
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    thread,
};

use vk_fast_core::{
    audio::play_order::TrackKey,
    i18n::Language,
    model::{AlbumRef, ArtistRef, Track},
    storage::screen_cache,
    vk::{
        api::{
            AlbumPage, ApiError, ArtistMix, ArtistPage, CatalogMix, ExploreItems, ExploreTarget,
            FollowedArtist, HomeCatalog, HomeCollection, MixTile, SearchResults,
        },
        tokens,
    },
};

use crate::{
    Events, Failure, VkFast,
    account::{Signed, lock},
    library::RECENT,
    player::{Song, song_id},
    say,
};

/// A playlist or an album on a card.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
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
    /// How well it matches the listener's taste, of 100.
    pub matches: Option<u8>,
    /// Its first songs.
    pub songs: Vec<Song>,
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
    /// How many songs, how long, how often played.
    pub details: String,
    pub songs: Vec<Song>,
    /// The rest is still being loaded: `Events::page_changed` tells when.
    pub more: bool,
    /// It can be added to the listener's music: someone else's.
    pub can_follow: bool,
}

/// What the ids given to the screens stand for. Access keys stay here.
#[derive(Default)]
pub(crate) struct Kept {
    playlists: HashMap<String, AlbumRef>,
    /// The ids of someone else's playlists in the listener's music.
    pub saved: HashSet<String>,
    /// The playlists the listener may change, as VK says.
    pub editable: Vec<Card>,
    pub artists: HashMap<String, FollowedArtist>,
    pub artist_pages: HashMap<String, ArtistPage>,
    /// What was found, by what was searched for.
    pub found: HashMap<String, SearchResults>,
    mixes: HashMap<String, CatalogMix>,
    /// What the cards of the mixes say.
    titles: HashMap<String, String>,
    /// The opened pages, to play from any of their tracks.
    pages: HashMap<String, Opened>,
    /// Home as it is known, of the last run until VK answers.
    catalog: Option<HomeCatalog>,
    collections: Option<Vec<HomeCollection>>,
    /// VK has answered in this run: the cards have their access keys.
    fresh: bool,
    library: Option<Card>,
}

/// The id of the listener's own music.
pub(crate) const LIBRARY: &str = "library";
/// VK's "For you": its name is a part of its picture, so it does not go with
/// the other cards, and the listener's mix is much the same.
const FOR_YOU: i64 = -21;
/// Songs of it asked for at once.
const BATCH: usize = 100;

#[derive(Clone, Default)]
pub(crate) struct Opened {
    title: String,
    subtitle: String,
    cover_url: Option<String>,
    plays: Option<u64>,
    can_follow: bool,
    pub tracks: Vec<Track>,
    pub more: bool,
}

impl Opened {
    /// A list of an artist's songs.
    pub fn of_artist(title: &str, cover_url: Option<String>, tracks: &[Track]) -> Self {
        Self {
            title: title.to_owned(),
            cover_url,
            tracks: tracks.to_vec(),
            ..Self::default()
        }
    }

    pub fn about(self, subtitle: &str) -> Self {
        Self {
            subtitle: subtitle.to_owned(),
            ..self
        }
    }
}

#[cfg(test)]
impl Opened {
    pub fn named(title: &str, tracks: Vec<Track>) -> Self {
        Self {
            title: title.into(),
            tracks,
            ..Self::default()
        }
    }
}

/// Opened pages remembered at once.
const PAGES: usize = 64;

impl Kept {
    pub fn mix(&self, id: &str) -> Option<CatalogMix> {
        self.mixes.get(id).cloned()
    }

    /// The id of VK's mix by the artist.
    pub fn artist_mix(&mut self, artist: &ArtistRef) -> String {
        let id = format!("artist-mix:{}", artist.id);
        let entity_id = artist.id.clone();
        self.mixes
            .entry(id.clone())
            .or_insert(CatalogMix::Artist { entity_id });
        self.titles
            .entry(id.clone())
            .or_insert_with(|| format!("{} «{}»", say("Микс по", "Mix by"), artist.name));
        id
    }

    pub fn playlist(&self, id: &str) -> Option<AlbumRef> {
        self.playlists.get(id).cloned()
    }

    /// What the card or the page `id` is called.
    pub fn title(&self, id: &str) -> Option<String> {
        let page = self.pages.get(id).map(|page| &page.title);
        let card = self.playlists.get(id).map(|playlist| &playlist.title);
        page.or(card).or(self.titles.get(id)).cloned()
    }

    pub fn page(&self, id: &str) -> Option<&Opened> {
        self.pages.get(id)
    }

    pub fn track(&self, id: &str, song: &str) -> Option<Track> {
        let tracks = &self.pages.get(id)?.tracks;
        let track = tracks.iter().find(|track| song_id(track.key()) == song);
        track.cloned()
    }

    /// Takes a song out of an opened page.
    pub fn drop_track(&mut self, id: &str, key: TrackKey) {
        if let Some(page) = self.pages.get_mut(id) {
            page.tracks.retain(|track| track.key() != key);
        }
    }

    /// Names a mix that has no card.
    pub fn name(&mut self, id: &str, title: String) {
        self.titles.insert(id.to_owned(), title);
    }

    pub fn keep_page(&mut self, id: &str, page: Opened) {
        if self.pages.len() >= PAGES && !self.pages.contains_key(id) {
            // The listener's own music takes the longest to load.
            self.pages.retain(|id, _| id == LIBRARY);
        }
        self.pages.insert(id.to_owned(), page);
    }

    /// Puts a song first in the listener's own music, or takes it out.
    pub fn change_library(&mut self, added: Option<Track>, removed: Option<TrackKey>) {
        if let Some(page) = self.pages.get_mut(LIBRARY) {
            page.tracks.retain(|track| {
                Some(track.key()) != removed
                    && added
                        .as_ref()
                        .is_none_or(|added| added.key() != track.key())
            });
            page.tracks.splice(0..0, added);
        }
    }

    /// Adds the next songs of a page; the new ones come back.
    fn grow(&mut self, id: &str, tracks: Vec<Track>, more: bool) -> Vec<Track> {
        let Some(page) = self.pages.get_mut(id) else {
            return Vec::new();
        };
        let mut known: HashSet<_> = page.tracks.iter().map(Track::key).collect();
        let new: Vec<_> = tracks
            .into_iter()
            .filter(|track| known.insert(track.key()))
            .collect();
        page.tracks.extend(new.iter().cloned());
        page.more = more;
        new
    }

    pub fn card(&mut self, playlist: AlbumRef, subtitle: String) -> Card {
        let id = format!("playlist:{}_{}", playlist.owner_id, playlist.id);
        let card = Card {
            id: id.clone(),
            title: playlist.title.clone(),
            subtitle,
            cover_url: playlist.cover_url.clone(),
        };
        // One met without its key does not take away the key known.
        let known = self.playlists.get(&id);
        let access_key = playlist
            .access_key
            .or_else(|| known.and_then(|known| known.access_key.clone()));
        let playlist = AlbumRef {
            access_key,
            ..playlist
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
                self.titles.insert(id.clone(), tile.title.clone());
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
                self.titles.insert(id.clone(), mix.title.clone());
                ArtistTile {
                    id,
                    title: mix.title,
                    subtitle: mix.description,
                    photo_url: mix.photo_url,
                }
            })
            .collect()
    }

    /// Home of the last run, unless a newer one is here.
    pub fn recall(&mut self, home: screen_cache::Home) {
        if self.catalog.is_none() && self.collections.is_none() {
            let (catalog, collections) = home.restore();
            self.catalog = Some(catalog);
            self.collections = Some(collections);
        }
    }

    /// Home as it is known, with no request.
    pub fn known(&mut self, song: impl Fn(&Track) -> Song) -> Option<Home> {
        if self.catalog.is_none() && self.collections.is_none() {
            return None;
        }
        let catalog = self.catalog.clone().unwrap_or_default();
        let collections = self.collections.clone().unwrap_or_default();
        Some(self.take(catalog, collections, song))
    }

    /// VK's new answer. What it did not give this time stays as it was.
    pub fn renew(
        &mut self,
        catalog: Option<HomeCatalog>,
        collections: Option<Vec<HomeCollection>>,
    ) -> screen_cache::Home {
        self.fresh |= catalog.is_some();
        self.catalog = catalog.or(self.catalog.take());
        self.collections = collections.or(self.collections.take());
        screen_cache::Home::of(
            self.catalog.as_ref().unwrap_or(&HomeCatalog::default()),
            self.collections.as_deref().unwrap_or_default(),
        )
    }

    /// Takes VK's answer apart: what the screen shows, and what stays here.
    pub fn take(
        &mut self,
        catalog: HomeCatalog,
        collections: Vec<HomeCollection>,
        song: impl Fn(&Track) -> Song,
    ) -> Home {
        let recent = catalog
            .recent
            .map(|playlist| self.card(playlist, say("Недавно слушали", "Recently played")));
        let collections = collections
            .into_iter()
            .filter(|collection| collection.playlist_id != FOR_YOU)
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
                matches: friend.match_percent,
                songs: friend.tracks.iter().take(3).map(&song).collect(),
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

/// "1 трек, 2 трека, 5 треков".
fn count(language: Language, number: u64, russian: [&str; 3], english: [&str; 2]) -> String {
    let form = match (number % 10, number % 100) {
        (1, rest) if rest != 11 => 0,
        (2..=4, rest) if !(12..=14).contains(&rest) => 1,
        _ => 2,
    };
    let english = english[usize::from(number != 1)];
    match language {
        Language::Russian => format!("{number} {}", russian[form]),
        Language::English => format!("{number} {english}"),
    }
}

pub(crate) fn songs_count(number: usize) -> String {
    count(
        tokens::language(),
        number as u64,
        ["трек", "трека", "треков"],
        ["track", "tracks"],
    )
}

fn library_card(saved: screen_cache::LibraryCard) -> Card {
    Card {
        id: LIBRARY.into(),
        title: say("Библиотека", "Library"),
        subtitle: saved.count.map(songs_count).unwrap_or_default(),
        cover_url: saved.cover_url,
    }
}

/// "950", "12 тыс.", "3,4 млн": how VK's own application shortens plays.
fn short(language: Language, number: u64) -> String {
    let (unit, name) = match number {
        0..=999 => return number.to_string(),
        1_000..=999_999 => (1_000, language.text(" тыс.", "K")),
        1_000_000..=999_999_999 => (1_000_000, language.text(" млн", "M")),
        _ => (1_000_000_000, language.text(" млрд", "B")),
    };
    let (whole, tenth) = (number / unit, number % unit * 10 / unit);
    if whole >= 10 || tenth == 0 {
        format!("{whole}{name}")
    } else {
        format!("{whole}{}{tenth}{name}", language.text(",", "."))
    }
}

fn length(language: Language, seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, (seconds / 60 % 60).max(1));
    let (hour, minute) = (language.text("ч", "h"), language.text("мин", "min"));
    if hours > 0 {
        format!("{hours} {hour} {} {minute}", seconds / 60 % 60)
    } else {
        format!("{minutes} {minute}")
    }
}

impl Signed {
    fn shown(&self, id: &str, page: &Opened) -> Page {
        let language = tokens::language();
        let mut details = Vec::new();
        if !page.more && !page.tracks.is_empty() {
            details.push(songs_count(page.tracks.len()));
            let seconds = page.tracks.iter().map(|track| u64::from(track.duration));
            details.push(length(language, seconds.sum()));
        }
        if let Some(plays) = page.plays.filter(|plays| *plays > 0) {
            let times = language.text("прослушиваний", "plays");
            details.push(format!("{} {times}", short(language, plays)));
        }
        Page {
            id: id.to_owned(),
            title: page.title.clone(),
            subtitle: page.subtitle.clone(),
            cover_url: page.cover_url.clone(),
            details: details.join(" · "),
            songs: page.tracks.iter().map(|track| self.song(track)).collect(),
            more: page.more,
            can_follow: page.can_follow,
        }
    }

    /// Reads Home of the last run, for the screen to open with it.
    pub fn recall_home(&self) {
        if vk_fast_core::TESTING {
            return;
        }
        let home = screen_cache::load_home(self.owner).ok().flatten();
        let library = screen_cache::load_library_card(self.owner).ok().flatten();
        let mut kept = lock(&self.home);
        if let Some(home) = home {
            kept.recall(home);
        }
        kept.library = library.map(library_card);
    }

    /// Loads a page: of the listener's own music only the first songs, while
    /// the rest comes from a thread of its own.
    pub fn load_page(self: &Arc<Self>, id: &str, events: &Arc<dyn Events>) -> Result<(), ApiError> {
        if id == LIBRARY {
            return self.load_library(events);
        }
        if id == RECENT {
            let tracks = self.recent(|recent| recent.clone());
            let opened = Opened {
                title: say("Недавнее", "Recent"),
                cover_url: tracks.iter().find_map(|track| track.cover_url.clone()),
                tracks,
                ..Opened::default()
            };
            lock(&self.home).keep_page(id, opened);
            return Ok(());
        }
        if let Some(list) = self.artist_list(id, events) {
            let opened = list?;
            lock(&self.home).keep_page(id, opened);
            return Ok(());
        }
        let artist = lock(&self.home).artists.get(id).cloned();
        if let Some(followed) = artist {
            let page = self.ask(|client, owner, canceled| {
                client.artist_start(owner, &followed.artist, canceled)
            })?;
            let opened = Opened {
                title: if page.artist.name.is_empty() {
                    followed.artist.name
                } else {
                    page.artist.name
                },
                subtitle: say("Популярные треки", "Popular tracks"),
                cover_url: followed.image_url.or(page.image_url),
                tracks: page.tracks,
                ..Opened::default()
            };
            lock(&self.home).keep_page(id, opened);
            return Ok(());
        }
        let mut playlist = lock(&self.home).playlist(id).ok_or(ApiError::NoAlbum)?;
        if playlist.access_key.is_none() && !lock(&self.home).fresh {
            // A card of the last run: its key is on the way with Home.
            drop(lock(&self.home_loading));
            playlist = lock(&self.home).playlist(id).unwrap_or(playlist);
        }
        let page =
            self.ask(|client, owner, canceled| client.album_page(owner, &playlist, canceled))?;
        let opened = Opened {
            subtitle: page_subtitle(&page),
            title: if page.album.title.is_empty() {
                playlist.title
            } else {
                page.album.title
            },
            cover_url: page.album.cover_url.or(playlist.cover_url),
            plays: page.stats.plays,
            can_follow: playlist.owner_id != self.owner || lock(&self.home).saved.contains(id),
            tracks: page.tracks,
            more: false,
        };
        lock(&self.home).keep_page(id, opened);
        Ok(())
    }

    fn load_library(self: &Arc<Self>, events: &Arc<dyn Events>) -> Result<(), ApiError> {
        if self.library_loading.load(Ordering::Acquire) {
            // What is here already goes on growing.
            return Ok(());
        }
        let (first, more) = self.library_batch(0)?;
        let loaded = first.len();
        let opened = Opened {
            title: say("Библиотека", "Library"),
            cover_url: first.iter().find_map(|track| track.cover_url.clone()),
            tracks: first,
            more,
            ..Opened::default()
        };
        lock(&self.home).keep_page(LIBRARY, opened);
        if !more || self.library_loading.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let (signed, events) = (Arc::downgrade(self), events.clone());
        let started = thread::Builder::new()
            .name("vk-library".into())
            .spawn(move || {
                let mut offset = loaded;
                // Signing out ends it.
                while let Some(signed) = signed.upgrade() {
                    let (tracks, more) = signed.library_batch(offset).unwrap_or_default();
                    offset += tracks.len();
                    let more = more && !tracks.is_empty();
                    let new = lock(&signed.home).grow(LIBRARY, tracks, more);
                    signed.grow_list(LIBRARY, new, more);
                    if !more {
                        signed.library_loading.store(false, Ordering::Release);
                    }
                    events.page_changed(LIBRARY.into());
                    if !more {
                        break;
                    }
                }
            });
        if started.is_err() {
            self.library_loading.store(false, Ordering::Release);
            lock(&self.home).grow(LIBRARY, Vec::new(), false);
        }
        Ok(())
    }

    /// The listener's own songs from `offset`, and whether there are more.
    fn library_batch(&self, offset: usize) -> Result<(Vec<Track>, bool), ApiError> {
        let page = self.ask(|client, owner, _| client.page_batch(owner, offset, BATCH))?;
        let end = offset + page.items.len();
        let more = match (page.exhausted, page.count) {
            (Some(exhausted), _) => !exhausted,
            (None, Some(count)) => end < count,
            (None, None) => page.items.len() == BATCH,
        };
        Ok((page.items, more))
    }
}

#[uniffi::export]
impl VkFast {
    /// Home as it was last shown, in this run or the one before.
    pub fn known_home(&self) -> Option<Home> {
        let signed = self.signed()?;
        lock(&signed.home).known(|track| signed.song(track))
    }

    pub fn known_library_card(&self) -> Option<Card> {
        lock(&self.signed()?.home).library.clone()
    }

    pub async fn home(&self) -> Result<Home, Failure> {
        self.with_account("vk-home", |signed| {
            let _loading = lock(&signed.home_loading);
            let mut catalog = None;
            let collections = signed.ask(|client, owner, canceled| {
                client.home(owner, canceled, canceled, |answer| catalog = answer.ok())
            });
            // The collections take one more request: Home does without them.
            let (catalog, collections) = match (catalog, collections) {
                (None, Err(error)) => return Err(error),
                (catalog, collections) => (catalog, collections.ok()),
            };
            let mut kept = lock(&signed.home);
            let saved = kept.renew(catalog, collections);
            let home = kept.known(|track| signed.song(track)).unwrap_or_default();
            drop(kept);
            if !vk_fast_core::TESTING {
                let _ = screen_cache::save_home(signed.owner, &saved);
            }
            Ok(home)
        })
        .await
    }

    /// The card of the listener's own music.
    pub async fn library_card(&self) -> Result<Card, Failure> {
        self.with_account("vk-library-card", |signed| {
            let page = signed.ask(|client, owner, _| client.page_batch(owner, 0, 1))?;
            let saved = screen_cache::LibraryCard {
                count: page.count,
                cover_url: page.items.into_iter().find_map(|track| track.cover_url),
            };
            if !vk_fast_core::TESTING {
                let _ = screen_cache::save_library_card(signed.owner, &saved);
            }
            let card = library_card(saved);
            lock(&signed.home).library = Some(card.clone());
            Ok(card)
        })
        .await
    }

    /// Opens the page of a card.
    pub async fn open_page(&self, id: String) -> Result<Page, Failure> {
        let events = self.events.clone();
        self.with_account("vk-page", move |signed| {
            signed.load_page(&id, &events)?;
            let home = lock(&signed.home);
            let page = home.page(&id).ok_or(ApiError::NoAlbum)?;
            Ok(signed.shown(&id, page))
        })
        .await
    }

    /// An opened page as it is now.
    pub fn page(&self, id: String) -> Option<Page> {
        let signed = self.signed()?;
        let home = lock(&signed.home);
        home.page(&id).map(|page| signed.shown(&id, page))
    }

    /// Whether the page's playlist or album is in the listener's music.
    pub async fn page_followed(&self, id: String) -> Result<bool, Failure> {
        self.with_account("vk-followed", move |signed| {
            let playlist = lock(&signed.home).playlist(&id).ok_or(ApiError::NoAlbum)?;
            if let Some(followed) = signed.client.playlist_followed(signed.owner, &playlist) {
                return Ok(followed);
            }
            // VK's list of them tells it about every page at once.
            signed.ask(|client, owner, canceled| client.playlists(owner, canceled))?;
            let followed = signed.client.playlist_followed(signed.owner, &playlist);
            Ok(followed.unwrap_or(false))
        })
        .await
    }

    pub async fn follow_page(&self, id: String, follow: bool) -> Result<(), Failure> {
        self.with_account("vk-follow", move |signed| {
            let playlist = lock(&signed.home).playlist(&id).ok_or(ApiError::NoAlbum)?;
            signed.ask(|client, owner, canceled| {
                client.set_playlist_follow(owner, &playlist, follow, canceled)
            })?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests;
