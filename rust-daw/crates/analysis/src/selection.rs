// SPDX-License-Identifier: GPL-3.0-or-later
//! C ABI for offline spectra. The host owns the handle and borrows results
//! only while copying a completed row to the control protocol.
use daw_lab_audio::spectrum::{SELECTION_BINS, SELECTION_SIZE, SelectionFft};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

pub struct Analysis {
    fft: SelectionFft,
    remaining: u64,
    failed: bool,
}

#[repr(C)]
pub struct Row {
    windows: u64,
    bins: usize,
    low: *const i16,
    mean: *const i16,
    high: *const i16,
}

impl Row {
    const EMPTY: Self = Self {
        windows: 0,
        bins: 0,
        low: ptr::null(),
        mean: ptr::null(),
        high: ptr::null(),
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn radour_fft_begin(rate: u32, channels: u16) -> *mut Analysis {
    catch_unwind(|| {
        if !(1..=32).contains(&channels) {
            return None;
        }
        let fft = SelectionFft::new(rate, channels).ok()?;
        Some(Box::into_raw(Box::new(Analysis {
            fft,
            remaining: u64::from(rate) * 300,
            failed: false,
        })))
    })
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}

fn update(state: &mut Analysis, op: impl FnOnce(&mut Analysis) -> Option<()>) -> bool {
    if !state.failed {
        state.failed = !matches!(catch_unwind(AssertUnwindSafe(|| op(state))), Ok(Some(())));
    }
    !state.failed
}

/// Each call supplies one Hann window for one channel, in channel-major
/// order. Only the last window of a channel may be short.
/// # Safety
/// A non-null handle comes from begin and belongs exclusively to this
/// caller. Data points to count aligned readable floats, separate from
/// the handle and stable until this function returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_fft_push(
    handle: *mut Analysis,
    channel: u16,
    data: *const f32,
    count: usize,
) -> bool {
    // SAFETY: all access is serial on the offline owner thread.
    let Some(state) = (unsafe { handle.as_mut() }) else {
        return false;
    };
    update(state, |s| {
        if data.is_null() || !(1..=SELECTION_SIZE).contains(&count) {
            return None;
        }
        s.remaining = s.remaining.checked_sub(count as u64)?;
        // SAFETY: caller provides an immutable, complete window.
        let chunk = unsafe { std::slice::from_raw_parts(data, count) };
        s.fft.push_window(channel, chunk).ok()
    })
}

/// Disjoint ranges never share a partial window.
/// # Safety
/// The caller has sole access to a valid handle or passes null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_fft_end_range(handle: *mut Analysis) -> bool {
    // SAFETY: same ownership contract as push.
    let Some(s) = (unsafe { handle.as_mut() }) else {
        return false;
    };
    update(s, |s| s.fft.end_range().ok())
}

/// # Safety
/// The caller has sole access to a valid handle or passes null. Returned
/// arrays are read-only and expire at the next call on this handle or drop.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_fft_row(handle: *mut Analysis) -> Row {
    // SAFETY: same ownership contract as push.
    let Some(s) = (unsafe { handle.as_mut() }) else {
        return Row::EMPTY;
    };
    let mut row = Row::EMPTY;
    if update(s, |s| {
        let report = s.fft.finalize().ok()?;
        if [&report.min, &report.mean, &report.max]
            .iter()
            .any(|v| v.len() != SELECTION_BINS)
        {
            return None;
        }
        row = Row {
            windows: report.windows,
            bins: SELECTION_BINS,
            low: report.min.as_ptr(),
            mean: report.mean.as_ptr(),
            high: report.max.as_ptr(),
        };
        Some(())
    }) {
        row
    } else {
        Row::EMPTY
    }
}

/// # Safety
/// Pass the unique valid pointer from begin once, or null. No outstanding
/// reads of the arrays returned by row are permitted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_fft_drop(handle: *mut Analysis) {
    if !handle.is_null() {
        // SAFETY: ownership returns to Rust exactly once.
        drop(unsafe { Box::from_raw(handle) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_ranges_and_channels_do_not_cancel_or_share_padding() {
        let wave = vec![0.5f32; SELECTION_SIZE];
        let inv = vec![-0.5f32; SELECTION_SIZE];
        let h = radour_fft_begin(48000, 2);
        // SAFETY: live buffers and a single owner until drop.
        unsafe {
            for n in [SELECTION_SIZE, 73, 1] {
                assert!(radour_fft_push(h, 0, wave.as_ptr(), n));
                assert!(radour_fft_push(h, 1, inv.as_ptr(), n));
                assert!(radour_fft_end_range(h));
            }
            let r = radour_fft_row(h);
            assert_eq!(r.windows, 6);
            assert_eq!(r.bins, 8191);
            assert_eq!(*r.high, 0);
            assert!(*r.mean < 0 && *r.low < *r.mean);
            radour_fft_drop(h);
        }
    }
    #[test]
    fn rejected_rows_remain_invalid() {
        let x = [0.1; 40];
        // SAFETY: lengths exceeding the ABI limit use a null input and fail before reading.
        unsafe {
            for bad in [0, 1, 2] {
                let h = radour_fft_begin(48000, 2);
                assert!(radour_fft_push(h, 0, x.as_ptr(), x.len()));
                match bad {
                    0 => assert!(!radour_fft_end_range(h)),
                    1 => assert!(!radour_fft_push(h, 1, ptr::null(), SELECTION_SIZE + 1)),
                    _ => assert!(!radour_fft_push(h, 0, x.as_ptr(), 1)),
                }
                assert!(!radour_fft_push(h, 1, x.as_ptr(), x.len()));
                assert_eq!(radour_fft_row(h).windows, 0);
                radour_fft_drop(h);
            }
            assert!(radour_fft_begin(48000, 33).is_null());
            assert_eq!(radour_fft_row(ptr::null_mut()).bins, 0);
            radour_fft_drop(ptr::null_mut());
        }
    }
}
