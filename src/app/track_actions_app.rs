use super::*;

impl MusicApp {
    pub(super) fn view_tracks(&self) -> &[Track] {
        match &self.page {
            MusicPage::ArtistLibrary(artist) => self
                .artist_library
                .as_ref()
                .filter(|cached| cached.artist == artist.id)
                .map_or(&[], |cached| &cached.tracks),
            MusicPage::ArtistPopular(artist) => {
                let key = artist_popular_key(artist);
                if let Some(cached) = self.artist_popular.get(&key) {
                    cached.tracks.as_slice()
                } else {
                    MusicPage::Artist(artist.clone())
                        .detail_key()
                        .and_then(|detail| self.details.get(&detail))
                        .map_or(&[], |page| page.tracks())
                }
            }
            // Each release plays as its own queue; the page has no one list.
            MusicPage::ArtistDiscography(_) => &[],
            // So does each block of the catalog.
            MusicPage::Explore(_) => &[],
            MusicPage::LocalFiles => &self.local.tracks,
            MusicPage::Recent => &self.recent,
            MusicPage::Search(query) => self
                .search
                .results
                .as_ref()
                .filter(|_| query == &self.search.results_query)
                .map_or(&[], |results| results.tracks.as_slice()),
            MusicPage::Artist(_)
            | MusicPage::Album(_)
            | MusicPage::Playlist(_)
            | MusicPage::Owner(_)
            | MusicPage::TrackAlbum(_, _) => self
                .page
                .detail_key()
                .and_then(|key| self.details.get(&key))
                .map_or(&[], |page| page.tracks()),
            MusicPage::Library => self
                .library_search_view()
                .unwrap_or_else(|| self.library_base()),
            MusicPage::Home => &self.library.tracks,
        }
    }

    /// The artist's tracks in My music, in its order.
    pub(super) fn library_tracks_by(&mut self, artist: &ArtistRef) -> Arc<[Track]> {
        let stamp = (
            self.library.tracks.as_ptr() as usize,
            self.library.tracks.len(),
            self.track_view_cache.revision(),
        );
        if let Some(cached) = &self.artist_library
            && cached.artist == artist.id
            && cached.stamp == stamp
        {
            return cached.tracks.clone();
        }
        let tracks: Arc<[Track]> = self
            .library
            .tracks
            .iter()
            .filter(|track| track_by_artist(track, artist))
            .cloned()
            .collect();
        self.artist_library = Some(ArtistLibrary {
            artist: artist.id.clone(),
            stamp,
            tracks: tracks.clone(),
        });
        tracks
    }

    pub(super) fn play_from_view(&mut self, ctx: &egui::Context, key: (i64, i64)) {
        // A file of this computer sounds only here.
        if self.plays_elsewhere() && crate::audio::local_music::is_local_key(key) {
            self.come_back(ctx, false);
        }
        self.unavailable_playback.clear();
        self.leave_mix();
        self.prepare_view_queue();
        self.lead_library_queue(key);
        self.play_order.select_source(key);
        self.play_track(ctx, key);
    }

    /// A track only VK's search has found yet: it plays first, and My music
    /// after it. Where it stands there is not known until it is read.
    fn lead_library_queue(&mut self, key: (i64, i64)) {
        if self.page != MusicPage::Library {
            return;
        }
        let queue = self.play_queue.as_deref().unwrap_or(&self.library.tracks);
        if queue.iter().any(|track| track.key() == key) {
            return;
        }
        let found = self.library_search.tracks();
        let Some(track) = found.iter().find(|track| track.key() == key) else {
            return;
        };
        let queue = std::iter::once(track).chain(queue).cloned().collect();
        self.replace_play_queue_from(Some(queue), "library".into());
    }

    /// Plays the open list in a fresh random order, whatever track plays
    /// now, and leaves Shuffle on.
    pub(super) fn shuffle_view(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        self.unavailable_playback.clear();
        self.leave_mix();
        self.prepare_view_queue();
        let keys = self.playback_keys();
        self.play_order.set_shuffle(true, &keys, None);
        // A new bag even when the list already played shuffled.
        self.play_order.reset_source(&keys, None);
        self.save_playback_modes();
        if let Some(first) = self.first_playback_key() {
            self.play_order.select_source(first);
            self.play_track(ctx, first);
        }
    }

    pub(super) fn prepare_view_queue(&mut self) {
        self.refresh_library_view();
        // My music with local files in it plays as its own list, which new
        // pages of VK's still join (origin `library`).
        let local_library = self.page == MusicPage::Library
            && !self.library_tail_mode()
            && self.local_library_view().is_some();
        let queue = if local_library
            || matches!(
                self.page,
                MusicPage::Recent
                    | MusicPage::Search(_)
                    | MusicPage::Artist(_)
                    | MusicPage::Album(_)
                    | MusicPage::Playlist(_)
                    | MusicPage::Owner(_)
                    | MusicPage::TrackAlbum(_, _)
                    | MusicPage::ArtistLibrary(_)
                    | MusicPage::ArtistPopular(_)
                    | MusicPage::LocalFiles
            ) {
            Some(if local_library {
                self.library_base().to_vec()
            } else {
                self.view_tracks().to_vec()
            })
        } else {
            None
        };
        // A sorted list plays in the order it is shown.
        let sort = self.current_sort();
        let queue = if sort.active() {
            let tracks = queue.as_deref().unwrap_or(if self.library_tail_mode() {
                &self.library_tail
            } else {
                &self.library.tracks
            });
            Some(
                track_sort::order(tracks, 0..tracks.len(), sort)
                    .into_iter()
                    .map(|index| tracks[index].clone())
                    .collect(),
            )
        } else {
            queue
        };
        self.replace_play_queue(queue);
    }

