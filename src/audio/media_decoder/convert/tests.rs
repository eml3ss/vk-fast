use super::*;
use std::f64::consts::TAU;

/// Resamples a stereo tone in blocks of an MP3 frame, through the filter the
/// player uses or the blended one it is measured against, and returns the
/// left channel.
fn resample(blended: bool, input: u32, output: u32, tone: &[f32]) -> Vec<f32> {
    let channels = Channels::Positioned(Position::FRONT_LEFT | Position::FRONT_RIGHT);
    let mut converter = Converter::new(&AudioSpec::new(input, channels), output).unwrap();
    if blended {
        converter.filter = Some(Filter::blended(input, output).unwrap());
    } else {
        assert!(matches!(converter.filter, Some(Filter::Exact(_))));
    }
    let stereo: Vec<f32> = tone.iter().flat_map(|value| [*value, -value]).collect();
    let mut out = Vec::new();
    for block in stereo.chunks(1152 * 2) {
        out.extend(converter.push(block).unwrap());
    }
    out.extend(converter.finish().unwrap());
    let (frames, rest) = out.as_chunks::<2>();
    assert!(rest.is_empty() && frames.iter().all(|frame| frame[0] == -frame[1]));
    frames.iter().map(|frame| frame[0]).collect()
}
fn tone(hz: f64, rate: u32, seconds: f64) -> Vec<f32> {
    (0..(seconds * f64::from(rate)) as usize)
        .map(|at| (0.5 * (TAU * hz * at as f64 / f64::from(rate)).sin()) as f32)
        .collect()
}
/// How a resampled tone differs from the ideal one.
struct Fit {
    /// Its level over the original's.
    gain: f64,
    /// Samples it runs ahead.
    shift: f64,
    /// Everything in it that is not the tone, over the original's level.
    noise: f64,
}
/// Fits the ideal tone to the middle of `sound`, by least squares.
fn fit(sound: &[f32], hz: f64, rate: u32) -> Fit {
    let step = TAU * hz / f64::from(rate);
    let middle = || {
        let edge = 2000;
        let values = sound.iter().enumerate().skip(edge);
        values.take(sound.len() - 2 * edge).map(|(at, value)| {
            let (sin, cos) = (step * at as f64).sin_cos();
            (sin, cos, f64::from(*value))
        })
    };
    let sum = |of: fn((f64, f64, f64)) -> f64| middle().map(of).sum::<f64>();
    let (ss, cc, sc) = (sum(|v| v.0 * v.0), sum(|v| v.1 * v.1), sum(|v| v.0 * v.1));
    let (sy, cy) = (sum(|v| v.0 * v.2), sum(|v| v.1 * v.2));
    let whole = ss * cc - sc * sc;
    let a = (sy * cc - cy * sc) / whole;
    let b = (cy * ss - sy * sc) / whole;
    let count = middle().count() as f64;
    let rest = middle().map(|(sin, cos, value)| (value - a * sin - b * cos).powi(2));
    Fit {
        gain: a.hypot(b) / 0.5,
        shift: b.atan2(a) / step,
        noise: (rest.sum::<f64>() / count).sqrt() / (0.5 / 2f64.sqrt()),
    }
}

#[test]
fn exact_phases_resample_tones_cleaner_than_blended_ones() {
    for (input, output) in [(44_100, 48_000), (48_000, 44_100)] {
        for hz in [40.0, 1000.0, 10_000.0, 18_000.0, 20_000.0] {
            let tone = tone(hz, input, 0.4);
            let exact = resample(false, input, output, &tone);
            let blended = resample(true, input, output, &tone);
            assert_eq!(exact.len(), (0.4 * f64::from(output)) as usize);
            assert_eq!(exact.len(), blended.len());
            let exact = fit(&exact, hz, output);
            let blended = fit(&blended, hz, output);
            let case = format!(
                "{input} to {output} at {hz} Hz: noise {:.1} against {:.1} dB, gain {:.7} \
                 against {:.7}, shift {:.4} against {:.4}",
                20.0 * exact.noise.log10(),
                20.0 * blended.noise.log10(),
                exact.gain,
                blended.gain,
                exact.shift,
                blended.shift
            );
            assert!(exact.noise <= blended.noise, "{case}");
            assert!(
                (exact.gain - 1.0).abs() < (blended.gain - 1.0).abs() + 1e-7,
                "{case}"
            );
            assert!((exact.shift - blended.shift).abs() < 0.01, "{case}");
        }
    }
}
#[test]
fn exact_phases_leave_no_more_of_what_the_output_rate_cannot_hold() {
    let level = |sound: Vec<f32>| {
        let middle = &sound[2000..sound.len() - 2000];
        middle.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>()
    };
    let tone = tone(23_600.0, 48_000, 0.4);
    let exact = level(resample(false, 48_000, 44_100, &tone));
    let blended = level(resample(true, 48_000, 44_100, &tone));
    assert!(exact <= blended, "{exact:e} against {blended:e}");
}
#[test]
fn exact_phases_do_not_drift() {
    // Four rounds of the ratio's 147 samples, which become 160 each: every
    // round after the first few must come out as the same bits.
    let round: Vec<f32> = (0..147 * 4)
        .map(|at| (0.5 * (TAU * 7.0 * f64::from(at) / 588.0).sin()) as f32)
        .collect();
    let sound = resample(false, 44_100, 48_000, &round.repeat(75 * 20));
    assert_eq!(sound.len(), 20 * 48_000);
    let rounds = &sound.as_chunks::<640>().0[4..75 * 20 - 4];
    assert!(rounds.iter().all(|round| *round == rounds[0]));
}
#[test]
fn rates_with_too_many_phases_are_blended() {
    for (rate, exact) in [
        (8000, true),
        (11_025, false),
        (22_050, false),
        (32_000, true),
        (44_100, true),
        (47_999, false),
        (88_200, true),
        (96_000, true),
    ] {
        let filter = Filter::new(rate, 48_000).unwrap();
        assert_eq!(matches!(filter, Filter::Exact(_)), exact, "{rate} Hz");
        let blended = Filter::blended(rate, 48_000).unwrap();
        assert_eq!(filter.delay(), blended.delay(), "{rate} Hz");
        assert_eq!(filter.needed(), blended.needed(), "{rate} Hz");
    }
}
