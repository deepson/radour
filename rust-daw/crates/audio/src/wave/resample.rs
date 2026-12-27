// SPDX-License-Identifier: GPL-3.0-or-later
//! Explicit offline sample-rate conversion of interleaved Float32.
//!
//! The first output frame is centred on input frame zero. The symmetric FIR
//! uses silence outside the source and looks ahead inside it. Call finish to
//! flush the tail, even for an exact multiple of the internal block length.
//! No playback, session changes, normalisation or clipping happen here.
use std::f64::consts::PI;
use std::io::{self, ErrorKind};

const BLOCK: usize = 2048;
const OUTPUT: usize = 1024;
const MAX_COEFFICIENTS: usize = 560_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    /// Shorter filter with a wider transition band.
    Standard,
    /// Longer filter with a narrower transition band for archival imports.
    High,
}

fn rates(src_hz: u32, dst_hz: u32) -> io::Result<()> {
    if !(8000..=384000).contains(&src_hz) || !(8000..=384000).contains(&dst_hz) {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(())
}

/// Nearest integer frame count, with half frames rounded up. Both rates
/// must be between 8 and 384 kHz. A very short source may round to zero.
pub fn output_frames(input_frames: u64, src_hz: u32, dst_hz: u32) -> io::Result<u64> {
    rates(src_hz, dst_hz)?;
    let numerator = u128::from(input_frames) * u128::from(dst_hz) + u128::from(src_hz / 2);
    u64::try_from(numerator / u128::from(src_hz)).map_err(|_| ErrorKind::InvalidInput.into())
}

/// Map an unsigned BWF origin to the session's signed frame timeline.
/// Round once in integer arithmetic using the same rule as [output_frames].
/// No negative position, saturation or wraparound is permitted.
pub fn time_reference(at: u64, src_hz: u32, dst_hz: u32) -> io::Result<i64> {
    // Ardour SndFileImportableSource rejects a set sign bit. Downsampling
    // must not turn a negative or corrupt source position into a valid one.
    if at > i64::MAX as u64 {
        return Err(ErrorKind::InvalidInput.into());
    }
    i64::try_from(output_frames(at, src_hz, dst_hz)?).map_err(|_| ErrorKind::InvalidInput.into())
}

/// Place a nonempty group of BWF (TimeReference, Hz) pairs relative to
/// the earliest instant, preserving input order and equal timestamps.
/// Subtract on the original clocks *before* rounding half up to whole
/// destination frames. Subtracting separately rounded origins can lose
/// a sample, even for two files recorded at the same rate.
pub fn time_offsets(references: &[(u64, u32)], dst_hz: u32) -> io::Result<Vec<i64>> {
    for &(at, hz) in references {
        rates(hz, dst_hz)?;
        if at > i64::MAX as u64 {
            return Err(ErrorKind::InvalidInput.into());
        }
    }
    let &(first, base) = references
        .iter()
        .min_by(|&&(a, ahz), &&(b, bhz)| {
            (u128::from(a) * u128::from(bhz)).cmp(&(u128::from(b) * u128::from(ahz)))
        })
        .ok_or(ErrorKind::InvalidInput)?;
    references
        .iter()
        .map(|&(at, hz)| {
            // At most 63 + 19 + 19 bits after scaling into dst_hz.
            let span = u128::from(at) * u128::from(base) - u128::from(first) * u128::from(hz);
            let denominator = u128::from(hz) * u128::from(base);
            let frames = (span * u128::from(dst_hz) + denominator / 2) / denominator;
            i64::try_from(frames).map_err(|_| ErrorKind::InvalidInput.into())
        })
        .collect()
}

/// Single-use converter. Supply complete frames of finite samples in physical
/// channel order. Output chunks never exceed 1024 frames. The caller should
/// publish staged output only after finish succeeds. An error poisons the
/// converter so a partial stream cannot later be reported as complete.
pub struct Resampler {
    src_hz: u32,
    dst_hz: u32,
    channels: usize,
    received: u64,
    failed: bool,
    filter: Option<Filter>,
}

impl Resampler {
    /// Prepare a converter for 1 to 64 channels. Equal rates bypass the
    /// filter and preserve every finite Float32 sample bit for bit.
    pub fn new(src_hz: u32, dst_hz: u32, channels: u16, quality: Quality) -> io::Result<Self> {
        rates(src_hz, dst_hz)?;
        if !(1..=64).contains(&channels) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let channels = usize::from(channels);
        let filter = (src_hz != dst_hz).then(|| Filter::new(src_hz, dst_hz, channels, quality));
        Ok(Self {
            src_hz,
            dst_hz,
            channels,
            received: 0,
            failed: false,
            filter,
        })
    }

    /// The callback may receive zero or more blocks. All scratch space is
    /// allocated at construction and independent of file and input chunk size.
    pub fn process(
        &mut self,
        input: &[f32],
        mut emit: impl FnMut(&[f32]) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.failed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        self.failed = true;
        if !input.len().is_multiple_of(self.channels) {
            return Err(ErrorKind::InvalidInput.into());
        }
        if input.iter().any(|x| !x.is_finite()) {
            return Err(ErrorKind::InvalidData.into());
        }
        let frames = (input.len() / self.channels) as u64;
        self.received = self
            .received
            .checked_add(frames)
            .ok_or(ErrorKind::InvalidInput)?;
        output_frames(self.received, self.src_hz, self.dst_hz)?;
        if let Some(filter) = self.filter.as_mut() {
            filter.push(input, &mut emit)?;
        } else {
            for block in input.chunks(OUTPUT * self.channels) {
                emit(block)?;
            }
        }
        self.failed = false;
        Ok(())
    }

    /// Flush any remaining frames with zero padding, then return the total
    /// number of frames emitted by all calls including this one.
    pub fn finish(self, mut emit: impl FnMut(&[f32]) -> io::Result<()>) -> io::Result<u64> {
        if self.failed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        let count = output_frames(self.received, self.src_hz, self.dst_hz)?;
        if let Some(mut filter) = self.filter {
            let from = 2 * filter.bank.radius + filter.buffered;
            for plane in &mut filter.planes {
                plane[from..].fill(0.);
            }
            filter.render(Some(count), &mut emit)?;
        }
        Ok(count)
    }
}

struct Filter {
    bank: Bank,
    // Source samples in independent planes. The first 2*radius positions
    // retain the previous block, followed by new input and final zero padding.
    planes: Vec<Vec<f32>>,
    buffered: usize,
    output: Vec<f32>,
    // Exact rational centre + phase / denominator relative to these planes.
    centre: usize,
    phase: u64,
    emitted: u64,
}

impl Filter {
    fn new(src: u32, dst: u32, channels: usize, quality: Quality) -> Self {
        let bank = Bank::new(src, dst, quality);
        let radius = bank.radius;
        Self {
            bank,
            planes: vec![vec![0.; 3 * radius + BLOCK]; channels],
            buffered: 0,
            output: Vec::with_capacity(OUTPUT * channels),
            centre: 2 * radius,
            phase: 0,
            emitted: 0,
        }
    }

    fn push(
        &mut self,
        mut input: &[f32],
        emit: &mut impl FnMut(&[f32]) -> io::Result<()>,
    ) -> io::Result<()> {
        let channels = self.planes.len();
        let history = 2 * self.bank.radius;
        while !input.is_empty() {
            let n = (input.len() / channels).min(BLOCK - self.buffered);
            let (block, tail) = input.split_at(n * channels);
            input = tail;
            let start = history + self.buffered;
            for (ch, plane) in self.planes.iter_mut().enumerate() {
                for (y, frame) in plane[start..start + n]
                    .iter_mut()
                    .zip(block.chunks_exact(channels))
                {
                    *y = frame[ch];
                }
            }
            self.buffered += n;
            if self.buffered == BLOCK {
                self.render(None, emit)?;
                for plane in &mut self.planes {
                    plane.copy_within(BLOCK..BLOCK + history, 0);
                }
                self.centre -= BLOCK;
                self.buffered = 0;
            }
        }
        Ok(())
    }

    fn render(
        &mut self,
        total: Option<u64>,
        emit: &mut impl FnMut(&[f32]) -> io::Result<()>,
    ) -> io::Result<()> {
        let radius = self.bank.radius;
        // At EOF the exact duration, not the padded buffer, limits output.
        while total.map_or(self.centre < BLOCK + radius, |n| self.emitted < n) {
            let start = self.centre + 1 - radius;
            let coefficients = self.bank.row(self.phase);
            for plane in &self.planes {
                let x = &plane[start..start + 2 * radius];
                let y = dot(x, coefficients) as f32;
                if !y.is_finite() {
                    return Err(ErrorKind::InvalidData.into());
                }
                self.output.push(y);
            }
            self.emitted += 1;
            self.phase += self.bank.step;
            self.centre += (self.phase / self.bank.denominator) as usize;
            self.phase %= self.bank.denominator;
            if self.output.len() == OUTPUT * self.planes.len() {
                emit(&self.output)?;
                self.output.clear();
            }
        }
        if !self.output.is_empty() {
            emit(&self.output)?;
            self.output.clear();
        }
        Ok(())
    }
}

// Four independent sums reduce the dependency chain without reordering
// computations between blocks. The bank always uses a multiple of four taps.
fn dot(x: &[f32], coefficients: &[f64]) -> f64 {
    let mut sum = [0.; 4];
    for (a, b) in x
        .as_chunks::<4>()
        .0
        .iter()
        .zip(coefficients.as_chunks::<4>().0)
    {
        for lane in 0..4 {
            sum[lane] += f64::from(a[lane]) * b[lane];
        }
    }
    (sum[0] + sum[1]) + (sum[2] + sum[3])
}

struct Bank {
    radius: usize,
    step: u64,
    denominator: u64,
    rows: u64,
    table: Vec<f64>,
    blend: Vec<f64>,
}

impl Bank {
    fn new(src: u32, dst: u32, quality: Quality) -> Self {
        let (mut gcd, mut remainder) = (src, dst);
        while remainder != 0 {
            (gcd, remainder) = (remainder, gcd % remainder);
        }
        let step = u64::from(src / gcd);
        let denominator = u64::from(dst / gcd);
        let (base, band, beta) = match quality {
            Quality::Standard => (56, 0.944, 8.4),
            Quality::High => (128, 0.96, 13.5),
        };
        // Stretch the filter in input time when reducing the sample rate.
        // Cutoff is a fraction of the lower Nyquist frequency.
        let scale = f64::from(dst.min(src)) / f64::from(src);
        let radius = (base * src).div_ceil(dst.min(src)).next_multiple_of(2) as usize;
        let width = 2 * radius;
        let rows = denominator.min((MAX_COEFFICIENTS / width - 1) as u64);
        let count = rows + u64::from(rows < denominator);
        let mut table = vec![0.; count as usize * width];
        let normalizer = 1. / (i0(beta) - 1.);
        for (p, row) in table.chunks_exact_mut(width).enumerate() {
            let fraction = p as f64 / rows as f64;
            for (i, c) in row.iter_mut().enumerate() {
                let x = (i + 1) as f64 - radius as f64 - fraction;
                let t = x / radius as f64;
                let window = (i0(beta * (1. - t * t).max(0.).sqrt()) - 1.) * normalizer;
                let theta = PI * scale * band * x;
                *c = if theta == 0. {
                    window
                } else {
                    window * theta.sin() / theta
                };
            }
            let gain = 1. / row.iter().sum::<f64>();
            for c in row {
                *c *= gain;
            }
        }
        Self {
            radius,
            step,
            denominator,
            rows,
            table,
            blend: vec![0.; width],
        }
    }

    fn row(&mut self, phase: u64) -> &[f64] {
        let width = 2 * self.radius;
        if self.rows == self.denominator {
            let start = (phase as usize) * width;
            return &self.table[start..start + width];
        }
        // Large coprime rates use a bounded bank. Interpolate coefficients,
        // never the source time: the integer phase always stays exact.
        let scaled = phase * self.rows;
        let first = (scaled / self.denominator) as usize * width;
        let w = (scaled % self.denominator) as f64 / self.denominator as f64;
        let (a, b) = self.table[first..].split_at(width);
        for ((c, x), y) in self.blend.iter_mut().zip(a).zip(b) {
            *c = x + w * (y - x);
        }
        &self.blend
    }
}

// Modified Bessel function for the Kaiser window, 0 <= x <= 13.5.
fn i0(x: f64) -> f64 {
    let mut term = 1.;
    let mut sum = 1.;
    for k in 1..=48 {
        term *= x * x / (4. * f64::from(k * k));
        sum += term;
        if term <= f64::EPSILON * sum {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod offsets {
    use super::{time_offsets, time_reference};

    #[test]
    fn subtract_before_rounding_on_each_clock() {
        // 1/96k and 2/96k each map onto frame 1 in an absolute 48k timeline.
        assert_eq!(time_reference(1, 96000, 48000).unwrap(), 1);
        assert_eq!(time_reference(2, 96000, 48000).unwrap(), 1);
        assert_eq!(
            time_offsets(&[(2, 96000), (1, 96000), (1, 48000)], 48000).unwrap(),
            [1, 0, 1]
        );
        // First in time need not be first in the batch or the smallest count.
        let group = [
            (44101, 44100),
            (96000, 96000),
            (88200, 44100),
            (48000, 48000),
        ];
        assert_eq!(time_offsets(&group, 48000).unwrap(), [1, 0, 48000, 0]);
        assert_eq!(time_offsets(&[(0, 44100)], 48000).unwrap(), [0]);
    }

    #[test]
    fn high_bits_are_preserved_and_invalid_clocks_cannot_hide_behind_an_offset() {
        let late = i64::MAX as u64;
        let values = [(late, 96000), (late - 3, 96000), (late - 1, 96000)];
        assert_eq!(time_offsets(&values, 48000).unwrap(), [2, 0, 1]);
        assert!(time_offsets(&[], 44100).is_err());
        assert!(time_offsets(&[(0, 48000)], 1).is_err());
        assert!(time_offsets(&[(0, 48000), (1, 0)], 48000).is_err());
        assert!(time_offsets(&[(late + 1, 96000)], 48000).is_err());
        assert!(time_offsets(&[(0, 48000), (late, 8000)], 384000).is_err());
    }
}
