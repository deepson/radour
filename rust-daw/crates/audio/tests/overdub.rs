// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs only inside the private PipeWire server created by test_overdub.py.
#![cfg(target_os = "linux")]
use daw_lab_audio::{
    Pcm,
    capture::{Capture, Guide},
};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "use tools/lab/engine/test_overdub.py with synthetic PipeWire ports"]
fn synthetic_loop() {
    assert_eq!(std::env::var("XDG_RUNTIME_DIR").unwrap(), "/test/runtime");
    assert!(!Path::new("/dev/snd").exists());
    let q: usize = std::env::var("LAB_QUANTUM").unwrap().parse().unwrap();
    let pcm: Pcm = (0_u32..39_997)
        .map(|k| {
            let n = k.wrapping_mul(2654435761).rotate_left(11);
            ((n as i16) as f32 + 0.5) / 262144.
        })
        .collect();
    let at = 1739;
    for (correction, short) in [(0, false), (37, true), (-43, true)] {
        let path = Path::new("/test").join(format!("loop-{correction}.wav"));
        let mut capture = Capture::overdub(
            48000,
            &path,
            Guide {
                pcm: pcm.clone(),
                at,
                correction,
            },
        )
        .unwrap();
        let start = Instant::now();
        let target = if short { 2 * q } else { pcm.len() + 2 * q };
        while capture.take_frames() < target && !capture.ended() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(2));
        }
        capture.request_stop();
        let frames = capture.take_frames();
        let (raw, trim) = capture.finish_take().unwrap();
        assert!(frames >= target && (frames..=frames + q).contains(&(raw - trim)));
        let samples = hound::WavReader::open(&path)
            .unwrap()
            .samples::<f32>()
            .collect::<hound::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(raw, samples.len());
        let first = samples.iter().position(|v| *v != 0.).unwrap();
        assert_eq!(first.checked_add_signed(correction as isize), Some(trim));
        assert_eq!(first % q, 0);
        let reference = pcm[at..].iter().copied().chain(std::iter::repeat(0.));
        for (frame, (actual, expected)) in samples[first..].iter().zip(reference).enumerate() {
            assert_eq!(*actual, expected, "loop mismatch at {frame}");
        }
        println!(
            "PASS quantum {q}, correction {correction:+}, raw {raw}, trim {trim}, kept {}",
            raw - trim
        );
    }
    let path = Path::new("/test/early.wav");
    let capture = Capture::overdub(
        48000,
        path,
        Guide {
            pcm,
            at,
            correction: -24000,
        },
    )
    .unwrap();
    capture.request_stop();
    assert!(capture.finish_take().is_err());
    assert!(hound::WavReader::open(path).is_ok());
}
