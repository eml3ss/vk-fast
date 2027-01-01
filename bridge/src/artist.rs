//! An artist's page. VK gives it in parts: the photo and the popular songs at
//! once, the releases after them.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use vk_fast_core::{
    model::{ArtistRef, Track, valid_artist_id},
    vk::{
        api::{ApiError, ArtistPage, FollowedArtist},
        artist_releases::{Kind, Release},
        tokens,
    },
};

use crate::{
    Events, Failure, VkFast,
    account::{Signed, lock},
    home::{Card, Kept, LIBRARY, Opened, songs_count},
    player::Song,
    say,
};

/// The page of all popular songs of the artist with the id after this.
const POPULAR: &str = "popular:";
/// The page of the listener's own songs by the artist.
const LIKED: &str = "liked:";
/// Popular songs on the artist's page itself.
const SHOWN: usize = 12;
/// Artists' pages remembered at once.
const ARTISTS: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub photo_url: Option<String>,
    /// The first popular ones; the page `id` plays from them.
    pub songs: Vec<Song>,
    /// Opens all of the popular ones, if there are more.
    pub popular: Option<Card>,
    /// Opens the listener's own songs by the artist.
    pub liked: Option<Card>,
    pub latest: Vec<Card>,
    pub albums: Vec<Card>,
    pub singles: Vec<Card>,
    /// Someone else's releases.
    pub featuring: Vec<Card>,
    pub related: Vec<Card>,
    /// The id of VK's mix by the artist.
    pub mix: Option<String>,
    pub link: Option<String>,
    /// Releases are still on their way: `Events::page_changed` tells when.
    pub pending: bool,
    /// Why some of them did not come.
    pub problem: Option<String>,
}

/// Whether the song is by the artist: by VK's id, or by the name where VK
/// gave no more.
fn is_by(track: &Track, artist: &ArtistRef) -> bool {
    if track.artists.is_empty() {
        return track.artist.trim().to_lowercase() == artist.name.trim().to_lowercase();
    }
    track
        .artists
        .iter()
        .any(|one| !one.id.is_empty() && one.id == artist.id)
}

impl Kept {
    /// The listener's own songs by the artist, of those loaded already.
    fn liked_by(&self, artist: &ArtistRef) -> Vec<Track> {
        let tracks = self.page(LIBRARY).map(|page| page.tracks.iter());
        let tracks = tracks.into_iter().flatten();
        tracks
            .filter(|track| is_by(track, artist))
            .cloned()
            .collect()
    }

    pub fn artist_card(&mut self, artist: ArtistRef, image_url: Option<String>) -> Card {
        let card = Card {
            id: format!("artist:{}", artist.id),
            title: artist.name.clone(),
            subtitle: String::new(),
            cover_url: image_url.clone(),
        };
        let known = self
            .artists
            .entry(card.id.clone())
            .or_insert(FollowedArtist {
                artist,
                image_url: None,
            });
        known.image_url = image_url.or(known.image_url.take());
        card
    }

    fn keep_artist(&mut self, id: &str, page: ArtistPage) {
        if self.artist_pages.len() >= ARTISTS && !self.artist_pages.contains_key(id) {
            self.artist_pages.clear();
        }
        self.keep_page(
            id,
            Opened::of_artist(&page.artist.name, page.image_url.clone(), &page.tracks),
        );
        self.artist_pages.insert(id.to_owned(), page);
    }

    fn releases(&mut self, releases: &[Release], featuring: bool) -> Vec<Card> {
        let language = tokens::language();
        let cards = releases.iter().map(|release| {
            let about = if featuring {
                release.featuring_caption(language)
            } else {
                release.caption(language)
            };
            self.card(release.album.clone(), about)
        });
        cards.collect()
    }

