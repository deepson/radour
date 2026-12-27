// SPDX-License-Identifier: GPL-3.0-or-later
use daw_control::engine::{self, Session, Snapshot, Transport, Version};
use daw_control::project_transport::{
    Action, Delivery, Dispatch, Error, Event, LocalTransport, Mode, Peer, ProjectTransport,
};
use std::time::{Duration, Instant};

const ME: Peer = Peer(1);
const HOST: Peer = Peer(2);
const OTHER: Peer = Peer(3);
const PROJECT: u128 = 42;
const AGE: Duration = Duration::from_millis(250);
const LAG: Duration = Duration::from_millis(25);

fn event(seq: u64, frame: u64, playing: bool) -> Event {
    Event {
        project: PROJECT,
        peer: HOST,
        rate: 48000,
        seq: seq.try_into().unwrap(),
        frame,
        playing,
    }
}

#[derive(Default)]
struct SessionOwner {
    position: i64,
    rolling: bool,
    armed: bool,
    recording: bool,
    arm_at_read: Option<usize>,
    reads: usize,
    actions: Vec<Action>,
    disconnected: bool,
    reopened: bool,
    render_clock: u64,
}

impl SessionOwner {
    fn status(&self) -> Transport {
        Transport {
            tick: 0,
            analysis: None,
            adjusting: false,
            sample: self.position,
            rolling: self.rolling,
            stopped: !self.rolling,
            auto_play: true,
            record_enabled: self.armed,
            recording: self.recording,
            master_peak_db: None,
            xruns: 0,
            capture_xruns: 0,
            capture_plugins: None,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            version: Version {
                instance: if self.reopened { "new" } else { "current" }.into(),
                revision: 17,
            },
            session: Session {
                cue_version: 0,
                review_version: 0,
                uuid: "same".into(),
                name: "Synthetic".into(),
                rate: 48000,
                block_size: 1024,
                start: 0,
                end: 96037,
                tracks: vec![],
                transport: self.status(),
                dirty: false,
                undo: false,
                redo: false,
                follow_regions: true,
            },
        }
    }

    fn controller(&self) -> ProjectTransport {
        ProjectTransport::new(PROJECT, ME, &self.snapshot(), 0, AGE).unwrap()
    }
}

impl LocalTransport for SessionOwner {
    fn read(&mut self) -> Result<Snapshot, engine::Error> {
        self.reads += 1;
        if self.arm_at_read == Some(self.reads) {
            self.armed = true;
        }
        Ok(self.snapshot())
    }

    fn perform(&mut self, version: &Version, action: Action) -> Result<Transport, engine::Error> {
        assert_eq!(version, &self.snapshot().version);
        assert!(!self.armed && !self.recording);
        self.actions.push(action);
        if self.disconnected {
            return Err(engine::Error::Closed);
        }
        match action {
            Action::Stop => self.rolling = false,
            Action::Seek(pos) => {
                assert!(!self.rolling);
                self.position = pos;
            }
            Action::Play => self.rolling = true,
        }
        Ok(self.status())
    }
}

#[test]
fn standalone_is_idle_and_publishing_never_wraps_or_echoes() {
    let now = Instant::now();
    let mut host = SessionOwner::default();
    let state = host.snapshot();
    let mut c = ProjectTransport::new(PROJECT, ME, &state, u64::MAX - 2, AGE).unwrap();
    assert_eq!(c.mode(), Mode::Local);
    assert_eq!(
        c.receive(event(1, 200, true), now, now).unwrap(),
        Delivery::Ignored
    );
    assert!(matches!(
        c.dispatch(&mut host, || panic!("idle clock")),
        Ok(Dispatch::Idle)
    ));
    assert_eq!(host.reads, 0);
    assert!(matches!(c.follow(ME, now), Err(Error::SelfFollow)));
    assert_eq!(c.publish(&state).unwrap().seq.get(), u64::MAX - 1);
    c.follow(HOST, now).unwrap();
    assert!(matches!(c.publish(&state), Err(Error::Following)));
    c.local();
    assert_eq!(c.publish(&state).unwrap().seq.get(), u64::MAX);
    assert!(matches!(c.publish(&state), Err(Error::SequenceExhausted)));
}

