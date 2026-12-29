//! The speaker beside the volume slider, moving with the volume: its waves
//! come out of it and go back in one after another, they lean out while it
//! gets louder and in while it gets quieter, and muting draws a cross.
//!
//! All of it moves with the clock and turns around from where it is, however
//! often the volume changes on the way. At rest it is the plain icon.
use crate::ui::icons::Icon;
use eframe::egui::{self, Context, Id, emath::easing};

/// How long a wave takes to come or go, and the cross to be drawn.
const WAVE_SECONDS: f32 = 0.13;
const CROSS_SECONDS: f32 = 0.2;
/// How quickly the leaning follows the volume; larger is quicker.
const FOLLOW: f32 = 20.0;
/// The change in a second that makes the waves lean most of the way, and how
/// far that is, in the icon's 24 units.
const LEAN_SPEED: f32 = 0.6;
const LEAN: f32 = 1.5;
/// The most it moves in a second: muting is a sudden change.
const LEAN_MOVES: f32 = 30.0;
/// A slow frame is worked through in steps this long, so that one part waits
/// for another as at any other frame rate.
const STEP: f32 = 1.0 / 240.0;

/// How the icon is drawn on its way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// How much of the inner and the outer wave is there.
    pub waves: [f32; 2],
    /// How much of the cross is drawn.
    pub cross: f32,
    /// How far the waves are from their places, outwards.
    pub lean: f32,
}

impl Pose {
    pub const MUTED: Self = Self {
        waves: [0.0; 2],
        cross: 1.0,
        lean: 0.0,
    };

    pub fn standing(waves: u8) -> Self {
        Self {
            waves: [1, 2].map(|wave| f32::from(u8::from(waves >= wave))),
            cross: 0.0,
            lean: 0.0,
        }
    }

    fn of(volume: f32) -> Self {
        match Icon::volume(volume) {
            Icon::Volume(waves) => Self::standing(waves),
            _ => Self::MUTED,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Speaker {
    volume: f32,
    /// Where the waves and the cross are, as in a [`Pose`] but not eased.
    waves: [f32; 2],
    cross: f32,
    /// What follows the volume, and how fast it goes: the waves lean by that.
    follows: f32,
    speed: f32,
    lean: f32,
    moving: bool,
    tick: f64,
    frame: u64,
}

impl Speaker {
    fn standing(volume: f32) -> Self {
        let Pose { waves, cross, .. } = Pose::of(volume);
        Self {
            volume,
            waves,
            cross,
            follows: volume,
            speed: 0.0,
            lean: 0.0,
            moving: false,
            tick: 0.0,
            frame: 0,
        }
    }

    fn advance(&mut self, seconds: f32) {
        let mut left = seconds.clamp(0.0, 1.0);
        while left > 0.0 {
            self.step(left.min(STEP));
            left -= STEP;
        }
        let end = Pose::of(self.volume);
        self.moving = self.waves != end.waves
            || self.cross != end.cross
            || (self.follows - self.volume).abs() > 0.002
            || self.speed.abs() > 0.02
            || self.lean.abs() > 0.05;
        if !self.moving {
            self.follows = self.volume;
            self.speed = 0.0;
            self.lean = 0.0;
        }
    }

    fn step(&mut self, seconds: f32) {
        let end = Pose::of(self.volume);
        let go = |part: &mut f32, end: f32, length: f32, may: bool| {
            if may {
                let step = seconds / length;
                *part += (end - *part).clamp(-step, step);
            }
        };
        let ([inner, outer], cross) = (self.waves, self.cross);
        // Louder: the cross goes, then the waves from the speaker outwards.
        // Quieter: the other way around.
        let comes = |part: f32, end: f32| end > part;
        go(
            &mut self.waves[1],
            end.waves[1],
            WAVE_SECONDS,
            !comes(outer, end.waves[1]) || inner >= 0.5,
        );
        go(
            &mut self.waves[0],
            end.waves[0],
            WAVE_SECONDS,
            if comes(inner, end.waves[0]) {
                cross <= 0.5
            } else {
                outer <= 0.5
            },
        );
        go(
            &mut self.cross,
            end.cross,
            CROSS_SECONDS,
            !comes(cross, end.cross) || inner <= 0.4,
        );
        // A spring that never swings past the volume.
        let away = self.follows - self.volume;
        let push = (self.speed + FOLLOW * away) * seconds;
        let fade = (-FOLLOW * seconds).exp();
        self.follows = self.volume + (away + push) * fade;
        self.speed = (self.speed - FOLLOW * push) * fade;
        let lean = (self.speed / LEAN_SPEED).tanh() * LEAN;
        let most = LEAN_MOVES * seconds;
        self.lean += (lean - self.lean).clamp(-most, most);
    }

    fn pose(&self) -> Pose {
        Pose {
            waves: self.waves.map(easing::cubic_in_out),
            cross: self.cross,
            lean: self.lean,
        }
    }
}

/// The speaker at `volume`, on its way there from what the place `id` showed
/// in the frame before. Not drawn then, it stands at once.
pub fn icon(ctx: &Context, id: Id, volume: f32) -> Icon {
    let volume = if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let mut speaker = ctx
        .data(|data| data.get_temp::<Speaker>(id))
        .filter(|speaker| frame <= speaker.frame + 1)
        .unwrap_or_else(|| Speaker::standing(volume));
    if speaker.moving {
        speaker.volume = volume;
        speaker.advance((now - speaker.tick) as f32);
    } else if speaker.volume != volume {
        // It stood for who knows how long: the frame of the change does not
        // move yet.
        speaker.volume = volume;
        speaker.moving = true;
    }
    speaker.tick = now;
    speaker.frame = frame;
    ctx.data_mut(|data| data.insert_temp(id, speaker));
    if speaker.moving {
        ctx.request_repaint();
        Icon::Speaker(speaker.pose())
    } else {
        Icon::volume(volume)
    }
}

/// The part of the cross's first and second line that is drawn: one after
/// the other, as by hand.
pub fn cross_lines(cross: f32) -> [f32; 2] {
    let line = |from: f32| easing::cubic_in_out(((cross - from) / 0.6).clamp(0.0, 1.0));
    [line(0.0), line(0.4)]
}

/// Half of the angle a wave spans, in degrees, and how far from its place it
/// is: it opens on its way out of the speaker.
pub fn wave(pose: Pose, index: usize) -> (f32, f32) {
    let there = pose.waves[index];
    let lean = pose.lean * [0.7, 1.0][index];
    (
        45.0 * egui::lerp(0.5..=1.0, there),
        lean - 2.0 * (1.0 - there),
    )
}

#[cfg(test)]
mod tests;
