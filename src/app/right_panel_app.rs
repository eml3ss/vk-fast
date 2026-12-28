//! The right panel: the queue, the lyrics, or the queue above the lyrics.
//!
//! Opened or closed, it slides over the window's right edge and the page
//! beside it makes room, frame by frame.
//!
//! Inside, one edge divides the queue and the lyrics. With both open it
//! stands where the user dragged it; with one it stands past the other's end
//! of the panel. Opening or closing either moves the edge there: the one
//! that comes or goes slides with it at its full height, the one that stays
//! grows or shrinks. Asked elsewhere mid-way, the panel and the edge head
//! there from where they are.
use super::*;
use crate::ui::flow::{self, Motion};
use eframe::egui::emath::GuiRounding as _;

#[cfg(test)]
pub(super) mod tests;

/// The least height the divider leaves to either of the two.
const MIN_PART: f32 = 140.0;
/// Half the room between the queue and the lyrics.
const HALF_GAP: f32 = 8.0;

/// What the right panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shown {
    #[default]
    Queue,
    Both,
    Lyrics,
}

#[derive(Default)]
pub(super) struct State {
    /// How far the open panel has slid in: 0 not at all, 1 in its place.
    slide: Motion<bool>,
    /// The edge between the queue and the lyrics below it: 0 past the top of
    /// the panel (the lyrics alone), 1 past its bottom (the queue alone).
    edge: Motion<Shown>,
}

impl State {
    /// The lyrics are in the panel right now, even if on their way out.
    pub(super) fn shows_lyrics(&self, ctx: &egui::Context) -> bool {
        self.edge.on_screen(ctx) && self.edge.at < 1.0
    }
}

/// Where the queue and the lyrics go inside the panel's `full` rect with
/// the edge between them at `at` ([`State::edge`]), `split` being its place
/// when both are open.
struct Places {
    edge: f32,
    queue: egui::Rect,
    lyrics: egui::Rect,
    /// How far each has come into the panel: 0 not at all, 1 fully.
    queue_in: f32,
    lyrics_in: f32,
}

impl Places {
    fn new(full: egui::Rect, split: f32, at: f32, pixels_per_point: f32) -> Self {
        let first = full.top() - HALF_GAP;
        let last = full.bottom() + HALF_GAP;
        let edge = egui::lerp(first..=last, at).round_to_pixels(pixels_per_point);
        let split = split.round_to_pixels(pixels_per_point);
        // Past the split one of them slides: it keeps the height it has
        // there and only its place follows the edge.
        let queue = egui::Rect::from_x_y_ranges(
            full.x_range(),
            full.top() + (edge - split).min(0.0)..=edge - HALF_GAP,
        );
        let lyrics = egui::Rect::from_x_y_ranges(
            full.x_range(),
            edge + HALF_GAP..=full.bottom() + (edge - split).max(0.0),
        );
        Self {
            edge,
            queue,
            lyrics,
            queue_in: ((edge - first) / (split - first).max(1.0)).clamp(0.0, 1.0),
            lyrics_in: ((last - edge) / (last - split).max(1.0)).clamp(0.0, 1.0),
        }
    }
}

/// The widest the panel may be in `room`, leaving the page
/// `MIN_CONTENT_WIDTH`.
fn widest(room: f32) -> f32 {
    (room - super::MIN_CONTENT_WIDTH)
        .clamp(super::RIGHT_PANEL_WIDTHS.0, super::RIGHT_PANEL_WIDTHS.1)
}

/// The panel's card.
fn card_frame() -> Frame {
    Frame::new()
        .fill(theme::panel())
        .stroke(theme::panel_line().unwrap_or(egui::Stroke::NONE))
        .inner_margin(12)
        // The page keeps its own 8 px on the right, so the gap to this card
        // matches the page's gap to the left sidebar.
        .outer_margin(egui::Margin {
            left: 0,
            right: 8,
            top: 6,
            bottom: 6,
        })
        .corner_radius(14)
}

