// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline C ABI for the selection analyser in the installed session host.
//! No callbacks into the host and no file names cross this boundary.
//! AnalysisGraph supplies the same unpadded samples as its own analyser.
use daw_lab_audio::loudness::LoudnessMeter;
use std::panic::{AssertUnwindSafe, catch_unwind};

mod rta;
mod selection;

const MAX_BLOCK: usize = 8192;

pub struct Analysis {
    meter: LoudnessMeter,
    channels: u16,
    frames: u64,
    remaining: u64,
    left: Vec<f32>,
    failed: bool,
}

impl Analysis {
    fn push(&mut self, channel: u32, input: &[f32]) -> Option<()> {
        if self.failed || input.len() as u64 > self.remaining {
            return None;
        }
        match (self.channels, channel) {
            (1, 0) => self.meter.push_interleaved(input).ok()?,
            (2, 0) if self.left.is_empty() => {
                self.left.extend_from_slice(input);
                return Some(());
            }
            (2, 1) if self.left.len() == input.len() => {
                self.meter.push_planar(&[&self.left, input]).ok()?;
                self.left.clear();
            }
            _ => return None,
        }
        self.remaining -= input.len() as u64;
        Some(())
    }
}

/// Creates a single-use analysis for the synchronous offline thread.
#[unsafe(no_mangle)]
pub extern "C" fn radour_lufs_begin(rate: u32, channels: u16, frames: u64) -> *mut Analysis {
    catch_unwind(|| {
        if frames == 0 || frames.checked_mul(u64::from(channels))? > u64::from(rate) * 300 {
            return None;
        }
        let meter = LoudnessMeter::new(rate, channels).ok()?;
        Some(Box::into_raw(Box::new(Analysis {
            meter,
            channels,
            frames,
            remaining: frames,
            left: Vec::with_capacity(MAX_BLOCK),
            failed: false,
        })))
    })
    .ok()
    .flatten()
    .unwrap_or(std::ptr::null_mut())
}

/// Feed one channel. In stereo feed left then right with equal lengths.
/// # Safety
/// The handle is exclusively owned by this caller, from begin until end.
/// A nonnull data pointer must identify count readable, aligned f32 values
/// outside the handle, stable for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_lufs_push(
    handle: *mut Analysis,
    channel: u32,
    data: *const f32,
    count: usize,
) -> bool {
    // SAFETY: single owner until radour_lufs_end.
    let Some(state) = (unsafe { handle.as_mut() }) else {
        return false;
    };
    if data.is_null() || !(1..=MAX_BLOCK).contains(&count) {
        state.failed = true;
        return false;
    }
    // SAFETY: bounded by one AnalysisGraph page and borrowed only for this call.
    let input = unsafe { std::slice::from_raw_parts(data, count) };
    let ok = catch_unwind(AssertUnwindSafe(|| state.push(channel, input)))
        .ok()
        .flatten()
        .is_some();
    state.failed |= !ok;
    ok
}

#[repr(C)]
pub struct FinalLevels {
    integrated: f64,
    true_peak: f64,
    range_lu: f64,
}
impl FinalLevels {
    const INVALID: Self = Self {
        integrated: f64::NAN,
        true_peak: f64::NAN,
        range_lu: f64::NAN,
    };
}

/// Returns negative infinity if there is no measurable integrated level,
/// NaN on an incomplete or damaged stream, and LUFS-I otherwise.
/// # Safety
/// Consumes the single owning pointer returned by begin, or null.
/// The pointer must never be used again, including after an error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_lufs_end(handle: *mut Analysis) -> f64 {
    // SAFETY: the original, consuming single-level ABI keeps the same contract.
    unsafe { radour_lufs_finish(handle) }.integrated
}