#[test]
fn newest_snapshot_wins_all_orders_even_when_seeking_backwards() {
    let now = Instant::now();
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut host = SessionOwner::default();
        let mut c = host.controller();
        c.follow(HOST, now).unwrap();
        let packets = [
            event(1, 48000, true),
            event(2, 60000, true),
            event(7, 42, false),
        ];
        for index in order {
            let packet = packets[index];
            c.receive(packet, now, now).unwrap();
            assert_eq!(c.receive(packet, now, now).unwrap(), Delivery::Superseded);
        }
        assert!(
            matches!(c.dispatch(&mut host, || now), Ok(Dispatch::Confirmed {seq, ..}) if seq.get() == 7)
        );
        assert_eq!(host.actions, [Action::Seek(42)]);
        assert!(matches!(c.dispatch(&mut host, || now), Ok(Dispatch::Idle)));
    }
}

#[test]
fn selection_is_local_and_watermarks_survive_disconnects() {
    let now = Instant::now();
    let mut host = SessionOwner::default();
    let mut c = host.controller();
    c.follow(HOST, now).unwrap();
    let last = event(u64::MAX, 321, true);
    assert_eq!(c.receive(last, now, now).unwrap(), Delivery::Pending);
    c.follow(OTHER, now).unwrap();
    assert_eq!(c.receive(last, now, now).unwrap(), Delivery::Ignored);
    let next = Event {
        peer: OTHER,
        ..event(1, 33, false)
    };
    assert_eq!(c.receive(next, now, now).unwrap(), Delivery::Pending);
    c.dispatch(&mut host, || now).unwrap();
    c.local();
    c.follow(HOST, now).unwrap();
    assert_eq!(c.receive(last, now, now).unwrap(), Delivery::Superseded);
    assert_eq!(
        c.receive(event(1, 44, true), now, now).unwrap(),
        Delivery::Superseded
    );
    c.follow(OTHER, now + LAG).unwrap();
    let old = Event {
        peer: OTHER,
        ..event(2, 55, true)
    };
    assert_eq!(c.receive(old, now, now + LAG).unwrap(), Delivery::Expired);
    assert!(matches!(
        c.dispatch(&mut host, || now + LAG),
        Ok(Dispatch::Idle)
    ));
    assert_eq!(host.actions, [Action::Seek(33)]);
}

#[test]
fn mismatches_do_not_consume_seq_or_change_session() {
    let now = Instant::now();
    let mut host = SessionOwner::default();
    let mut c = host.controller();
    c.follow(HOST, now).unwrap();
    let msg = event(99, 1500, true);
    for other in [Event { project: 88, ..msg }, Event { rate: 44100, ..msg }] {
        assert!(matches!(
            c.receive(other, now, now),
            Err(Error::WrongProject)
        ));
    }
    assert!(matches!(
        c.receive(
            Event {
                frame: u64::MAX,
                ..msg
            },
            now,
            now
        ),
        Err(Error::InvalidPosition)
    ));
    assert!(matches!(
        c.receive(msg, now + LAG, now),
        Err(Error::InvalidTime)
    ));
    assert_eq!(c.receive(msg, now, now).unwrap(), Delivery::Pending);
    host.reopened = true;
    assert!(matches!(
        c.dispatch(&mut host, || now),
        Err(Error::WrongSession)
    ));
    assert!(host.actions.is_empty());
    assert_eq!(c.mode(), Mode::Local);
}

#[test]
fn local_clock_never_seeks_and_only_rolling_positions_advance() {
    let start = Instant::now();
    let mut host = SessionOwner {
        position: 75000,
        rolling: true,
        render_clock: 1234567,
        ..Default::default()
    };
    let mut c = host.controller();
    c.follow(HOST, start).unwrap();
    c.receive(event(1, 24000, true), start, start + LAG)
        .unwrap();
    c.dispatch(&mut host, || start + LAG + LAG).unwrap();
    assert_eq!(
        host.actions,
        [Action::Stop, Action::Seek(26400), Action::Play]
    );
    assert_eq!(host.render_clock, 1234567);
    host.render_clock += 512;
    host.position += 512;
    let now = start + AGE;
    c.receive(event(2, 27000, true), now, now).unwrap();
    c.dispatch(&mut host, || now).unwrap();
    assert_eq!(host.actions.len(), 3); // less than one block of drift
    c.receive(event(3, 10, false), now, now).unwrap();
    c.dispatch(&mut host, || now + AGE).unwrap();
    assert_eq!(host.actions[3..], [Action::Stop, Action::Seek(10)]);
    assert_eq!(host.render_clock, 1235079);
    c.receive(event(4, 96030, true), now + AGE, now + AGE)
        .unwrap();
    c.dispatch(&mut host, || now + AGE + LAG).unwrap();
    assert_eq!(host.position, 96037);
    assert!(!host.rolling);
}

