// SPDX-License-Identifier: GPL-3.0-or-later
//! Run via python3 -B tools/lab/engine/test_dummy.py.
use daw_control::engine::{Engine, Error, copy_session};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn rejected<T>(r: Result<T, Error>, expected: &str) {
    match r {
        Err(Error::Rejected { code, .. }) => assert_eq!(code, expected),
        Err(e) => panic!("expected {expected}, got {e}"),
        Ok(_) => panic!("expected rejection {expected}"),
    }
}

#[test]
#[ignore = "requires synthetic session and native host, see tools/lab/engine/test_dummy.py"]
fn dummy() {
    let host = PathBuf::from(std::env::var_os("LAB_ENGINE").unwrap());
    let root = PathBuf::from(std::env::var_os("LAB_FIXTURE").unwrap());
    let source = root.join("Base/Base.ardour");
    let copy = copy_session(&source, &root.join("copies")).unwrap();
    assert!(Engine::open(&host, &source).is_err());
    let mut e = Engine::open(&host, &copy).unwrap();
    println!("{:?}", e.hello());
    rejected(Engine::open(&host, &copy), "busy");
    assert!(copy_session(&copy, &root).is_err());
    let first = e.snapshot().unwrap();
    let v = &first.version;
    let s = &first.session;
    println!("{} Hz / {} samples", s.rate, s.block_size);
    assert_eq!((s.rate, s.start, s.end), (48000, 0, 96037));
    assert_eq!(s.tracks.len(), 1);
    let t = &s.tracks[0];
    assert!(t.audio && t.writable && t.name == "Анна А" && t.gain == 1.0);
    assert!(!s.dirty && s.transport.stopped && s.transport.auto_play);
    let id = &t.id;
    rejected(e.seek(v, -1), "invalid");
    rejected(e.seek(v, 96038), "invalid");
    rejected(e.set_gain(v, "0", 0.1), "unknown_track");
    for gain in [f64::NAN, f64::INFINITY, -0.5, 3.0] {
        rejected(e.set_gain(v, id, gain), "invalid");
    }
    assert_eq!(e.set_gain(v, id, 1.0).unwrap().version, *v);
    rejected(e.undo_gain(v), "empty_history");
    for sample in [0, 96037, 24000, 123, 4800] {
        let status = e.seek(v, sample).unwrap();
        assert_eq!(status.sample, sample);
        assert!(status.stopped && !status.rolling && !status.record_enabled && !status.recording);
    }
    let start = e.play(v).unwrap();
    assert!(start.rolling && !start.recording);
    rejected(e.seek(v, 0), "stop_first");
    rejected(e.save(v), "stop_first");
    rejected(e.set_gain(v, id, 0.5), "stop_first");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let status = e.transport().unwrap();
        assert!(status.rolling && !status.recording && !status.record_enabled);
        if status.sample > start.sample
            && status
                .master_peak_db
                .is_some_and(|db| db > -10.0 && db < -8.0)
        {
            println!(
                "Dummy playback {} -> {} at {:?} dBFS",
                start.sample, status.sample, status.master_peak_db
            );
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let stopped = e.stop().unwrap();
    assert!(stopped.stopped && !stopped.rolling);
    std::thread::sleep(Duration::from_millis(70));
    assert_eq!(e.transport().unwrap().sample, stopped.sample);
    let changed = e.set_gain(v, id, 0.5).unwrap();
    assert_eq!(changed.version.revision, 1);
    assert!(changed.session.dirty && changed.session.undo);
    rejected(e.set_gain(v, id, 0.75), "stale");
    rejected(e.play(v), "stale");
    rejected(e.save(v), "stale");
    assert_eq!(e.snapshot().unwrap().session.tracks[0].gain, 0.5);
    let undo = e.undo_gain(&changed.version).unwrap();
    assert!(undo.session.redo && undo.session.tracks[0].gain == 1.0);
    let redo = e.redo_gain(&undo.version).unwrap();
    assert_eq!(redo.session.tracks[0].gain, 0.5);
    let saved = e.save(&redo.version).unwrap();
    assert_eq!(saved.version.revision, 4);
    assert!(!saved.session.dirty);
    assert_eq!(e.save(&saved.version).unwrap().version.revision, 5);
    e.close().unwrap();

    let bytes = fs::read(&copy).unwrap();
    let mut e = Engine::open(&host, &copy).unwrap();
    let again = e.snapshot().unwrap();
    assert_eq!(again.session.uuid, s.uuid);
    assert_eq!(again.session.tracks[0].id, *id);
    assert_eq!(again.session.tracks[0].gain, 0.5);
    assert!(again.session.transport.stopped && !again.session.undo);
    assert_ne!(again.version.instance, v.instance);
    rejected(e.set_gain(v, id, 1.0), "activation");
    // Confirm real master signal after restore and automatic stop at the session end.
    e.seek(&again.version, 84000).unwrap();
    e.play(&again.version).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut peak = f32::NEG_INFINITY;
    loop {
        let status = e.transport().unwrap();
        peak = peak.max(status.master_peak_db.unwrap_or(f32::NEG_INFINITY));
        if status.stopped {
            assert!(status.sample >= again.session.end);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("Restored peak {peak} dBFS");
    assert!((-15.0..-14.0).contains(&peak));
    let unsaved = e.set_gain(&again.version, id, 0.25).unwrap();
    e.seek(&unsaved.version, 0).unwrap();
    e.play(&unsaved.version).unwrap();
    drop(e); // EOF during playback with a dirty session
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    Engine::open(&host, &copy).unwrap().close().unwrap();
}
