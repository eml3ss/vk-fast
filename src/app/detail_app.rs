use super::list_tail::WithAll;
use super::*;
use crate::ui::owner_ui::{self, Tab};
use crate::ui::reveal;

#[cfg(test)]
mod tests;

/// A stored page as a community's or user's.
fn owner_page(stored: Option<&Arc<DetailPage>>) -> Option<&crate::vk::api::OwnerPage> {
    match stored?.as_ref() {
        DetailPage::Owner(page) => Some(page),
        _ => None,
    }
}

impl MusicApp {
    /// The open list has only its first tracks yet.
    pub(super) fn list_unfinished(&self) -> bool {
        self.page
            .detail_key()
            .and_then(|key| self.details.get(&key))
            .is_some_and(|page| page.list_unfinished())
    }

    /// More of the open album or playlist comes by the request that opens it.
    pub(super) fn list_arrives(&self) -> bool {
        self.page
            .detail_key()
            .and_then(|key| self.details.get(&key))
            .is_some_and(|page| page.unfinished() && !matches!(**page, DetailPage::Artist(_)))
    }

    /// How many tracks the open list has, those still loading too.
    pub(super) fn view_length(&self) -> usize {
        let here = self.view_tracks().len();
        let page = self
            .page
            .detail_key()
            .and_then(|key| self.details.get(&key));
        match page.map(Arc::as_ref) {
            Some(DetailPage::Album(page) | DetailPage::Playlist(page))
                if page.unfinished || page.next_track.is_some() =>
            {
                page.total_tracks.map_or(here, |total| total.max(here))
            }
            Some(DetailPage::Owner(page)) if page.next_track.is_some() => {
                page.track_total.map_or(here, |total| total.max(here))
            }
            _ => here,
        }
    }

    /// The page loading is left. A list that plays already, or is to be
    /// shuffled, still gets its other tracks.
    pub(super) fn leave_detail_request(&mut self) {
        if let Some(request) = self.detail_request.take()
            && self.awaits_list(&request.key)
        {
            self.detail_behind = Some(request);
        }
    }

    fn awaits_list(&self, key: &str) -> bool {
        self.queue_unfinished && self.queue_origin.as_deref() == Some(key)
            || self.shuffle_awaits(key)
    }

    fn shuffle_awaits(&self, key: &str) -> bool {
        self.playlist_controls
            .shuffle_waits
            .as_ref()
            .is_some_and(|page| page.detail_key().as_deref() == Some(key))
    }

    /// The request that opened a list is over: what plays from it goes on
    /// through its tracks, and a Shuffle that waited for them starts. Of a
    /// long list more may follow (`list_tail`).
    fn list_finished(&mut self, ctx: &egui::Context, key: &str, tracks: &[Track]) {
        if self.queue_unfinished && self.queue_origin.as_deref() == Some(key) {
            self.queue_unfinished = false;
            self.play_queue = Some(tracks.to_vec());
            let rest = self.rest_of_queue(key, Some(tracks));
            self.list_tail.set_queue(rest);
            let keys = self.playback_keys();
            let current = self.playing.as_ref().map(Track::key).or(self.selected);
            self.play_order.complete_source(&keys, current);
        }
        if self.shuffle_awaits(key)
            && let Some(page) = self.playlist_controls.shuffle_waits.take()
        {
            self.start_sidebar_playlist(ctx, page, tracks.to_vec(), true);
        }
    }

    fn poll_detail_behind(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.detail_behind else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(Ok(page)) if page.unfinished() => return,
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let Some(request) = self.detail_behind.take() else {
            return;
        };
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        match result {
            // More playlists of a page left since: not its tracks.
            Ok(DetailPage::Owner(batch)) if batch.offset > 0 => {}
            Ok(page) => {
                let mut tracks = page.tracks().to_vec();
                if let Some(kept) = self.details.get_mut(&request.key) {
                    *kept = Arc::new(page);
                    self.hide_playlist_removals(&request.key);
                    self.apply_playlist_dates();
                    if let Some(kept) = self.details.get(&request.key) {
                        tracks = kept.tracks().to_vec();
                    }
                }
                self.list_finished(ctx, &request.key, &tracks);
            }
            Err(error @ ApiError::WrongAccount) => {
                self.reset();
                self.auth_error = Some(UiError::Music(error));
            }
            Err(_) if self.shuffle_awaits(&request.key) => {
                self.playlist_controls.shuffle_waits = None;
            }
            Err(_) => {}
        }
        ctx.request_repaint();
    }

