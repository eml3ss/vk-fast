use super::*;
use crate::ui::spinner::Spinner;

#[cfg(test)]
mod tests;

impl MusicApp {
    pub fn open_home(&mut self, ctx: &egui::Context) {
        self.navigate_music(ctx, MusicPage::Home);
        if !self.home_requested && (self.library.offset > 0 || self.library.exhausted) {
            self.load_home(ctx);
        }
    }

    pub(super) fn load_home(&mut self, ctx: &egui::Context) {
        if self.home_request.is_some() {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        self.home_requested = true;
        self.home_error = None;
        self.start_screen_cache(ctx);
        // The catalog's blocks come with the same reply, unless an earlier
        // load is still bringing them.
        let (catalog_sender, catalog_request) = self
            .catalog_request
            .is_none()
            .then(|| {
                let (sender, receiver) = mpsc::sync_channel(1);
                let request = CatalogRequest {
                    owner,
                    canceled: Arc::new(AtomicBool::new(false)),
                    receiver,
                };
                (sender, request)
            })
            .unzip();
        let canceled = Arc::new(AtomicBool::new(false));
        let reply_cancel = catalog_request
            .as_ref()
            .map_or(&canceled, |request| &request.canceled)
            .clone();
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-home".into())
            .spawn(move || {
                let result = client
                    .home(owner, &reply_cancel, &worker_cancel, |catalog| {
                        if let Some(sender) = catalog_sender {
                            let _ = sender.send(catalog);
                            ctx.request_repaint();
                        }
                    })
                    .map(HomeReply::Catalog)
                    .map_err(|error| client.confirm_expired(owner, error));
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                if catalog_request.is_some() {
                    self.catalog_request = catalog_request;
                }
                self.home_request = Some(HomeRequest {
                    owner,
                    collection: None,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.home_error = Some(ApiError::Network),
        }
    }

    pub(super) fn open_collection(&mut self, ctx: &egui::Context, id: String, reload: bool) {
        self.home_autoplay = None;
        if !self.home_sources.iter().any(|source| source.id == id) {
            self.leave_gone_collection();
            return;
        }
        self.navigate_music(ctx, MusicPage::Collection(id.clone()));
        self.home_error = None;
        if !reload
            && self
                .home_collections
                .iter()
                .any(|collection| collection.id == id && !collection.tracks.is_empty())
        {
            return;
        }
        self.load_collection_tracks(ctx, id);
    }

    /// Which album or playlist is current or loading, for cover play buttons.
    pub(super) fn cover_playback(&self) -> crate::ui::cover_play::Playback {
        let active = self
            .queue_origin
            .as_deref()
            .filter(|_| !self.mix_active && self.playing.is_some())
            .and_then(|origin| {
                origin
                    .strip_prefix("album:")
                    .or_else(|| origin.strip_prefix("playlist:"))
            })
            .and_then(|key| key.split_once('_'))
            .and_then(|(owner, id)| Some((owner.parse().ok()?, id.parse().ok()?)));
        crate::ui::cover_play::Playback {
            pending: self.playlist_controls.pending_play(),
            active,
            audible: self.shows_pause(),
        }
    }

    /// The sidebar's covers: VK's collections, and the local files' row
    /// while its queue plays.
    pub(super) fn sidebar_playback(&self) -> crate::ui::cover_play::Playback {
        let mut playback = self.cover_playback();
        if playback.active.is_none()
            && !self.mix_active
            && self.playing.is_some()
            && self.queue_origin.as_deref() == Some("local")
        {
            playback.active = Some(playlist_ui::LOCAL_FILES);
        }
        playback
    }

    /// A cover's play button: toggle the current collection, or start it in
    /// the background without leaving the page.
    pub(super) fn play_cover(&mut self, ctx: &egui::Context, reference: AlbumRef, page: MusicPage) {
        let key = (reference.owner_id, reference.id);
        if self.cover_playback().active == Some(key) {
            self.toggle_playback(ctx);
        } else {
            self.play_collection(ctx, reference, page, false);
        }
    }

    /// The covers of Home's My music and Recent cards: pause or resume the
    /// list when it is the current queue, else play it as its page would, in
    /// the page's order, without opening it.
    pub(super) fn play_home_page(&mut self, ctx: &egui::Context, page: MusicPage) {
        let home = std::mem::replace(&mut self.page, page.clone());
        if self.playing.is_some() && self.queue_origin.as_ref() == Some(&self.view_queue_origin()) {
            self.page = home;
            self.toggle_playback(ctx);
            return;
        }
        self.unavailable_playback.clear();
        self.leave_mix();
        self.prepare_view_queue();
        self.page = home;
        if let Some(first) = self.first_playback_key() {
            self.play_order.select_source(first);
            self.play_track(ctx, first);
        } else {
            // Nothing is loaded in this order yet: its page loads it.
            self.navigate_music(ctx, page);
        }
    }

    /// Home's play button: start the collection, or toggle it when it is the
    /// current queue. Missing tracks load in place; it never opens the page.
    pub(super) fn play_home_collection(&mut self, ctx: &egui::Context, id: String) {
        let origin = format!("collection:{id}");
        if !self.mix_active
            && self.playing.is_some()
            && self.queue_origin.as_deref() == Some(origin.as_str())
        {
            self.toggle_playback(ctx);
            return;
        }
        self.leave_mix();
        let tracks = self
            .home_collections
            .iter()
            .find(|collection| collection.id == id)
            .map(|collection| collection.tracks.clone())
            .unwrap_or_default();
        if !tracks.is_empty() {
            self.start_queue_from(ctx, tracks, origin);
        } else {
            self.home_error = None;
            self.load_collection_tracks(ctx, id.clone());
            if self.home_request.is_some() {
                self.home_autoplay = Some(id);
                self.advance_on_load = false;
            }
        }
    }

    /// Fetch a Home collection's tracks in the background, wherever the user is.
    fn load_collection_tracks(&mut self, ctx: &egui::Context, id: String) {
        let Some(source) = self
            .home_sources
            .iter()
            .find(|source| source.id == id)
            .cloned()
        else {
            return;
        };
        self.home_request = None;
        self.home_refused = None;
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
        let request_id = id.clone();
        match thread::Builder::new()
            .name("vk-home-playlist".into())
            .spawn(move || {
                let result = client
                    .playlist_tracks(owner, &source, &worker_cancel)
                    .map(|tracks| HomeReply::Tracks(id, tracks))
                    .map_err(|error| client.confirm_expired(owner, error));
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.home_request = Some(HomeRequest {
                    owner,
                    collection: Some(request_id),
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.home_error = Some(ApiError::Network),
        }
    }

    /// Optional blocks: a failed catalog keeps the legacy Home as it is.
    pub(super) fn poll_home_catalog(&mut self) {
        let Some(request) = &self.catalog_request else {
            return;
        };
        let owner = request.owner;
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        self.catalog_request = None;
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        if let Ok(catalog) = result {
            self.home_catalog = catalog;
            self.rebuild_home_collections();
            self.save_home_cache();
        }
    }

    /// Every collection VK names gets its card, even one named like a mood
    /// ("New Year" is both). Tracks already loaded into a card are kept, and
    /// so is a collection VK no longer lists, after the others and without a
    /// card: its page may be open, or a step Back away.
    pub(super) fn rebuild_home_collections(&mut self) {
        let mut previous = std::mem::take(&mut self.home_collections);
        self.home_collections = self
            .home_sources
            .iter()
            .map(|source| home_ui::Collection {
                id: source.id.clone(),
                title: source.title.clone(),
                subtitle: source.subtitle.clone(),
                cover_url: source.cover_url.clone(),
                tracks: previous
                    .iter()
                    .find(|collection| collection.id == source.id && !collection.tracks.is_empty())
                    .map_or_else(
                        || source.tracks.clone(),
                        |collection| collection.tracks.clone(),
                    ),
            })
            .collect();
        previous.retain(|collection| {
            !collection.tracks.is_empty()
                && !self
                    .home_sources
                    .iter()
                    .any(|source| source.id == collection.id)
        });
        self.home_collections.append(&mut previous);
    }

    /// How many of the collections have a card: those VK lists.
    fn home_cards(&self) -> usize {
        self.home_sources.len().min(self.home_collections.len())
    }

    /// The page of a collection VK no longer lists, with nothing to show,
    /// gives way to Home.
    fn leave_gone_collection(&mut self) {
        if let MusicPage::Collection(id) = &self.page
            && !self
                .home_collections
                .iter()
                .any(|collection| collection.id == *id)
        {
            self.page = MusicPage::Home;
        }
    }

    pub(super) fn poll_home(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.home_request else {
            return;
        };
        let (owner, asked) = (request.owner, request.collection.clone());
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        self.home_request = None;
        let refused = self.home_refused.take();
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.profile.id != owner)
        {
            return;
        }
        if result.is_ok() {
            self.track_view_cache.invalidate();
        }
        match result {
            Ok(HomeReply::Catalog(sources)) => {
                self.home_sources = sources;
                self.rebuild_home_collections();
                // A collection VK took down has just lost its card, and
                // nothing is wrong; one still there does have a problem.
                self.home_error = refused
                    .filter(|(id, _)| self.home_sources.iter().any(|source| source.id == *id))
                    .map(|(_, error)| error);
                self.leave_gone_collection();
                self.save_home_cache();
            }
            Ok(HomeReply::Tracks(id, tracks)) => {
                let autoplay = self
                    .home_autoplay
                    .take()
                    .is_some_and(|pending| pending == id);
                if let Some(collection) = self
                    .home_collections
                    .iter_mut()
                    .find(|collection| collection.id == id)
                {
                    collection.tracks = tracks.clone();
                }
                self.home_error = None;
                if tracks.is_empty() {
                    // Perhaps VK took it down: Home tells what is there now.
                    self.load_home(ctx);
                } else if autoplay {
                    self.start_queue_from(ctx, tracks, format!("collection:{id}"));
                }
            }
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("home", error);
            }
            Err(ApiError::Canceled) => {}
            Err(error) => {
                self.home_autoplay = None;
                if let (Some(id), ApiError::Rejected) = (asked, &error) {
                    self.load_home(ctx);
                    if self.home_request.is_some() {
                        self.home_refused = Some((id, error));
                        return;
                    }
                }
                self.home_error = Some(error);
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn home_content(&mut self, ui: &mut egui::Ui) {
        // The same title row as My music: refresh sits at the top right.
        let refresh_enabled = (self.session.is_some() || self.demo)
            && self.home_request.is_none()
            && self.catalog_request.is_none()
            && !(self.pending.is_some() && !self.home_requested);
        let mut refresh = false;
        ui.horizontal(|ui| {
            theme::inset_heading(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(self.language.text("Главная", "Home"))
                            .text_style(egui::TextStyle::Heading)
                            .size(26.0),
                    )
                    .selectable(false),
                )
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                refresh = icons::compact_button(
                    ui,
                    Icon::Refresh,
                    self.language.text("Обновить", "Refresh"),
                    refresh_enabled,
                    false,
                )
                .clicked();
            });
        });
        if refresh {
            let ctx = ui.ctx().clone();
            self.load_home(&ctx);
            // Home shows the My music track count: refresh it too.
            if self.pending.is_none() {
                self.load_page(&ctx, true);
            }
        }
        ui.add_space(8.0);
        #[cfg(feature = "screenshot")]
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                egui::Id::new("home-screenshot"),
                self.screenshot_path.is_some(),
            )
        });
        let error = self
            .mix_error
            .as_ref()
            .filter(|_| !matches!(self.mix_seed, Some(MixSeed::Playlist(_))))
            .or(self.home_error.as_ref())
            .map(|error| error.localized(self.language))
            .or_else(|| {
                self.auth_error
                    .as_ref()
                    .map(|error| error.message(self.language))
            });
        if let Some(playlist) = &mut self.home_catalog.recent {
            self.album_titles.name_release(playlist);
        }
        let cards = self.home_cards();
        let playback = self.cover_playback();
        let catalog_mix = self.catalog_mix.as_ref();
        let mut track_rows = Vec::new();
        let shows_pause = self.shows_pause();
        let action = home_ui::show(
            ui,
            &mut self.covers,
            home_ui::HomeView {
                language: self.language,
                library: &self.library.tracks,
                library_total: self.library.total,
                recent: &self.recent,
                playing: self.playing.as_ref(),
                queue_origin: self.queue_origin.as_deref(),
                connected: self.session.is_some() || self.demo,
                mix_loading: self
                    .mix_request
                    .as_ref()
                    .is_some_and(|request| request.start && request.seed.is_none()),
                mix_choice: self
                    .mix_tuning
                    .as_ref()
                    .and_then(|tuning| tuning.choices.first())
                    .map(|choice| choice.title.as_str()),
                mix_playing: self.mix_active && self.mix_seed.is_none() && shows_pause,
                loading: self.home_request.is_some()
                    || (!self.home_requested && self.pending.is_some() && self.session.is_some()),
                collections: &self.home_collections[..cards],
                active_collection: self
                    .queue_origin
                    .as_deref()
                    .filter(|_| !self.mix_active && self.playing.is_some())
                    .and_then(|origin| origin.strip_prefix("collection:")),
                pending_collection: self
                    .home_autoplay
                    .as_deref()
                    .filter(|_| self.home_request.is_some()),
                catalog: &self.home_catalog,
                active_mix: catalog_mix
                    .filter(|_| self.mix_active)
                    .filter(|(session, _)| self.mix_seed == Some(MixSeed::Catalog(*session)))
                    .map(|(_, mix)| mix),
                active_mix_playing: shows_pause,
                pending_mix: catalog_mix
                    .filter(|(session, _)| {
                        self.mix_request.as_ref().is_some_and(|request| {
                            request.start && request.seed == Some(MixSeed::Catalog(*session))
                        })
                    })
                    .map(|(_, mix)| mix),
                playback,
                error: error.as_deref(),
            },
            &mut track_rows,
        );
        // Friends' playlist tracks take the same context menu as track lists.
        let mut track_action = None;
        for (response, track) in &track_rows {
            if let Some(intent) = self.track_popup(ui, response, response.rect, track, None) {
                track_action = Some(intent);
            }
        }
        if let Some(intent) = track_action {
            self.handle_track_action(&ui.ctx().clone(), intent);
        }
        // Like My music: a small spinner in the corner while any Home block
        // (VK's picks, the catalog rows or the library tiles) is loading.
        if self.home_request.is_some() || self.catalog_request.is_some() || self.pending.is_some() {
            let area = ui.clip_rect();
            Spinner::new().size(16.0).paint_at(
                ui,
                egui::Rect::from_center_size(
                    area.right_bottom() - egui::vec2(14.0, 14.0),
                    egui::vec2(16.0, 16.0),
                ),
            );
        }
        let ctx = ui.ctx().clone();
        match action {
            Some(home_ui::Action::OpenLibrary) => self.navigate_music(&ctx, MusicPage::Library),
            Some(home_ui::Action::OpenRecent) => {
                self.navigate_music(&ctx, MusicPage::Recent);
            }
            Some(home_ui::Action::PlayLibrary) => self.play_home_page(&ctx, MusicPage::Library),
            Some(home_ui::Action::PlayRecent) => self.play_home_page(&ctx, MusicPage::Recent),
            Some(home_ui::Action::PlayMix) => self.play_mix(&ctx),
            Some(home_ui::Action::ResetMix) => self.reset_mix_choices(&ctx),
            Some(home_ui::Action::ConfigureMix) => self.open_mix_settings(&ctx),
            Some(home_ui::Action::ConfigureRecommendations) => {
                self.open_recommendation_settings(&ctx);
            }
            Some(home_ui::Action::OpenCollection(id)) => self.open_collection(&ctx, id, false),
            Some(home_ui::Action::PlayCollection(id)) => self.play_home_collection(&ctx, id),
            Some(home_ui::Action::PlayCatalogMix(mix)) => {
                let catalog = &self.home_catalog;
                let tiles = catalog.genres.iter().chain(&catalog.moods);
                let name = tiles
                    .map(|tile| (&tile.mix, &tile.title))
                    .chain(
                        catalog
                            .artist_mixes
                            .iter()
                            .map(|card| (&card.mix, &card.title)),
                    )
                    .find(|(own, _)| **own == mix)
                    .map(|(_, title)| title.clone())
                    .unwrap_or_default();
                self.play_catalog_mix(&ctx, mix, name, MusicPage::Home);
            }
            Some(home_ui::Action::OpenPlaylist(reference)) => {
                let page = self.sidebar_collection_page(reference);
                self.navigate_music(&ctx, page);
            }
            Some(home_ui::Action::PlayPlaylist(reference)) => {
                let page = self.sidebar_collection_page(reference.clone());
                self.play_cover(&ctx, reference, page);
            }
            Some(home_ui::Action::PlayFriendTrack(_, key))
                if self
                    .playing
                    .as_ref()
                    .is_some_and(|track| track.key() == key) =>
            {
                // Like Recently played: the playing track pauses and resumes.
                self.toggle_playback(&ctx);
            }
            Some(home_ui::Action::PlayFriendTrack(playlist, key)) => {
                let found = self
                    .home_catalog
                    .friends
                    .iter()
                    .find(|friend| (friend.playlist.owner_id, friend.playlist.id) == playlist)
                    .map(|friend| (friend.playlist.clone(), friend.tracks.clone()));
                if let Some((reference, tracks)) = found
                    && tracks.iter().any(|track| track.key() == key)
                {
                    self.leave_mix();
                    let origin = format!("friend-playlist:{}_{}", playlist.0, playlist.1);
                    self.name_queue(&origin, &MusicPage::Playlist(reference));
                    self.replace_play_queue_from(Some(tracks), origin);
                    self.play_track(&ctx, key);
                }
            }
            Some(home_ui::Action::SignIn) => self.open_password_login(),
            None => {}
        }
    }
}
