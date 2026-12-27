// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use daw_control::engine::Session;
use std::time::{Duration, Instant};

fn snap(rolling: bool) -> Snapshot {
    Snapshot {
        version: Version {
            instance: "test".into(),
            revision: 1,
        },
        session: Session {
            cue_version: 0,
            review_version: 0,
            name: "Снимок".into(),
            uuid: "fixture".into(),
            rate: 44_100,
            block_size: 128,
            start: 22_050,
            end: 100_001,
            tracks: vec![Track {
                id: "39".into(),
                name: "Дорожка".into(),
                audio: true,
                gain: 1.,
                max_gain: 2.,
                writable: true,
                muted: false,
                mute_writable: false,
            }],
            dirty: true,
            undo: true,
            redo: false,
            follow_regions: true,
            transport: Transport {
                tick: 0,
                analysis: None,
                adjusting: false,
                sample: 50_000,
                rolling,
                stopped: !rolling,
                auto_play: true,
                master_peak_db: None,
                xruns: 0,
                capture_xruns: 0,
                capture_plugins: None,
                record_enabled: false,
                recording: false,
            },
        },
    }
}

fn mock(rolling: bool) -> (Client, Receiver<Request>, mpsc::Sender<Event>) {
    let (tx, requests) = mpsc::sync_channel(2);
    let (events, rx) = mpsc::channel();
    (
        Client {
            tx,
            rx,
            snapshot: Some(snap(rolling)),
            path: None,
            message: String::new(),
            busy: false,
            failed: false,
            polling: false,
        },
        requests,
        events,
    )
}

#[test]
fn explicit_paths_only() {
    let args = ["/bin/engine", "/root/closed.ardour", "/private copies"];
    assert_eq!(
        Source::parse(args.map(OsString::from)).unwrap().copies,
        PathBuf::from(args[2])
    );
    assert!(Source::parse(["engine", "/a.ardour", "/b"].map(OsString::from)).is_err());
    assert!(Source::parse(args[..2].iter().map(OsString::from)).is_err());
}

#[test]
fn clock_and_relative_seek_use_native_rate_and_integer_samples() {
    let mut s = snap(false);
    assert_eq!(target(&s, 1), 94_100);
    assert_eq!(target(&s, -1), 5_900);
    assert_eq!(target(&s, 2), 100_001);
    assert_eq!(target(&s, -2), 0);
    s.session.transport.sample = i64::MAX;
    assert_eq!(target(&s, 1), 100_001);
    assert_eq!(clock(-22_050, 44_100), "−00:00:00.500");
    assert_eq!(clock(48_000 * 3_661 + 47_999, 48_000), "01:01:01.999");
    assert_eq!(clock(i64::MAX, 0), "—");
}

#[test]
fn step_is_linear_and_respects_the_host_limit() {
    let mut t = snap(false).session.tracks.remove(0);
    t.gain = step(&t, -1);
    assert!((t.gain - 0.891_250_938).abs() < 1e-8);
    assert!((step(&t, 1) - 1.).abs() < 1e-12);
    t.gain = 1.99;
    assert_eq!(step(&t, 1), 2.);
    t.gain = 0.;
    assert_eq!(step(&t, -1), 0.);
    assert_eq!(step(&t, 1), 0.001);
    assert_eq!(step(&t, 0), 1.);
}

#[test]
fn no_optimistic_edit_or_replay_after_failure() {
    let (mut client, requests, events) = mock(false);
    let v = snap(false).version;
    let mut stale = v.clone();
    stale.instance = "other".into();
    client.submit(&stale, Edit::Save);
    stale.instance = v.instance.clone();
    stale.revision = 0;
    client.submit(&stale, Edit::Save);
    client.submit(&v, Edit::Gain("39".into(), f64::NAN));
    client.submit(&v, Edit::Gain("missing".into(), 1.));
    client.submit(&v, Edit::Gain("39".into(), 3.));
    assert!(requests.try_recv().is_err());
    client.submit(&v, Edit::Save);
    client.submit(&v, Edit::Save);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Apply(_, Edit::Save))
    ));
    assert!(requests.try_recv().is_err());
    assert!(client.snapshot.as_ref().unwrap().session.dirty);
    events.send(Event::Fault("closed".into())).unwrap();
    client.tick();
    client.submit(&v, Edit::Save);
    assert!(client.failed && !client.active() && requests.try_recv().is_err());
}

