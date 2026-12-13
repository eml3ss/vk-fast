//! The physics of iOS scrolling, with UIKit's numbers (`ios_scroll`).

/// `UIScrollView.DecelerationRate.normal`: the share of the speed kept
/// every millisecond of a glide.
const DECELERATION: f32 = 0.998;
/// UIKit's rubber band: how much of the finger's pull past an end shows.
const RUBBER: f32 = 0.55;
/// The spring that brings a list back from past an end (Flutter's iOS
/// bounce): stiffness and damping per unit of mass.
const STIFFNESS: f32 = 200.0;
const DAMPING: f32 = 31.1;
/// Slower than this (points per second) a glide stops.
const STOP: f32 = 10.0;
/// The finger's speed is measured over this last part of the drag.
pub const SPEED_WINDOW: f64 = 0.08;
/// The step of the glide and spring simulation, in seconds.
const STEP: f32 = 1.0 / 480.0;

/// A list's scroll and speed.
#[derive(Clone, Copy, Debug)]
pub struct Moving {
    /// The scroll, past either end while the list is pulled or bouncing.
    pub offset: f32,
    /// Points per second, in the direction of the scroll.
    pub speed: f32,
}

/// The finger's speed (points per second, down positive) over its last
/// moments; zero if it stopped before letting go.
pub fn finger_speed(samples: &[(f64, f32)], now: f64, y: f32) -> f32 {
    let Some(&(then, from)) = samples.iter().find(|(time, _)| now - time <= SPEED_WINDOW) else {
        return 0.0;
    };
    let span = (now - then) as f32;
    if span < 0.005 {
        return 0.0;
    }
    (y - from) / span
}

/// UIKit's rubber band: `pulled` past an end shows as this much, never more
/// than the list's height `size`.
fn band(pulled: f32, size: f32) -> f32 {
    let size = size.max(1.0);
    (1.0 - 1.0 / (pulled * RUBBER / size + 1.0)) * size
}

/// The inverse of [`band`].
fn unband(shown: f32, size: f32) -> f32 {
    let size = size.max(1.0);
    let shown = shown.min(size * 0.999);
    (1.0 / (1.0 - shown / size) - 1.0) * size / RUBBER
}

/// The scroll shown for the finger's scroll `raw`.
pub fn stretch(raw: f32, max: f32, size: f32) -> f32 {
    if raw < 0.0 {
        -band(-raw, size)
    } else if raw > max {
        max + band(raw - max, size)
    } else {
        raw
    }
}

/// The finger's scroll for a shown scroll (the inverse of [`stretch`]).
pub fn unstretch(offset: f32, max: f32, size: f32) -> f32 {
    if offset < 0.0 {
        -unband(-offset, size)
    } else if offset > max {
        max + unband(offset - max, size)
    } else {
        offset
    }
}

/// Moves a let-go list on by `dt` seconds: within its ends it slows down as
/// `UIScrollView` does, past one a spring brings it back.
pub fn glide(motion: &mut Moving, max: f32, dt: f32) {
    let mut left = dt;
    while left > 0.0 && (motion.speed != 0.0 || !(0.0..=max).contains(&motion.offset)) {
        let step = left.min(STEP);
        left -= step;
        let edge = if motion.offset < 0.0 {
            Some(0.0)
        } else if motion.offset > max {
            Some(max)
        } else {
            None
        };
        match edge {
            None => {
                motion.speed *= DECELERATION.powf(step * 1000.0);
                motion.offset += motion.speed * step;
            }
            Some(edge) => {
                let before = motion.offset - edge;
                let pull = -STIFFNESS * before - DAMPING * motion.speed;
                motion.speed += pull * step;
                motion.offset += motion.speed * step;
                let after = motion.offset - edge;
                let back = before.signum() != after.signum();
                if back || (after.abs() < 0.5 && motion.speed.abs() < STOP) {
                    motion.offset = edge;
                    motion.speed = 0.0;
                }
            }
        }
        if (0.0..=max).contains(&motion.offset) && motion.speed.abs() < STOP {
            motion.speed = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rubber_band_is_undone_exactly() {
        for pulled in [0.0, 10.0, 120.0, 900.0] {
            let shown = band(pulled, 600.0);
            assert!(shown < 600.0);
            assert!((unband(shown, 600.0) - pulled).abs() < 0.05);
        }
        assert!((unstretch(stretch(-80.0, 1000.0, 600.0), 1000.0, 600.0) + 80.0).abs() < 0.05);
    }

    #[test]
    fn a_glide_slows_down_and_stops_within_the_list() {
        let mut motion = Moving {
            offset: 100.0,
            speed: 2000.0,
        };
        for _ in 0..600 {
            glide(&mut motion, 100_000.0, 1.0 / 120.0);
        }
        assert_eq!(motion.speed, 0.0);
        // UIKit's glide: about speed / ln(1 / 0.998) / 1000 points.
        let expected = 100.0 + 2000.0 / (1000.0 * (1.0f32 / DECELERATION).ln());
        assert!((motion.offset - expected).abs() < 15.0, "{}", motion.offset);
    }

    #[test]
    fn a_list_past_its_end_springs_back_without_crossing_it() {
        let mut motion = Moving {
            offset: -60.0,
            speed: 0.0,
        };
        let mut lowest = motion.offset;
        for _ in 0..240 {
            glide(&mut motion, 500.0, 1.0 / 120.0);
            lowest = lowest.min(motion.offset);
            assert!(motion.offset <= 0.0);
        }
        assert_eq!((motion.offset, motion.speed), (0.0, 0.0));
        assert!(lowest >= -60.0);

        // Flung into the end, it goes past it a little and comes back.
        let mut motion = Moving {
            offset: 490.0,
            speed: 3000.0,
        };
        let mut furthest: f32 = 0.0;
        for _ in 0..240 {
            glide(&mut motion, 500.0, 1.0 / 120.0);
            furthest = furthest.max(motion.offset);
        }
        assert!(furthest > 500.0 && furthest < 650.0, "{furthest}");
        assert_eq!((motion.offset, motion.speed), (500.0, 0.0));
    }

    #[test]
    fn the_finger_speed_is_measured_over_its_last_moments() {
        let samples = [(0.0, 0.0), (0.9, 0.0), (0.95, 50.0), (1.0, 100.0)];
        assert!((finger_speed(&samples, 1.0, 100.0) - 1000.0).abs() < 1.0);
        // Held still before letting go: no glide.
        let samples = [(0.8, 100.0), (0.95, 100.0), (1.0, 100.0)];
        assert_eq!(finger_speed(&samples, 1.0, 100.0), 0.0);
    }
}
