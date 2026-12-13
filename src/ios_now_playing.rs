//! iOS: the full player, laid out as VK's own app has it but drawn in this
//! app's style: a blurred, moving copy of the cover behind everything, a
//! chevron to close it, the cover, the title with the heart and a menu, a row
//! of the track's actions, the seek bar with the time under it, the transport
//! and, at the bottom, Queue and Lyrics, which open in the player itself (iOS
//! has no right panel). It rises from the bottom over the page (its own
//! `Area`, above the page's layer) and a swipe down or the chevron lowers it.
use super::*;

use std::cell::RefCell;

/// How long the player takes to rise or fall.
const SLIDE: f32 = 0.32;
/// A swipe down this far (or a quick one) closes the player.
const CLOSE_DRAG: f32 = 120.0;
const CLOSE_SPEED: f32 = 900.0;
const MARGIN: f32 = 24.0;
const WHITE: Color32 = Color32::WHITE;

/// What the player shows under its top bar.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum View {
    #[default]
    Player,
    Queue,
    Lyrics,
}

#[derive(Default)]
struct State {
    open: bool,
    view: View,
    /// How far a swipe has pulled the player down.
    drag: f32,
    backdrop: crate::backdrop::Backdrop,
    /// The queue's length, kept until the queue changes.
    queued: Option<(QueueKey, usize)>,
}

/// What the queue's length was counted for.
type QueueKey = (u64, Option<(i64, i64)>, bool);

/// What the rows of the action sheet that is up stand for.
enum SheetRows {
    Track(Track, Vec<SheetRow>),
    Playlists(Track, Vec<AlbumRef>),
    Artists(Track, Vec<ArtistRef>),
}

/// A row of the track's action sheet.
#[derive(Clone)]
enum SheetRow {
    Action(track_menu::Action),
    Playlists,
    Artists,
}

/// A row as the sheet shows it: title, SF Symbol, red, enabled.
type OwnedItem = (String, &'static str, bool, bool);

/// How long a sheet waits for its track's cover.
const COVER_WAIT: Duration = Duration::from_millis(200);

/// A sheet waiting for its cover.
struct Pending {
    track: Track,
    items: Vec<OwnedItem>,
    rows: SheetRows,
    cover: std::sync::mpsc::Receiver<Option<Vec<u8>>>,
    until: Instant,
}

/// Presents a sheet now; `false` when it could not be shown.
fn present(ctx: &egui::Context, track: &Track, cover: Option<&[u8]>, items: &[OwnedItem]) -> bool {
    let Some(window) = crate::ios_tabs::window() else {
        return false;
    };
    let items: Vec<_> = items
        .iter()
        .map(|(title, symbol, destructive, enabled)| eframe::SheetItem {
            title,
            symbol,
            destructive: *destructive,
            enabled: *enabled,
        })
        .collect();
    let waker = ctx.clone();
    eframe::show_sheet(
        &window,
        eframe::Sheet {
            title: &track.title,
            subtitle: &track.artist,
            cover,
            items: &items,
            dark: !theme::is_light(),
        },
        move |index| {
            PICKED.set(Some(index));
            waker.request_repaint();
        },
    )
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static SHEET: RefCell<Option<SheetRows>> = const { RefCell::new(None) };
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
    static PICKED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Whether any of the player is on screen (also while it rises or falls):
/// the tab bar and the mini player hide then.
pub(super) fn shown(ctx: &egui::Context) -> bool {
    let open = STATE.with_borrow(|state| state.open);
    open || ctx.animate_bool_with_time(egui::Id::new("ios-now-playing-slide"), open, SLIDE) > 0.0
}

pub(super) fn open() {
    STATE.with_borrow_mut(|state| {
        state.open = true;
        state.view = View::Player;
        state.drag = 0.0;
    });
}

fn close() {
    STATE.with_borrow_mut(|state| state.open = false);
}

fn muted() -> Color32 {
    Color32::from_white_alpha(150)
}

fn glass(pressed: bool) -> Color32 {
    Color32::from_white_alpha(if pressed { 48 } else { 28 })
}

/// A tap target at `rect` with a hand cursor and a label for logs.
fn tap(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    salt: &str,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, ui.id().with(salt), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    release_pointer_focus(&response);
    response
}

/// One line of text in `rect`, cut with an ellipsis.
fn line(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    text: &str,
    size: f32,
    color: Color32,
    semibold: bool,
    align: Align,
) {
    let family = if semibold {
        theme::semibold()
    } else {
        egui::FontFamily::Proportional
    };
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::FontId::new(size, family),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    let x = match align {
        Align::Min => rect.left(),
        Align::Center => rect.center().x - galley.size().x / 2.0,
        Align::Max => rect.right() - galley.size().x,
    };
    let y = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(egui::pos2(x, y), galley, color);
}

/// A chevron pointing down: close the player.
fn paint_chevron(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let c = rect.center();
    let w = rect.width() * 0.2;
    let h = rect.width() * 0.1;
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(c.x - w, c.y - h),
            egui::pos2(c.x, c.y + h),
            egui::pos2(c.x + w, c.y - h),
        ],
        egui::Stroke::new(2.2, color),
    ));
    for x in [c.x - w, c.x + w] {
        painter.circle_filled(egui::pos2(x, c.y - h), 1.1, color);
    }
    painter.circle_filled(egui::pos2(c.x, c.y + h), 1.1, color);
}

