//! The suggestions popup under the search field at the top of the window.
//! It floats over the page without moving it: recent and popular searches
//! while the field is empty, VK's suggestions while typing and under them
//! the first two tracks and the first artist of the same search the search
//! page makes. Enter opens the search page.
//! Queries never reach logs.
use super::*;

#[cfg(test)]
#[path = "search_popup_app_tests.rs"]
mod tests;

/// Suggestions shown in the popup, which Up and Down step through.
pub(super) const HINTS: usize = 6;
/// Recent and popular searches shown while the field is empty.
const QUERIES: usize = 5;
/// Tracks and artists from the search results.
const TRACKS: usize = 2;
const ARTISTS: usize = 1;
const ROW: f32 = 48.0;
const COVER: f32 = 40.0;
const MIN_WIDTH: f32 = 360.0;
const GAP: f32 = 6.0;
const PADDING: i8 = 8;

enum Click {
    Query(search_ui::Action),
    Play((i64, i64)),
    Artist(ArtistRef),
    Track(Box<TrackAction>),
}

impl MusicApp {
    /// Screenshot builds only: the popup open over the page with typed
    /// text, suggestions and the first results.
    #[cfg(feature = "screenshot")]
    pub(super) fn search_popup_demo(&mut self) {
        let query = "night";
        self.search.input = query.into();
        self.search.popup = true;
        self.search.hints = ["night drive", "night city", "nightcall", "night sky"]
            .map(String::from)
            .to_vec();
        self.search.hints_for = query.into();
        self.search.results = Some(Arc::new(crate::web_audio::SearchResults {
            tracks: self.library.tracks.iter().take(TRACKS).cloned().collect(),
            artists: self
                .library
                .tracks
                .iter()
                .map(|track| ArtistRef {
                    id: "1".into(),
                    name: track.artist.clone(),
                })
                .take(ARTISTS)
                .collect(),
            artist_images: HashMap::new(),
            albums: Vec::new(),
            playlists: Vec::new(),
            has_more: false,
            next_offset: 0,
        }));
        self.search.results_query = query.into();
    }

    /// Open, and the page under it is one it belongs over.
    pub(super) fn search_popup_shown(&self) -> bool {
        self.search.popup
            && !self.settings_open
            && !self.lyrics.fullscreen
            && !matches!(self.page, MusicPage::Search(_))
    }

    pub(super) fn pointer_over_search_popup(&self, ctx: &egui::Context) -> bool {
        ctx.pointer_latest_pos().is_some_and(|point| {
            self.search
                .popup_rect
                .is_some_and(|rect| rect.contains(point))
        })
    }

    /// The results the popup shows for `query`: the whole first page once
    /// it has come, its tracks and artists before that.
    fn search_popup_results(&self, query: &str) -> Option<Arc<crate::web_audio::SearchResults>> {
        if self.search.results_query == query
            && let Some(results) = &self.search.results
        {
            return Some(results.clone());
        }
        self.search
            .preview
            .as_ref()
            .filter(|(previewed, _)| previewed == query)
            .map(|(_, results)| results.clone())
    }