    /// What the screen shows of a kept page.
    fn artist(&mut self, id: &str, song: impl Fn(&Track) -> Song) -> Option<Artist> {
        let page = self.artist_pages.get(id)?.clone();
        let real = valid_artist_id(&page.artist.id).then(|| page.artist.clone());
        let photo = page.image_url.clone();
        let (singles, albums): (Vec<_>, Vec<_>) = page
            .discography
            .iter()
            .cloned()
            .partition(|release| matches!(release.kind, Kind::Single | Kind::Ep));
        let liked = self.liked_by(&page.artist);
        let card = |kind: &str, title: String, subtitle: String| {
            real.as_ref().map(|artist| Card {
                id: format!("{kind}{}", artist.id),
                title,
                subtitle,
                cover_url: photo.clone(),
            })
        };
        let all_shown =
            page.tracks.len() <= SHOWN && page.popular_source.is_complete(page.tracks.len());
        let popular = if all_shown || page.tracks.is_empty() {
            None
        } else {
            card(
                POPULAR,
                say("Популярное", "Popular"),
                page.artist.name.clone(),
            )
        };
        let liked = if liked.is_empty() {
            None
        } else {
            card(
                LIKED,
                say("Вам понравилось", "You liked"),
                songs_count(liked.len()),
            )
        };
        if let Some(artist) = &real {
            // The two lists find the name and the photo by it.
            self.artist_card(artist.clone(), photo.clone());
        }
        Some(Artist {
            id: id.to_owned(),
            name: page.artist.name.clone(),
            photo_url: photo,
            songs: page.tracks.iter().take(SHOWN).map(song).collect(),
            popular,
            liked,
            latest: self.releases(&page.latest_releases, false),
            albums: self.releases(&albums, false),
            singles: self.releases(&singles, false),
            featuring: self.releases(&page.featuring, true),
            related: page
                .related
                .into_iter()
                .filter(|related| valid_artist_id(&related.artist.id))
                .map(|related| self.artist_card(related.artist, related.image_url))
                .collect(),
            mix: real.as_ref().map(|artist| self.artist_mix(artist)),
            link: real.map(|artist| format!("https://vk.ru/artist/{}", artist.id)),
            pending: page.releases_pending,
            problem: page
                .releases_error
                .map(|error| error.localized(tokens::language())),
        })
    }
}

impl Signed {
    fn shown_artist(&self, id: &str) -> Option<Artist> {
        lock(&self.home).artist(id, |track| self.song(track))
    }

    /// The artist behind a page's id, under VK's own id once it is known.
    fn artist_ref(&self, id: &str) -> Result<FollowedArtist, ApiError> {
        let home = lock(&self.home);
        let known = home.artists.get(id).cloned().ok_or(ApiError::NoAlbum)?;
        Ok(match home.artist_pages.get(id) {
            Some(page) if !page.artist.id.is_empty() => FollowedArtist {
                artist: page.artist.clone(),
                image_url: page.image_url.clone().or(known.image_url),
            },
            _ => known,
        })
    }

    /// The lists an artist's page leads to. `None`: the id is of another one.
    pub fn artist_list(
        &self,
        id: &str,
        events: &Arc<dyn Events>,
    ) -> Option<Result<Opened, ApiError>> {
        if let Some(artist) = id.strip_prefix(LIKED) {
            return Some(self.artist_ref(&format!("artist:{artist}")).map(|known| {
                let tracks = lock(&self.home).liked_by(&known.artist);
                let title = say("Вам понравилось", "You liked");
                Opened::of_artist(&title, known.image_url, &tracks).about(&known.artist.name)
            }));
        }
        let artist = id.strip_prefix(POPULAR)?;
        Some(self.popular(id, &format!("artist:{artist}"), events))
    }

