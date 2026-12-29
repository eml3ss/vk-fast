use super::*;
use crate::ui::unfold::Unfold;

/// The pages at the top of the sidebar: how high one is, the gap between
/// them, and the room under the last one, before the library's divider.
const NAV_HEIGHT: f32 = 34.0;
const NAV_GAP: f32 = 2.0;
const NAV_BELOW: f32 = 12.0;

impl MusicApp {
    pub(super) fn playlist_ready(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.music.is_some())
            && (self.library.offset > 0 || self.library.exhausted)
    }

    pub(super) fn load_playlists(&mut self, ctx: &egui::Context, refresh: bool) {
        if self.playlist_request.is_some()
            || (!refresh && self.playlists_requested)
            || !self.playlist_ready()
        {
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        self.playlists_requested = true;
        self.playlist_error = None;
        self.start_screen_cache(ctx);
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = self.repaint_target.with_context(ctx);
        self.workers.retain(|worker| !worker.is_finished());
        match thread::Builder::new()
            .name("vk-playlists".into())
            .spawn(move || {
                let result = client
                    .playlists(owner, &worker_cancel)
                    .map_err(|error| client.confirm_expired(owner, error));
                let _ = sender.send(result);
                ctx.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.playlist_request = Some(PlaylistRequest {
                    owner,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.playlist_error = Some(ApiError::Network),
        }
    }

    pub(super) fn poll_playlists(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.playlist_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let request = self
            .playlist_request
            .take()
            .expect("Active playlist request");
        if request.canceled.load(Ordering::Acquire)
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        match result {
            Ok(playlists) => {
                self.editable_playlists = playlists
                    .iter()
                    .filter(|playlist| playlist.can_add_tracks)
                    .map(|playlist| playlist.album.clone())
                    .collect();
                self.playlist_items = playlists
                    .into_iter()
                    .map(|playlist| playlist_ui::PlaylistItem {
                        kind: playlist.kind,
                        release: playlist.release,
                        reference: playlist.album,
                        subtitle: playlist.byline,
                        can_edit: playlist.can_add_tracks,
                        pinned: false,
                    })
                    .collect();
                self.remember_playlist_order();
                self.sync_playlist_pins();
                self.playlist_error = None;
                self.save_library_cache();
            }
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("playlists", error);
            }
            Err(ApiError::Canceled) => {}
            Err(error) => self.playlist_error = Some(error),
        }
        ctx.request_repaint();
    }

    pub(super) fn playlist_create_window(&mut self, ctx: &egui::Context) {
        let Some(form) = &mut self.playlist_create_form else {
            return;
        };
        let error = form.error.as_ref().map(|error| {
            if *error == ApiError::Rejected {
                self.language
                    .text(
                        "VK не разрешил создать плейлист.",
                        "VK did not allow this playlist to be created.",
                    )
                    .into()
            } else {
                error.localized(self.language)
            }
        });
        let action = playlist_create_ui::show(
            ctx,
            playlist_create_ui::View {
                language: self.language,
                name: &mut form.name,
                creating: self.playlist_create_request.is_some(),
                error: error.as_deref(),
                focus_name: form.focus_name,
            },
        );
        form.focus_name = false;
        match action {
            Some(playlist_create_ui::Action::Cancel) => self.playlist_create_form = None,
            Some(playlist_create_ui::Action::Submit) => self.create_playlist(ctx),
            None => {}
        }
    }

    fn create_playlist(&mut self, ctx: &egui::Context) {
        if self.playlist_create_request.is_some() {
            return;
        }
        let Some(form) = &mut self.playlist_create_form else {
            return;
        };
        let title = form.name.trim().to_owned();
        if title.is_empty()
            || title.chars().count() > crate::vk::api::PLAYLIST_TITLE_MAX_CHARS
            || title.chars().any(char::is_control)
        {
            return;
        }
        let Some((owner, client)) = self
            .session
            .as_ref()
            .and_then(|session| {
                session
                    .music
                    .clone()
                    .map(|client| (session.profile.id, client))
            })
            .filter(|_| !self.demo)
        else {
            form.error = Some(ApiError::NoSession);
            return;
        };
        form.error = None;
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        let repaint = self.repaint_target.with_context(ctx);
        match thread::Builder::new()
            .name("vk-playlist-create".into())
            .spawn(move || {
                let result = client.create_playlist(owner, &title, &worker_cancel);
                let _ = sender.send(result);
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.playlist_create_request = Some(PlaylistCreateRequest {
                    owner,
                    canceled,
                    receiver,
                });
            }
            Err(_) => form.error = Some(ApiError::Network),
        }
    }

    pub(super) fn poll_playlist_create(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.playlist_create_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let request = self
            .playlist_create_request
            .take()
            .expect("Active playlist creation");
        if request.canceled.load(Ordering::Acquire)
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        match result {
            Ok(playlist) => {
                let reference = playlist.album;
                self.playlist_create_form = None;
                // A read begun before creation must not replace the new entry.
                self.playlist_request = None;
                self.playlist_items.retain(|item| {
                    item.reference.owner_id != reference.owner_id
                        || item.reference.id != reference.id
                });
                if playlist.can_add_tracks {
                    self.editable_playlists.retain(|item| {
                        item.owner_id != reference.owner_id || item.id != reference.id
                    });
                    self.editable_playlists.insert(0, reference.clone());
                }
                self.playlist_items.insert(
                    0,
                    playlist_ui::PlaylistItem {
                        kind: playlist.kind,
                        release: playlist.release,
                        reference: reference.clone(),
                        subtitle: playlist.byline,
                        can_edit: playlist.can_add_tracks,
                        pinned: false,
                    },
                );
                self.sync_playlist_pins();
                self.playlists_requested = true;
                self.playlist_error = None;
                self.load_playlists(ctx, true);
                self.navigate_music(ctx, MusicPage::Playlist(reference));
                self.playlist_notice(self.language.text("Плейлист создан", "Playlist created"));
            }
            Err(ApiError::Canceled) => {}
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("playlist_create", error);
            }
            Err(error) => {
                if let Some(form) = &mut self.playlist_create_form {
                    form.error = Some(error);
                }
            }
        }
        ctx.request_repaint();
    }

    /// A page of the app: slimmer than a settings section, and its name is
    /// semibold only while it is the one open.
    fn nav_item(
        ui: &mut egui::Ui,
        icon: Icon,
        label: &str,
        selected: bool,
        unfold: Unfold,
    ) -> egui::Response {
        Self::navigation_button(
            ui,
            icon,
            label,
            selected,
            NAV_HEIGHT,
            Some(SIDEBAR_PILL),
            unfold,
        )
    }

    /// `pill`: the list whose moving pill marks the selected item
    /// (`nav_pill`); without one the item paints its own.
    pub(super) fn navigation_button(
        ui: &mut egui::Ui,
        icon: Icon,
        label: &str,
        selected: bool,
        height: f32,
        pill: Option<&str>,
        unfold: Unfold,
    ) -> egui::Response {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
        let group = pill
            .map(egui::Id::new)
            .filter(|group| crate::ui::nav_pill::active(ui.ctx(), *group));
        let covered = match group {
            Some(group) => {
                if selected {
                    crate::ui::nav_pill::select(ui, group, response.id, rect, 9.0);
                }
                crate::ui::nav_pill::coverage(ui.ctx(), group, rect, selected)
            }
            None => f32::from(u8::from(selected)),
        };
        match group {
            None if selected => {
                ui.painter().rect_filled(rect, 9.0, theme::active());
            }
            // Under the pill, which passes over it.
            Some(group) if !selected && response.hovered() => {
                crate::ui::nav_pill::hover(ui, group, rect, 9.0, theme::panel_hover());
            }
            None if response.hovered() => {
                ui.painter().rect_filled(rect, 9.0, theme::panel_hover());
            }
            _ => {}
        }
        let icon_center = egui::pos2(unfold.icon_x(rect, 22.0), rect.center().y);
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(icon_center, egui::vec2(19.0, 19.0)),
            icon,
            crate::ui::nav_pill::blend(theme::muted(), theme::on_active(theme::accent()), covered),
        );
        if !unfold.is_icons() {
            let text = ui.visuals().text_color();
            let clip = if unfold.is_open() {
                ui.clip_rect()
            } else {
                crate::ui::unfold::cut(ui.clip_rect(), rect)
            };
            let weight = if pill == Some(SIDEBAR_PILL) {
                crate::ui::nav_pill::emphasis(ui.ctx(), response.id, selected)
            } else {
                1.0
            };
            let size = egui::TextStyle::Button.resolve(ui.style()).size;
            let galley = ui
                .painter()
                .layout_job(egui::text::LayoutJob::single_section(
                    label.to_owned(),
                    theme::between_weights(size, weight),
                ));
            ui.painter()
                .with_clip_rect(clip)
                .galley_with_override_text_color(
                    egui::pos2(rect.left() + 43.0, rect.center().y - galley.size().y * 0.5),
                    galley,
                    crate::ui::nav_pill::blend(text, theme::on_active(text), covered)
                        .gamma_multiply(unfold.labels()),
                );
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        if unfold.is_icons() {
            response.on_hover_text(label)
        } else {
            response
        }
    }

    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui) {
        let group = egui::Id::new(SIDEBAR_PILL);
        crate::ui::nav_pill::begin(ui, group);
        let open = self.sidebar_items(ui);
        crate::ui::nav_pill::finish(ui, group, theme::active());
        // A page is opened once the whole sidebar, playlists included, is
        // drawn: opening it in the middle left no item selected in that
        // frame (the one clicked drawn before, the old one after), and the
        // pill appeared on an item above without moving up to it.
        match open {
            Some(MusicPage::Home) => self.open_home(ui.ctx()),
            Some(MusicPage::Search(_)) => self.open_search(ui.ctx(), None),
            Some(page) => self.navigate_music(ui.ctx(), page),
            None => {}
        }
    }

    /// The page clicked, opened by the caller.
    fn sidebar_items(&mut self, ui: &mut egui::Ui) -> Option<MusicPage> {
        let language = self.language;
        let unfold = self.left_motion.unfold;
        let mut open = None;
        let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, NAV_GAP);
        if Self::nav_item(
            ui,
            Icon::Home,
            language.text("Главная", "Home"),
            !matches!(
                self.sidebar_page(),
                MusicPage::Library
                    | MusicPage::Explore(_)
                    | MusicPage::Search(_)
                    | MusicPage::Playlist(_)
                    | MusicPage::Album(_)
                    | MusicPage::Artist(_)
                    | MusicPage::LocalFiles
            ),
            unfold,
        )
        .clicked()
        {
            open = Some(MusicPage::Home);
        }
        if Self::nav_item(
            ui,
            Icon::Compass,
            language.text("Обзор", "Explore"),
            matches!(self.sidebar_page(), MusicPage::Explore(_)),
            unfold,
        )
        .clicked()
        {
            open = Some(MusicPage::Explore(None));
        }
        if Self::nav_item(
            ui,
            Icon::Search,
            language.text("Поиск", "Search"),
            matches!(self.page, MusicPage::Search(_)),
            unfold,
        )
        .clicked()
        {
            open = Some(MusicPage::Search(String::new()));
        }
        if Self::nav_item(
            ui,
            Icon::Heart,
            language.text("Моя музыка", "My music"),
            *self.sidebar_page() == MusicPage::Library,
            unfold,
        )
        .clicked()
        {
            open = Some(MusicPage::Library);
        }
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.music.is_none())
        {
            // Without VK there is no library list: local files stand alone.
            // While the saved sign-in is restored, their place in that list
            // is not known yet, and shown here the row would jump there.
            if self.local.enabled
                && !self.restoring
                && Self::nav_item(
                    ui,
                    Icon::Folder,
                    language.text("Локальные треки", "Local tracks"),
                    self.page == MusicPage::LocalFiles,
                    unfold,
                )
                .clicked()
            {
                open = Some(MusicPage::LocalFiles);
            }
            return open;
        }
        ui.spacing_mut().item_spacing.y = spacing;
        ui.add_space(NAV_BELOW - NAV_GAP);
        let (divider, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(divider.left() + 6.0, divider.center().y),
                egui::pos2(divider.right() - 6.0, divider.center().y),
            ],
            egui::Stroke::new(1.0, theme::tone(Color32::from_rgb(57, 65, 77))),
        );
        ui.add_space(0.0);
        let selected = match &self.page {
            MusicPage::Playlist(playlist) | MusicPage::Album(playlist) => {
                Some((playlist.owner_id, playlist.id))
            }
            MusicPage::LocalFiles => Some(playlist_ui::LOCAL_FILES),
            _ => None,
        };
        let error = self
            .playlist_error
            .as_ref()
            .or(self.library_browser.error.as_ref())
            .map(|error| error.localized(language));
        self.refresh_local_sidebar();
        let library_loading = self.playlist_request.is_some()
            || !self.playlists_requested
            || self.library_browser.loading();
        let playback = self.sidebar_playback();
        if let Some(action) = playlist_ui::show_sidebar(
            ui,
            &mut self.covers,
            &mut self.library_browser.sidebar,
            playlist_ui::SidebarView {
                language,
                items: self
                    .local
                    .sidebar
                    .as_ref()
                    .map_or(&self.playlist_items, |(_, items)| items),
                artists: &self.library_browser.artists,
                selected,
                selected_artist: match &self.page {
                    MusicPage::Artist(artist) => Some(&artist.id),
                    _ => None,
                },
                loading: library_loading,
                error: error.as_deref(),
                playback,
                unfold,
            },
        ) {
            self.playlist_sidebar_action(ui.ctx(), action);
        }
        open
    }

    pub(super) fn add_track_to_playlist(
        &mut self,
        ctx: &egui::Context,
        source: Track,
        target: AlbumRef,
    ) {
        if self.demo
            || crate::audio::local_music::is_local(&source)
            || !self.search_ready()
            || self.playlist_add_request.is_some()
            || self.like_request.is_some()
        {
            return;
        }
        if !self
            .editable_playlists
            .iter()
            .any(|playlist| playlist.owner_id == target.owner_id && playlist.id == target.id)
        {
            self.track_menu_error = Some(ApiError::Rejected);
            return;
        }
        if self.take_back_playlist_removal(&target, source.key()) {
            self.track_added_notice();
            return;
        }
        let Some(session) = &self.session else { return };
        let Some(client) = session.music.clone() else {
            return;
        };
        let owner = session.profile.id;
        let removals = self.settle_playlist_removals(&target);
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_cancel = canceled.clone();
        let worker_target = target.clone();
        let source_key = source.key();
        let repaint = self.repaint_target.with_context(ctx);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.like_error = None;
        match thread::Builder::new()
            .name("vk-playlist-add".into())
            .spawn(move || {
                removals.wait(&worker_cancel);
                let result =
                    client.add_to_playlist(owner, &worker_target, source_key, &worker_cancel);
                let _ = sender.send(result);
                repaint.request_repaint();
            }) {
            Ok(worker) => {
                self.workers.push(worker);
                self.playlist_add_request = Some(PlaylistAddRequest {
                    owner,
                    source,
                    target,
                    canceled,
                    receiver,
                });
            }
            Err(_) => self.track_menu_error = Some(ApiError::Network),
        }
    }

    fn track_added_notice(&mut self) {
        self.playlist_notice(
            self.language
                .text("Трек добавлен в плейлист", "Track added to playlist"),
        );
    }

    pub(super) fn poll_playlist_add(&mut self, ctx: &egui::Context) {
        let Some(request) = &self.playlist_add_request else {
            return;
        };
        let result = match request.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ApiError::Network),
        };
        let request = self
            .playlist_add_request
            .take()
            .expect("Active playlist addition");
        if request.canceled.load(Ordering::Acquire)
            || self
                .session
                .as_ref()
                .is_none_or(|session| session.profile.id != request.owner)
        {
            return;
        }
        match result {
            Ok(owned) => {
                if owned.0 == request.owner {
                    self.apply_library_change(ctx, &request.source, LibraryChange::Added(owned));
                }
                let playlist_key = MusicPage::Playlist(request.target.clone())
                    .detail_key()
                    .unwrap();
                let album_key = MusicPage::Album(request.target.clone())
                    .detail_key()
                    .unwrap();
                let active = self.page.detail_key();
                for key in [&playlist_key, &album_key] {
                    if active.as_deref() != Some(key) {
                        self.details.remove(key);
                    }
                }
                if active.as_deref() == Some(&playlist_key) || active.as_deref() == Some(&album_key)
                {
                    self.ensure_detail(ctx, true);
                }
                // A confirmed mutation is a reason to update the sidebar once.
                self.load_playlists(ctx, true);
                self.track_added_notice();
            }
            Err(ApiError::Canceled) => {}
            Err(error @ (ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount)) => {
                self.disconnect_session("track_menu", error);
            }
            Err(error) => self.track_menu_error = Some(error),
        }
        ctx.request_repaint();
    }
}
