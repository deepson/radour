// SPDX-License-Identifier: GPL-3.0-or-later
//! REC-03. Record simultaneous mono and stereo synthetic impulses.
//! No device, backend or application session is opened.
#[cfg(all(unix, target_has_atomic = "64"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use daw_lab_audio::capture::takes::{
        Config,
        group::{self, ArmSet, Manifest, Track},
    };
    let mut args = std::env::args_os().skip(1);
    let dest = args
        .next()
        .filter(|_| args.next().is_none())
        .ok_or("Usage: takes_group NEW_DIRECTORY")?;
    let track = |id: &str, inputs| Track {
        id: id.into(),
        inputs,
        armed: false,
        record_safe: false,
    };
    let mut arm = ArmSet::new(
        4,
        vec![
            track("voice", vec![0]),
            track("guide", vec![1]),
            track("room", vec![3, 2]),
        ],
    )?;
    arm.set_record_safe("guide", true)?;
    let selection = arm.arm_group(&["voice", "guide", "room"], true)?;
    println!(
        "Armed {:?}, Record Safe {:?}",
        selection.changed, selection.protected
    );
    let config = Config {
        rate: 48000,
        channels: arm.inputs(),
        start: 12013,
        end: Some(24516),
        max_block: 256,
        queue_frames: 16384,
    };
    let (recorder, mut input) = group::start(&dest, config, &arm)?;
    while !recorder.progress().stopping {
        let at = input.next_frame();
        let mut bus = [[0.; 4]; 256];
        for (i, frame) in bus.iter_mut().enumerate() {
            if matches!(at + i as i64, 12013 | 24515) {
                *frame = [0.25, 0.125, -0.5, 0.75];
            }
        }
        if input.push_interleaved(at, bus.as_flattened()).is_err() {
            break;
        }
    }
    let take = recorder.finish()?;
    let manifest = Manifest::read(&take.path)?;
    if manifest.arming()? != arm || manifest.files.len() != 2 || manifest.frames != 12503 {
        return Err("Unexpected group".into());
    }
    for track in manifest.files {
        println!(
            "{} -> {}, position {}, {} frames",
            track.id, track.name, manifest.start, manifest.frames
        );
    }
    Ok(())
}

#[cfg(not(all(unix, target_has_atomic = "64")))]
fn main() {
    eprintln!("This example requires Unix with native 64-bit atomics.");
    std::process::exit(1)
}
