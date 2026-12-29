//! The mini player: a small window in place of the main one. The cover is
//! all of it, with the controls on its blurred lower part; lyrics or the
//! queue open below it.
use super::*;
use crate::platform::window_shell::MiniWindow;
use crate::ui::track_buttons::Button as TrackButton;

#[cfg(test)]
mod tests;

/// The cover's side, and the window's without lyrics or the queue.
const SIDE: f32 = 300.0;
/// The room lyrics or the queue add below the cover.
const PANEL_HEIGHT: f32 = 180.0;
/// Over an open panel, how high up the cover's lower edge blurs, and how far
/// down its colours go on before the panel's own show.
const COVER_EDGE: f32 = 100.0;
const PANEL_EDGE: f32 = 100.0;
/// The controls' height, and where the blur under them starts above them
/// and is full below their top: it grows over a long way, with no edge.
const CONTROLS_HEIGHT: f32 = 134.0;
const BLUR_ABOVE: f32 = 84.0;
const BLUR_BELOW: f32 = 26.0;
const MARGIN: f32 = 14.0;
/// The side of the buttons beside previous, play and next.
const TOGGLE: f32 = 34.0;
/// The space above and below lyrics and the queue.
const PANEL_MARGIN_Y: f32 = 10.0;
/// How much the blurred part is darkened under the text, out of 255.
const DIMMING: f32 = 120.0;
const FADE_SECONDS: f32 = 0.18;
/// How far the volume slider slides out below its button.
const VOLUME_LENGTH: f32 = 100.0;
/// The longest a new cover waits for its blurred copy, to change with it.
const COVER_WAIT: f64 = 0.6;

/// What the window shows below the cover.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Panel {
    Lyrics,
    Queue,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    panel: Option<Panel>,
    /// The size the window was last given, and the interface scale then.
    sized: Option<(egui::Vec2, f32)>,
    /// The cover last drawn: it stays until the next track's has loaded.
    cover: Option<String>,
    /// The next cover, loaded and waiting for its blurred copy, and since
    /// when.
    waiting: Option<(String, f64)>,
    /// The controls stay over the cover without the pointer, as chosen with
    /// the eye.
    controls_stay: bool,
    /// The window stays above the others, as chosen with the pin.
    on_top: bool,
}

impl State {
    pub(super) fn new(controls_stay: bool, on_top: bool) -> Self {
        Self {
            controls_stay,
            on_top,
            ..Self::default()
        }
    }

    pub(super) fn shows_lyrics(&self) -> bool {
        self.panel == Some(Panel::Lyrics)
    }

    fn size(&self) -> egui::Vec2 {
        let panel = if self.panel.is_some() {
            PANEL_HEIGHT
        } else {
            0.0
        };
        egui::vec2(SIDE, SIDE + panel)
    }

    /// A new window has just been made, at the size it was asked for.
    pub(super) fn window_made(&mut self, ctx: &egui::Context) {
        self.sized = self.open.then(|| (self.size(), ctx.zoom_factor()));
    }
}

/// Where everything stands in a window of any size: a compositor may not
/// give the one asked for.
struct Places {
    cover: egui::Rect,
    controls: egui::Rect,
    panel: egui::Rect,
}

fn places(window: egui::Rect, panel: bool) -> Places {
    // Until the window has grown for the panel, the cover stays as it is.
    let end = if panel {
        (window.bottom() - PANEL_HEIGHT).max(window.bottom().min(window.top() + SIDE))
    } else {
        window.bottom()
    };
    let cover = window.with_max_y(end);
    Places {
        cover,
        controls: cover
            .shrink2(egui::vec2(MARGIN, 0.0))
            .with_min_y(cover.bottom() - CONTROLS_HEIGHT),
        panel: window.with_min_y(end),
    }
}

fn volume_id() -> egui::Id {
    egui::Id::new("mini-player-volume")
}

/// The middle of a corner button, counted from the right.
fn corner(cover: egui::Rect, index: u8) -> egui::Pos2 {
    cover.right_top() + egui::vec2(-22.0 - 34.0 * f32::from(index), 22.0)
}