impl MusicApp {
    pub(super) fn right_panel(&mut self, ui: &mut egui::Ui) {
        let lyrics = self.lyrics.active && self.lyrics.open;
        let shown = match (self.queue_ui.open, lyrics) {
            (true, true) => Shown::Both,
            (true, false) => Shown::Queue,
            (false, true) => Shown::Lyrics,
            // Closing: the panel slides away with what it shows.
            (false, false) => self.right_motion.edge.goal,
        };
        let open = self.queue_ui.open || lyrics;
        let visible = self
            .right_motion
            .slide
            .advance(ui.ctx(), open, if open { 1.0 } else { 0.0 });
        // A closed panel draws no card.
        self.lyrics.view.artwork = None;
        if visible <= 0.0 {
            // The page's widgets keep their ids.
            ui.skip_ahead_auto_ids(1);
            return;
        }
        let (close_queue, action) = if visible < 1.0 {
            self.sliding_panel(ui, visible, shown)
        } else {
            let panel = self
                .right_side_panel(ui)
                .show(ui, |ui| self.queue_and_lyrics(ui, shown));
            self.remember_panel_width(
                ui.ctx(),
                1,
                super::RIGHT_PANEL_ID,
                panel.response.rect.width(),
            );
            panel.inner
        };
        // On its way out under the opening queue, the card is no home for
        // the cover to fly back to.
        if !self.queue_ui.open
            && let Some(artwork) = self.lyrics.view.artwork
        {
            self.cover_flight.saw_panel(ui.ctx(), artwork);
        }
        self.queue_ui.open &= !close_queue;
        if let Some(action) = action {
            self.handle_lyrics_action(ui.ctx(), action);
        }
    }

    /// The right lyrics/queue panel: resizable from its left edge, keeping
    /// the central page at least `MIN_CONTENT_WIDTH` wide.
    fn right_side_panel(&self, ui: &egui::Ui) -> egui::Panel {
        Self::seed_panel_width(ui.ctx(), RIGHT_PANEL_ID, self.panel_widths[1]);
        egui::Panel::right(RIGHT_PANEL_ID)
            // Neither a drag nor a double click on the edge closes the panel;
            // its own close button does.
            .resizable(true)
            .default_size(self.panel_widths[1])
            .size_range(RIGHT_PANEL_WIDTHS.0..=self.widest_now(ui.available_width()))
            .show_separator_line(false)
            .frame(card_frame())
    }

    /// The widest the panel may be in `room`. Beside the left sidebar on its
    /// way it gives way evenly, in step with it, not all at once when the page
    /// has no more to give.
    fn widest_now(&self, room: f32) -> f32 {
        match self.left_motion.rooms() {
            Some((folded, full, share)) => {
                egui::lerp(self.placed_width(folded)..=self.placed_width(full), share)
                    .max(super::RIGHT_PANEL_WIDTHS.0)
            }
            None => widest(room),
        }
    }

    /// The width of the panel in its place, in a window with this much `room`
    /// beside the left sidebar.
    fn placed_width(&self, room: f32) -> f32 {
        self.panel_widths[1]
            .clamp(super::RIGHT_PANEL_WIDTHS.0, widest(room))
            .min(room)
    }

    /// The same with as much of the panel as is there now, none if closed.
    pub(super) fn right_panel_width(&self, room: f32) -> f32 {
        self.right_motion.slide.at * self.placed_width(room)
    }