#[test]
fn expire_before_dispatch_and_between_steps_without_retry() {
    let start = Instant::now();
    let late = start + AGE + LAG;
    let mut host = SessionOwner::default();
    let mut c = host.controller();
    c.follow(HOST, start).unwrap();
    c.receive(event(1, 10, true), start, start).unwrap();
    assert_eq!(
        c.receive(event(2, 10, false), start, late).unwrap(),
        Delivery::Expired
    );
    assert!(matches!(c.dispatch(&mut host, || late), Ok(Dispatch::Idle)));
    c.receive(event(3, 20, true), late, late).unwrap();
    let mut times = [late, late + AGE + LAG].into_iter();
    assert!(
        matches!(c.dispatch(&mut host, || times.next().unwrap()), Ok(Dispatch::Expired(seq)) if seq.get() == 3)
    );
    assert_eq!(host.actions, [Action::Seek(20)]);
    assert!(matches!(
        c.dispatch(&mut host, || late + AGE + LAG),
        Ok(Dispatch::Idle)
    ));
}

#[test]
fn recording_protects_every_step_including_stop() {
    let now = Instant::now();
    for step in 1..=3 {
        let mut host = SessionOwner {
            position: 48000,
            rolling: true,
            arm_at_read: Some(step),
            ..Default::default()
        };
        let mut c = host.controller();
        c.follow(HOST, now).unwrap();
        c.receive(event(1, 100, true), now, now).unwrap();
        assert!(matches!(
            c.dispatch(&mut host, || now),
            Err(Error::Protected)
        ));
        assert_eq!(host.actions.len(), step - 1);
        assert_eq!(c.mode(), Mode::Local);
        assert!(matches!(c.follow(HOST, now), Err(Error::Protected)));
        host.armed = false;
        c.observe(&host.status());
        assert_eq!(c.mode(), Mode::Local);
        assert!(matches!(c.dispatch(&mut host, || now), Ok(Dispatch::Idle)));
    }
    let mut host = SessionOwner::default();
    let mut c = host.controller();
    c.follow(HOST, now).unwrap();
    c.receive(event(1, 0, true), now, now).unwrap();
    host.recording = true;
    c.observe(&host.status());
    assert!(matches!(c.publish(&host.snapshot()), Err(Error::Protected)));
    host.recording = false;
    c.observe(&host.status());
    assert!(matches!(c.dispatch(&mut host, || now), Ok(Dispatch::Idle)));
    assert!(host.actions.is_empty());
}

#[test]
fn host_failure_invalidates_the_submission() {
    let now = Instant::now();
    let mut host = SessionOwner {
        disconnected: true,
        ..Default::default()
    };
    let mut c = host.controller();
    c.follow(HOST, now).unwrap();
    c.receive(event(1, 100, true), now, now).unwrap();
    assert!(matches!(
        c.dispatch(&mut host, || now),
        Err(Error::Engine(engine::Error::Closed))
    ));
    assert_eq!(c.mode(), Mode::Local);
    assert!(matches!(c.dispatch(&mut host, || now), Ok(Dispatch::Idle)));
    assert_eq!(host.actions, [Action::Seek(100)]);
}

#[test]
fn no_late_start_if_the_leader_finished_during_seek() {
    let now = Instant::now();
    let mut host = SessionOwner::default();
    let mut c = host.controller();
    c.follow(HOST, now).unwrap();
    c.receive(event(1, 96030, true), now, now).unwrap();
    let mut times = [now, now + LAG].into_iter();
    assert!(matches!(
        c.dispatch(&mut host, || times.next().unwrap()),
        Ok(Dispatch::Expired(_))
    ));
    assert_eq!(host.actions, [Action::Seek(96030)]);
    assert!(!host.rolling);
}

#[test]
fn local_clock_cannot_reverse_between_receipt_and_dispatch() {
    let now = Instant::now();
    let mut host = SessionOwner::default();
    let mut c = host.controller();
    c.follow(HOST, now).unwrap();
    c.receive(event(1, 0, true), now, now + LAG).unwrap();
    assert!(matches!(
        c.dispatch(&mut host, || now),
        Err(Error::InvalidTime)
    ));
    assert_eq!(c.mode(), Mode::Local);
    assert!(host.actions.is_empty());
}

