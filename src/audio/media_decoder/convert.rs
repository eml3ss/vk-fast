//! Worker-side channel conversion and band-limited resampling to the device
//! format. Neither allocation nor filter work enters the native audio callback.
use super::net::invalid;
use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Indexing, Resampler, Sample, SincInterpolationParameters,
    SincInterpolationType,
};
use std::io;
use symphonia::core::audio::{AudioSpec, Channels, Position};
const CHUNK: usize = 1024;
/// Phases of the filter in its table, at least: they also set its delay, a
/// small part of a sample.
const PHASES: usize = 128;
/// And at most: a larger table leaves the processor's cache and saves nothing.
const MOST_PHASES: usize = 256;

/// The largest number that divides both rates.
pub(super) fn common_divisor(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The band-limiting filter between two fixed rates, for stereo.
enum Filter {
    /// Every output sample falls on a phase of the table: at 44.1 to 48 kHz
    /// there are 160. In f64, since one row of an f32 table is noisier than
    /// four blended ones.
    Exact(Async<f64>),
    /// Rates with too many phases: each is blended from the four nearest.
    Blended(Async<f32>),
}
impl Filter {
    fn new(input: u32, output: u32) -> io::Result<Self> {
        let steps = (output / common_divisor(input, output)) as usize;
        if steps > MOST_PHASES {
            return Self::blended(input, output);
        }
        let parameters = parameters()
            .oversampling_factor(steps * PHASES.div_ceil(steps))
            .interpolation(SincInterpolationType::Nearest);
        sinc(input, output, &parameters).map(Self::Exact)
    }
    fn blended(input: u32, output: u32) -> io::Result<Self> {
        sinc(input, output, &parameters()).map(Self::Blended)
    }
    fn delay(&self) -> usize {
        match self {
            Self::Exact(filter) => filter.output_delay(),
            Self::Blended(filter) => filter.output_delay(),
        }
    }
    /// Frames the next `run` takes.
    fn needed(&self) -> usize {
        match self {
            Self::Exact(filter) => filter.input_frames_next(),
            Self::Blended(filter) => filter.input_frames_next(),
        }
    }
    /// Resamples stereo `frames`, at most `needed`; silence follows fewer.
    fn run(&mut self, frames: &[f32]) -> io::Result<Vec<f32>> {
        match self {
            Self::Exact(filter) => run(filter, frames),
            Self::Blended(filter) => run(filter, frames),
        }
    }
}
fn parameters() -> SincInterpolationParameters {
    SincInterpolationParameters {
        sinc_len: 256,
        ..Default::default()
    }
}
fn sinc<T: Sample>(
    input: u32,
    output: u32,
    parameters: &SincInterpolationParameters,
) -> io::Result<Async<T>> {
    let ratio = f64::from(output) / f64::from(input);
    Async::new_sinc(ratio, 1.0, parameters, CHUNK, 2, FixedAsync::Input).map_err(|_| invalid())
}
fn run<T: Sample + Into<f64>>(filter: &mut Async<T>, frames: &[f32]) -> io::Result<Vec<f32>> {
    let needed = filter.input_frames_next();
    let mut block = vec![T::coerce(0.0f32); needed * 2];
    for (sample, &value) in block.iter_mut().zip(frames) {
        *sample = T::coerce(value);
    }
    let input = InterleavedSlice::new(&block, 2, needed).map_err(|_| invalid())?;
    let indexing = Indexing::new().partial_len(frames.len() / 2);
    let output = filter
        .process(&input, Some(&indexing))
        .map_err(|_| invalid())?
        .take_data();
    Ok(output
        .into_iter()
        .map(|value| {
            let value: f64 = value.into();
            value as f32
        })
        .collect())
}

pub(super) struct Converter {
    spec: AudioSpec,
    matrix: Vec<[f32; 2]>,
    filter: Option<Filter>,
    input: Vec<f32>,
    delay: usize,
    received: u64,
    produced: u64,
    output_rate: u32,
}
impl Converter {
    pub fn new(spec: &AudioSpec, output_rate: u32) -> io::Result<Self> {
        let count = spec.channels().count();
        if !(1..=32).contains(&count) || !(8000..=384000).contains(&spec.rate()) {
            return Err(invalid());
        }
        let mut matrix = vec![[0.0; 2]; count];
        if count == 1 {
            matrix[0] = [1.0, 1.0];
        } else if count == 2 {
            matrix[0] = [1.0, 0.0];
            matrix[1] = [0.0, 1.0];
        } else if let Channels::Positioned(mask) = spec.channels() {
            for (position, weights) in [
                (Position::FRONT_LEFT, [1.0, 0.0]),
                (Position::FRONT_RIGHT, [0.0, 1.0]),
                (Position::FRONT_CENTER, [std::f32::consts::FRAC_1_SQRT_2; 2]),
                (Position::REAR_LEFT, [std::f32::consts::FRAC_1_SQRT_2, 0.0]),
                (Position::REAR_RIGHT, [0.0, std::f32::consts::FRAC_1_SQRT_2]),
                (Position::SIDE_LEFT, [std::f32::consts::FRAC_1_SQRT_2, 0.0]),
                (Position::SIDE_RIGHT, [0.0, std::f32::consts::FRAC_1_SQRT_2]),
                (Position::REAR_CENTER, [0.5, 0.5]),
            ] {
                if mask.contains(position)
                    && let Some(index) = spec
                        .channels()
                        .get_canonical_index_for_positioned_channel(position)
                    && let Some(row) = matrix.get_mut(index)
                {
                    *row = weights;
                }
            }
            for side in 0..2 {
                let total = matrix.iter().map(|m| m[side]).sum::<f32>().max(1.0);
                for row in &mut matrix {
                    row[side] /= total;
                }
            }
        } else {
            for (i, row) in matrix.iter_mut().enumerate() {
                row[i % 2] = 2.0 / count as f32;
            }
        }
        let filter = (spec.rate() != output_rate)
            .then(|| Filter::new(spec.rate(), output_rate))
            .transpose()?;
        let delay = filter.as_ref().map_or(0, Filter::delay);
        Ok(Self {
            spec: spec.clone(),
            matrix,
            filter,
            input: Vec::new(),
            delay,
            received: 0,
            produced: 0,
            output_rate,
        })
    }
    pub fn spec(&self) -> &AudioSpec {
        &self.spec
    }
    pub fn push(&mut self, samples: &[f32]) -> io::Result<Vec<f32>> {
        let channels = self.matrix.len();
        if !samples.len().is_multiple_of(channels) {
            return Err(invalid());
        }
        self.received += (samples.len() / channels) as u64;
        let mut stereo = Vec::with_capacity(samples.len() / channels * 2);
        for frame in samples.chunks_exact(channels) {
            let mut mixed = [0.0; 2];
            for (&value, weights) in frame.iter().zip(&self.matrix) {
                let value = if value.is_finite() {
                    value.clamp(-16.0, 16.0)
                } else {
                    0.0
                };
                mixed[0] += value * weights[0];
                mixed[1] += value * weights[1];
            }
            stereo.extend_from_slice(&mixed);
        }
        if self.filter.is_none() {
            self.produced += stereo.len() as u64 / 2;
            return Ok(stereo);
        }
        self.input.extend(stereo);
        self.process(false)
    }
    pub fn finish(&mut self) -> io::Result<Vec<f32>> {
        if self.filter.is_none() {
            return Ok(Vec::new());
        }
        self.process(true)
    }
    fn process(&mut self, finish: bool) -> io::Result<Vec<f32>> {
        let mut out = Vec::new();
        let target = (self.received as f64 * f64::from(self.output_rate)
            / f64::from(self.spec.rate()))
        .round() as u64;
        let filter = self.filter.as_mut().ok_or_else(|| invalid())?;
        let mut offset = 0;
        loop {
            let needed = filter.needed();
            let available = self.input.len() / 2 - offset;
            if available < needed && (!finish || self.produced >= target) {
                break;
            }
            let used = available.min(needed);
            let block = filter.run(&self.input[offset * 2..(offset + used) * 2])?;
            offset += used;
            let skip = self.delay.min(block.len() / 2);
            self.delay -= skip;
            let mut frames = block.len() / 2 - skip;
            if finish {
                frames = frames.min(target.saturating_sub(self.produced) as usize);
            }
            out.extend_from_slice(&block[skip * 2..(skip + frames) * 2]);
            self.produced += frames as u64;
            if finish && self.produced >= target {
                break;
            }
        }
        self.input.drain(..offset * 2);
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
