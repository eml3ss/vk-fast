//! The suggestions popup under the search field at the top of the window.
//! It floats over the page without moving it: recent and popular searches
//! while the field is empty, VK's suggestions while typing and under them
//! the same search the search page makes: two tracks, two artists, two
//! albums and two playlists (each but the tracks labelled with what it
//! is), then twenty more tracks and the rest of five artists, in a list
//! that scrolls. Enter opens the search page.
//! Queries never reach logs.
use super::*;

#[cfg(test)]
mod tests;

/// Suggestions shown in the popup, which Up and Down step through.
pub(super) const HINTS: usize = 6;
/// Recent and popular searches shown while the field is empty.
const QUERIES: usize = 5;
/// The block at the top: tracks, artists, albums and playlists.
const TOP_TRACKS: usize = 2;
const TOP_ARTISTS: usize = 2;
const ALBUMS: usize = 2;
const PLAYLISTS: usize = 2;
/// Tracks after that block, and artists in all (the rest follow them).
const MORE_TRACKS: usize = 20;
const ARTISTS: usize = 5;
/// The popup scrolls past this height.
const MAX_HEIGHT: f32 = 600.0;
const ROW: f32 = 48.0;
const COVER: f32 = 40.0;
const MIN_WIDTH: f32 = 360.0;
const GAP: f32 = 6.0;
const PADDING: i8 = 8;

enum Click {
    Query(search_ui::Action),
    Play((i64, i64)),
    Artist(ArtistRef),
    Album(AlbumRef),
    Playlist(AlbumRef),
    Track(Box<TrackAction>),
}

