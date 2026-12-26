// SPDX-License-Identifier: GPL-3.0-or-later
//! Standalone process tests and a live libardour test. See doc/lab/lanes/surfaces-2.md.
#![cfg(target_os = "linux")]

use daw_control::engine::{Error, Snapshot};
use daw_control::worker::{CAPACITY, Command, State, SubmitError, Update, Worker};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

fn wait<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = f() {
            return result;
        }
        assert!(Instant::now() < deadline, "worker timed out");
        thread::sleep(Duration::from_millis(2));
    }
}

fn next(w: &mut Worker) -> Update {
    let event = wait(|| w.try_event());
    assert_eq!(event.worker, w.id());
    event.update
}

fn opened(w: &mut Worker) -> (PathBuf, Snapshot) {
    match next(w) {
        Update::Opened { copy, snapshot } => (copy, snapshot),
        other => panic!("expected Opened, got {other:?}"),
    }
}

fn reply(w: &mut Worker, expected: u64) -> Result<State, Error> {
    match next(w) {
        Update::Reply { ticket, result } => {
            assert_eq!(ticket, expected);
            result
        }
        other => panic!("expected Reply, got {other:?}"),
    }
}

fn closed(w: &mut Worker) {
    match next(w) {
        Update::Closed(result) => result.unwrap(),
        other => panic!("unexpected state after cancellation: {other:?}"),
    }
    assert!(w.try_event().is_none());
    assert_eq!(w.submit(w.id(), Command::Play), Err(SubmitError::Closed));
}

// A real child process implementing only the frames these tests need. Gates
// hold a specific request, avoiding races based on guesses about IPC speed.
const HOST: &str = r#"#!/usr/bin/python3 -I
from pathlib import Path
import json, os, sys, time
root = Path(__file__).parent
ops = 'session.open session.snapshot transport.status transport.seek transport.play transport.stop mixer.gain mixer.undo mixer.redo session.save session.close'.split()
transport = dict(sample=0, rolling=False, stopped=True, record_enabled=False, recording=False, auto_play=False)
for line in sys.stdin:
    v, seq, instance, revision, op, *args = json.loads(line)
    with (root / 'calls').open('a') as log:
        print(op, file=log)
    deadline = time.monotonic() + 8
    while (root / ('hold-' + op)).exists():
        assert time.monotonic() < deadline
        time.sleep(0.002)
    if (root / ('die-' + op)).exists():
        sys.exit(1)
    if op == 'hello':
        result = dict(pid=os.getpid(), minor=0, build='test', unit='samples', backend='Dummy', ops=ops)
    elif op == 'session.snapshot':
        result = dict(uuid='same', name='Test', rate=48000, block_size=1024, start=0, end=48000,
                      transport=transport, tracks=[], dirty=False, undo=False, redo=False)
    elif op.startswith('transport.'):
        result = transport
    else:
        result = True
    packet = dict(v=1, id=seq, version=dict(instance='test', revision=0), result=result)
    if (root / ('stale-' + op)).exists():
        packet = dict(v=1, id=seq, version=dict(instance='test', revision=1), error='stale')
    print(json.dumps(packet), flush=True)
    (root / ('done-' + op)).touch()
    if op == 'session.close':
        break
"#;

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        fs::create_dir_all(f.file("Source/interchange")).unwrap();
        fs::create_dir(f.file("out")).unwrap();
        fs::write(f.file("Source/Test.ardour"), b"original").unwrap();
        fs::write(f.file("host"), HOST).unwrap();
        fs::set_permissions(f.file("host"), fs::Permissions::from_mode(0o700)).unwrap();
        f
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn start(&self) -> Worker {
        Worker::copy_and_open(
            self.file("host"),
            self.file("Source/Test.ardour"),
            self.file("out"),
        )
        .unwrap()
    }

    fn calls(&self, op: &str) -> usize {
        fs::read_to_string(self.file("calls"))
            .unwrap_or_default()
            .lines()
            .filter(|s| *s == op)
            .count()
    }

    fn gate(&self, name: &str) {
        fs::write(self.file(name), b"").unwrap();
    }

    fn release(&self, name: &str) {
        fs::remove_file(self.file(name)).unwrap();
    }

    fn empty(&self) {
        assert_eq!(
            fs::read(self.file("Source/Test.ardour")).unwrap(),
            b"original"
        );
        assert_eq!(fs::read_dir(self.file("out")).unwrap().count(), 0);
    }
}

