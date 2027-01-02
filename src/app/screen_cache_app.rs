//! Shows the last Home and library sidebar at once on startup, then lets the
//! regular VK requests replace them. Reads and writes stay off the UI thread.
use super::*;
use crate::storage::screen_cache::{self, Card, Friend, SidebarArtist, SidebarItem, Tile};
use crate::vk::api::{
    CatalogMix, CollectionKind, ExploreBlock, ExploreCard, ExploreItems, ExploreLook,
    ExploreTarget, FollowedArtist, FriendPlaylist, MixTile,
};

pub(super) type Snapshot = (
    Option<screen_cache::Home>,
    Option<screen_cache::Library>,
    Option<screen_cache::PlaylistDates>,
    Option<screen_cache::AlbumNames>,
    Option<screen_cache::Explore>,
);

/// Reads `owner`'s saved screens; off the UI thread.
pub(super) fn read_saved_screens(owner: i64) -> Snapshot {
    (
        screen_cache::load_home(owner).ok().flatten(),
        screen_cache::load_library(owner).ok().flatten(),
        screen_cache::load_playlist_dates(owner).ok().flatten(),
        screen_cache::load_album_names(owner).ok().flatten(),
        screen_cache::load_explore(owner).ok().flatten(),
    )
}

/// What a saved screen keeps of a track.
pub(super) fn saved_track(track: &Track) -> screen_cache::FriendTrack {
    screen_cache::FriendTrack {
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
        album: track.album.as_ref().map(|album| screen_cache::Playlist {
            owner_id: album.owner_id,
            playlist_id: album.id,
            title: album.title.clone(),
            cover_url: album.cover_url.clone(),
        }),
    }
}

