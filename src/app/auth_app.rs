use super::*;

/// A worker of the `pending` request and the channel its answer comes through.
pub struct RunningJob {
    reply: Receiver<Result<Reply, UiError>>,
    worker: thread::JoinHandle<()>,
}

fn spawn_job(
    repaint: RepaintTarget,
    job: impl FnOnce() -> Result<Reply, UiError> + Send + 'static,
) -> std::io::Result<RunningJob> {
    let (sender, reply) = mpsc::sync_channel(1);
    let worker = thread::Builder::new()
        .name("vk-api".into())
        .spawn(move || {
            let _ = sender.send(job());
            repaint.request_repaint();
        })?;
    Ok(RunningJob { reply, worker })
}

/// The saved sign-in with this account's saved library, history, playback
/// position, Home and sidebar. Never on the UI thread: the keyring may ask to be unlocked.
fn saved_sign_in() -> Result<Reply, UiError> {
    music_session_store::remove_retired_logins();
    let saved = music_session_store::restore_session().map_err(|error| {
        if music_session_store::is_key_unavailable(&error) {
            UiError::SessionLocked
        } else {
            UiError::MusicStorage
        }
    })?;
    let Some((profile, tokens)) = saved else {
        return Ok(Reply::NoSavedSession);
    };
    let music = ApiClient::new_token(tokens).map_err(UiError::Music)?;
    let cached = library_cache::load(profile.id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let recent = read_recent_snapshot(profile.id);
    let resume = read_playback_resume(profile.id);
    let screens = screen_cache_app::read_saved_screens(profile.id);
    Ok(Reply::Connected(
        Box::new(Session {
            profile,
            cache_warning: false,
            music: Some(music),
        }),
        None,
        false,
        cached,
        recent,
        resume.map(Box::new),
        Some(Box::new(screens)),
    ))
}

impl MusicApp {
    pub(super) fn reset(&mut self) {
        if let Some(request) = self.link_track.take() {
            request.canceled.store(true, Ordering::Release);
        }
        self.pending_link = None;
        self.screen_cache = None;
        self.screen_cache_owner = None;
        self.playlist_dates.clear();
        self.library_tail.clear();
        self.library_tail_start = None;
        self.library_tail_request = None;
        self.audio_upload = audio_upload_app::State::default();
        self.cancel_qr();
        self.cancel_password_login();
        self.stop_playback();
        self.play_order =
            PlaybackOrder::with_modes(self.play_order.shuffle(), self.play_order.repeat());
        self.restoring = false;
        // VK Mix settings and dislikes belong to the account that chose them.
        self.mix_tuning = None;
        self.dislike_request = None;
        self.dislike_beat = None;
        self.dislike_skip = None;
        self.disliked.clear();
        self.broadcast_sent = None;
        self.broadcast_pending = None;
        self.mix_settings.close();
        self.recommendations.close();
        self.pending = None; // Discard any late response from the previous session.
        self.session = None;
        self.avatar_refresh_ready = false;
        self.avatar_refresh_url = None;
        self.library = Library::default();
        self.track_view_cache = track_view_cache::TrackViewCache::default();
        self.recent.clear();
        self.recents = recent_app::State::default();
        self.library_search = library_search::State::default();
        self.scrolling.stop();
        self.back_history.clear();
        self.forward_history.clear();
        self.leave_mix();
        self.home_request = None;
        self.explore = explore_app::State::default();
        self.home_requested = false;
        self.home_sources.clear();
        self.home_refused = None;
        self.home_catalog = Default::default();
        self.artist_popular.clear();
        self.artist_popular_request = None;
        self.artist_popular_error = None;
        self.catalog_request = None;
        self.catalog_mix = None;
        self.playlist_items.clear();
        self.editable_playlists.clear();
        self.playlist_add_request = None;
        self.playlist_create_form = None;
        self.playlist_create_request = None;
        self.playlist_controls = playlist_actions::State::default();
        self.library_browser = library_app::State::default();
        self.track_menu_error = None;
        self.track_menu_notice = None;
        self.library_undo = None;
        self.error_closing = None;
        self.error_shown = None;
        self.playlist_removal.reset();
        self.reorder_request = None;
        self.album_titles.reset();
        self.playlist_request = None;
        self.playlists_requested = false;
        self.playlist_error = None;
        self.details.clear();
        self.detail_request = None;
        self.detail_behind = None;
        self.list_tail = list_tail::State::default();
        self.detail_error = None;
        self.metadata_request = None;
        self.metadata_attempted.clear();
        self.like_request = None;
        self.like_asked = None;
        self.heart_break = None;
        self.follow_beat = None;
        self.like_aliases.clear();
        self.removed_from_library.clear();
        self.like_error = None;
        self.library_refresh_due = false;
        self.library_check = Default::default();
        self.search = SearchState::default();
        self.search_tabs = nav_tabs::SearchTabs::default();
        self.home_error = None;
        if !matches!(self.page, MusicPage::Home | MusicPage::Library) {
            self.page = MusicPage::Home;
        }
        self.filter.clear();
        self.selected = None;
        self.auth_error = None;
        self.audio_error = None;
        self.demo = false;
    }

    pub(super) fn cancel_qr(&mut self) {
        if let Some(control) = self.qr_control.take() {
            control.cancel();
        }
        self.qr_pending = None;
        self.qr_events = None;
        self.qr_texture = None;
        if let Some(mut url) = self.qr_url.take() {
            url.zeroize();
        }
        self.qr_expires = None;
        self.qr_open = false;
        self.qr_code_input.zeroize();
    }

    pub fn connect_qr(&mut self, ctx: &egui::Context) {
        self.cancel_qr();
        self.cancel_password_login();
        self.restoring = false;
        self.pending = None;
        self.qr_open = true;
        self.qr_error = None;
        self.qr_stage = qr_auth::Stage::Creating;
        let control = qr_auth::Control::default();
        self.qr_control = Some(control.clone());
        let (events_sender, events) = mpsc::sync_channel(8);
        let (sender, pending) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-qr-login".into())
            .spawn(move || {
                let result = (|| {
                    let signed_in =
                        qr_auth::start_token(control, events_sender).map_err(UiError::Qr)?;
                    finish_token_connection(signed_in)
                })();
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.qr_events = Some(events);
                self.qr_pending = Some(pending);
            }
            Err(_) => self.qr_error = Some(UiError::WorkerStart),
        }
    }

    pub fn open_password_login(&mut self) {
        self.cancel_qr();
        self.cancel_password_login();
        self.restoring = false;
        self.pending = None;
        self.password_login.open = true;
    }

    pub(super) fn cancel_password_login(&mut self) {
        self.password_login.cancel();
    }

    fn submit_password_login(&mut self, ctx: &egui::Context) {
        if self.password_login.pending.is_some() {
            return;
        }
        let login = zeroize::Zeroizing::new(self.password_login.login.trim().to_owned());
        let password = zeroize::Zeroizing::new(self.password_login.password.clone());
        if login.is_empty() || password.is_empty() {
            self.password_login.error = Some(UiError::Password(
                password_auth::Error::IncorrectCredentials,
            ));
            return;
        }
        if let Some(control) = self.password_login.control.take() {
            control.cancel();
        }
        self.password_login.error = None;
        self.password_login.sms_notice = None;
        self.password_login.code.zeroize();
        self.password_login.code_method = None;
        self.password_login.code_mask = None;
        self.password_login.can_request_sms = false;
        self.password_login.stage = Some(password_auth::Stage::SigningIn);

        let control = password_auth::Control::default();
        self.password_login.control = Some(control.clone());
        let (events_sender, events) = mpsc::sync_channel(8);
        let (sender, pending) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        let credentials = password_auth::Credentials { login, password };
        match thread::Builder::new()
            .name("vk-password-login".into())
            .spawn(move || {
                let result = (|| {
                    let signed_in = password_auth::start_token(credentials, control, events_sender)
                        .map_err(UiError::Password)?;
                    finish_token_connection(signed_in)
                })();
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.password_login.events = Some(events);
                self.password_login.pending = Some(pending);
            }
            Err(_) => {
                self.password_login.stage = None;
                self.password_login.error = Some(UiError::WorkerStart);
            }
        }
    }

    fn apply_connected_session(
        &mut self,
        ctx: &egui::Context,
        signed_in: QrConnected,
    ) -> Result<(), UiError> {
        if music_session_store::save_token_profile(&signed_in.profile, &signed_in.tokens).is_err() {
            return Err(UiError::MusicStorage);
        }
        self.reset_for_sign_in();
        self.session = Some(Session {
            profile: signed_in.profile,
            cache_warning: false,
            music: Some(signed_in.music),
        });
        self.avatar_refresh_ready = true;
        self.avatar_refresh_url = self
            .session
            .as_ref()
            .and_then(|session| session.profile.avatar_url.clone());
        self.recent =
            self.restored_recent(self.session.as_ref().unwrap().profile.id, signed_in.recent);
        self.library =
            self.restored_library(self.session.as_ref().unwrap().profile.id, signed_in.cached);
        self.library.refresh(signed_in.page);
        self.restore_mix_tuning();
        self.restore_playback_resume(self.session.as_ref().unwrap().profile.id, signed_in.resume);
        self.save_library(ctx);
        Ok(())
    }

    pub(super) fn poll_password_login(&mut self, ctx: &egui::Context) {
        if let Some(events) = &self.password_login.events {
            while let Ok(event) = events.try_recv() {
                match event {
                    password_auth::Event::Status(stage) => {
                        self.password_login.stage = Some(stage);
                    }
                    password_auth::Event::NeedCode {
                        method,
                        mask,
                        can_request_sms,
                    } => {
                        self.password_login.code_method = Some(method);
                        self.password_login.code_mask = mask;
                        self.password_login.can_request_sms = can_request_sms;
                        self.password_login.error = None;
                        self.password_login.sms_notice = None;
                    }
                    password_auth::Event::CodeResult(result) => {
                        self.password_login.error = result.err().map(UiError::Password);
                    }
                    password_auth::Event::SmsResult(result) => match result {
                        Ok(()) => {
                            self.password_login.error = None;
                            self.password_login.sms_notice = Some(true);
                        }
                        Err(error) => {
                            self.password_login.sms_notice = None;
                            self.password_login.error = Some(UiError::Password(error));
                        }
                    },
                }
            }
        }
        if let Some(receiver) = &self.password_login.pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(UiError::Interrupted)),
            };
            if let Some(result) = result {
                self.password_login.pending = None;
                self.password_login.control = None;
                self.password_login.events = None;
                self.password_login.stage = None;
                self.password_login.code.zeroize();
                match result {
                    Ok(signed_in) => {
                        if let Err(error) = self.apply_connected_session(ctx, signed_in) {
                            self.password_login.error = Some(error);
                        }
                    }
                    Err(error) => self.password_login.error = Some(error),
                }
            }
        }
    }

    pub(super) fn poll_qr(&mut self, ctx: &egui::Context) {
        if let Some(events) = &self.qr_events {
            while let Ok(event) = events.try_recv() {
                match event {
                    qr_auth::Event::Ready { url, expires_in } => {
                        self.qr_texture = qr_image(ctx, &url);
                        self.qr_url = Some(url);
                        if self.qr_texture.is_none() {
                            self.qr_error = Some(UiError::QrImage);
                        }
                        self.qr_expires =
                            Some(Instant::now() + Duration::from_secs(expires_in.min(300)));
                    }
                    qr_auth::Event::Status(stage) => self.qr_stage = stage,
                    qr_auth::Event::CodeResult(result) => {
                        self.qr_error = result.err().map(UiError::QrCode);
                    }
                }
            }
        }
        if let Some(receiver) = &self.qr_pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(UiError::Interrupted)),
            };
            if let Some(result) = result {
                self.qr_pending = None;
                match result {
                    Ok(signed_in) => {
                        if let Err(error) = self.apply_connected_session(ctx, signed_in) {
                            self.qr_error = Some(error);
                        }
                    }
                    Err(error) => self.qr_error = Some(error),
                }
            }
        }
    }

    pub(super) fn enter_demo(&mut self) {
        self.reset();
        self.demo = true;
        self.library.tracks = demo_tracks();
        self.library.total = Some(self.library.tracks.len());
        self.library.offset = self.library.tracks.len();
        self.library.exhausted = true;
    }

    fn start_job(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce() -> Result<Reply, UiError> + Send + 'static,
    ) {
        self.workers.retain(|worker| !worker.is_finished());
        match spawn_job(self.repaint_target.with_context(ctx), job) {
            Ok(job) => self.follow_job(job),
            Err(_) => {
                let message = UiError::WorkerStart;
                if self.session.is_some() {
                    self.audio_error = Some(message);
                } else {
                    self.auth_error = Some(message);
                }
            }
        }
    }

    fn follow_job(&mut self, job: RunningJob) {
        self.workers.push(job.worker);
        self.pending = Some(job.reply);
        self.library_continues = false;
    }

    pub fn restore_session(&mut self, ctx: &egui::Context) {
        self.restoring = true;
        self.start_job(ctx, saved_sign_in);
    }

    /// Starts restoring the saved sign-in while there is no window yet: none
    /// of it needs one. `None` if the thread did not start. `repaint` is the
    /// one the application is then created with.
    pub fn restore_ahead(repaint: &RepaintTarget) -> Option<RunningJob> {
        spawn_job(repaint.clone(), saved_sign_in).ok()
    }

    /// Goes on with [`Self::restore_ahead`] as if it had started here.
    pub fn follow_restore(&mut self, job: RunningJob) {
        self.restoring = true;
        self.follow_job(job);
    }

    /// Persists renewed OAuth tokens off the UI thread.
    pub(super) fn save_session_cookies(&mut self) {
        if cfg!(test) || self.demo {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(tokens) = session
            .music
            .as_ref()
            .and_then(ApiClient::take_token_update)
        else {
            return;
        };
        let owner = session.profile.id;
        self.workers.retain(|worker| !worker.is_finished());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-token-save".into())
            .spawn(move || {
                let saved = music_session_store::update_tokens(owner, &tokens).is_ok();
                crate::diagnostics::event("session", &format!("tokens_saved ok={saved}"));
            })
        {
            self.workers.push(worker);
        }
    }

    /// The place in the track and the queue outlive the session, as they do
    /// the application.
    fn save_playback_place(&mut self) {
        let Some((owner, snapshot)) = self.playback_resume_snapshot() else {
            return;
        };
        self.workers.retain(|worker| !worker.is_finished());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-playback-resume".into())
            .spawn(move || {
                write_playback_resume(owner, &snapshot);
            })
        {
            self.workers.push(worker);
        }
    }

    /// A new session starts clean, but for the link that waited for it.
    fn reset_for_sign_in(&mut self) {
        let link = self.pending_link.take();
        self.reset();
        self.pending_link = link;
    }

    fn logout(&mut self) {
        self.save_playback_place();
        self.reset();
        if music_session_store::clear().is_err() {
            self.auth_error = Some(UiError::MusicStorage);
        }
    }

    pub(super) fn disconnect_session(&mut self, stage: &str, error: ApiError) {
        crate::diagnostics::event(
            "session",
            &format!("account_disconnected stage={stage} reason={error:?}"),
        );
        let clear_saved = matches!(error, ApiError::Expired | ApiError::WrongAccount);
        self.save_playback_place();
        self.reset();
        self.auth_error = Some(UiError::Music(error));
        if clear_saved && !cfg!(test) {
            self.workers.retain(|worker| !worker.is_finished());
            if let Ok(worker) = thread::Builder::new()
                .name("vk-session-clear".into())
                .spawn(|| {
                    let cleared = music_session_store::clear().is_ok();
                    crate::diagnostics::event(
                        "session",
                        &format!("expired_session_cleared ok={cleared}"),
                    );
                })
            {
                self.workers.push(worker);
            }
        }
    }

    pub(super) fn save_recent(&mut self, ctx: &egui::Context) {
        if let Some(session) = &self.session {
            let snapshot = Arc::new(self.recent.clone());
            self.recent_latest
                .insert(session.profile.id, snapshot.clone());
            self.recent_save_queue.insert(session.profile.id, snapshot);
            self.flush_recent_save(ctx);
        }
    }

    pub(super) fn restored_recent(&self, owner: i64, fallback: Vec<Track>) -> Vec<Track> {
        let latest = self
            .recent_latest
            .get(&owner)
            .or_else(|| self.recent_save_queue.get(&owner))
            .or_else(|| {
                self.recent_save_current
                    .as_ref()
                    .filter(|(account, _)| *account == owner)
                    .map(|(_, tracks)| tracks)
            });
        latest.map_or(fallback, |tracks| tracks.as_ref().clone())
    }

    fn flush_recent_save(&mut self, ctx: &egui::Context) {
        if self.recent_save_pending.is_some() {
            return;
        }
        let Some((&owner, tracks)) = self.recent_save_queue.iter().next() else {
            return;
        };
        let tracks = tracks.clone();
        let snapshot = tracks.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-recent-cache".into())
            .spawn(move || {
                let _ = sender.send(write_recent_snapshot(owner, &snapshot));
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.recent_save_queue.remove(&owner);
            self.recent_save_current = Some((owner, tracks));
            self.recent_save_pending = Some(receiver);
        }
    }

    pub(super) fn poll_recent_save(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.recent_save_pending else {
            return;
        };
        let saved = match receiver.try_recv() {
            Ok(saved) => saved,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => false,
        };
        self.recent_save_pending = None;
        if !saved {
            if let Some((owner, tracks)) = self.recent_save_current.take() {
                self.recent_save_queue.entry(owner).or_insert(tracks);
            }
            return;
        }
        self.recent_save_current = None;
        self.flush_recent_save(ctx);
    }

    pub(super) fn save_library(&mut self, ctx: &egui::Context) {
        if let Some(session) = &self.session {
            self.library_save_queue
                .insert(session.profile.id, Arc::new(self.library.tracks.clone()));
            self.flush_library_save(ctx);
        }
    }

    pub(super) fn restored_library(&self, owner: i64, fallback: Vec<Track>) -> Library {
        let latest = self.library_save_queue.get(&owner).or_else(|| {
            self.library_save_current
                .as_ref()
                .filter(|(account, _)| *account == owner)
                .map(|(_, tracks)| tracks)
        });
        #[cfg(not(test))]
        let total = library_cache::load_total(owner).ok().flatten();
        #[cfg(test)]
        let total = {
            let _ = library_cache::load_total;
            None
        };
        let library = Library {
            total,
            ..Library::from_cached(latest.map_or(fallback, |tracks| tracks.as_ref().clone()))
        };
        // Synthetic app tests use rows of other owners as library tracks.
        if cfg!(test) {
            library
        } else {
            library.for_owner(owner)
        }
    }

    fn flush_library_save(&mut self, ctx: &egui::Context) {
        if self.library_save_pending.is_some() {
            return;
        }
        let Some((&owner, tracks)) = self.library_save_queue.iter().next() else {
            return;
        };
        let tracks = tracks.clone();
        let writer_tracks = tracks.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        if let Ok(worker) = thread::Builder::new()
            .name("vk-library-cache".into())
            .spawn(move || {
                let saved = write_library_snapshot(owner, &writer_tracks);
                let _ = sender.send(saved);
                ctx.request_repaint();
            })
        {
            self.workers.push(worker);
            self.library_save_queue.remove(&owner);
            self.library_save_current = Some((owner, tracks));
            self.library_save_pending = Some(receiver);
        }
    }

    pub(super) fn poll_library_save(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.library_save_pending else {
            return;
        };
        let saved = match receiver.try_recv() {
            Ok(saved) => saved,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => false,
        };
        self.library_save_pending = None;
        if !saved {
            if let Some((owner, tracks)) = self.library_save_current.take() {
                self.library_save_queue.entry(owner).or_insert(tracks);
            }
            return;
        }
        self.library_save_current = None;
        self.flush_library_save(ctx);
    }

    pub(super) fn load_page(&mut self, ctx: &egui::Context, refresh: bool) {
        if self.pending.is_some() {
            return;
        }
        let Some(session) = &self.session else { return };
        let music = session.music.clone();
        let owner_id = session.profile.id;
        // Preserve the current library until a refresh actually succeeds.
        let offset = if refresh { 0 } else { self.library.offset };
        self.audio_error = None;
        self.start_job(ctx, move || {
            let mut refreshed = None;
            let page = if let Some(music) = music {
                let mut load = || {
                    if refresh {
                        let profile = music.refresh_profile(owner_id)?;
                        if profile.id != owner_id {
                            return Err(ApiError::WrongAccount);
                        }
                        let cache_warning = !write_profile_metadata(&profile);
                        refreshed = Some(RefreshedProfile {
                            profile,
                            cache_warning,
                        });
                    }
                    music.page_batch(owner_id, offset, 100)
                };
                load().map_err(|error| UiError::Music(music.confirm_expired(owner_id, error)))
            } else {
                Err(UiError::NoStream)
            };
            page.map(|page| Reply::Audio(page, refresh, refreshed))
        });
        self.library_continues = !refresh;
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.restoring = false;
                self.avatar_refresh_ready = true;
                let message = UiError::Interrupted;
                if self.session.is_some() {
                    self.audio_error = Some(message);
                } else {
                    self.auth_error = Some(message);
                }
                return;
            }
        };
        self.pending = None;
        self.restoring = false;
        match result {
            Ok(Reply::NoSavedSession) => {}
            Ok(Reply::Connected(
                session,
                music_error,
                explicit_login,
                cached,
                recent,
                resume,
                screens,
            )) => {
                self.track_view_cache.invalidate();
                if explicit_login {
                    self.avatar_refresh_ready = true;
                    self.avatar_refresh_url = session.profile.avatar_url.clone();
                }
                self.recent = self.restored_recent(session.profile.id, recent);
                self.library = self.restored_library(session.profile.id, cached);
                let owner = session.profile.id;
                self.session = Some(*session);
                self.restore_mix_tuning();
                self.restore_playback_resume(owner, resume.map(|resume| *resume));
                if let Some(screens) = screens {
                    self.show_saved_screens(owner, *screens);
                }
                self.auth_error = None;
                if let Some(error) = music_error {
                    self.audio_error = Some(error);
                } else {
                    self.load_page(ctx, true);
                }
            }
            Ok(Reply::Audio(page, refresh, refreshed)) => {
                if let Some(refreshed) = &refreshed
                    && self
                        .session
                        .as_ref()
                        .is_some_and(|session| session.profile.id != refreshed.profile.id)
                {
                    self.audio_error = Some(UiError::Music(ApiError::WrongAccount));
                    return;
                }
                if refresh && !self.avatar_refresh_ready {
                    self.avatar_refresh_ready = true;
                    self.avatar_refresh_url = refreshed
                        .as_ref()
                        .and_then(|update| update.profile.avatar_url.clone());
                }
                if let Some(refreshed) = refreshed
                    && let Some(session) = &mut self.session
                {
                    session.profile.merge_metadata(&refreshed.profile);
                    session.cache_warning |= refreshed.cache_warning;
                }
                if refresh {
                    self.library.refresh(page);
                } else {
                    self.library.append(page);
                }
                self.reconcile_library_removals();
                let gone = std::mem::take(&mut self.library.gone);
                if !gone.is_empty() {
                    self.unlike_gone(ctx, gone);
                }
                let availability: HashMap<_, _> = self
                    .library
                    .tracks
                    .iter()
                    .filter_map(|track| track.unavailable.map(|status| (track.key(), status)))
                    .collect();
                let mut availability_changed = false;
                self.update_known_tracks(|track| {
                    if let Some(status) = availability.get(&track.key()).copied()
                        && track.unavailable != Some(status)
                    {
                        track.unavailable = Some(status);
                        availability_changed = true;
                    }
                });
                if availability_changed {
                    self.save_recent(ctx);
                }
                if self.queue_origin.as_deref() == Some("library")
                    && let Some(queue) = &mut self.play_queue
                {
                    let mut known: HashSet<_> = queue.iter().map(Track::key).collect();
                    queue.extend(
                        self.library
                            .tracks
                            .iter()
                            .filter(|track| known.insert(track.key()))
                            .cloned(),
                    );
                }
                self.save_library(ctx);
                self.audio_error = None;
                if self.library_queue_active() {
                    self.synchronize_order();
                }
                if self.advance_on_load {
                    self.advance_on_load = false;
                    self.advance_track(ctx, false);
                }
            }
            Err(error) => {
                self.advance_on_load = false;
                // A failed startup check keeps the cached avatar for this run.
                // A later library refresh must not consume a stale stored URL.
                self.avatar_refresh_ready = true;
                if let UiError::Music(
                    music_error
                    @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount),
                ) = error
                {
                    self.disconnect_session("library", music_error);
                } else if self.session.is_some() {
                    self.audio_error = Some(error);
                } else {
                    self.auth_error = Some(error);
                }
            }
        }
    }

    pub(super) fn login_controls(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        let can_login = self.pending.is_none();
        let button_size = egui::vec2(ui.available_width(), 36.0);
        let pointing =
            |response: egui::Response| response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if pointing(
            ui.add_enabled(
                can_login,
                egui::Button::new(theme::on_primary_text(t("Войти", "Sign in")))
                    .fill(theme::primary())
                    .min_size(button_size),
            ),
        )
        .clicked()
        {
            self.open_password_login();
            egui::Popup::close_id(&ctx, egui::Id::new("account-popup"));
        }
        if pointing(ui.add_enabled(
            can_login,
            egui::Button::new(t("Войти по QR-коду", "Sign in with QR code")).min_size(button_size),
        ))
        .clicked()
        {
            self.connect_qr(&ctx);
            egui::Popup::close_id(&ctx, egui::Id::new("account-popup"));
        }
        if self.restoring {
            ui.label(t(
                "Восстанавливаем сохранённый вход…",
                "Restoring your saved sign-in…",
            ));
            if ui.button(t("Отменить", "Cancel")).clicked() {
                self.reset();
            }
        }
        if let Some(error) = &self.auth_error {
            ui.colored_label(theme::error(), error.message(language));
        }
    }

    fn account_menu(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        if let Some(session) = &self.session {
            ui.label(RichText::new(session.profile.display_name()).family(theme::semibold()));
            ui.label(
                RichText::new(format!("VK ID {}", session.profile.id))
                    .small()
                    .color(theme::muted()),
            );
            if session.cache_warning {
                ui.colored_label(
                    theme::warning(),
                    t(
                        "Вход выполнен, но сохранить сессию не удалось.",
                        "Signed in, but the session could not be saved.",
                    ),
                );
            }
            ui.add_space(8.0);
            ui.separator();
            if ui
                .add_sized(
                    [ui.available_width(), 36.0],
                    egui::Button::new(t("Выйти из аккаунта", "Sign out")),
                )
                .clicked()
            {
                self.logout();
                ui.close();
            }
        } else {
            ui.label(
                RichText::new(t("Подключение к VK", "Connect to VK")).family(theme::semibold()),
            );
            ui.add_space(4.0);
            ui.push_id("account-menu-login", |ui| self.login_controls(ui));
        }
    }

    pub(super) fn account_button(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let profile = self.session.as_ref().map(|session| &session.profile);
        let initials: String = profile
            .into_iter()
            .flat_map(|profile| [&profile.first_name, &profile.last_name])
            .filter_map(|name| name.trim().chars().next())
            .flat_map(char::to_uppercase)
            .take(2)
            .collect();
        let texture = self.avatars.texture(
            ui.ctx(),
            profile.map(|profile| profile.id),
            self.avatar_refresh_url.as_deref(),
        );
        let response = cover_art::avatar_button(ui, texture.as_ref(), &initials, 38.0)
            .on_hover_text(self.language.text("Аккаунт", "Account"));
        egui::Popup::from_toggle_button_response(&response)
            .id(egui::Id::new("account-popup"))
            .align(egui::RectAlign::BOTTOM_END)
            .gap(10.0)
            .width(300.0)
            .layout(Layout::top_down(Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                Frame::popup(ui.style())
                    .fill(theme::surface())
                    .inner_margin(18)
                    .corner_radius(12),
            )
            .show(|ui| self.account_menu(ui));
        response
    }

    pub(super) fn qr_accepts_code(&self) -> bool {
        self.qr_texture.is_some()
            && self.qr_pending.is_some()
            && self
                .qr_expires
                .is_some_and(|deadline| deadline > Instant::now())
            && matches!(
                self.qr_stage,
                qr_auth::Stage::Scanned | qr_auth::Stage::Confirming
            )
    }

    pub(super) fn qr_window(&mut self, ctx: &egui::Context) -> Option<QrWindowLayout> {
        if !self.qr_open {
            return None;
        }
        let code_entry = self.qr_accepts_code();
        let error = self
            .qr_error
            .as_ref()
            .map(|error| error.message(self.language));
        let output = crate::ui::qr_login_ui::show(
            ctx,
            crate::ui::qr_login_ui::View {
                language: self.language,
                texture: self.qr_texture.as_ref(),
                stage: self.qr_stage,
                pending: self.qr_pending.is_some(),
                remaining: self
                    .qr_expires
                    .map(|deadline| deadline.saturating_duration_since(Instant::now()).as_secs()),
                code_entry,
                code: &mut self.qr_code_input,
                error: error.as_deref(),
            },
        );
        match output.action {
            Some(crate::ui::qr_login_ui::Action::Cancel) => {
                self.cancel_qr();
                if self.session.is_none() && !self.demo && self.pending.is_none() {
                    self.restore_session(ctx);
                }
            }
            Some(crate::ui::qr_login_ui::Action::Refresh) => self.connect_qr(ctx),
            Some(crate::ui::qr_login_ui::Action::Submit) => {
                if let Some(control) = &self.qr_control {
                    self.qr_error = None;
                    control.submit_code(std::mem::take(&mut self.qr_code_input));
                }
            }
            Some(crate::ui::qr_login_ui::Action::UsePassword) => self.open_password_login(),
            None => {}
        }
        Some(output.layout)
    }

    pub(super) fn password_window(&mut self, ctx: &egui::Context) {
        if !self.password_login.open {
            return;
        }
        let error = self
            .password_login
            .error
            .as_ref()
            .map(|error| error.message(self.language));
        let sms_notice = self.password_login.sms_notice.map(|_| {
            let base = self.language.text("Код отправлен по SMS", "SMS code sent");
            let prompt_shows_mask = matches!(
                self.password_login.code_method,
                Some(password_auth::ValidationMethod::Sms | password_auth::ValidationMethod::Call)
            );
            match self
                .password_login
                .code_mask
                .as_deref()
                .filter(|mask| !mask.is_empty() && !prompt_shows_mask)
            {
                Some(mask) => format!("{base} ({mask})."),
                None => format!("{base}."),
            }
        });
        let action = crate::ui::password_login_ui::show(
            ctx,
            crate::ui::password_login_ui::View {
                language: self.language,
                login: &mut self.password_login.login,
                password: &mut self.password_login.password,
                show_password: &mut self.password_login.show_password,
                code: &mut self.password_login.code,
                stage: self.password_login.stage,
                pending: self.password_login.pending.is_some(),
                code_method: self.password_login.code_method,
                code_mask: self.password_login.code_mask.as_deref(),
                can_request_sms: self.password_login.can_request_sms,
                sms_notice: sms_notice.as_deref(),
                error: error.as_deref(),
            },
        );
        match action {
            Some(crate::ui::password_login_ui::Action::Cancel) => {
                self.cancel_password_login();
                if self.session.is_none() && !self.demo && self.pending.is_none() {
                    self.restore_session(ctx);
                }
            }
            Some(crate::ui::password_login_ui::Action::SubmitCredentials) => {
                self.submit_password_login(ctx);
            }
            Some(crate::ui::password_login_ui::Action::SubmitCode) => {
                if let Some(control) = &self.password_login.control {
                    self.password_login.error = None;
                    self.password_login.sms_notice = None;
                    control.submit_code(std::mem::take(&mut self.password_login.code));
                }
            }
            Some(crate::ui::password_login_ui::Action::RequestSms) => {
                if let Some(control) = &self.password_login.control {
                    self.password_login.error = None;
                    control.request_sms();
                }
            }
            Some(crate::ui::password_login_ui::Action::UseQr) => {
                self.connect_qr(ctx);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;
    use std::sync::atomic::AtomicUsize;

    /// An application created with `repaint` that goes on with `job`.
    fn app_after(ctx: &egui::Context, repaint: &RepaintTarget, job: RunningJob) -> MusicApp {
        let prefs = preferences::Snapshot::default();
        let mut app =
            MusicApp::new_with_preferences(ctx, false, Language::Russian, &prefs, repaint);
        app.follow_restore(job);
        app
    }

    #[test]
    fn a_restore_that_ended_before_the_window_shows_on_the_first_poll() {
        let repaint = RepaintTarget::default();
        let job = spawn_job(repaint.clone(), || Err(UiError::SessionLocked)).unwrap();
        while !job.worker.is_finished() {
            thread::sleep(Duration::from_millis(1));
        }
        let ctx = egui::Context::default();
        let mut app = app_after(&ctx, &repaint, job);
        assert!(app.restoring && app.pending.is_some());
        app.poll(&ctx);
        assert!(!app.restoring && app.pending.is_none());
        assert!(matches!(app.auth_error, Some(UiError::SessionLocked)));
    }

    #[test]
    fn a_restore_that_ends_later_wakes_the_window_the_app_has_by_then() {
        let repaint = RepaintTarget::default();
        let (release, held) = mpsc::channel::<()>();
        let job = spawn_job(repaint.clone(), move || {
            let _ = held.recv();
            Ok(Reply::NoSavedSession)
        })
        .unwrap();
        let ctx = egui::Context::default();
        let mut app = app_after(&ctx, &repaint, job);
        app.poll(&ctx);
        assert!(app.restoring && app.pending.is_some());
        // The window was recreated meanwhile.
        let next = egui::Context::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = wakes.clone();
        next.set_request_repaint_callback(move |_| {
            observed.fetch_add(1, Ordering::Relaxed);
        });
        app.repaint_target.set_context(&next);
        release.send(()).unwrap();
        app.workers.pop().unwrap().join().unwrap();
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        app.poll(&next);
        assert!(!app.restoring && app.pending.is_none() && app.auth_error.is_none());
    }

    /// The keyring may be asking for its password all this time.
    #[test]
    fn the_application_exits_without_waiting_for_a_restore() {
        let repaint = RepaintTarget::default();
        let (release, held) = mpsc::channel::<()>();
        let (ended, end) = mpsc::channel();
        let job = spawn_job(repaint.clone(), move || {
            let released = held.recv_timeout(Duration::from_secs(20)).is_ok();
            let _ = ended.send(released);
            Ok(Reply::NoSavedSession)
        })
        .unwrap();
        drop(app_after(&egui::Context::default(), &repaint, job));
        release.send(()).unwrap();
        assert!(end.recv().unwrap(), "exit waited for the restore");
    }

    /// A folder chooser stays open for as long as the person likes, and
    /// what only reads VK may wait for its answer.
    #[test]
    fn the_application_exits_without_waiting_for_folder_choosers_and_reads() {
        for name in [
            "vk-local-folder",
            "vk-download-folder",
            "vk-discography",
            "vk-artist-popular",
            "vk-artist-picks",
            "vk-artist-search",
            "vk-mix-ahead",
            "vk-link-handler",
        ] {
            let ctx = egui::Context::default();
            let mut app = crate::app::tests::search_test_app(&ctx);
            let (release, held) = mpsc::channel::<()>();
            let (ended, end) = mpsc::channel();
            app.workers.push(
                thread::Builder::new()
                    .name(name.into())
                    .spawn(move || {
                        let released = held.recv_timeout(Duration::from_secs(3)).is_ok();
                        let _ = ended.send(released);
                    })
                    .unwrap(),
            );
            drop(app);
            let _ = release.send(());
            assert!(end.recv().unwrap(), "exit waited for {name}");
        }
    }

    #[test]
    fn a_link_that_waits_for_the_sign_in_is_still_there_after_it() {
        let ctx = egui::Context::default();
        let mut app = crate::app::tests::search_test_app(&ctx);
        app.pending_link = crate::platform::link_router::parse("https://vk.ru/audio-1_2");
        assert!(app.pending_link.is_some());
        app.reset_for_sign_in();
        assert!(app.pending_link.is_some());
        app.reset();
        assert!(app.pending_link.is_none(), "a sign-out drops it");
    }
}
