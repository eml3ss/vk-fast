use super::*;

#[cfg(test)]
mod tests;

/// A preloaded track as its start takes it over: the cancel flag and result
/// channel of a regular search.
struct TakenPreload {
    cancel: Arc<AtomicBool>,
    receiver: ResolveReceiver,
    /// The player holds it, paused and ready.
    opened: bool,
}

/// When VK is asked for a track that is stored, but not in the chosen quality.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    /// Before it plays: there is time for that.
    First,
    /// While the stored file plays already (`ResolvedTrack::stand_in`).
    Later,
    /// First, and for a fresh link: the last one did not work.
    Again,
}

impl MusicApp {
    pub(super) fn stop_playback(&mut self) {
        self.listening_position();
        let ctx = self.ui_context.clone();
        self.set_lyrics_fullscreen(&ctx, false);
        self.lyrics.clear_track();
        self.lyrics.open = false;
        self.discord_rpc.clear();
        self.unavailable_playback.clear();
        self.playlist_controls.cancel_play();
        if let Some(cancel) = self.playback_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.playback_pending = None;
        self.pause_after_resolve = false;
        self.drop_preload();
        self.player.stop();
        self.playing = None;
        self.play_queue = None;
        self.play_order.clear_queued();
        self.queued_tracks.clear();
        self.queue_ui = queue_app::PanelState::default();
        self.play_order.reset_source(&[], None);
        self.queue_origin = None;
        self.queue_place = None;
        self.playback_error = None;
        self.seek_position = None;
        self.resume_position = None;
        self.time_slots = None;
        self.finished_handled = false;
        self.advance_on_load = false;
    }

