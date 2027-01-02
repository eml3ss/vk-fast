use super::*;
use crate::platform::file_manager;
use crate::ui::icons::TITLE_BUTTON;
use crate::ui::spinner::{self, Spinner};

/// Between the buttons beside the title of My music.
const TITLE_BUTTON_GAP: f32 = 4.0;

/// How many of an artist's popular tracks show before "Expand".
pub(super) const POPULAR_SHOWN: usize = 6;

/// The artists' line of a track found by its lyrics: the artists, then the
/// words it was found by. Both whole where there is room; otherwise long names
/// leave the words more than half of the line.
fn quoting_artists(
    ui: &mut egui::Ui,
    track: &Track,
    (language, quote): (Language, &str),
) -> (Option<ArtistRef>, Option<ArtistRef>) {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let muted = theme::muted();
    // Between the artists and the title: what the track was found by.
    let color = crate::ui::nav_pill::blend(muted, ui.visuals().text_color(), 0.5);
    let quote = match language {
        Language::Russian => format!("«{quote}»"),
        Language::English => format!("“{quote}”"),
    };
    let mut words = theme::dotted_line(" · ", &font, muted);
    words.append(&quote, 0.0, egui::TextFormat::simple(font.clone(), color));
    let names = if track.artists.is_empty() {
        track.artist.clone()
    } else {
        let names: Vec<_> = track.artists.iter().map(|own| own.name.as_str()).collect();
        names.join(", ")
    };
    let (names, wanted, height) = ui.fonts_mut(|fonts| {
        let names = fonts.layout_no_wrap(names, font.clone(), muted).size().x;
        let wanted = fonts.layout_job(words.clone()).size().x;
        (
            names.ceil() + 1.0,
            wanted,
            fonts.row_height(&font).max(16.0),
        )
    });
    let room = ui.available_width();
    let line = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(room, height));
    let split = line.left() + names.min((room - wanted).max(room * 0.4));
    let mut artists = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(line.with_max_x(split))
            .layout(Layout::top_down(Align::Min)),
    );
    let size = font.size;
    let clicks = detail_ui::artist_links_clicks(&mut artists, &track.artists, &track.artist, font);
    let rest = line.with_min_x(split);
    words.wrap = egui::text::TextWrapping::truncate_at_width(rest.width());
    let words = ui.painter().layout_job(words);
    let cut = words.elided;
    let at = egui::pos2(rest.left(), rest.center().y - words.size().y * 0.5);
    theme::paint_dotted(ui.painter(), at, words, size, muted);
    ui.advance_cursor_after_rect(line);
    if cut {
        ui.interact(rest, ui.id().with("quote"), Sense::hover())
            .on_hover_text(quote);
    }
    clicks
}

