use super::*;
use crate::platform::file_manager;

/// A track row in a list, its cover and its title: a fifth larger on iOS,
/// for a finger.
pub(super) const TRACK_ROW: f32 = if cfg!(target_os = "ios") { 65.0 } else { 54.0 };
pub(super) const TRACK_COVER: f32 = if cfg!(target_os = "ios") { 48.0 } else { 40.0 };
const TRACK_TITLE: f32 = if cfg!(target_os = "ios") { 16.8 } else { 14.0 };

/// The artists' line of a track row: the small style, larger on iOS.
fn track_small(ui: &egui::Ui) -> egui::FontId {
    let mut font = egui::TextStyle::Small.resolve(ui.style());
    if cfg!(target_os = "ios") {
        font.size *= 1.2;
    }
    font
}

/// iOS: the room a track row keeps on its right for "⋯".
const IOS_ROW_MORE: f32 = 40.0;

/// Where a track list page's collapsing top is drawn (`collapsed_header`).
#[derive(Clone, Copy)]
struct CollapsedHeader {
    /// Where the list starts.
    top: f32,
    /// The list's scroll this frame.
    offset: f32,
    /// Where the list's view ends.
    bottom: f32,
    height_id: egui::Id,
    pagination_id: egui::Id,
    show_date: track_sort::Extra,
    index_width: f32,
}