#[test]
fn ignored_play_during_record_cannot_be_replayed_on_resubscribe() {
    let now = Instant::now();
    let mut host = SessionOwner::default();
    let mut c = host.controller();
    c.follow(HOST, now).unwrap();
    c.receive(event(1, 123, false), now, now).unwrap();
    host.recording = true;
    c.observe(&host.status());
    let play = event(2, 24000, true);
    assert_eq!(c.receive(play, now, now).unwrap(), Delivery::Ignored);
    host.recording = false;
    c.observe(&host.status());
    c.follow(HOST, now + LAG).unwrap();
    assert_eq!(
        c.receive(play, now + LAG, now + LAG).unwrap(),
        Delivery::Superseded
    );
    assert!(matches!(
        c.dispatch(&mut host, || now + LAG),
        Ok(Dispatch::Idle)
    ));
    assert!(host.actions.is_empty());
}

/// Run with the isolated Dummy fixture described in doc/lab/lanes/surfaces-4.md.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires synthetic session and native Dummy host"]
fn project_transport_dummy() {
    use std::{fs, path::PathBuf};
    let binary = PathBuf::from(std::env::var_os("LAB_ENGINE").unwrap());
    let root = PathBuf::from(std::env::var_os("LAB_FIXTURE").unwrap());
    let original = root.join("Base/Base.ardour");
    let bytes = fs::read(&original).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let copy = engine::copy_session(&original, scratch.path()).unwrap();
    let mut guest = engine::Engine::open(&binary, &copy).unwrap();
    let opened = guest.snapshot().unwrap();
    let mut c = ProjectTransport::new(PROJECT, ME, &opened, 0, AGE).unwrap();
    let start = Instant::now();
    assert!(opened.session.transport.auto_play);
    let mut leader = SessionOwner {
        position: 24000,
        rolling: true,
        ..Default::default()
    };
    let mut tx = ProjectTransport::new(PROJECT, HOST, &leader.snapshot(), 0, AGE).unwrap();
    let play = tx.publish(&leader.snapshot()).unwrap();
    assert_eq!(c.receive(play, start, start).unwrap(), Delivery::Ignored);
    assert!(matches!(
        c.dispatch(&mut guest, Instant::now),
        Ok(Dispatch::Idle)
    ));
    assert!(guest.transport().unwrap().stopped);

    // Reproducible local monotonic timestamps, actual native engine actions.
    c.follow(HOST, start).unwrap();
    let now = start + LAG;
    let play = tx.publish(&leader.snapshot()).unwrap();
    c.receive(play, start, now).unwrap();
    let Dispatch::Confirmed { transport, .. } = c.dispatch(&mut guest, || now).unwrap() else {
        panic!()
    };
    assert!(transport.rolling && !transport.record_enabled && !transport.recording);
    assert!(transport.sample >= 25200);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let t = guest.transport().unwrap();
        assert!(t.rolling && !t.record_enabled && !t.recording);
        if t.sample > transport.sample && t.master_peak_db.is_some_and(|db| db > -10.0) {
            println!(
                "Dummy {} -> {} samples, {:?} dBFS",
                transport.sample, t.sample, t.master_peak_db
            );
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    leader.rolling = false;
    leader.position = 777;
    let stop = tx.publish(&leader.snapshot()).unwrap();
    c.receive(stop, now, now + LAG).unwrap();
    assert_eq!(
        c.receive(play, start, now + LAG).unwrap(),
        Delivery::Superseded
    );
    let Dispatch::Confirmed { transport, .. } = c.dispatch(&mut guest, || now + LAG).unwrap()
    else {
        panic!()
    };
    assert!(transport.stopped && !transport.recording && !transport.record_enabled);
    assert_eq!(transport.sample, 777);
    c.local();
    assert_eq!(
        c.receive(event(4, 42000, true), now, now + LAG).unwrap(),
        Delivery::Ignored
    );
    let final_state = guest.snapshot().unwrap();
    assert_eq!(final_state.version, opened.version);
    assert!(!final_state.session.dirty);
    assert_eq!(final_state.session.transport.sample, 777);
    guest.close().unwrap();
    assert_eq!(fs::read(&original).unwrap(), bytes);
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    assert!(!copy.with_extension("pending").exists());
    assert!(!copy.with_extension("reclog").exists());
}
