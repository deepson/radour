// SPDX-License-Identifier: GPL-3.0-or-later
//! The package exports a static C library. Test its entry points directly
//! with the same caller-owned storage as the session owner.
#[path = "../src/rta.rs"]
mod bridge;
#[path = "../../audio/tests/support/realtime.rs"]
mod realtime;

use bridge::{RtaOutput, radour_rta_begin, radour_rta_end, radour_rta_process};
use daw_lab_audio::spectrum::{RTA_STEP, Rta, RtaSpeed::*, RtaWarp::*};
use std::f64::consts::TAU;
use std::ptr::{null, null_mut};

fn cleared() -> RtaOutput {
    RtaOutput {
        hz: [-1.0; 512],
        tenths: [i16::MIN; 512],
    }
}

fn data(rate: u32, channels: usize, offset: usize) -> Vec<f32> {
    (0..channels)
        .flat_map(|c| {
            (0..RTA_STEP).map(move |i| {
                let t = TAU * (i + offset) as f64 / f64::from(rate);
                let hz = 260.0 + c as f64 * 190.0;
                let gain = 0.2 + c as f64 * 0.04;
                (gain * (t * hz).sin()) as f32
            })
        })
        .collect()
}

#[test]
fn abi_matches_every_speed_and_warp_including_changing_planar_data() {
    assert_eq!(RTA_STEP, 2048);
    assert_eq!(size_of::<RtaOutput>(), 512 * (4 + 2));
    assert_eq!(std::mem::offset_of!(RtaOutput, tenths), 512 * 4);
    for (s, speed) in [Rapid, Fast, Moderate, Slow, Noise].into_iter().enumerate() {
        for (w, warp) in [Bark, Medium, High].into_iter().enumerate() {
            let rate = [8000, 44100, 48000, 96000, 192000, 384000][(s + w) % 6];
            let channels = if s == 0 && w == 0 {
                16
            } else {
                1 + (s + w) % 2
            };
            let mut reference = Rta::new(rate, channels as u16, speed, warp).unwrap();
            let state = radour_rta_begin(rate, channels as u32, s as u32, w as u32);
            assert!(!state.is_null());
            for step in 0..3 {
                let mut output = cleared();
                let mut input = data(rate, channels, step * RTA_STEP);
                let planar: Vec<_> = input.chunks(RTA_STEP).collect();
                assert_eq!(reference.push_planar(&planar).unwrap(), 1);
                let expected = reference.latest().unwrap();
                // SAFETY: sole owner, disjoint buffers, valid for this call.
                let n =
                    unsafe { radour_rta_process(state, input.as_ptr(), input.len(), &mut output) };
                input.fill(f32::NAN);
                assert_eq!(&output.hz[..n], expected.hz);
                assert_eq!(&output.tenths[..n], expected.tenths);
                assert!(output.hz[n..].iter().all(|&x| x == -1.0));
                assert!(output.tenths[n..].iter().all(|&x| x == i16::MIN));
            }
            // SAFETY: exactly one matching end.
            unsafe { radour_rta_end(state) };
        }
    }
}

#[test]
fn invalid_handles_lengths_and_corrupted_frames_do_not_republish_old_state() {
    for (rate, channels, speed, warp) in [
        (7999, 2, 0, 0),
        (384001, 2, 0, 0),
        (48000, 0, 0, 0),
        (48000, 17, 0, 0),
        (48000, 65537, 0, 0),
        (48000, 2, 5, 0),
        (48000, 2, 0, 3),
        (48000, 2, u32::MAX, 1),
    ] {
        assert!(radour_rta_begin(rate, channels, speed, warp).is_null());
    }
    let state = radour_rta_begin(48000, 2, 2, 1);
    let mut pcm = data(48000, 2, 0);
    let len = pcm.len();
    let mut output = cleared();
    // SAFETY: null pointers and incorrect lengths are rejected before use.
    // The pair of non-null buffers never aliases the state or each other.
    unsafe {
        radour_rta_end(null_mut());
        assert_eq!(
            radour_rta_process(null_mut(), pcm.as_ptr(), len, &mut output),
            0
        );
        let mut initial = cleared();
        let n = radour_rta_process(state, pcm.as_ptr(), len, &mut initial);
        assert!(n > 0);
        assert_eq!(radour_rta_process(state, null(), len, &mut output), 0);
        assert_eq!(radour_rta_process(state, pcm.as_ptr(), len, null_mut()), 0);
        for size in [0, len - 1, len + 1, usize::MAX] {
            assert_eq!(
                radour_rta_process(state, pcm.as_ptr(), size, &mut output),
                0
            );
        }
        let last = pcm[len - 1];
        for broken in [f32::INFINITY, f32::NAN, f32::NEG_INFINITY] {
            pcm[len - 1] = broken;
            assert_eq!(radour_rta_process(state, pcm.as_ptr(), len, &mut output), 0);
            assert!(output.hz.iter().all(|&x| x == -1.0));
            assert!(output.tenths.iter().all(|&x| x == i16::MIN));
            pcm[len - 1] = last;
            assert_eq!(radour_rta_process(state, pcm.as_ptr(), len, &mut output), n);
            assert_eq!(initial.hz, output.hz);
            assert_eq!(initial.tenths, output.tenths);
            output = cleared();
        }
        radour_rta_end(state);
    }
}

#[test]
fn owner_abi_including_output_copies_uses_no_allocator_after_preparation() {
    let state = radour_rta_begin(48000, 2, 1, 2);
    let input = data(48000, 2, 0);
    let mut output = cleared();
    let operations = realtime::measure(|| {
        for _ in 0..4 {
            // SAFETY: owner and both buffers are live throughout this call.
            let n = unsafe { radour_rta_process(state, input.as_ptr(), input.len(), &mut output) };
            assert!(n > 0);
        }
    });
    assert_eq!(operations, 0);
    // SAFETY: unique release, after the measured portion.
    unsafe { radour_rta_end(state) };
}