impl MusicApp {
    // Reserve the complete list height, but lay out only rows in the viewport.
    // Detail pages share this with search so large playlists do not create
    // widgets and text layouts for every off-screen track.
    /// Track rows that can be dragged into a new order, sliding like the
    /// sidebar. Rows are looked up in the open list by display row.
    #[allow(clippy::too_many_arguments)]
    fn lane_track_rows(
        &mut self,
        ui: &mut egui::Ui,
        id: &'static str,
        origin_y: f32,
        range: std::ops::Range<usize>,
        count: usize,
        source: &dyn Fn(usize) -> usize,
        active: bool,
        show_date: track_sort::Extra,
        visit: &mut dyn FnMut(&Track),
    ) -> Option<TrackAction> {
        let lane_id = egui::Id::new(("track-row-drag", id));
        // The open page is the list: a track on two pages starts in place.
        let scope = row_drag::scope_key(&self.view_queue_origin());
        let slots = 0..=count.saturating_sub(1);
        let mut lane = row_drag::Lane::begin(
            ui,
            lane_id,
            origin_y,
            TRACK_ROW + 4.0,
            TRACK_ROW,
            scope,
            |key| {
                let tracks = self.view_tracks();
                let row = (0..count).position(|row| {
                    tracks
                        .get(source(row))
                        .is_some_and(|track| row_drag::track_key(track.key()) == key)
                })?;
                Some((row, slots.clone()))
            },
        );
        let lifted = lane.dragging() || lane.suppressing();
        let mut action = None;
        // One extra row at each edge covers rows sliding into view.
        for row in range.start.saturating_sub(1)..(range.end + 1).min(count) {
            let index = source(row);
            let Some(track) = self.view_tracks().get(index).cloned() else {
                continue;
            };
            if range.contains(&row) {
                visit(&track);
            }
            let key = row_drag::track_key(track.key());
            if lane.hides(key) {
                continue;
            }
            let rect = lane.rect(ui.ctx(), row, key);
            self.row_drag_enabled = !lane.dragging();
            let intent = ui
                .scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .id_salt(("lane-row", track.key())),
                    |ui| self.track_row(ui, &track, index, active, show_date),
                )
                .inner;
            self.row_drag_enabled = false;
            if let Some(started) = self.row_drag_started.take() {
                lane.start(ui, row, key, started, slots.clone());
            }
            if !lifted && !lane.dragging() && intent.is_some() {
                action = intent;
            }
        }
        if let Some(moved) = lane.moved {
            action = Some(TrackAction::Reorder(moved));
        }
        // The queue took the dragged row over: this list lets go of it.
        if crate::ui::track_drag::handed_over(ui.ctx()) {
            lane.cancel();
        }
        let dragged = lane
            .dragged()
            .and_then(|row| self.view_tracks().get(source(row)).cloned());
        let list = lane.clip();
        let ghost = lane.finish(ui);
        if let Some((from, rect)) = ghost
            && let Some(track) = self.view_tracks().get(source(from)).cloned()
        {
            self.row_drag_lane = true;
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(rect).id_salt("lane-ghost"),
                |ui| {
                    self.track_row(ui, &track, source(from), active, show_date);
                },
            );
            self.row_drag_lane = false;
        }
        // The dragged row can also be carried away to a playlist or the
        // queue; away from the list it shrinks from where it was last drawn.
        let ctx = ui.ctx().clone();
        let carried = crate::ui::track_drag::carried(&ctx);
        match dragged {
            Some(track) => {
                let row = ghost
                    .map(|(_, rect)| rect)
                    .or_else(|| {
                        carried
                            .filter(|carried| carried.reorder)
                            .map(|carried| carried.row)
                    })
                    .unwrap_or(list);
                crate::ui::track_drag::carry(
                    &ctx,
                    crate::ui::track_drag::Carried {
                        track,
                        list,
                        row,
                        reorder: true,
                    },
                );
            }
            None if carried.is_some_and(|carried| carried.reorder) => {
                crate::ui::track_drag::clear(&ctx);
            }
            None => {}
        }
        action
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn clipped_track_rows(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        columns: usize,
        active: bool,
        id: &'static str,
        show_date: track_sort::Extra,
        reorder: bool,
    ) -> Option<TrackAction> {
        self.ordered_track_rows(ui, tracks, None, columns, active, id, show_date, reorder)
    }

    /// The same rows in a sorted page's `order` (display row to index in
    /// `tracks`), so only the rows on screen touch their tracks. The number
    /// and the widget IDs of a row come from its display row either way.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ordered_track_rows(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        order: Option<&[usize]>,
        columns: usize,
        active: bool,
        id: &'static str,
        show_date: track_sort::Extra,
        reorder: bool,
    ) -> Option<TrackAction> {
        let count = order.map_or(tracks.len(), <[usize]>::len);
        if count == 0 {
            return None;
        }
        let track_at = |row: usize| match order {
            Some(order) => tracks.get(*order.get(row)?),
            None => tracks.get(row),
        };
        let stride = TRACK_ROW + 4.0;
        let rows = count.div_ceil(columns);
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), rows as f32 * stride - 4.0),
            Sense::hover(),
        );
        let first = ((ui.clip_rect().top() - rect.top()) / stride)
            .floor()
            .max(0.0) as usize;
        let last = (((ui.clip_rect().bottom() - rect.top()) / stride)
            .ceil()
            .max(0.0) as usize
            + 1)
        .min(rows);
        if first >= last {
            return None;
        }
        let mut action = None;
        if reorder && columns == 1 {
            // Rows of the open list itself, so drags find them again.
            ui.scope_builder(
                egui::UiBuilder::new()
                    .id_salt(id)
                    .max_rect(rect)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    action = self.lane_track_rows(
                        ui,
                        id,
                        rect.top(),
                        first..last,
                        rows,
                        &|row| row,
                        active,
                        show_date,
                        &mut |_| {},
                    );
                },
            );
            ui.advance_cursor_after_rect(rect);
            return action;
        }
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(id)
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(rect.left(), rect.top() + first as f32 * stride),
                    rect.max,
                ))
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for row in first..last {
                    let row_id = ui.make_persistent_id(("clipped-track-row", row));
                    ui.scope_builder(egui::UiBuilder::new().id(row_id), |ui| {
                        if columns == 1 {
                            if let Some(track) = track_at(row)
                                && let Some(intent) =
                                    self.track_row(ui, track, row, active, show_date)
                            {
                                action = Some(intent);
                            }
                        } else {
                            ui.columns(columns, |uis| {
                                for (column, column_ui) in uis.iter_mut().enumerate() {
                                    let index = row * columns + column;
                                    if let Some(track) = track_at(index)
                                        && let Some(intent) = self.track_row(
                                            column_ui,
                                            track,
                                            index,
                                            active,
                                            track_sort::Extra::default(),
                                        )
                                    {
                                        action = Some(intent);
                                    }
                                }
                            });
                        }
                    });
                }
            },
        );
        ui.advance_cursor_after_rect(rect);
        action
    }

    /// iOS: whether the top of a track list page scrolls away with the
    /// tracks: a plain list of them is shown, with no error or empty note
    /// between the top and the rows.
    fn collapsing_header(&mut self, is_library: bool) -> bool {
        let errors = self.home_error.is_some()
            || self.artist_popular_error.is_some()
            || (is_library && self.audio_error.is_some());
        !errors
            && !self.view_tracks().is_empty()
            && !self
                .track_view_cache
                .visible(self.view_tracks(), &self.filter)
                .is_empty()
    }

    /// Draws the collapsing top (title, Playlists tile, filter, column
    /// header) over the list's empty lead, moved up by this frame's scroll
    /// and cut off where the list starts; drawn after the rows, so its
    /// buttons are above them, while a swipe over it still scrolls the list.
    /// Keeps its height for the lead. `false` when the page changed.
    fn collapsed_header(
        &mut self,
        ui: &mut egui::Ui,
        place: CollapsedHeader,
        rendered_page: &MusicPage,
    ) -> bool {
        let x = ui.max_rect().x_range();
        let top = place.top - place.offset;
        let mut header = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_x_y_ranges(x, top..=top + 100_000.0))
                .layout(Layout::top_down(Align::Min)),
        );
        header.set_clip_rect(
            ui.clip_rect()
                .intersect(egui::Rect::from_x_y_ranges(x, place.top..=place.bottom)),
        );
        if !self.content_header(&mut header, place.pagination_id, rendered_page) {
            return false;
        }
        self.columns_header(&mut header, place.show_date, place.index_width);
        let height = header.min_rect().height() + header.spacing().item_spacing.y;
        let known = ui.ctx().data(|data| data.get_temp::<f32>(place.height_id));
        if known.is_none_or(|known| (known - height).abs() > 0.5) {
            ui.ctx()
                .data_mut(|data| data.insert_temp(place.height_id, height));
            ui.ctx().request_repaint();
        }
        true
    }

    /// The names of the list's columns, which sort it.
    fn columns_header(
        &mut self,
        ui: &mut egui::Ui,
        show_date: track_sort::Extra,
        index_width: f32,
    ) {
        let sort = self.current_sort();
        let width = ui.available_width() - ui.spacing().scroll.allocated_width();
        if let Some(column) = track_sort::header(
            ui,
            self.language,
            sort,
            show_date,
            index_width,
            true,
            download_app::controls_width(self.list_buttons(width)),
        ) {
            self.set_sort(column);
            ui.ctx().request_repaint();
        }
    }

    /// The top of a track list page: its title and buttons, My music's
    /// Playlists tile (iOS), sign-in and demo notes and the track filter.
    /// `false` when the page changed meanwhile.
    fn content_header(
        &mut self,
        ui: &mut egui::Ui,
        pagination_id: egui::Id,
        rendered_page: &MusicPage,
    ) -> bool {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        let is_library = self.page == MusicPage::Library;
        let heading = match &self.page {
            MusicPage::Recent => t("Недавнее", "Recent").to_owned(),
            MusicPage::ArtistLibrary(artist) => {
                format!("{} · {}", t("Вам понравилось", "You liked"), artist.name)
            }
            MusicPage::ArtistPopular(artist) => {
                format!("{} · {}", t("Популярное", "Popular"), artist.name)
            }
            MusicPage::Collection(id) => self
                .home_collections
                .iter()
                .find(|collection| &collection.id == id)
                .map_or_else(
                    || t("Подборка", "Playlist").to_owned(),
                    |collection| collection.title.clone(),
                ),
            _ => t("Моя музыка", "My music").to_owned(),
        };
        ui.horizontal(|ui| {
            if matches!(
                self.page,
                MusicPage::Recent
                    | MusicPage::Collection(_)
                    | MusicPage::ArtistLibrary(_)
                    | MusicPage::ArtistPopular(_)
            ) && !self.back_history.is_empty()
                && icons::compact_button(ui, Icon::ArrowLeft, t("Назад", "Back"), true, false)
                    .clicked()
            {
                self.go_back(&ctx);
            }
            let title_width =
                (ui.available_width() - if is_library { 92.0 } else { 44.0 }).max(80.0);
            ui.allocate_ui_with_layout(
                egui::vec2(title_width, 36.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    theme::inset_heading(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let count = is_library
                            .then_some(self.library.total)
                            .flatten()
                            .map(|total| total + self.local_liked_shown());
                        let number = count.map(|total| {
                            ui.fonts_mut(|fonts| {
                                fonts.layout_no_wrap(
                                    total.to_string(),
                                    egui::FontId::proportional(16.0),
                                    theme::muted(),
                                )
                            })
                        });
                        let count_width =
                            number.as_ref().map_or(0.0, |galley| galley.size().x + 8.0);
                        let heading_width = (ui.available_width() - count_width).max(0.0);
                        let heading_galley = ui.fonts_mut(|fonts| {
                            fonts.layout_no_wrap(
                                heading.clone(),
                                egui::FontId::new(26.0, theme::semibold()),
                                ui.visuals().text_color(),
                            )
                        });
                        let response = ui.add_sized(
                            egui::vec2(heading_galley.size().x.min(heading_width), 36.0),
                            egui::Label::new(
                                RichText::new(&heading).size(26.0).family(theme::semibold()),
                            )
                            .truncate()
                            .selectable(false),
                        );
                        if let Some(number) = number {
                            let center_y = response.rect.center().y
                                + heading_galley.mesh_bounds.center().y
                                - heading_galley.size().y * 0.5;
                            let (rect, label) = ui.allocate_exact_size(
                                egui::vec2(number.size().x, 36.0),
                                Sense::hover(),
                            );
                            label.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Label,
                                    ui.is_enabled(),
                                    number.text(),
                                )
                            });
                            let pos =
                                egui::pos2(rect.left(), center_y - number.mesh_bounds.center().y);
                            ui.painter().galley(pos, number, theme::muted());
                        }
                        response
                    })
                    .on_hover_text(&heading);
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::compact_button(
                    ui,
                    Icon::Refresh,
                    t("Обновить", "Refresh"),
                    self.session.is_some()
                        && self.pending.is_none()
                        && self.home_request.is_none()
                        && self.artist_popular_request.is_none()
                        && self.page != MusicPage::Recent,
                    false,
                )
                .clicked()
                {
                    ctx.data_mut(|data| data.remove::<(i64, usize, usize)>(pagination_id));
                    if let MusicPage::Collection(id) = self.page.clone() {
                        self.open_collection(&ctx, id, true);
                    } else if matches!(self.page, MusicPage::ArtistPopular(_)) {
                        self.ensure_artist_popular(&ctx, true);
                    } else {
                        self.load_page(&ctx, true);
                    }
                }
                if is_library
                    && icons::compact_button(
                        ui,
                        Icon::Plus,
                        t("Загрузить свой трек", "Upload your track"),
                        self.session
                            .as_ref()
                            .is_some_and(|session| session.music.is_some())
                            && !self.demo,
                        false,
                    )
                    .clicked()
                {
                    self.open_audio_upload();
                }
            });
        });
        if self.page != *rendered_page || self.settings_open {
            return false;
        }
        #[cfg(target_os = "ios")]
        if is_library {
            self.playlists_tile(ui);
        }
        if self.demo {
            ui.label(
                RichText::new(t(
                    "Демо · вымышленные треки, без подключения к VK",
                    "Demo · sample tracks, no VK connection",
                ))
                .color(theme::muted()),
            );
        } else if self.session.is_none() {
            if let Some(error) = self.auth_error.as_ref() {
                let heading = if matches!(
                    error,
                    UiError::Music(ApiError::Expired | ApiError::WrongAccount)
                ) {
                    t("Сессия VK завершена", "Signed out of VK")
                } else {
                    t("Вход не выполнен", "Not signed in")
                };
                let message = error.message(language);
                Frame::new()
                    .fill(Color32::from_rgb(58, 40, 41))
                    .inner_margin(egui::Margin::same(12))
                    .corner_radius(8)
                    .show(ui, |ui| {
                        ui.label(RichText::new(heading).family(theme::semibold()));
                        ui.label(message);
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(theme::on_primary_text(t(
                                        "Войти",
                                        "Sign in",
                                    )))
                                    .fill(theme::primary()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.open_password_login();
                            }
                            if ui
                                .button(t("Войти по QR-коду", "Sign in with QR code"))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.connect_qr(&ctx);
                            }
                        });
                    });
            } else {
                theme::inset_heading(ui, |ui| {
                    ui.label(
                        RichText::new(t(
                            "Ваша библиотека начнётся с подключения аккаунта",
                            "Connect your account to see your library",
                        ))
                        .color(theme::muted()),
                    )
                });
            }
        }
        ui.add_space(8.0);
        if self.session.is_some() || !self.view_tracks().is_empty() {
            Frame::new()
                .fill(theme::surface())
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 22.0;
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.horizontal(|ui| {
                        icons::show(ui, Icon::Search, theme::muted(), 16.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.filter)
                                // One id wherever the page's top is drawn
                                // (the collapsing top on iOS), so typing
                                // keeps the focus and the keyboard.
                                .id(egui::Id::new("track-list-filter"))
                                .frame(Frame::NONE)
                                .desired_width(ui.available_width())
                                .hint_text(t("Поиск по трекам", "Search tracks")),
                        );
                    });
                });
            ui.add_space(8.0);
        }
        true
    }

    pub(super) fn content(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let ctx = ui.ctx().clone();
        let pagination_id = ui.make_persistent_id("track-autopage");
        let is_library = self.page == MusicPage::Library;
        let rendered_page = self.page.clone();
        self.refresh_library_view();
        if let MusicPage::ArtistLibrary(artist) = &rendered_page {
            self.library_tracks_by(artist);
        }
        // iOS: the top of the page scrolls away with the tracks; it is drawn
        // after the list, where this frame's scroll puts it.
        let collapse = cfg!(target_os = "ios") && self.collapsing_header(is_library);
        let header_top = ui.cursor().min.y;
        if !collapse && !self.content_header(ui, pagination_id, &rendered_page) {
            return;
        }
        let library_error = self
            .audio_error
            .as_ref()
            .filter(|_| is_library)
            .map(|error| {
                let limited = matches!(error, UiError::Music(ApiError::Temporary))
                    .then(|| {
                        crate::vk::api::vk_hold_left()
                            .or(self.vk_hold_seen.then_some(Duration::ZERO))
                    })
                    .flatten();
                (error.message(language), limited)
            });
        if let Some((message, limited)) = library_error {
            Frame::new()
                .fill(Color32::from_rgb(58, 40, 41))
                .inner_margin(egui::Margin {
                    left: 8,
                    right: 12,
                    top: 12,
                    bottom: 12,
                })
                .corner_radius(8)
                .show(ui, |ui| {
                    if let Some(left) = limited {
                        ui.label(
                            RichText::new(t(
                                "VK временно ограничил запросы",
                                "VK is limiting requests for now",
                            ))
                            .family(theme::semibold()),
                        );
                        ui.label(t(
                            "Так VK отвечает на слишком частые запросы с вашей сети. Приложение пока не обращается к VK, а потом попробует снова само — музыка загрузится без перезапуска.",
                            "VK does this when your network sends it too many requests. The app is leaving VK alone for now and will try again by itself: music will load without a restart.",
                        ));
                        let seconds = left.as_secs_f32().ceil() as u64;
                        let next = if seconds == 0 {
                            t("Пробуем снова…", "Trying again…").to_owned()
                        } else {
                            format!(
                                "{} {}:{:02}",
                                t("Следующая попытка через", "Next try in"),
                                seconds / 60,
                                seconds % 60
                            )
                        };
                        ui.label(RichText::new(next).small().color(theme::muted()));
                        // The countdown moves once a second.
                        if seconds > 0 {
                            let into = left.as_secs_f32().fract();
                            ui.ctx().request_repaint_after(Duration::from_secs_f32(
                                if into > 0.0 { into } else { 1.0 },
                            ));
                        }
                        return;
                    }
                    ui.label(
                        RichText::new(t("Не удалось загрузить музыку", "Could not load music"))
                            .family(theme::semibold()),
                    );
                    ui.label(message);
                    ui.label(
                        RichText::new(t(
                            "Профиль подключён, но VK не дал доступ к музыке.",
                            "Your profile is connected, but VK did not grant music access.",
                        ))
                        .small()
                        .color(theme::muted()),
                    );
                });
            ui.add_space(6.0);
        }
        let artist_library = matches!(self.page, MusicPage::ArtistLibrary(_));
        let artist_popular = matches!(self.page, MusicPage::ArtistPopular(_));
        if artist_popular && let Some(error) = &self.artist_popular_error {
            theme::inset_heading(ui, |ui| {
                ui.colored_label(theme::error(), error.localized(language))
            });
        } else if !is_library
            && !artist_library
            && !artist_popular
            && let Some(error) = &self.home_error
        {
            theme::inset_heading(ui, |ui| {
                ui.colored_label(theme::error(), error.localized(language))
            });
        }
        if self.view_tracks().is_empty() && !is_library {
            ui.add_space(28.0);
            if (artist_popular && self.artist_popular_request.is_some())
                || (!artist_popular && !artist_library && self.home_request.is_some())
            {
                theme::inset_heading(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(t("Загружаем треки…", "Loading tracks…"));
                        ui.spinner();
                    })
                });
            } else if (artist_popular && self.artist_popular_error.is_none())
                || (!artist_popular && (self.home_error.is_none() || artist_library))
            {
                theme::inset_heading(ui, |ui| {
                    ui.label(if self.page == MusicPage::Recent {
                        t(
                            "Здесь появятся треки, которые вы слушаете в VK Fast.",
                            "Tracks you listen to in VK Fast will appear here.",
                        )
                    } else if matches!(self.page, MusicPage::ArtistLibrary(_)) {
                        t(
                            "В вашей музыке больше нет треков этого исполнителя.",
                            "My music has no more tracks by this artist.",
                        )
                    } else if artist_popular {
                        t(
                            "VK не вернул популярные треки.",
                            "VK did not return popular tracks.",
                        )
                    } else {
                        t(
                            "VK не вернул треки подборки.",
                            "VK did not return the collection tracks.",
                        )
                    })
                });
            }
            return;
        }
        // The reversed library starts from VK's end, and again after a refresh.
        if self.library_tail_mode()
            && self.library_tail_start.is_none()
            && self.audio_error.is_none()
        {
            self.load_library_tail(&ctx);
        }
        if self.view_tracks().is_empty() {
            ctx.data_mut(|data| data.remove::<(i64, usize, usize)>(pagination_id));
            if (self.pending.is_some() || self.library_tail_request.is_some())
                && self.session.is_some()
            {
                theme::inset_heading(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(t("Загружаем аудиозаписи…", "Loading tracks…"));
                        ui.spinner();
                    })
                });
            } else if self.audio_error.is_none() && self.session.is_some() {
                theme::inset_heading(ui, |ui| {
                    ui.label(if self.library.total == Some(0) {
                        t(
                            "В вашей музыке пока нет треков.",
                            "Your music library is empty.",
                        )
                    } else {
                        t(
                            "VK не вернул треки библиотеки.",
                            "VK did not return the library tracks.",
                        )
                    })
                });
            } else if self.audio_error.is_none() {
                let hero_height = 180.0;
                let top_gap = ((ui.available_height() - hero_height) * 0.25).clamp(0.0, 60.0);
                ui.add_space(top_gap);
                ui.vertical_centered(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(t("Музыка рядом", "Your music, closer")).size(24.0),
                        )
                        .selectable(false),
                    );
                    ui.label(t(
                        "Войдите в VK, чтобы слушать свою музыку.",
                        "Sign in with VK to listen to your music.",
                    ));
                    ui.add_space(18.0);
                    let width = ui.available_width().min(300.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 0.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.push_id("empty-library-login", |ui| self.login_controls(ui));
                        },
                    );
                });
            }
            return;
        }
        let filtering = !self.filter.trim().is_empty();
        let visible = self
            .track_view_cache
            .visible(self.view_tracks(), &self.filter);
        let show_date = track_sort::Extra {
            album: true,
            date: self.show_date_column(),
        };
        let mut shuffle = false;
        let index_width = track_index_width(ui, self.view_tracks().len());
        if !visible.is_empty() && !collapse {
            self.columns_header(ui, show_date, index_width);
        }
        // "Shuffle" scrolls with the tracks as the list's first line, with
        // room above it for its highlight. A filtered list would still
        // shuffle all of it: no line then.
        let lead = if filtering || visible.is_empty() {
            0.0
        } else {
            track_sort::SHUFFLE_HOVER_REACH
                + track_sort::SHUFFLE_ROW_HEIGHT
                + track_sort::SHUFFLE_GAP_BELOW
        };
        // The collapsing top's room, as tall as it was last drawn.
        let header_height_id = pagination_id.with("collapsing-header");
        let lead = lead
            + if collapse {
                ctx.data(|data| data.get_temp::<f32>(header_height_id))
                    .unwrap_or(0.0)
            } else {
                0.0
            };
        let language = self.language;
        let visible = self.sorted_rows(visible);
        let tail_mode = self.library_tail_mode();
        self.row_number_offset = if tail_mode {
            self.library_tail_start.unwrap_or(0)
        } else {
            0
        };
        if visible.is_empty() {
            let more_to_load = filtering
                && is_library
                && self.audio_error.is_none()
                && if tail_mode {
                    self.library_tail_start != Some(0)
                } else {
                    !self.library.exhausted
                };
            theme::inset_heading(ui, |ui| {
                if more_to_load {
                    ui.horizontal(|ui| {
                        ui.label(t(
                            "Ищем среди остальных треков…",
                            "Searching the rest of your tracks…",
                        ));
                        ui.spinner();
                    })
                    .response
                } else {
                    ui.label(t("Ничего не найдено.", "No matching tracks."))
                }
            });
        }
        let row_height = TRACK_ROW;
        let active = self.shows_pause();
        let mut track_action = None;
        let mut metadata_keys = Vec::new();
        let reorder = is_library && self.library_reorderable();
        let scroll = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.style_mut().interaction.selectable_labels = false;
                theme::fade_next_scroll_bar();
                theme::scroll_rows_led(
                    ui,
                    egui::ScrollArea::vertical()
                        .id_salt((
                            "track-list",
                            match &self.page {
                                MusicPage::Recent => "recent",
                                MusicPage::Collection(id) => id,
                                MusicPage::ArtistLibrary(artist)
                                | MusicPage::ArtistPopular(artist) => artist.id.as_str(),
                                _ => "library",
                            },
                            match &self.page {
                                MusicPage::ArtistLibrary(_) => 1u8,
                                MusicPage::ArtistPopular(_) => 2u8,
                                _ => 0u8,
                            },
                        ))
                        .max_height(ui.available_height().max(row_height))
                        .auto_shrink([false, false]),
                    lead,
                    row_height,
                    visible.len(),
                    |ui, range, lead_rect| {
                        if let Some(place) = lead_rect
                            && !filtering
                        {
                            let bottom = place.bottom() - track_sort::SHUFFLE_GAP_BELOW;
                            let row = egui::Rect::from_x_y_ranges(
                                place.x_range(),
                                bottom - track_sort::SHUFFLE_ROW_HEIGHT..=bottom,
                            );
                            shuffle = track_sort::shuffle_row_at(ui, row, language, index_width);
                        }
                        let mut visit = |track: &Track| {
                            if track.artists.is_empty()
                                || track.subtitle.is_none()
                                || track.library_liked.is_none()
                            {
                                metadata_keys.push(track.key());
                            }
                        };
                        if reorder {
                            let stride = row_height + ui.spacing().item_spacing.y;
                            let origin_y = ui.max_rect().top() - range.start as f32 * stride;
                            track_action = self.lane_track_rows(
                                ui,
                                "library",
                                origin_y,
                                range,
                                visible.len(),
                                &|row| visible.source_index(row),
                                active,
                                show_date,
                                &mut visit,
                            );
                            return;
                        }
                        for row in range {
                            let i = visible.source_index(row);
                            let Some(track) = self.view_tracks().get(i).cloned() else {
                                continue;
                            };
                            visit(&track);
                            if let Some(action) = self.track_row(ui, &track, i, active, show_date) {
                                track_action = Some(action);
                            }
                        }
                    },
                )
            })
            .inner;
        if collapse
            && !self.collapsed_header(
                ui,
                CollapsedHeader {
                    top: header_top,
                    offset: scroll.state.offset.y,
                    bottom: scroll.inner_rect.bottom(),
                    height_id: header_height_id,
                    pagination_id,
                    show_date,
                    index_width,
                },
                &rendered_page,
            )
        {
            self.row_number_offset = 0;
            return;
        }
        self.hydrate_metadata(&ctx, metadata_keys, true);
        if shuffle {
            track_action = Some(TrackAction::Shuffle);
        }
        if let Some(action) = track_action {
            self.handle_track_action(&ctx, action);
            if self.page != rendered_page {
                return;
            }
        }
        let near_bottom = scroll.state.offset.y + scroll.inner_rect.height() + row_height * 2.0
            >= scroll.content_size.y;
        // A search in My music looks through all of it: the rest loads page
        // after page while it is typed, as scrolling to the end would.
        let wants_more = near_bottom || (filtering && is_library);
        if !wants_more {
            ctx.data_mut(|data| data.remove::<(i64, usize, usize)>(pagination_id));
        }
        self.row_number_offset = 0;
        if tail_mode {
            // Reversed: scrolling down reads further back from VK's end.
            if wants_more && self.audio_error.is_none() {
                self.load_library_tail(&ctx);
            }
        } else if is_library
            && wants_more
            && self.pending.is_none()
            && self.audio_error.is_none()
            && !self.library.exhausted
            && let Some(session) = &self.session
        {
            let current = (
                session.profile.id,
                self.library.offset,
                self.library.tracks.len(),
            );
            let previous = ctx.data(|data| data.get_temp::<(i64, usize, usize)>(pagination_id));
            // Cached rows can repeat in a fresh pagination sequence. Continue
            // while its logical offset advances; empty/repeated pages stop.
            let progressed =
                previous.is_none_or(|previous| previous.0 != current.0 || previous.1 != current.1);
            if progressed {
                ctx.data_mut(|data| data.insert_temp(pagination_id, current));
                self.load_page(&ctx, false);
            }
        }
        if self.pending.is_some() || (artist_popular && self.artist_popular_request.is_some()) {
            ui.put(
                egui::Rect::from_center_size(
                    scroll.inner_rect.right_bottom() - egui::vec2(14.0, 14.0),
                    egui::vec2(16.0, 16.0),
                ),
                egui::Spinner::new().size(16.0),
            );
        }
    }

    pub(super) fn track_popup(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
        track: &Track,
        target: Option<track_menu::Target>,
    ) -> Option<TrackAction> {
        self.track_popup_in(ui, response, &[rect], track, target)
    }

    /// The row's menu. `target` is what this frame's right click hit when it
    /// was an artist or album link: that menu opens instead of the track's
    /// and stays until the next right click.
    pub(super) fn track_popup_in(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        areas: &[egui::Rect],
        track: &Track,
        target: Option<track_menu::Target>,
    ) -> Option<TrackAction> {
        // Child artist/heart controls own their primary clicks. A secondary
        // click anywhere in the visible track region opens the same menu.
        let requested = ui
            .input(|input| {
                input
                    .pointer
                    .button_clicked(egui::PointerButton::Secondary)
                    .then(|| input.pointer.interact_pos())
                    .flatten()
            })
            .is_some_and(|point| {
                ui.is_enabled()
                    && areas
                        .iter()
                        .any(|rect| rect.intersect(ui.clip_rect()).contains(point))
                    && ui.ctx().layer_id_at(point) == Some(ui.layer_id())
            });
        let id = response.id.with(("track-context-menu", track.key()));
        let target_id = id.with("target");
        if requested || response.secondary_clicked() {
            let target = target.unwrap_or_default();
            ui.ctx()
                .data_mut(|data| data.insert_temp(target_id, target));
        }
        let popup = egui::Popup::context_menu(response).id(id);
        let popup = if requested {
            popup.open_memory(egui::SetOpenCommand::Bool(true))
        } else {
            popup
        };
        let language = self.language;
        let connected = !self.demo && self.search_ready();
        popup
            .show(|menu| {
                let target = menu
                    .ctx()
                    .data(|data| data.get_temp::<track_menu::Target>(target_id))
                    .unwrap_or_default();
                let action = match &target {
                    track_menu::Target::Track => return self.track_context_menu(menu, track),
                    track_menu::Target::Artist(artist) => {
                        let follow = self.artist_follow_view(artist);
                        track_menu::show_artist(
                            menu,
                            track_menu::ArtistView {
                                language,
                                artist,
                                connected,
                                followed: follow.as_ref().map(|follow| follow.saved),
                                follow_busy: follow.is_some_and(|follow| follow.busy),
                                blocked: self.blocked_artists.contains(artist),
                            },
                        )
                    }
                    track_menu::Target::Album(album) => {
                        track_menu::show_album(menu, language, album, connected)
                    }
                };
                action.map(|action| TrackAction::Menu(track.clone(), action))
            })
            .and_then(|inner| inner.inner)
    }

    fn track_context_menu(&mut self, ui: &mut egui::Ui, track: &Track) -> Option<TrackAction> {
        let connected = !self.demo && self.search_ready();
        let removable = self.removable_playlist(track);
        let action = track_menu::show(
            ui,
            track_menu::View {
                language: self.language,
                track,
                liked: self.track_is_liked(track),
                like_enabled: crate::audio::local_music::is_local(track)
                    || (connected
                        && self.like_request.is_none()
                        && self.playlist_add_request.is_none()),
                like_pending: self
                    .like_request
                    .as_ref()
                    .is_some_and(|request| request.source.key() == track.key()),
                playlists: &self.editable_playlists,
                playlists_loading: self.playlist_request.is_some() || !self.playlists_requested,
                playlist_busy: self.playlist_add_request.is_some() || self.like_request.is_some(),
                connected,
                disliked: self.disliked.contains(&track.key()),
                dislike_pending: self.dislike_request.is_some(),
                removable_from: removable.as_ref(),
                downloading: self.downloading(track.key()),
            },
        )?;
        Some(TrackAction::Menu(track.clone(), action))
    }

    pub(super) fn handle_track_menu_action(
        &mut self,
        ctx: &egui::Context,
        track: &Track,
        action: track_menu::Action,
    ) {
        self.track_menu_error = None;
        self.track_menu_notice = None;
        self.like_error = None;
        match action {
            track_menu::Action::AddToQueue => self.add_to_queue(ctx, track.clone(), true),
            track_menu::Action::PlayNext => self.add_to_queue(ctx, track.clone(), false),
            track_menu::Action::ShowInFolder => {
                // Opened by the system, as the logs folder is; the path
                // never reaches the log.
                if let Some(folder) = track
                    .url
                    .as_deref()
                    .and_then(crate::audio::local_music::file_of)
                    .and_then(|file| file.parent().map(std::path::Path::to_path_buf))
                {
                    crate::diagnostics::event("local music", "show in folder");
                    file_manager::in_background(move || {
                        let _ = file_manager::open(&folder);
                    });
                }
            }
            track_menu::Action::ToggleLike => self.toggle_like(ctx, track.clone()),
            track_menu::Action::ToggleDislike => self.toggle_dislike(ctx, track),
            track_menu::Action::AddToPlaylist(playlist) => {
                self.add_track_to_playlist(ctx, track.clone(), playlist)
            }
            track_menu::Action::RemoveFromPlaylist(playlist) => {
                self.remove_from_playlist(ctx, track, playlist)
            }
            track_menu::Action::TrackMix => self.play_track_mix(
                ctx,
                track
                    .release_key
                    .filter(|key| key.0 != 0 && key.1 > 0)
                    .unwrap_or(track.key()),
            ),
            track_menu::Action::Artist(artist) => {
                self.set_lyrics_fullscreen(ctx, false);
                self.navigate_music(ctx, MusicPage::Artist(artist))
            }
            track_menu::Action::Album => {
                let action = track.album.as_ref().map_or_else(
                    || TrackAction::TrackAlbum(track.key(), track.display_title().into_owned()),
                    |album| TrackAction::Album(album.clone()),
                );
                self.handle_track_action(ctx, action);
            }
            track_menu::Action::CopyLink => {
                let key = track
                    .release_key
                    .filter(|key| key.0 != 0 && key.1 > 0)
                    .unwrap_or(track.key());
                if key.0 != 0 && key.1 > 0 {
                    let access = self
                        .session
                        .as_ref()
                        .and_then(|session| session.music.as_ref())
                        .and_then(|music| music.track_access_key(key));
                    let url = match access {
                        Some(access) => format!("https://vk.ru/audio{}_{}_{access}", key.0, key.1),
                        None => format!("https://vk.ru/audio{}_{}", key.0, key.1),
                    };
                    ctx.copy_text(url);
                    self.link_copied_notice();
                }
            }
            track_menu::Action::OpenAlbum(album) => {
                self.set_lyrics_fullscreen(ctx, false);
                self.handle_track_action(ctx, TrackAction::Album(album));
            }
            track_menu::Action::CopyArtistLink(artist) => {
                if crate::model::valid_artist_id(&artist.id) {
                    ctx.copy_text(format!("https://vk.ru/artist/{}", artist.id));
                    self.link_copied_notice();
                }
            }
            track_menu::Action::CopyAlbumLink(album) => {
                if let Some(link) = playlist_actions::collection_link(&album, true) {
                    ctx.copy_text(link);
                    self.link_copied_notice();
                }
            }
            track_menu::Action::ArtistMix(artist) => {
                if crate::model::valid_artist_id(&artist.id) {
                    // VK's artist mix takes the artist's own ID as its entity.
                    self.play_catalog_mix(
                        ctx,
                        crate::vk::api::CatalogMix::Artist {
                            entity_id: artist.id,
                        },
                    );
                }
            }
            track_menu::Action::AlbumMix(album) => {
                if self.search_ready() && !self.demo && album.owner_id != 0 && album.id > 0 {
                    self.mix_request = None;
                    self.load_mix_from(
                        ctx,
                        true,
                        Some(MixSeed::Playlist((album.owner_id, album.id))),
                    );
                }
            }
            track_menu::Action::ToggleFollow(artist) => self.toggle_artist_follow(ctx, artist),
            track_menu::Action::ToggleBlock(artist) => self.toggle_artist_block(ctx, &artist),
            track_menu::Action::Download => self.download_track(ctx, track),
            track_menu::Action::RefreshPlaylists => self.load_playlists(ctx, true),
            track_menu::Action::CopyDetails(detail) => {
                let text = detail.text(track);
                if !text.is_empty() {
                    ctx.copy_text(text);
                    self.playlist_notice(self.language.text("Скопировано", "Copied"));
                }
            }
        }
    }

    pub(super) fn link_copied_notice(&mut self) {
        self.playlist_notice(self.language.text("Ссылка скопирована", "Link copied"));
    }

    pub(super) fn track_row(
        &mut self,
        ui: &mut egui::Ui,
        track: &Track,
        index: usize,
        active: bool,
        show_date: track_sort::Extra,
    ) -> Option<TrackAction> {
        let highlighted = self.selected == Some(track.key())
            || self
                .playing
                .as_ref()
                .is_some_and(|current| current.key() == track.key());
        let playing = self
            .playing
            .as_ref()
            .is_some_and(|current| current.key() == track.key());
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), TRACK_ROW), Sense::hover());
        // Every row can be carried to a playlist or the queue; rows of a
        // reorderable list also move within it.
        let id = ui.id().with(("track-row", track.key(), index));
        let sense = crate::ui::touch_drag::row_sense(ui, id, rect, true);
        let response = ui.interact(rect, id, sense);
        if response.drag_started_by(egui::PointerButton::Primary) {
            if self.row_drag_enabled {
                self.row_drag_started = Some(rect);
            } else if !self.row_drag_lane && crate::ui::track_drag::carried(ui.ctx()).is_none() {
                crate::ui::track_drag::carry(
                    ui.ctx(),
                    crate::ui::track_drag::Carried {
                        track: track.clone(),
                        list: ui.clip_rect(),
                        row: rect,
                        reorder: false,
                    },
                );
            }
        }
        let row_hovered = ui.is_enabled()
            && response.contains_pointer()
            && ui.input(|input| {
                input
                    .pointer
                    .hover_pos()
                    .is_some_and(|point| rect.contains(point))
            });
        ui.painter().rect_filled(
            rect,
            5.0,
            if row_hovered {
                theme::surface()
            } else {
                theme::background()
            },
        );
        let index_width = track_index_width(
            ui,
            self.view_tracks()
                .len()
                .max(index + 1)
                .max(self.row_number_count)
                + self.row_number_offset,
        );
        let unavailable = self.unplayable(track);
        // A local track and VK's have different buttons. The space stays
        // where both share the list, so columns line up.
        let buttons = self.list_buttons(rect.width());
        let mut action = None;
        let mut controls_contain_pointer = false;
        let mut menu_target = None;
        let mut index_contains_pointer = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(("track", track.key(), index))
                .max_rect(rect.shrink2(egui::vec2(4.0, 6.0)))
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if unavailable {
                    ui.set_opacity(ui.opacity() * 0.65);
                    ui.visuals_mut().override_text_color = Some(theme::muted());
                }
                let (index_rect, index_response) = if index_width > 0.0 {
                    ui.allocate_exact_size(egui::vec2(index_width, 40.0), Sense::click())
                } else {
                    // iOS: no numbers; the row itself plays.
                    ui.allocate_exact_size(egui::Vec2::ZERO, Sense::hover())
                };
                index_contains_pointer = index_response.contains_pointer();
                if index_response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    action = Some(TrackAction::Play(track.key()));
                }
                if index_width <= 0.0 {
                } else if playing || row_hovered {
                    icons::play_pause(
                        ui.painter(),
                        ui.id().with("row-play-pause"),
                        egui::Rect::from_center_size(index_rect.center(), egui::vec2(16.0, 16.0)),
                        playing && active,
                        if unavailable {
                            theme::muted()
                        } else if playing {
                            theme::accent()
                        } else {
                            theme::strong()
                        },
                    );
                } else {
                    ui.painter().text(
                        index_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        (index + 1 + self.row_number_offset).to_string(),
                        egui::TextStyle::Small.resolve(ui.style()),
                        if !unavailable && highlighted {
                            theme::accent()
                        } else {
                            theme::muted()
                        },
                    );
                }
                let cover_url = crate::covers::cover_lookup::cover(track);
                let cover = self.covers.show(ui, cover_url.as_deref(), TRACK_COVER);
                // "Add to queue" flies this cover to the queue button.
                crate::ui::queue_flight::note_cover(
                    ui.ctx(),
                    track.key(),
                    cover.rect,
                    cover_url.as_deref(),
                );
                let columns = if cfg!(target_os = "ios") {
                    // A title, its artists and "⋯": no album, date or time.
                    track_sort::Extra::default().fit(ui.available_width() - IOS_ROW_MORE)
                } else {
                    show_date.fit(ui.available_width() - download_app::controls_width(buttons))
                };
                let width = columns.title;
                ui.allocate_ui_with_layout(
                    egui::vec2(width, TRACK_COVER),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_min_width(width);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        // Title and artists centred on the cover, not
                        // pinned to its top.
                        let title_font = egui::FontId::new(TRACK_TITLE, theme::semibold());
                        let small = track_small(ui);
                        let (title_height, artist_height) = ui.fonts_mut(|fonts| {
                            (
                                fonts.row_height(&title_font),
                                fonts.row_height(&small).max(16.0),
                            )
                        });
                        ui.add_space(
                            ((TRACK_COVER - title_height - 3.0 - artist_height) * 0.5).max(0.0),
                        );
                        ui.add(
                            egui::Label::new(theme::track_title(
                                track,
                                if unavailable {
                                    theme::muted()
                                } else if highlighted {
                                    theme::accent()
                                } else {
                                    ui.visuals().text_color()
                                },
                                egui::FontId::new(TRACK_TITLE, theme::semibold()),
                            ))
                            .truncate()
                            .selectable(false),
                        );
                        let badge =
                            theme::explicit_badge(ui.ctx(), Some(track), track_small(ui).size);
                        let (clicked, secondary) = theme::badged_line(ui, badge, |ui| {
                            detail_ui::artist_links_clicks(
                                ui,
                                &track.artists,
                                &track.artist,
                                track_small(ui),
                            )
                        });
                        if let Some(artist) = clicked {
                            action = Some(TrackAction::Artist(artist));
                        }
                        if let Some(artist) = secondary {
                            menu_target = Some(track_menu::Target::Artist(artist));
                        }
                    },
                );
                if let Some(album_width) = columns.album {
                    ui.allocate_ui_with_layout(
                        egui::vec2(album_width, TRACK_COVER),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(album_width);
                            if let Some(label) = self.album_titles.label(track)
                                && let Some(album) = self.album_titles.named(track)
                            {
                                let link = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(label).color(theme::muted()),
                                        )
                                        .truncate()
                                        .selectable(false)
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if link.hovered() {
                                    ui.painter().hline(
                                        link.rect.x_range(),
                                        link.rect.bottom() - 1.0,
                                        egui::Stroke::new(1.0, theme::muted()),
                                    );
                                }
                                controls_contain_pointer |= link.contains_pointer();
                                if link.secondary_clicked() {
                                    menu_target = Some(track_menu::Target::Album(album.clone()));
                                }
                                if link.clicked() {
                                    action = Some(TrackAction::Album(album));
                                }
                            } else if let Some(album) = self.local_album(track) {
                                // A file's album tag: no page to open.
                                ui.add(
                                    egui::Label::new(RichText::new(album).color(theme::muted()))
                                        .truncate()
                                        .selectable(false),
                                );
                            }
                        },
                    );
                }
                if let Some(date_width) = columns.date {
                    let label = track
                        .added
                        .map(|added| track_sort::date_label(added, self.language))
                        .unwrap_or_default();
                    ui.allocate_ui_with_layout(
                        egui::vec2(date_width, TRACK_COVER),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(date_width);
                            ui.add(
                                egui::Label::new(RichText::new(label).color(theme::muted()))
                                    .truncate()
                                    .selectable(false),
                            );
                        },
                    );
                }
                #[cfg(target_os = "ios")]
                {
                    let (more, response) = ui.allocate_exact_size(
                        egui::vec2(IOS_ROW_MORE - 6.0, TRACK_COVER),
                        Sense::click(),
                    );
                    controls_contain_pointer |= response.contains_pointer();
                    let color = if response.is_pointer_button_down_on() {
                        theme::strong()
                    } else {
                        theme::muted()
                    };
                    for dx in [-5.5, 0.0, 5.5] {
                        ui.painter()
                            .circle_filled(more.center() + egui::vec2(dx, 0.0), 1.9, color);
                    }
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            true,
                            self.language.text("Ещё", "More"),
                        )
                    });
                    release_pointer_focus(&response);
                    if response.clicked() {
                        self.open_track_sheet(ui.ctx(), track);
                    }
                    return;
                }
                #[allow(unreachable_code)]
                let row_buttons = buttons.for_track(crate::audio::local_music::is_local(track));
                for button in crate::ui::track_buttons::Button::ALL.into_iter().rev() {
                    if !buttons.has(button) {
                        continue;
                    }
                    if !row_buttons.has(button) {
                        // Keep the button's slot so the heart and duration stay
                        // aligned with VK tracks in the same list.
                        ui.allocate_space(egui::vec2(22.0, 22.0));
                        continue;
                    }
                    let (response, chosen) = self.track_button(ui, track, button);
                    controls_contain_pointer |= response.contains_pointer();
                    if chosen.is_some() {
                        action = chosen;
                    }
                }
                ui.add(
                    egui::Label::new(RichText::new(track.duration_label()).color(theme::muted()))
                        .selectable(false),
                );
            },
        );
        if let Some(intent) = self.track_popup(ui, &response, rect, track, menu_target) {
            action = Some(intent);
        }
        release_pointer_focus(&response);
        ui.advance_cursor_after_rect(rect);
        let row_clicked = action.is_none()
            && !controls_contain_pointer
            && !index_contains_pointer
            && response.clicked_by(egui::PointerButton::Primary);
        let play = if self.double_click_to_play {
            track_double_click(ui, &response, row_clicked)
        } else {
            row_clicked
        };
        if play {
            action = Some(TrackAction::Play(track.key()));
        }
        action
    }

    pub(super) fn handle_track_action(&mut self, ctx: &egui::Context, action: TrackAction) {
        if self.lyrics.fullscreen
            && matches!(
                &action,
                TrackAction::Artist(_) | TrackAction::Album(_) | TrackAction::TrackAlbum(..)
            )
        {
            self.set_lyrics_fullscreen(ctx, false);
        }
        match action {
            TrackAction::Reorder(moved) => self.reorder_view(ctx, moved),
            TrackAction::Menu(track, action) => self.handle_track_menu_action(ctx, &track, action),
            TrackAction::ToggleLike(track) => self.toggle_like(ctx, track),
            TrackAction::Artist(artist) => self.navigate_music(ctx, MusicPage::Artist(artist)),
            TrackAction::Album(album) => self.navigate_music(ctx, MusicPage::Album(album)),
            TrackAction::TrackAlbum(key, title) => {
                self.navigate_music(ctx, MusicPage::TrackAlbum(key, title))
            }
            TrackAction::Shuffle => self.shuffle_view(ctx),
            TrackAction::Play(key) => {
                if self.demo {
                    self.selected = Some(key);
                } else if self
                    .playing
                    .as_ref()
                    .is_some_and(|track| track.key() == key)
                {
                    self.toggle_playback(ctx);
                } else {
                    self.play_from_view(ctx, key);
                }
            }
        }
    }
}
