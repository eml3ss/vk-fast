//! The listener's own music: what else it holds besides its songs, what played
//! lately, and lists of some of the songs only.
use vk_fast_core::{
    audio::{audio_cache::CacheKey, playback::PlaybackState, quality::Format},
    model::Track,
    storage::recent_cache,
    vk::api::{ApiError, CollectionKind, FollowedArtist, UserPlaylist},
};

use crate::{
    Failure, VkFast,
    account::{Signed, lock},
    home::{Card, Kept, LIBRARY, songs_count},
    player::song_id,
    say,
};

/// The id of the page of what played lately.
pub(crate) const RECENT: &str = "recent";
/// What a list of some of a page's songs plays from, after the page's id.
pub(crate) const PART: &str = "-part";

/// What the listener's music holds besides its songs.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Shelves {
    pub recent: Card,
    /// The covers of what played last.
    pub recent_covers: Vec<String>,
    pub playlists: Vec<Card>,
    pub albums: Vec<Card>,
    pub artists: Vec<Card>,
}

impl Kept {
    /// The listener's playlists and albums, each in VK's order.
    pub fn take_playlists(&mut self, playlists: Vec<UserPlaylist>) -> (Vec<Card>, Vec<Card>) {
        let (mut lists, mut albums) = (Vec::new(), Vec::new());
        self.editable.clear();
        for playlist in playlists {
            let album = playlist.kind == CollectionKind::Album;
            // VK may give someone else's playlist the listener's own id.
            let saved = playlist.original.is_some() && !playlist.can_add_tracks;
            let about = match (playlist.byline.is_empty(), playlist.track_count) {
                (false, _) if album || saved => playlist.byline,
                (_, Some(number)) => songs_count(number),
                _ => playlist.byline,
            };
            let own = playlist.can_add_tracks && !album;
            let card = self.card(playlist.album, about);
            if own {
                self.editable.push(card.clone());
            }
            if saved {
                self.saved.insert(card.id.clone());
            }
            if album { &mut albums } else { &mut lists }.push(card);
        }
        (lists, albums)
    }

    pub fn take_artists(&mut self, artists: Vec<FollowedArtist>) -> Vec<Card> {
        artists
            .into_iter()
            .map(|followed| {
                let card = Card {
                    id: format!("artist:{}", followed.artist.id),
                    title: followed.artist.name.clone(),
                    subtitle: String::new(),
                    cover_url: followed.image_url.clone(),
                };
                self.artists.insert(card.id.clone(), followed);
                card
            })
            .collect()
    }
}

/// Puts the track first, wherever it was.
fn note(recent: &mut Vec<Track>, track: Track) -> bool {
    if recent.first().is_some_and(|last| last.key() == track.key()) {
        return false;
    }
    recent.retain(|known| known.key() != track.key());
    recent.insert(0, track);
    recent.truncate(recent_cache::MAX_RECENT);
    true
}

impl Signed {
    /// Remembers what plays. Reads and writes a file: not for the screens'
    /// thread.
    pub fn note_recent(&self) {
        let now = self.conductor.now();
        if let (PlaybackState::Playing, Some(track)) = (now.state, now.track) {
            self.recent(|recent| {
                if note(recent, track) && !vk_fast_core::TESTING {
                    let _ = recent_cache::save(self.owner, recent);
                }
            });
        }
    }

    pub fn recent<T>(&self, act: impl FnOnce(&mut Vec<Track>) -> T) -> T {
        let mut recent = lock(&self.recent);
        act(recent.get_or_insert_with(|| {
            // A test does not read the user's history.
            if vk_fast_core::TESTING {
                Vec::new()
            } else {
                recent_cache::load(self.owner).unwrap_or_default()
            }
        }))
    }

    /// Whether all of the track is in the phone's memory.
    fn offline(&self, track: &Track) -> bool {
        let Some(cache) = &self.cache else {
            return false;
        };
        [Format::Flac, Format::Mp3, Format::Aac, Format::AacLow]
            .into_iter()
            .any(|format| {
                let key = CacheKey {
                    account_id: self.owner,
                    owner_id: track.owner_id,
                    track_id: track.id,
                    duration: track.duration,
                    format,
                };
                matches!(cache.media_complete(&key), Ok(Some(_)))
            })
    }
}

#[uniffi::export]
impl VkFast {
    pub async fn shelves(&self) -> Result<Shelves, Failure> {
        self.with_account("vk-shelves", |signed| {
            let playlists =
                signed.ask(|client, owner, canceled| client.playlists(owner, canceled))?;
            // The rest is worth showing without them.
            let artists = match signed
                .ask(|client, owner, canceled| client.followed_artists(owner, canceled))
            {
                Err(error) if crate::ends_sign_in(&error) => return Err(error),
                artists => artists.unwrap_or_default(),
            };
            let mut recent_covers: Vec<String> = Vec::new();
            signed.recent(|recent| {
                for cover in recent.iter().filter_map(|track| track.cover_url.clone()) {
                    if recent_covers.len() < 3 && !recent_covers.contains(&cover) {
                        recent_covers.push(cover);
                    }
                }
            });
            let mut kept = lock(&signed.home);
            let (playlists, albums) = kept.take_playlists(playlists);
            Ok(Shelves {
                recent: Card {
                    id: RECENT.into(),
                    title: say("Недавнее", "Recent"),
                    subtitle: String::new(),
                    cover_url: recent_covers.first().cloned(),
                },
                recent_covers,
                playlists,
                albums,
                artists: kept.take_artists(artists),
            })
        })
        .await
    }

