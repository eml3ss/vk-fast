//! What can be done with one track: the rows behind its three dots. The track
//! is held from the moment its menu opens, whatever plays or loads meanwhile.
use std::{collections::HashSet, sync::atomic::AtomicBool};

use vk_fast_core::{
    audio::{
        audio_cache::CacheKey,
        downloads::{self, Save},
        media_decoder::Cancellation,
        play_order::TrackKey,
        quality::{self, Format},
    },
    diagnostics,
    model::{ArtistRef, Track, valid_artist_id},
    vk::api::{ApiError, FollowedArtist},
};

use crate::{
    Failure, VkFast,
    account::{Signed, lock},
    home::Card,
    other,
    player::{MixSource, Song, song_id},
    say,
};

/// Menus remembered at once: one is open at a time.
const HELD: usize = 32;

/// Where the track is that a menu is opened for.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Place {
    Playing,
    /// At `index` of `upcoming`.
    Coming {
        index: u32,
    },
    /// On an opened page.
    Page {
        id: String,
        song: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SongActions {
    pub song: Song,
    /// Their pages open by these cards.
    pub artists: Vec<Card>,
    /// What its album is called, where VK has told.
    pub album: Option<String>,
    pub disliked: bool,
    /// Added to the queue by hand: what `remove_upcoming` takes.
    pub added: Option<u64>,
    /// It stands in a playlist the listener may change: that page's id.
    pub own_page: Option<String>,
    /// "Artist — Title".
    pub details: String,
    /// What to search for to find it: its first artist and the title.
    pub find: String,
}

/// Everyone of the track once; only a name when VK gave no more.
fn artists(track: &Track) -> Vec<ArtistRef> {
    let mut seen = HashSet::new();
    let artists: Vec<_> = track
        .artists
        .iter()
        .filter(|artist| !artist.name.trim().is_empty())
        .filter(|artist| artist.id.is_empty() || valid_artist_id(&artist.id))
        .filter(|artist| seen.insert((artist.id.clone(), artist.name.to_lowercase())))
        .cloned()
        .collect();
    if artists.is_empty() && !track.artist.trim().is_empty() {
        return vec![ArtistRef {
            id: String::new(),
            name: track.artist.clone(),
        }];
    }
    artists
}

fn details(track: &Track) -> String {
    let (artist, title) = (track.artist.trim(), track.display_title());
    match (artist, title.trim()) {
        ("", title) => title.to_owned(),
        (artist, title) => format!("{artist} — {title}"),
    }
}

fn find(artists: &[ArtistRef], track: &Track) -> String {
    let artist = artists.first().map_or("", |artist| artist.name.as_str());
    let words = format!("{artist} {}", track.display_title());
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The track VK's own pages and mixes go by.
fn public_key(track: &Track) -> TrackKey {
    track
        .release_key
        .filter(|key| key.0 != 0 && key.1 > 0)
        .unwrap_or(track.key())
}

impl Signed {
    fn hold(&self, track: &Track) -> String {
        let id = song_id(track.key());
        let mut held = lock(&self.held);
        if held.len() >= HELD {
            held.clear();
        }
        held.insert(id.clone(), track.clone());
        id
    }

    fn held(&self, song: &str) -> Option<Track> {
        lock(&self.held).get(song).cloned()
    }

    fn held_track(&self, song: &str) -> Result<Track, ApiError> {
        self.held(song).ok_or(ApiError::NoStream)
    }

    fn actions(&self, place: &Place) -> Option<SongActions> {
        let mut added = None;
        let mut own_page = None;
        let track = match place {
            Place::Playing => self.conductor.now().track?,
            Place::Coming { index } => {
                let next = self.conductor.upcoming();
                let next = next.into_iter().nth(*index as usize)?;
                added = next.added;
                next.track
            }
            Place::Page { id, song } => {
                let home = lock(&self.home);
                if home.editable.iter().any(|card| card.id == *id) {
                    own_page = Some(id.clone());
                }
                home.track(id, song)?
            }
        };
        self.hold(&track);
        let song = self.song(&track);
        let mut home = lock(&self.home);
        let artists = artists(&track);
        let find = find(&artists, &track);
        let artists = artists
            .into_iter()
            .map(|artist| {
                let id = if artist.id.is_empty() {
                    format!("artist-name:{}", artist.name)
                } else {
                    format!("artist:{}", artist.id)
                };
                let known = home.artists.entry(id.clone()).or_insert(FollowedArtist {
                    artist,
                    image_url: None,
                });
                Card {
                    id,
                    title: known.artist.name.clone(),
                    subtitle: String::new(),
                    cover_url: known.image_url.clone(),
                }
            })
            .collect();
        drop(home);
        Some(SongActions {
            song,
            artists,
            album: track
                .album
                .as_ref()
                .filter(|album| album.id > 0 && !album.title.trim().is_empty())
                .map(|album| album.title.clone()),
            disliked: lock(&self.likes).disliked.contains(&track.key()),
            added,
            own_page,
            details: details(&track),
            find,
        })
    }

    /// Saves the track where the Files application shows it.
    fn download(&self, track: &Track, cover: Option<Vec<u8>>) -> bool {
        // Without an answer a file in the cache still will do.
        let _ = self.ask(|_, _, _| Ok(()));
        let title = track.display_title();
        let album = track.album.as_ref().map(|album| album.title.as_str());
        let saved = Save {
            cache: self.cache.as_ref(),
            key: CacheKey {
                account_id: self.owner,
                owner_id: track.owner_id,
                track_id: track.id,
                duration: track.duration,
                format: Format::Mp3,
            },
            quality: quality::current().saved(),
            client: Some(&self.client),
            own_url: None,
            dir: &downloads::default_dir(),
            artist: &track.artist,
            title: &title,
            album: album.filter(|album| !album.trim().is_empty()),
        }
        .run(
            || {
                cover
                    .filter(|bytes| !downloads::vk_placeholder(bytes))
                    .and_then(downloads::tag_cover)
            },
            &Cancellation::default(),
        );
        self.save_tokens();
        diagnostics::event("download", if saved.is_ok() { "saved" } else { "failed" });
        saved.is_ok()
    }
}

#[uniffi::export]
impl VkFast {
    /// What the menu of a track offers, and the track for the calls below,
    /// which take its `song.id`.
    pub fn song_actions(&self, place: Place) -> Option<SongActions> {
        self.signed()?.actions(&place)
    }

    /// Plays the song after the playing one, or after everything else. One
    /// `added` by hand before moves there.
    pub fn queue_song(&self, song: String, last: bool, added: Option<u64>) {
        self.on_player(|signed| {
            let Some(track) = signed.held(&song) else {
                return;
            };
            if let Some(added) = added {
                signed.conductor.remove(added);
            }
            if last {
                signed.conductor.play_last(track);
            } else {
                signed.conductor.play_next(track);
            }
        });
    }

    /// Adds the song to the listener's music, or takes it out.
    pub async fn like_song(&self, song: String) -> Result<(), Failure> {
        match self.signed().and_then(|signed| signed.held(&song)) {
            Some(track) => self.like(track).await,
            None => Ok(()),
        }
    }

    /// Tells VK that its mixes should do without such songs. A playing one
    /// is skipped.
    pub async fn dislike_song(&self, song: String, dislike: bool) -> Result<(), Failure> {
        self.with_account("vk-dislike", move |signed| {
            let key = signed.held_track(&song)?.key();
            signed
                .ask(|client, owner, canceled| client.set_dislike(owner, key, dislike, canceled))?;
            let mut likes = lock(&signed.likes);
            if dislike {
                likes.disliked.insert(key);
            } else {
                likes.disliked.remove(&key);
            }
            drop(likes);
            let playing = signed.conductor.now().track;
            if dislike && playing.is_some_and(|track| track.key() == key) {
                signed.conductor.next();
            }
            Ok(())
        })
        .await
    }

    /// The playlists the listener may add to.
    pub async fn own_playlists(&self) -> Result<Vec<Card>, Failure> {
        self.with_account("vk-own-playlists", |signed| {
            let playlists =
                signed.ask(|client, owner, canceled| client.playlists(owner, canceled))?;
            let mut home = lock(&signed.home);
            home.take_playlists(playlists);
            Ok(home.editable.clone())
        })
        .await
    }

    pub async fn add_to_playlist(&self, song: String, playlist: String) -> Result<(), Failure> {
        self.with_account("vk-playlist-add", move |signed| {
            let key = signed.held_track(&song)?.key();
            let target = {
                let home = lock(&signed.home);
                let own = home.editable.iter().any(|card| card.id == playlist);
                home.playlist(&playlist)
                    .filter(|_| own)
                    .ok_or(ApiError::Rejected)?
            };
            signed
                .ask(|client, owner, canceled| {
                    client.add_to_playlist(owner, &target, key, canceled)
                })
                .map(|_| ())
        })
        .await
    }

    /// Takes the song out of a playlist the listener may change.
    pub async fn remove_from_playlist(
        &self,
        song: String,
        playlist: String,
    ) -> Result<(), Failure> {
        let events = self.events.clone();
        self.with_account("vk-playlist-remove", move |signed| {
            let key = signed.held_track(&song)?.key();
            let target = {
                let home = lock(&signed.home);
                let own = home.editable.iter().any(|card| card.id == playlist);
                home.playlist(&playlist)
                    .filter(|_| own)
                    .ok_or(ApiError::Rejected)?
            };
            signed.ask(|client, owner, canceled| {
                client.remove_from_playlist(owner, &target, key, canceled)
            })?;
            lock(&signed.home).drop_track(&playlist, key);
            events.page_changed(playlist);
            Ok(())
        })
        .await
    }

    /// Plays VK's mix by the song.
    pub async fn play_song_mix(&self, song: String) -> Result<(), Failure> {
        self.with_account("vk-mix-start", move |signed| {
            let track = signed.held_track(&song)?;
            let key = public_key(&track);
            let id = format!("track-mix:{}", song_id(key));
            let title = track.display_title().into_owned();
            let title = format!("{} «{title}»", say("Микс по", "Mix by"));
            lock(&signed.home).name(&id, title);
            signed.start_mix(&id, MixSource::Track(vec![key]))
        })
        .await
    }

    /// The card that opens the song's album; none when it has no album.
    pub async fn song_album(&self, song: String) -> Result<Option<Card>, Failure> {
        self.with_account("vk-song-album", move |signed| {
            let track = signed.held_track(&song)?;
            let album = match track.album.clone().filter(|album| album.id > 0) {
                Some(album) => Some(album),
                // An older copy of the track may not know it.
                None => signed
                    .ask(|client, owner, canceled| {
                        client.track_metadata(owner, track.key(), canceled)
                    })?
                    .album
                    .filter(|album| album.id > 0),
            };
            let Some(album) = album else {
                return Ok(None);
            };
            let mut card = lock(&signed.home).card(album, track.artist.clone());
            card.cover_url = card.cover_url.or(track.cover_url);
            Ok(Some(card))
        })
        .await
    }

    /// The address to share the song by, as VK makes it.
    pub fn song_link(&self, song: String) -> Option<String> {
        let signed = self.signed()?;
        let key = public_key(&signed.held(&song)?);
        let id = song_id(key);
        Some(match signed.client.track_access_key(key) {
            Some(access) => format!("https://vk.ru/audio{id}_{access}"),
            None => format!("https://vk.ru/audio{id}"),
        })
    }

    /// The best picture for the song's file.
    pub async fn song_cover(&self, song: String) -> Result<Option<String>, Failure> {
        self.with_account("vk-song-cover", move |signed| {
            let track = signed.held_track(&song)?;
            let album = track.album.as_ref().filter(|album| album.id > 0);
            let largest = album.and_then(|album| {
                signed
                    .ask(|client, owner, _| {
                        Ok(client.album_cover(owner, album, &AtomicBool::new(false)))
                    })
                    .ok()
                    .flatten()
            });
            Ok(largest
                .or_else(|| album.and_then(|album| album.cover_url.clone()))
                .or(track.cover_url.clone()))
        })
        .await
    }

    /// Saves the song with its names and this cover in the application's
    /// folder of the Files application.
    pub async fn download_song(&self, song: String, cover: Option<Vec<u8>>) -> Result<(), Failure> {
        let saved = self
            .with_account("vk-download", move |signed| {
                let track = signed.held_track(&song)?;
                Ok(signed.download(&track, cover))
            })
            .await?;
        if saved {
            Ok(())
        } else {
            Err(other(
                "Не удалось скачать трек.",
                "The track could not be downloaded.",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::{app, page, track, wait};

    fn on_page(id: &str, song: &str) -> Place {
        Place::Page {
            id: id.into(),
            song: song.into(),
        }
    }

    #[test]
    fn a_menu_keeps_its_song_whatever_plays_next() {
        let (app, signed) = app();
        lock(&signed.home).keep_page("page", page(1..=3));
        app.play_from("page".into(), 0);
        let menu = app.song_actions(Place::Playing).expect("the playing one");
        assert_eq!(menu.song.id, "5_1");
        assert_eq!(menu.details, "Artist — Title Live");
        assert_eq!(menu.find, "Artist Title Live");
        app.jump(1);
        assert_eq!(app.now().song.expect("the last").id, "5_3");
        app.queue_song(menu.song.id, false, None);
        assert_eq!(app.upcoming(9)[0].song.id, "5_1");
        assert_eq!(app.song_actions(on_page("page", "5_9")), None);
        assert_eq!(app.song_actions(Place::Coming { index: 9 }), None);
    }

    #[test]
    fn a_song_is_put_next_or_last_and_an_added_one_moves() {
        let (app, signed) = app();
        lock(&signed.home).keep_page("page", page(1..=3));
        lock(&signed.home).keep_page("other", page(8..=9));
        app.play_from("page".into(), 0);
        let ids = || {
            let next = app.upcoming(9).into_iter().map(|next| next.song.id);
            next.collect::<Vec<_>>()
        };
        for (song, last) in [("5_8", false), ("5_9", true)] {
            let menu = app.song_actions(on_page("other", song)).expect("a menu");
            app.queue_song(menu.song.id, last, menu.added);
        }
        assert_eq!(ids(), ["5_8", "5_2", "5_3", "5_9"]);
        let menu = app
            .song_actions(Place::Coming { index: 0 })
            .expect("a menu");
        assert!(menu.added.is_some());
        app.queue_song(menu.song.id, true, menu.added);
        assert_eq!(ids(), ["5_2", "5_3", "5_9", "5_8"], "it moved");
    }

    #[test]
    fn everyone_of_a_song_has_a_page_once() {
        let (app, signed) = app();
        let artist = |id: &str, name: &str| ArtistRef {
            id: id.into(),
            name: name.into(),
        };
        let mut song = track(5, 1, None);
        song.artists = vec![
            artist("12", "First"),
            artist("12", "First"),
            artist("", "Second"),
            artist("", " "),
        ];
        song.album = Some(vk_fast_core::model::AlbumRef {
            id: 4,
            owner_id: -5,
            title: "Release".into(),
            access_key: None,
            cover_url: None,
        });
        let named = track(5, 2, None);
        lock(&signed.home).keep_page(
            "page",
            crate::home::Opened::named("Page", vec![song, named]),
        );
        let ids = |song| -> Vec<String> {
            let menu = app.song_actions(on_page("page", song)).expect("a menu");
            menu.artists.into_iter().map(|card| card.id).collect()
        };
        assert_eq!(ids("5_1"), ["artist:12", "artist-name:Second"]);
        assert_eq!(ids("5_2"), ["artist-name:Artist"]);
        let album = |song| {
            app.song_actions(on_page("page", song))
                .expect("a menu")
                .album
        };
        assert_eq!(album("5_1").as_deref(), Some("Release"));
        assert_eq!(album("5_2"), None);
        // Of several artists the first is enough to find it by.
        let menu = app.song_actions(on_page("page", "5_1")).expect("a menu");
        assert_eq!(menu.find, "First Title Live");
    }

    #[test]
    fn only_a_playlist_of_the_listeners_lets_songs_go() {
        let (app, signed) = app();
        let card = Card {
            id: "playlist:7_1".into(),
            ..Card::default()
        };
        {
            let mut home = lock(&signed.home);
            home.keep_page("playlist:7_1", page(1..=1));
            home.keep_page("playlist:9_1", page(1..=1));
            home.editable.push(card);
        }
        let own = |page| app.song_actions(on_page(page, "5_1")).expect("a menu");
        assert_eq!(
            own("playlist:7_1").own_page.as_deref(),
            Some("playlist:7_1")
        );
        assert_eq!(own("playlist:9_1").own_page, None);
        let refused = wait(app.remove_from_playlist("5_1".into(), "playlist:9_1".into()));
        assert!(refused.is_err());
        assert!(wait(app.add_to_playlist("5_1".into(), "playlist:9_1".into())).is_err());
    }

    #[test]
    fn a_link_names_the_song_as_its_page_does() {
        let (app, signed) = app();
        let mut song = track(5, 1, None);
        song.release_key = Some((-8, 91));
        lock(&signed.home).keep_page("page", crate::home::Opened::named("Page", vec![song]));
        app.song_actions(on_page("page", "5_1"));
        assert_eq!(
            app.song_link("5_1".into()).as_deref(),
            Some("https://vk.ru/audio-8_91")
        );
        assert_eq!(app.song_link("5_2".into()), None);
    }
}