#[test]
fn cancel_during_open_and_before_delivery() {
    for late in [false, true] {
        let f = Fixture::new();
        if !late {
            f.gate("hold-session.open");
        }
        let mut w = f.start();
        if late {
            wait(|| f.file("done-session.snapshot").exists().then_some(()));
        } else {
            wait(|| (f.calls("session.open") == 1).then_some(()));
        }
        assert_eq!(w.submit(w.id(), Command::Play), Err(SubmitError::Opening));
        w.close();
        w.close();
        if !late {
            f.release("hold-session.open");
        }
        closed(&mut w);
        assert_eq!(f.calls("session.close"), 1);
        assert_eq!(f.calls("transport.play"), 0);
        f.empty();
    }
}

#[test]
fn polling_and_command_backlogs_stay_bounded() {
    let f = Fixture::new();
    let mut w = f.start();
    let (copy, _) = opened(&mut w);
    let id = w.id();
    f.gate("hold-transport.status");
    assert!(w.request_position(id).unwrap());
    wait(|| (f.calls("transport.status") == 1).then_some(()));
    for _ in 0..10_000 {
        assert!(!w.request_position(id).unwrap());
    }
    for n in 1..=CAPACITY {
        assert_eq!(w.submit(id, Command::Snapshot), Ok(n as u64));
    }
    assert_eq!(w.submit(id, Command::Play), Err(SubmitError::Full));
    let stop = w.submit(id, Command::Stop).unwrap();
    assert_eq!(w.submit(id, Command::Stop), Err(SubmitError::Full));
    f.release("hold-transport.status");
    wait(|| f.file("done-transport.stop").exists().then_some(()));
    assert_eq!(w.submit(id, Command::Play), Err(SubmitError::Full));
    assert!(!w.request_position(id).unwrap());
    assert_eq!(f.calls("transport.status"), 1);
    assert!(matches!(next(&mut w), Update::Position { .. }));
    assert!(w.request_position(id).unwrap());
    for n in 1..stop {
        assert!(matches!(reply(&mut w, n), Ok(State::Snapshot(_))));
    }
    assert!(matches!(reply(&mut w, stop), Ok(State::Transport { .. })));
    assert!(matches!(next(&mut w), Update::Position { .. }));
    assert_eq!(f.calls("transport.status"), 2);
    w.close();
    closed(&mut w);
    assert!(copy.is_file());
}

#[test]
fn close_preempts_full_queue_and_invalidates_buffered_replies() {
    let f = Fixture::new();
    let mut w = f.start();
    opened(&mut w);
    let id = w.id();
    f.gate("hold-transport.play");
    w.submit(id, Command::Snapshot).unwrap();
    w.submit(id, Command::Play).unwrap();
    wait(|| (f.calls("transport.play") == 1).then_some(()));
    for _ in 2..CAPACITY {
        w.submit(id, Command::Save).unwrap();
    }
    w.request_position(id).unwrap();
    w.submit(id, Command::Stop).unwrap();
    w.close();
    assert!(w.try_event().is_none());
    f.release("hold-transport.play");
    closed(&mut w);
    assert_eq!(f.calls("session.save"), 0);
    assert_eq!(f.calls("transport.status"), 0);
    assert_eq!(f.calls("session.close"), 1);
}