    /// The ids of the listener's songs that play without the network.
    pub async fn offline_songs(&self) -> Result<Vec<String>, Failure> {
        self.with_account("vk-offline", |signed| {
            let tracks = lock(&signed.home)
                .page(LIBRARY)
                .map(|page| page.tracks.clone())
                .ok_or(ApiError::NoAlbum)?;
            Ok(tracks
                .iter()
                .filter(|track| signed.offline(track))
                .map(|track| song_id(track.key()))
                .collect())
        })
        .await
    }

    /// Plays these songs of an opened page, in this order: from the one at
    /// `start`, or shuffled from any.
    pub fn play_songs(&self, id: String, songs: Vec<String>, start: Option<u32>) {
        let Some(signed) = self.signed() else { return };
        let tracks = {
            let home = lock(&signed.home);
            let Some(page) = home.page(&id) else { return };
            let known: std::collections::HashMap<_, _> = page
                .tracks
                .iter()
                .map(|track| (song_id(track.key()), track))
                .collect();
            let picked = songs.iter().filter_map(|song| known.get(song));
            picked.map(|track| (*track).clone()).collect::<Vec<_>>()
        };
        if tracks.is_empty() {
            return;
        }
        let number = signed.claim();
        if start.is_none() {
            signed.conductor.set_shuffle(true);
        }
        let start = start.map(|start| start as usize);
        signed.play_list(number, &format!("{id}{PART}"), tracks, start, None, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::{app, page, track, wait};
    use vk_fast_core::model::{AlbumRef, ArtistRef};

    fn playlist(id: i64, kind: CollectionKind, original: Option<i64>) -> UserPlaylist {
        let album = |owner_id, id| AlbumRef {
            id,
            owner_id,
            title: format!("List {id}"),
            access_key: Some("synthetic".into()),
            cover_url: None,
        };
        UserPlaylist {
            album: album(7, id),
            kind,
            byline: "Someone".into(),
            original: original.map(|owner| album(owner, id)),
            subtitle: String::new(),
            track_count: Some(3),
            can_add_tracks: original.is_none(),
            release: Default::default(),
        }
    }

    #[test]
    fn playlists_and_albums_stand_apart_and_saved_ones_are_not_the_listeners() {
        let mut kept = Kept::default();
        let (lists, albums) = kept.take_playlists(vec![
            playlist(1, CollectionKind::Playlist, None),
            playlist(2, CollectionKind::Album, Some(9)),
            playlist(3, CollectionKind::Playlist, Some(9)),
        ]);
        let ids = |cards: &[Card]| cards.iter().map(|card| card.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&lists), ["playlist:7_1", "playlist:7_3"]);
        assert_eq!(ids(&albums), ["playlist:7_2"]);
        assert!(!kept.saved.contains("playlist:7_1"));
        assert!(kept.saved.contains("playlist:7_2") && kept.saved.contains("playlist:7_3"));
        assert_eq!(albums[0].subtitle, "Someone");
        assert_ne!(lists[0].subtitle, "Someone");
        assert_eq!(ids(&kept.editable), ["playlist:7_1"]);
    }

    #[test]
    fn an_artist_keeps_the_photo_and_the_name() {
        let mut kept = Kept::default();
        let cards = kept.take_artists(vec![FollowedArtist {
            artist: ArtistRef {
                id: "12".into(),
                name: "Artist".into(),
            },
            image_url: Some("https://example.test/a.jpg".into()),
        }]);
        assert_eq!(cards[0].id, "artist:12");
        assert!(kept.artists.contains_key("artist:12"));
    }

    #[test]
    fn what_plays_goes_first_in_the_history_once() {
        let mut recent = Vec::new();
        for id in [1, 2, 3, 1] {
            assert!(note(&mut recent, track(5, id, None)));
        }
        assert!(!note(&mut recent, track(5, 1, None)));
        let ids: Vec<_> = recent.iter().map(|track| track.id).collect();
        assert_eq!(ids, [1, 3, 2]);
        for id in 10..100 {
            note(&mut recent, track(5, id, None));
        }
        assert_eq!(recent.len(), recent_cache::MAX_RECENT);
    }

    #[test]
    fn some_of_the_songs_play_in_the_order_they_are_shown() {
        let (app, signed) = app();
        lock(&signed.home).keep_page(LIBRARY, page(1..=5));
        let songs = ["5_4", "5_9", "5_2", "5_1"].map(String::from).to_vec();
        app.play_songs(LIBRARY.into(), songs.clone(), Some(1));
        let now = app.now();
        assert_eq!(now.song.expect("the second of them").id, "5_2");
        assert!(!now.shuffle);
        assert_eq!(app.upcoming(9).len(), 1);
        // The rest of the library does not join them as it loads.
        signed.grow_list(LIBRARY, vec![track(5, 6, None)], false);
        assert_eq!(app.upcoming(9).len(), 1);
        app.play_songs(LIBRARY.into(), songs, None);
        assert!(app.now().shuffle);
        assert_eq!(app.upcoming(9).len(), 2);
    }

    #[test]
    fn a_song_added_or_taken_out_shows_in_the_library() {
        let (app, signed) = app();
        lock(&signed.home).keep_page(LIBRARY, page(1..=2));
        signed.library_changed(&track(6, 1, None), Some((7, 8)), (6, 1));
        let ids = |app: &VkFast| {
            let page = app.page(LIBRARY.into()).expect("the library");
            page.songs
                .into_iter()
                .map(|song| song.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&app), ["7_8", "5_1", "5_2"]);
        signed.library_changed(&track(6, 1, None), None, (7, 8));
        assert_eq!(ids(&app), ["5_1", "5_2"]);
        assert!(wait(app.offline_songs()).is_ok_and(|songs| songs.is_empty()));
    }
}
