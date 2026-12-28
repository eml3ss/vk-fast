use super::*;

/// Samples a FLAC frame of the synthetic files holds.
const FRAME: u32 = 4096;
const RATE: u32 = 44_100;
/// Frames in each part: over 256 KiB, as VK's FLAC parts are about.
const FRAMES: u32 = 16;
/// How long one part plays.
pub(in crate::audio) const PART_SECONDS: f64 = (FRAMES * FRAME) as f64 / RATE as f64;

fn boxed(kind: &[u8; 4], body: &[&[u8]]) -> Vec<u8> {
    let body = body.concat();
    let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend(body);
    out
}
fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}
/// A remainder as FLAC's checks take it, `bits` wide.
fn crc(bytes: &[u8], bits: u32, polynomial: u32) -> u32 {
    let mut rest = 0;
    for byte in bytes {
        rest ^= u32::from(*byte) << (bits - 8);
        for _ in 0..8 {
            rest <<= 1;
            if rest >> bits & 1 == 1 {
                rest ^= polynomial | 1 << bits;
            }
        }
    }
    rest
}
/// The sound itself: a tone whose pitch keeps rising, so that no two moments
/// sound the same.
fn sample(at: u32) -> i16 {
    let t = f64::from(at) / f64::from(RATE);
    ((std::f64::consts::TAU * (220.0 + 20.0 * t) * t).sin() * 12_000.0) as i16
}
/// A FLAC frame that keeps its samples as they are.
fn frame(number: u32) -> Vec<u8> {
    let mut out = vec![0xff, 0xf8, 0xc9, 0x18];
    let coded = char::from_u32(number).unwrap();
    out.extend_from_slice(coded.encode_utf8(&mut [0; 4]).as_bytes());
    out.push(crc(&out, 8, 0x07) as u8);
    for _ in 0..2 {
        out.extend_from_slice(&[0b0000_0010]);
        for at in 0..FRAME {
            out.extend_from_slice(&sample(number * FRAME + at).to_be_bytes());
        }
    }
    let check = crc(&out, 16, 0x8005) as u16;
    out.extend_from_slice(&check.to_be_bytes());
    out
}
/// A FLAC in a fragmented MP4 as VK serves it, `count` parts long, whose
/// first `delay` samples play before zero.
pub(in crate::audio) fn flac_mp4(count: u32, delay: u32) -> Vec<u8> {
    let samples = u64::from(count * FRAMES * FRAME);
    let mut info = words(&[FRAME << 16 | FRAME, 0]);
    info.extend_from_slice(&[0, 0]);
    let packed = u64::from(RATE) << 44 | 1 << 41 | 15 << 36 | samples;
    info.extend_from_slice(&packed.to_be_bytes());
    info.extend_from_slice(&[0; 16]);
    let matrix = words(&[0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000]);
    let sound = boxed(
        b"fLaC",
        &[
            &words(&[0, 1, 0, 0, 2 << 16 | 16, 0, RATE << 16]),
            &boxed(b"dfLa", &[&words(&[0, 0x8000_0022]), &info]),
        ],
    );
    let table = boxed(
        b"stbl",
        &[
            &boxed(b"stsd", &[&words(&[0, 1]), &sound]),
            &boxed(b"stts", &[&words(&[0, 0])]),
            &boxed(b"stsc", &[&words(&[0, 0])]),
            &boxed(b"stsz", &[&words(&[0, 0, 0])]),
            &boxed(b"stco", &[&words(&[0, 0])]),
        ],
    );
    let here = boxed(
        b"dref",
        &[&words(&[0, 1]), &boxed(b"url ", &[&words(&[1])])],
    );
    let media = boxed(
        b"mdia",
        &[
            &boxed(b"mdhd", &[&words(&[0, 0, 0, RATE, 0, 0x55c4_0000])]),
            &boxed(b"hdlr", &[&words(&[0, 0]), b"soun", &[0; 13]]),
            &boxed(
                b"minf",
                &[
                    &boxed(b"smhd", &[&words(&[0, 0])]),
                    &boxed(b"dinf", &[&here]),
                    &table,
                ],
            ),
        ],
    );
    let edits = boxed(
        b"edts",
        &[&boxed(b"elst", &[&words(&[0, 1, 0, delay, 0x1_0000])])],
    );
    let track = boxed(
        b"trak",
        &[
            &boxed(
                b"tkhd",
                &[
                    &words(&[7, 0, 0, 1, 0, 0, 0, 0, 0, 0x100_0000]),
                    &matrix,
                    &words(&[0, 0]),
                ],
            ),
            if delay > 0 { &edits } else { &[] },
            &media,
        ],
    );
    let mut file = boxed(b"ftyp", &[b"dash", &words(&[0]), b"iso6mp41"]);
    file.extend(boxed(
        b"moov",
        &[
            &boxed(
                b"mvhd",
                &[
                    &words(&[0, 0, 0, 1000, 0, 0x1_0000, 0x100_0000, 0, 0]),
                    &matrix,
                    &words(&[0, 0, 0, 0, 0, 0, 2]),
                ],
            ),
            &boxed(
                b"mvex",
                &[&boxed(b"trex", &[&words(&[0, 1, 1, FRAME, 0, 0])])],
            ),
            &track,
        ],
    ));
    let parts: Vec<_> = (0..count)
        .map(|part| {
            let frames: Vec<_> = (0..FRAMES).map(|at| frame(part * FRAMES + at)).collect();
            let sizes: Vec<_> = frames.iter().map(|frame| frame.len() as u32).collect();
            let header = |offset: u32| {
                let track = boxed(
                    b"traf",
                    &[
                        &boxed(b"tfhd", &[&words(&[0x02_0000, 1])]),
                        &boxed(b"tfdt", &[&words(&[0, part * FRAMES * FRAME])]),
                        &boxed(b"trun", &[&words(&[0x201, FRAMES, offset]), &words(&sizes)]),
                    ],
                );
                boxed(
                    b"moof",
                    &[&boxed(b"mfhd", &[&words(&[0, part + 1])]), &track],
                )
            };
            let mut bytes = header(header(0).len() as u32 + 8);
            bytes.extend(boxed(b"mdat", &[&frames.concat()]));
            bytes
        })
        .collect();
    // The index counts from zero: the delay is no part of it.
    let list: Vec<_> = parts
        .iter()
        .enumerate()
        .flat_map(|(at, part)| {
            let early = if at == 0 { delay } else { 0 };
            [part.len() as u32, FRAMES * FRAME - early, 0x9000_0000]
        })
        .collect();
    file.extend(boxed(
        b"sidx",
        &[&words(&[0, 1, RATE, 0, 0, count]), &words(&list)],
    ));
    file.extend(parts.concat());
    file
}