    fn popular(
        &self,
        id: &str,
        artist: &str,
        events: &Arc<dyn Events>,
    ) -> Result<Opened, ApiError> {
        let known = self.artist_ref(artist)?;
        let kept = lock(&self.home).artist_pages.get(artist).cloned();
        let page = match kept {
            Some(page) => page,
            None => self.ask(|client, owner, canceled| {
                client.artist_start(owner, &known.artist, canceled)
            })?,
        };
        let opened = |tracks: &[Track], more: bool| {
            let title = say("Популярное", "Popular");
            let mut opened = Opened::of_artist(&title, known.image_url.clone(), tracks)
                .about(&known.artist.name);
            opened.more = more;
            opened
        };
        let tracks = self.ask(|client, owner, canceled| {
            client.artist_popular_tracks_progressive(
                owner,
                &page.artist,
                &page.popular_source,
                page.tracks.clone(),
                false,
                canceled,
                |so_far| {
                    lock(&self.home).keep_page(id, opened(&so_far, true));
                    events.page_changed(id.to_owned());
                },
            )
        })?;
        Ok(opened(&tracks, false))
    }
}

#[uniffi::export]
impl VkFast {
    /// Opens an artist's page. It is worth showing before this is done:
    /// `Events::page_changed` tells when there is more of it.
    pub async fn open_artist(&self, id: String) -> Result<Artist, Failure> {
        let events = self.events.clone();
        self.with_account("vk-artist", move |signed| {
            let known = signed.artist_ref(&id)?;
            let stop = Arc::new(AtomicBool::new(false));
            lock(&signed.artists_loading).insert(id.clone(), stop.clone());
            let keep = |mut page: ArtistPage| {
                if page.artist.name.trim().is_empty() {
                    page.artist.name = known.artist.name.clone();
                }
                page.image_url = page.image_url.or(known.image_url.clone());
                lock(&signed.home).keep_artist(&id, page);
            };
            let page = signed.ask(|client, owner, _| {
                client.artist_page_progressive(owner, &known.artist, &stop, |page| {
                    keep(page);
                    events.page_changed(id.clone());
                })
            });
            {
                let mut loading = lock(&signed.artists_loading);
                if loading
                    .get(&id)
                    .is_some_and(|known| Arc::ptr_eq(known, &stop))
                {
                    loading.remove(&id);
                }
            }
            keep(page?);
            signed.shown_artist(&id).ok_or(ApiError::NoAlbum)
        })
        .await
    }

    /// An opened artist's page as it is now.
    pub fn artist(&self, id: String) -> Option<Artist> {
        self.signed()?.shown_artist(&id)
    }

    /// The page is left: VK is not asked for the rest of it.
    pub fn close_artist(&self, id: String) {
        if let Some(signed) = self.signed()
            && let Some(stop) = lock(&signed.artists_loading).remove(&id)
        {
            stop.store(true, Ordering::Release);
        }
    }

    pub async fn artist_followed(&self, id: String) -> Result<bool, Failure> {
        self.with_account("vk-artist-followed", move |signed| {
            let artist = signed.artist_ref(&id)?.artist;
            if let Some(followed) = signed.client.artist_followed(signed.owner, &artist) {
                return Ok(followed);
            }
            // VK's list of them tells it about every artist at once.
            signed.ask(|client, owner, canceled| client.followed_artists(owner, canceled))?;
            let followed = signed.client.artist_followed(signed.owner, &artist);
            Ok(followed.unwrap_or(false))
        })
        .await
    }