#[test]
fn lost_child_invalidates_tickets_and_old_handles() {
    let f = Fixture::new();
    let mut first = f.start();
    let (copy, _) = opened(&mut first);
    let stale = first.id();
    f.gate("die-transport.play");
    f.gate("hold-transport.play");
    first.submit(stale, Command::Play).unwrap();
    first.submit(stale, Command::Save).unwrap();
    f.release("hold-transport.play");
    assert!(matches!(next(&mut first), Update::Closed(Err(_))));
    assert_eq!(f.calls("session.save"), 0);
    let mut second = Worker::open(f.file("host"), copy.clone()).unwrap();
    opened(&mut second);
    assert_ne!(stale, second.id());
    assert_eq!(
        second.submit(stale, Command::Save),
        Err(SubmitError::WrongWorker)
    );
    assert_eq!(
        second.request_position(stale),
        Err(SubmitError::WrongWorker)
    );
    drop(second);
    wait(|| f.file("done-session.close").exists().then_some(()));
    assert!(copy.is_file());
}

#[test]
fn revision_conflict_aborts_queued_edits() {
    let f = Fixture::new();
    let mut w = f.start();
    let (copy, _) = opened(&mut w);
    f.gate("hold-mixer.gain");
    f.gate("stale-mixer.gain");
    w.submit(
        w.id(),
        Command::SetGain {
            track: "101".into(),
            gain: 0.5,
        },
    )
    .unwrap();
    w.submit(w.id(), Command::Save).unwrap();
    f.release("hold-mixer.gain");
    assert!(
        matches!(next(&mut w), Update::Closed(Err(Error::Rejected { code, version }))
        if code == "stale" && version.revision == 1)
    );
    assert_eq!(f.calls("mixer.gain"), 1);
    assert_eq!(f.calls("session.save"), 0);
    assert!(copy.is_file());
}

#[test]
fn failed_open_does_not_publish_or_retain_copy() {
    let f = Fixture::new();
    f.gate("die-session.open");
    let mut w = f.start();
    assert!(matches!(next(&mut w), Update::Closed(Err(_))));
    assert!(w.try_event().is_none());
    f.empty();
}

