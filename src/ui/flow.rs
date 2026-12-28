//! Moves from one place to another that can be turned back on the way.
use eframe::egui::{self, Context, emath::easing};

/// How long a move takes, in seconds.
pub const SECONDS: f32 = 0.35;

/// A place on its way to the one its goal has. Sent elsewhere mid-way, it
/// heads there from where it is.
#[derive(Clone, Default)]
pub struct Motion<Goal> {
    pub goal: Goal,
    /// Where it set off from, while it moves.
    from: Option<f32>,
    progress: f32,
    tick: f64,
    pub at: f32,
    /// The frame it was last asked for in.
    frame: Option<u64>,
}

impl<Goal: PartialEq> Motion<Goal> {
    /// It was asked for in this frame or the one before.
    pub fn on_screen(&self, ctx: &Context) -> bool {
        let frame = ctx.cumulative_frame_nr();
        self.frame
            .is_some_and(|drawn| drawn == frame || drawn + 1 == frame)
    }

    pub fn moving(&self) -> bool {
        self.from.is_some()
    }

    /// Where it is this frame on its way to `goal`, which is at `target`.
    pub fn advance(&mut self, ctx: &Context, goal: Goal, target: f32) -> f32 {
        let now = ctx.input(|input| input.time);
        if !self.on_screen(ctx) {
            // Nothing was there to move: it stands in its place.
            self.from = None;
        } else if self.goal != goal {
            // The frame of the change does not move.
            self.from = Some(self.at);
            self.progress = 0.0;
        } else if self.from.is_some() {
            self.progress += (now - self.tick).max(0.0) as f32 / SECONDS;
        }
        self.goal = goal;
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
