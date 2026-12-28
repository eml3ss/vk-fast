//! The right panel: the queue, the lyrics, or the queue above the lyrics.
//!
//! One edge divides them. With both open it stands where the user dragged
//! it; with one it stands past the other's end of the panel. Opening or
//! closing either moves the edge there: the one that comes or goes slides
//! with it at its full height, the one that stays grows or shrinks. Asked
//! elsewhere mid-way, the edge heads there from where it is.
use super::*;
use eframe::egui::emath::{GuiRounding as _, easing};

#[cfg(test)]
mod tests;

/// How long the edge takes to its new place, in seconds.
const SECONDS: f32 = 0.35;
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

/// The edge between the queue and the lyrics below it.
#[derive(Default)]
pub(super) struct Edge {
    /// What the panel shows once the edge is in place.
    shown: Shown,
    /// Where the edge set off from, while it moves.
    from: Option<f32>,
    progress: f32,
    tick: f64,
    /// Where it was drawn last: 0 past the top of the panel (the lyrics
    /// alone), 1 past its bottom (the queue alone).
    at: f32,
    /// The frame it was last drawn in.
    frame: Option<u64>,
}

impl Edge {
    /// The panel was drawn in this frame or the one before.
    fn on_screen(&self, ctx: &egui::Context) -> bool {
        let frame = ctx.cumulative_frame_nr();
        self.frame
            .is_some_and(|drawn| drawn == frame || drawn + 1 == frame)
    }

    /// The lyrics are in the panel right now, even if on their way out.
    pub(super) fn shows_lyrics(&self, ctx: &egui::Context) -> bool {
        self.on_screen(ctx) && self.at < 1.0
    }

    /// Where the edge is this frame on its way to `shown`, which is at
    /// `target`.
    fn advance(&mut self, ctx: &egui::Context, shown: Shown, target: f32) -> f32 {
        let now = ctx.input(|input| input.time);
        if !self.on_screen(ctx) {
            // The panel just opened: everything is in its place.
            self.from = None;
        } else if self.shown != shown {
            // The frame of the change does not move.
            self.from = Some(self.at);
            self.progress = 0.0;
        } else if self.from.is_some() {
            self.progress += (now - self.tick).max(0.0) as f32 / SECONDS;
        }
        self.shown = shown;
        self.tick = now;
        self.frame = Some(ctx.cumulative_frame_nr());
        self.at = match self.from {
            Some(from) if self.progress < 1.0 => {
                ctx.request_repaint();
                egui::lerp(from..=target, easing::cubic_out(self.progress))
            }
            _ => {
                self.from = None;
                target
            }
        };
        self.at
    }
}

/// Where the queue and the lyrics go inside the panel's `full` rect with
/// the edge between them at `at` ([`Edge::at`]), `split` being its place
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

impl MusicApp {
    pub(super) fn right_panel(&mut self, ui: &mut egui::Ui) {
        let lyrics = self.lyrics.active && self.lyrics.open;
        let shown = match (self.queue_ui.open, lyrics) {
            (true, true) => Shown::Both,
            (true, false) => Shown::Queue,
            (false, true) => Shown::Lyrics,
            // Closing: the panel slides away with what it shows.
            (false, false) => self.right_edge.shown,
        };
        // The edge of the panel only resizes: a drag or double click must
        // not close it.
        let mut open = self.queue_ui.open || lyrics;
        let mut close_queue = false;
        let mut action = None;
        // A collapsed panel draws no card.
        self.lyrics.view.artwork = None;
        let panel = self
            .right_side_panel(ui)
            .show_collapsible(ui, &mut open, |ui| {
                (close_queue, action) = self.queue_and_lyrics(ui, shown);
            });
        // On its way out under the opening queue, the card is no home for
        // the cover to fly back to.
        if !self.queue_ui.open
            && let Some(artwork) = self.lyrics.view.artwork
        {
            self.cover_flight.saw_panel(ui.ctx(), artwork);
        }
        self.queue_ui.open &= !close_queue;
        if let Some(panel) = panel {
            self.remember_panel_width(
                ui.ctx(),
                1,
                super::RIGHT_PANEL_ID,
                panel.response.rect.width(),
            );
        }
        if let Some(action) = action {
            self.handle_lyrics_action(ui.ctx(), action);
        }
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
        let low = (MIN_PART / full.height().max(1.0)).min(0.5);
        let split = if self.queue_ui.split > 0.0 {
            self.queue_ui.split
        } else {
            0.5
        };
        let split = full.top() + full.height() * split.clamp(low, 1.0 - low);
        // Its last step still changes their heights.
        let mut moving = self.right_edge.from.is_some();
        let at = self.right_edge.advance(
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
        moving |= self.right_edge.from.is_some();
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
        ui.allocate_rect(full, Sense::hover());
        (close_queue, action)
    }
}
