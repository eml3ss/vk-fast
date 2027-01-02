use super::*;
use crate::ui::spinner;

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
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.home_error = Some(ApiError::Network),
        }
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

    /// The artists of the sidebar: whose tracks are loading to start, and whose
    /// play, from any page of theirs.
    pub(super) fn sidebar_artist_playback(&self) -> (Option<String>, Option<String>) {
        let pending = self.playlist_controls.pending_artist().map(str::to_owned);
        let active = self
            .queue_origin
            .as_deref()
            .filter(|_| !self.mix_active && self.playing.is_some())
            .and_then(|origin| origin.split_once(':'))
            .filter(|(kind, _)| matches!(*kind, "artist" | "artist-popular" | "artist-library"))
            .map(|(_, id)| id.to_owned());
        (pending, active)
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

    /// Optional blocks: a failed catalog keeps the legacy Home as it is.
    /// «Похоже на прослушанное» in the place Home keeps for it.
    fn similar_rows(&mut self, ui: &mut egui::Ui) {
        use crate::vk::api::ExploreItems;
        // Lent for the frame and put back below.
        let Some(block) = self.home_catalog.similar.take() else {
            return;
        };
        let mut action = None;
        if let ExploreItems::Tracks(tracks) = &block.items {
            let active = self.shows_pause();
            let language = self.language;
            self.row_number_count = tracks.len();
            crate::ui::carousel::carousel_with_arrow_y(
                ui,
                "home-similar",
                &home_ui::similar_columns(ui, tracks.len()),
                home_ui::similar_height(tracks.len()),
                // Between two rows, clear of the buttons at their ends.
                home_ui::SIMILAR_ROW + home_ui::SIMILAR_ROW_GAP / 2.0,
                language,
                |ui, column| {
                    ui.spacing_mut().item_spacing.y = home_ui::SIMILAR_ROW_GAP;
                    let first = column * home_ui::SIMILAR_ROWS;
                    let rows = tracks.iter().enumerate().skip(first);
                    for (index, track) in rows.take(home_ui::SIMILAR_ROWS) {
                        let extra = track_sort::Extra::default();
                        if let Some(intent) = self.track_row(ui, track, index, active, extra) {
                            action = Some(intent);
                        }
                    }
                },
            );
            self.row_number_count = 0;
        }
        let ctx = ui.ctx().clone();
        let again = match &action {
            Some(TrackAction::Play(key)) => {
                self.playing.as_ref().is_some_and(|own| own.key() == *key)
            }
            _ => false,
        };
        match &action {
            Some(TrackAction::Play(_)) if again => self.toggle_playback(&ctx),
            Some(TrackAction::Play(key)) => self.play_block(&ctx, &block, *key),
            _ => {}
        }
        self.home_catalog.similar = Some(block);
        if let Some(action) = action.filter(|action| !matches!(action, TrackAction::Play(_))) {
            self.handle_track_action(&ctx, action);
        }
    }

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
            self.save_home_cache();
        }
    }

    /// Whether `playlist` is one VK puts together for Home: it has a card
    /// there, or was made for this account (VK numbers those below zero).
    pub(super) fn home_collection(&self, playlist: &AlbumRef) -> bool {
        self.home_sources
            .iter()
            .any(|source| source.key() == (playlist.owner_id, playlist.id))
            || (playlist.id < 0
                && self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.profile.id == playlist.owner_id))
    }

    /// VK gave nothing for `playlist`. It takes its seasonal collections
    /// down, so for one of Home's it is asked what is there now, and only
    /// that answer tells whether anything is wrong. False for any other.
    pub(super) fn collection_refused(
        &mut self,
        ctx: &egui::Context,
        playlist: &AlbumRef,
        error: Option<ApiError>,
    ) -> bool {
        if !self.home_collection(playlist) {
            return false;
        }
        self.load_home(ctx);
        if self.home_request.is_none() {
            return false;
        }
        self.home_refused = Some(((playlist.owner_id, playlist.id), error));
        true
    }

    /// Whether the open page is a collection that Home is asked about.
    pub(super) fn asking_about_collection(&self) -> bool {
        self.home_refused
            .as_ref()
            .is_some_and(|(key, _)| self.shows_playlist(*key))
    }

    fn shows_playlist(&self, key: (i64, i64)) -> bool {
        matches!(&self.page, MusicPage::Playlist(open) if (open.owner_id, open.id) == key)
    }

    /// Home is here: a refused collection it still lists does have a problem,
    /// and one it no longer lists goes without a word, to Home when its page
    /// is open with nothing to show.
    fn settle_refused_collection(&mut self, key: (i64, i64), error: Option<ApiError>) {
        let open = self.shows_playlist(key);
        if self.home_sources.iter().any(|source| source.key() == key) {
            if open {
                self.detail_error = error;
            } else {
                self.home_error = error;
            }
            return;
        }
        let page = format!("playlist:{}_{}", key.0, key.1);
        let empty = |page: &Arc<DetailPage>| page.tracks().is_empty();
        if self.details.get(&page).is_none_or(empty) {
            self.details.remove(&page);
            if open {
                self.page = MusicPage::Home;
                self.detail_error = None;
            }
        }
    }

    pub(super) fn poll_home(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.home_request else {
            return;
        };
        let owner = request.owner;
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
            Ok(sources) => {
                self.home_sources = sources;
                self.home_error = None;
                if let Some((key, error)) = refused {
                    self.settle_refused_collection(key, error);
                }
                self.save_home_cache();
            }
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("home", error);
            }
            Err(ApiError::Canceled) => {}
            Err(error) => {
                if let Some((key, refused)) = refused
                    && self.shows_playlist(key)
                {
                    self.detail_error = refused;
                }
                self.home_error = Some(error);
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn home_content(&mut self, ui: &mut egui::Ui, backdrop: Option<&home_ui::Backdrop>) {
        // As tall as My music's title row, so the two names stand alike.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 38.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_height(38.0);
                let title = theme::inset_heading(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(self.language.text("Главная", "Home"))
                                .text_style(egui::TextStyle::Heading)
                                .size(26.0),
                        )
                        .selectable(false),
                    )
                });
                // Any of its blocks: VK's picks, the rows of the catalog or
                // the tiles of My music.
                let busy = !self.home_sources.is_empty()
                    && (self.home_request.is_some()
                        || self.catalog_request.is_some()
                        || self.pending.is_some());
                let after = title.rect.right_center() + egui::vec2(8.0, 0.0);
                let font = egui::FontId::new(26.0, theme::semibold());
                spinner::beside_title(ui, after, font, spinner::late(ui, "home", busy));
            },
        );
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
        let playback = self.cover_playback();
        // What VK Mix plays, for the fan of covers.
        let mut mix_tracks = Vec::new();
        if self.mix_active
            && self.mix_seed.is_none()
            && self.mix_style == preferences::MixStyle::Fan
            && let Some(track) = &self.playing
        {
            mix_tracks.push(track.clone());
            mix_tracks.extend(self.next_tracks(2));
        }
        let catalog_mix = self.catalog_mix.as_ref();
        let mut track_rows = home_ui::TrackRows::default();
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
                mix_style: self.mix_style,
                mix_tracks: &mix_tracks,
                mix_choice: self
                    .mix_tuning
                    .as_ref()
                    .and_then(|tuning| tuning.choices.first())
                    .map(|choice| choice.title.as_str()),
                mix_playing: self.mix_active && self.mix_seed.is_none() && shows_pause,
                loading: self.home_request.is_some()
                    || (!self.home_requested && self.pending.is_some() && self.session.is_some()),
                collections: &self.home_sources,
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
            backdrop,
            &mut track_rows,
        );
        // Friends' playlist tracks take the same context menu as track lists.
        let mut track_action = None;
        for (response, track) in &track_rows.menus {
            if let Some(intent) = self.track_popup(ui, response, response.rect, track, None) {
                track_action = Some(intent);
            }
        }
        if let Some(intent) = track_action {
            self.handle_track_action(&ui.ctx().clone(), intent);
        }
        if let Some(mut place) = track_rows.similar {
            self.similar_rows(&mut place);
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
            Some(home_ui::Action::OpenFriends) => {
                if let Some(source) = self.home_catalog.friends_all.clone() {
                    let title = self
                        .language
                        .text("Слушайте друг друга", "Listen with friends");
                    let title = title.to_owned();
                    let link = crate::vk::api::ExploreLink { title, source };
                    self.navigate_music(&ctx, MusicPage::Explore(Some(link)));
                }
            }
            Some(home_ui::Action::OpenEditorial) => {
                let all = self.home_catalog.editorial.as_ref();
                if let Some(link) = all.and_then(|block| block.all.clone()) {
                    self.navigate_music(&ctx, MusicPage::Explore(Some(link)));
                }
            }
            Some(home_ui::Action::OpenSimilar) => {
                let all = self.home_catalog.similar.as_ref();
                if let Some(link) = all.and_then(|block| block.all.clone()) {
                    self.navigate_music(&ctx, MusicPage::Explore(Some(link)));
                }
            }
            Some(home_ui::Action::SignIn) => self.open_password_login(),
            Some(home_ui::Action::Retry) => self.reload_page(&ctx),
            None => {}
        }
    }
}