#[test]
fn one_poll_does_not_block_stop_or_enable_a_write() {
    let (mut c, requests, events) = mock(true);
    let v = snap(true).version;
    for _ in 0..50 {
        c.tick();
    }
    assert!(matches!(requests.try_recv(), Ok(Request::Poll)));
    c.submit(&v, Edit::Gain("39".into(), 0.5));
    c.submit(&v, Edit::Seek(0));
    c.submit(&v, Edit::Save);
    c.submit(&v, Edit::Stop);
    assert!(matches!(
        requests.try_recv(),
        Ok(Request::Apply(_, Edit::Stop))
    ));
    assert!(requests.try_recv().is_err());
    events
        .send(Event::Status(snap(true).session.transport))
        .unwrap();
    c.tick();
    assert!(c.busy && requests.try_recv().is_err());
    events
        .send(Event::Snapshot(snap(false), String::new()))
        .unwrap();
    c.tick();
    assert!(!c.active() && requests.try_recv().is_err());
}

#[test]
fn end_refreshes_protected_faders_and_stops_polling() {
    let (mut c, requests, events) = mock(true);
    c.tick();
    assert!(matches!(requests.try_recv(), Ok(Request::Poll)));
    let mut ended = snap(false);
    ended.session.tracks[0].writable = false;
    ended.session.transport.sample = ended.session.end;
    events.send(Event::Ended(ended)).unwrap();
    c.tick();
    c.submit(&snap(false).version, Edit::Gain("39".into(), 0.5));
    c.submit(&snap(false).version, Edit::Play);
    assert!(!c.active() && requests.try_recv().is_err());
}

fn wait(c: &mut Client) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while c.busy {
        c.tick();
        assert!(!c.failed, "{}", c.message);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
}

fn perform(c: &mut Client, action: Edit) {
    let v = c.snapshot.as_ref().unwrap().version.clone();
    c.submit(&v, action);
    assert!(c.busy);
    wait(c);
}

#[test]
#[ignore = "requires LAB_ENGINE and LAB_FIXTURE from tools/lab/engine/test_dummy.py"]
fn protected_session_roundtrip() {
    let host = PathBuf::from(std::env::var_os("LAB_ENGINE").unwrap());
    let root = PathBuf::from(std::env::var_os("LAB_FIXTURE").unwrap());
    let original = root.join("Base/Base.ardour");
    let bytes = std::fs::read(&original).unwrap();
    let (mut c, driver) = Client::new(Source {
        host: host.clone(),
        original: original.clone(),
        copies: root.join("copies"),
    })
    .unwrap();
    c.open();
    wait(&mut c);
    let path = c.path.clone().unwrap();
    assert_ne!(original.canonicalize().unwrap(), path);
    let t = &c.snapshot.as_ref().unwrap().session.tracks[0];
    assert!(t.writable && t.gain == 1.);
    let id = t.id.clone();
    perform(&mut c, Edit::Seek(4_800));
    assert_eq!(c.snapshot.as_ref().unwrap().session.transport.sample, 4_800);
    perform(&mut c, Edit::Play);
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        c.tick();
        let t = &c.snapshot.as_ref().unwrap().session.transport;
        assert!(t.rolling && !t.recording);
        if t.sample > 4_800 && t.master_peak_db.is_some() {
            break;
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(20));
    }
    perform(&mut c, Edit::Stop);
    perform(&mut c, Edit::Gain(id.clone(), 0.5));
    perform(&mut c, Edit::Undo);
    assert_eq!(c.snapshot.as_ref().unwrap().session.tracks[0].gain, 1.);
    perform(&mut c, Edit::Redo);
    perform(&mut c, Edit::Save);
    assert!(!c.snapshot.as_ref().unwrap().session.dirty);
    perform(&mut c, Edit::Gain(id, 1.));
    assert!(c.snapshot.as_ref().unwrap().session.dirty);
    driver.finish();
    let mut reopened = Engine::open(&host, &path).unwrap();
    assert_eq!(reopened.snapshot().unwrap().session.tracks[0].gain, 0.5);
    reopened.close().unwrap();
    assert_eq!(std::fs::read(original).unwrap(), bytes);
}