/// Three dots: more actions.
fn paint_dots(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let c = rect.center();
    for dx in [-6.5, 0.0, 6.5] {
        painter.circle_filled(egui::pos2(c.x + dx, c.y), 2.2, color);
    }
}

impl MusicApp {
    /// Draws the full player over the window while it is open or moving.
    pub(super) fn ios_now_playing(&mut self, ctx: &egui::Context) {
        let open = STATE.with_borrow(|state| state.open);
        let shown = ctx.animate_bool_with_time(egui::Id::new("ios-now-playing-slide"), open, SLIDE);
        if shown <= 0.0 {
            STATE.with_borrow_mut(|state| {
                state.drag = 0.0;
                state.view = View::Player;
            });
            return;
        }
        let Some(track) = self.playing.clone() else {
            close();
            return;
        };
        let full = ctx.content_rect();
        let eased = 1.0 - (1.0 - shown).powi(3);
        let drag = STATE.with_borrow(|state| state.drag);
        let id = egui::Id::new("ios-now-playing");
        let layer = egui::LayerId::new(egui::Order::Middle, id);
        ctx.set_transform_layer(
            layer,
            egui::emath::TSTransform::from_translation(egui::vec2(
                0.0,
                (1.0 - eased) * full.height() + drag,
            )),
        );
        egui::Area::new(id)
            .order(egui::Order::Middle)
            .fixed_pos(full.min)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_clip_rect(full);
                ui.set_min_size(full.size());
                theme::dark_scene(ui, |ui| self.now_playing_contents(ui, full, &track));
            });
    }

    fn now_playing_contents(&mut self, ui: &mut egui::Ui, full: egui::Rect, track: &Track) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let safe = crate::ios_tabs::safe_area();
        let view = STATE.with_borrow(|state| state.view);

        // Behind everything: the cover's colour, its blurred moving copy and,
        // in the player view, the swipe that lowers the player.
        let background = ui.interact(full, ui.id().with("background"), Sense::drag());
        let url = crate::lyrics_ui::fullscreen_cover(track);
        let tint = self
            .covers
            .header_color(&ctx, url.as_deref(), 512.0)
            .unwrap_or(Color32::from_rgb(40, 44, 60));
        let deep = |channel: u8| (f32::from(channel) * 0.55) as u8;
        ui.painter().rect_filled(
            full,
            0.0,
            Color32::from_rgb(deep(tint.r()), deep(tint.g()), deep(tint.b())),
        );
        if self.animated_backdrop {
            let image = self.covers.ready_image(&ctx, url.as_deref(), 512.0);
            let playing = self.shows_pause();
            STATE.with_borrow_mut(|state| {
                state
                    .backdrop
                    .paint(ui, full, url.as_deref(), image, playing);
            });
        }
        if view == View::Player {
            if background.dragged() {
                let dy = background.drag_delta().y;
                STATE.with_borrow_mut(|state| state.drag = (state.drag + dy).max(0.0));
            }
            if background.drag_stopped() {
                let speed = ui.input(|input| input.pointer.velocity().y);
                let pulled = STATE.with_borrow(|state| state.drag);
                if pulled > CLOSE_DRAG || speed > CLOSE_SPEED {
                    crate::diagnostics::event("ui", "now playing: swiped down");
                    close();
                } else {
                    STATE.with_borrow_mut(|state| state.drag = 0.0);
                }
            }
        }

        let inner = egui::Rect::from_min_max(
            full.min + egui::vec2(f32::from(safe.left), f32::from(safe.top)),
            full.max - egui::vec2(f32::from(safe.right), 0.0),
        );
        let width = inner.width() - 2.0 * MARGIN;
        let left = inner.left() + MARGIN;

        // Top bar: close, and what plays.
        let top =
            egui::Rect::from_min_size(egui::pos2(left, inner.top() + 4.0), egui::vec2(width, 44.0));
        let chevron =
            egui::Rect::from_min_size(top.min - egui::vec2(10.0, 0.0), egui::vec2(44.0, 44.0));
        let close_tap = tap(
            ui,
            chevron,
            "close",
            t("Свернуть плеер", "Close the player"),
            true,
        );
        paint_chevron(ui.painter(), chevron, WHITE);
        if close_tap.clicked() {
            crate::diagnostics::event("ui", "now playing: closed");
            close();
        }
        line(
            ui,
            top.shrink2(egui::vec2(48.0, 0.0)),
            match view {
                View::Player => t("Сейчас играет", "Now playing"),
                View::Queue => t("Очередь", "Queue"),
                View::Lyrics => t("Текст", "Lyrics"),
            },
            16.0,
            WHITE,
            true,
            Align::Center,
        );

        // Bottom: Queue and Lyrics, on a sheet of glass.
        let tabs_height = 52.0 + f32::from(safe.bottom).max(12.0);
        let tabs = egui::Rect::from_min_max(
            egui::pos2(full.left(), full.bottom() - tabs_height),
            full.max,
        );
        ui.painter().rect_filled(
            tabs,
            egui::CornerRadius {
                nw: 22,
                ne: 22,
                sw: 0,
                se: 0,
            },
            Color32::from_white_alpha(22),
        );
        let queued = self.queue_length();
        let half = egui::vec2(tabs.width() / 2.0, 52.0);
        for (index, (tab, icon, label)) in [
            (View::Queue, Icon::Queue, t("Очередь", "Queue")),
            (View::Lyrics, Icon::Lyrics, t("Текст", "Lyrics")),
        ]
        .into_iter()
        .enumerate()
        {
            let rect =
                egui::Rect::from_min_size(tabs.min + egui::vec2(half.x * index as f32, 0.0), half);
            let response = tap(ui, rect, label, label, true);
            let color = if view == tab { theme::accent() } else { WHITE };
            let count = (tab == View::Queue && queued > 0).then(|| queued.to_string());
            let text = ui.painter().layout_no_wrap(
                label.to_owned(),
                egui::FontId::new(15.0, theme::semibold()),
                color,
            );
            let badge = count.as_ref().map(|count| {
                ui.painter().layout_no_wrap(
                    count.clone(),
                    egui::FontId::new(12.0, theme::semibold()),
                    WHITE,
                )
            });
            let badge_width = badge.as_ref().map_or(0.0, |badge| badge.size().x + 14.0);
            let total = 20.0 + 8.0 + text.size().x + badge_width;
            let mut x = rect.center().x - total / 2.0;
            icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(
                    egui::pos2(x + 10.0, rect.center().y),
                    egui::vec2(20.0, 20.0),
                ),
                icon,
                color,
            );
            x += 28.0;
            let text_size = text.size();
            ui.painter().galley(
                egui::pos2(x, rect.center().y - text_size.y / 2.0),
                text,
                color,
            );
            x += text_size.x;
            if let Some(badge) = badge {
                let pill = egui::Rect::from_min_size(
                    egui::pos2(x + 6.0, rect.center().y - 10.0),
                    egui::vec2(badge.size().x + 10.0, 20.0),
                );
                ui.painter()
                    .rect_filled(pill, 10.0, Color32::from_white_alpha(36));
                ui.painter()
                    .galley(pill.center() - badge.size() / 2.0, badge, WHITE);
            }
            if response.clicked() {
                let next = if view == tab { View::Player } else { tab };
                crate::diagnostics::event(
                    "ui",
                    match next {
                        View::Player => "now playing: player",
                        View::Queue => "now playing: queue",
                        View::Lyrics => "now playing: lyrics",
                    },
                );
                self.show_now_playing_view(&ctx, next);
            }
        }

        let body = egui::Rect::from_min_max(
            egui::pos2(inner.left(), top.bottom() + 8.0),
            egui::pos2(inner.right(), tabs.top()),
        );
        match view {
            View::Player => self.now_playing_player(ui, body, track),
            View::Queue | View::Lyrics => self.now_playing_list(ui, body, track, view),
        }
    }

    fn show_now_playing_view(&mut self, ctx: &egui::Context, view: View) {
        match view {
            View::Queue => {
                self.queue_ui.open = true;
                self.synchronize_order();
            }
            View::Lyrics => {
                self.lyrics.active = true;
                if !self.lyrics.open {
                    self.lyrics.open = true;
                    self.lyrics.reset_views();
                }
                self.poll_lyrics(ctx);
            }
            View::Player => {}
        }
        STATE.with_borrow_mut(|state| state.view = view);
        ctx.request_repaint();
    }

    /// How many tracks are up next, kept until the queue changes.
    fn queue_length(&mut self) -> usize {
        let current = self.playing.as_ref().map(Track::key).or(self.selected);
        let stamp = (self.play_order.revision(), current, self.allow_queue_wrap());
        if let Some((known, count)) = STATE.with_borrow(|state| state.queued)
            && known == stamp
        {
            return count;
        }
        let count = self.play_order.upcoming(current, stamp.2).len();
        STATE.with_borrow_mut(|state| state.queued = Some((stamp, count)));
        count
    }

    /// The player itself: cover, title, actions, seek bar and transport.
    fn now_playing_player(&mut self, ui: &mut egui::Ui, body: egui::Rect, track: &Track) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let width = body.width() - 2.0 * MARGIN;
        let left = body.left() + MARGIN;
        let snapshot = self.playback_snapshot();
        let resolving = self.playback_pending.is_some();
        let ready = !self.demo && self.session.is_some();
        let local = crate::local_music::is_local(track);

        // From the bottom up: transport, time, seek bar, actions, title.
        let transport_height = 72.0;
        let transport = egui::Rect::from_min_size(
            egui::pos2(left, body.bottom() - 28.0 - transport_height),
            egui::vec2(width, transport_height),
        );
        let times = egui::Rect::from_min_size(
            egui::pos2(left, transport.top() - 22.0 - 16.0),
            egui::vec2(width, 16.0),
        );
        let seek = egui::Rect::from_min_size(
            egui::pos2(left, times.top() - 4.0 - 20.0),
            egui::vec2(width, 20.0),
        );
        let chips = egui::Rect::from_min_size(
            egui::pos2(body.left(), seek.top() - 24.0 - 38.0),
            egui::vec2(body.width(), 38.0),
        );
        let title = egui::Rect::from_min_size(
            egui::pos2(left, chips.top() - 20.0 - 48.0),
            egui::vec2(width, 48.0),
        );
        let room = egui::Rect::from_min_max(
            egui::pos2(left, body.top() + 12.0),
            egui::pos2(left + width, title.top() - 24.0),
        );
        let side = room.width().min(room.height()).max(0.0);
        let cover = egui::Rect::from_center_size(room.center(), egui::vec2(side, side));
        if side > 40.0 {
            let url = crate::lyrics_ui::fullscreen_cover(track);
            ui.scope_builder(egui::UiBuilder::new().max_rect(cover), |ui| {
                let small = crate::cover_lookup::cover(track).map(std::borrow::Cow::into_owned);
                self.covers
                    .show_high_resolution(ui, url.as_deref(), small.as_deref(), side, 14);
            });
        }

        // Title and artists, the heart and the menu.
        let button = 40.0;
        let more = egui::Rect::from_min_size(
            egui::pos2(title.right() - button, title.center().y - button / 2.0),
            egui::vec2(button, button),
        );
        let heart = more.translate(egui::vec2(-button - 12.0, 0.0));
        let text =
            egui::Rect::from_min_max(title.min, egui::pos2(heart.left() - 12.0, title.bottom()));
        line(
            ui,
            egui::Rect::from_min_max(text.min, egui::pos2(text.right(), text.top() + 27.0)),
            &track.title,
            21.0,
            WHITE,
            true,
            Align::Min,
        );
        line(
            ui,
            egui::Rect::from_min_max(egui::pos2(text.left(), text.top() + 28.0), text.max),
            &track.artist,
            15.0,
            muted(),
            false,
            Align::Min,
        );
        let mut action = None;
        let liked = self.track_is_liked(track);
        let like_pending = self.like_request.as_ref().is_some_and(|request| {
            request.source.key() == track.key()
                || request.source.library_source_key == Some(track.key())
                || track.library_source_key == Some(request.source.key())
        });
        let like_enabled = !self.demo
            && (local
                || (self.vk_connected()
                    && self.like_request.is_none()
                    && self.playlist_add_request.is_none()));
        let like_label = if liked {
            t("Убрать из моей музыки", "Remove from My music")
        } else {
            t("Добавить в мою музыку", "Add to My music")
        };
        let like = tap(ui, heart, "like", like_label, like_enabled && !like_pending);
        ui.painter().circle_filled(
            heart.center(),
            button / 2.0,
            glass(like.is_pointer_button_down_on()),
        );
        if like_pending {
            egui::Spinner::new()
                .color(WHITE)
                .paint_at(ui, heart.shrink(11.0));
        } else {
            icons::paint(
                ui.painter(),
                heart.shrink(10.0),
                if liked {
                    Icon::HeartFilled
                } else {
                    Icon::Heart
                },
                if liked { theme::accent() } else { WHITE },
            );
        }
        if like.clicked() {
            action = Some(TrackAction::ToggleLike(track.clone()));
        }
        let more_tap = tap(ui, more, "more", t("Ещё", "More"), true);
        ui.painter().circle_filled(
            more.center(),
            button / 2.0,
            glass(more_tap.is_pointer_button_down_on()),
        );
        paint_dots(ui.painter(), more, WHITE);
        if more_tap.clicked() {
            self.open_track_sheet(&ctx, track);
        }

        // The track's actions, a row that scrolls sideways.
        if !local {
            ui.scope_builder(egui::UiBuilder::new().max_rect(chips), |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("now-playing-actions")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(MARGIN);
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if let Some(chosen) = self.now_playing_chips(ui, track, ready) {
                                action = Some(chosen);
                            }
                            ui.add_space(MARGIN - 8.0);
                        });
                    });
            });
        }

        // The seek bar, with the time played and left under it.
        let duration = track.duration;
        let (position, _) = self.seek_control(ui, seek, duration, &snapshot, resolving);
        line(
            ui,
            times,
            &time_label(position),
            12.0,
            muted(),
            false,
            Align::Min,
        );
        line(
            ui,
            times,
            &if duration > 0 {
                format!("-{}", time_label((f64::from(duration) - position).max(0.0)))
            } else {
                String::new()
            },
            12.0,
            muted(),
            false,
            Align::Max,
        );

        // Shuffle, previous, play, next and loop, spread over the width.
        let step = transport.width() / 5.0;
        let slot = |index: usize| {
            egui::pos2(
                transport.left() + step * (index as f32 + 0.5),
                transport.center().y,
            )
        };
        let shuffle_on = self.play_order.shuffle();
        let repeat = self.play_order.repeat();
        let toggles = [
            (
                0,
                Icon::Shuffle,
                if shuffle_on {
                    t("Перемешивание: вкл.", "Shuffle: on")
                } else {
                    t("Перемешивание: выкл.", "Shuffle: off")
                },
                shuffle_on,
            ),
            (
                4,
                if repeat == RepeatMode::One {
                    Icon::LoopOne
                } else {
                    Icon::Loop
                },
                match repeat {
                    RepeatMode::Off => t("Повтор: выключен", "Loop: off"),
                    RepeatMode::All => t("Повтор очереди", "Loop: queue"),
                    RepeatMode::One => t("Повтор трека", "Loop: track"),
                },
                repeat != RepeatMode::Off,
            ),
        ];
        for (index, icon, label, on) in toggles {
            let rect = egui::Rect::from_center_size(slot(index), egui::vec2(48.0, 48.0));
            let response = tap(ui, rect, label, label, ready);
            let color = if !ready {
                Color32::from_white_alpha(70)
            } else if on {
                theme::accent()
            } else {
                Color32::from_white_alpha(200)
            };
            icons::paint(ui.painter(), rect.shrink(13.0), icon, color);
            if on {
                ui.painter().circle_filled(
                    egui::pos2(rect.center().x, rect.bottom() - 6.0),
                    2.0,
                    color,
                );
            }
            if response.clicked() {
                if index == 0 {
                    self.toggle_shuffle();
                } else {
                    self.play_order.cycle_repeat();
                    self.save_playback_modes();
                }
            }
        }
        let can_previous =
            ready && (self.playing.is_some() || self.adjacent_track(false).is_some());
        let can_next = ready && self.next_available();
        for (index, icon, label, enabled) in [
            (
                1,
                Icon::Previous,
                t("Предыдущий трек", "Previous track"),
                can_previous,
            ),
            (3, Icon::Next, t("Следующий трек", "Next track"), can_next),
        ] {
            let rect = egui::Rect::from_center_size(slot(index), egui::vec2(56.0, 56.0));
            let response = tap(ui, rect, label, label, enabled);
            let color = if enabled {
                WHITE
            } else {
                Color32::from_white_alpha(70)
            };
            let pressed = response.is_pointer_button_down_on();
            icons::paint(
                ui.painter(),
                rect.shrink(if pressed { 17.0 } else { 15.0 }),
                icon,
                color,
            );
            if response.clicked() {
                if index == 1 {
                    self.previous_track(&ctx, true);
                } else {
                    self.next_track(&ctx);
                }
            }
        }
        let active = self.shows_pause();
        let play = egui::Rect::from_center_size(slot(2), egui::vec2(68.0, 68.0));
        let play_label = if active {
            t("Пауза", "Pause")
        } else {
            t("Воспроизвести", "Play")
        };
        let play_tap = tap(ui, play, "play", play_label, ready && !resolving);
        let pressed = play_tap.is_pointer_button_down_on();
        ui.painter().circle_filled(
            play.center(),
            if pressed { 27.0 } else { 29.0 },
            theme::primary(),
        );
        icons::play_pause(
            ui.painter(),
            ui.id().with("now-playing-play"),
            egui::Rect::from_center_size(play.center(), egui::vec2(32.0, 32.0)),
            active,
            theme::on_fill(theme::primary(), WHITE),
        );
        if play_tap.clicked() {
            self.toggle_playback(&ctx);
        }

        if let Some(action) = action {
            self.handle_track_action(&ctx, action);
        }
    }

    /// Dislike, Download, Add to playlist and Mix as pills of glass.
    fn now_playing_chips(
        &mut self,
        ui: &mut egui::Ui,
        track: &Track,
        ready: bool,
    ) -> Option<TrackAction> {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let mut action = None;
        let chip = |ui: &mut egui::Ui,
                    icon: Icon,
                    label: Option<&str>,
                    name: &str,
                    enabled: bool,
                    selected: bool| {
            let galley = label.map(|label| {
                ui.painter().layout_no_wrap(
                    label.to_owned(),
                    egui::FontId::new(14.0, theme::semibold()),
                    WHITE,
                )
            });
            let width = 18.0 + 28.0 + galley.as_ref().map_or(0.0, |galley| galley.size().x + 8.0);
            let sense = if enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 38.0), sense);
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
            release_pointer_focus(&response);
            ui.painter()
                .rect_filled(rect, 19.0, glass(response.is_pointer_button_down_on()));
            let color = if !enabled {
                Color32::from_white_alpha(80)
            } else if selected {
                theme::accent()
            } else {
                WHITE
            };
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(rect.left() + 14.0 + 9.0, rect.center().y),
                egui::vec2(18.0, 18.0),
            );
            icons::paint(ui.painter(), icon_rect, icon, color);
            if let Some(galley) = galley {
                let size = galley.size();
                ui.painter().galley(
                    egui::pos2(icon_rect.right() + 8.0, rect.center().y - size.y / 2.0),
                    galley,
                    color,
                );
            }
            response
        };
        let connected = ready && self.vk_connected();
        let disliked = self.disliked.contains(&track.key());
        let dislike_label = if disliked {
            t("Убрать «Не нравится»", "Remove dislike")
        } else {
            t("Не нравится", "Dislike")
        };
        if chip(
            ui,
            if disliked {
                Icon::DislikeFilled
            } else {
                Icon::Dislike
            },
            None,
            dislike_label,
            connected && self.dislike_request.is_none(),
            disliked,
        )
        .clicked()
        {
            action = Some(Self::track_button_action(
                track,
                crate::track_buttons::Button::Dislike,
            ));
        }
        let downloading = self.downloading(track.key());
        let download_label = if downloading {
            t("Скачивается…", "Downloading…")
        } else {
            t("Скачать", "Download")
        };
        if chip(
            ui,
            Icon::Save,
            Some(download_label),
            download_label,
            ready && !downloading && track.unavailable != Some(true),
            false,
        )
        .clicked()
        {
            action = Some(Self::track_button_action(
                track,
                crate::track_buttons::Button::Download,
            ));
        }
        let add_label = t("В плейлист", "Add to playlist");
        let add = chip(
            ui,
            Icon::PlaylistAdd,
            Some(add_label),
            add_label,
            connected && self.playlist_add_request.is_none(),
            false,
        );
        if add.clicked() {
            self.open_playlists_sheet(ui.ctx(), track);
        }
        let mix_label = t("Микс по треку", "Track mix");
        if chip(
            ui,
            Icon::Radio,
            Some(mix_label),
            mix_label,
            connected,
            false,
        )
        .clicked()
        {
            action = Some(Self::track_button_action(
                track,
                crate::track_buttons::Button::Mix,
            ));
        }
        action
    }

    /// Queue or Lyrics in the player: a line with the playing track (its
    /// cover and Play/Pause) and the list under it.
    fn now_playing_list(&mut self, ui: &mut egui::Ui, body: egui::Rect, track: &Track, view: View) {
        let ctx = ui.ctx().clone();
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let row = egui::Rect::from_min_size(
            egui::pos2(body.left() + 16.0, body.top() + 4.0),
            egui::vec2(body.width() - 32.0, 56.0),
        );
        let cover = egui::Rect::from_min_size(
            egui::pos2(row.left(), row.center().y - 24.0),
            egui::vec2(48.0, 48.0),
        );
        let url = crate::cover_lookup::cover(track).map(std::borrow::Cow::into_owned);
        ui.scope_builder(egui::UiBuilder::new().max_rect(cover), |ui| {
            self.covers.show_rounded(ui, url.as_deref(), 48.0, 8);
        });
        let play = egui::Rect::from_min_size(
            egui::pos2(row.right() - 40.0, row.center().y - 20.0),
            egui::vec2(40.0, 40.0),
        );
        let text = egui::Rect::from_min_max(
            egui::pos2(cover.right() + 12.0, row.top()),
            egui::pos2(play.left() - 8.0, row.bottom()),
        );
        line(
            ui,
            egui::Rect::from_min_max(text.min, egui::pos2(text.right(), text.center().y)),
            &track.title,
            16.0,
            WHITE,
            true,
            Align::Min,
        );
        line(
            ui,
            egui::Rect::from_min_max(egui::pos2(text.left(), text.center().y), text.max),
            &track.artist,
            13.0,
            muted(),
            false,
            Align::Min,
        );
        let active = self.shows_pause();
        let play_tap = tap(
            ui,
            play,
            "list-play",
            if active {
                t("Пауза", "Pause")
            } else {
                t("Воспроизвести", "Play")
            },
            true,
        );
        icons::play_pause(
            ui.painter(),
            ui.id().with("now-playing-list-play"),
            play.shrink(10.0),
            active,
            WHITE,
        );
        if play_tap.clicked() {
            self.toggle_playback(&ctx);
        }
        let list = egui::Rect::from_min_max(
            egui::pos2(body.left() + 8.0, row.bottom() + 8.0),
            egui::pos2(body.right() - 8.0, body.bottom()),
        );
        let clip = ui.clip_rect().intersect(list);
        match view {
            View::Queue => {
                let close = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .id_salt("now-playing-queue")
                            .max_rect(list),
                        |ui| {
                            ui.set_clip_rect(clip);
                            self.queue_contents(ui)
                        },
                    )
                    .inner;
                if close {
                    STATE.with_borrow_mut(|state| state.view = View::Player);
                }
            }
            View::Lyrics => {
                let action = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .id_salt("now-playing-lyrics")
                            .max_rect(list),
                        |ui| {
                            ui.set_clip_rect(clip);
                            self.lyrics_contents(ui, false, false, None, 0.0)
                        },
                    )
                    .inner;
                if let Some(action) = action {
                    self.handle_lyrics_action(&ctx, action);
                }
            }
            View::Player => {}
        }
    }
}

