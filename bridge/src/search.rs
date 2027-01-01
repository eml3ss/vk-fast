//! VK's search: what others look for, suggestions while typing, and what is
//! found, each kind of it up to VK's end.
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use vk_fast_core::{
    model::{AlbumRef, ArtistRef},
    vk::{
        api::{ApiError, SearchCursor, SearchKind, SearchResults, UserPlaylist},
        artist_releases::Kind,
        tokens,
    },
};

use crate::{
    Failure, VkFast,
    account::{Signed, lock},
    home::{Card, Kept, Opened, songs_count},
    player::Song,
    say,
};

/// The page of the found songs, by what was searched for.
const SONGS: &str = "search:";
/// The page of those found by their words.
const WORDS: &str = "search-lyrics:";
/// Searches remembered at once.
const SEARCHES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FoundKind {
    Songs,
    Artists,
    Albums,
    Playlists,
    Lyrics,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FoundWords {
    pub song: Song,
    /// The words around what was searched for.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Found {
    /// The page the songs play from, and the one of those found by words.
    pub songs_page: String,
    pub words_page: String,
    pub songs: Vec<Song>,
    pub artists: Vec<Card>,
    pub albums: Vec<Card>,
    pub playlists: Vec<Card>,
    pub words: Vec<FoundWords>,
    /// What VK has more of.
    pub more: Vec<FoundKind>,
}

fn core_kind(kind: FoundKind) -> Option<SearchKind> {
    match kind {
        FoundKind::Songs => None,
        FoundKind::Artists => Some(SearchKind::Artists),
        FoundKind::Albums => Some(SearchKind::Albums),
        FoundKind::Playlists => Some(SearchKind::Playlists),
        FoundKind::Lyrics => Some(SearchKind::Lyrics),
    }
}

impl Kept {
    fn found_artists(
        &mut self,
        artists: &[ArtistRef],
        images: &HashMap<String, String>,
    ) -> Vec<Card> {
        artists
            .iter()
            .filter(|artist| !artist.id.is_empty())
            .map(|artist| self.artist_card(artist.clone(), images.get(&artist.id).cloned()))
            .collect()
    }

    fn found_albums(
        &mut self,
        albums: &[AlbumRef],
        kinds: &HashMap<(i64, i64), Kind>,
    ) -> Vec<Card> {
        let language = tokens::language();
        let label = |album: &AlbumRef| {
            let kind = kinds.get(&(album.owner_id, album.id)).copied();
            kind.unwrap_or(Kind::Album).label(language).to_owned()
        };
        albums
            .iter()
            .map(|album| self.card(album.clone(), label(album)))
            .collect()
    }

    fn found_playlists(&mut self, playlists: &[UserPlaylist]) -> Vec<Card> {
        playlists
            .iter()
            .map(|playlist| {
                let about = match playlist.track_count {
                    _ if !playlist.byline.is_empty() => playlist.byline.clone(),
                    Some(number) => songs_count(number),
                    None => String::new(),
                };
                self.card(playlist.album.clone(), about)
            })
            .collect()
    }

    /// Keeps what was found, and its songs as pages to play from.
    fn keep_found(&mut self, query: &str, found: SearchResults) {
        if self.found.len() >= SEARCHES && !self.found.contains_key(query) {
            self.found.clear();
        }
        let title = format!("{} «{query}»", say("Поиск", "Search"));
        let words: Vec<_> = found.lyrics.iter().map(|one| one.track.clone()).collect();
        for (page, tracks) in [(SONGS, &found.tracks), (WORDS, &words)] {
            self.keep_page(
                &format!("{page}{query}"),
                Opened::of_artist(&title, None, tracks),
            );
        }
        self.found.insert(query.to_owned(), found);
    }
}

impl Signed {
    fn shown_found(&self, query: &str) -> Option<Found> {
        let mut home = lock(&self.home);
        let found = home.found.get(query)?.clone();
        let more = [
            FoundKind::Artists,
            FoundKind::Albums,
            FoundKind::Playlists,
            FoundKind::Lyrics,
        ]
        .into_iter()
        .filter(|kind| {
            core_kind(*kind)
                .is_some_and(|kind| !matches!(found.more.cursor(kind), SearchCursor::Done))
        })
        .chain(found.has_more.then_some(FoundKind::Songs))
        .collect();
        Some(Found {
            songs_page: format!("{SONGS}{query}"),
            words_page: format!("{WORDS}{query}"),
            songs: found.tracks.iter().map(|track| self.song(track)).collect(),
            artists: home.found_artists(&found.artists, &found.artist_images),
            albums: home.found_albums(&found.albums, &found.album_kinds),
            playlists: home.found_playlists(&found.playlists),
            words: found
                .lyrics
                .iter()
                .map(|one| FoundWords {
                    song: self.song(&one.track),
                    text: one.text.clone(),
                })
                .collect(),
            more,
        })
    }

    /// Stops the search before, and gives the flag that stops this one.
    fn next_search(&self) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        if let Some(old) = lock(&self.searching).replace(stop.clone()) {
            old.store(true, Ordering::Release);
        }
        stop
    }
}

#[uniffi::export]
impl VkFast {
    /// What others search for now.
    pub async fn popular_searches(&self) -> Result<Vec<String>, Failure> {
        self.with_account("vk-search-popular", |signed| {
            signed.ask(|client, owner, canceled| client.search_popular(owner, canceled))
        })
        .await
    }

    /// How what is being typed may go on.
    pub async fn search_hints(&self, query: String) -> Result<Vec<String>, Failure> {
        self.with_account("vk-search-hints", move |signed| {
            signed.ask(|client, owner, canceled| client.search_hints(owner, &query, canceled))
        })
        .await
    }

