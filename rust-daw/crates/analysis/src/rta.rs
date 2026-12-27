// SPDX-License-Identifier: GPL-3.0-or-later
//! Synchronous RTA on the session owner, outside the audio callback.
//! One handle per tap. See tools/lab/engine/rta_meter.h.
use daw_lab_audio::spectrum::{RTA_STEP, Rta, RtaSpeed, RtaWarp};
use std::panic::{AssertUnwindSafe, catch_unwind};

const MAX_CHANNELS: usize = 16;
const MAX_BINS: usize = 512;

pub struct RtaState {
    analyzer: Rta,
    channels: usize,
    failed: bool,
}

/// Storage belongs to the caller. On success only the returned prefix is
/// valid. A failed call leaves the handle's fixed frequency grid intact.
#[repr(C)]
pub struct RtaOutput {
    pub hz: [f32; MAX_BINS],
    pub tenths: [i16; MAX_BINS],
}

/// The enumeration order is shared with console.spectrum. Reject unknown
/// values before converting or allocating. Never truncate a channel count.
#[unsafe(no_mangle)]
pub extern "C" fn radour_rta_begin(
    rate: u32,
    channels: u32,
    speed: u32,
    warp: u32,
) -> *mut RtaState {
    catch_unwind(|| {
        let speed = match speed {
            0 => RtaSpeed::Rapid,
            1 => RtaSpeed::Fast,
            2 => RtaSpeed::Moderate,
            3 => RtaSpeed::Slow,
            4 => RtaSpeed::Noise,
            _ => return None,
        };
        let warp = match warp {
            0 => RtaWarp::Bark,
            1 => RtaWarp::Medium,
            2 => RtaWarp::High,
            _ => return None,
        };
        if !(1..=MAX_CHANNELS as u32).contains(&channels) {
            return None;
        }
        let analyzer = Rta::new(rate, channels as u16, speed, warp).ok()?;
        Some(Box::into_raw(Box::new(RtaState {
            analyzer,
            channels: channels as usize,
            failed: false,
        })))
    })
    .ok()
    .flatten()
    .unwrap_or(std::ptr::null_mut())
}

impl RtaState {
    fn process(&mut self, pcm: &[f32], output: &mut RtaOutput) -> Option<usize> {
        let mut planar: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
        for (plane, data) in planar.iter_mut().zip(pcm.as_chunks::<RTA_STEP>().0) {
            *plane = data;
        }
        if self.analyzer.push_planar(&planar[..self.channels]).ok()? != 1 {
            return None;
        }
        let frame = self.analyzer.latest()?;
        let n = frame.hz.len();
        if !(1..=MAX_BINS).contains(&n) || frame.tenths.len() != n {
            return None;
        }
        output.hz[..n].copy_from_slice(frame.hz);
        output.tenths[..n].copy_from_slice(frame.tenths);
        Some(n)
    }
}

/// Process exactly one common 2048-frame step, planes laid out consecutively.
/// A zero return invalidates all levels. Missing or non-finite data
/// breaks signal continuity, so the next valid step starts with clean state.
/// # Safety
/// The handle is null or exclusively owned between begin and end. For a
/// correctly sized block, non-null pointers must denote disjoint, aligned
/// storage outside the handle, live for this call. Data has count readable
/// floats. Output is a writable, initialized RtaOutput.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_rta_process(
    handle: *mut RtaState,
    data: *const f32,
    count: usize,
    output: *mut RtaOutput,
) -> usize {
    // SAFETY: the owner serializes all access to this handle.
    let Some(state) = (unsafe { handle.as_mut() }) else {
        return 0;
    };
    if state.failed {
        return 0;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        if count != state.channels * RTA_STEP || data.is_null() || output.is_null() {
            return None;
        }
        // SAFETY: the sample count is bounded and the arrays remain borrowed
        // only within this synchronous call, as required by the ABI.
        let pcm = unsafe { std::slice::from_raw_parts(data, count) };
        let out = unsafe { &mut *output };
        state.process(pcm, out)
    }));
    match result {
        Ok(Some(n)) => n,
        Ok(None) => {
            state.analyzer.reset();
            0
        }
        Err(_) => {
            state.failed = true;
            0
        }
    }
}

/// # Safety
/// Consume the unique pointer returned by begin exactly once, or pass null.
/// Never reuse a released handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn radour_rta_end(handle: *mut RtaState) {
    if !handle.is_null() {
        // SAFETY: the caller relinquishes the only reference to this handle.
        drop(unsafe { Box::from_raw(handle) });
    }
}
