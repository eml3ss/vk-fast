//! The sound quality chosen in the settings and the formats VK keeps a track
//! in. A track lacks some of them: FLAC is there for a part of the official
//! releases only, so each quality names what to take instead.
use serde::{Deserialize, Serialize};
#[cfg(not(any(test, feature = "testing")))]
use std::sync::atomic::{AtomicU8, Ordering};

/// A file VK serves for a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// Lossless, 16 or 24 bits.
    Flac,
    /// Up to 320 kbit/s; also whatever VK's older link plays.
    Mp3,
    /// About 256 kbit/s.
    Aac,
    /// About 128 kbit/s.
    AacLow,
}

impl Format {
    /// Its `type` in VK's `audio_streams`.
    pub fn vk_name(self) -> &'static str {
        match self {
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
            Self::Aac => "aac",
            Self::AacLow => "aac_low",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Lossless,
    High,
    /// Close to it by ear, with a little less traffic.
    #[default]
    Medium,
    /// Less traffic.
    Low,
}

impl Quality {
    /// All of them, the best first, as they are declared.
    pub const ALL: [Self; 4] = [Self::Lossless, Self::High, Self::Medium, Self::Low];

    /// The formats to ask VK for, the wanted one first.
    pub fn formats(self) -> [Format; 4] {
        use Format::*;
        match self {
            Self::Lossless => [Flac, Mp3, Aac, AacLow],
            Self::High => [Mp3, Aac, AacLow, Flac],
            Self::Medium => [Aac, Mp3, AacLow, Flac],
            Self::Low => [AacLow, Aac, Mp3, Flac],
        }
    }

    /// The formats that, once stored whole, play without asking VK for a
    /// better one: the wanted one and all above it, as they cost no traffic.
    pub fn stored(self) -> &'static [Format] {
        use Format::*;
        match self {
            Self::Lossless => &[Flac],
            Self::High => &[Flac, Mp3],
            Self::Medium => &[Flac, Mp3, Aac],
            Self::Low => &[Flac, Mp3, Aac, AacLow],
        }
    }

    /// The quality to save files in: the lower ones are there to spare traffic
    /// while listening, not to keep, and VK's AAC has no names or cover.
    pub fn saved(self) -> Self {
        match self {
            Self::Lossless => Self::Lossless,
            Self::High | Self::Medium | Self::Low => Self::High,
        }
    }
}

#[cfg(not(any(test, feature = "testing")))]
static CURRENT: AtomicU8 = AtomicU8::new(Quality::Medium as u8);

// Tests run in parallel on separate threads, each with its own choice.
#[cfg(any(test, feature = "testing"))]
thread_local! {
    static CURRENT: std::cell::Cell<Quality> = const { std::cell::Cell::new(Quality::Medium) };
}

/// Takes the quality chosen in the settings.
pub fn set(quality: Quality) {
    #[cfg(not(any(test, feature = "testing")))]
    CURRENT.store(quality as u8, Ordering::Relaxed);
    #[cfg(any(test, feature = "testing"))]
    CURRENT.set(quality);
}

/// The quality tracks play in now.
pub fn current() -> Quality {
    #[cfg(not(any(test, feature = "testing")))]
    return Quality::ALL[usize::from(CURRENT.load(Ordering::Relaxed))];
    #[cfg(any(test, feature = "testing"))]
    CURRENT.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_quality_falls_back_to_all_formats_and_plays_better_stored_ones() {
        for (index, quality) in Quality::ALL.into_iter().enumerate() {
            // `current` finds it by this number.
            assert_eq!(quality as usize, index);
            let formats = quality.formats();
            for format in [Format::Flac, Format::Mp3, Format::Aac, Format::AacLow] {
                assert!(formats.contains(&format), "{quality:?} lacks {format:?}");
            }
            assert!(quality.stored().contains(&formats[0]));
            set(quality);
            assert_eq!(current(), quality);
        }
        assert_eq!(Quality::Lossless.stored(), [Format::Flac]);
        assert!(!Quality::High.stored().contains(&Format::AacLow));
        assert!(!Quality::Medium.stored().contains(&Format::AacLow));
        for lower in [Quality::Medium, Quality::Low] {
            assert_eq!(lower.saved(), Quality::High);
        }
    }
}