    pub(super) fn current_sort(&self) -> track_sort::Sort {
        self.track_sorts
            .get(&self.view_queue_origin())
            .copied()
            // By a hidden column there would be nothing to tell it by, nor to
            // turn it off with.
            .filter(|sort| !track_sort::hidden(sort.column))
            .unwrap_or_default()
    }

    pub(super) fn set_sort(&mut self, column: track_sort::Column) {
        let was_tail = self.library_tail_mode();
        let next = self.current_sort().clicked(column);
        let origin = self.view_queue_origin();
        if next.active() {
            self.track_sorts.insert(origin, next);
        } else {
            self.track_sorts.remove(&origin);
        }
        self.sort_cache = None;
        if was_tail != self.library_tail_mode() {
            self.track_view_cache.invalidate();
        }
    }

    /// A reversed My music that is not fully loaded reads from VK's end.
    pub(super) fn library_tail_mode(&self) -> bool {
        self.page == MusicPage::Library
            && !self.library.exhausted
            && !self.demo
            && self
                .track_sorts
                .get("library")
                .is_some_and(|sort| sort.reversed())
    }

    /// Load the next 100 tracks from the end of My music.
    pub(super) fn load_library_tail(&mut self, ctx: &egui::Context) {
        if self.library_tail_request.is_some() || self.library_tail_start == Some(0) {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let before = self.library_tail_start;
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-library-tail".into())
            .spawn(move || {
                let _ = sender.send(client.library_tail(owner, before, &AtomicBool::new(false)));
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.library_tail_request = Some((owner, receiver));
        }
    }

    pub(super) fn poll_library_tail(&mut self) {
        let Some((owner, receiver)) = &self.library_tail_request else {
            return;
        };
        let owner = *owner;
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        self.library_tail_request = None;
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        match result {
            Ok((start, mut tracks)) => {
                let known: HashSet<_> = self.library_tail.iter().map(Track::key).collect();
                tracks.retain(|track| !known.contains(&track.key()));
                tracks.append(&mut self.library_tail);
                self.library_tail = tracks;
                self.library_tail_start = Some(start);
                self.track_view_cache.invalidate();
                self.sort_cache = None;
            }
            Err(ApiError::Canceled) => {}
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("library_tail", error);
            }
            Err(error) => self.audio_error = Some(UiError::Music(error)),
        }
    }

    /// "Date added" only for the account's own lists, and only when VK sent
    /// the dates.
    pub(super) fn show_date_column(&self) -> bool {
        let owner = self.session.as_ref().map(|session| session.profile.id);
        let own = match &self.page {
            MusicPage::Library => true,
            MusicPage::Playlist(reference) => owner == Some(reference.owner_id),
            _ => false,
        };
        own && self.view_tracks().iter().any(|track| track.added.is_some())
    }

    /// The list's visible rows in the chosen order, reused until the list,
    /// its filter or the sort changes.
    pub(super) fn sorted_rows(
        &mut self,
        visible: track_view_cache::VisibleRows,
    ) -> track_view_cache::VisibleRows {
        let sort = self.current_sort();
        if !sort.active() {
            return visible;
        }
        let origin = self.view_queue_origin();
        let revision = self.track_view_cache.revision();
        let length = self.view_tracks().len();
        if let Some((cached_origin, cached_sort, cached_revision, cached_length, filter, rows)) =
            &self.sort_cache
            && *cached_origin == origin
            && *cached_sort == sort
            && *cached_revision == revision
            && *cached_length == length
            && *filter == self.filter
        {
            return track_view_cache::VisibleRows::Matching(rows.clone());
        }
        let rows: Arc<[usize]> = track_sort::order(
            self.view_tracks(),
            (0..visible.len()).map(|row| visible.source_index(row)),
            sort,
        )
        .into();
        self.sort_cache = Some((
            origin,
            sort,
            revision,
            length,
            self.filter.clone(),
            rows.clone(),
        ));
        track_view_cache::VisibleRows::Matching(rows)
    }

    /// The rows of a page's own list in the chosen order, those that match
    /// the search over it (`None`: all of them as VK or the folder has them),
    /// reused until the list, the sort or the search changes.
    pub(super) fn page_rows(&mut self, list: track_sort::PageList) -> Option<track_sort::PageRows> {
        let sort = self.current_sort();
        let query = self.filter.trim();
        if !sort.active() && query.is_empty() {
            self.page_order = None;
            return None;
        }
        if let Some(rows) = self
            .page_order
            .as_ref()
            .and_then(|kept| kept.rows_of(list, sort, query))
        {
            return Some(rows);
        }
        let order = track_sort::PageOrder::new(list, sort, query);
        let rows = order.rows();
        self.page_order = Some(order);
        Some(rows)
    }

    pub(super) fn search_ready(&self) -> bool {
        self.vk_connected() && (self.library.offset > 0 || self.library.exhausted)
    }

    /// The playing track's fullscreen cover goes onto the disk ahead of
    /// time, so fullscreen lyrics show it sharp at once. Only while the
    /// window has focus (no work in the background); a track that changed
    /// meanwhile is fetched when focus returns. Open fullscreen lyrics are
    /// the exception: their cover loads with or without focus. Their
    /// backdrop is made ahead of time too, from the same file.
    pub(super) fn preload_fullscreen_cover(&mut self, ctx: &egui::Context) {
        if self.demo
            || self.in_tray()
            || !(ctx.input(|input| input.focused) || self.lyrics.fullscreen)
        {
            return;
        }
        let Some(url) = self
            .playing
            .as_ref()
            .and_then(crate::ui::lyrics_ui::fullscreen_cover)
        else {
            return;
        };
        if self.preloaded_cover.as_deref() != Some(url.as_str()) {
            self.covers.preload(ctx, &url);
            self.preloaded_cover = Some(url.clone());
        }
        // Where a backdrop is on screen it follows the track by itself.
        let painted = self.mini.open || self.lyrics.open && self.lyrics.fullscreen;
        if self.animated_backdrop && !painted {
            self.lyrics.prepare_backdrop(ctx, &self.covers.disk(), &url);
        }
    }

    /// VK is connected, whether or not My music has loaded yet. The buttons
    /// beside a track need no more: their requests wait for the account to be
    /// verified themselves, and the heart confirms membership with VK before
    /// adding. Waiting for My music's first page greyed them out at start.
    pub(super) fn vk_connected(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.music.is_some())
    }