/// Finish the interpolator, including peaks between the last input frames.
/// Missing readings are negative infinity. Invalid input returns NaN for every field.
/// # Safety
/// Consumes the single owning pointer returned by begin or a null pointer.
/// Never call end or finish twice for the same owner.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_lufs_finish(handle: *mut Analysis) -> FinalLevels {
    if handle.is_null() {
        return FinalLevels::INVALID;
    }
    // SAFETY: the unique owner gives the allocation back exactly once.
    let state = unsafe { Box::from_raw(handle) };
    catch_unwind(move || {
        if state.failed || state.remaining != 0 || !state.left.is_empty() {
            return FinalLevels::INVALID;
        }
        let result = state.meter.finish();
        if result.frames != state.frames {
            return FinalLevels::INVALID;
        }
        FinalLevels {
            integrated: result.integrated_lufs.unwrap_or(f64::NEG_INFINITY),
            true_peak: result.true_peak_dbtp.unwrap_or(f64::NEG_INFINITY),
            range_lu: result.range_lu.unwrap_or(f64::NEG_INFINITY),
        }
    })
    .unwrap_or(FinalLevels::INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_stereo_uses_real_samples_without_rounded_chunks() {
        let frames = 19213;
        let left: Vec<_> = (0..frames).map(|i| (i as f32 * 0.13).sin() * 0.1).collect();
        let right: Vec<_> = left.iter().map(|x| -*x * 0.25).collect();
        let mut reference = LoudnessMeter::new(48000, 2).unwrap();
        reference.push_planar(&[&left, &right]).unwrap();
        let same = reference.finish().integrated_lufs.unwrap();
        for n in [1, 64, 511, 8192] {
            let state = radour_lufs_begin(48000, 2, frames as u64);
            // SAFETY: one live handle, slices last through each call.
            unsafe {
                for (a, b) in left.chunks(n).zip(right.chunks(n)) {
                    assert!(radour_lufs_push(state, 0, a.as_ptr(), a.len()));
                    assert!(radour_lufs_push(state, 1, b.as_ptr(), b.len()));
                }
                assert_eq!(radour_lufs_end(state), same);
            }
        }
    }

    #[test]
    fn final_two_samples_are_measured_before_padding() {
        for n in [8191, 8192, 8193] {
            for channels in [1, 2] {
                let state = radour_lufs_begin(48000, channels, n as u64);
                let mut samples = vec![0.; n];
                samples[n - 2..].fill(-1.);
                // SAFETY: each state is fed real channels and consumed once.
                unsafe {
                    for chunk in samples.chunks(MAX_BLOCK) {
                        for c in 0..channels {
                            assert!(radour_lufs_push(
                                state,
                                u32::from(c),
                                chunk.as_ptr(),
                                chunk.len()
                            ));
                        }
                    }
                    let report = radour_lufs_finish(state);
                    assert!(
                        (report.true_peak - 2.08960).abs() < 0.001,
                        "{}",
                        report.true_peak
                    );
                    assert_eq!(report.integrated, f64::NEG_INFINITY);
                    assert_eq!(report.range_lu, f64::NEG_INFINITY);
                }
            }
        }
        // SAFETY: a null handle is explicitly supported.
        assert!(
            unsafe { radour_lufs_finish(std::ptr::null_mut()) }
                .true_peak
                .is_nan()
        );
    }

    #[test]
    fn one_missing_channel_or_bad_page_cannot_be_a_valid_reading() {
        assert!(radour_lufs_begin(48000, 2, 7200001).is_null());
        let samples = [0.; 512];
        // SAFETY: handles are consumed once; invalid lengths are rejected before use.
        unsafe {
            for (channel, length) in [(0, 512), (1, 511), (1, 0), (2, 512)] {
                let state = radour_lufs_begin(48000, 2, 512);
                assert!(radour_lufs_push(state, 0, samples.as_ptr(), 512));
                assert!(!radour_lufs_push(state, channel, samples.as_ptr(), length));
                assert!(radour_lufs_end(state).is_nan());
            }
            let state = radour_lufs_begin(48000, 2, 512);
            assert!(radour_lufs_push(state, 0, samples.as_ptr(), 512));
            assert!(radour_lufs_end(state).is_nan());
            let state = radour_lufs_begin(48000, 1, 512);
            assert!(radour_lufs_push(state, 0, samples.as_ptr(), 512));
            assert_eq!(radour_lufs_end(state), f64::NEG_INFINITY);
        }
    }
}
