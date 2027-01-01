//! Where a moment of a constant-bitrate MP3 lies in its file, so a seek can
//! fetch that place at once instead of every frame before it.
use crate::audio::loudness::{Frame, first_frame, frame};

/// Bytes a frame may lie away from its computed place: encoders spread the
/// padding of 44.1 kHz frames, each in its own phase.
const SLACK: usize = 2;
/// Enough bytes around a landing to check two frames there.
pub(super) const WINDOW: usize = 2 * SLACK + 2 * 1441 + 4;

/// The even grid of a constant-bitrate file's frames.
pub(super) struct Grid {
    /// Where the first frame of sound starts.
    first: u64,
    /// Encoder delay in samples, which plays before zero.
    delay: u32,
    frame: Frame,
}
/// A frame to start at.
pub(super) struct Landing {
    /// Start of the `WINDOW` that holds the frame.
    pub window: u64,
    /// The time the frame plays at.
    pub seconds: f64,
}
impl Grid {
    /// The grid of the file starting with `head`; none for a variable
    /// bitrate or anything but MP3.
    pub fn of(head: &[u8]) -> Option<Self> {
        let tag = match head {
            [b'I', b'D', b'3', _, _, flags, a, b, c, d, ..] => {
                let size = [a, b, c, d]
                    .iter()
                    .fold(0, |size, byte| size << 7 | usize::from(**byte & 0x7f));
                10 + size + if flags & 0x10 != 0 { 10 } else { 0 }
            }
            _ => 0,
        };
        let sound = head.get(tag..)?;
        let start = tag + first_frame(sound)?;
        let opening = frame(&head[start..])?;
        let (first, delay) = match info_delay(&head[start..start + opening.length], &opening) {
            Info::Constant(delay) => (start + opening.length, delay),
            Info::Absent => (start, 0),
            Info::Variable => return None,
        };
        let grid = Self {
            first: first as u64,
            delay,
            frame: frame(head.get(first..)?)?,
        };
        // Every frame at hand must lie on the grid.
        let mut at = first;
        let mut index = 0;
        while at + 4 <= head.len() {
            let next = frame(&head[at..]).filter(|next| grid.fits(next))?;
            if grid.place(index).abs_diff(at as u64) > SLACK as u64 {
                return None;
            }
            at += next.length;
            index += 1;
        }
        Some(grid)
    }
    fn fits(&self, other: &Frame) -> bool {
        other.kind == self.frame.kind && other.bits == self.frame.bits
    }
    fn place(&self, index: u64) -> u64 {
        self.first + index * self.frame.bits as u64 / self.frame.hz as u64
    }
    /// The frame that plays at `seconds`, or the last safe one of a file of
    /// `total` bytes.
    pub fn landing(&self, seconds: f64, total: u64) -> Option<Landing> {
        let (hz, samples) = (self.frame.hz as f64, self.frame.samples as f64);
        let last = (total.checked_sub(self.first)? * self.frame.hz as u64 / self.frame.bits as u64)
            .checked_sub(8)?;
        let index = (((seconds * hz + f64::from(self.delay)) / samples).max(0.0) as u64).min(last);
        Some(Landing {
            window: self.place(index).checked_sub(SLACK as u64)?,
            seconds: (index as f64 * samples - f64::from(self.delay)) / hz,
        })
    }
    /// Where the frame starts in the bytes read at its window; none when the
    /// file is not laid out as computed.
    pub fn locate(&self, window: &[u8]) -> Option<usize> {
        (0..=2 * SLACK).find(|&start| {
            window
                .get(start..)
                .and_then(frame)
                .filter(|found| self.fits(found))
                .and_then(|found| window.get(start + found.length..))
                .and_then(frame)
                .is_some_and(|next| self.fits(&next))
        })
    }
}

enum Info {
    /// A constant bitrate, with the encoder delay the tag states.
    Constant(u32),
    Variable,
    Absent,
}
/// What the tag in a file's first frame says, read as Symphonia reads it so
/// that both keep the same timeline.
fn info_delay(bytes: &[u8], header: &Frame) -> Info {
    let mono = bytes.get(3).is_some_and(|byte| byte >> 6 == 3);
    let side = match (header.samples, mono) {
        (1152, false) => 32,
        (1152, true) | (_, false) => 17,
        (_, true) => 9,
    };
    if bytes.get(36..40) == Some(b"VBRI") {
        return Info::Variable;
    }
    let tag = bytes.get(4 + side..).unwrap_or_default();
    match tag.get(..4) {
        Some(b"Xing") => return Info::Variable,
        Some(b"Info") => {}
        _ => return Info::Absent,
    }
    let flags = tag.get(7).copied().unwrap_or(0);
    let skipped = [(1, 4), (2, 4), (4, 100), (8, 4)]
        .iter()
        .filter(|(flag, _)| flags & flag != 0)
        .map(|(_, size)| size)
        .sum::<usize>();
    let encoder = tag.get(8 + skipped..).unwrap_or_default();
    let known = [b"LAME", b"Lavf", b"Lavc"]
        .iter()
        .any(|name| encoder.starts_with(*name));
    Info::Constant(match encoder.get(21..23) {
        Some(trim) if known => 529 + (u32::from(trim[0]) << 4 | u32::from(trim[1]) >> 4),
        _ => 0,
    })
}