/// A track from the snapshot: what is shown of it and no link; VK's fresh
/// answer replaces it.
pub(super) fn friend_track(track: screen_cache::FriendTrack) -> Track {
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

pub(super) fn tile(tile: &MixTile) -> Tile {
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

pub(super) fn mix_tile(tile: Tile) -> MixTile {
    MixTile {
        id: tile.id,
        title: tile.title,
        image_url: tile
            .image_url
            .and_then(|url| crate::model::valid_cover_url(&url)),
        mix: match tile.entity_id {
            Some(entity_id) => CatalogMix::Artist { entity_id },
            None => CatalogMix::Common {
                options: tile.options,
            },
        },
    }
}

fn editorial_row(block: &ExploreBlock) -> Option<screen_cache::Row> {
    let ExploreItems::Cards(_, cards) = &block.items else {
        return None;
    };
    Some(screen_cache::Row {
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

fn editorial_block(row: screen_cache::Row) -> ExploreBlock {
    let cards = row.cards.into_iter().map(|card| {
        let image_url = card
            .cover_url
            .and_then(|url| crate::model::valid_cover_url(&url));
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
        id: crate::vk::api::EDITORIAL_ID.into(),
        title: row.title,
        subtitle: String::new(),
        all: None,
        list: false,
        items: ExploreItems::Cards(ExploreLook::Cover, cards.collect()),
    }
}

impl MusicApp {
    /// Read this account's saved Home and sidebar once per sign-in.
    pub(super) fn start_screen_cache(&mut self, ctx: &egui::Context) {
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        if cfg!(test) || self.demo || self.screen_cache_owner == Some(owner) {
            return;
        }
        self.screen_cache_owner = Some(owner);
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-screen-cache".into())
            .spawn(move || {
                let _ = sender.send(read_saved_screens(owner));
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.screen_cache = Some((owner, receiver));
        }
    }

    /// The saved screens came with the restored sign-in: they are there from
    /// the first frame, so nothing moves to make room for them later.
    pub(super) fn show_saved_screens(&mut self, owner: i64, screens: Snapshot) {
        self.screen_cache_owner = Some(owner);
        self.screen_cache = None;
        self.apply_screen_cache(screens);
    }

    pub(super) fn poll_screen_cache(&mut self) {
        let Some((owner, receiver)) = &self.screen_cache else {
            return;
        };
        let owner = *owner;
        let screens = match receiver.try_recv() {
            Ok(snapshot) => snapshot,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Default::default(),
        };
        self.screen_cache = None;
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        self.apply_screen_cache(screens);
    }

    /// Cached content fills only what VK has not answered yet.
    fn apply_screen_cache(&mut self, (home, library, dates, albums, explore): Snapshot) {
        if let Some(explore) = explore {
            self.restore_explore(explore);
        }
        if let Some(albums) = albums {
            self.album_titles.restore(albums);
        }
        if let Some(dates) = dates {
            for (playlist, rows) in dates {
                let known = self.playlist_dates.entry(playlist).or_default();
                for (owner, id, added) in rows {
                    known.entry((owner, id)).or_insert(added);
                }
            }
            self.apply_playlist_dates();
        }
        if let Some(home) = home {
            if self.home_sources.is_empty() {
                self.home_sources = home
                    .cards
                    .into_iter()
                    .map(|card| crate::vk::api::HomeCollection {
                        id: card.id,
                        owner_id: card.owner_id,
                        playlist_id: card.playlist_id,
                        title: card.title,
                        subtitle: card.subtitle,
                        cover_url: card.cover_url,
                        access_key: None,
                    })
                    .collect();
                crate::vk::api::order_collections(&mut self.home_sources);
            }
            let catalog = &mut self.home_catalog;
            if catalog.genres.is_empty()
                && catalog.moods.is_empty()
                && catalog.friends.is_empty()
                && catalog.artist_mixes.is_empty()
                && catalog.recent.is_none()
                && catalog.editorial.is_none()
                && catalog.similar.is_none()
            {
                catalog.recent = home.recent.map(|playlist| AlbumRef {
                    id: playlist.playlist_id,
                    owner_id: playlist.owner_id,
                    title: playlist.title,
                    access_key: None,
                    cover_url: playlist.cover_url,
                });
                catalog.editorial = home.editorial.map(editorial_block);
                catalog.similar = home.similar.map(|block| ExploreBlock {
                    id: crate::vk::api::SIMILAR_ID.into(),
                    ..explore_app::saved::shown_block((0, block))
                });
                catalog.genres = home.genres.into_iter().map(mix_tile).collect();
                catalog.moods = home.moods.into_iter().map(mix_tile).collect();
                catalog.artist_mixes = home
                    .artist_mixes
                    .into_iter()
                    .map(|mix| crate::vk::api::ArtistMix {
                        title: mix.title,
                        description: mix.description,
                        photo_url: mix.photo_url,
                        background_url: mix
                            .background_url
                            .and_then(|url| crate::model::valid_cover_url(&url)),
                        mix: CatalogMix::Artist {
                            entity_id: mix.entity_id,
                        },
                    })
                    .collect();
                catalog.friends = home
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
                    .collect();
            }
        }
        if let Some(library) = library {
            self.restore_library_tiles(library.shortcuts);
            if self.playlist_items.is_empty() {
                self.editable_playlists = library
                    .playlists
                    .iter()
                    .filter(|item| item.can_edit)
                    .map(|item| AlbumRef {
                        id: item.id,
                        owner_id: item.owner_id,
                        title: item.title.clone(),
                        access_key: None,
                        cover_url: item.cover_url.clone(),
                    })
                    .collect();
                self.playlist_items = library
                    .playlists
                    .into_iter()
                    .map(|item| playlist_ui::PlaylistItem {
                        reference: AlbumRef {
                            id: item.id,
                            owner_id: item.owner_id,
                            title: item.title,
                            access_key: None,
                            cover_url: item.cover_url,
                        },
                        kind: if item.album {
                            CollectionKind::Album
                        } else {
                            CollectionKind::Playlist
                        },
                        release: crate::vk::artist_releases::Kind::from_stored(
                            item.release.as_deref(),
                        ),
                        subtitle: item.subtitle,
                        can_edit: item.can_edit,
                        pinned: false,
                    })
                    .collect();
                self.sync_playlist_pins();
            }
            if self.library_browser.artists.is_empty() {
                self.library_browser.artists = library
                    .artists
                    .into_iter()
                    .map(|artist| FollowedArtist {
                        artist: ArtistRef {
                            id: artist.id,
                            name: artist.name,
                        },
                        image_url: artist.image_url,
                    })
                    .collect();
            }
        }
    }

    /// The open playlist when the account created it and VK lets it edit
    /// the tracks: never a followed copy or someone else's playlist, even
    /// when VK lists a followed one under the account's own ID.
    pub(super) fn editable_own_playlist(&self) -> Option<AlbumRef> {
        let reference = self.own_playlist()?;
        self.can_edit_playlist(&reference).then_some(reference)
    }

    /// The account's own playlist open now, if any.
    pub(super) fn own_playlist(&self) -> Option<AlbumRef> {
        let owner = self.session.as_ref()?.profile.id;
        match &self.page {
            MusicPage::Playlist(reference) if reference.owner_id == owner => {
                Some(reference.clone())
            }
            _ => None,
        }
    }

    /// Fill missing dates of own playlists from the saved ones, and save new
    /// dates VK or the background fill brought.
    pub(super) fn apply_playlist_dates(&mut self) {
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        let mut changed = false;
        let keys: Vec<String> = self.details.keys().cloned().collect();
        for detail_key in keys {
            let Some(page) = self.details.get_mut(&detail_key) else {
                continue;
            };
            let DetailPage::Playlist(data) = Arc::make_mut(page) else {
                continue;
            };
            if data.album.owner_id != owner {
                continue;
            }
            let known = self
                .playlist_dates
                .entry(playlist_key(&data.album))
                .or_default();
            for track in &mut data.tracks {
                match track.added {
                    Some(added) => {
                        if known.insert(track.key(), added) != Some(added) {
                            changed = true;
                        }
                    }
                    None => track.added = known.get(&track.key()).copied(),
                }
            }
        }
        if changed && !cfg!(test) && !self.demo {
            let snapshot: screen_cache::PlaylistDates = self
                .playlist_dates
                .iter()
                .map(|(playlist, rows)| {
                    (
                        playlist.clone(),
                        rows.iter()
                            .map(|((o, i), added)| (*o, *i, *added))
                            .collect(),
                    )
                })
                .collect();
            if let Ok(worker) = thread::Builder::new()
                .name("vk-screen-cache-save".into())
                .spawn(move || {
                    let _ = screen_cache::save_playlist_dates(owner, &snapshot);
                })
            {
                self.workers.push(worker);
            }
        }
        self.track_view_cache.invalidate();
    }

    /// Save what Home shows now, after a fresh VK answer.
    pub(super) fn save_home_cache(&mut self) {
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        if cfg!(test) || self.demo || self.home_sources.is_empty() {
            return;
        }
        let catalog = &self.home_catalog;
        let home = screen_cache::Home {
            editorial: catalog.editorial.as_ref().and_then(editorial_row),
            similar: catalog
                .similar
                .as_ref()
                .map(explore_app::saved::saved_block),
            recent: catalog
                .recent
                .as_ref()
                .map(|playlist| screen_cache::Playlist {
                    owner_id: playlist.owner_id,
                    playlist_id: playlist.id,
                    title: playlist.title.clone(),
                    cover_url: playlist.cover_url.clone(),
                }),
            cards: self
                .home_sources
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
                    CatalogMix::Artist { entity_id } => Some(screen_cache::ArtistMix {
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
                        .take(screen_cache::FRIEND_TRACKS)
                        .map(saved_track)
                        .collect(),
                })
                .collect(),
        };
        if let Ok(worker) = thread::Builder::new()
            .name("vk-screen-cache-save".into())
            .spawn(move || {
                let _ = screen_cache::save_home(owner, &home);
            })
        {
            self.workers.push(worker);
        }
    }

    /// Save the library sidebar after a fresh VK answer.
    pub(super) fn save_library_cache(&mut self) {
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        if cfg!(test) || self.demo {
            return;
        }
        let library = screen_cache::Library {
            shortcuts: self.saved_library_tiles(),
            playlists: self
                .playlist_items
                .iter()
                .map(|item| SidebarItem {
                    owner_id: item.reference.owner_id,
                    id: item.reference.id,
                    title: item.reference.title.clone(),
                    cover_url: item.reference.cover_url.clone(),
                    album: item.kind == CollectionKind::Album,
                    release: item.release.stored().map(str::to_owned),
                    subtitle: item.subtitle.clone(),
                    can_edit: item.can_edit,
                })
                .collect(),
            artists: self
                .library_browser
                .artists
                .iter()
                .map(|item| SidebarArtist {
                    id: item.artist.id.clone(),
                    name: item.artist.name.clone(),
                    image_url: item.image_url.clone(),
                })
                .collect(),
        };
        if let Ok(worker) = thread::Builder::new()
            .name("vk-screen-cache-save".into())
            .spawn(move || {
                let _ = screen_cache::save_library(owner, &library);
            })
        {
            self.workers.push(worker);
        }
    }
}
