// SPDX-License-Identifier: GPL-3.0-or-later
//! REC-08. Two impulses and a measured-length tail on a simulated route.
//! No device, backend or application session is opened.
#[cfg(all(unix, target_has_atomic = "64"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use daw_lab_audio::{
        capture::takes::{Alignment, Config, start_aligned},
        wave::WaveLayout,
    };
    use std::{env, fs::File};

    let mut args = env::args_os().skip(1);
    let path = args
        .next()
        .filter(|_| args.next().is_none())
        .ok_or("Usage: takes_alignment NEW.wav")?;
    const IN: i64 = 12013;
    const OUT: i64 = 24516;
    const CAPTURE: u32 = 281;
    const PLAYBACK: u32 = 148;
    const PERIOD: usize = 256;
    // The test input is fixed independently of the selection made by the
    // adapter. At unity speed these are the two expected physical impulses.
    const FIRST: i64 = 12294;
    const LAST: i64 = 24796;
    let config = Config {
        rate: 48000,
        channels: 2,
        start: 3821,
        end: Some(OUT),
        max_block: PERIOD,
        queue_frames: 16384,
    };
    let alignment = Alignment::ExistingMaterial {
        capture: CAPTURE,
        playback: PLAYBACK,
    };
    let (recorder, mut input) = start_aligned(&path, config, IN, alignment)?;
    println!(
        "transport {:?}, writer {:?}, session {IN}..{OUT}",
        input.input_range(),
        input.writer_range()
    );
    while input.remaining() != 0 {
        let at = input.next_frame();
        let n = if at < OUT {
            ((OUT - at) as usize).min(PERIOD)
        } else {
            PERIOD
        };
        let mut left = [0.; PERIOD];
        let mut right = [0.; PERIOD];
        for i in 0..n {
            left[i] = match at + i as i64 {
                FIRST => 1.,
                LAST => -1.,
                _ => 0.,
            };
            right[i] = -left[i] * 0.5;
        }
        if input.push_planar(at, &[&left[..n], &right[..n]]).is_err() {
            break;
        }
        if input.next_frame() == OUT {
            println!(
                "{} frames pending at punch-out",
                input.pending_tail().ok_or("Missing tail")?
            );
        }
    }
    let take = recorder.finish().map_err(|error| error.to_string())?;
    let mut file = File::open(&take.path)?;
    let layout = WaveLayout::inspect(&mut file)?;
    if layout.frames() != (OUT - IN) as u64
        || layout.time_reference(&mut file)? != Some(IN as u64)
        || layout.channels() != 2
        || layout.rate() != 48000
    {
        return Err("Unexpected BWF geometry".into());
    }
    let mut reader = hound::WavReader::open(&take.path)?;
    let mut samples = reader.samples::<f32>();
    for i in IN..OUT {
        let x = if i == IN {
            1.
        } else if i == OUT - 1 {
            -1.
        } else {
            0.
        };
        if samples.next().transpose()? != Some(x) || samples.next().transpose()? != Some(-0.5 * x) {
            return Err(format!("Misaligned sample at session frame {i}").into());
        }
    }
    println!(
        "Verified {} stereo frames, BWF position {IN}, impulses {IN} and {}",
        layout.frames(),
        OUT - 1
    );
    Ok(())
}

#[cfg(not(all(unix, target_has_atomic = "64")))]
fn main() {
    eprintln!("This example requires Unix with native 64-bit atomics.");
    std::process::exit(1)
}