    pub(super) fn owned_library_key(&self, track: &Track) -> Option<(i64, i64)> {
        let owner = self.session.as_ref()?.profile.id;
        if self.removed_from_library.contains(&track.key())
            || track
                .library_source_key
                .is_some_and(|key| self.removed_from_library.contains(&key))
        {
            return None;
        }
        self.like_aliases
            .get(&track.key())
            .copied()
            .or_else(|| {
                self.track_view_cache
                    .library_key(&self.library.tracks, track, owner)
            })
            .filter(|key| key.0 == owner)
    }

    pub(super) fn track_is_liked(&self, track: &Track) -> bool {
        // A local file is saved on this computer, not in VK.
        if crate::audio::local_music::is_local(track) {
            return self.local_liked(track.key());
        }
        let Some(session) = &self.session else {
            return false;
        };
        if self.removed_from_library.contains(&track.key())
            || track
                .library_source_key
                .is_some_and(|key| self.removed_from_library.contains(&key))
        {
            return false;
        }
        track
            .library_liked
            .unwrap_or(track.owner_id == session.profile.id)
            || self.owned_library_key(track).is_some()
    }

    pub(super) fn like_button(&self, ui: &mut egui::Ui, track: &Track) -> egui::Response {
        let liked = self.track_is_liked(track);
        let same = |source: &Track| {
            source.key() == track.key()
                || source.library_source_key == Some(track.key())
                || track.library_source_key == Some(source.key())
        };
        // What the user has asked for shows at once, while VK is asked in the
        // background; a press on it does nothing until then.
        let pending = self
            .like_request
            .as_ref()
            .filter(|request| same(&request.source));
        let liked = pending.map_or(liked, |request| request.adding);
        let motion = icons::HeartMotion {
            asked: self.like_asked.is_some_and(|(key, at)| {
                (track.key() == key || track.library_source_key == Some(key))
                    && at.elapsed() < HEART_ASKED
            }),
            broken: self
                .heart_break
                .as_ref()
                .filter(|broken| same(&broken.source))
                .and_then(|broken| heart_breaks(broken.at)),
        };
        let response = icons::heart_button(
            ui,
            self.language.text(
                if liked {
                    "Убрать из моей музыки"
                } else {
                    "Добавить в мою музыку"
                },
                if liked {
                    "Remove from My music"
                } else {
                    "Add to My music"
                },
            ),
            !self.demo
                && (pending.is_some()
                    || crate::audio::local_music::is_local(track)
                    || (self.vk_connected()
                        && self.like_request.is_none()
                        && self.playlist_add_request.is_none())),
            liked,
            motion,
        );
        release_pointer_focus(&response);
        response
    }

    /// What the user has asked for shows at once, before VK answers.
    pub(super) fn track_is_disliked(&self, track: &Track) -> bool {
        self.dislike_request
            .as_ref()
            .filter(|request| request.key == track.key())
            .map_or_else(
                || self.disliked.contains(&track.key()),
                |request| request.dislike,
            )
    }

    /// How the thumbs-down of `track` moves after the user pressed it.
    pub(super) fn thumb_swing(&self, track: &Track) -> Option<icons::ThumbSwing> {
        self.dislike_beat
            .as_ref()
            .filter(|beat| beat.key == track.key())
            .map(|beat| icons::ThumbSwing {
                down: beat.down,
                progress: beat.at.elapsed().as_secs_f32() / icons::THUMB_SECONDS,
            })
            .filter(|swing| swing.progress < 1.0)
    }