    pub(super) fn restore_playback_resume(
        &mut self,
        owner: i64,
        saved: Option<playback_resume::Snapshot>,
    ) {
        let Some(saved) = saved else { return };
        let local = crate::audio::local_music::is_local_key(saved.track.key());
        if self.demo
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != owner)
            || (!local && (saved.track.id <= 0 || saved.track.owner_id == 0))
            || !saved.position.is_finite()
            || saved.position < 0.0
        {
            return;
        }
        if local {
            // Known by its key alone: the scanned folder gives the track, now
            // or once the scan is done (`resume_local_file`).
            self.local.resume = Some(saved);
            self.resume_local_file();
            return;
        }
        self.resume_saved(saved);
    }

    /// Reopens with `saved`: its track paused at its place, and its queue.
    pub(super) fn resume_saved(&mut self, mut saved: playback_resume::Snapshot) {
        let right_panel = self.right_panel_state();
        self.stop_playback();
        self.restore_right_panel_state(right_panel);
        // Credentials and stream URLs are always resolved afresh after Play;
        // a local file's link is its path.
        if !crate::audio::local_music::is_local_key(saved.track.key()) {
            saved.track.url = None;
        }
        if let Some(album) = &mut saved.track.album {
            album.access_key = None;
        }
        let position = bounded_track_position(saved.position, saved.track.duration);
        let key = saved.track.key();
        self.selected = Some(key);
        self.playing = Some(saved.track.clone());
        let mut queue = saved.queue.take().unwrap_or_default();
        // Home's collections were not playlists of their own once.
        if let Some(playlist) = queue.origin.strip_prefix("collection:") {
            queue.origin = format!("playlist:{playlist}");
        }
        self.queue_place = queue
            .place
            .take()
            .map(|place| restored_place(&queue.origin, place));
        let in_library = self.library.tracks.iter().any(|track| track.key() == key);
        if queue.tracks.iter().any(|track| track.key() == key) {
            // The source it played from, such as an artist's page.
            self.play_queue = Some(queue.tracks);
            self.queue_origin = Some(queue.origin);
        } else if queue.tracks.is_empty() && in_library {
            self.queue_origin = Some(if queue.origin.is_empty() {
                "library".into()
            } else {
                queue.origin
            });
        } else if !in_library {
            self.play_queue = Some(vec![saved.track]);
            self.queue_origin = Some("resume".into());
        }
        self.resume_position = Some(position);
        self.synchronize_order();
        for mut track in queue.added {
            track.url = None;
            if self.play_order.enqueue(track.key()) {
                self.queued_tracks.insert(track.key(), track);
            }
        }
        for mut track in queue.at_end {
            track.url = None;
            if self.play_order.append(track.key()) {
                self.queued_tracks.insert(track.key(), track);
            }
        }
    }

    /// Whether play/pause signs show Pause: playing or loading, or a track
    /// on its way — its link being found, a retry due, an advance waiting
    /// for tracks to load. Switching tracks passes through "stopped" while
    /// the next link is found; counting that as stopped flipped every sign
    /// to Play and straight back.
    pub(super) fn shows_pause(&self) -> bool {
        matches!(
            self.playback_snapshot().state,
            PlaybackState::Playing | PlaybackState::Loading
        ) || (self.playback_pending.is_some() && !self.pause_after_resolve)
            || self.playback_retry.retry_due()
            || self.mix_advance
            || self.advance_on_load
    }

    pub(super) fn playback_snapshot(&self) -> crate::audio::playback::Snapshot {
        let mut snapshot = self.player.snapshot();
        if let Some(position) = self.resume_position.filter(|_| self.playing.is_some()) {
            snapshot.position = position;
            snapshot.buffered_until = position;
            snapshot.state = if self.playback_pending.is_some() && !self.pause_after_resolve {
                PlaybackState::Loading
            } else {
                PlaybackState::Paused
            };
        }
        snapshot
    }

    pub(super) fn commit_playback_seek(&mut self, position: f64) {
        let Some(track) = &self.playing else { return };
        let position = bounded_track_position(position, track.duration);
        // Seeking into the seconds where the crossfade would already have
        // begun cancels it for this track: it plays to its end and the next
        // one starts as usual. Seeking back before them restores it.
        let starts_at = f64::from(track.duration) - f64::from(self.crossfade_seconds);
        self.crossfade_skipped = (self.crossfade && position >= starts_at).then(|| track.key());
        // A seek ends a crossfade under way outright: the next track, if it
        // is still loading, starts without one, and nothing stays preloaded.
        // Without crossfades the end stays where it is: a seek within the
        // last seconds keeps the next track, one back before them drops it.
        self.crossfade_until = None;
        if self.crossfade || position + PRELOAD_SECONDS < f64::from(track.duration) {
            self.drop_preload();
        }
        self.system_media.position_changed();
        if self.resume_position.is_some() {
            self.resume_position = Some(position);
        } else {
            self.player.seek(position);
        }
    }

    pub(super) fn playback_resume_snapshot(&self) -> Option<(i64, playback_resume::Snapshot)> {
        if self.demo {
            return None;
        }
        let owner = self.session.as_ref()?.profile.id;
        let track = self.playing.clone()?;
        let local = crate::audio::local_music::is_local_key(track.key());
        if owner <= 0 || (!local && (track.id <= 0 || track.owner_id == 0)) {
            return None;
        }
        let position = self
            .resume_position
            .unwrap_or_else(|| self.player.snapshot().position);
        if !position.is_finite() || position < 0.0 {
            return None;
        }
        Some((
            owner,
            playback_resume::Snapshot {
                position: bounded_track_position(position, track.duration),
                queue: Some(self.saved_queue(track.key())),
                track,
            },
        ))
    }

    /// The queue to reopen with: its source (My music is cached apart, so
    /// it saves no tracks) around the current track, and the added tracks.
    fn saved_queue(&self, current: (i64, i64)) -> playback_resume::Queue {
        let tracks = self.play_queue.as_deref().map_or_else(Vec::new, |tracks| {
            let at = tracks
                .iter()
                .position(|track| track.key() == current)
                .unwrap_or(0);
            // Keep some history before the current track and the rest ahead.
            let start = at
                .saturating_sub(playback_resume::MAX_QUEUE / 10)
                .min(tracks.len().saturating_sub(playback_resume::MAX_QUEUE));
            tracks
                .iter()
                .skip(start)
                .take(playback_resume::MAX_QUEUE)
                .cloned()
                .collect()
        });
        let added = self
            .play_order
            .queued()
            .iter()
            .filter_map(|entry| self.queued_tracks.get(&entry.key).cloned())
            .take(playback_resume::MAX_ADDED)
            .collect();
        let at_end = self
            .play_order
            .tail()
            .iter()
            .filter_map(|entry| self.queued_tracks.get(&entry.key).cloned())
            .take(playback_resume::MAX_ADDED)
            .collect();
        playback_resume::Queue {
            origin: self
                .queue_origin
                .clone()
                .unwrap_or_else(|| "library".into()),
            tracks,
            added,
            at_end,
            place: self
                .queue_place
                .as_ref()
                .filter(|place| self.queue_origin.as_ref() == Some(&place.origin))
                .map(saved_place),
        }
    }

    pub(super) fn play_track(&mut self, ctx: &egui::Context, key: (i64, i64)) {
        self.play_track_at(ctx, key, 0.0);
    }

    pub(super) fn play_track_at(&mut self, ctx: &egui::Context, key: (i64, i64), position: f64) {
        self.playback_retry.starting();
        self.playlist_controls.cancel_play();
        self.mix_advance = false;
        if self.demo {
            return;
        }
        let Some(track) = self.known_track(key) else {
            return;
        };
        let Some(cache_key) = self.cache_key(&track) else {
            return;
        };
        if track.unavailable == Some(true) {
            crate::diagnostics::event("playback", "play_request: explicit_provider_restriction");
            self.reject_unavailable_track(ctx, key, false);
            return;
        }
        // A blocked artist's track is skipped quietly, like an unavailable one.
        if self.blocked_artists.blocks(&track) {
            crate::diagnostics::event("playback", "play_request: blocked_artist; skipped");
            self.skipping_blocked = true;
            self.reject_unavailable_track(ctx, key, false);
            self.skipping_blocked = false;
            return;
        }
        crate::diagnostics::event("playback", "play_request: resolve_start");
        let keys = self.playback_keys();
        self.play_order.sync(&keys, Some(key));
        self.play_order.record_played(key);
        self.listening_changes();
        self.quality_switch = None;
        self.quality_stand_in = false;
        if let Some(cancel) = self.playback_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        // Resolved ahead for this very track to follow: no new request.
        let preloaded = self.take_preload(key);
        let cancel = preloaded.as_ref().map_or_else(
            || Arc::new(AtomicBool::new(false)),
            |preloaded| preloaded.cancel.clone(),
        );
        self.playback_cancel = Some(cancel.clone());
        // A crossfade keeps the ending track audible while this one loads,
        // and one the player holds ready replaces the ended track by itself:
        // a stop would close it.
        let opened = preloaded.as_ref().is_some_and(|preloaded| preloaded.opened);
        if !self.crossfading() && !opened {
            self.player.stop();
        }
        self.playback_pending = None;
        self.pause_after_resolve = false;
        self.playback_error = None;
        self.selected = Some(key);
        let mut track = track.clone();
        if let Some(known) = &self.playing {
            track.keep_known_metadata(known);
        }
        self.playing = Some(track.clone());
        self.seek_position = None;
        self.resume_position = Some(bounded_track_position(position, track.duration));
        self.time_slots = None;
        self.finished_handled = false;
        self.crossfade_skipped = None;
        self.advance_on_load = false;
        if let Some(preloaded) = preloaded {
            self.playback_pending = Some(preloaded.receiver);
            ctx.request_repaint();
            return;
        }
        // One more try after a failure (`playback_retry`) takes the other
        // media server VK names for the track.
        let ask = if self.playback_retry.retried {
            Ask::Again
        } else {
            Ask::Later
        };
        match self.spawn_resolve(ctx, track, cache_key, cancel, ask) {
            Some(receiver) => self.playback_pending = Some(receiver),
            None => self.playback_error = Some(UiError::WorkerStart),
        }
    }

    /// The account `key` plays under. A local file plays without VK.
    pub(super) fn playback_account(&self, key: (i64, i64)) -> Option<i64> {
        match &self.session {
            Some(session) => Some(session.profile.id),
            None => crate::audio::local_music::is_local_key(key).then_some(0),
        }
    }

    /// The track with `key` among those the app holds.
    pub(super) fn known_track(&self, key: (i64, i64)) -> Option<Track> {
        self.play_queue
            .iter()
            .flat_map(|tracks| tracks.iter())
            .chain(self.library.tracks.iter())
            .chain(self.local.tracks.iter())
            .chain(self.recent.iter())
            .chain(self.queued_tracks.get(&key))
            .chain(self.playing.iter())
            .find(|track| track.key() == key)
            .cloned()
    }

    /// Finds `track`'s audio in the background: the complete cache, VK, or
    /// the track's own link.
    pub(super) fn spawn_resolve(
        &mut self,
        ctx: &egui::Context,
        track: Track,
        cache_key: CacheKey,
        cancel: Arc<AtomicBool>,
        question: Ask,
    ) -> Option<ResolveReceiver> {
        let key = track.key();
        let music = self
            .session
            .as_ref()
            .and_then(|session| session.music.clone());
        let owner = self
            .session
            .as_ref()
            .map_or(0, |session| session.profile.id);
        let cache = self.audio_cache.clone();
        let wanted = quality_app::Wanted::to_play(self.quality);
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-resolve-audio".into())
            .spawn(move || {
                let result = (|| {
                    // A file on this computer plays as it is: no cache, no VK.
                    if crate::audio::local_music::is_local(&track) {
                        crate::diagnostics::event("playback", "resolve: local_file");
                        return match track.url.clone() {
                            Some(url) => Ok(ResolvedTrack {
                                track,
                                link: Some(url).into(),
                                cache_key,
                                stand_in: false,
                            }),
                            None => Err(UiError::NoStream),
                        };
                    }
                    let complete = cache.as_ref().is_some_and(|cache| {
                        cache
                            .complete_frames(&cache_key)
                            .ok()
                            .flatten()
                            .is_some_and(|frames| {
                                crate::audio::playback::completed_duration_plausible(
                                    frames,
                                    cache_key.duration,
                                ) && cache.contains_range(&cache_key, 0, frames).unwrap_or(false)
                            })
                    });
                    if cancel.load(Ordering::Acquire) {
                        return Err(UiError::Interrupted);
                    }
                    if complete {
                        crate::diagnostics::event("playback", "resolve: complete_pcm_cache");
                        return Ok(ResolvedTrack {
                            track,
                            link: Default::default(),
                            cache_key,
                            stand_in: false,
                        });
                    }
                    // The original file kept whole plays from disk too.
                    // One in another quality does not wait for VK to say
                    // whether it has a better one: that is asked behind it.
                    let reachable =
                        question != Ask::Later && music.as_ref().is_some_and(ApiClient::verified);
                    let (cache_key, link) =
                        quality_app::find(cache.as_ref(), cache_key, wanted, reachable, || {
                            let Some(music) = music else {
                                return own_link(&track);
                            };
                            let first = if question == Ask::Again {
                                music.resolve_retry(key, &cancel)
                            } else {
                                music.resolve_cached(key, &cancel)
                            };
                            match first {
                                // VK may want the sign-in renewed first: the
                                // viewer page renews it as a browser would, and
                                // a session confirmed alive gets one more try.
                                Err(ApiError::Expired) => {
                                    match music.confirm_expired(owner, ApiError::Expired) {
                                        ApiError::Temporary => {
                                            crate::diagnostics::event(
                                                "playback",
                                                "resolve: session_confirmed; retry",
                                            );
                                            music.resolve_cached(key, &cancel)
                                        }
                                        error => Err(error),
                                    }
                                }
                                result => result,
                            }
                            .map_err(UiError::Music)
                        })?;
                    let stand_in = !reachable
                        && link.url.is_none()
                        && !wanted.enough.contains(&cache_key.format);
                    Ok(ResolvedTrack {
                        track,
                        link,
                        cache_key,
                        stand_in,
                    })
                })();
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                Some(receiver)
            }
            Err(_) => None,
        }
    }

    pub(super) fn playback_keys(&self) -> Vec<(i64, i64)> {
        self.play_queue
            .as_deref()
            .unwrap_or(&self.library.tracks)
            .iter()
            .filter(|track| track.unavailable != Some(true))
            .map(Track::key)
            .collect()
    }

    pub(super) fn synchronize_order(&mut self) {
        let current = self.playing.as_ref().map(Track::key).or(self.selected);
        let keys: Vec<_> = self
            .play_queue
            .as_deref()
            .unwrap_or(&self.library.tracks)
            .iter()
            .filter(|track| track.unavailable != Some(true) || Some(track.key()) == current)
            .map(Track::key)
            .collect();
        self.play_order.sync(&keys, current);
    }

    pub(super) fn view_queue_origin(&self) -> String {
        match &self.page {
            MusicPage::Recent => "recent".into(),
            MusicPage::Search(query) => format!("search:{query}"),
            MusicPage::Artist(_)
            | MusicPage::Album(_)
            | MusicPage::Playlist(_)
            | MusicPage::Owner(_)
            | MusicPage::TrackAlbum(_, _) => self.page.detail_key().unwrap_or_default(),
            MusicPage::Home | MusicPage::Library => "library".into(),
            MusicPage::ArtistLibrary(artist) => format!("artist-library:{}", artist.id),
            MusicPage::ArtistPopular(artist) => format!("artist-popular:{}", artist.id),
            MusicPage::ArtistDiscography(artist) => {
                format!("artist-discography:{}", artist.id)
            }
            MusicPage::LocalFiles => "local".into(),
            MusicPage::Explore(_) => "explore".into(),
        }
    }

    pub(super) fn replace_play_queue_from(&mut self, queue: Option<Vec<Track>>, origin: String) {
        let same_source = self.queue_origin.as_ref() == Some(&origin);
        if origin == self.view_queue_origin() {
            self.name_queue(&origin, &self.page.clone());
        }
        self.play_queue = queue;
        self.queue_unfinished = origin == self.view_queue_origin() && self.list_unfinished();
        self.queue_origin = Some(origin);
        let keys = self.playback_keys();
        if same_source {
            self.play_order.sync(
                &keys,
                self.playing.as_ref().map(Track::key).or(self.selected),
            );
        } else {
            self.play_order.reset_source(&keys, None);
        }
    }

    pub(super) fn replace_play_queue(&mut self, queue: Option<Vec<Track>>) {
        let origin = if queue.is_none() {
            "library".into()
        } else {
            self.view_queue_origin()
        };
        self.replace_play_queue_from(queue, origin);
    }

    pub(super) fn allow_queue_wrap(&self) -> bool {
        if self.mix_active {
            !self.mix_has_more
        } else {
            !self.library_queue_active() || self.library.exhausted
        }
    }

    pub(super) fn library_queue_active(&self) -> bool {
        self.play_queue.is_none() || self.queue_origin.as_deref() == Some("library")
    }

    pub(super) fn start_queue_from(
        &mut self,
        ctx: &egui::Context,
        tracks: Vec<Track>,
        origin: String,
    ) {
        self.unavailable_playback.clear();
        if tracks.is_empty() {
            return;
        }
        self.replace_play_queue_from(Some(tracks), origin);
        if let Some(first) = self.first_playback_key() {
            self.play_order.select_source(first);
            self.play_track(ctx, first);
        }
    }

    pub(super) fn start_queue(&mut self, ctx: &egui::Context, tracks: Vec<Track>) {
        self.start_queue_from(ctx, tracks, self.view_queue_origin());
    }

    pub(super) fn first_playback_key(&self) -> Option<(i64, i64)> {
        self.play_order.first().or_else(|| {
            self.play_queue
                .as_deref()
                .unwrap_or(&self.library.tracks)
                .first()
                .map(Track::key)
        })
    }

    pub(super) fn toggle_shuffle(&mut self) {
        let keys = self.playback_keys();
        self.play_order.set_shuffle(
            !self.play_order.shuffle(),
            &keys,
            self.playing.as_ref().map(Track::key).or(self.selected),
        );
        self.save_playback_modes();
    }

    pub(super) fn save_playback_modes(&mut self) {
        self.playback_modes_writer
            .save(self.play_order.shuffle(), self.play_order.repeat());
    }

    pub(super) fn cancel_delayed_advance(&mut self) {
        self.unavailable_playback.clear();
        self.playlist_controls.cancel_play();
        self.cancel_mix_start();
        self.mix_advance = false;
        self.advance_on_load = false;
    }

    /// There is something to control: VK's music, or local files, which play
    /// without an account.
    pub(super) fn playback_ready(&self) -> bool {
        !self.demo
            && (self.session.is_some()
                || self.play_order.has_added()
                || self
                    .playing
                    .as_ref()
                    .or_else(|| self.view_tracks().first())
                    .is_some_and(crate::audio::local_music::is_local))
    }

    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.qr_open
            || self.password_login.open
            || self.mix_settings.open
            || self.recommendations.open
            || self.playlist_create_form.is_some()
            || self.playlist_controls.has_modal()
            || egui::Popup::is_any_open(ctx)
            || ctx.data(|data| data.get_temp::<u64>(egui::Id::new("player-pointer-release-frame")))
                == Some(ctx.cumulative_frame_nr())
        {
            return;
        }
        let commands = keybinds::read(ctx);
        for command in commands {
            match command {
                keybinds::Command::Volume(delta) => self.nudge_volume(delta),
                keybinds::Command::Seek(seconds) => self.seek_by(seconds),
                keybinds::Command::TogglePause if self.playback_ready() => {
                    self.toggle_playback(ctx)
                }
                keybinds::Command::Previous if self.playback_ready() => self.previous_track(ctx),
                keybinds::Command::Next if self.playback_ready() => self.next_track(ctx),
                keybinds::Command::Reload if !self.demo && self.session.is_some() => {
                    self.reload_page(ctx)
                }
                keybinds::Command::Find => self.list_search.ask(ctx),
                keybinds::Command::Page(direction) => {
                    self.page_key = Some((direction, ctx.input(|input| input.time)));
                    self.key_scroll(ctx, crate::ui::autoscroll::KeyScroll::Page(direction));
                }
                keybinds::Command::Top => {
                    self.scrolling.stop();
                    self.key_scroll(ctx, crate::ui::autoscroll::KeyScroll::Top);
                }
                keybinds::Command::Bottom => {
                    self.scrolling.stop();
                    self.key_scroll(ctx, crate::ui::autoscroll::KeyScroll::Bottom);
                }
                _ => {}
            }
            ctx.request_repaint();
        }
        self.glide_page_key(ctx);
    }

    /// After a Page key's jump, holding it scrolls on smoothly at an even
    /// speed until it is released, instead of jumping page by page.
    fn glide_page_key(&mut self, ctx: &egui::Context) {
        const DELAY: f64 = 0.35;
        const SPEED: f32 = 3200.0;
        let Some((direction, since)) = self.page_key else {
            return;
        };
        let key = if direction > 0.0 {
            egui::Key::PageDown
        } else {
            egui::Key::PageUp
        };
        let (held, now, dt) = ctx.input(|input| (input.key_down(key), input.time, input.stable_dt));
        if !held || ctx.egui_wants_keyboard_input() {
            self.page_key = None;
            return;
        }
        if now - since >= DELAY {
            let points = direction * SPEED * dt.min(0.05);
            self.key_scroll(ctx, crate::ui::autoscroll::KeyScroll::Glide(points));
        }
        ctx.request_repaint();
    }

    /// Page Up/Down, Home and End scroll the list under the pointer, or the
    /// page when the pointer is elsewhere.
    fn key_scroll(&self, ctx: &egui::Context, scroll: crate::ui::autoscroll::KeyScroll) {
        let window = ctx.content_rect();
        let anchor = ctx
            .input(|input| input.pointer.hover_pos())
            .filter(|point| window.contains(*point))
            .or_else(|| {
                self.page_rect
                    .is_positive()
                    .then(|| self.page_rect.center())
            });
        if let Some(anchor) = anchor {
            crate::ui::autoscroll::request_key_scroll(ctx, anchor, scroll);
        }
    }

    /// Ctrl+R: the same refresh as the open page's own Refresh button.
    pub(super) fn reload_page(&mut self, ctx: &egui::Context) {
        if self.settings_open {
            return;
        }
        match self.page.clone() {
            MusicPage::Home => {
                if self.home_request.is_none() && self.catalog_request.is_none() {
                    self.load_home(ctx);
                    if self.pending.is_none() {
                        self.load_page(ctx, true);
                    }
                }
            }
            MusicPage::Explore(_) => self.reload_explore(ctx),
            MusicPage::Library | MusicPage::ArtistLibrary(_) => {
                if self.pending.is_none() && self.home_request.is_none() {
                    self.refresh_library_tiles();
                    self.load_page(ctx, true);
                }
            }
            MusicPage::ArtistPopular(_) => {
                if self.artist_popular_request.is_none() {
                    self.ensure_artist_popular(ctx, true);
                }
            }
            MusicPage::ArtistDiscography(_) => {
                if self.detail_request.is_none() {
                    self.discography = discography_app::State::default();
                    self.ensure_detail(ctx, true);
                }
            }
            MusicPage::Search(query) => {
                if self.search.results_request.is_none() {
                    self.search.cache.remove(&query);
                    self.search.results = None;
                    self.search.results_error = None;
                    self.start_search_results(ctx, 0);
                }
            }
            MusicPage::Artist(_)
            | MusicPage::Album(_)
            | MusicPage::Playlist(_)
            | MusicPage::Owner(_)
            | MusicPage::TrackAlbum(..) => {
                if self.detail_request.is_none() {
                    self.ensure_detail(ctx, true);
                }
            }
            MusicPage::LocalFiles => {
                if self.local.enabled {
                    self.restart_local_scan();
                }
            }
            MusicPage::Recent => {}
        }
    }

    pub(super) fn seek_by(&mut self, seconds: f64) {
        if self.playback_pending.is_some() {
            return;
        }
        let Some(track) = &self.playing else { return };
        if track.duration == 0 {
            return;
        }
        let snapshot = self.playback_snapshot();
        if !matches!(
            snapshot.state,
            PlaybackState::Playing
                | PlaybackState::Paused
                | PlaybackState::Loading
                | PlaybackState::Ended
        ) {
            return;
        }
        let target = (snapshot.position + seconds).clamp(0.0, f64::from(track.duration));
        self.cancel_delayed_advance();
        self.seek_position = None;
        self.finished_handled = false;
        self.commit_playback_seek(target);
    }

    /// The previous track, or the start of this one past its third second,
    /// wherever it is asked from.
    pub(super) fn previous_track(&mut self, ctx: &egui::Context) {
        if self.restart_track_after_three_seconds() {
            return;
        }
        self.unavailable_playback.clear();
        self.cancel_delayed_advance();
        self.synchronize_order();
        let Some(current) = self.playing.as_ref().map(Track::key).or(self.selected) else {
            return;
        };
        if let Some(key) = self.step_back(current) {
            self.listening_hint(crate::vk::api::Reason::Previous);
            self.play_track(ctx, key);
        }
    }

    /// Moves the order to the track before `current`, leaving repeat one,
    /// which stays when there is nothing to go back to.
    pub(super) fn step_back(&mut self, current: (i64, i64)) -> Option<(i64, i64)> {
        let repeated = self.leave_repeat_one();
        let key = self
            .play_order
            .advance_previous(current, self.allow_queue_wrap());
        if key.is_none() && repeated {
            self.play_order.set_repeat(RepeatMode::One);
            self.save_playback_modes();
        }
        key
    }

    /// Next and Previous ask for another track, so repeating one track
    /// turns into repeating the whole list. Returns whether it did.
    pub(super) fn leave_repeat_one(&mut self) -> bool {
        if self.play_order.repeat() != RepeatMode::One
            || (self.playing.is_none() && self.selected.is_none())
        {
            return false;
        }
        self.play_order.set_repeat(RepeatMode::All);
        self.save_playback_modes();
        true
    }

    pub(super) fn restart_track_after_three_seconds(&mut self) -> bool {
        if self.playing.is_some() && self.playback_snapshot().position > 3.0 {
            crate::diagnostics::event("playback", "previous_restart_current");
            self.unavailable_playback.clear();
            self.cancel_delayed_advance();
            self.seek_position = None;
            self.commit_playback_seek(0.0);
            self.finished_handled = false;
            true
        } else {
            false
        }
    }

    pub(super) fn toggle_playback(&mut self, ctx: &egui::Context) {
        self.unavailable_playback.clear();
        self.cancel_mix_start();
        self.mix_advance = false;
        self.playlist_controls.cancel_play();
        self.advance_on_load = false;
        if let Some(position) = self.playback_retry.give_up() {
            self.resume_position = Some(position);
            return;
        }
        if self.playback_pending.is_some() {
            self.pause_after_resolve = !self.pause_after_resolve;
            if self.pause_after_resolve && self.crossfading() {
                // The ending track is still heard.
                self.crossfade_until = None;
                self.player.stop();
            }
            return;
        }
        if self.playing.is_none() && self.play_order.has_added() {
            self.synchronize_order();
            if let Some(key) = self.play_order.start_queued(None) {
                self.play_track(ctx, key);
            }
            return;
        }
        if let Some(track) = &self.playing
            && track.unavailable == Some(true)
            && !matches!(
                self.player.snapshot().state,
                PlaybackState::Playing | PlaybackState::Loading
            )
        {
            let key = track.key();
            self.reject_unavailable_track(ctx, key, false);
            return;
        }
        if let Some(position) = self.resume_position
            && let Some(key) = self.playing.as_ref().map(Track::key)
        {
            self.play_track_at(ctx, key, position);
            return;
        }
        match self.player.snapshot().state {
            PlaybackState::Playing | PlaybackState::Loading => self.player.pause(),
            PlaybackState::Paused => self.player.resume(),
            state => {
                // A track that broke off goes on from that place.
                let from = match state {
                    PlaybackState::Failed(_) => self.player.snapshot().position.max(0.0),
                    _ => 0.0,
                };
                if self.playing.is_none() && self.play_order.shuffle() {
                    self.prepare_view_queue();
                    if let Some(key) = self.first_playback_key() {
                        self.play_track(ctx, key);
                    }
                    return;
                }
                if let Some(key) = self
                    .playing
                    .as_ref()
                    .map(Track::key)
                    .or(self.selected)
                    .or_else(|| self.view_tracks().first().map(Track::key))
                {
                    if self.playing.is_none() {
                        self.play_from_view(ctx, key);
                    } else {
                        self.play_track_at(ctx, key, from);
                    }
                }
            }
        }
    }

    pub(super) fn adjacent_track(&self, next: bool) -> Option<(i64, i64)> {
        if next && self.playing.is_none() && self.selected.is_none() {
            return self
                .play_order
                .queued()
                .front()
                .or_else(|| self.play_order.tail().front())
                .map(|entry| entry.key);
        }
        let key = self.playing.as_ref().map(Track::key).or(self.selected)?;
        let ordered = if next {
            self.play_order.next(key, self.allow_queue_wrap())
        } else {
            self.play_order.previous(key, self.allow_queue_wrap())
        };
        if ordered.is_some() || self.play_order.shuffle() {
            return ordered;
        }
        let tracks = self.play_queue.as_deref().unwrap_or(&self.library.tracks);
        let index = tracks.iter().position(|track| track.key() == key)?;
        if next {
            tracks[index + 1..]
                .iter()
                .find(|track| track.unavailable != Some(true))
                .map(Track::key)
        } else {
            tracks[..index]
                .iter()
                .rev()
                .find(|track| track.unavailable != Some(true))
                .map(Track::key)
        }
    }

    /// Whether Next has somewhere to go: a next track, more of the library
    /// or the mix to load, or the mix that starts when the queue ends.
    pub(super) fn next_available(&self) -> bool {
        self.adjacent_track(true).is_some()
            // Next then repeats the list, which has no end.
            || (self.play_order.repeat() == RepeatMode::One && self.playing.is_some())
            || (self.library_queue_active() && !self.library.exhausted)
            || (self.mix_active && self.mix_has_more)
            || (self.mix_after_queue
                && !self.mix_active
                && self.playing.is_some()
                && self.search_ready())
    }

    pub(super) fn next_track(&mut self, ctx: &egui::Context) {
        self.unavailable_playback.clear();
        self.leave_repeat_one();
        self.advance_track(ctx, false);
    }

    pub(super) fn schedule_broadcast(&mut self, ctx: &egui::Context, key: Option<(i64, i64)>) {
        self.broadcast_pending = Some((key, Instant::now() + BROADCAST_DEBOUNCE));
        ctx.request_repaint_after(BROADCAST_DEBOUNCE);
    }

    pub(super) fn poll_broadcast(&mut self, ctx: &egui::Context) {
        let Some((key, due)) = self.broadcast_pending else {
            return;
        };
        let now = Instant::now();
        if now < due {
            ctx.request_repaint_after(due - now);
            return;
        }
        self.broadcast_pending = None;
        if self.broadcast {
            self.send_broadcast(key);
        }
    }

    /// Set or clear the account's "now playing" status. Fire and forget: a
    /// failure leaves the status as it was and never stops playback.
    pub(super) fn send_broadcast(&mut self, key: Option<(i64, i64)>) {
        if !self.broadcast_due(key, Instant::now()) || self.demo || cfg!(test) {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        if let Ok(worker) = thread::Builder::new()
            .name("vk-broadcast".into())
            .spawn(move || {
                let result = client.set_broadcast(owner, key, &AtomicBool::new(false));
                crate::diagnostics::event(
                    "broadcast",
                    match (&result, key.is_some()) {
                        (Ok(()), true) => "set",
                        (Ok(()), false) => "cleared",
                        (Err(_), _) => "failed",
                    },
                );
            })
        {
            self.workers.push(worker);
        }
    }

    /// Whether the page's status should be set to `key` now: not when the
    /// same status went out less than `BROADCAST_REPEAT` ago. Counts it.
    pub(super) fn broadcast_due(&mut self, key: Option<(i64, i64)>, now: Instant) -> bool {
        if self
            .broadcast_sent
            .is_some_and(|(sent, at)| sent == key && now.duration_since(at) < BROADCAST_REPEAT)
        {
            return false;
        }
        self.broadcast_sent = Some((key, now));
        true
    }

    /// Whether `track` cannot be played: VK restricts it, or its artist is
    /// blocked here. Such rows are greyed out and skipped.
    pub(super) fn unplayable(&self, track: &Track) -> bool {
        track.unavailable == Some(true) || self.blocked_artists.blocks(track)
    }

    /// Blocks `artist` on this computer, or unblocks it; the list is saved
    /// off the UI thread. The playing track gives way at once when its
    /// artist is now blocked.
    pub(super) fn toggle_artist_block(&mut self, ctx: &egui::Context, artist: &ArtistRef) {
        let blocked = self.blocked_artists.toggle(artist);
        self.track_view_cache.invalidate();
        crate::diagnostics::event(
            "blocked-artists",
            &format!(
                "{} (count {})",
                if blocked { "blocked" } else { "unblocked" },
                self.blocked_artists.len()
            ),
        );
        self.playlist_notice(if blocked {
            self.language
                .text("Исполнитель заблокирован", "Artist blocked")
        } else {
            self.language
                .text("Исполнитель разблокирован", "Artist unblocked")
        });
        if !cfg!(test) {
            let list = self.blocked_artists.clone();
            let turn = preferences::BLOCKED_ARTISTS_SAVES.turn();
            if let Ok(worker) = thread::Builder::new()
                .name("vk-blocked-artists-save".into())
                .spawn(move || {
                    if turn
                        .save(|| preferences::save_blocked_artists(&list))
                        .is_err()
                    {
                        crate::diagnostics::event("blocked-artists", "save failed");
                    }
                })
            {
                self.workers.push(worker);
            }
        }
        if blocked
            && self
                .playing
                .as_ref()
                .is_some_and(|track| self.blocked_artists.blocks(track))
        {
            self.next_track(ctx);
        }
        ctx.request_repaint();
    }

    /// With repeat one, a seek past the end plays the track again, as its
    /// natural end does.
    pub(super) fn restart_repeated_track(&mut self, ctx: &egui::Context) -> bool {
        self.synchronize_order();
        let Some(key) = self
            .play_order
            .repeats(self.playing.as_ref().map(Track::key))
        else {
            return false;
        };
        self.cancel_delayed_advance();
        self.play_track(ctx, key);
        true
    }

    pub(super) fn advance_track(&mut self, ctx: &egui::Context, natural_end: bool) {
        if self.unavailable_playback.halted() {
            return;
        }
        self.listening_hint(crate::vk::api::Reason::Next);
        if self.unavailable_playback.active() {
            self.continue_unavailable_recovery(ctx);
            return;
        }
        self.cancel_mix_start();
        self.mix_advance = false;
        self.playlist_controls.cancel_play();
        if self.playing.is_none() && self.play_order.has_added() {
            self.synchronize_order();
            if let Some(key) = self.play_order.start_queued(None) {
                self.play_track(ctx, key);
            }
            return;
        }
        if self.playing.is_none() && self.selected.is_none() {
            self.prepare_view_queue();
            if let Some(key) = self.first_playback_key() {
                self.play_track(ctx, key);
            }
            return;
        }
        self.synchronize_order();
        let key = self
            .playing
            .as_ref()
            .map(Track::key)
            .or(self.selected)
            .and_then(|key| {
                self.play_order
                    .advance_next(key, self.allow_queue_wrap(), natural_end)
            });
        if let Some(key) = key {
            self.play_track(ctx, key);
        } else if self.mix_active && self.mix_has_more {
            if !self.unavailable_playback.allow_continuation() {
                self.stop_unavailable_recovery();
                return;
            }
            self.mix_advance = true;
            self.load_mix(ctx, false);
        } else if self.library_queue_active() && !self.library.exhausted {
            if !self.unavailable_playback.allow_continuation() {
                self.stop_unavailable_recovery();
                return;
            }
            self.advance_on_load = true;
            if self.pending.is_none() {
                self.load_page(ctx, false);
            }
        } else if self.mix_after_queue
            && !self.mix_active
            && let Some(last) = self.playing.as_ref().map(Track::key)
        {
            // The queue has ended: carry on with a mix of the last track,
            // the one already shown in the queue when it is ready.
            if !self.unavailable_playback.allow_continuation() {
                self.stop_unavailable_recovery();
                return;
            }
            if !self.start_prepared_mix(ctx, None) {
                if let Some(track) = self.playing.clone() {
                    self.name_track_mix(last, &track);
                }
                self.play_track_mix(ctx, last);
            }
        }
    }

    pub(super) fn poll_playback(&mut self, ctx: &egui::Context) {
        self.poll_resolved(ctx);
        self.poll_quality_switch(ctx);
        self.preload_next(ctx);
        self.start_crossfade(ctx);
        if self.playback_pending.is_none()
            && self.playing.is_some()
            && matches!(self.player.snapshot().state, PlaybackState::Ended)
            && !self.finished_handled
            && !self.newer_source_loading()
        {
            self.finished_handled = true;
            crate::diagnostics::event("playback", "track ended; advancing");
            let opened = self
                .crossfade_preload
                .as_ref()
                .is_some_and(|preload| preload.resolved.is_some());
            self.playback_retry.advancing(true);
            self.advance_track(ctx, true);
            self.playback_retry.advancing(false);
            if opened {
                // The next track is at hand: it starts now, not a frame later.
                self.poll_resolved(ctx);
            }
        }
        self.recover_failed_playback(ctx);
    }

    /// Another playlist or mix, chosen by the user, is about to play.
    fn newer_source_loading(&self) -> bool {
        self.playlist_controls.loading_play()
            || self
                .mix_request
                .as_ref()
                .is_some_and(|request| request.start)
    }

    /// Starts the track whose audio has been found.
    fn poll_resolved(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.playback_pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(UiError::Interrupted)),
            };
            if let Some(result) = result {
                self.playback_pending = None;
                self.playback_cancel = None;
                match result {
                    Ok(mut resolved) => {
                        crate::diagnostics::event(
                            "playback",
                            "resolve: success; decoder_requested",
                        );
                        self.unavailable_playback.clear();
                        // The resolve took the track as it was when it
                        // started; keep the live playing copy so metadata
                        // fetched meanwhile (including a larger album cover)
                        // is never reverted.
                        if let Some(known) = &self.playing
                            && known.key() == resolved.track.key()
                        {
                            resolved.track = known.clone();
                        }
                        if self.session.is_some() {
                            resolved.track.library_liked =
                                Some(self.track_is_liked(&resolved.track));
                        }
                        self.recent
                            .retain(|track| track.key() != resolved.track.key());
                        self.track_view_cache.invalidate();
                        self.recent.insert(0, resolved.track.clone());
                        self.recent.truncate(recent_cache::MAX_RECENT);
                        self.save_recent(ctx);
                        if self.broadcast {
                            let key = resolved.track.key();
                            self.schedule_broadcast(
                                ctx,
                                Some(key)
                                    .filter(|key| !crate::audio::local_music::is_local_key(*key)),
                            );
                        }
                        self.playing_offline = resolved.link.url.is_none();
                        self.playing_format = Some(resolved.cache_key.format);
                        self.quality_stand_in = resolved.stand_in;
                        let position = self.resume_position.take().unwrap_or(0.0);
                        if position == 0.0 {
                            self.listening_starts();
                        }
                        let start_paused = std::mem::take(&mut self.pause_after_resolve);
                        if !start_paused && position == 0.0 && self.crossfading() {
                            crate::diagnostics::event(
                                "playback",
                                &format!("crossfade: {}s", self.crossfade_seconds),
                            );
                            self.player.crossfade_cached(
                                resolved.cache_key,
                                resolved.link,
                                f32::from(self.crossfade_seconds),
                            );
                        } else {
                            self.player
                                .play_cached(resolved.cache_key, resolved.link, position);
                            if start_paused {
                                self.player.pause();
                            }
                        }
                        self.crossfade_until = None;
                        self.playing = Some(resolved.track);
                    }
                    Err(UiError::NoStream | UiError::Music(ApiError::NoStream)) => {
                        self.pause_after_resolve = false;
                        crate::diagnostics::event(
                            "playback",
                            "resolve_failed: no_stream; availability_unchanged",
                        );
                        self.playback_error = Some(UiError::Music(ApiError::NoStream));
                    }
                    Err(UiError::Music(
                        error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount),
                    )) => {
                        self.pause_after_resolve = false;
                        self.disconnect_session("playback", error);
                    }
                    Err(error) => {
                        self.pause_after_resolve = false;
                        crate::diagnostics::event(
                            "playback",
                            "resolve_failed: other; availability_unchanged",
                        );
                        self.playback_error = Some(error);
                    }
                }
            }
        }
    }

    /// Drops the next track found or opened ahead of its start.
    pub(super) fn drop_preload(&mut self) {
        if let Some(preload) = self.crossfade_preload.take() {
            preload.cancel.store(true, Ordering::Release);
            if preload.resolved.is_some() {
                self.player.drop_preload();
            }
        }
    }

    /// What was made ahead for `key`, when it now follows the playing track:
    /// under a crossfade, or after its end. A track started any other way
    /// drops it.
    fn take_preload(&mut self, key: (i64, i64)) -> Option<TakenPreload> {
        let follows = self.crossfading()
            || (!self.crossfade && self.player.snapshot().state == PlaybackState::Ended);
        if self
            .crossfade_preload
            .as_ref()
            .is_none_or(|preload| preload.key != key || !follows)
        {
            self.drop_preload();
            return None;
        }
        let preload = self.crossfade_preload.take()?;
        if let Some(resolved) = preload.resolved {
            let (sender, receiver) = mpsc::sync_channel(1);
            let _ = sender.send(Ok(resolved));
            return Some(TakenPreload {
                cancel: preload.cancel,
                receiver,
                opened: true,
            });
        }
        // Without a receiver the search failed: this start tries afresh.
        preload.receiver.map(|receiver| TakenPreload {
            cancel: preload.cancel,
            receiver,
            opened: false,
        })
    }

    /// `PRELOAD_SECONDS` before a crossfade begins, or before the track's end
    /// without crossfades, finds the next track and has the player prepare it
    /// paused, so it starts on time; only its first seconds are decoded until
    /// then. Nothing of a start (history, status, player bar) happens yet.
    fn preload_next(&mut self, ctx: &egui::Context) {
        let current = self.playing.as_ref().map(Track::key);
        let crossfading = self.crossfading();
        let snapshot = self.player.snapshot();
        if let Some(preload) = &self.crossfade_preload
            && !crossfading
        {
            let (from, key) = (preload.from, preload.key);
            // Stopped or failed, the track has no end to follow; and without
            // crossfades the queue may have changed since.
            let stale = Some(from) != current
                || matches!(
                    snapshot.state,
                    PlaybackState::Stopped | PlaybackState::Failed(_)
                )
                || (!self.crossfade && self.follower(from) != Some(key));
            if stale {
                self.drop_preload();
                return;
            }
        }
        if let Some(preload) = &mut self.crossfade_preload {
            let result = match &preload.receiver {
                Some(receiver) => match receiver.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err(UiError::Interrupted)),
                },
                None => None,
            };
            match result {
                Some(Ok(resolved)) => {
                    self.player
                        .preload_cached(resolved.cache_key, resolved.link.clone());
                    preload.receiver = None;
                    preload.resolved = Some(resolved);
                }
                // The track then loads the usual way, at its start. What is
                // left here keeps VK from being asked again until then.
                Some(Err(_)) => preload.receiver = None,
                None => {}
            }
            return;
        }
        if self.finished_handled
            || self.playback_pending.is_some()
            || self.resume_position.is_some()
            || self.seek_position.is_some()
            || self.newer_source_loading()
            || self.unavailable_playback.active()
        {
            return;
        }
        let Some(track) = &self.playing else { return };
        let from = track.key();
        if self.crossfade && self.crossfade_skipped == Some(from) {
            return;
        }
        let duration = f64::from(track.duration);
        let left = duration - snapshot.position;
        let fade = if self.crossfade {
            f64::from(self.crossfade_seconds)
        } else {
            0.0
        };
        if snapshot.state != PlaybackState::Playing
            // Without a known length there is no telling when it ends.
            || track.duration == 0
            || (self.crossfade && (duration < fade * 2.0 + 5.0 || left <= fade))
            || left > fade + PRELOAD_SECONDS
        {
            return;
        }
        let Some(key) = self.follower(from) else {
            return;
        };
        let Some(next) = self.known_track(key).filter(|next| !self.unplayable(next)) else {
            return;
        };
        let Some(cache_key) = self.cache_key(&next) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let Some(receiver) = self.spawn_resolve(ctx, next, cache_key, cancel.clone(), Ask::First)
        else {
            return;
        };
        crate::diagnostics::event(
            "playback",
            &format!("preloading the next track {left:.1}s before the end"),
        );
        self.crossfade_preload = Some(CrossfadePreload {
            from,
            key,
            cancel,
            receiver: Some(receiver),
            resolved: None,
        });
    }

    /// The other track that plays by itself once `from` ends, without moving
    /// the queue. None when `from` repeats or nothing is loaded after it.
    fn follower(&mut self, from: (i64, i64)) -> Option<(i64, i64)> {
        self.synchronize_order();
        self.play_order
            .next_on_end(from, self.allow_queue_wrap())
            .filter(|key| *key != from)
    }

    /// The next track is being started under a crossfade.
    pub(super) fn crossfading(&self) -> bool {
        self.crossfade_until
            .is_some_and(|until| Instant::now() < until)
    }

    /// In a track's last `crossfade_seconds`, starts the next one as it would
    /// start at the end, without stopping this one: only now does the next
    /// track begin to load. Repeat one, short tracks and a track that is
    /// paused, loading or seeking end as before.
    fn start_crossfade(&mut self, ctx: &egui::Context) {
        if !self.crossfade
            || self.finished_handled
            || self.playback_pending.is_some()
            || self.resume_position.is_some()
            || self.seek_position.is_some()
            || self.newer_source_loading()
        {
            return;
        }
        let Some(track) = &self.playing else { return };
        if self.crossfade_skipped == Some(track.key()) {
            return;
        }
        let snapshot = self.player.snapshot();
        let fade = f64::from(self.crossfade_seconds);
        let duration = f64::from(track.duration);
        let left = duration - snapshot.position;
        if snapshot.state != PlaybackState::Playing
            || duration < fade * 2.0 + 5.0
            || left > fade
            || self.play_order.repeats(Some(track.key())).is_some()
        {
            return;
        }
        // The track's own end must not advance a second time.
        self.finished_handled = true;
        self.crossfade_until = Some(Instant::now() + Duration::from_secs_f64(left.max(0.0) + 0.5));
        crate::diagnostics::event(
            "playback",
            &format!(
                "crossfade: next track starting at {:.1}s of {duration:.0}s ({fade:.0}s fade)",
                snapshot.position
            ),
        );
        self.playback_retry.advancing(true);
        self.advance_track(ctx, true);
        self.playback_retry.advancing(false);
        if self.playback_pending.is_none() {
            // Nothing to fade into (a mix or page still loading, or the end).
            self.crossfade_until = None;
        }
    }

    /// Changes VK Fast's own volume by `delta` and saves it shortly after.
    pub(super) fn nudge_volume(&mut self, delta: f32) {
        let previous = self.player.snapshot().volume;
        let value = (previous + delta).clamp(0.0, 1.0);
        if value != previous {
            self.player.set_volume(value);
            self.volume_save_at = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    /// Ctrl + volume keys, pressed anywhere: held only while enabled, and
    /// applied without the window, like other media commands.
    pub(super) fn poll_volume_keys(&mut self) {
        self.volume_keys
            .sync(self.volume_keys_enabled, &self.repaint_target);
        let change = self.volume_keys.take_change();
        if change != 0.0 {
            self.nudge_volume(change);
        }
    }
}

/// The link a track came with, for playing without a VK session.
/// A saved queue's name, with the page its origin does not tell: an artist's
/// or an album's mix.
fn restored_place(origin: &str, place: playback_resume::Place) -> queue_app::Place {
    let (kind, about) = origin.split_once(':').unwrap_or((origin, ""));
    let page = match (place.artist, queue_app::origin_page(kind, about)) {
        (Some(id), _) => Some(MusicPage::Artist(ArtistRef {
            id,
            name: place.name.clone(),
        })),
        (None, Some(MusicPage::Playlist(reference))) if place.album => {
            Some(MusicPage::Album(reference))
        }
        _ => None,
    };
    queue_app::Place::new(origin.to_owned(), place.name, page)
}

fn saved_place(place: &queue_app::Place) -> playback_resume::Place {
    playback_resume::Place {
        name: place.name.clone(),
        album: matches!(place.page, Some(MusicPage::Album(_))),
        artist: match &place.page {
            Some(MusicPage::Artist(artist)) if crate::model::valid_artist_id(&artist.id) => {
                Some(artist.id.clone())
            }
            _ => None,
        },
    }
}

fn own_link(track: &Track) -> Result<crate::vk::api::AudioLink, UiError> {
    track
        .url
        .clone()
        .filter(|url| track.has_stream() && url.starts_with("https://"))
        .map(|url| crate::vk::api::AudioLink {
            url,
            format: crate::audio::quality::Format::Mp3,
            twin: None,
        })
        .ok_or(UiError::NoStream)
}