/// How far below the window My music is already being continued.
const AHEAD: f32 = 700.0;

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
        moves: &mut row_moves::RowMoves,
        visit: &mut dyn FnMut(&Track),
    ) -> Option<TrackAction> {
        let lane_id = egui::Id::new(("track-row-drag", id));
        // The open page is the list: a track on two pages starts in place.
        let scope = row_drag::scope_key(&self.view_queue_origin());
        let slots = 0..=count.saturating_sub(1);
        let mut lane = row_drag::Lane::begin(ui, lane_id, origin_y, 58.0, 54.0, scope, |key| {
            let tracks = self.view_tracks();
            let row = (0..count).position(|row| {
                tracks
                    .get(source(row))
                    .is_some_and(|track| row_drag::track_key(track.key()) == key)
            })?;
            Some((row, slots.clone()))
        });
        let lifted = lane.dragging() || lane.suppressing();
        let mut action = None;
        // One extra row at each edge covers rows sliding into view.
        let rows = range.start.saturating_sub(1)..(range.end + 1).min(count);
        let places = moves.places(rows.clone(), |row| {
            let track = self.view_tracks().get(source(row))?;
            Some((source(row), track.key()))
        });
        let leaving = moves.leaving(self.view_tracks());
        self.leaving_rows(ui, leaving, moves, active, show_date);
        for (row, place) in rows.zip(places) {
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
            let id = ui.make_persistent_id(("lane-row", track.key()));
            let drawn = (&track, index, index);
            let intent = self.placed_row(ui, id, rect, place, drawn, moves, active, show_date);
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

    /// The row of a track, its place in the list and its number, on its way to
    /// `stands`. The list has taken the height of all its rows already: one
    /// that is past its end for a moment does not make the page longer.
    #[allow(clippy::too_many_arguments)]
    fn placed_row(
        &mut self,
        ui: &mut egui::Ui,
        id: egui::Id,
        stands: egui::Rect,
        place: row_moves::Place,
        (track, source, number): (&Track, usize, usize),
        moves: &mut row_moves::RowMoves,
        active: bool,
        show_date: track_sort::Extra,
    ) -> Option<TrackAction> {
        if place.shown <= 0.0 {
            return None;
        }
        let rect = stands.translate(egui::vec2(0.0, place.by));
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .id(id)
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min)),
        );
        ui.multiply_opacity(place.shown);
        self.row_passing = place != row_moves::Place::STANDS;
        let action = self.track_row(&mut ui, track, number, active, show_date);
        self.row_passing = false;
        moves.drawn(row_moves::Row {
            key: track.key(),
            source,
            number,
            y: rect.top(),
            shown: place.shown,
        });
        action
    }

    /// Rows that fade out where they were. They are only seen.
    fn leaving_rows(
        &mut self,
        ui: &mut egui::Ui,
        leaving: Vec<(row_moves::Row, Track)>,
        moves: &mut row_moves::RowMoves,
        active: bool,
        show_date: track_sort::Extra,
    ) {
        if leaving.is_empty() {
            return;
        }
        let mut under = ui.new_child(egui::UiBuilder::new().id_salt("leaving-rows"));
        // They fade by themselves.
        under.visuals_mut().disabled_alpha = 1.0;
        under.disable();
        for (row, track) in leaving {
            let rect = egui::Rect::from_min_size(
                egui::pos2(under.max_rect().left(), row.y),
                egui::vec2(under.max_rect().width(), 54.0),
            );
            let id = under.make_persistent_id((row.source, row.key));
            let place = row_moves::Place {
                by: 0.0,
                shown: row.shown,
            };
            let row = (&track, row.source, row.number);
            self.placed_row(&mut under, id, rect, place, row, moves, active, show_date);
        }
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
    /// `columns` stand side by side where there is room for them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ordered_track_rows(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        order: Option<&track_sort::PageRows>,
        columns: usize,
        active: bool,
        id: &'static str,
        show_date: track_sort::Extra,
        reorder: bool,
    ) -> Option<TrackAction> {
        let count = order.map_or(tracks.len(), |order| order.indices.len());
        let source = |row: usize| order.map_or(Some(row), |order| order.indices.get(row).copied());
        let stride = row_moves::STRIDE;
        let flow = crate::ui::flow::columns(ui, id, |room| if room >= 560.0 { columns } else { 1 });
        if !flow.is_list() {
            return self.track_cells(ui, tracks, order, flow, None, active, id);
        }
        let room = ui.available_rect_before_wrap();
        let mut moves = std::mem::take(&mut self.row_moves);
        moves.begin(
            ui.ctx(),
            &format!("{id}:{}", self.view_queue_origin()),
            self.current_sort(),
            self.filter.trim(),
            order.map(|order| &order.indices),
            room.top(),
        );
        // A search that found nothing takes no room, but its rows still leave.
        let rect = if count == 0 {
            room.with_max_y(room.top())
        } else {
            let size = egui::vec2(ui.available_width(), count as f32 * stride - 4.0);
            ui.allocate_exact_size(size, Sense::hover()).0
        };
        let first = ((ui.clip_rect().top() - rect.top()) / stride)
            .floor()
            .max(0.0) as usize;
        let last = (((ui.clip_rect().bottom() - rect.top()) / stride)
            .ceil()
            .max(0.0) as usize
            + 1)
        .min(count);
        // Rows are drawn in a place of their own: those on their way past the
        // end of the list do not make the page longer.
        let mut list = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(id)
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min)),
        );
        let mut action = None;
        if reorder && first < last {
            // Rows of the open list itself, so drags find them again.
            action = self.lane_track_rows(
                &mut list,
                id,
                rect.top(),
                first..last,
                count,
                &|row| row,
                active,
                show_date,
                &mut moves,
                &mut |_| {},
            );
        } else {
            let rows = first.min(last)..last;
            let places = moves.places(rows.clone(), |row| {
                let source = source(row)?;
                Some((source, tracks.get(source)?.key()))
            });
            let leaving = moves.leaving(tracks);
            self.leaving_rows(&mut list, leaving, &mut moves, active, show_date);
            for (row, place) in rows.zip(places) {
                let Some((source, track)) =
                    source(row).and_then(|source| Some((source, tracks.get(source)?)))
                else {
                    continue;
                };
                let number = order.map_or(row, |order| order.number(row));
                let stands = egui::Rect::from_min_size(
                    egui::pos2(rect.left(), rect.top() + row as f32 * stride),
                    egui::vec2(rect.width(), 54.0),
                );
                let id = list.make_persistent_id(("clipped-track-row", row));
                let track = (track, source, number);
                if let Some(intent) = self.placed_row(
                    &mut list, id, stands, place, track, &mut moves, active, show_date,
                ) {
                    action = Some(intent);
                }
            }
        }
        self.row_moves = moves;
        action
    }

    /// Whether Escape was pressed for the open search over the tracks: a menu
    /// or a window over the page and a dragged row take it for themselves.
    fn escapes_search(&self, ui: &egui::Ui) -> bool {
        let free = !egui::Popup::is_any_open(ui.ctx())
            && self.playlist_create_form.is_none()
            && !self.playlist_controls.has_modal()
            && !self.audio_upload.has_modal()
            && crate::ui::track_drag::carried(ui.ctx()).is_none();
        free && self.list_search.is_open()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    }

    /// The search over the tracks of an open album, playlist or the local
    /// files, at the end of their `heading`.
    pub(super) fn search_in_list(&mut self, ui: &mut egui::Ui, heading: egui::Rect) {
        let escape = self.escapes_search(ui);
        let page = ui.available_rect_before_wrap();
        let place = crate::ui::search_field::Place::over_tracks(
            self.language,
            page,
            heading,
            track_sort::clock_x(page.right()),
        );
        let list = self.view_queue_origin();
        self.list_search
            .step(ui.ctx(), &list, &place, &mut self.filter, escape);
        self.list_search
            .show(ui, self.language, &place, &mut self.filter);
    }

    /// After the rows of a searched page: it stays at least as long as the
    /// window shows of it. A list cut to a few rows would otherwise pull the
    /// page, and the field being typed in, down under the pointer.
    pub(super) fn hold_searched_page(&self, ui: &mut egui::Ui, bottom: f32) {
        if self.list_search.is_open() {
            ui.expand_to_include_y(bottom);
        }
    }

    /// What stands in place of a list the search found nothing in.
    pub(super) fn nothing_found(&self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        theme::inset_heading(ui, |ui| {
            ui.label(
                self.language
                    .text("Ничего не найдено.", "No matching tracks."),
            )
        });
    }

    /// An artist's popular tracks in two columns: the first few, or all of
    /// them when `opening` is open.
    pub(super) fn popular_rows(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        opening: crate::ui::reveal::Opening,
        active: bool,
    ) -> Option<TrackAction> {
        let id = "detail-track-rows";
        let columns = crate::ui::flow::columns(ui, id, |room| if room >= 560.0 { 2 } else { 1 });
        let opening = Some((opening, POPULAR_SHOWN));
        self.track_cells(ui, tracks, None, columns, opening, active, id)
    }

    /// A block of tracks on Explore: a plain list on a page of its own, side
    /// by side among other blocks.
    pub(super) fn explore_rows(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        single: bool,
    ) -> Option<TrackAction> {
        let id = "explore-track-rows";
        let active = self.shows_pause();
        let columns = crate::ui::flow::columns(ui, id, |room| match room {
            _ if single => 1,
            1180.0.. => 3,
            620.0.. => 2,
            _ => 1,
        });
        self.track_cells(ui, tracks, None, columns, None, active, id)
    }

    /// Rows side by side in `columns`, or on their way between those and a
    /// plain list. Too narrow for Album and Date added.
    #[allow(clippy::too_many_arguments)]
    fn track_cells(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        order: Option<&track_sort::PageRows>,
        columns: crate::ui::flow::Columns,
        opening: Option<(crate::ui::reveal::Opening, usize)>,
        active: bool,
        id: &'static str,
    ) -> Option<TrackAction> {
        let mut action = None;
        let gap = egui::vec2(ui.spacing().item_spacing.x, 4.0);
        let cell = |columns: usize, room: f32| {
            let width = (room - gap.x * (columns - 1) as f32) / columns as f32;
            egui::vec2(width.max(1.0), 54.0)
        };
        let count = order.map_or(tracks.len(), |order| order.indices.len());
        // As many ids as the plain list takes: what is below keeps its own.
        ui.skip_ahead_auto_ids(1);
        ui.push_id(id, |ui| {
            crate::ui::flow::opening_grid(ui, columns, count, opening, cell, gap, |ui, row| {
                let index = order.map_or(Some(row), |order| order.indices.get(row).copied());
                if let Some(track) = index.and_then(|index| tracks.get(index))
                    && let Some(intent) =
                        self.track_row(ui, track, row, active, track_sort::Extra::default())
                {
                    action = Some(intent);
                }
            });
        });
        action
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
        let heading = match &self.page {
            MusicPage::Recent => t("Недавнее", "Recent").to_owned(),
            MusicPage::ArtistLibrary(artist) => {
                format!("{} · {}", t("Вам понравилось", "You liked"), artist.name)
            }
            MusicPage::ArtistPopular(artist) => {
                format!("{} · {}", t("Популярное", "Popular"), artist.name)
            }
            _ => t("Моя музыка", "My music").to_owned(),
        };
        // What stands here is being read, for the first time or again; the
        // pages it goes on with just appear.
        let empty = self.view_tracks().is_empty();
        let busy = match &self.page {
            MusicPage::Library | MusicPage::ArtistLibrary(_) => {
                let first = empty && self.session.is_some();
                (self.pending.is_some() && (first || !self.library_continues))
                    || (is_library && first && self.library_tail_request.is_some())
            }
            MusicPage::ArtistPopular(_) => self.artist_popular_request.is_some(),
            MusicPage::Recent => self.recents.request.is_some(),
            _ => false,
        };
        let late = spinner::late(ui, "tracks", busy);
        // My music keeps its search at the end of the title, and what else
        // can be done with the list before it.
        let searched = is_library && (self.session.is_some() || !empty);
        let count = is_library
            .then_some(self.library.total)
            .flatten()
            .map(|total| total + self.local_liked_shown());
        let header = ui.available_rect_before_wrap();
        let button = egui::Rect::from_min_size(
            egui::pos2(header.right() - TITLE_BUTTON, header.top()),
            egui::Vec2::splat(TITLE_BUTTON),
        );
        let others = if empty { 1.0 } else { 2.0 } * (TITLE_BUTTON + TITLE_BUTTON_GAP);
        let mut search = searched.then(|| {
            let wide = |ui: &egui::Ui, text: String, font: egui::FontId| {
                let color = theme::muted();
                ui.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, color).size().x)
            };
            let title = wide(
                ui,
                heading.clone(),
                egui::FontId::new(26.0, theme::semibold()),
            ) + count.map_or(0.0, |count| {
                8.0 + wide(ui, count.to_string(), egui::FontId::proportional(16.0))
            });
            let left = header.left() + 8.0 + title + 16.0 + others;
            crate::ui::search_field::Place::beside_title(ui, language, button, left)
        });
        // How much of the row the search takes now, opening over its way.
        let taken = search.as_ref().map_or(0.0, |place| {
            let escape = self.escapes_search(ui);
            let list = self.view_queue_origin();
            let covers = self
                .list_search
                .step(&ctx, &list, place, &mut self.filter, escape);
            covers.width() + TITLE_BUTTON_GAP
        });
        let mut shuffle = false;
        ui.horizontal(|ui| {
            let buttons = if is_library {
                taken + others + 8.0
            } else {
                0.0
            };
            let title_width = (ui.available_width() - buttons).max(80.0);
            ui.allocate_ui_with_layout(
                egui::vec2(title_width, 36.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    theme::inset_heading(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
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
                        let center_y = response.rect.center().y
                            + heading_galley.mesh_bounds.center().y
                            - heading_galley.size().y * 0.5;
                        let mut after = response.rect.right_center() + egui::vec2(8.0, 0.0);
                        if let Some(number) = number {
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
                            // Its new value is on the way: the spinner takes
                            // its place until then.
                            let color = theme::muted().gamma_multiply(1.0 - late);
                            ui.painter()
                                .galley_with_override_text_color(pos, number, color);
                            after.x = rect.left();
                        }
                        let font = egui::FontId::new(26.0, theme::semibold());
                        spinner::beside_title(ui, after, font, late);
                        response
                    })
                    .on_hover_text(&heading);
                },
            );
            if !is_library {
                return;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = TITLE_BUTTON_GAP;
                ui.add_space(taken);
                let uploads = self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.music.is_some())
                    && !self.demo;
                let label = t("Загрузить свой трек", "Upload your track");
                let plus = icons::title_button(ui, label, uploads, |painter, _, place, color| {
                    icons::paint(painter, place, Icon::Plus, color);
                });
                if plus.clicked() {
                    self.open_audio_upload();
                }
                shuffle = !empty && track_sort::shuffle_button(ui, language);
                // Level with the others.
                if let Some(place) = &mut search {
                    let down = egui::vec2(0.0, plus.rect.center().y - place.button.center().y);
                    place.button = place.button.translate(down);
                    place.field = place.field.translate(down);
                }
            });
        });
        if let Some(place) = &search {
            self.list_search.show(ui, language, place, &mut self.filter);
        }
        if self.page != rendered_page || self.settings_open {
            return;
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
        if is_library {
            self.library_tiles(ui);
            if self.page != rendered_page {
                return;
            }
        }
        ui.add_space(8.0);
        if !is_library && (self.session.is_some() || !self.view_tracks().is_empty()) {
            crate::ui::field_plate::show(ui, theme::surface(), |ui, plate| {
                ui.spacing_mut().interact_size.y = 22.0;
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.horizontal(|ui| {
                    icons::show(ui, Icon::Search, theme::muted(), 16.0);
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .frame(Frame::NONE)
                            .desired_width(ui.available_width())
                            .hint_text(t("Поиск по трекам", "Search tracks")),
                    );
                    plate.hand_over(&input, &self.filter);
                    if self.list_search.take_asked(&ctx) {
                        input.request_focus();
                    }
                });
            });
            ui.add_space(8.0);
        }
        let library_error = self
            .audio_error
            .as_ref()
            .filter(|_| is_library)
            .map(|error| {
                let limited = matches!(error, UiError::Music(error) if error.passes())
                    .then(|| {
                        crate::vk::api::vk_hold_left()
                            .or(self.vk_hold_seen.then_some(Duration::ZERO))
                    })
                    .flatten();
                (error.message(language), limited)
            });
        if let Some((message, limited)) = library_error {
            // Read again, the list goes on from any place.
            ctx.data_mut(|data| data.remove::<(i64, usize, usize)>(pagination_id));
            let mut retry = false;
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
                    ui.add_space(6.0);
                    retry = ui
                        .button(t("Повторить", "Retry"))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked();
                });
            if retry {
                self.reload_page(&ctx);
            }
            ui.add_space(6.0);
        }
        let artist_library = matches!(self.page, MusicPage::ArtistLibrary(_));
        let artist_popular = matches!(self.page, MusicPage::ArtistPopular(_));
        if artist_popular && let Some(error) = &self.artist_popular_error {
            let text = error.localized(language);
            self.page_error(ui, text);
        }
        let recent = self.page == MusicPage::Recent;
        if recent && let Some(error) = &self.recents.error {
            let text = error.localized(language);
            self.page_error(ui, text);
        }
        let ready = !self.view_tracks().is_empty();
        let shown = crate::ui::appear::share(ui, ("tracks", self.view_queue_origin()), ready);
        if !ready && !is_library {
            if artist_popular && self.artist_popular_request.is_some()
                || recent && (self.recents.request.is_some() || self.recents.error.is_some())
            {
                // Told after the title, or above.
            } else if !artist_popular || self.artist_popular_error.is_none() {
                theme::inset_heading(ui, |ui| {
                    ui.label(if recent && !self.share_listening {
                        t(
                            "Историю хранит VK. Чтобы в неё попадали треки из VK Fast, включите в настройках «Учитывать прослушивания в рекомендациях VK».",
                            "VK keeps this history. For tracks played in VK Fast to get there, turn on \"Use my listening for VK recommendations\" in the settings.",
                        )
                    } else if recent {
                        t(
                            "Здесь появятся треки, которые вы слушаете в VK.",
                            "Tracks you listen to in VK will appear here.",
                        )
                    } else if artist_library {
                        t(
                            "В вашей музыке больше нет треков этого исполнителя.",
                            "My music has no more tracks by this artist.",
                        )
                    } else {
                        t(
                            "VK не вернул популярные треки.",
                            "VK did not return popular tracks.",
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
        ui.multiply_opacity(shown);
        if self.view_tracks().is_empty() {
            ctx.data_mut(|data| data.remove::<(i64, usize, usize)>(pagination_id));
            if (self.pending.is_some() || self.library_tail_request.is_some())
                && self.session.is_some()
            {
                // Told after the title.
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
        if is_library {
            self.drive_library_search(&ctx);
        }
        let by_vk = is_library && self.vk_searches_library();
        let visible = self.track_view_cache.visible_found(
            self.view_tracks(),
            &self.filter,
            self.library_matches_from(),
        );
        let show_date = track_sort::Extra {
            album: true,
            date: self.show_date_column(),
            header: true,
        };
        let index_width = track_index_width(ui, self.view_tracks().len());
        if !visible.is_empty() {
            let sort = self.current_sort();
            let width = ui.available_width();
            if let Some(column) = track_sort::header(
                ui,
                self.language,
                sort,
                show_date,
                index_width,
                self.list_buttons(width),
            ) {
                self.set_sort(column);
                ui.ctx().request_repaint();
            }
        }
        // "Shuffle" scrolls with the tracks as the list's first line, with
        // room above it for its highlight. A filtered list would still
        // shuffle all of it: no line then. My music has a button for it above.
        let lead = if is_library || filtering || visible.is_empty() {
            0.0
        } else {
            track_sort::SHUFFLE_HOVER_REACH
                + track_sort::SHUFFLE_ROW_HEIGHT
                + track_sort::SHUFFLE_GAP_BELOW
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
                && if by_vk {
                    self.library_search_busy()
                } else if tail_mode {
                    self.library_tail_start != Some(0)
                } else {
                    !self.library.exhausted
                };
            theme::inset_heading(ui, |ui| {
                if more_to_load {
                    ui.horizontal(|ui| {
                        ui.add(Spinner::new());
                        ui.label(t(
                            "Ищем среди остальных треков…",
                            "Searching the rest of your tracks…",
                        ));
                    })
                    .response
                } else {
                    ui.label(t("Ничего не найдено.", "No matching tracks."))
                }
            });
        }
        let row_height = 54.0;
        let active = self.shows_pause();
        let mut track_action = None;
        let mut metadata_keys = Vec::new();
        let reorder = is_library && self.library_reorderable();
        let mut moves = std::mem::take(&mut self.row_moves);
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
                        let stride = row_height + ui.spacing().item_spacing.y;
                        let origin_y = ui.max_rect().top() - range.start as f32 * stride;
                        moves.begin(
                            ui.ctx(),
                            &format!("tracks:{}", self.view_queue_origin()),
                            self.current_sort(),
                            self.filter.trim(),
                            visible.order(),
                            origin_y,
                        );
                        if let Some((row, shown)) = moves.leaving_line() {
                            // A search takes the line away: the rows go over it.
                            let mut line = ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt("leaving-shuffle")
                                    .max_rect(row),
                            );
                            line.visuals_mut().disabled_alpha = shown;
                            line.disable();
                            track_sort::shuffle_row_at(&mut line, row, language, index_width);
                        }
                        if let Some(place) = lead_rect {
                            let bottom = place.bottom() - track_sort::SHUFFLE_GAP_BELOW;
                            let row = egui::Rect::from_x_y_ranges(
                                place.x_range(),
                                bottom - track_sort::SHUFFLE_ROW_HEIGHT..=bottom,
                            );
                            shuffle = track_sort::shuffle_row_at(ui, row, language, index_width);
                            moves.line_drawn(row);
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
                            track_action = self.lane_track_rows(
                                ui,
                                "library",
                                origin_y,
                                range,
                                visible.len(),
                                &|row| visible.source_index(row),
                                active,
                                show_date,
                                &mut moves,
                                &mut visit,
                            );
                            return;
                        }
                        let places = moves.places(range.clone(), |row| {
                            let i = visible.source_index(row);
                            Some((i, self.view_tracks().get(i)?.key()))
                        });
                        let leaving = moves.leaving(self.view_tracks());
                        self.leaving_rows(ui, leaving, &mut moves, active, show_date);
                        for (row, place) in range.zip(places) {
                            let i = visible.source_index(row);
                            let Some(track) = self.view_tracks().get(i).cloned() else {
                                continue;
                            };
                            visit(&track);
                            let stands = egui::Rect::from_min_size(
                                egui::pos2(ui.max_rect().left(), origin_y + row as f32 * stride),
                                egui::vec2(ui.max_rect().width(), row_height),
                            );
                            let id = ui.make_persistent_id(("listed-track-row", track.key(), i));
                            if let Some(action) = self.placed_row(
                                ui,
                                id,
                                stands,
                                place,
                                (&track, i, i),
                                &mut moves,
                                active,
                                show_date,
                            ) {
                                track_action = Some(action);
                            }
                        }
                    },
                )
            })
            .inner;
        self.row_moves = moves;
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
        // Early enough for the end not to be seen before its next rows come.
        let near_bottom =
            scroll.state.offset.y + scroll.inner_rect.height() + AHEAD >= scroll.content_size.y;
        // VK looks through all of My music itself. Where it does not, the rest
        // loads page after page during a search, as scrolling to the end would.
        if filtering && by_vk && near_bottom {
            self.continue_library_search(&ctx);
        }
        let wants_more = match filtering && is_library {
            true => !by_vk,
            false => near_bottom,
        };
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
                liked: self
                    .like_request
                    .as_ref()
                    .filter(|request| request.source.key() == track.key())
                    .map_or_else(|| self.track_is_liked(track), |request| request.adding),
                like_enabled: crate::audio::local_music::is_local(track)
                    || (connected
                        && self.like_request.is_none()
                        && self.playlist_add_request.is_none()),
                playlists: &self.editable_playlists,
                playlists_loading: self.playlist_request.is_some() || !self.playlists_requested,
                playlist_busy: self.playlist_add_request.is_some() || self.like_request.is_some(),
                connected,
                disliked: self.track_is_disliked(track),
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
            track_menu::Action::TrackMix => {
                let key = track
                    .release_key
                    .filter(|key| key.0 != 0 && key.1 > 0)
                    .unwrap_or(track.key());
                self.name_track_mix(key, track);
                self.play_track_mix(ctx, key);
            }
            track_menu::Action::Artist(artist) => {
                self.set_lyrics_fullscreen(ctx, false);
                self.navigate_music(ctx, MusicPage::Artist(artist))
            }
            track_menu::Action::Album => {
                let action = track.album.as_ref().map_or_else(
                    || TrackAction::FindTitle(track.display_title().into_owned()),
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
            track_menu::Action::ArtistMix(artist) => self.play_artist_mix(ctx, artist),
            track_menu::Action::AlbumMix(album) => {
                if self.search_ready() && !self.demo && album.owner_id != 0 && album.id > 0 {
                    self.mix_request = None;
                    let seed = MixSeed::Playlist((album.owner_id, album.id));
                    self.name_mix(seed, &MusicPage::Album(album));
                    self.load_mix_from(ctx, true, Some(seed));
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

    /// An artist's name or a title, from the menu of their header.
    pub(super) fn copy_name(&mut self, ctx: &egui::Context, name: String) {
        ctx.copy_text(name);
        self.playlist_notice(self.language.text("Скопировано", "Copied"));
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
        self.quoting_row(ui, track, index, active, show_date, None)
    }

    /// The same row, with words from the track's lyrics after its artists.
    pub(super) fn quoting_row(
        &mut self,
        ui: &mut egui::Ui,
        track: &Track,
        index: usize,
        active: bool,
        show_date: track_sort::Extra,
        quote: Option<&str>,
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
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 54.0), Sense::hover());
        // Every row can be carried to a playlist or the queue; rows of a
        // reorderable list also move within it.
        let response = ui.interact(
            rect,
            ui.id().with(("track-row", track.key(), index)),
            Sense::click_and_drag(),
        );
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
            && !self.row_passing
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
        // Home has no one list: a row of it counts its own tracks.
        let length = match self.page {
            MusicPage::Home => 0,
            _ => self.view_length(),
        };
        let index_width = track_index_width(
            ui,
            length.max(index + 1).max(self.row_number_count) + self.row_number_offset,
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
                let (index_rect, index_response) =
                    ui.allocate_exact_size(egui::vec2(index_width, 40.0), Sense::click());
                index_contains_pointer = index_response.contains_pointer();
                if index_response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    action = Some(TrackAction::Play(track.key()));
                }
                if playing || row_hovered {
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
                } else if self.library_found_from().is_none_or(|from| index < from) {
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
                let cover = self.covers.show(ui, cover_url.as_deref(), 40.0);
                // "Add to queue" flies this cover to the queue button.
                crate::ui::queue_flight::note_cover(
                    ui.ctx(),
                    track.key(),
                    cover.rect,
                    cover_url.as_deref(),
                );
                let columns = show_date.flow(
                    ui.ctx(),
                    ui.available_width() - show_date.controls_width(ui.ctx(), buttons),
                );
                let width = columns.title;
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 40.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_min_width(width);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        // Title and artists centred on the 40 px cover, not
                        // pinned to its top.
                        let title_font = egui::FontId::new(14.0, theme::semibold());
                        let small = egui::TextStyle::Small.resolve(ui.style());
                        let (title_height, artist_height) = ui.fonts_mut(|fonts| {
                            (
                                fonts.row_height(&title_font),
                                fonts.row_height(&small).max(16.0),
                            )
                        });
                        ui.add_space(((40.0 - title_height - 3.0 - artist_height) * 0.5).max(0.0));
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
                                egui::FontId::new(14.0, theme::semibold()),
                            ))
                            .truncate()
                            .selectable(false),
                        );
                        let badge = theme::explicit_badge(
                            ui.ctx(),
                            Some(track),
                            egui::TextStyle::Small.resolve(ui.style()).size,
                        );
                        let (clicked, secondary) = theme::badged_line(ui, badge, |ui| {
                            if let Some(quote) = quote {
                                return quoting_artists(ui, track, (self.language, quote));
                            }
                            detail_ui::artist_links_clicks(
                                ui,
                                &track.artists,
                                &track.artist,
                                egui::TextStyle::Small.resolve(ui.style()),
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
                        egui::vec2(album_width, 40.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(album_width);
                            track_sort::fade_column(ui, columns.album_shown);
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
                        egui::vec2(date_width, 40.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_width(date_width);
                            track_sort::fade_column(ui, columns.date_shown);
                            ui.add(
                                egui::Label::new(RichText::new(label).color(theme::muted()))
                                    .truncate()
                                    .selectable(false),
                            );
                        },
                    );
                }
                let row_buttons = buttons.for_track(crate::audio::local_music::is_local(track));
                for button in self.track_button_order.into_iter().rev() {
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
                let shown = show_date.duration_shown(ui.ctx());
                let label = track.duration_label();
                if shown >= 1.0 {
                    let label = RichText::new(label).color(theme::muted());
                    ui.add(egui::Label::new(label).selectable(false));
                } else if shown > 0.0 {
                    // On its way past the row's edge: it takes no room.
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let at = egui::pos2(ui.cursor().left(), rect.center().y);
                    let color = theme::muted().gamma_multiply(shown);
                    ui.painter()
                        .with_clip_rect(ui.clip_rect().intersect(rect))
                        .text(at, egui::Align2::LEFT_CENTER, label, font, color);
                }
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
                TrackAction::Artist(_) | TrackAction::Album(_) | TrackAction::FindTitle(_)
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
            TrackAction::FindTitle(title) => self.show_search(ctx, &title, false),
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