    pub(super) fn dislike_button(&self, ui: &mut egui::Ui, track: &Track) -> egui::Response {
        let disliked = self.track_is_disliked(track);
        let response = icons::dislike_button(
            ui,
            if disliked {
                self.language
                    .text("Убрать из «Не нравится»", "Remove dislike")
            } else {
                self.language.text("Не нравится", "Dislike")
            },
            !self.demo
                && self.vk_connected()
                && self
                    .dislike_request
                    .as_ref()
                    .is_none_or(|request| request.key == track.key())
                && track.unavailable != Some(true),
            disliked,
            self.thumb_swing(track),
        );
        release_pointer_focus(&response);
        response
    }

    /// Mark or unmark VK's "Не нравится" for a track. Like VK's player, a
    /// disliked track that is playing is skipped.
    pub(super) fn toggle_dislike(&mut self, ctx: &egui::Context, track: &Track) {
        if self.demo
            || self.dislike_request.is_some()
            || !self.vk_connected()
            || crate::audio::local_music::is_local(track)
        {
            return;
        }
        let Some((owner, client)) = self
            .session
            .as_ref()
            .and_then(|session| Some((session.profile.id, session.music.clone()?)))
        else {
            return;
        };
        let key = track.key();
        let dislike = !self.disliked.contains(&key);
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-dislike".into())
            .spawn(move || {
                let canceled = AtomicBool::new(false);
                let _ = sender.send(client.set_dislike(owner, key, dislike, &canceled));
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.dislike_beat = Some(DislikeBeat {
                    key,
                    down: dislike,
                    at: Instant::now(),
                });
                self.dislike_skip.take_if(|(skipped, _)| *skipped == key);
                ctx.request_repaint();
                self.dislike_request = Some(DislikeRequest {
                    owner,
                    key,
                    dislike,
                    receiver,
                });
            }
            Err(_) => self.track_menu_error = Some(ApiError::Network),
        }
    }