impl MusicApp {
    /// Shows a native sheet; its pick comes back through `take_sheet_pick`.
    /// Shows a native sheet for `track`: at once with the playing track's
    /// cover, or once another track's cover is read from the disk cache on
    /// a worker thread (at most `COVER_WAIT`, then without it). Its pick
    /// comes back through `ios_sheets`.
    fn request_sheet(
        &mut self,
        ctx: &egui::Context,
        track: &Track,
        items: Vec<OwnedItem>,
        rows: SheetRows,
    ) {
        let playing = self
            .playing
            .as_ref()
            .is_some_and(|playing| playing.key() == track.key());
        if playing {
            let cover = super::ios_player::playing_cover();
            if present(ctx, track, cover.as_deref().map(Vec::as_slice), &items) {
                SHEET.set(Some(rows));
            }
            return;
        }
        let url = crate::cover_lookup::cover(track).map(std::borrow::Cow::into_owned);
        let (sender, receiver) = std::sync::mpsc::channel();
        if let Some(url) = url {
            let disk = self.covers.disk();
            let waker = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("sheet-cover".into())
                .spawn(move || {
                    let _ = sender.send(crate::cover_art::stored(&disk, &url));
                    waker.request_repaint();
                });
        }
        ctx.request_repaint_after(COVER_WAIT);
        PENDING.set(Some(Pending {
            track: track.clone(),
            items,
            rows,
            cover: receiver,
            until: Instant::now() + COVER_WAIT,
        }));
    }

