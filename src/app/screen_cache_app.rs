//! Shows the last Home and library sidebar at once on startup, then lets the
//! regular VK requests replace them. Reads and writes stay off the UI thread.
use super::*;
use crate::storage::screen_cache::{self, SidebarArtist, SidebarItem};
use crate::vk::api::{CollectionKind, FollowedArtist};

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

fn playlist_key(reference: &AlbumRef) -> String {
    format!("{}_{}", reference.owner_id, reference.id)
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
            let (saved, sources) = home.restore();
            if self.home_sources.is_empty() {
                self.home_sources = sources;
            }
            let catalog = &mut self.home_catalog;
            if catalog.genres.is_empty()
                && catalog.moods.is_empty()
                && catalog.friends.is_empty()
                && catalog.artist_mixes.is_empty()
                && catalog.recent.is_none()
                && catalog.editorial.is_none()
            {
                let friends_all = catalog.friends_all.take();
                *catalog = crate::vk::api::HomeCatalog {
                    friends_all,
                    ..saved
                };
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
        let home = screen_cache::Home::of(&self.home_catalog, &self.home_sources);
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