/// From 0 at `from` to 1 at `to`, without a visible start or end.
fn ease(from: f32, to: f32, y: f32) -> f32 {
    let t = egui::remap_clamp(y, from..=to, 0.0..=1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Darkens `span` of the window by `level` of `DIMMING` for each height.
fn shade(ui: &egui::Ui, rect: egui::Rect, span: egui::Rangef, level: impl Fn(f32) -> f32) {
    let mesh = crate::covers::glass::mesh(
        egui::TextureId::default(),
        rect,
        // The white corner of egui's own texture: a plain colour.
        egui::Rect::from_min_max(egui::epaint::WHITE_UV, egui::epaint::WHITE_UV),
        span,
        |y| Color32::from_black_alpha((DIMMING * level(y)).round() as u8),
    );
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// One line of text from the left edge of `rect`, cut where it ends.
pub(super) fn text_line(ui: &mut egui::Ui, rect: egui::Rect, job: egui::text::LayoutJob) {
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| ui.add(egui::Label::new(job).truncate().selectable(false)),
    );
}

impl MusicApp {
    /// Replaces the main window with the mini player's, or back. The app and
    /// its playback go on; only the native window is made anew.
    pub(super) fn set_mini_player(&mut self, ctx: &egui::Context, open: bool) {
        if self.mini.open == open {
            return;
        }
        self.mini.open = open;
        self.seek_position = None;
        if open && self.mini.panel == Some(Panel::Queue) {
            self.synchronize_order();
        }
        self.follow_mini_lyrics(ctx);
        crate::diagnostics::event(
            "window",
            if open {
                "mini_player: open"
            } else {
                "mini_player: close"
            },
        );
        self.window_reopen = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
    }

    /// The mini player's window, while it is on.
    pub(crate) fn mini_window(&self) -> Option<MiniWindow> {
        self.mini.open.then(|| MiniWindow {
            size: self.mini.size() * self.ui_context.zoom_factor(),
            on_top: self.mini.on_top,
        })
    }

    fn toggle_mini_panel(&mut self, ctx: &egui::Context, panel: Panel) {
        self.mini.panel = (self.mini.panel != Some(panel)).then_some(panel);
        if self.mini.panel == Some(Panel::Queue) {
            self.synchronize_order();
        }
        self.follow_mini_lyrics(ctx);
        ctx.request_repaint();
    }

    /// Gives the window its size again after a panel or the scale changed.
    fn fit_mini_window(&mut self, ctx: &egui::Context) {
        let size = self.mini.size();
        let wanted = (size, ctx.zoom_factor());
        if self.mini.sized == Some(wanted) {
            return;
        }
        self.mini.sized = Some(wanted);
        for command in [
            // The old bounds would hold the window at its old size.
            egui::ViewportCommand::MinInnerSize(egui::Vec2::ZERO),
            egui::ViewportCommand::MaxInnerSize(egui::Vec2::INFINITY),
            egui::ViewportCommand::InnerSize(size),
            egui::ViewportCommand::MinInnerSize(size),
            egui::ViewportCommand::MaxInnerSize(size),
        ] {
            ctx.send_viewport_cmd(command);
        }
    }

    pub(super) fn mini_player(&mut self, ui: &mut egui::Ui) {
        self.scrolling.apply(ui.ctx());
        self.poll_lyrics(ui.ctx());
        self.fit_mini_window(ui.ctx());
        // Over a cover: dark in a light theme too.
        theme::dark_scene(ui, |ui| self.mini_contents(ui));
        self.handle_shortcuts(ui.ctx());
    }

    fn mini_contents(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let window = ctx.viewport_rect();
        titlebar::drag_window(ui, window, ui.id().with("mini-player-drag"));
        let places = places(window, self.mini.panel.is_some());
        let cover = self.paint_mini_cover(ui, places.cover);
        let panel = self.mini_panel(ui, &places, cover.as_deref());

        let over_cover = ctx
            .pointer_hover_pos()
            .is_some_and(|pointer| places.cover.contains(pointer));
        // At rest there is nothing on the cover. The controls come over it
        // with the pointer or the keyboard, unless they are to stay; the
        // corner buttons always come and go.
        let wanted = over_cover
            || ctx.is_being_dragged(volume_id())
            || ctx.memory(|memory| memory.focused().is_some());
        let shown = wanted
            || self.mini.controls_stay
            || self.playing.is_none()
            || self.seek_position.is_some();
        let fade =
            |id: &str, shown| ctx.animate_bool_with_time(egui::Id::new(id), shown, FADE_SECONDS);
        let strength = fade("mini-player-controls", shown);
        let corners = fade("mini-player-corners", wanted);
        // Blurred under the controls, and at the edge an open panel's colours
        // take over from.
        let frost = |y: f32| {
            let controls = places.controls.top();
            let under = ease(controls - BLUR_ABOVE, controls + BLUR_BELOW, y) * strength;
            let bottom = places.cover.bottom();
            let edge = if panel {
                ease(bottom - COVER_EDGE, bottom, y)
            } else {
                0.0
            };
            under.max(edge)
        };
        if panel || strength > 0.0 {
            self.covers.paint_frosted(ui, places.cover, frost);
            shade(ui, places.cover, places.cover.y_range(), frost);
        }
        if corners > 0.0 {
            ui.scope(|ui| {
                ui.multiply_opacity(corners);
                self.mini_corner_buttons(ui, places.cover);
            });
        }
        if strength <= 0.0 {
            // No seek bar on screen: nothing to wake the window for between
            // the seconds.
            self.seek_pixels = 0.0;
            return;
        }
        ui.scope(|ui| {
            ui.multiply_opacity(strength);
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            self.mini_controls(ui, places.controls);
        });
    }

    /// Lyrics or the queue below the cover, on fullscreen lyrics' drifting
    /// patches, which the cover's blurred lower edge melts into. Returns
    /// whether there is room for them.
    fn mini_panel(&mut self, ui: &mut egui::Ui, places: &Places, cover: Option<&str>) -> bool {
        let Some(panel) = self.mini.panel else {
            return false;
        };
        let rect = places.panel;
        let contents = rect.shrink2(egui::vec2(MARGIN, PANEL_MARGIN_Y));
        // The window has not grown for it yet.
        if contents.height() < 60.0 {
            return false;
        }
        self.mini_backdrop(ui, rect, cover);
        let melt = |y: f32| 1.0 - ease(rect.top(), rect.top() + PANEL_EDGE, y);
        self.covers
            .paint_reflection(ui, places.cover, PANEL_EDGE, melt);
        let span = egui::Rangef::new(rect.top(), rect.top() + PANEL_EDGE);
        shade(ui, rect, span, melt);
        ui.scope(|ui| match panel {
            Panel::Lyrics => self.mini_lyrics(ui, contents),
            Panel::Queue => self.mini_queue(ui, contents),
        });
        true
    }

    /// The playing track's cover in `rect`; returns the one to take colours
    /// from. The last track's stays until the next one's picture and its
    /// blurred copy are both there, so they change in the same frame.
    fn paint_mini_cover(&mut self, ui: &egui::Ui, rect: egui::Rect) -> Option<String> {
        let ctx = ui.ctx();
        let track = self.playing.as_ref();
        let large = track.and_then(crate::covers::cover_lookup::large_cover);
        let row = track
            .and_then(crate::covers::cover_lookup::cover)
            .map(std::borrow::Cow::into_owned);
        ui.painter()
            .rect_filled(ctx.viewport_rect(), 0.0, theme::panel());
        let last = self.mini.cover.take();
        if large.is_some() || row.is_some() {
            // The large one, else the row's own while it loads.
            let next = [large, row]
                .into_iter()
                .flatten()
                .find(|url| self.covers.paint_fill_colored(ui, url, rect, 0).is_some());
            if let Some(next) = next {
                let now = ctx.input(|input| input.time);
                let ready = self.covers.follow_glass(ctx, &next);
                let since = match &self.mini.waiting {
                    Some((url, since)) if *url == next => *since,
                    _ => {
                        self.mini.waiting = Some((next.clone(), now));
                        now
                    }
                };
                if !ready
                    && now - since < COVER_WAIT
                    && let Some(last) = last
                    && self.covers.paint_fill_colored(ui, &last, rect, 0).is_some()
                {
                    ctx.request_repaint_after(Duration::from_secs_f64(COVER_WAIT));
                    self.mini.cover = Some(last);
                    return Some(next);
                }
                self.mini.cover = Some(next.clone());
                return Some(next);
            }
            if let Some(last) = last
                && self.covers.paint_fill_colored(ui, &last, rect, 0).is_some()
            {
                self.mini.cover = Some(last.clone());
                return Some(last);
            }
        }
        self.covers.clear_glass();
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(
                rect.center_top() + egui::vec2(0.0, SIDE * 0.28),
                egui::Vec2::splat(72.0),
            ),
            Icon::Headphones,
            theme::muted(),
        );
        None
    }

    /// From the right: the cross, which gives the full window back, the eye,
    /// which keeps the controls on the cover, the pin, which keeps the window
    /// above the others, and the sound.
    fn mini_corner_buttons(&mut self, ui: &mut egui::Ui, cover: egui::Rect) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let stay = self.mini.controls_stay;
        let on_top = self.mini.on_top;
        // On Wayland a window cannot ask to be above the others: no pin.
        let pin = !wayland_session();
        let button = |ui: &mut egui::Ui, center: egui::Pos2, icon, label, selected: bool| {
            let rect = egui::Rect::from_center_size(center, egui::Vec2::splat(28.0));
            // The cover under it can be of any colour.
            ui.painter()
                .circle_filled(center, 14.0, Color32::from_black_alpha(130));
            let response = icons::panel_button(ui, rect, icon, label);
            if selected {
                icons::paint(ui.painter(), rect.shrink(6.0), icon, theme::accent());
            }
            release_pointer_focus(&response);
            response.clicked()
        };
        self.mini_volume(ui, corner(cover, if pin { 3 } else { 2 }));
        let label = if on_top {
            t("Не держать поверх окон", "Don't keep above other windows")
        } else {
            t("Держать поверх окон", "Keep above other windows")
        };
        if pin && button(ui, corner(cover, 2), Icon::Pin, label, on_top) {
            self.mini.on_top = !on_top;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::WindowLevel(if on_top {
                    egui::WindowLevel::Normal
                } else {
                    egui::WindowLevel::AlwaysOnTop
                }));
            if !cfg!(test) && preferences::save_mini_player_on_top(!on_top).is_err() {
                crate::diagnostics::event("window", "mini_player: pin choice not saved");
            }
        }
        let (icon, label) = if stay {
            (Icon::Eye, t("Скрывать кнопки", "Hide the controls"))
        } else {
            (
                Icon::EyeOff,
                t("Не скрывать кнопки", "Keep the controls shown"),
            )
        };
        if button(ui, corner(cover, 1), icon, label, stay) {
            self.mini.controls_stay = !stay;
            if !cfg!(test) && preferences::save_mini_player_controls(!stay).is_err() {
                crate::diagnostics::event("window", "mini_player: controls choice not saved");
            }
        }
        let label = t("Закрыть мини-плеер", "Close the mini player");
        if button(ui, corner(cover, 0), Icon::Close, label, false) {
            let ctx = ui.ctx().clone();
            self.set_mini_player(&ctx, false);
        }
    }

    /// The speaker, which mutes. Under the pointer its circle slides down
    /// into a volume slider.
    fn mini_volume(&mut self, ui: &mut egui::Ui, center: egui::Pos2) {
        let ctx = ui.ctx().clone();
        let id = volume_id();
        let button = egui::Rect::from_center_size(center, egui::Vec2::splat(28.0));
        let slid = |open: f32| button.with_max_y(button.bottom() + VOLUME_LENGTH * open);
        // Only the circle opens it; open, all of it keeps it so.
        let open_id = id.with("open");
        let was_open = ctx.data(|data| data.get_temp::<bool>(open_id).unwrap_or(false));
        let area = if was_open {
            slid(1.0).expand(4.0)
        } else {
            button
        };
        let open = ctx.is_being_dragged(id)
            || ctx
                .pointer_hover_pos()
                .is_some_and(|pointer| area.contains(pointer));
        ctx.data_mut(|data| data.insert_temp(open_id, open));
        let shown = ctx.animate_bool_with_time(id, open, FADE_SECONDS);
        let column = slid(shown);
        ui.painter()
            .rect_filled(column, 14.0, Color32::from_black_alpha(130));

        let volume = self.playback_snapshot().volume;
        let label = if volume > 0.0 {
            self.language.text("Выключить звук", "Mute")
        } else {
            self.language.text("Включить звук", "Unmute")
        };
        let speaker = crate::ui::speaker::icon(&ctx, id.with("speaker"), volume);
        let mute = icons::panel_button_untold(ui, button, speaker, label);
        release_pointer_focus(&mute);
        if mute.clicked() {
            self.player.toggle_mute();
            self.volume_save_at = Some(Instant::now() + Duration::from_millis(500));
        }
        if open {
            let turned = seek_bar::take_volume_wheel(&ctx);
            if turned != 0.0 {
                self.nudge_volume(turned);
            }
        }
        if shown <= 0.0 {
            return;
        }
        ui.scope(|ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(column));
            ui.multiply_opacity(shown);
            let mut volume = self.playback_snapshot().volume;
            let rect = slid(1.0)
                .with_min_y(button.bottom())
                .translate(egui::vec2(0.0, -4.0));
            let label = self.language.text("Громкость", "Volume");
            if seek_bar::volume_column(ui, id, rect, &mut volume, label).changed() {
                self.player.set_volume(volume);
                self.volume_save_at = Some(Instant::now() + Duration::from_millis(500));
            }
        });
    }

    fn mini_controls(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let track = self.playing.clone();
        let snapshot = self.playback_snapshot();
        let row = |top: f32, height: f32| {
            egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.top() + top),
                egui::vec2(rect.width(), height),
            )
        };

        // The title over the artists, or over what went wrong; the heart
        // beside them.
        let heart = track.as_ref().map(|_| {
            let line = row(0.0, 40.0);
            egui::Rect::from_center_size(
                line.right_center() - egui::vec2(11.0, 0.0),
                egui::Vec2::splat(22.0),
            )
        });
        let text_right = heart.map_or(rect.right(), |heart| heart.left() - 10.0);
        let color = ui.visuals().text_color();
        let font = egui::FontId::new(15.0, theme::semibold());
        let title = track.as_ref().map_or_else(
            || {
                egui::text::LayoutJob::simple_singleline(
                    t("Ничего не играет", "Nothing is playing").to_owned(),
                    font.clone(),
                    color,
                )
            },
            |track| theme::track_title(track, color, font.clone()),
        );
        let error = match (&self.playback_error, &snapshot.state) {
            (Some(error), _) => Some(error.message(language)),
            (None, PlaybackState::Failed(error)) => {
                Some(UiError::Playback(error.clone()).message(language))
            }
            _ => None,
        };
        let below = match (error, &track) {
            (Some(error), _) => Some((error, theme::error())),
            // A little lighter than elsewhere: it lies on a picture.
            (None, Some(track)) => Some((
                track.artist.clone(),
                theme::muted().lerp_to_gamma(color, 0.4),
            )),
            (None, None) => None,
        };
        let line = |ui: &mut egui::Ui, rect: egui::Rect, job: egui::text::LayoutJob| {
            text_line(ui, rect.with_max_x(text_right), job);
        };
        line(ui, row(0.0, 22.0), title);
        if let Some((text, color)) = below {
            let font = egui::FontId::proportional(13.0);
            line(
                ui,
                row(22.0, 18.0),
                egui::text::LayoutJob::simple_singleline(text, font, color),
            );
        }
        if let (Some(track), Some(heart)) = (&track, heart) {
            let action = ui
                .scope_builder(
                    egui::UiBuilder::new()
                        .id_salt("mini-player-like")
                        .max_rect(heart),
                    |ui| self.track_button(ui, track, TrackButton::Like).1,
                )
                .inner;
            if let Some(action) = action {
                self.handle_track_action(&ctx, action);
            }
        }

        // The bar keeps room for its knob at both ends: let out of the
        // margins, its line stands under the title's edge.
        let duration = track.as_ref().map_or(0, |track| track.duration);
        let position =
            self.seek_control(ui, row(43.0, 22.0).expand2(egui::vec2(8.0, 0.0)), duration);
        let times = row(63.0, 16.0);
        paint_time(
            ui,
            times.with_max_x(times.center().x),
            time_label(position),
            egui::Align2::LEFT_CENTER,
            "elapsed-time",
        );
        paint_time(
            ui,
            times.with_min_x(times.center().x),
            time_label(f64::from(duration)),
            egui::Align2::RIGHT_CENTER,
            "track-duration",
        );

        let ready = self.playback_ready()
            && (self.playing.is_some()
                || !self.view_tracks().is_empty()
                || self.play_order.has_added());
        let buttons = row(82.0, 42.0);
        // The outer ones end where the lines above them do.
        let place = |index: u8, size: f32| {
            let ends = (buttons.left() + 9.0)..=(buttons.right() - 9.0);
            let x = egui::lerp(ends, f32::from(index) / 6.0);
            egui::Rect::from_center_size(egui::pos2(x, buttons.center().y), egui::Vec2::splat(size))
        };
        let at = |ui: &mut egui::Ui,
                  index: u8,
                  size: f32,
                  add: &dyn Fn(&mut egui::Ui) -> egui::Response| {
            let response = ui
                .scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(("mini-player-button", index))
                        .max_rect(place(index, size)),
                    |ui| add(ui),
                )
                .inner;
            release_pointer_focus(&response);
            response.clicked()
        };
        let builder = |index: u8| {
            egui::UiBuilder::new()
                .id_salt(("mini-player-button", index))
                .max_rect(place(index, TOGGLE))
        };
        ui.scope_builder(builder(1), |ui| self.shuffle_button(ui, ready, TOGGLE));
        ui.scope_builder(builder(5), |ui| self.repeat_button(ui, ready, TOGGLE));
        let panel = self.mini.panel;
        if at(ui, 0, TOGGLE, &|ui| {
            icons::toggle_button_sized(
                ui,
                Icon::Lyrics,
                t("Текст", "Lyrics"),
                true,
                panel == Some(Panel::Lyrics),
                TOGGLE,
            )
        }) {
            self.toggle_mini_panel(&ctx, Panel::Lyrics);
        }
        let previous = ready && (self.playing.is_some() || self.adjacent_track(false).is_some());
        if at(ui, 2, 38.0, &|ui| {
            icons::compact_button(
                ui,
                Icon::Previous,
                t("Предыдущий трек", "Previous track"),
                previous,
                false,
            )
        }) {
            self.previous_track(&ctx);
        }
        let active = self.shows_pause();
        let can_play = ready && self.playback_pending.is_none();
        if at(ui, 3, 38.0, &|ui| {
            icons::compact_button(
                ui,
                if active { Icon::Pause } else { Icon::Play },
                if active {
                    t("Пауза", "Pause")
                } else {
                    t("Воспроизвести", "Play")
                },
                can_play,
                true,
            )
        }) {
            self.toggle_playback(&ctx);
        }
        let next = ready && self.next_available();
        if at(ui, 4, 38.0, &|ui| {
            icons::compact_button(
                ui,
                Icon::Next,
                t("Следующий трек", "Next track"),
                next,
                false,
            )
        }) {
            self.next_track(&ctx);
        }
        if at(ui, 6, TOGGLE, &|ui| {
            icons::toggle_button_sized(
                ui,
                Icon::Queue,
                t("Очередь", "Queue"),
                true,
                panel == Some(Panel::Queue),
                TOGGLE,
            )
        }) {
            self.toggle_mini_panel(&ctx, Panel::Queue);
        }
    }
}