    pub(super) fn ensure_detail(&mut self, ctx: &egui::Context, reload: bool) {
        let Some(key) = self.page.data_key() else {
            self.detail_request = None;
            self.detail_error = None;
            return;
        };
        // An artist page left before its discography finished (its request
        // dropped for the next page's) is loaded again: kept as it was, its
        // discography would spin for ever. So is a list with only its first
        // tracks.
        let stored = self.details.get(&key);
        let complete = stored.is_some_and(|page| !page.unfinished());
        // Read again, a long list keeps the length it was scrolled to.
        let enough = stored
            .map_or(0, |page| page.tracks().len())
            .max(list_tail::PART);
        if !reload && stored.is_some() && self.detail_request.is_none() {
            // The list that went on loading after its page was left.
            self.detail_request = self
                .detail_behind
                .take_if(|request| request.key == key && !complete);
        }
        if !reload
            && (complete
                || self
                    .detail_request
                    .as_ref()
                    .is_some_and(|request| request.key == key))
        {
            return;
        }
        self.detail_request = None;
        self.detail_error = None;
        self.detail_quiet = false;
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let Some(page) = self.page.data_page() else {
            return;
        };
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        // Two slots: an artist page arrives first without its full discography,
        // a long list with its first tracks. One shown whole reloads at once.
        let (sender, receiver) = mpsc::sync_channel(2);
        let ctx = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-artist-album".into())
            .spawn(move || {
                let start = |page| {
                    let _ = sender.try_send(Ok(page));
                    ctx.request_repaint();
                };
                let page_of = |page, kind| match kind {
                    crate::vk::api::CollectionKind::Album => DetailPage::Album(page),
                    crate::vk::api::CollectionKind::Playlist => DetailPage::Playlist(page),
                };
                let album_page = |album: &AlbumRef| {
                    let mut first = |page, _| start(DetailPage::Album(page));
                    client
                        .collection_page(
                            owner,
                            album,
                            &worker_cancel,
                            enough,
                            (!complete).then_some(&mut first),
                        )
                        .map(|(page, _)| DetailPage::Album(page))
                };
                let result = match page {
                    MusicPage::Artist(artist) => client
                        .artist_page_progressive(owner, &artist, &worker_cancel, |first| {
                            start(DetailPage::Artist(first));
                        })
                        .map(DetailPage::Artist),
                    MusicPage::Album(album) => album_page(&album),
                    MusicPage::Playlist(playlist) => client
                        .collection_page(
                            owner,
                            &playlist,
                            &worker_cancel,
                            enough,
                            (!complete).then_some(&mut |page, kind| start(page_of(page, kind))),
                        )
                        .map(|(page, kind)| page_of(page, kind)),
                    MusicPage::Owner(creator) => client
                        .owner_page(owner, &creator, 0, &worker_cancel)
                        .and_then(|mut page| {
                            while complete
                                && let Some(next) = page.next_track
                                && enough > page.tracks.len().max(list_tail::PART)
                            {
                                let more = (enough - page.tracks.len()).clamp(100, 1000);
                                let id = creator.owner_id;
                                let part =
                                    client.owner_tracks(owner, id, next, more, &worker_cancel)?;
                                page.next_track = part.next(next);
                                list_tail::add(&mut page.tracks, &part.tracks);
                            }
                            Ok(DetailPage::Owner(page))
                        }),
                    MusicPage::TrackAlbum(key, _) => client
                        .track_metadata(owner, key, &worker_cancel)
                        .and_then(|track| track.album.ok_or(ApiError::NoAlbum))
                        .and_then(|album| album_page(&album)),
                    _ => Err(ApiError::Canceled),
                };
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.detail_request = Some(DetailRequest {
                    owner,
                    key,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.detail_error = Some(ApiError::Network),
        }
    }

    pub(super) fn poll_detail(&mut self, ctx: &egui::Context) {
        self.poll_detail_behind(ctx);
        let Some(request) = &self.detail_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        // A partial artist page keeps the request open for its discography,
        // the start of a list for its other tracks.
        let partial = matches!(&result, Ok(page) if page.unfinished());
        let (owner, mut key, canceled) = (
            request.owner,
            request.key.clone(),
            request.canceled.load(Ordering::Acquire),
        );
        if !partial {
            self.detail_request = None;
        }
        if canceled
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        if self.page.data_key().as_deref() != Some(key.as_str()) {
            return;
        }
        // An artist opened by name becomes the artist VK matched, so its
        // follow state, history and later reloads use the canonical ID.
        if let (MusicPage::Artist(reference), Ok(DetailPage::Artist(found))) = (&self.page, &result)
            && reference.id.is_empty()
            && crate::model::valid_artist_id(&found.artist.id)
        {
            self.page = MusicPage::Artist(found.artist.clone());
            key = self.page.detail_key().unwrap_or(key);
            if let Some(request) = &mut self.detail_request {
                request.key = key.clone();
            }
        }
        // A `/music/playlist/` link can lead to an album or single: show it
        // as VK describes it.
        if let (MusicPage::Playlist(reference), Ok(DetailPage::Album(_))) = (&self.page, &result) {
            self.page = MusicPage::Album(reference.clone());
            key = self.page.detail_key().unwrap_or(key);
            if let Some(request) = &mut self.detail_request {
                request.key = key.clone();
            }
        }
        match result {
            Ok(mut page) => {
                if let DetailPage::Owner(batch) = &mut page {
                    if batch.offset > 0 {
                        if let Some(cached) = self.details.get_mut(&key)
                            && let DetailPage::Owner(cached) = Arc::make_mut(cached)
                        {
                            cached.append(batch.clone());
                        }
                        ctx.request_repaint();
                        return;
                    }
                    if batch.playlists_error.is_some()
                        && let Some(cached) = self.details.get(&key)
                        && let DetailPage::Owner(cached) = cached.as_ref()
                    {
                        batch.playlists = cached.playlists.clone();
                        batch.total = cached.total;
                        batch.next_offset = cached.next_offset;
                    }
                }
                if let DetailPage::Artist(fresh) = &mut page
                    && fresh.releases_error.is_some()
                    && let Some(old) = self.details.get(&key)
                    && let DetailPage::Artist(old) = old.as_ref()
                {
                    let present: HashSet<_> = fresh
                        .discography
                        .iter()
                        .map(|release| (release.album.owner_id, release.album.id))
                        .collect();
                    fresh.discography.extend(
                        old.discography
                            .iter()
                            .filter(|release| {
                                !present.contains(&(release.album.owner_id, release.album.id))
                            })
                            .cloned(),
                    );
                }
                if self.details.len() >= 32 && !self.details.contains_key(&key) {
                    let retained: HashSet<_> = self
                        .back_history
                        .iter()
                        .rev()
                        .take(8)
                        .filter_map(|location| location.page.data_key())
                        .collect();
                    if let Some(key) = self
                        .details
                        .keys()
                        .find(|key| !retained.contains(*key))
                        .cloned()
                    {
                        self.details.remove(&key);
                    }
                }
                let mut nothing = None;
                if let DetailPage::Playlist(playlist) = &mut page
                    && self.home_collection(&playlist.album)
                {
                    // VK does not count the plays of its own collections.
                    playlist.stats.plays = playlist.stats.plays.filter(|plays| *plays > 0);
                    // One without a picture of its own shows its first track's.
                    let picture = playlist
                        .tracks
                        .first()
                        .and_then(crate::covers::cover_lookup::cover);
                    let key = (playlist.album.owner_id, playlist.album.id);
                    if let Some(picture) = picture
                        && let Some(card) =
                            self.home_sources.iter_mut().find(|card| card.key() == key)
                    {
                        card.cover_url.get_or_insert_with(|| picture.into_owned());
                    }
                    nothing = playlist.tracks.is_empty().then(|| playlist.album.clone());
                }
                self.details.insert(key.clone(), Arc::new(page));
                self.hide_playlist_removals(&key);
                self.detail_error = None;
                self.apply_playlist_dates();
                if !partial
                    && self.awaits_list(&key)
                    && let Some(page) = self.details.get(&key).cloned()
                {
                    self.list_finished(ctx, &key, page.tracks());
                }
                if let Some(playlist) = nothing {
                    self.collection_refused(ctx, &playlist, None);
                }
            }
            Err(error @ ApiError::WrongAccount) => {
                self.reset();
                self.auth_error = Some(UiError::Music(error));
            }
            Err(ApiError::Canceled) => {}
            // Nobody asked for it, and the page still shows what it had.
            Err(ApiError::Network | ApiError::Timeout) if self.detail_quiet => {}
            Err(error) if self.detail_quiet && error.passes() => {}
            // The first tracks stay, with the error over them.
            Err(error)
                if self
                    .details
                    .get(&key)
                    .is_some_and(|page| page.list_unfinished()) =>
            {
                if self.shuffle_awaits(&key) {
                    self.playlist_controls.shuffle_waits = None;
                }
                self.detail_error = Some(error);
            }
            Err(error) => {
                // Failed after part of an artist page came: its discography
                // stops loading, with the error and its Retry.
                if let Some(cached) = self.details.get_mut(&key)
                    && let DetailPage::Artist(artist) = Arc::make_mut(cached)
                    && artist.releases_pending
                {
                    artist.releases_pending = false;
                    artist.releases_error.get_or_insert(error.clone());
                }
                if let (MusicPage::Playlist(playlist), ApiError::Rejected | ApiError::Format) =
                    (self.page.clone(), &error)
                    && self.collection_refused(ctx, &playlist, Some(error.clone()))
                {
                    self.detail_error = None;
                    ctx.request_repaint();
                    return;
                }
                let query = if self.settings_open {
                    None
                } else {
                    match (&self.page, &error) {
                        (
                            MusicPage::Artist(artist),
                            ApiError::Format | ApiError::Rejected | ApiError::NoStream,
                        ) => Some(artist.name.clone()),
                        (
                            MusicPage::Album(album),
                            ApiError::Format
                            | ApiError::Rejected
                            | ApiError::NoAlbum
                            | ApiError::NoStream,
                        ) => Some(if album.title.trim().is_empty() {
                            self.playing
                                .iter()
                                .chain(self.library.tracks.iter())
                                .chain(self.recent.iter())
                                .find(|track| {
                                    track.album.as_ref().is_some_and(|release| {
                                        release.owner_id == album.owner_id && release.id == album.id
                                    })
                                })
                                .map(|track| track.display_title().into_owned())
                                .unwrap_or_default()
                        } else {
                            album.title.clone()
                        }),
                        (
                            MusicPage::TrackAlbum(_, title),
                            ApiError::Format
                            | ApiError::Rejected
                            | ApiError::NoAlbum
                            | ApiError::NoStream,
                        ) => Some(title.clone()),
                        _ => None,
                    }
                }
                .filter(|query| !query.trim().is_empty());
                if let Some(query) = query {
                    self.detail_error = None;
                    // Replace the missing detail page so Back returns to its
                    // source rather than reopening the failed artist/release.
                    self.show_search(ctx, &query, true);
                } else {
                    self.detail_error = Some(error);
                }
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn ensure_artist_popular(&mut self, ctx: &egui::Context, reload: bool) {
        let MusicPage::ArtistPopular(artist) = self.page.clone() else {
            return;
        };
        let key = artist_popular_key(&artist);
        if !reload
            && (self
                .artist_popular
                .get(&key)
                .is_some_and(|cached| cached.complete)
                || self
                    .artist_popular_request
                    .as_ref()
                    .is_some_and(|request| request.key == key))
        {
            return;
        }
        let (initial, source) = MusicPage::Artist(artist.clone())
            .detail_key()
            .and_then(|detail| self.details.get(&detail))
            .and_then(|page| match page.as_ref() {
                DetailPage::Artist(page) => {
                    Some((page.tracks.clone(), page.popular_source.clone()))
                }
                _ => None,
            })
            .unwrap_or_default();
        if !reload && source.is_complete(initial.len()) {
            self.artist_popular.insert(
                key,
                ArtistPopularCache {
                    tracks: initial,
                    complete: true,
                },
            );
            self.artist_popular_error = None;
            return;
        }
        self.artist_popular_request = None;
        self.artist_popular_error = None;
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(4);
        let ctx = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-artist-popular".into())
            .spawn(move || {
                let result = client
                    .artist_popular_tracks_progressive(
                        owner,
                        &artist,
                        &source,
                        initial,
                        reload,
                        &worker_cancel,
                        |so_far| {
                            let _ = sender.try_send(Ok((so_far, true)));
                            ctx.request_repaint();
                        },
                    )
                    .map(|tracks| (tracks, false));
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.artist_popular_request = Some(ArtistPopularRequest {
                    owner,
                    key,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.artist_popular_error = Some(ApiError::Network),
        }
    }

    pub(super) fn poll_artist_popular(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.artist_popular_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let partial = matches!(&result, Ok((_, true)));
        let (owner, key, canceled) = (
            request.owner,
            request.key.clone(),
            request.canceled.load(Ordering::Acquire),
        );
        if !partial {
            self.artist_popular_request = None;
        }
        if canceled
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        match result {
            Ok((tracks, pending)) => {
                if self.artist_popular.len() >= 32 && !self.artist_popular.contains_key(&key) {
                    let retained: HashSet<_> = self
                        .back_history
                        .iter()
                        .rev()
                        .take(8)
                        .filter_map(|location| match &location.page {
                            MusicPage::ArtistPopular(artist) => Some(artist_popular_key(artist)),
                            _ => None,
                        })
                        .collect();
                    if let Some(evict) = self
                        .artist_popular
                        .keys()
                        .find(|cached| !retained.contains(*cached))
                        .cloned()
                    {
                        self.artist_popular.remove(&evict);
                    }
                }
                self.artist_popular.insert(
                    key.clone(),
                    ArtistPopularCache {
                        tracks: tracks.clone(),
                        complete: !pending,
                    },
                );
                self.artist_popular_error = None;
                self.track_view_cache.invalidate();
                if let MusicPage::ArtistPopular(artist) = &self.page
                    && artist_popular_key(artist) == key
                {
                    let origin = self.view_queue_origin();
                    if self.queue_origin.as_deref() == Some(origin.as_str()) {
                        self.prepare_view_queue();
                    }
                }
            }
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("artist_popular", error);
            }
            Err(ApiError::Canceled) => {}
            Err(error) => {
                if let MusicPage::ArtistPopular(artist) = &self.page
                    && artist_popular_key(artist) == key
                {
                    self.artist_popular_error = Some(error);
                }
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn detail_content(&mut self, ui: &mut egui::Ui) {
        let cover_playback = self.cover_playback();
        let ctx = ui.ctx().clone();
        let page = self.page.clone();
        let language = self.language;
        let loading = self.detail_request.is_some() || self.asking_about_collection();
        if let Some(error) = &self.detail_error {
            let text = error.localized(language);
            self.page_error(ui, text);
        }
        if let MusicPage::Owner(creator) = &page {
            self.owner_content(ui, creator);
            return;
        }
        let stored = page
            .detail_key()
            .and_then(|key| self.details.get(&key))
            .cloned();
        let data = stored.as_deref();
        // A partial artist page is shown; only its discography is loading.
        let releases_pending =
            matches!(data, Some(DetailPage::Artist(artist)) if artist.releases_pending);
        let loading = loading && !releases_pending;
        // So are the first tracks of a list whose others are: on their way
        // already, or read as the list is scrolled.
        let unfinished = data.is_some_and(DetailPage::list_unfinished);
        let arrives = data.is_some_and(DetailPage::unfinished) && !releases_pending;
        let stuck = page
            .detail_key()
            .is_some_and(|key| self.list_tail.error(&key).is_some());
        let can_edit_playlist =
            matches!(&page, MusicPage::Playlist(reference) if self.can_edit_playlist(reference));
        let tracks = data.map_or(&[][..], DetailPage::tracks);
        let active = self.shows_pause();
        // The current track (playing or paused) is one of this page's: Play
        // resumes it instead of starting the page over.
        let current = self.playing.as_ref().is_some_and(|playing| {
            tracks.iter().any(|track| track.key() == playing.key())
                    // It may be one of those still loading.
                    || unfinished
                        && !self.mix_active
                        && self.queue_origin == page.detail_key()
        });
        let playing = active && current;
        let (artist, artist_image, albums, album, album_artists, year) = match (&page, data) {
            (_, Some(DetailPage::Artist(data))) => (
                Some(data.artist.clone()),
                data.image_url.clone(),
                data.latest_releases.clone(),
                None,
                Vec::new(),
                None,
            ),
            (_, Some(DetailPage::Album(data) | DetailPage::Playlist(data))) => (
                None,
                None,
                Vec::new(),
                Some(data.album.clone()),
                data.artists.clone(),
                data.year,
            ),
            (MusicPage::Artist(artist), _) => (
                Some(artist.clone()),
                None,
                Vec::new(),
                None,
                Vec::new(),
                None,
            ),
            (MusicPage::Album(album) | MusicPage::Playlist(album), _) => (
                None,
                None,
                Vec::new(),
                Some(album.clone()),
                Vec::new(),
                None,
            ),
            (MusicPage::TrackAlbum(_, title), _) => (
                None,
                None,
                Vec::new(),
                Some(AlbumRef {
                    id: 0,
                    owner_id: 0,
                    title: title.clone(),
                    access_key: None,
                    cover_url: None,
                }),
                Vec::new(),
                None,
            ),
            _ => return,
        };
        let follow = album
            .as_ref()
            .and_then(|album| self.playlist_follow_view(album));
        let artist_follow = artist
            .as_ref()
            .and_then(|artist| self.artist_follow_view(artist));
        let library_tracks = artist
            .as_ref()
            .map(|artist| self.library_tracks_by(artist))
            .filter(|tracks| !tracks.is_empty());
        let mut action = None;
        let mut track_action = None;
        let mut open_library = false;
        let mut open_popular = false;
        let connected = !self.demo && self.search_ready();
        let more = detail_ui::MoreView {
            blocked: artist
                .as_ref()
                .map(|artist| self.blocked_artists.contains(artist)),
            ..self.more_view(tracks, loading || arrives)
        };
        let page_bottom = ui.available_rect_before_wrap().bottom();
        theme::fade_next_scroll_bar();
        let scroll_id = ui.make_persistent_id(("music-detail-end", page.detail_key()));
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("music-detail", page.detail_key()))
            .auto_shrink([false, false]);
        if let Some(offset) = reveal::page_offset(&ctx, scroll_id) {
            area = area.vertical_scroll_offset(offset);
        }
        let scrolled = theme::scroll_area(ui, area, |ui| {
            if let Some(artist) = &artist {
                action = detail_ui::artist_header(
                    ui,
                    &mut self.covers,
                    detail_ui::ArtistView {
                        language,
                        name: &artist.name,
                        image_url: artist_image.as_deref(),
                        track_count: tracks.len(),
                        loading,
                        playing,
                        follow: artist_follow,
                        mix: connected && crate::model::valid_artist_id(&artist.id),
                        more,
                    },
                );
            } else if let Some(album) = &album {
                let subtitle = year.map_or_else(String::new, |year| year.to_string());
                let kind = match data {
                    Some(DetailPage::Album(page))
                        if page.kind != crate::vk::artist_releases::Kind::Unknown =>
                    {
                        page.kind
                    }
                    _ => self.known_release_kind(album),
                };
                let opened_with = match &page {
                    MusicPage::Album(album) | MusicPage::Playlist(album) => {
                        album.cover_url.as_deref()
                    }
                    _ => None,
                };
                let cover = self.covers.header_url(
                    ui.ctx(),
                    (album.owner_id, album.id),
                    album.cover_url.as_deref(),
                    opened_with,
                    detail_ui::collection_cover_size(ui.available_width(), false),
                );
                let view = detail_ui::AlbumView {
                    cover_key: (!matches!(page, MusicPage::Playlist(_)))
                        .then_some((album.owner_id, album.id)),
                    language,
                    title: if album.title.is_empty() {
                        if matches!(page, MusicPage::Playlist(_)) {
                            language.text("Плейлист", "Playlist")
                        } else {
                            language.text("Альбом", "Album")
                        }
                    } else {
                        &album.title
                    },
                    artists: &album_artists,
                    creator: match data {
                        Some(DetailPage::Playlist(playlist)) => playlist.creator.as_ref(),
                        _ => None,
                    },
                    image_url: cover.as_deref(),
                    subtitle: &subtitle,
                    track_count: tracks.len(),
                    loading,
                    playing,
                    can_edit_playlist,
                    follow,
                    mix: connected && album.owner_id != 0 && album.id > 0,
                    more,
                };
                action = if matches!(page, MusicPage::Playlist(_)) {
                    detail_ui::playlist_header(ui, &mut self.covers, view)
                } else {
                    detail_ui::album_header_of(ui, &mut self.covers, view, kind)
                };
            }
            // On an album's or playlist's page everything from the header
            // to the list is 25 points apart by the letters.
            let mut under_heading = false;
            // What VK has told of the page comes up; its headings stand.
            let opacity = ui.opacity();
            let shown = opacity * crate::ui::appear::share(ui, "detail", data.is_some());
            ui.set_opacity(shown);
            if let Some(DetailPage::Playlist(playlist)) = data
                && let Some(description) = playlist
                    .description
                    .as_deref()
                    .filter(|description| !description.trim().is_empty())
            {
                detail_ui::playlist_description(ui, description);
                ui.add_space(4.0);
            } else {
                ui.add_space(if artist.is_some() { 20.0 } else { 5.0 });
            }
            ui.set_opacity(opacity);
            let first = loading && tracks.is_empty();
            // Sorted or searched, the list waits for the rest of its tracks.
            let waits = self.current_sort().active() || !self.filter.trim().is_empty();
            let told = first || loading && arrives || unfinished && waits && !stuck;
            if artist.is_some() {
                let (heading, all) =
                    detail_ui::popular_tracks_heading(ui, language, !tracks.is_empty());
                open_popular |= all;
                detail_ui::list_loads(ui, heading, told);
            } else {
                let total = match data {
                    Some(DetailPage::Album(album) | DetailPage::Playlist(album)) => {
                        album.total_tracks
                    }
                    _ => None,
                };
                let count = total.map_or(tracks.len(), |total| total.max(tracks.len()));
                let length = (!unfinished)
                    .then(|| release_info::total_length(tracks, language))
                    .flatten();
                let heading = detail_ui::tracks_heading(ui, language, Some(count), length);
                detail_ui::list_loads(ui, heading, told);
                if !tracks.is_empty() {
                    self.search_in_list(ui, heading);
                }
                if let Some(DetailPage::Album(page) | DetailPage::Playlist(page)) = data {
                    under_heading = theme::inset_heading(ui, |ui| {
                        release_info::show(ui, language, &page.stats)
                    });
                }
            }
            ui.set_opacity(shown);
            ui.add_space(if under_heading { 3.0 } else { 8.0 });
            if first {
                // Told after the heading.
            } else if tracks.is_empty() && self.detail_error.is_none() {
                let empty = matches!(data,Some(DetailPage::Album(album)|DetailPage::Playlist(album)) if album.confirmed_empty());
                let text = match (&page, empty) {
                    (MusicPage::Playlist(_), true) => language.text(
                        "В этом плейлисте пока нет треков.",
                        "This playlist is empty.",
                    ),
                    (MusicPage::Album(_) | MusicPage::TrackAlbum(..), true) => {
                        language.text("В этом альбоме пока нет треков.", "This album is empty.")
                    }
                    (MusicPage::Artist(_), _) => language.text(
                        "VK не вернул популярные треки.",
                        "VK did not return popular tracks.",
                    ),
                    (MusicPage::Playlist(_), _) => language.text(
                        "VK не вернул треки плейлиста.",
                        "VK did not return the playlist tracks.",
                    ),
                    _ => language.text(
                        "VK не вернул треки альбома.",
                        "VK did not return the album tracks.",
                    ),
                };
                theme::inset_heading(ui, |ui| ui.label(text));
            }
            ui.spacing_mut().item_spacing.y = 4.0;
            let expanded_id = ui.make_persistent_id(("artist-all-tracks", page.detail_key()));
            let expanded = ui
                .ctx()
                .data(|data| data.get_temp::<bool>(expanded_id))
                .unwrap_or(false);
            // Albums and playlists sort from their column header; an
            // artist's top tracks keep VK's order.
            let show_date = track_sort::Extra {
                // An album page would repeat its own title on every row.
                album: artist.is_none() && matches!(self.page, MusicPage::Playlist(_)),
                date: artist.is_none() && self.show_date_column(),
                header: true,
            };
            // No "Shuffle" line over the tracks: the header has the button.
            let list = stored
                .as_ref()
                .filter(|_| artist.is_none())
                .map(track_sort::PageList::Detail);
            let mut rows = list.and_then(|list| self.page_rows(list));
            let nothing =
                !tracks.is_empty() && rows.as_ref().is_some_and(|rows| rows.indices.is_empty());
            let rest = if arrives {
                loading
            } else {
                unfinished && !stuck
            };
            if nothing {
                if !rest {
                    self.nothing_found(ui);
                }
            } else if artist.is_none() && !tracks.is_empty() {
                let sort = self.current_sort();
                let index_width = track_index_width(ui, self.view_length());
                if let Some(column) = track_sort::header(
                    ui,
                    language,
                    sort,
                    show_date,
                    index_width,
                    self.list_buttons(ui.available_width()),
                ) {
                    self.set_sort(column);
                    rows = list.and_then(|list| self.page_rows(list));
                    ui.ctx().request_repaint();
                }
            }
            let reorder = artist.is_none() && rows.is_none() && self.playlist_reorderable();
            track_action = if artist.is_some() {
                let opening = reveal::Opening {
                    id: expanded_id,
                    open: expanded,
                };
                self.popular_rows(ui, tracks, opening, active)
            } else if rest && self.current_sort().active() {
                // Sorted, the first tracks would scatter once the rest come.
                None
            } else {
                self.ordered_track_rows(
                    ui,
                    tracks,
                    rows.as_ref(),
                    1,
                    active,
                    "detail-track-rows",
                    show_date,
                    reorder,
                )
            };
            if matches!(data, Some(DetailPage::Album(_) | DetailPage::Playlist(_))) {
                self.list_end(ui);
                ui.add_space(20.0);
                self.hold_searched_page(ui, page_bottom);
            }
            if artist.is_some()
                && tracks.len() > track_list_app::POPULAR_SHOWN
                && detail_ui::popular_expand_button(ui, language, expanded)
            {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(expanded_id, !expanded));
                ui.ctx().request_repaint();
            }
            // The artist's tracks the account keeps in My music, one entry
            // that opens them as a list.
            if let Some(library_tracks) = &library_tracks
                && self.artist_library_entry(ui, language, artist_image.as_deref(), library_tracks)
            {
                open_library = true;
            }
            if let Some(DetailPage::Artist(artist_page)) = data
                && let Some(intent) = detail_ui::artist_releases(
                    ui,
                    &mut self.covers,
                    detail_ui::ReleasesView {
                        language,
                        artist_id: &artist_page.artist.id,
                        latest: &albums,
                        discography: &artist_page.discography,
                        incomplete: artist_page.releases_error.is_some(),
                        loading,
                        pending: releases_pending,
                        playback: cover_playback,
                        related: &artist_page.related,
                        featuring: &artist_page.featuring,
                    },
                )
            {
                action = Some(intent);
            }
        });
        reveal::page_drawn(&ctx, scroll_id, &scrolled);
        if let Some(action) = track_action {
            self.handle_track_action(&ctx, action);
            return;
        }
        if open_popular && let Some(artist) = &artist {
            self.navigate_music(&ctx, MusicPage::ArtistPopular(artist.clone()));
            return;
        }
        if action == Some(detail_ui::Action::OpenDiscography)
            && let Some(artist) = &artist
        {
            self.navigate_music(&ctx, MusicPage::ArtistDiscography(artist.clone()));
            return;
        }
        if open_library && let Some(artist) = &artist {
            self.navigate_music(&ctx, MusicPage::ArtistLibrary(artist.clone()));
            return;
        }
        match action {
            Some(detail_ui::Action::ReloadReleases) => self.ensure_detail(&ctx, true),
            Some(detail_ui::Action::ToggleLibraryLike) => {
                if let Some(artist) = &artist {
                    self.toggle_artist_follow(&ctx, artist.clone());
                } else if let Some(album) = &album {
                    self.toggle_playlist_follow(&ctx, album.clone());
                }
            }
            Some(detail_ui::Action::CopyLink) => {
                let link = if let Some(artist) = &artist {
                    crate::model::valid_artist_id(&artist.id)
                        .then(|| format!("https://vk.ru/artist/{}", artist.id))
                } else {
                    album.as_ref().and_then(|album| {
                        playlist_actions::collection_link(
                            album,
                            !matches!(page, MusicPage::Playlist(_)),
                        )
                    })
                };
                if let Some(link) = link {
                    ctx.copy_text(link);
                    self.playlist_notice(self.language.text("Ссылка скопирована", "Link copied"));
                }
            }
            Some(detail_ui::Action::CopyName(name)) => self.copy_name(&ctx, name),
            Some(detail_ui::Action::ToggleBlock) => {
                if let Some(artist) = &artist {
                    self.toggle_artist_block(&ctx, artist);
                }
            }
            Some(detail_ui::Action::ArtistMix) => {
                if let Some(artist) = &artist {
                    self.play_artist_mix(&ctx, artist.clone());
                }
            }
            Some(detail_ui::Action::CollectionMix) => {
                if let MusicPage::Album(reference) | MusicPage::Playlist(reference) = &page
                    && !self.demo
                    && self.search_ready()
                    && reference.owner_id != 0
                    && reference.id > 0
                {
                    // The same playlist mix the sidebar starts for albums.
                    self.mix_request = None;
                    self.track_menu_error = None;
                    let seed = MixSeed::Playlist((reference.owner_id, reference.id));
                    self.name_mix(seed, &page);
                    self.load_mix_from(&ctx, true, Some(seed));
                }
            }
            Some(detail_ui::Action::AddTracks) => {
                if let MusicPage::Playlist(reference) = page {
                    self.open_add_tracks(&ctx, reference);
                }
            }
            Some(detail_ui::Action::PlayNext) if unfinished => {
                self.wait_for_all(page.detail_key().unwrap_or_default(), WithAll::PlayNext)
            }
            Some(detail_ui::Action::Download) if unfinished => {
                self.wait_for_all(page.detail_key().unwrap_or_default(), WithAll::Download)
            }
            Some(detail_ui::Action::PlayNext) => self.play_list_next(&ctx, tracks),
            Some(detail_ui::Action::Download) => self.download_list(&ctx, tracks),
            Some(detail_ui::Action::StopDownload) => self.stop_download_list(tracks),
            Some(detail_ui::Action::EditPlaylist) => {
                if let MusicPage::Playlist(reference) = page {
                    self.open_playlist_editor(&ctx, reference, false);
                }
            }
            Some(detail_ui::Action::OpenArtist(artist)) => {
                self.navigate_music(&ctx, MusicPage::Artist(artist))
            }
            Some(detail_ui::Action::OpenAlbum(album)) => {
                self.navigate_music(&ctx, MusicPage::Album(album))
            }
            Some(detail_ui::Action::PlayAlbum(album)) => {
                self.play_cover(&ctx, album.clone(), MusicPage::Album(album));
            }
            Some(detail_ui::Action::OpenCreator(creator)) if creator.owner_id != 0 => {
                self.navigate_music(&ctx, MusicPage::Owner(creator));
            }
            Some(detail_ui::Action::Play) if current => self.toggle_playback(&ctx),
            Some(detail_ui::Action::Shuffle) if arrives && loading => {
                self.playlist_controls.cancel_play();
                self.playlist_controls.shuffle_waits = Some(page);
            }
            Some(detail_ui::Action::Play | detail_ui::Action::Shuffle) if !tracks.is_empty() => {
                self.leave_mix();
                if matches!(action, Some(detail_ui::Action::Shuffle)) {
                    let keys: Vec<_> = tracks.iter().map(Track::key).collect();
                    self.play_order.set_shuffle(true, &keys, None);
                    self.save_playback_modes();
                }
                self.start_queue(&ctx, tracks.to_vec());
            }
            _ => {}
        }
    }

    /// "You liked" on an artist page: the artist's photo with a heart, and
    /// how many of their tracks are in My music. A click opens
    /// those tracks. Returns whether it was clicked.
    fn artist_library_entry(
        &mut self,
        ui: &mut egui::Ui,
        language: Language,
        image_url: Option<&str>,
        tracks: &[Track],
    ) -> bool {
        const PHOTO: f32 = 52.0;
        ui.add_space(16.0);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), Sense::click());
        let title = language.text("Вам понравилось", "You liked");
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 8.0, theme::surface());
        }
        let photo = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 8.0, rect.center().y - PHOTO * 0.5),
            egui::vec2(PHOTO, PHOTO),
        );
        let mut art = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(photo)
                .layout(Layout::top_down(Align::Min)),
        );
        self.covers
            .show_rounded(&mut art, image_url, PHOTO, (PHOTO * 0.5) as u8);
        // The heart in a ring of the page's background, at the photo's corner.
        let badge = photo.right_bottom() - egui::vec2(7.0, 7.0);
        ui.painter().circle_filled(badge, 12.0, theme::background());
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(badge, egui::Vec2::splat(18.0)),
            Icon::HeartFilled,
            theme::accent(),
        );
        let subtitle = crate::vk::release_info::counted(
            tracks.len() as u64,
            language,
            ["трек", "трека", "треков"],
            ["song", "songs"],
        );
        let left = photo.right() + 14.0;
        let width = (rect.right() - 8.0 - left).max(0.0);
        let line = |text: String, font: egui::FontId, color: Color32| {
            let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            ui.painter().layout_job(job)
        };
        let heading = line(
            title.to_owned(),
            egui::FontId::new(17.0, theme::semibold()),
            ui.visuals().text_color(),
        );
        let details = line(subtitle, egui::FontId::proportional(13.0), theme::muted());
        let height = heading.size().y + 3.0 + details.size().y;
        let top = rect.center().y - height * 0.5;
        ui.painter()
            .galley(egui::pos2(left, top), heading, Color32::WHITE);
        ui.painter().galley(
            egui::pos2(left, top + height - details.size().y),
            details,
            Color32::WHITE,
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }

    fn owner_content(&mut self, ui: &mut egui::Ui, creator: &crate::vk::api::PlaylistCreator) {
        let stored = self
            .page
            .detail_key()
            .and_then(|key| self.details.get(&key))
            .cloned();
        let page = owner_page(stored.as_ref());
        let playback = self.cover_playback();
        let language = self.language;
        let loading = self.detail_request.is_some();
        // Sorted, the list waits for the rest of its tracks.
        let waits = self.current_sort().active()
            && page.is_some_and(|page| page.next_track.is_some())
            && self
                .page
                .detail_key()
                .is_some_and(|key| self.list_tail.error(&key).is_none());
        // The open tab and its slide to it from the one before.
        let tab_id = egui::Id::new(("owner-tab", creator.owner_id));
        let (mut tab, mut swipe): (Tab, tab_swipe::Swipe) =
            ui.data(|data| data.get_temp(tab_id)).unwrap_or_default();
        let mut action = None;
        let mut track_action = None;
        theme::fade_next_scroll_bar();
        theme::scroll_area(
            ui,
            egui::ScrollArea::vertical()
                .id_salt(("playlist-owner", creator.owner_id))
                .auto_shrink([false, false]),
            |ui| {
                let now = ui.input(|input| input.time);
                let previous = tab;
                let busy = loading && page.is_none() || waits && tab != Tab::Playlists;
                if !owner_ui::top(
                    ui,
                    &mut self.covers,
                    language,
                    creator,
                    page,
                    &mut tab,
                    busy,
                ) {
                    return;
                }
                if tab != previous {
                    swipe.start(previous as usize, tab as usize, now);
                    self.scrolling.stop();
                }
                (action, track_action) = tab_swipe::show(
                    ui,
                    &mut swipe,
                    "owner-tab-contents",
                    tab as usize,
                    |ui, index| {
                        self.owner_tab(
                            ui,
                            stored.as_ref(),
                            loading,
                            waits,
                            playback,
                            Tab::ALL[index],
                        )
                    },
                );
                if matches!(action, Some(owner_ui::Action::ShowAll)) {
                    swipe.start(tab as usize, Tab::Playlists as usize, now);
                    tab = Tab::Playlists;
                    self.scrolling.stop();
                    ui.ctx().request_repaint();
                }
            },
        );
        ui.data_mut(|data| data.insert_temp(tab_id, (tab, swipe)));
        let ctx = ui.ctx().clone();
        if let Some(track_action) = track_action {
            self.handle_track_action(&ctx, track_action);
        }
        match action {
            Some(owner_ui::Action::OpenPlaylist(playlist)) => {
                self.navigate_music(&ctx, MusicPage::Playlist(playlist))
            }
            Some(owner_ui::Action::PlayPlaylist(playlist)) => {
                self.play_cover(&ctx, playlist.clone(), MusicPage::Playlist(playlist));
            }
            Some(owner_ui::Action::More) if self.detail_error.is_none() => {
                self.load_more_owner(&ctx)
            }
            Some(owner_ui::Action::Retry) => {
                if page.is_some_and(|page| {
                    page.retry_offset
                        .is_some_and(|offset| offset > 0 && page.next_offset == Some(offset))
                }) {
                    self.load_more_owner(&ctx);
                } else {
                    self.ensure_detail(&ctx, true);
                }
            }
            Some(owner_ui::Action::More | owner_ui::Action::ShowAll) | None => {}
        }
    }

    /// What one tab of a community's or user's page shows under the tabs.
    fn owner_tab(
        &mut self,
        ui: &mut egui::Ui,
        stored: Option<&Arc<DetailPage>>,
        loading: bool,
        waits: bool,
        playback: crate::ui::cover_play::Playback,
        tab: Tab,
    ) -> (Option<owner_ui::Action>, Option<TrackAction>) {
        let language = self.language;
        let page = owner_page(stored);
        let action =
            owner_ui::playlists(ui, &mut self.covers, language, page, loading, playback, tab);
        if tab == Tab::Playlists {
            return (action, None);
        }
        let Some(page) = page.filter(|page| page.closed.is_none()) else {
            return (action, None);
        };
        if tab == Tab::All {
            ui.add_space(24.0);
            let count = page
                .track_total
                .map_or(page.tracks.len(), |total| total.max(page.tracks.len()));
            // The rows load in parts: their length is not the whole list's.
            detail_ui::tracks_heading(ui, language, Some(count), None);
            ui.add_space(10.0);
        } else {
            // The tab itself says what is listed.
            ui.add_space(owner_ui::TAB_GAP);
        }
        if page.tracks.is_empty() {
            let message = if page.tracks_error == Some(ApiError::Rejected) {
                language
                    .text(
                        "VK не предоставил доступ к трекам.",
                        "VK did not grant access to these tracks.",
                    )
                    .into()
            } else if let Some(error) = &page.tracks_error {
                error.localized(language)
            } else {
                language
                    .text("Нет доступных треков.", "No available tracks.")
                    .into()
            };
            theme::inset_heading(ui, |ui| {
                ui.label(RichText::new(message).color(theme::muted()))
            });
            return (action, None);
        }
        let tracks = &page.tracks;
        ui.spacing_mut().item_spacing.y = 4.0;
        let sort = self.current_sort();
        let index_width = track_index_width(ui, self.view_length());
        if let Some(column) = track_sort::header(
            ui,
            language,
            sort,
            track_sort::Extra {
                album: true,
                date: false,
                header: true,
            },
            index_width,
            self.list_buttons(ui.available_width()),
        ) {
            self.set_sort(column);
            ui.ctx().request_repaint();
        }
        let shuffle = track_sort::shuffle_row(ui, language, index_width);
        let rows = stored.and_then(|page| self.page_rows(track_sort::PageList::Detail(page)));
        let active = self.shows_pause();
        let mut track_action = if waits {
            // Sorted, the first tracks would scatter once the rest come.
            None
        } else {
            self.ordered_track_rows(
                ui,
                tracks,
                rows.as_ref(),
                1,
                active,
                "owner-track-rows",
                track_sort::Extra {
                    album: true,
                    date: false,
                    header: true,
                },
                false,
            )
        };
        if shuffle {
            track_action = Some(TrackAction::Shuffle);
        }
        self.list_end(ui);
        ui.add_space(22.0);
        (action, track_action)
    }

    fn load_more_owner(&mut self, ctx: &egui::Context) {
        if self.detail_request.is_some() || self.settings_open {
            return;
        }
        let MusicPage::Owner(creator) = self.page.clone() else {
            return;
        };
        let key = self.page.detail_key().expect("Owner page identity");
        let Some(DetailPage::Owner(page)) = self.details.get(&key).map(Arc::as_ref) else {
            return;
        };
        let Some(offset) = page.next_offset else {
            return;
        };
        let Some(session) = &self.session else {
            return;
        };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.detail_error = None;
        match thread::Builder::new()
            .name("vk-owner-playlists".into())
            .spawn(move || {
                let result = client
                    .owner_page(owner, &creator, offset, &worker_cancel)
                    .map(DetailPage::Owner);
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.detail_request = Some(DetailRequest {
                    owner,
                    key,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.detail_error = Some(ApiError::Network),
        }
    }
}
