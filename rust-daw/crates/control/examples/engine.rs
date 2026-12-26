// SPDX-License-Identifier: GPL-3.0-or-later
//! cargo run --example engine -- HOST SOURCE.ardour PARENT [TRACK_ID LINEAR_GAIN]
use daw_control::engine::{Engine, copy_session};
use std::path::Path;
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<_> = std::env::args().collect();
    if !matches!(a.len(), 4 | 6) {
        return Err("engine HOST SOURCE.ardour PARENT [TRACK_ID LINEAR_GAIN]".into());
    }
    let copy = copy_session(Path::new(&a[2]), Path::new(&a[3]))?;
    println!("Copy {}", copy.display());
    let mut engine = Engine::open(Path::new(&a[1]), &copy)?;
    let snapshot = engine.snapshot()?;
    println!("{:#?}\n{snapshot:#?}", engine.hello());
    // The short form only inspects the new copy.
    if a.len() == 6 {
        let v = &snapshot.version;
        let gain: f64 = a[5].parse()?;
        engine.seek(v, snapshot.session.start)?;
        engine.play(v)?;
        std::thread::sleep(Duration::from_millis(120));
        println!("{:?}", engine.transport()?);
        engine.stop()?;
        let edited = engine.set_gain(v, &a[4], gain)?;
        println!("{:#?}", engine.save(&edited.version)?);
    }
    engine.close()?;
    Ok(())
}