#[test]
fn the_index_leads_to_the_part_that_plays_at_a_moment() {
    let file = flac_mp4(6, 0);
    let total = file.len() as u64;
    let parts = Parts::of(&file[..4096]).expect("the index is in the first bytes");
    assert_eq!(parts.origin(), 0.0);
    assert!(parts.init().ends_with(b"\0") && file.starts_with(parts.init()));
    for (seconds, part) in [(0.0, 0), (1.4, 0), (1.5, 1), (4.0, 2), (99.0, 5)] {
        let at = parts.landing(seconds, total).unwrap() as usize;
        assert_eq!(&file[at + 4..at + 8], b"moof");
        let plays = parts.plays_at(&file[at..at + 4096]).unwrap();
        assert!((plays - f64::from(part) * PART_SECONDS).abs() < 1e-9);
    }
    // Anything else in that place, or a file cut short, is refused.
    let second = parts.landing(1.5, total).unwrap() as usize;
    assert!(parts.plays_at(&file[second + 8..second + 4096]).is_none());
    assert!(parts.landing(1.5, total - 1).is_none());
    assert!(parts.landing(-0.1, total).is_none());
}

#[test]
fn a_part_that_counts_from_the_files_start_is_not_jumped_to() {
    let mut file = flac_mp4(2, 0);
    let parts = Parts::of(&file).unwrap();
    let at = parts.landing(1.5, file.len() as u64).unwrap() as usize;
    let flags = at
        + file[at..]
            .windows(4)
            .position(|kind| kind == b"tfhd")
            .unwrap()
        + 7;
    file[flags] |= 1;
    assert!(parts.plays_at(&file[at..]).is_none());
}

#[test]
fn the_encoders_delay_plays_before_zero() {
    let file = flac_mp4(3, 2048);
    let parts = Parts::of(&file).unwrap();
    let delay = 2048.0 / f64::from(RATE);
    assert!((parts.origin() + delay).abs() < 1e-9);
    // The part starts that much earlier than its own clock says.
    let at = parts.landing(1.5, file.len() as u64).unwrap() as usize;
    let plays = parts.plays_at(&file[at..]).unwrap();
    assert!((plays - (PART_SECONDS - delay)).abs() < 1e-9);
}

#[test]
fn a_piece_of_a_file_holds_the_parts_that_lie_whole_in_it() {
    let file = flac_mp4(5, 0);
    let parts = Parts::of(&file).unwrap();
    let at = |part: usize| parts.parts[part].0 as usize;
    let piece = |from: usize, to: usize| parts.whole_within(from as u64, &file[from..to]);
    let whole = [parts.init(), &file[at(1)..at(3)]].concat();
    assert_eq!(piece(at(1) - 10, at(3) + 10).as_deref(), Some(&whole[..]));
    assert_eq!(piece(at(1), at(3)).as_deref(), Some(&whole[..]));
    assert!(piece(at(1) + 1, at(3) - 1).is_none());
    let last = [parts.init(), &file[at(4)..]].concat();
    assert_eq!(piece(at(3) + 1, file.len()).as_deref(), Some(&last[..]));
}

#[test]
fn other_and_broken_files_have_no_index() {
    let file = flac_mp4(2, 0);
    let index = file.windows(4).position(|kind| kind == b"sidx").unwrap();
    assert!(Parts::of(b"ID3\x04\x00\x00\x00\x00\x00\x00").is_none());
    assert!(Parts::of(&[]).is_none());
    for cut in [8, 40, index, index + 20] {
        assert!(Parts::of(&file[..cut]).is_none(), "cut at {cut}");
    }
    let mut bare = file.clone();
    bare[index..index + 4].copy_from_slice(b"free");
    assert!(Parts::of(&bare).is_none());
    // Sizes that lead nowhere end the search instead of looping in it.
    let mut stuck = file.clone();
    stuck[..4].copy_from_slice(&[0; 4]);
    assert!(Parts::of(&stuck).is_none());
}