/// A complete UI-style sequence. Run with LAB_ENGINE and LAB_FIXTURE pointing to
/// the host and fresh fixture produced by tools/lab/engine/test_dummy.py.
#[test]
#[ignore = "requires a synthetic DAW Lab fixture and Dummy host"]
fn worker_dummy() {
    let host = PathBuf::from(std::env::var_os("LAB_ENGINE").unwrap());
    let root = PathBuf::from(std::env::var_os("LAB_FIXTURE").unwrap());
    let source = root.join("Base/Base.ardour");
    let original = fs::read(&source).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut w =
        Worker::copy_and_open(host.clone(), source.clone(), scratch.path().to_owned()).unwrap();
    let id = w.id();
    let (copy, initial) = opened(&mut w);
    assert_ne!(copy, source);
    assert_eq!(initial.session.rate, 48000);
    assert_eq!(initial.session.end, 96037);
    assert!(initial.session.transport.stopped && initial.session.transport.auto_play);
    let track = &initial.session.tracks[0];
    assert_eq!(track.gain, 1.0);

    // One editor enqueues a batch before receiving any engine reply.
    // The sample changes without ever implicitly starting playback.
    let samples = [
        0, 4800, 90001, 96037, 1, 15437, 2000, 41617, 127, 8102, 3600, 24000,
    ];
    let seeks: Vec<_> = samples
        .iter()
        .map(|&s| w.submit(id, Command::Seek(s)).unwrap())
        .collect();
    for (sample, ticket) in samples.into_iter().zip(seeks) {
        let State::Transport { version, transport } = reply(&mut w, ticket).unwrap() else {
            panic!()
        };
        assert_eq!(version, initial.version);
        assert!(transport.stopped && !transport.record_enabled && !transport.recording);
        assert_eq!(transport.sample, sample);
    }
    let gain = |gain| Command::SetGain {
        track: track.id.clone(),
        gain,
    };
    let actions = [
        gain(0.75),
        gain(0.5),
        Command::UndoGain,
        Command::RedoGain,
        Command::Save,
    ];
    let edits: Vec<_> = actions
        .into_iter()
        .map(|c| w.submit(id, c).unwrap())
        .collect();
    let expected = [0.75, 0.5, 0.75, 0.5, 0.5];
    for (i, ticket) in edits.into_iter().enumerate() {
        let State::Snapshot(snapshot) = reply(&mut w, ticket).unwrap() else {
            panic!()
        };
        assert_eq!(snapshot.version.revision, i as u64 + 1);
        assert_eq!(snapshot.version.instance, initial.version.instance);
        assert_eq!(snapshot.session.tracks[0].gain, expected[i]);
        assert_eq!(snapshot.session.dirty, i < 4);
    }

    let play = w.submit(id, Command::Play).unwrap();
    let invalid = w.submit(id, Command::Save).unwrap();
    let State::Transport {
        transport: start, ..
    } = reply(&mut w, play).unwrap()
    else {
        panic!()
    };
    assert!(start.rolling);
    assert!(
        matches!(reply(&mut w, invalid), Err(Error::Rejected { code, .. }) if code == "stop_first")
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut polls = 0;
    loop {
        assert!(w.request_position(id).unwrap());
        polls += 1;
        for _ in 0..1000 {
            assert!(!w.request_position(id).unwrap());
        }
        let Update::Position { version, transport } = next(&mut w) else {
            panic!()
        };
        assert_eq!(version.revision, 5);
        assert!(transport.rolling && !transport.recording && !transport.record_enabled);
        if transport.sample > start.sample
            && transport
                .master_peak_db
                .is_some_and(|db| (-15.0..-14.0).contains(&db))
        {
            println!(
                "12 seeks, 5 revisions, {polls} polls, {} -> {} samples, {:?} dBFS",
                start.sample, transport.sample, transport.master_peak_db
            );
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }

    let stop = w.submit(id, Command::Stop).unwrap();
    let State::Transport { transport, .. } = reply(&mut w, stop).unwrap() else {
        panic!()
    };
    assert!(transport.stopped);
    let dirty = w.submit(id, gain(0.25)).unwrap();
    let play = w.submit(id, Command::Play).unwrap();
    assert!(matches!(reply(&mut w, dirty), Ok(State::Snapshot(s)) if s.session.dirty));
    assert!(
        matches!(reply(&mut w, play), Ok(State::Transport{transport, ..}) if transport.rolling)
    );
    w.close();
    closed(&mut w);

    let mut reopened = Worker::open(host, copy.clone()).unwrap();
    let (same, restored) = opened(&mut reopened);
    assert_eq!(copy, same);
    assert_ne!(restored.version.instance, initial.version.instance);
    assert_eq!(restored.version.revision, 0);
    assert_eq!(restored.session.uuid, initial.session.uuid);
    assert_eq!(restored.session.tracks[0].id, track.id);
    assert_eq!(restored.session.tracks[0].gain, 0.5);
    assert!(restored.session.transport.stopped && !restored.session.dirty);
    assert_eq!(
        reopened.submit(id, gain(1.0)),
        Err(SubmitError::WrongWorker)
    );
    reopened.close();
    closed(&mut reopened);
    assert_eq!(fs::read(&source).unwrap(), original);
    assert!(
        fs::read_to_string(copy.with_extension("history"))
            .unwrap()
            .contains("DAWLabSubtitleCommand")
    );
    let media = PathBuf::from("interchange/Base/audiofiles/Signal.wav");
    assert_eq!(
        fs::read(copy.parent().unwrap().join(&media)).unwrap(),
        fs::read(root.join("Base").join(media)).unwrap()
    );
    assert!(!copy.with_extension("pending").exists());
    assert!(!copy.with_extension("reclog").exists());
}