    /// Searches for everything. The songs and the artists are worth showing
    /// before this is done: `Events::page_changed` tells of them with the id
    /// of the songs' page. A search begun after it ends this one.
    pub async fn search(&self, query: String) -> Result<Found, Failure> {
        let events = self.events.clone();
        self.with_account("vk-search", move |signed| {
            let query = query.trim();
            let stop = signed.next_search();
            let found = signed.ask(|client, owner, _| {
                client.search_with_preview(owner, query, 0, &stop, &|found| {
                    if !stop.load(Ordering::Acquire) {
                        lock(&signed.home).keep_found(query, found);
                        events.page_changed(format!("{SONGS}{query}"));
                    }
                })
            })?;
            lock(&signed.home).keep_found(query, found);
            signed.shown_found(query).ok_or(ApiError::Format)
        })
        .await
    }

    /// What a search has found so far.
    pub fn found(&self, query: String) -> Option<Found> {
        self.signed()?.shown_found(query.trim())
    }

    /// The next ones of a kind, as the listener gets to the end of them.
    pub async fn search_more(&self, query: String, kind: FoundKind) -> Result<Found, Failure> {
        self.with_account("vk-search-more", move |signed| {
            let query = query.trim();
            let kept = lock(&signed.home).found.get(query).cloned();
            let kept = kept.ok_or(ApiError::Format)?;
            let Some(kind) = core_kind(kind) else {
                let page = signed.ask(|client, owner, canceled| {
                    client.search(owner, query, kept.next_offset, canceled)
                })?;
                signed.more_songs(query, page);
                return signed.shown_found(query).ok_or(ApiError::Format);
            };
            let cursor = match kept.more.cursor(kind) {
                SearchCursor::Done => return signed.shown_found(query).ok_or(ApiError::Format),
                SearchCursor::Next(cursor) => Some(cursor.clone()),
                SearchCursor::Start => None,
            };
            let page = signed.ask(|client, owner, canceled| {
                client.search_more(
                    owner,
                    query,
                    kind,
                    kept.more.sections.clone(),
                    cursor.as_deref(),
                    canceled,
                )
            })?;
            let mut home = lock(&signed.home);
            if let Some(mut found) = home.found.remove(query) {
                found.extend_with(kind, page);
                home.keep_found(query, found);
            }
            drop(home);
            signed.shown_found(query).ok_or(ApiError::Format)
        })
        .await
    }
}

impl Signed {
    /// A list that plays from the search goes on with the new songs too.
    fn more_songs(&self, query: &str, page: SearchResults) {
        let mut home = lock(&self.home);
        let Some(mut found) = home.found.remove(query) else {
            return;
        };
        let known: std::collections::HashSet<_> =
            found.tracks.iter().map(|track| track.key()).collect();
        let new: Vec<_> = page
            .tracks
            .into_iter()
            .filter(|track| !known.contains(&track.key()))
            .collect();
        found.has_more = page.has_more && !new.is_empty();
        found.next_offset = page.next_offset;
        found.tracks.extend(new.iter().cloned());
        home.keep_found(query, found);
        drop(home);
        self.grow_list(&format!("{SONGS}{query}"), new, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        player::tests::{app, track},
        song::Place,
    };
    use vk_fast_core::vk::api::LyricsMatch;

    fn results(songs: std::ops::RangeInclusive<i64>) -> SearchResults {
        let artist = |id: &str| ArtistRef {
            id: id.into(),
            name: "Artist".into(),
        };
        let album = |id| AlbumRef {
            id,
            owner_id: -5,
            title: format!("Release {id}"),
            access_key: Some("synthetic".into()),
            cover_url: None,
        };
        SearchResults {
            tracks: songs.map(|id| track(5, id, None)).collect(),
            artists: vec![artist("12"), artist("")],
            artist_images: HashMap::from([("12".into(), "https://example.test/a.jpg".into())]),
            albums: vec![album(1), album(2)],
            album_kinds: HashMap::from([((-5, 2), Kind::Single)]),
            lyrics: vec![LyricsMatch {
                track: track(6, 1, None),
                text: "some words".into(),
            }],
            has_more: true,
            next_offset: 2,
            ..SearchResults::default()
        }
    }

    #[test]
    fn what_is_found_is_shown_and_plays() {
        let (app, signed) = app();
        lock(&signed.home).keep_found("words", results(1..=2));
        let found = app.found(" words ".into()).expect("the search");
        assert_eq!(found.artists.len(), 1, "one without an id leads nowhere");
        assert!(found.artists[0].cover_url.is_some());
        let about: Vec<_> = found.albums.iter().map(|card| &card.subtitle).collect();
        assert_eq!(about, ["Album", "Single"]);
        assert_eq!(found.words[0].text, "some words");
        assert!(found.more.contains(&FoundKind::Songs));
        app.play_from(found.songs_page.clone(), 0);
        assert_eq!(app.now().from_title, "Search «words»");
        // More of them join the list that plays, each once.
        signed.more_songs("words", results(2..=4));
        assert_eq!(app.upcoming(9).len(), 3);
        assert_eq!(app.found("words".into()).expect("it").songs.len(), 4);
        // Nothing new ends it.
        signed.more_songs("words", results(2..=4));
        let found = app.found("words".into()).expect("the search");
        assert!(!found.more.contains(&FoundKind::Songs));
        let place = Place::Page {
            id: found.words_page,
            song: "6_1".into(),
        };
        assert!(app.song_actions(place).is_some());
    }

    #[test]
    fn a_new_search_ends_the_one_before() {
        let (_app, signed) = app();
        let first = signed.next_search();
        let second = signed.next_search();
        assert!(first.load(Ordering::Acquire));
        assert!(!second.load(Ordering::Acquire));
    }
}
