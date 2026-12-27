// SPDX-License-Identifier: GPL-3.0-or-later
//! Punched take demo and offline pass operations. No backend is opened.
#[cfg(all(unix, target_has_atomic = "64"))]
use daw_lab_audio::capture::takes::{
    Config, InputError, PassLimits, Punch, list_passes, recover_passes, split_passes, start_punched,
};

#[cfg(all(unix, target_has_atomic = "64"))]
fn demo(path: &std::path::Path, interrupt: bool) -> Result<(), Box<dyn std::error::Error>> {
    const START: i64 = (1 << 32) + 171;
    const N: usize = 113 + 4 * 1307 + 500;
    let config = Config {
        rate: 48000,
        channels: 2,
        start: START,
        end: (!interrupt).then_some(START + N as i64),
        max_block: N,
        queue_frames: 8192,
    };
    let window = Punch {
        start: START + 113,
        end: Some(START + 1113),
        repeat_every: Some(1307),
    };
    let (recorder, mut input) = start_punched(path, config, window)?;
    // A single commit keeps the demo's 4500 frames in the first checkpoint.
    let left: Vec<_> = (0..N).map(|i| i as f32 / 8192.).collect();
    let right: Vec<_> = left.iter().map(|x| -x).collect();
    input
        .push_planar(START, &[&left, &right])
        .map_err(|e| format!("{e:?}"))?;
    if interrupt {
        input.xrun(1).map_err(|e| format!("{e:?}"))?;
    }
    recorder.request_stop();
    drop(input);
    match recorder.finish() {
        Ok(take) if !interrupt => {
            println!(
                "{} input frames, {} selected",
                take.progress.received, take.progress.written
            );
        }
        Ok(_) => return Err("Unexpected successful recording".into()),
        Err(failure)
            if interrupt
                && failure
                    .progress
                    .loss
                    .is_some_and(|l| l.cause == InputError::Xrun)
                && !failure.progress.io_failed =>
        {
            let partial = failure.partial.ok_or("Missing recovery prefix")?;
            println!("{}", partial.path().display());
        }
        Err(failure) => return Err(failure.to_string().into()),
    }
    Ok(())
}

#[cfg(all(unix, target_has_atomic = "64"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{env, path::Path};
    let args: Vec<_> = env::args_os().skip(1).collect();
    let limits = PassLimits::default();
    let info = match args.as_slice() {
        [cmd, dest] if cmd == "demo" => {
            demo(Path::new(dest), false)?;
            list_passes(dest, limits)?
        }
        [cmd, dest] if cmd == "demo-pending" => return demo(Path::new(dest), true),
        [cmd, path] if cmd == "inspect" => list_passes(path, limits)?,
        [cmd, source, dest] if cmd == "split" => split_passes(source, dest, limits)?,
        [cmd, source, dest] if cmd == "recover" => recover_passes(source, dest, limits)?,
        _ => {
            return Err(concat!(
                "Usage: takes_punch demo NEW.wav | demo-pending UNPUBLISHED.wav | ",
                "inspect TAKE.wav | split TAKE.wav NEW_DIR | recover ABANDONED.partial NEW.wav",
            )
            .into());
        }
    };
    let table = info.passes;
    println!(
        "{} Hz, {} channels, {} passes, {} frames, {} bytes when split",
        info.rate,
        info.channels,
        table.len(),
        table.frames(),
        info.split_bytes()?
    );
    for pass in table.iter().take(32) {
        println!("{} {pass:?}", pass.file_name());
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