    pub async fn follow_artist(&self, id: String, follow: bool) -> Result<(), Failure> {
        self.with_account("vk-artist-follow", move |signed| {
            let artist = signed.artist_ref(&id)?.artist;
            signed.ask(|client, owner, canceled| {
                client.set_artist_follow(owner, &artist, follow, canceled)
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::{app, track, wait};
    use vk_fast_core::{model::AlbumRef, vk::api::RelatedArtist};

    fn artist(id: &str, name: &str) -> ArtistRef {
        ArtistRef {
            id: id.into(),
            name: name.into(),
        }
    }

    fn release(id: i64, kind: Kind) -> Release {
        Release {
            album: AlbumRef {
                id,
                owner_id: -5,
                title: format!("Release {id}"),
                access_key: Some("synthetic".into()),
                cover_url: None,
            },
            kind,
            year: Some(2020),
            artists: Some("Someone".into()),
        }
    }

    fn kept_page(songs: i64) -> ArtistPage {
        ArtistPage {
            artist: artist("12", "Artist"),
            image_url: Some("https://example.test/a.jpg".into()),
            tracks: (1..=songs).map(|id| track(5, id, None)).collect(),
            popular_source: Default::default(),
            latest_releases: vec![release(1, Kind::Single)],
            discography: vec![
                release(1, Kind::Single),
                release(2, Kind::Unknown),
                release(3, Kind::Ep),
                release(4, Kind::Album),
            ],
            releases_error: None,
            releases_pending: true,
            related: vec![RelatedArtist {
                artist: artist("13", "Other"),
                image_url: None,
            }],
            featuring: vec![release(9, Kind::Album)],
        }
    }

    #[test]
    fn a_page_sorts_the_releases_and_leads_to_more() {
        let (app, signed) = app();
        lock(&signed.home).keep_artist("artist:12", kept_page(20));
        let shown = app.artist("artist:12".into()).expect("the page");
        let ids = |cards: &[Card]| cards.iter().map(|card| card.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&shown.albums), ["playlist:-5_2", "playlist:-5_4"]);
        assert_eq!(ids(&shown.singles), ["playlist:-5_1", "playlist:-5_3"]);
        assert_eq!(shown.featuring[0].subtitle, "2020 · Someone");
        assert_eq!(ids(&shown.related), ["artist:13"]);
        assert_eq!(shown.songs.len(), SHOWN);
        assert_eq!(shown.popular.expect("more songs").id, "popular:12");
        assert_eq!(shown.mix.as_deref(), Some("artist-mix:12"));
        assert_eq!(shown.link.as_deref(), Some("https://vk.ru/artist/12"));
        assert!(shown.pending);
        assert!(lock(&signed.home).mix("artist-mix:12").is_some());
        // The songs play from the page, and the next ones are those not shown.
        app.play_from("artist:12".into(), 1);
        assert_eq!(app.now().from_title, "Artist");
        assert_eq!(app.upcoming(99).len(), 18);
    }

    #[test]
    fn the_listeners_songs_by_an_artist_are_found_in_the_library() {
        let (app, signed) = app();
        let by = |id: i64, artists: Vec<ArtistRef>| Track {
            artists,
            ..track(7, id, None)
        };
        let mut library = vec![
            by(1, vec![artist("12", "Artist")]),
            by(2, vec![artist("13", "Artist")]),
            by(3, Vec::new()),
        ];
        library.push(Track {
            artist: "Another".into(),
            ..by(4, Vec::new())
        });
        {
            let mut home = lock(&signed.home);
            home.keep_page(LIBRARY, Opened::named("Mine", library));
            home.keep_artist("artist:12", kept_page(1));
        }
        let liked = app.artist("artist:12".into()).and_then(|page| page.liked);
        let liked = liked.expect("two of them");
        assert_eq!(
            (liked.id.as_str(), liked.subtitle.as_str()),
            ("liked:12", "2 tracks")
        );
        let page = wait(app.open_page(liked.id)).expect("no question to VK");
        let ids: Vec<_> = page.songs.into_iter().map(|song| song.id).collect();
        assert_eq!(ids, ["7_1", "7_3"]);
    }

    #[test]
    fn a_left_page_stops_loading() {
        let (app, signed) = app();
        let stop = Arc::new(AtomicBool::new(false));
        lock(&signed.artists_loading).insert("artist:12".into(), stop.clone());
        app.close_artist("artist:13".into());
        assert!(!stop.load(Ordering::Acquire));
        app.close_artist("artist:12".into());
        assert!(stop.load(Ordering::Acquire));
    }
}