/// What a row other than a track shows: its picture is round for an
/// artist, square for an album or playlist.
struct Entity<'a> {
    id: (&'static str, String),
    title: &'a str,
    kind: &'a str,
    image: Option<&'a str>,
    round: bool,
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
        self.search.results = Some(Arc::new(crate::vk::api::SearchResults {
            album_kinds: Default::default(),
            tracks: self
                .library
                .tracks
                .iter()
                .take(TOP_TRACKS + MORE_TRACKS)
                .cloned()
                .collect(),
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
            more: Default::default(),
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
    /// it has come (true), its tracks and artists before that (false).
    fn search_popup_results(
        &self,
        query: &str,
    ) -> Option<(Arc<crate::vk::api::SearchResults>, bool)> {
        if self.search.results_query == query
            && let Some(results) = &self.search.results
        {
            return Some((results.clone(), true));
        }
        self.search
            .preview
            .as_ref()
            .filter(|(previewed, _)| previewed == query)
            .map(|(_, results)| (results.clone(), false))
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
        // It widens with the field, which has just been clicked.
        let width = anchor.width().max(MIN_WIDTH);
        let top = anchor.bottom() + GAP;
        let max_height = (ctx.content_rect().bottom() - top - 16.0).clamp(120.0, MAX_HEIGHT);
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
                                // What is left beside the scrollbar, when it
                                // shows: the popup keeps its width.
                                ui.set_width(ui.available_width());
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
                if self.demo {
                    self.selected = Some(key);
                } else {
                    // The track plays on in the search's results, as from
                    // the search page.
                    let tracks = self
                        .search_popup_results(&query)
                        .map(|(results, _)| results.tracks.clone());
                    self.play_from_add_tracks(ctx, key, tracks, format!("search:{query}"));
                }
            }
            Click::Artist(artist) => {
                self.remember_search(&query);
                self.search.popup = false;
                self.navigate_music(ctx, MusicPage::Artist(artist));
            }
            Click::Album(album) => {
                self.remember_search(&query);
                self.search.popup = false;
                self.navigate_music(ctx, MusicPage::Album(album));
            }
            Click::Playlist(playlist) => {
                self.remember_search(&query);
                self.search.popup = false;
                self.navigate_music(ctx, MusicPage::Playlist(playlist));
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
        if let Some((results, complete)) = results {
            click = click.or(self.search_popup_results_list(ui, &results, complete));
        } else if let Some(error) = &self.search.results_error {
            muted_note(ui, &error.localized(language));
        } else {
            // Still loading: the rows' places, quiet and without motion.
            for round in [false, false, true, true, false, false, false, false] {
                placeholder(ui, round);
            }
        }
        click
    }

    /// The results in their order: two tracks, two artists, two albums and
    /// two playlists, then more tracks and the rest of the artists.
    /// Before albums and playlists come (`complete` false) their places
    /// wait still.
    fn search_popup_results_list(
        &mut self,
        ui: &mut egui::Ui,
        results: &crate::vk::api::SearchResults,
        complete: bool,
    ) -> Option<Click> {
        let language = self.language;
        let waiting = !complete && self.search.results_error.is_none();
        if complete
            && results.tracks.is_empty()
            && results.artists.is_empty()
            && results.albums.is_empty()
            && results.playlists.is_empty()
        {
            muted_note(ui, language.text("Ничего не найдено.", "No results found."));
            return None;
        }
        let mut click = None;
        let tracks = |app: &mut Self, ui: &mut egui::Ui, range: std::ops::Range<usize>| {
            let mut click = None;
            for index in range {
                let Some(track) = results.tracks.get(index) else {
                    break;
                };
                let row = ui.push_id(("search-popup-track", index), |ui| {
                    app.search_popup_track(ui, track)
                });
                click = click.or(row.inner);
            }
            click
        };
        let artist_kind = language.text("Исполнитель", "Artist");
        let artists = |app: &mut Self, ui: &mut egui::Ui, range: std::ops::Range<usize>| {
            let mut click = None;
            for artist in results.artists.get(range).unwrap_or_default() {
                let entity = Entity {
                    id: ("artist", artist.id.clone()),
                    title: &artist.name,
                    kind: artist_kind,
                    image: results.artist_images.get(&artist.id).map(String::as_str),
                    round: true,
                };
                if app.search_popup_entity(ui, entity) {
                    click = click.or(Some(Click::Artist(artist.clone())));
                }
            }
            click
        };
        let top_artists = TOP_ARTISTS.min(results.artists.len());
        click = click.or(tracks(self, ui, 0..TOP_TRACKS));
        click = click.or(artists(self, ui, 0..top_artists));
        for album in results.albums.iter().take(ALBUMS) {
            let album_kind = search_ui::album_kind_label(language, album, &results.album_kinds);
            let entity = Entity {
                id: ("album", format!("{}_{}", album.owner_id, album.id)),
                title: if album.title.is_empty() {
                    album_kind
                } else {
                    &album.title
                },
                kind: album_kind,
                image: album.cover_url.as_deref(),
                round: false,
            };
            if self.search_popup_entity(ui, entity) {
                click = click.or(Some(Click::Album(album.clone())));
            }
        }
        let playlist_kind = language.text("Плейлист", "Playlist");
        for playlist in results.playlists.iter().take(PLAYLISTS) {
            let reference = &playlist.album;
            let entity = Entity {
                id: (
                    "playlist",
                    format!("{}_{}", reference.owner_id, reference.id),
                ),
                title: if reference.title.is_empty() {
                    playlist_kind
                } else {
                    &reference.title
                },
                kind: playlist_kind,
                image: reference.cover_url.as_deref(),
                round: false,
            };
            if self.search_popup_entity(ui, entity) {
                click = click.or(Some(Click::Playlist(reference.clone())));
            }
        }
        if waiting {
            for _ in 0..ALBUMS + PLAYLISTS {
                placeholder(ui, false);
            }
        }
        let more = results.tracks.len() > TOP_TRACKS || results.artists.len() > top_artists;
        if more {
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(2.0);
        }
        click = click.or(tracks(self, ui, TOP_TRACKS..TOP_TRACKS + MORE_TRACKS));
        let all_artists = ARTISTS.min(results.artists.len());
        click.or(artists(self, ui, top_artists..all_artists))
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
        // Pause while the track is on its way too (its link being found,
        // loading), as everywhere else: no Play in between.
        let play_state = crate::ui::cover_play::PlayState::new(false, playing, self.shows_pause());
        let over = ui.rect_contains_pointer(rect);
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
                let url = crate::covers::cover_lookup::cover(track);
                let cover = self.covers.show(ui, url.as_deref(), COVER);
                crate::ui::queue_flight::note_cover(
                    ui.ctx(),
                    track.key(),
                    cover.rect,
                    url.as_deref(),
                );
                // Play or pause on the cover, as in the queue and on Home:
                // the cover dimmed under the sign while the row is hovered,
                // and always on the current track.
                crate::ui::home_ui::track_cover_state(
                    ui.painter(),
                    ui.id().with("play-pause"),
                    cover.rect,
                    play_state,
                    over,
                );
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

    /// An artist, album or playlist: its picture, the name and under it
    /// what it is; true when clicked.
    fn search_popup_entity(&mut self, ui: &mut egui::Ui, entity: Entity) -> bool {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 8.0, theme::selected());
        }
        let art = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, rect.center().y - COVER * 0.5),
            egui::vec2(COVER, COVER),
        );
        if entity.round {
            ui.painter()
                .circle_filled(art.center(), COVER * 0.5, theme::selected());
        }
        if !entity.round || entity.image.is_some() {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(art)
                    .id_salt(("search-popup-art", &entity.id)),
                |ui| {
                    if entity.round {
                        self.covers
                            .show_rounded(ui, entity.image, COVER, (COVER * 0.5) as u8);
                    } else {
                        self.covers.show(ui, entity.image, COVER);
                    }
                },
            );
        } else {
            let initials: String = entity
                .title
                .split_whitespace()
                .filter_map(|word| word.chars().next())
                .take(2)
                .flat_map(char::to_uppercase)
                .collect();
            ui.painter().text(
                art.center(),
                egui::Align2::CENTER_CENTER,
                initials,
                egui::FontId::new(15.0, theme::semibold()),
                theme::muted(),
            );
        }
        let text = egui::Rect::from_min_max(
            egui::pos2(art.right() + 10.0, rect.top()),
            egui::pos2(rect.right() - 10.0, rect.bottom()),
        );
        if text.is_positive() {
            let line = |text: &str, font: egui::FontId, color: Color32| {
                let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
                job.wrap = egui::text::TextWrapping::truncate_at_width(text_width(rect, art));
                ui.painter().layout_job(job)
            };
            let title = line(
                entity.title,
                egui::FontId::new(14.0, theme::semibold()),
                ui.visuals().text_color(),
            );
            let kind = line(
                entity.kind,
                egui::TextStyle::Small.resolve(ui.style()),
                theme::muted(),
            );
            let gap = 3.0;
            let top = rect.center().y - (title.size().y + gap + kind.size().y) * 0.5;
            let kind_top = top + title.size().y + gap;
            ui.painter()
                .galley(egui::pos2(text.left(), top), title, Color32::PLACEHOLDER);
            ui.painter().galley(
                egui::pos2(text.left(), kind_top),
                kind,
                Color32::PLACEHOLDER,
            );
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), entity.title)
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }
}

/// Room for a row's text right of its picture.
fn text_width(row: egui::Rect, art: egui::Rect) -> f32 {
    (row.right() - 10.0 - art.right() - 10.0).max(0.0)
}

fn muted_note(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).color(theme::muted()))
            .wrap()
            .selectable(false),
    );
}

/// A still row in place of a track, album or playlist (a square cover) or
/// an artist (a round photo) while the results load.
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
    let first = if round { 0.35 } else { 0.5 };
    painter.rect_filled(bar(rect.center().y - 8.0, room * first, 10.0), 5.0, fill);
    painter.rect_filled(bar(rect.center().y + 8.0, room * 0.25, 8.0), 4.0, fill);
}
