//! Icons that move once when they are pressed and end looking as they began:
//! how far along one is. Pressed again on the way, it goes on from where it is,
//! so quick presses run into each other.
use eframe::egui::{self, Context, Id};

#[derive(Clone, Copy, Debug)]
struct Lap {
    /// Laps gone by; between two of them on the way.
    at: f32,
    from: f32,
    goal: f32,
    progress: f32,
    tick: f64,
    frame: u64,
    /// What the icon stood for.
    value: u8,
}

/// How long a lap takes, in seconds, and how it slows down.
pub type Pace = (f32, fn(f32) -> f32);

/// How much of a lap is behind, 0 at rest. A lap begins
/// when `begin` says so of the icon's last value.
fn advance(
    ctx: &Context,
    id: Id,
    (seconds, ease): Pace,
    value: u8,
    begin: impl FnOnce(u8) -> bool,
) -> f32 {
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let id = id.with("lap");
    let mut lap = ctx
        .data_mut(|data| data.get_temp::<Lap>(id))
        // Not on screen a frame ago: nothing is on its way.
        .filter(|lap| frame <= lap.frame + 1)
        .unwrap_or(Lap {
            at: 0.0,
            from: 0.0,
            goal: 0.0,
            progress: 1.0,
            tick: now,
            frame,
            value,
        });
    if lap.progress < 1.0 {
        lap.progress += (now - lap.tick).max(0.0) as f32 / seconds;
        lap.at = egui::lerp(lap.from..=lap.goal, ease(lap.progress.min(1.0)));
    }
    if lap.progress >= 1.0 {
        (lap.at, lap.goal) = (0.0, 0.0);
    }
    if begin(lap.value) {
        // Only the part of the lap matters. At most one more waits, however
        // quick the presses are, or the icon would only flicker.
        lap.at = lap.at.fract();
        lap.from = lap.at;
        lap.goal = if lap.at > 0.0 { 2.0 } else { 1.0 };
        lap.progress = 0.0;
    }
    (lap.tick, lap.frame, lap.value) = (now, frame, value);
    ctx.data_mut(|data| data.insert_temp(id, lap));
    if lap.progress < 1.0 {
        ctx.request_repaint();
    }
    lap.at.fract()
}

/// A lap for every press.
pub fn on_press(ctx: &Context, id: Id, pace: Pace, pressed: bool) -> f32 {
    advance(ctx, id, pace, 0, |_| pressed)
}

/// A lap every time `value` changes, whatever changed it.
pub fn on_change(ctx: &Context, id: Id, pace: Pace, value: u8) -> f32 {
    advance(ctx, id, pace, value, |last| last != value)
}
