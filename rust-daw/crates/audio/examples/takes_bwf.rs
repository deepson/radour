// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline synthetic six-input take. No backend or audio device is opened.
#[cfg(all(unix, target_has_atomic = "64"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use daw_lab_audio::{
        capture::takes::{Config, start},
        wave::WaveLayout,
    };
    use std::{env, fs::File, thread, time::Duration};

    const CHANNELS: usize = 6;
    const START: i64 = (1 << 32) + 171;
    const FRAMES: usize = 96003;
    const PERIODS: [usize; 5] = [64, 256, 113, 512, 97];
    fn sample(frame: usize, channel: usize) -> f32 {
        if frame.is_multiple_of(48000) {
            1. // Synchronous marker on every port.
        } else {
            ((frame * 13 + channel * 71) % 4096) as f32 / 2048. - 1.
        }
    }

    let mut args = env::args_os().skip(1);
    let path = args
        .next()
        .filter(|_| args.next().is_none())
        .ok_or("Usage: takes_bwf NEW.wav")?;
    let config = Config {
        rate: 48000,
        channels: CHANNELS as u16,
        start: START,
        end: Some(START + FRAMES as i64),
        max_block: 512,
        queue_frames: 4096,
    };
    let (recorder, mut input) = start(path, config)?;
    let mut planes = [[0f32; 512]; CHANNELS];
    let mut at = 0;
    for n in PERIODS.into_iter().cycle() {
        for (c, data) in planes.iter_mut().enumerate() {
            for (i, dst) in data[..n].iter_mut().enumerate() {
                *dst = sample(at + i, c);
            }
        }
        let block = planes.each_ref().map(|p| &p[..n]);
        // Only this synthetic source waits. A driver callback just pushes.
        while input.free_frames() < n && !recorder.progress().stopping {
            thread::sleep(Duration::from_millis(1));
        }
        match input.push_planar(START + at as i64, &block) {
            Ok(accepted) => at += accepted,
            Err(_) => break, // finish() below returns the full error report.
        }
        if at == FRAMES {
            break;
        }
    }
    recorder.request_stop();
    drop(input);
    let take = recorder.finish().map_err(|error| error.to_string())?;
    let mut file = File::open(&take.path)?;
    let layout = WaveLayout::inspect(&mut file)?;
    let mut scratch = vec![0; layout.scratch_bytes(4096).ok_or("Invalid scratch size")?];
    let mut decoded = [0.; 4096];
    for c in 0..layout.channels() {
        for first in (0..FRAMES).step_by(decoded.len()) {
            let count = decoded.len().min(FRAMES - first);
            layout.read_channel(
                &mut file,
                c,
                first as u64,
                &mut decoded[..count],
                &mut scratch,
            )?;
            for (i, value) in decoded[..count].iter().enumerate() {
                if value.to_bits() != sample(first + i, usize::from(c)).to_bits() {
                    return Err(format!("Mismatch at frame {}, channel {c}", first + i).into());
                }
            }
        }
    }
    println!(
        "{} channels, {} Hz, {} frames, BWF start {}, {} verified samples, queue high water {}/{} frames",
        layout.channels(),
        layout.rate(),
        layout.frames(),
        config.start,
        FRAMES * CHANNELS,
        take.progress.high_water,
        config.queue_frames
    );
    Ok(())
}

#[cfg(not(all(unix, target_has_atomic = "64")))]
fn main() {
    eprintln!("This example requires Unix with native 64-bit atomics.");
    std::process::exit(1)
}
