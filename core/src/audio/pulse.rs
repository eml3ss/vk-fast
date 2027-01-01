//! How the music that sounds now moves, for a picture to move with it: its
//! bass and its loudness against what the track has had lately. It is read
//! from the decoded audio by whoever draws, and costs nothing otherwise.

/// Below this it is the low end of the music.
const BASS_HERTZ: f32 = 140.0;
/// What came before is forgotten this slowly.
const MEMORY_SECONDS: f32 = 6.0;
/// Quieter than this is silence, not music to be made large.
const FLOOR: f32 = 0.02;

/// The effective values of a short piece of sound.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
    pub bass: f32,
    pub whole: f32,
}

impl Levels {
    /// Of `samples`, already mixed into one channel; `None` for none.
    pub fn of(samples: impl Iterator<Item = f32>, sample_rate: u32) -> Option<Self> {
        let step = 1.0 - (-std::f32::consts::TAU * BASS_HERTZ / sample_rate.max(1) as f32).exp();
        let (mut low, mut lower) = (0.0, 0.0);
        let (mut bass, mut whole, mut count) = (0.0, 0.0, 0);
        for sample in samples {
            if count == 0 {
                (low, lower) = (sample, sample);
            }
            low += (sample - low) * step;
            lower += (low - lower) * step;
            bass += lower * lower;
            whole += sample * sample;
            count += 1;
        }
        let mean = |sum: f32| (sum / count as f32).sqrt();
        (count > 0).then(|| Self {
            bass: mean(bass),
            whole: mean(whole),
        })
    }
}

/// From 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Beat {
    /// Jumps with every blow of the bass and sinks after it.
    pub bass: f32,
    /// Follows how loud the music is, slowly.
    pub loud: f32,
}

#[derive(Default)]
pub struct Pulse {
    most: Levels,
    beat: Beat,
}

/// The part of the way to go in `passed` seconds.
fn part(passed: f32, seconds: f32) -> f32 {
    1.0 - (-passed / seconds).exp()
}

impl Pulse {
    /// The beat `passed` seconds after the last one. Without `levels` nothing
    /// sounds, and it comes to rest.
    pub fn step(&mut self, levels: Option<Levels>, passed: f32) -> Beat {
        let passed = if passed.is_finite() {
            passed.clamp(0.0, 0.5)
        } else {
            0.0
        };
        let mut goal = Beat::default();
        if let Some(levels) = levels {
            let left = 1.0 - part(passed, MEMORY_SECONDS);
            self.most.bass = levels.bass.max(self.most.bass * left).max(FLOOR);
            self.most.whole = levels.whole.max(self.most.whole * left).max(FLOOR);
            // Only what stands out of the bass is a blow.
            let out = ((levels.bass / self.most.bass - 0.35) / 0.65).max(0.0);
            goal.bass = out * out;
            goal.loud = levels.whole / self.most.whole;
        }
        let pace = if goal.bass > self.beat.bass {
            0.03
        } else {
            0.22
        };
        self.beat.bass += (goal.bass - self.beat.bass) * part(passed, pace);
        self.beat.loud += (goal.loud - self.beat.loud) * part(passed, 0.6);
        self.beat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hertz: f32, size: f32) -> impl Iterator<Item = f32> {
        let step = std::f32::consts::TAU * hertz / 44_100.0;
        (0..4_096).map(move |index| (index as f32 * step).sin() * size)
    }

    #[test]
    fn bass_is_told_from_the_rest() {
        let low = Levels::of(tone(55.0, 0.5), 44_100).unwrap();
        let high = Levels::of(tone(3_000.0, 0.5), 44_100).unwrap();
        assert!((low.whole - 0.35).abs() < 0.03 && (high.whole - 0.35).abs() < 0.03);
        assert!(low.bass > 0.25, "{low:?}");
        assert!(high.bass < 0.01, "{high:?}");
        assert_eq!(Levels::of(std::iter::empty(), 44_100), None);
    }

    #[test]
    fn a_blow_jumps_and_sinks_as_far_for_a_quiet_track_as_for_a_loud_one() {
        for size in [0.05, 0.5] {
            let mut pulse = Pulse::default();
            let frame = 1.0 / 60.0;
            let quiet = Levels {
                bass: size * 0.2,
                whole: size,
            };
            let blow = Levels {
                bass: size,
                whole: size,
            };
            let (mut high, mut low) = (0.0_f32, 1.0_f32);
            for index in 0..240 {
                let hit = index % 30 < 5;
                let beat = pulse.step(Some(if hit { blow } else { quiet }), frame);
                assert!((0.0..=1.0).contains(&beat.bass) && (0.0..=1.0).contains(&beat.loud));
                if index > 120 {
                    high = high.max(beat.bass);
                    low = low.min(beat.bass);
                }
            }
            assert!(high > 0.85 && low < 0.25, "{size}: {low}..{high}");
            // The music has stopped.
            for _ in 0..240 {
                pulse.step(None, frame);
            }
            let rest = pulse.step(None, frame);
            assert!(rest.bass < 0.01 && rest.loud < 0.01);
        }
    }

    #[test]
    fn near_silence_does_not_shake() {
        let mut pulse = Pulse::default();
        let hiss = Levels {
            bass: 0.002,
            whole: 0.002,
        };
        for _ in 0..60 {
            assert_eq!(pulse.step(Some(hiss), 0.016).bass, 0.0);
        }
        assert!(pulse.step(Some(hiss), f32::NAN).bass.is_finite());
    }
}
