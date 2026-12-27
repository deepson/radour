// SPDX-License-Identifier: GPL-3.0-or-later
//! Punched take demo and offline pass-table inspector. No backend is opened.
#[cfg(all(unix, target_has_atomic = "64"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use daw_lab_audio::capture::takes::{Config, PassTable, Punch, Recovery, start_punched};
    use std::{env, path::Path};

    let args: Vec<_> = env::args_os().skip(1).collect();
    let path = match args.as_slice() {
        [cmd, dest] if cmd == "demo" => {
            const START:i64 = (1 << 32) + 171;
            let config = Config {
                rate:48000, channels:2, start:START,
                end:Some(START + 113 + 4*1307 + 500),
                max_block:128, queue_frames:8192,
            };
            let window = Punch {
                start:START+113, end:Some(START+1113), repeat_every:Some(1307),
            };
            let (recorder, mut input) = start_punched(dest,config,window)?;
            while !recorder.progress().stopping {
                let at = input.next_frame();
                let mut left = [0.;128];
                let mut right = [0.;128];
                for i in 0..128 {
                    left[i] = (at - START + i as i64) as f32 / 8192.;
                    right[i] = -left[i];
                }
                if input.push_planar(at, &[&left, &right]).is_err() { break; }
            }
            recorder.request_stop();
            drop(input);
            let take = recorder.finish().map_err(|e| e.to_string())?;
            println!("{} input frames, {} selected", take.progress.received,take.progress.written);
            Path::new(dest)
        }
        [cmd, path] if cmd == "inspect" => Path::new(path),
        [cmd, source, dest] if cmd == "recover" => {
            let prefix = Recovery::open_pending(source)?;
            prefix.save_as(dest)?;
            println!("Salvaged {} complete frames to a separate file", prefix.frames());
            Path::new(dest)
        }
        _ => return Err("Usage: takes_punch demo NEW.wav | inspect TAKE.wav | recover ABANDONED.partial NEW.wav".into()),
    };
    let table = PassTable::read(path)?;
    println!("{} passes, {} frames", table.len(), table.frames());
    for pass in table.iter().take(32) {
        println!("{pass:?}");
    }
    if table.len() > 32 {
        println!("Showing the first 32 passes");
    }
    Ok(())
}

#[cfg(not(all(unix, target_has_atomic = "64")))]
fn main() {
    eprintln!("This example requires Unix with native 64-bit atomics.");
    std::process::exit(1)
}