    /// Every frame: runs the row picked in a sheet that just closed, and
    /// shows a sheet whose cover has been read.
    pub(super) fn ios_sheets(&mut self, ctx: &egui::Context) {
        self.take_sheet_pick(ctx);
        let Some(pending) = PENDING.take() else {
            return;
        };
        let cover = match pending.cover.try_recv() {
            Ok(cover) => cover,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() < pending.until => {
                PENDING.set(Some(pending));
                return;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
        };
        if present(ctx, &pending.track, cover.as_deref(), &pending.items) {
            SHEET.set(Some(pending.rows));
        }
    }

    /// The track's actions as a sheet from the bottom ("…" in the player
    /// and in a track's row).
    pub(super) fn open_track_sheet(&mut self, ctx: &egui::Context, track: &Track) {
        let language = self.language;
        let t = |ru, en| language.text(ru, en);
        let local = crate::local_music::is_local(track);
        let connected = !self.demo && self.search_ready();
        let queueable = (connected || local) && track.unavailable != Some(true);
        let artists = track_menu::artists(track);
        let mut rows: Vec<(SheetRow, &str, &str, bool, bool)> = vec![
            (
                SheetRow::Action(track_menu::Action::PlayNext),
                t("Воспроизвести следующим", "Play next"),
                "text.line.first.and.arrowtriangle.forward",
                false,
                queueable,
            ),
            (
                SheetRow::Action(track_menu::Action::AddToQueue),
                t("Добавить в очередь", "Add to queue"),
                "text.append",
                false,
                queueable,
            ),
        ];
        if !local {
            rows.push((
                SheetRow::Playlists,
                t("Добавить в плейлист", "Add to playlist"),
                "plus.circle",
                false,
                connected,
            ));
            if let Some(playlist) = self.removable_playlist(track) {
                rows.push((
                    SheetRow::Action(track_menu::Action::RemoveFromPlaylist(playlist)),
                    t("Удалить из плейлиста", "Remove from playlist"),
                    "minus.circle",
                    true,
                    connected,
                ));
            }
            let disliked = self.disliked.contains(&track.key());
            rows.push((
                SheetRow::Action(track_menu::Action::ToggleDislike),
                if disliked {
                    t("Убрать из «Не нравится»", "Remove dislike")
                } else {
                    t("Не нравится", "Dislike")
                },
                if disliked {
                    "hand.thumbsdown.fill"
                } else {
                    "hand.thumbsdown"
                },
                false,
                connected && self.dislike_request.is_none() && track.unavailable != Some(true),
            ));
            rows.push((
                SheetRow::Action(track_menu::Action::TrackMix),
                t("Микс по треку", "Go to track mix"),
                "dot.radiowaves.left.and.right",
                false,
                connected,
            ));
        }
        rows.push((
            match artists.as_slice() {
                [artist] => SheetRow::Action(track_menu::Action::Artist(artist.clone())),
                _ => SheetRow::Artists,
            },
            t("К исполнителю", "Go to artist"),
            "music.mic",
            false,
            !artists.is_empty(),
        ));
        if !local {
            rows.push((
                SheetRow::Action(track_menu::Action::Album),
                t("К альбому", "Go to album"),
                "square.stack",
                false,
                true,
            ));
            rows.push((
                SheetRow::Action(track_menu::Action::Download),
                t("Скачать", "Download"),
                "arrow.down.circle",
                false,
                connected && track.unavailable != Some(true) && !self.downloading(track.key()),
            ));
            rows.push((
                SheetRow::Action(track_menu::Action::CopyLink),
                t("Копировать ссылку", "Copy link"),
                "link",
                false,
                true,
            ));
        }
        let items = rows
            .iter()
            .map(|(_, title, symbol, destructive, enabled)| {
                ((*title).to_owned(), *symbol, *destructive, *enabled)
            })
            .collect();
        crate::diagnostics::event("ui", "track sheet");
        let rows = SheetRows::Track(
            track.clone(),
            rows.into_iter().map(|(row, ..)| row).collect(),
        );
        self.request_sheet(ctx, track, items, rows);
    }

    /// The account's own playlists, to add the track to one.
    fn open_playlists_sheet(&mut self, ctx: &egui::Context, track: &Track) {
        let language = self.language;
        if !self.playlists_requested {
            self.handle_track_action(
                ctx,
                TrackAction::Menu(track.clone(), track_menu::Action::RefreshPlaylists),
            );
        }
        let playlists = self.editable_playlists.clone();
        let loading = self.playlist_request.is_some() || !self.playlists_requested;
        let mut items: Vec<OwnedItem> = playlists
            .iter()
            .map(|playlist| {
                (
                    playlist.title.clone(),
                    "music.note.list",
                    false,
                    self.playlist_add_request.is_none(),
                )
            })
            .collect();
        if items.is_empty() {
            items.push((
                if loading {
                    language.text("Загружаем плейлисты…", "Loading playlists…")
                } else {
                    language.text("Нет своих плейлистов", "No playlists of your own")
                }
                .to_owned(),
                "music.note.list",
                false,
                false,
            ));
        }
        crate::diagnostics::event("ui", "playlists sheet");
        self.request_sheet(
            ctx,
            track,
            items,
            SheetRows::Playlists(track.clone(), playlists),
        );
    }

    fn open_artists_sheet(&mut self, ctx: &egui::Context, track: &Track) {
        let artists = track_menu::artists(track);
        let items = artists
            .iter()
            .map(|artist| (artist.name.clone(), "music.mic", false, true))
            .collect();
        self.request_sheet(
            ctx,
            track,
            items,
            SheetRows::Artists(track.clone(), artists),
        );
    }

    /// Runs the row picked in the sheet that just closed.
    fn take_sheet_pick(&mut self, ctx: &egui::Context) {
        let Some(index) = PICKED.take() else {
            return;
        };
        let Some(rows) = SHEET.take() else {
            return;
        };
        let action = match rows {
            SheetRows::Track(track, rows) => match rows.get(index) {
                Some(SheetRow::Action(action)) => Some((track, action.clone())),
                Some(SheetRow::Playlists) => {
                    self.open_playlists_sheet(ctx, &track);
                    None
                }
                Some(SheetRow::Artists) => {
                    self.open_artists_sheet(ctx, &track);
                    None
                }
                None => None,
            },
            SheetRows::Playlists(track, playlists) => playlists
                .get(index)
                .map(|playlist| (track, track_menu::Action::AddToPlaylist(playlist.clone()))),
            SheetRows::Artists(track, artists) => artists
                .get(index)
                .map(|artist| (track, track_menu::Action::Artist(artist.clone()))),
        };
        let Some((track, action)) = action else {
            return;
        };
        // Going to a page lowers the player over it.
        if matches!(
            action,
            track_menu::Action::Artist(_) | track_menu::Action::Album
        ) {
            close();
        }
        self.handle_track_action(ctx, TrackAction::Menu(track, action));
    }
}