    /// The panel with `visible` of its width in the window: the page gets
    /// the rest of the room, as it would beside a panel that narrow.
    fn sliding_panel(
        &mut self,
        ui: &mut egui::Ui,
        visible: f32,
        shown: Shown,
    ) -> (bool, Option<crate::ui::lyrics_ui::Action>) {
        let room = ui.available_rect_before_wrap();
        let width = self.panel_widths[1]
            .clamp(super::RIGHT_PANEL_WIDTHS.0, self.widest_now(room.width()))
            .min(room.width());
        // Rounded as egui rounds a panel in its place.
        let place = room.with_min_x(room.right() - width).round_ui();
        let whole = place.width();
        let place = place
            .translate(egui::vec2((1.0 - visible) * width, 0.0))
            .round_ui();
        let panel = egui::Panel::right("sliding-right-panel")
            .exact_size(place.intersect(room).width().max(0.0))
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE)
            .show(ui, |ui| {
                let mut panel = ui.new_child(egui::UiBuilder::new().max_rect(place));
                card_frame()
                    .show(&mut panel, |ui| self.queue_and_lyrics(ui, shown))
                    .inner
            });
        flow::page_slides(ui.ctx(), panel.response.rect.width(), whole);
        panel.inner
    }

    /// Whether the queue's close button was clicked, and what was asked of
    /// the lyrics.
    fn queue_and_lyrics(
        &mut self,
        ui: &mut egui::Ui,
        shown: Shown,
    ) -> (bool, Option<crate::ui::lyrics_ui::Action>) {
        let clip = ui.clip_rect();
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        // The same widgets whether the panel slides or stands.
        let ui = &mut ui.new_child(
            egui::UiBuilder::new()
                .id(egui::Id::new("right-panel-contents"))
                .max_rect(full),
        );
        let low = (MIN_PART / full.height().max(1.0)).min(0.5);
        let split = if self.queue_ui.split > 0.0 {
            self.queue_ui.split
        } else {
            0.5
        };
        let split = full.top() + full.height() * split.clamp(low, 1.0 - low);
        // Its last step still changes their heights.
        let mut moving = self.right_motion.edge.moving();
        let at = self.right_motion.edge.advance(
            ui.ctx(),
            shown,
            match shown {
                Shown::Queue => 1.0,
                Shown::Both => {
                    (split - full.top() + HALF_GAP) / (full.height() + 2.0 * HALF_GAP).max(1.0)
                }
                Shown::Lyrics => 0.0,
            },
        );
        moving |= self.right_motion.edge.moving();
        let places = Places::new(full, split, at, ui.pixels_per_point());
        // What slides in shows from the very edge of the panel's card.
        let card = clip.intersect(full.expand2(egui::vec2(0.0, 12.0)));
        let mut close_queue = false;
        if places.queue_in > 0.0 {
            // Not a scope: a part of it past the panel must not stretch it.
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("queue-above-lyrics")
                    .max_rect(places.queue),
            );
            child.set_clip_rect(card.intersect(places.queue));
            child.multiply_opacity(places.queue_in);
            close_queue = self.queue_contents(&mut child);
        } else {
            // The lyrics' widgets keep their ids.
            ui.skip_ahead_auto_ids(1);
        }
        if places.queue_in > 0.0 && places.lyrics_in > 0.0 {
            let handle =
                egui::Rect::from_x_y_ranges(full.x_range(), places.edge - 6.0..=places.edge + 6.0);
            let id = ui.id().with("queue-lyrics-divider");
            // Dragged only where it stands.
            let response = (!moving).then(|| ui.interact(handle, id, Sense::drag()));
            let held = response
                .as_ref()
                .is_some_and(|response| response.hovered() || response.dragged());
            if held {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            if let Some(response) = response
                && response.dragged()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                self.queue_ui.split =
                    ((pointer.y - full.top()) / full.height().max(1.0)).clamp(low, 1.0 - low);
            }
            let color = if held {
                theme::accent()
            } else {
                ui.visuals().widgets.noninteractive.bg_stroke.color
            };
            ui.painter().with_clip_rect(card).hline(
                full.x_range(),
                places.edge,
                egui::Stroke::new(
                    1.0,
                    color.gamma_multiply(places.queue_in.min(places.lyrics_in)),
                ),
            );
        }
        let mut action = None;
        if places.lyrics_in > 0.0 {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("lyrics-below-queue")
                    .max_rect(places.lyrics),
            );
            child.set_clip_rect(card.intersect(places.lyrics));
            child.multiply_opacity(places.lyrics_in);
            // Above the lyrics alone stands the track; the queue shows it
            // itself.
            let track_card = 1.0 - places.queue_in;
            action = self.lyrics_contents(&mut child, false, track_card, moving, None);
        }
        (close_queue, action)
    }
}
