//! Where a moment of VK's FLAC and AAC files lies. They are fragmented MP4: a
//! short header, an index of parts a few seconds long each, and the parts,
//! which decode on their own. The index lets a seek fetch its part at once
//! instead of every one before it.

/// The header and the index of such a file.
pub(super) struct Parts {
    /// The file's type and tracks (`ftyp`, `moov`): what a reader needs
    /// before any part.
    init: Vec<u8>,
    /// Ticks a second of the track's own clock.
    scale: u32,
    /// Encoder delay in seconds, which plays before zero.
    delay: f64,
    /// Where each part starts in the file, and when it plays by the index.
    parts: Vec<(u64, f64)>,
    /// Where the last one ends.
    end: u64,
}

impl Parts {
    /// The layout of the file starting with `head`; none for anything else.
    pub fn of(head: &[u8]) -> Option<Self> {
        if head.get(4..8)? != b"ftyp" {
            return None;
        }
        let (mut at, mut init) = (0, Vec::new());
        let (mut scale, mut delay) = (0, 0.0);
        loop {
            let (kind, body, next) = atom(head, at)?;
            match kind {
                b"ftyp" => init.extend_from_slice(&head[at..next]),
                b"moov" => {
                    init.extend_from_slice(&head[at..next]);
                    let track = find(body, b"trak")?;
                    let media = find(find(track, b"mdia")?, b"mdhd")?;
                    scale = match media.first()? {
                        0 => u32_at(media, 12)?,
                        _ => u32_at(media, 20)?,
                    };
                    if scale == 0 {
                        return None;
                    }
                    delay = find(track, b"edts")
                        .and_then(|edits| find(edits, b"elst"))
                        .and_then(first_edit)
                        .map_or(0.0, |ticks| ticks as f64 / f64::from(scale));
                }
                b"sidx" if scale > 0 => {
                    let (parts, end) = index(body, next as u64)?;
                    return Some(Self {
                        init,
                        scale,
                        delay,
                        parts,
                        end,
                    });
                }
                // The parts already, with no index before them.
                b"moof" | b"mdat" => return None,
                _ => {}
            }
            at = next;
        }
    }
    /// When the file's first sample plays: before zero by the delay.
    pub fn origin(&self) -> f64 {
        -self.delay
    }
    pub fn init(&self) -> &[u8] {
        &self.init
    }
    /// Where the part playing at `seconds` starts in a file of `total` bytes.
    pub fn landing(&self, seconds: f64, total: u64) -> Option<u64> {
        let next = self.parts.partition_point(|(_, plays)| *plays <= seconds);
        (self.end <= total)
            .then(|| self.parts.get(next.checked_sub(1)?))
            .flatten()
            .map(|(at, _)| *at)
    }
    /// When the part starting with these bytes plays, by its own clock; none
    /// when no part starts there, or it counts from the file's start.
    pub fn plays_at(&self, part: &[u8]) -> Option<f64> {
        let (b"moof", body, _) = atom(part, 0)? else {
            return None;
        };
        let track = find(body, b"traf")?;
        if find(track, b"tfhd")?.get(3)? & 1 != 0 {
            return None;
        }
        let clock = find(track, b"tfdt")?;
        let ticks = match clock.first()? {
            0 => u64::from(u32_at(clock, 4)?),
            _ => u64_at(clock, 4)?,
        };
        Some(ticks as f64 / f64::from(self.scale) - self.delay)
    }
    /// The parts lying whole within `bytes`, cut from the file at `start`,
    /// as a file of their own.
    pub fn whole_within(&self, start: u64, bytes: &[u8]) -> Option<Vec<u8>> {
        let end = start + bytes.len() as u64;
        let first = self.parts.partition_point(|(at, _)| *at < start);
        let from = self.parts.get(first)?.0;
        let to = self.parts[first..]
            .iter()
            .map(|(at, _)| *at)
            .chain([self.end])
            .take_while(|at| *at <= end)
            .last()
            .filter(|to| *to > from)?;
        let mut file = self.init.clone();
        file.extend_from_slice(&bytes[(from - start) as usize..(to - start) as usize]);
        Some(file)
    }
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}
fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}
/// The atom at `at`: its type, its contents and where the next one starts.
fn atom(bytes: &[u8], at: usize) -> Option<(&[u8; 4], &[u8], usize)> {
    let size = u32_at(bytes, at)? as usize;
    let kind = bytes.get(at + 4..)?.first_chunk()?;
    let next = at.checked_add(size).filter(|_| size >= 8)?;
    Some((kind, bytes.get(at + 8..next)?, next))
}
/// The contents of the first `kind` atom among those `bytes` hold.
fn find<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 0;
    loop {
        let (found, body, next) = atom(bytes, at)?;
        if found == kind {
            return Some(body);
        }
        at = next;
    }
}
/// The media time the first edit of an `elst` starts from.
fn first_edit(edits: &[u8]) -> Option<u64> {
    let ticks = match edits.first()? {
        0 => i64::from(u32_at(edits, 12)?.cast_signed()),
        _ => u64_at(edits, 16)?.cast_signed(),
    };
    u64::try_from(ticks).ok()
}
/// The parts a `sidx` lists, whose offsets count from its own end.
fn index(body: &[u8], after: u64) -> Option<(Vec<(u64, f64)>, u64)> {
    let scale = f64::from(u32_at(body, 8).filter(|scale| *scale > 0)?);
    let (mut ticks, offset, list) = match body.first()? {
        0 => (
            u64::from(u32_at(body, 12)?),
            u64::from(u32_at(body, 16)?),
            20,
        ),
        _ => (u64_at(body, 12)?, u64_at(body, 20)?, 28),
    };
    let count = usize::from(u16::from_be_bytes(*body.get(list + 2..)?.first_chunk()?));
    let mut at = after.checked_add(offset)?;
    let mut parts = Vec::with_capacity(count);
    for entry in 0..count {
        let entry = list + 4 + entry * 12;
        let size = u32_at(body, entry)?;
        // The top bit marks an index of indexes, which VK does not make.
        if size == 0 || size >> 31 != 0 {
            return None;
        }
        parts.push((at, ticks as f64 / scale));
        at = at.checked_add(u64::from(size))?;
        ticks = ticks.checked_add(u64::from(u32_at(body, entry + 4)?))?;
    }
    (!parts.is_empty()).then_some((parts, at))
}

#[cfg(test)]
pub(in crate::audio) mod tests;