    pub(super) fn search_popup(&mut self, ctx: &egui::Context) {
        let anchor = self.search.popup_anchor.filter(|rect| rect.is_positive());
        let Some(anchor) = anchor.filter(|_| self.search_popup_shown()) else {
            self.search.popup_rect = None;
            return;
        };
        // A press anywhere but the field, the popup or a menu opened from
        // it closes the popup.
        let pressed = ctx.input(|input| {
            input
                .pointer
                .any_pressed()
                .then(|| input.pointer.interact_pos())
                .flatten()
        });
        if let Some(point) = pressed
            && !anchor.contains(point)
            && !self
                .search
                .popup_rect
                .is_some_and(|rect| rect.contains(point))
            && !egui::Popup::is_any_open(ctx)
        {
            self.search.popup = false;
            self.search.popup_rect = None;
            return;
        }
        let width = anchor.width().max(MIN_WIDTH);
        let top = anchor.bottom() + GAP;
        let max_height = (ctx.content_rect().bottom() - top - 16.0).max(120.0);
        let inner_width = width - 2.0 * f32::from(PADDING);
        let area = egui::Area::new(egui::Id::new("global-search-popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(anchor.left(), top))
            .constrain(true)
            .show(ctx, |ui| {
                // An area offers last frame's size: room to grow is set here.
                ui.set_max_size(egui::vec2(width, max_height));
                // The theme's popup shadow falls to the lower right; this
                // one spreads evenly on every side.
                let shadow = egui::Shadow {
                    offset: [0, 0],
                    blur: 16,
                    spread: 0,
                    color: ui.visuals().popup_shadow.color,
                };
                let frame = Frame::popup(ui.style())
                    .fill(theme::surface())
                    .shadow(shadow)
                    .corner_radius(12)
                    .inner_margin(PADDING)
                    .show(ui, |ui| {
                        ui.set_width(inner_width);
                        theme::scroll_area(
                            ui,
                            egui::ScrollArea::vertical()
                                .id_salt("global-search-popup-scroll")
                                .max_height(max_height - 2.0 * f32::from(PADDING))
                                .auto_shrink([false, true]),
                            |ui| {
                                ui.set_width(inner_width);
                                self.search_popup_contents(ui)
                            },
                        )
                        .inner
                    });
                // The frame's own rect: the area's is last frame's size.
                (frame.inner, frame.response.rect)
            });
        let (click, rect) = area.inner;
        self.search.popup_rect = Some(rect);
        let Some(click) = click else {
            return;
        };
        let query = self.search.input.trim().to_owned();
        match click {
            Click::Query(search_ui::Action::Search(chosen)) => {
                self.search.popup = false;
                self.navigate_music(ctx, MusicPage::Search(String::new()));
                self.submit_search(ctx, chosen);
            }
            Click::Query(search_ui::Action::Forget(forgotten)) => {
                self.forget_search(Some(&forgotten))
            }
            Click::Query(search_ui::Action::ClearHistory) => self.forget_search(None),
            Click::Query(_) => {}
            Click::Play(key) => {
                self.remember_search(&query);
                self.search.popup = false;
                if self.demo {
                    self.selected = Some(key);
                } else {
                    // The track plays on in the search's results, as from
                    // the search page.
                    let tracks = self
                        .search_popup_results(&query)
                        .map(|results| results.tracks.clone());
                    self.play_from_add_tracks(ctx, key, tracks, format!("search:{query}"));
                }
            }
            Click::Artist(artist) => {
                self.remember_search(&query);
                self.search.popup = false;
                self.navigate_music(ctx, MusicPage::Artist(artist));
            }
            Click::Track(action) => {
                let action = *action;
                if matches!(
                    action,
                    TrackAction::Artist(_) | TrackAction::Album(_) | TrackAction::TrackAlbum(..)
                ) || matches!(
                    &action,
                    TrackAction::Menu(
                        _,
                        track_menu::Action::Artist(_)
                            | track_menu::Action::Album
                            | track_menu::Action::OpenAlbum(_)
                    )
                ) {
                    self.remember_search(&query);
                    self.search.popup = false;
                }
                self.handle_track_action(ctx, action);
            }
        }
        ctx.request_repaint();
    }

    fn search_popup_contents(&mut self, ui: &mut egui::Ui) -> Option<Click> {
        let language = self.language;
        let query = self.search.input.trim().to_owned();
        ui.spacing_mut().item_spacing.y = 4.0;
        if self.session.is_none() {
            muted_note(
                ui,
                language.text(
                    "Войдите в VK для поиска музыки.",
                    "Sign in with VK to search music.",
                ),
            );
            return None;
        }
        if query.is_empty() {
            let mut click = None;
            let history = self.search_history && !self.search.history.is_empty();
            if history {
                let count = self.search.history.len().min(QUERIES);
                click = search_ui::history(ui, language, &self.search.history[..count])
                    .map(Click::Query);
            }
            if self.popular_searches {
                if history {
                    ui.add_space(10.0);
                }
                let count = self.search.popular.len().min(QUERIES);
                let error = self
                    .search
                    .popular_error
                    .as_ref()
                    .map(|error| error.localized(language));
                let popular = search_ui::queries(
                    ui,
                    language,
                    search_ui::QueryKind::Popular,
                    &self.search.popular[..count],
                    self.search.popular_request.is_some() || !self.search.popular_requested,
                    error.as_deref(),
                    None,
                );
                click = click.or(popular.map(Click::Query));
            } else if !history {
                muted_note(
                    ui,
                    language.text(
                        "Введите запрос, чтобы найти музыку.",
                        "Type a search to find music.",
                    ),
                );
            }
            return click;
        }
        let fresh = self.search.hints_for == query
            && self.search.hints_request.is_none()
            && self.search.hints_due.is_none();
        let hints = if fresh {
            &self.search.hints
        } else {
            &self.search.stale_hints
        };
        let mut click = None;
        let shown_hints = !hints.is_empty();
        if shown_hints {
            let count = hints.len().min(HINTS);
            click = search_ui::queries(
                ui,
                language,
                search_ui::QueryKind::Suggestions,
                &hints[..count],
                false,
                None,
                self.search.selected_hint.filter(|_| fresh),
            )
            .map(Click::Query);
        }
        if shown_hints {
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(2.0);
        }
        let results = self.search_popup_results(&query);
        if let Some(results) = results {
            if results.tracks.is_empty() && results.artists.is_empty() {
                muted_note(ui, language.text("Ничего не найдено.", "No results found."));
            }
            for (index, track) in results.tracks.iter().take(TRACKS).enumerate() {
                let row = ui.push_id(("search-popup-track", index), |ui| {
                    self.search_popup_track(ui, track)
                });
                click = click.or(row.inner);
            }
            for artist in results.artists.iter().take(ARTISTS) {
                let image = results.artist_images.get(&artist.id).map(String::as_str);
                if self.search_popup_artist(ui, artist, image) {
                    click = click.or(Some(Click::Artist(artist.clone())));
                }
            }
        } else if let Some(error) = &self.search.results_error {
            muted_note(ui, &error.localized(language));
        } else {
            // Still loading: the rows' places, quiet and without motion.
            for _ in 0..TRACKS {
                placeholder(ui, false);
            }
            for _ in 0..ARTISTS {
                placeholder(ui, true);
            }
        }
        click
    }

    /// A track with its cover, title, artists and duration: a click plays
    /// it, a right click opens the track's menu.
    fn search_popup_track(&mut self, ui: &mut egui::Ui, track: &Track) -> Option<Click> {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::click());
        let playing = self
            .playing
            .as_ref()
            .is_some_and(|current| current.key() == track.key());
        let unavailable = self.unplayable(track);
        if response.hovered() {
            ui.painter().rect_filled(rect, 8.0, theme::selected());
        }
        let cover = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, rect.center().y - COVER * 0.5),
            egui::vec2(COVER, COVER),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(cover)
                .id_salt(("search-popup-cover", track.key())),
            |ui| {
                self.covers
                    .show(ui, crate::cover_lookup::cover(track).as_deref(), COVER);
            },
        );
        let duration = ui.painter().layout_no_wrap(
            track.duration_label(),
            egui::TextStyle::Small.resolve(ui.style()),
            theme::muted(),
        );
        let duration_pos = rect.right_center() - egui::vec2(10.0, 0.0);
        let duration_width = duration.size().x;
        ui.painter().galley(
            duration_pos - egui::vec2(duration_width, duration.size().y * 0.5),
            duration,
            theme::muted(),
        );
        let text = egui::Rect::from_min_max(
            egui::pos2(cover.right() + 10.0, rect.top()),
            egui::pos2(duration_pos.x - duration_width - 10.0, rect.bottom()),
        );
        if text.is_positive() {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(text)
                    .id_salt(("search-popup-text", track.key()))
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    let title_font = egui::FontId::new(14.0, theme::semibold());
                    let small = egui::TextStyle::Small.resolve(ui.style());
                    let (title_height, artist_height) = ui.fonts_mut(|fonts| {
                        (fonts.row_height(&title_font), fonts.row_height(&small))
                    });
                    ui.add_space(((ROW - title_height - 3.0 - artist_height) * 0.5).max(0.0));
                    let color = if unavailable {
                        theme::muted()
                    } else if playing {
                        theme::accent()
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.add(
                        egui::Label::new(theme::track_title(track, color, title_font))
                            .truncate()
                            .selectable(false),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&track.artist)
                                .font(small)
                                .color(theme::muted()),
                        )
                        .truncate()
                        .selectable(false),
                    );
                },
            );
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &track.title)
        });
        let menu = self.track_popup(ui, &response, rect, track, None);
        release_pointer_focus(&response);
        if let Some(action) = menu {
            return Some(Click::Track(Box::new(action)));
        }
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            .then(|| Click::Play(track.key()))
    }

    /// An artist with a round photo and the name; true when clicked.
    fn search_popup_artist(
        &mut self,
        ui: &mut egui::Ui,
        artist: &ArtistRef,
        image: Option<&str>,
    ) -> bool {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 8.0, theme::selected());
        }
        let photo = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, rect.center().y - COVER * 0.5),
            egui::vec2(COVER, COVER),
        );
        ui.painter()
            .circle_filled(photo.center(), COVER * 0.5, theme::selected());
        if let Some(url) = image {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(photo)
                    .id_salt(("search-popup-artist", &artist.id)),
                |ui| {
                    self.covers
                        .show_rounded(ui, Some(url), COVER, (COVER * 0.5) as u8);
                },
            );
        } else {
            let initials: String = artist
                .name
                .split_whitespace()
                .filter_map(|word| word.chars().next())
                .take(2)
                .flat_map(char::to_uppercase)
                .collect();
            ui.painter().text(
                photo.center(),
                egui::Align2::CENTER_CENTER,
                initials,
                egui::FontId::new(15.0, theme::semibold()),
                theme::muted(),
            );
        }
        let name = egui::Rect::from_min_max(
            egui::pos2(photo.right() + 10.0, rect.top()),
            egui::pos2(rect.right() - 10.0, rect.bottom()),
        );
        if name.is_positive() {
            let mut job = egui::text::LayoutJob::simple_singleline(
                artist.name.clone(),
                egui::FontId::new(14.0, theme::semibold()),
                ui.visuals().text_color(),
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(name.width());
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(
                egui::pos2(name.left(), name.center().y - galley.size().y * 0.5),
                galley,
                ui.visuals().text_color(),
            );
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &artist.name)
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }
}

fn muted_note(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).color(theme::muted()))
            .wrap()
            .selectable(false),
    );
}

/// A still row in place of a track (a square cover) or an artist (a round
/// photo) while the results load.
fn placeholder(ui: &mut egui::Ui, round: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
    let fill = theme::selected();
    let art = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 4.0, rect.center().y - COVER * 0.5),
        egui::vec2(COVER, COVER),
    );
    let painter = ui.painter();
    if round {
        painter.circle_filled(art.center(), COVER * 0.5, fill);
    } else {
        painter.rect_filled(art, 4.0, fill);
    }
    let left = art.right() + 10.0;
    let room = (rect.right() - left - 10.0).max(0.0);
    let bar = |y: f32, width: f32, height: f32| {
        egui::Rect::from_min_size(
            egui::pos2(left, y - height * 0.5),
            egui::vec2(width, height),
        )
    };
    if round {
        painter.rect_filled(bar(rect.center().y, room * 0.35, 10.0), 5.0, fill);
    } else {
        painter.rect_filled(bar(rect.center().y - 8.0, room * 0.5, 10.0), 5.0, fill);
        painter.rect_filled(bar(rect.center().y + 8.0, room * 0.3, 8.0), 4.0, fill);
    }
}