    /// Skips the disliked track that is playing once its thumb has struck:
    /// the player's button is that track's until then.
    fn skip_disliked(&mut self, ctx: &egui::Context) {
        let Some((key, since)) = self.dislike_skip else {
            return;
        };
        let left = Duration::from_secs_f32(icons::THUMB_SECONDS).saturating_sub(since.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        self.dislike_skip = None;
        if self
            .playing
            .as_ref()
            .is_some_and(|track| track.key() == key)
        {
            self.advance_track(ctx, false);
        }
    }

    pub(super) fn poll_dislike(&mut self, ctx: &egui::Context) {
        self.skip_disliked(ctx);
        let Some(request) = &self.dislike_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let DislikeRequest {
            owner,
            key,
            dislike,
            ..
        } = self.dislike_request.take().unwrap();
        if self.session.as_ref().map(|session| session.profile.id) != Some(owner) {
            return;
        }
        match result {
            Ok(()) => {
                let text = if dislike {
                    self.disliked.insert(key);
                    self.language
                        .text("Отмечено «Не нравится»", "Marked as disliked")
                } else {
                    self.disliked.remove(&key);
                    self.language
                        .text("Убрано из «Не нравится»", "Dislike removed")
                };
                self.track_menu_notice =
                    Some((text.into(), Instant::now() + Duration::from_secs(3)));
                if dislike
                    && self
                        .playing
                        .as_ref()
                        .is_some_and(|track| track.key() == key)
                {
                    let struck = self
                        .dislike_beat
                        .as_ref()
                        .map_or_else(Instant::now, |beat| beat.at);
                    self.dislike_skip = Some((key, struck));
                    self.skip_disliked(ctx);
                }
            }
            Err(error) => {
                // It is as it was: nothing moves for it.
                self.dislike_beat = None;
                self.track_menu_error = Some(error);
            }
        }
    }

    pub(super) fn toggle_like(&mut self, ctx: &egui::Context, source: Track) {
        let local = crate::audio::local_music::is_local(&source);
        if self.demo
            || (!local
                && (self.like_request.is_some()
                    || self.playlist_add_request.is_some()
                    || !self.vk_connected()))
        {
            return;
        }
        let liked = self.track_is_liked(&source);
        if local {
            self.move_hearts(ctx, &source, !liked);
            self.toggle_local_like(ctx, &source);
            return;
        }
        // Taken back while the notice still offers Undo: the same thing.
        let undo = self
            .library_undo
            .as_ref()
            .filter(|undo| undo.row.key() == source.key() && Instant::now() < undo.until)
            .map(|undo| undo.until);
        if let Some(offered) = undo.filter(|_| !liked && self.search_ready()) {
            self.undo_library_removal(ctx);
            if let Some((_, until)) = &mut self.track_menu_notice
                && *until == offered
            {
                notice_fade::dismiss(ctx, until);
            }
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let owned = self
            .owned_library_key(&source)
            .or_else(|| (source.owner_id == owner).then_some(source.key()));
        let source_key = source.key();
        // What the account's deleted copy was made from.
        let original = source
            .library_source_key
            .filter(|key| key.0 != owner)
            .unwrap_or(source_key);
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker_ctx = self.repaint_target.with_context(ctx);
        self.like_error = None;
        match thread::Builder::new()
            .name("vk-library-action".into())
            .spawn(move || {
                let result = if liked {
                    if let Some(owned) = owned {
                        client.remove_from_library(owner, owned, &worker_cancel)
                    } else {
                        client.remove_source_from_library(owner, source_key, &worker_cancel)
                    }
                    .map(LibraryChange::Removed)
                } else if source_key.0 == owner {
                    // Added anew, not restored: some time after the removal VK
                    // answers `audio.restore` with success and restores nothing.
                    client
                        .add_to_library(owner, original, &worker_cancel)
                        .map(LibraryChange::Added)
                } else {
                    // Foreign search results can omit membership. Confirm it
                    // before adding, so a stale outline cannot create a copy.
                    client
                        .track_metadata(owner, source_key, &worker_cancel)
                        .and_then(|fresh| {
                            if fresh.library_liked == Some(true) {
                                Ok(LibraryChange::AlreadyAdded)
                            } else {
                                client
                                    .add_to_library(owner, source_key, &worker_cancel)
                                    .map(LibraryChange::Added)
                            }
                        })
                };
                let _ = sender.send(result);
                worker_ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.move_hearts(ctx, &source, !liked);
                let hidden = liked.then(|| self.hide_removed_rows(&source));
                self.like_request = Some(LikeRequest {
                    owner,
                    source,
                    adding: !liked,
                    hidden,
                    restore_index: None,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.like_error = Some(ApiError::Network),
        }
    }

    /// The hearts of `source` pulse as it is added to My music, and break as
    /// it is removed; nothing waits for them.
    fn move_hearts(&mut self, ctx: &egui::Context, source: &Track, added: bool) {
        let at = Instant::now();
        self.like_asked = added.then(|| (source.key(), at));
        self.heart_break = None;
        if !added {
            self.heart_break = Some(HeartBreak {
                source: source.clone(),
                at,
            });
            // In these lists the row goes with it.
            if matches!(self.page, MusicPage::Library | MusicPage::ArtistLibrary(_)) {
                icons::leave_heart(ctx, at);
            }
        }
        ctx.request_repaint();
    }

    /// Every key under which `source`, removed as `owned`, is known.
    fn removal_identities(&self, source: &Track, owned: &[(i64, i64)]) -> HashSet<(i64, i64)> {
        let mut identities = HashSet::from([source.key()]);
        identities.extend(source.library_source_key);
        identities.extend(owned);
        identities.extend(self.owned_library_key(source));
        for track in &self.library.tracks {
            if identities.contains(&track.key()) {
                identities.extend(track.library_source_key);
            }
        }
        for (alias, saved) in &self.like_aliases {
            if identities.contains(saved) {
                identities.insert(*alias);
            }
        }
        identities
    }

    /// Keeps the active source independent of membership edits. In
    /// particular, removing the playing track must not lose its position or
    /// prevent Next from reaching the following track.
    pub(super) fn detach_library_queue(&mut self) {
        if self.play_queue.is_none() && self.playing.is_some() {
            self.play_queue = Some(self.library.tracks.clone());
            self.queue_origin = Some("library".into());
        }
    }

    /// Takes `source` out of My music at once, before VK has answered.
    fn hide_removed_rows(&mut self, source: &Track) -> HiddenRows {
        self.detach_library_queue();
        let mut keys = self.removal_identities(source, &[]);
        keys.retain(|key| !self.removed_from_library.contains(key));
        let rows = self
            .library
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| {
                keys.contains(&track.key())
                    || track
                        .library_source_key
                        .is_some_and(|key| keys.contains(&key))
            })
            .map(|(index, track)| (index, index < self.library.fresh_prefix, track.clone()))
            .collect();
        self.removed_from_library.extend(keys.iter().copied());
        self.reconcile_library_removals();
        self.synchronize_order();
        HiddenRows {
            keys: keys.into_iter().collect(),
            rows,
        }
    }

    /// Puts back what `hide_removed_rows` took out, each row in its place.
    fn show_hidden_rows(&mut self, hidden: HiddenRows) {
        for key in &hidden.keys {
            self.removed_from_library.remove(key);
        }
        for (index, fresh, row) in hidden.rows {
            let library = &mut self.library;
            if library.tracks.iter().any(|track| track.key() == row.key()) {
                continue;
            }
            let index = index.min(library.tracks.len());
            if fresh && index <= library.fresh_prefix {
                library.fresh_prefix += 1;
            }
            library.tracks.insert(index, row);
        }
        self.track_view_cache.invalidate();
        self.synchronize_order();
    }

    pub(super) fn update_known_tracks(&mut self, mut update: impl FnMut(&mut Track)) {
        self.track_view_cache.invalidate();
        for track in self
            .library
            .tracks
            .iter_mut()
            .chain(self.library_search.tracks_mut())
            .chain(self.recent.iter_mut())
            .chain(self.play_queue.iter_mut().flatten())
            .chain(self.queued_tracks.values_mut())
            .chain(self.playing.iter_mut())
        {
            update(track);
        }
        for page in self.details.values_mut() {
            let tracks = match Arc::make_mut(page) {
                DetailPage::Artist(page) => &mut page.tracks,
                DetailPage::Album(page) | DetailPage::Playlist(page) => &mut page.tracks,
                DetailPage::Owner(page) => &mut page.tracks,
            };
            for track in tracks {
                update(track);
            }
        }
        for track in self
            .artist_popular
            .values_mut()
            .flat_map(|cached| &mut cached.tracks)
        {
            update(track);
        }
        for result in self
            .search
            .results
            .iter_mut()
            .chain(&mut self.search.typed.results)
            .chain(self.search.cache.values_mut())
        {
            let result = Arc::make_mut(result);
            let found = result.lyrics.iter_mut().map(|found| &mut found.track);
            for track in result.tracks.iter_mut().chain(found) {
                update(track);
            }
        }
    }

    pub(super) fn reconcile_library_removals(&mut self) {
        self.track_view_cache.invalidate();
        // Offset counts VK rows, including removed rows returned by an older
        // request. Only the fresh prefix is adjusted when hiding those rows.
        let mut index = 0;
        let mut removed_prefix = 0;
        self.library.tracks.retain(|track| {
            let remove = self.removed_from_library.contains(&track.key())
                || track
                    .library_source_key
                    .is_some_and(|key| self.removed_from_library.contains(&key));
            if remove && index < self.library.fresh_prefix {
                removed_prefix += 1;
            }
            index += 1;
            !remove
        });
        self.library.fresh_prefix = self.library.fresh_prefix.saturating_sub(removed_prefix);
    }

    pub(super) fn apply_library_change(
        &mut self,
        ctx: &egui::Context,
        source: &Track,
        change: LibraryChange,
    ) {
        let mut identities = HashSet::from([source.key()]);
        identities.extend(source.library_source_key);
        match change {
            LibraryChange::AlreadyAdded => {
                for key in &identities {
                    self.removed_from_library.remove(key);
                }
                self.update_known_tracks(|track| {
                    if identities.contains(&track.key())
                        || track
                            .library_source_key
                            .is_some_and(|key| identities.contains(&key))
                    {
                        track.library_liked = Some(true);
                    }
                });
            }
            LibraryChange::Added(owned) => {
                identities.insert(owned);
                for key in &identities {
                    self.like_aliases.insert(*key, owned);
                    self.removed_from_library.remove(key);
                }
                let confirmed_source = source
                    .library_source_key
                    .or_else(|| (source.key() != owned).then_some(source.key()));
                if let Some(saved) = self
                    .library
                    .tracks
                    .iter_mut()
                    .find(|track| track.key() == owned)
                {
                    saved.library_source_key = confirmed_source;
                } else {
                    let mut saved = source.clone();
                    saved.owner_id = owned.0;
                    saved.id = owned.1;
                    saved.url = None;
                    // The source's date is its release or when it joined
                    // another list; this copy was added to My music now.
                    saved.added = Some(chrono::Utc::now().timestamp());
                    saved.library_liked = Some(true);
                    saved.library_source_key = confirmed_source;
                    saved.release_key = source
                        .release_key
                        .or_else(|| (source.key() != owned).then_some(source.key()));
                    self.library.tracks.insert(0, saved);
                    self.library.fresh_prefix += 1;
                }
                self.update_known_tracks(|track| {
                    if identities.contains(&track.key())
                        || track
                            .library_source_key
                            .is_some_and(|key| identities.contains(&key))
                    {
                        track.library_liked = Some(true);
                    }
                });
            }
            LibraryChange::Removed(owned) => {
                let identities = self.removal_identities(source, &owned);
                self.detach_library_queue();
                self.removed_from_library.extend(identities.iter().copied());
                self.like_aliases.retain(|alias, owned| {
                    !identities.contains(alias) && !identities.contains(owned)
                });
                self.update_known_tracks(|track| {
                    if identities.contains(&track.key())
                        || track
                            .library_source_key
                            .is_some_and(|key| identities.contains(&key))
                    {
                        track.library_liked = Some(false);
                    }
                });
                self.reconcile_library_removals();
            }
        }
        self.save_library(ctx);
        self.save_recent(ctx);
        self.synchronize_order();
        // Membership edits can invalidate VK's opaque catalog continuation.
        // Rebase it after an older page finishes, keeping the visible cache.
        self.library_refresh_due = true;
        self.library_check.library_changed();
    }

    pub(super) fn poll_like(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.like_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let mut request = self.like_request.take().expect("Active library action");
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        // From here on VK's answer decides: a removal it confirms goes again
        // below, one it refused stays as it was.
        let returned = request.hidden.take().is_some_and(|hidden| {
            let rows = !hidden.rows.is_empty();
            self.show_hidden_rows(hidden);
            rows
        });
        if result.is_err() {
            self.heart_break = None;
            icons::forget_left_heart(ctx);
            if returned {
                // The list may have been saved without them meanwhile.
                self.save_library(ctx);
            }
        }
        match result {
            Ok(change) => {
                let undo = match &change {
                    LibraryChange::Removed(owned) => {
                        self.removal_undo(request.owner, &request.source, owned)
                    }
                    LibraryChange::Added(owned) => {
                        if let Some(index) = request.restore_index {
                            self.reinsert_library_row(&request.source, *owned, index);
                        }
                        None
                    }
                    LibraryChange::AlreadyAdded => None,
                };
                self.apply_library_change(ctx, &request.source, change);
                if let Some(undo) = undo {
                    self.track_menu_notice = Some((
                        self.language
                            .text("Трек удалён из моей музыки", "Removed from My music")
                            .into(),
                        undo.until,
                    ));
                    self.library_undo = Some(undo);
                }
            }
            Err(ApiError::Canceled) => {}
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("like", error);
            }
            Err(error) => self.like_error = Some(error),
        }
        ctx.request_repaint();
    }

    /// The owned row a removal deleted, so its notice can restore it. VK
    /// restores only the account's own copy.
    fn removal_undo(
        &self,
        owner: i64,
        source: &Track,
        owned: &[(i64, i64)],
    ) -> Option<LibraryUndo> {
        let mut identities: HashSet<_> = owned.iter().copied().collect();
        identities.insert(source.key());
        identities.extend(source.library_source_key);
        identities.extend(self.owned_library_key(source));
        let (index, row) = match self
            .library
            .tracks
            .iter()
            .position(|track| track.owner_id == owner && identities.contains(&track.key()))
        {
            Some(index) => {
                let mut row = self.library.tracks[index].clone();
                if row.key() != source.key() {
                    // Restoring it fills the heart pressed, too.
                    row.library_source_key = row.library_source_key.or(Some(source.key()));
                }
                (Some(index), row)
            }
            None => {
                let key = owned
                    .iter()
                    .copied()
                    .chain(self.owned_library_key(source))
                    .chain(std::iter::once(source.key()))
                    .find(|key| key.0 == owner)?;
                let mut row = source.clone();
                if row.key() != key {
                    row.library_source_key = row.library_source_key.or(Some(source.key()));
                }
                (row.owner_id, row.id) = key;
                row.url = None;
                (None, row)
            }
        };
        Some(LibraryUndo {
            owner,
            row,
            index,
            until: Instant::now() + Duration::from_secs(5),
        })
    }

    /// An undone removal returns to its old place instead of the top.
    fn reinsert_library_row(&mut self, row: &Track, owned: (i64, i64), index: usize) {
        if self.library.tracks.iter().any(|track| track.key() == owned) {
            return;
        }
        let mut row = row.clone();
        (row.owner_id, row.id) = owned;
        row.library_liked = Some(true);
        let index = index.min(self.library.tracks.len());
        if index <= self.library.fresh_prefix {
            self.library.fresh_prefix += 1;
        }
        self.library.tracks.insert(index, row);
        self.track_view_cache.invalidate();
    }

    /// "Undo" in the removal notice: VK restores the deleted copy.
    pub(super) fn undo_library_removal(&mut self, ctx: &egui::Context) {
        let Some(undo) = self.library_undo.take() else {
            return;
        };
        if self.demo
            || self.like_request.is_some()
            || self.playlist_add_request.is_some()
            || !self.search_ready()
        {
            return;
        }
        let Some(session) = &self.session else { return };
        if session.profile.id != undo.owner {
            return;
        }
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = undo.owner;
        let key = undo.row.key();
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker_ctx = self.repaint_target.with_context(ctx);
        self.like_error = None;
        match thread::Builder::new()
            .name("vk-library-restore".into())
            .spawn(move || {
                let result = client
                    .restore_to_library(owner, key, &worker_cancel)
                    .map(LibraryChange::Added);
                let _ = sender.send(result);
                worker_ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.move_hearts(ctx, &undo.row, true);
                self.like_request = Some(LikeRequest {
                    owner,
                    source: undo.row,
                    adding: true,
                    hidden: None,
                    restore_index: Some(undo.index.unwrap_or(0)),
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.like_error = Some(ApiError::Network),
        }
    }

    /// In fullscreen lyrics every track that starts playing, by hand or on
    /// its own, gets its metadata once more, even if fetched before: the
    /// queue's copy may have only a list row's small cover, and the large
    /// album cover comes with the metadata.
    pub(super) fn fullscreen_metadata_key(&mut self) -> Option<(i64, i64)> {
        // The mini player's cover is as large as its window.
        if !self.lyrics.fullscreen && !self.mini.open {
            self.fullscreen_metadata = None;
            return None;
        }
        let key = self.playing.as_ref().map(Track::key)?;
        if self.fullscreen_metadata == Some(key) {
            return None;
        }
        self.metadata_attempted.remove(&key);
        Some(key)
    }

    /// `background`: a fill for rows on screen or dates, paced behind what
    /// the user is waiting for (`pace`); the playing track's own is not.
    pub(super) fn hydrate_metadata(
        &mut self,
        ctx: &egui::Context,
        keys: Vec<(i64, i64)>,
        background: bool,
    ) {
        if self.demo || self.metadata_request.is_some() {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let mut unique = HashSet::new();
        let keys: Vec<_> = keys
            .into_iter()
            // Local tracks are not VK's to describe.
            .filter(|key| {
                !crate::audio::local_music::is_local_key(*key)
                    && !self.metadata_attempted.contains(key)
                    && unique.insert(*key)
            })
            .take(100)
            .collect();
        if keys.is_empty() || self.metadata_retry.resting() {
            return;
        }
        let owner = session.profile.id;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.metadata_attempted.extend(keys.iter().copied());
        self.metadata_retry.asked.clone_from(&keys);
        if let Ok(worker) = thread::Builder::new()
            .name("vk-track-metadata".into())
            .spawn(move || {
                let fetch = || client.tracks_metadata(owner, &keys, &worker_cancel);
                let result = if background {
                    crate::vk::pace::background(fetch)
                } else {
                    fetch()
                };
                let _ = sender.send(result);
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.metadata_request = Some(MetadataRequest {
                owner,
                canceled,
                receiver,
            });
        }
    }

    /// My music comes from VK's website without dates. While it is open,
    /// fill them 100 tracks at a time from the API, which reports when the
    /// account's own copy was added; this enables "Date added".
    pub(super) fn hydrate_library_dates(&mut self, ctx: &egui::Context) {
        if self.demo || self.metadata_request.is_some() || self.settings_open {
            return;
        }
        let Some(owner) = self.session.as_ref().map(|session| session.profile.id) else {
            return;
        };
        // My music, or an own playlist: its own copies' dates come the same way.
        let tracks: &[Track] = if self.page == MusicPage::Library {
            &self.library.tracks
        } else if self.own_playlist().is_some() {
            self.view_tracks()
        } else {
            return;
        };
        let keys: Vec<_> = tracks
            .iter()
            .filter(|track| {
                track.added.is_none()
                    && track.owner_id == owner
                    && !self.metadata_attempted.contains(&track.key())
            })
            .map(Track::key)
            .take(100)
            .collect();
        if !keys.is_empty() {
            self.hydrate_metadata(ctx, keys, true);
        }
    }

    pub(super) fn poll_metadata(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.metadata_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let request = self
            .metadata_request
            .take()
            .expect("Active metadata request");
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        let fresh = match result {
            Ok(tracks) => tracks,
            Err(error @ ApiError::WrongAccount) => {
                self.reset();
                self.auth_error = Some(UiError::Music(error));
                return;
            }
            Err(error) => {
                self.metadata_retry
                    .failed(&error, &mut self.metadata_attempted);
                return;
            }
        };
        let fresh: HashMap<_, _> = fresh
            .into_iter()
            .map(|track| (track.key(), track))
            .collect();
        // What the playing track's metadata says of its album cover: the
        // fullscreen cover is that one, large.
        if let Some(metadata) = self
            .playing
            .as_ref()
            .and_then(|track| fresh.get(&track.key()))
        {
            let album = match &metadata.album {
                Some(album) if album.cover_url.is_some() => "album with a cover",
                Some(_) => "album without a cover",
                None => "no album",
            };
            crate::diagnostics::event("metadata", &format!("playing track: {album}"));
        }
        self.track_view_cache.invalidate();
        let removed = &self.removed_from_library;
        let added = &self.like_aliases;
        // `library`: a My music row, whose own copy's VK date outranks any
        // date it brought from elsewhere. A playlist row keeps its own date.
        let enrich = |track: &mut Track, library: bool| {
            let Some(metadata) = fresh.get(&track.key()) else {
                return false;
            };
            let mut changed = false;
            if !metadata.artists.is_empty() && metadata.artists != track.artists {
                track.artists = metadata.artists.clone();
                changed = true;
            }
            if metadata.subtitle.is_some() && metadata.subtitle != track.subtitle {
                track.subtitle = metadata.subtitle.clone();
                changed = true;
            }
            if metadata.unavailable.is_some() && metadata.unavailable != track.unavailable {
                track.unavailable = metadata.unavailable;
                changed = true;
            }
            if metadata.album.is_some() && metadata.album != track.album {
                track.album = metadata.album.clone();
                changed = true;
            }
            if track.release_key.is_none() && metadata.release_key.is_some() {
                track.release_key = metadata.release_key;
                changed = true;
            }
            if let Some(native_liked) = metadata.library_liked {
                let liked = if removed.contains(&track.key())
                    || track
                        .library_source_key
                        .is_some_and(|key| removed.contains(&key))
                {
                    false
                } else if added.contains_key(&track.key())
                    || track
                        .library_source_key
                        .is_some_and(|key| added.contains_key(&key))
                {
                    true
                } else {
                    native_liked
                };
                if track.library_liked != Some(liked) {
                    track.library_liked = Some(liked);
                    changed = true;
                }
            }
            if track.cover_url.is_none() && metadata.cover_url.is_some() {
                track.cover_url = metadata.cover_url.clone();
                changed = true;
            }
            // An own copy's VK date is when it was added to My music.
            if metadata.added.is_some()
                && metadata.added != track.added
                && (library || track.added.is_none())
                && track.owner_id == request.owner
            {
                track.added = metadata.added;
                changed = true;
            }
            changed
        };
        let mut library_changed = false;
        for track in &mut self.library.tracks {
            library_changed |= enrich(track, true);
        }
        for track in self
            .recent
            .iter_mut()
            .chain(self.library_search.tracks_mut())
            .chain(self.play_queue.iter_mut().flatten())
            .chain(self.queued_tracks.values_mut())
            .chain(self.playing.iter_mut())
        {
            enrich(track, false);
        }
        for page in self.details.values_mut() {
            let tracks = match Arc::make_mut(page) {
                DetailPage::Artist(page) => &mut page.tracks,
                DetailPage::Album(page) | DetailPage::Playlist(page) => &mut page.tracks,
                DetailPage::Owner(page) => &mut page.tracks,
            };
            for track in tracks {
                enrich(track, false);
            }
        }
        for track in self
            .artist_popular
            .values_mut()
            .flat_map(|cached| &mut cached.tracks)
        {
            enrich(track, false);
        }
        for result in self
            .search
            .results
            .iter_mut()
            .chain(&mut self.search.typed.results)
            .chain(self.search.cache.values_mut())
        {
            for track in &mut Arc::make_mut(result).tracks {
                enrich(track, false);
            }
        }
        if library_changed {
            self.save_library(ctx);
        }
        self.apply_playlist_dates();
        ctx.request_repaint();
    }
}
