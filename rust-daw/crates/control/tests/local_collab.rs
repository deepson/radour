// SPDX-License-Identifier: GPL-3.0-or-later
//! Two independent processes running the same test binary. No external host.
#![cfg(unix)]
use daw_control::engine::{self, Session, Snapshot, Transport, Version};
use daw_control::local_collab::{Error, Link, LocalCollab, Pair, Sharing, Update};
use daw_control::project_transport::{
    self, Action, Delivery, Dispatch, LocalTransport, Mode, Peer,
};
use daw_control::remote_input::{Arrival, Buffering, Captured, End, Playout};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::process::{self, Child, Command, Stdio};
use std::time::Duration;

// A concurrent fork may keep a duplicate PipeReader alive until exec
// closes CLOEXEC descriptors. Never check for immediate EPIPE in that window.
// Only coordinates this test binary; the two peers still run concurrently.
static FORK_OR_CLOSE: std::sync::Mutex<()> = std::sync::Mutex::new(());

const ALICE: Peer = Peer(11);
const BOB: Peer = Peer(22);
const FRAMES: usize = 64;
const RATE: u32 = 48000;
const PROJECT: u128 = 42;
const EPOCH: u128 = 700;
const END: i64 = 960_000;
const LIMIT: Duration = Duration::from_secs(5);

fn pair(me: Peer) -> Pair {
    Pair {
        me,
        other: if me == ALICE { BOB } else { ALICE },
        project: PROJECT,
        epoch: EPOCH,
    }
}

fn listen() -> Buffering {
    Buffering {
        frames: FRAMES,
        window: 4,
        delay: 1,
        timeout: 2.try_into().unwrap(),
    }
}

struct Host {
    me: Peer,
    frame: i64,
    playing: bool,
    armed: bool,
    actions: Vec<Action>,
}

impl Host {
    fn new(me: Peer, frame: i64) -> Self {
        Self {
            me,
            frame,
            playing: false,
            armed: false,
            actions: vec![],
        }
    }
    fn state(&self) -> Transport {
        Transport {
            tick: 0,
            analysis: None,
            adjusting: false,
            sample: self.frame,
            rolling: self.playing,
            stopped: !self.playing,
            record_enabled: self.armed,
            recording: false,
            auto_play: true,
            master_peak_db: None,
            xruns: 0,
            capture_xruns: 0,
            capture_plugins: None,
        }
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            version: Version {
                instance: format!("owner-{}", self.me.0),
                revision: 3,
            },
            session: Session {
                cue_version: 0,
                review_version: 0,
                uuid: "same".into(),
                name: "dialogue".into(),
                rate: RATE,
                block_size: 256,
                start: 0,
                end: END,
                tracks: vec![],
                transport: self.state(),
                dirty: false,
                undo: false,
                redo: false,
                follow_regions: true,
            },
        }
    }
    fn publish(&mut self, session: &mut LocalCollab, frame: i64, playing: bool) {
        self.frame = frame;
        self.playing = playing;
        session.publish(&self.snapshot()).unwrap();
    }
}

impl LocalTransport for Host {
    fn read(&mut self) -> Result<Snapshot, engine::Error> {
        Ok(self.snapshot())
    }
    fn perform(&mut self, version: &Version, action: Action) -> Result<Transport, engine::Error> {
        assert_eq!(*version, self.snapshot().version);
        assert!(!self.armed);
        self.actions.push(action);
        match action {
            Action::Stop => self.playing = false,
            Action::Seek(pos) => {
                assert!(!self.playing);
                self.frame = pos;
            }
            Action::Play => self.playing = true,
        }
        Ok(self.state())
    }
}

fn position(s: &mut LocalCollab, seq: u64, frame: u64, playing: bool, expected: Delivery) {
    let result = s.receive().unwrap();
    let Update::Position { event, delivery } = result else {
        panic!("{result:?}")
    };
    assert_eq!(
        (event.seq.get(), event.frame, event.playing, delivery),
        (seq, frame, playing, expected)
    );
}

// Use the full 8201-byte PCM message between processes so the test cannot
// assume that one write corresponds to a single read or fits in PIPE_BUF.
const LIVE: usize = daw_control::remote_input::MAX_FRAMES;

fn signal() -> Vec<f32> {
    (0..LIVE * 8)
        .map(|i| match i % 23 {
            0 => -0.0,
            1 => f32::from_bits(1),
            2 => -1.25,
            _ => (i as f32 - 222.0) / 300.0,
        })
        .collect()
}

fn bob(link: Link) {
    let mut host = Host::new(BOB, 777);
    let mut s = LocalCollab::join(
        link,
        pair(BOB),
        &host.snapshot(),
        Some(Buffering {
            frames: LIVE,
            ..listen()
        }),
        LIMIT,
        0,
    )
    .unwrap();
    assert_eq!(s.mode(), Mode::Local);
    position(&mut s, 1, 4800, false, Delivery::Ignored);
    assert!(matches!(s.dispatch(&mut host), Ok(Dispatch::Idle)));
    assert_eq!(host.frame, 777);
    s.publish(&host.snapshot()).unwrap();

    s.follow().unwrap();
    position(&mut s, 2, 48000, true, Delivery::Pending);
    let Dispatch::Confirmed { transport, .. } = s.dispatch(&mut host).unwrap() else {
        panic!()
    };
    assert!(transport.rolling && transport.sample >= 48000);
    position(&mut s, 3, 1111, false, Delivery::Pending);
    s.dispatch(&mut host).unwrap();
    assert!(!host.playing);
    assert_eq!(host.frame, 1111);
    assert!(matches!(
        host.actions.as_slice(),
        [
            Action::Seek(_),
            Action::Play,
            Action::Stop,
            Action::Seek(1111)
        ]
    ));
    s.local();
    host.publish(&mut s, 30000, false);

    // Alice wrote this Play under the old subscription, before reading barrier 2.
    s.follow().unwrap();
    position(&mut s, 4, 70000, true, Delivery::Ignored);
    assert!(matches!(s.dispatch(&mut host), Ok(Dispatch::Idle)));
    position(&mut s, 5, 5555, false, Delivery::Pending);
    host.armed = true;
    assert!(matches!(
        s.dispatch(&mut host),
        Err(Error::Transport(project_transport::Error::Protected))
    ));
    assert_eq!(s.mode(), Mode::Local);
    assert_eq!(host.frame, 30000);
    host.armed = false;
    s.observe(&host.state());
    s.publish(&host.snapshot()).unwrap();

    // Now Alice follows Bob. Her subscription does not move Bob.
    assert!(matches!(s.receive(), Ok(Update::Barrier(1))));
    assert_eq!(s.mode(), Mode::Local);
    host.publish(&mut s, 22222, false);

    for (number, expected) in [
        (1, Arrival::Accepted),
        (0, Arrival::Accepted),
        (1, Arrival::Duplicate),
        (3, Arrival::Accepted),
    ] {
        assert!(
            matches!(s.receive(), Ok(Update::Audio { seq, result: Ok(arrival) })
            if seq == number && arrival == expected)
        );
    }
    let input = signal();
    let mut out = [3.0; LIVE];
    assert_eq!(s.render(&mut out).unwrap(), Playout::Priming);
    assert_eq!(out, [0.0; LIVE]);
    for seq in 0..4 {
        let status = s.render(&mut out).unwrap();
        if seq == 2 {
            assert_eq!(status, Playout::Gap(2));
            assert_eq!(out, [0.0; LIVE]);
        } else {
            assert_eq!(status, Playout::Audio(seq));
            let original = &input[seq as usize * LIVE..][..LIVE];
            assert!(
                out.iter()
                    .zip(original)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
        }
    }
    let report = s.report().unwrap();
    assert_eq!(
        (
            report.played,
            report.lost,
            report.reordered,
            report.duplicates
        ),
        (3, 1, 1, 1)
    );
    host.publish(&mut s, 90000, false);
    assert!(matches!(
        s.receive(),
        Ok(Update::Audio {
            seq: 4,
            result: Ok(Arrival::Accepted)
        })
    ));
    s.publish(&host.snapshot()).unwrap();
    s.disconnect();
    let report = s.report().unwrap();
    assert_eq!(report.discarded_on_revoke, 1);
    assert_eq!(report.end, Some(End::Revoked));
    assert!(s.render(&mut out).is_err());
    assert_eq!(out, [0.0; LIVE]);
    println!(
        "Bob pid={}, follow -> local, 3 exact packets, 1 lost, 1 duplicate",
        process::id()
    );
}

fn alice(link: Link) {
    let mut host = Host::new(ALICE, 4800);
    let mut storage = [0.0; LIVE * 8];
    let mut s = LocalCollab::join(link, pair(ALICE), &host.snapshot(), None, LIMIT, 0).unwrap();
    s.publish(&host.snapshot()).unwrap();
    position(&mut s, 1, 777, false, Delivery::Ignored);
    assert_eq!(host.frame, 4800);
    assert!(matches!(s.receive(), Ok(Update::Barrier(1))));
    host.publish(&mut s, 48000, true);
    host.publish(&mut s, 1111, false);
    position(&mut s, 2, 30000, false, Delivery::Ignored);
    host.publish(&mut s, 70000, true);
    assert!(matches!(s.receive(), Ok(Update::Barrier(2))));
    host.publish(&mut s, 5555, false);
    position(&mut s, 3, 30000, false, Delivery::Ignored);
    assert!(host.actions.is_empty());
    s.follow().unwrap();
    position(&mut s, 4, 22222, false, Delivery::Pending);
    s.dispatch(&mut host).unwrap();
    assert_eq!(host.actions, [Action::Seek(22222)]);
    assert_eq!(s.mode(), Mode::Follow(BOB));
    assert!(matches!(
        s.publish(&host.snapshot()),
        Err(Error::Transport(project_transport::Error::Following))
    ));

    assert_eq!(
        s.start_take(LIVE, &mut storage, Sharing::Monitor).unwrap(),
        Sharing::Monitor
    );
    assert_eq!(s.mode(), Mode::Local);
    assert!(matches!(
        s.follow(),
        Err(Error::Transport(project_transport::Error::Protected))
    ));
    let input = signal();
    let packets: [_; 5] = std::array::from_fn(|i| {
        let Captured::Published(p) = s.capture(&input[i * LIVE..][..LIVE]).unwrap() else {
            panic!()
        };
        p
    });
    for index in [1, 0, 1, 3] {
        s.send_audio(packets[index]).unwrap();
    }
    position(&mut s, 5, 90000, false, Delivery::Ignored);
    assert_eq!(host.frame, 22222);
    s.send_audio(packets[4]).unwrap();
    position(&mut s, 6, 90000, false, Delivery::Ignored);
    assert!(matches!(s.receive(), Err(Error::Io(_))));
    assert!(matches!(s.receive(), Err(Error::Closed)));
    for block in &input.as_chunks::<LIVE>().0[5..] {
        assert!(matches!(
            s.capture(block),
            Ok(Captured::LocalOnly(End::Revoked))
        ));
    }
    let take = s.finish_take().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alice.wav");
    take.write_wav(fs::File::create_new(&path).unwrap())
        .unwrap();
    let wav = fs::read(&path).unwrap();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[24..28], &RATE.to_le_bytes());
    assert_eq!(&wav[46..50], &(input.len() as u32).to_le_bytes());
    assert_eq!(
        &wav[58..],
        input
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>()
    );
    println!(
        "Alice pid={}, followed Bob at 22222, WAV {} frames exact including 3 blocks after EOF",
        process::id(),
        input.len()
    );
}

// On an assertion failure, never leave the second process behind.
struct Guest(Option<Child>);
impl Drop for Guest {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
fn two_process_session() {
    const ROLE: &str = "DAWLAB_COLLAB_GUEST";
    if std::env::var(ROLE).as_deref() == Ok("bob") {
        // libtest owns stdout. Reserve stdin and stderr for binary IPC in
        // this child only. A dedicated client can use stdin and stdout.
        bob(Link {
            inbound: io::stdin().as_fd().try_clone_to_owned().unwrap().into(),
            outbound: io::stderr().as_fd().try_clone_to_owned().unwrap().into(),
        });
        return;
    }
    let (local, guest) = Link::pair().unwrap();
    let spawning = FORK_OR_CLOSE.lock().unwrap();
    let mut child = Guest(Some(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "two_process_session",
                "--nocapture",
                "--test-threads=1",
            ])
            .env_clear()
            .env(ROLE, "bob")
            .stdin(Stdio::from(guest.inbound))
            .stderr(Stdio::from(guest.outbound))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    drop(spawning);
    let pid = child.0.as_ref().unwrap().id();
    assert_ne!(pid, process::id());
    alice(local);
    let result = child.0.take().unwrap().wait_with_output().unwrap();
    let log = String::from_utf8(result.stdout).unwrap();
    assert!(result.status.success(), "{log}");
    assert!(log.contains(&format!("Bob pid={pid},")), "{log}");
    println!("{log}");
}

// Independent wire fixtures. The hello is small enough to queue before join.
fn hello(receive_frames: u16) -> Vec<u8> {
    let mut body = b"DLCP\x01".to_vec();
    for field in [PROJECT, EPOCH, BOB.0, ALICE.0] {
        body.extend(field.to_le_bytes());
    }
    body.extend(RATE.to_le_bytes());
    body.extend(END.to_le_bytes());
    body.extend(receive_frames.to_le_bytes());
    body
}

fn write(peer: &mut Link, data: &[u8]) {
    peer.outbound
        .write_all(&(data.len() as u16).to_le_bytes())
        .unwrap();
    peer.outbound.write_all(data).unwrap();
}

fn read(peer: &mut Link) -> Vec<u8> {
    let mut len = [0; 2];
    peer.inbound.read_exact(&mut len).unwrap();
    let mut data = vec![0; u16::from_le_bytes(len) as usize];
    peer.inbound.read_exact(&mut data).unwrap();
    data
}

fn fixture<'a>(frames: u16, audio: bool) -> (LocalCollab<'a>, Link) {
    let (link, mut peer) = Link::pair().unwrap();
    write(&mut peer, &hello(frames));
    let state = Host::new(ALICE, 0).snapshot();
    let session =
        LocalCollab::join(link, pair(ALICE), &state, audio.then(listen), LIMIT, 41).unwrap();
    let sent = read(&mut peer);
    assert_eq!(&sent[..5], b"DLCP\x01");
    assert_eq!(&sent[37..53], &ALICE.0.to_le_bytes());
    assert_eq!(&sent[53..69], &BOB.0.to_le_bytes());
    (session, peer)
}

fn play(generation: u64, seq: u64, frame: u64) -> Vec<u8> {
    let mut msg = vec![2];
    msg.extend(generation.to_le_bytes());
    msg.extend(seq.to_le_bytes());
    msg.extend(frame.to_le_bytes());
    msg.push(1);
    msg
}

#[test]
fn handshake_requires_matching_pair_epoch_and_geometry() {
    let state = Host::new(ALICE, 0).snapshot();
    for offset in [0, 4, 5, 21, 37, 53, 69, 73, 82] {
        let (link, mut peer) = Link::pair().unwrap();
        let mut msg = hello(0);
        msg[offset] ^= 0x80;
        write(&mut peer, &msg);
        assert!(matches!(
            LocalCollab::join(link, pair(ALICE), &state, None, LIMIT, 0),
            Err(Error::Protocol)
        ));
    }
}

#[test]
fn bad_frames_cancel_pending_play_and_close_the_link() {
    for bad in [
        vec![99],
        vec![3; 9],
        vec![4],
        play(1, 0, 500),
        play(1, 2, u64::MAX),
        play(2, 2, 500),
    ] {
        let (mut session, mut peer) = fixture(0, false);
        session.follow().unwrap();
        assert_eq!(read(&mut peer), [1, 1, 0, 0, 0, 0, 0, 0, 0]);
        write(&mut peer, &play(1, 1, 4800));
        position(&mut session, 1, 4800, true, Delivery::Pending);
        write(&mut peer, &bad);
        assert!(matches!(session.receive(), Err(Error::Protocol)));
        assert_eq!(session.mode(), Mode::Local);
        let mut host = Host::new(ALICE, 0);
        assert!(matches!(session.dispatch(&mut host), Err(Error::Closed)));
        assert!(host.actions.is_empty());
    }
}

#[test]
fn truncated_and_unbounded_messages_are_never_dispatched() {
    for bytes in [&[0, 0][..], &[255, 255], &[26, 0, 2, 1]] {
        let (mut session, mut peer) = fixture(0, false);
        peer.outbound.write_all(bytes).unwrap();
        drop(peer);
        assert!(matches!(
            session.receive(),
            Err(Error::Protocol | Error::Io(_))
        ));
        assert!(matches!(session.receive(), Err(Error::Closed)));
    }
}

#[test]
fn local_track_is_independent_of_monitor_negotiation() {
    for (frames, requested) in [
        (0, Sharing::Monitor),
        (128, Sharing::Monitor),
        (64, Sharing::LocalOnly),
    ] {
        let mut storage = [0.0; FRAMES];
        let (mut session, mut peer) = fixture(frames, false);
        let mut out = [7.0; FRAMES];
        assert!(matches!(
            session.render(&mut out),
            Err(Error::NotSubscribed)
        ));
        assert_eq!(out, [0.0; FRAMES]);
        let event = session.publish(&Host::new(ALICE, 1212).snapshot()).unwrap();
        assert_eq!(event.seq.get(), 42);
        assert_eq!(read(&mut peer)[0], 2);
        assert_eq!(
            session.start_take(FRAMES, &mut storage, requested).unwrap(),
            Sharing::LocalOnly
        );
        assert!(matches!(
            session.capture(&[0.75; FRAMES]),
            Ok(Captured::LocalOnly(_))
        ));
        assert_eq!(session.finish_take().unwrap().samples(), &[0.75; FRAMES]);
        session.disconnect();
        let mut data = vec![];
        peer.inbound.read_to_end(&mut data).unwrap();
        assert!(data.is_empty());
    }
}

#[test]
fn revoke_and_broken_write_preserve_the_local_take() {
    for broken in [false, true] {
        let mut storage = [0.0; FRAMES * 2];
        let (mut session, mut peer) = fixture(FRAMES as u16, false);
        assert_eq!(
            session
                .start_take(FRAMES, &mut storage, Sharing::Monitor)
                .unwrap(),
            Sharing::Monitor
        );
        let samples = [-0.0; FRAMES];
        let Captured::Published(p) = session.capture(&samples).unwrap() else {
            panic!()
        };
        if broken {
            let _closing = FORK_OR_CLOSE.lock().unwrap();
            drop(peer);
            assert!(matches!(session.send_audio(p), Err(Error::Io(_))));
        } else {
            session.revoke().unwrap();
            assert_eq!(read(&mut peer), [4]);
            assert!(matches!(session.send_audio(p), Err(Error::NotSubscribed)));
        }
        assert!(matches!(
            session.capture(&samples),
            Ok(Captured::LocalOnly(End::Revoked))
        ));
        assert!(
            session
                .finish_take()
                .unwrap()
                .samples()
                .iter()
                .all(|sample| sample.to_bits() == (-0.0f32).to_bits())
        );
    }
}

#[test]
fn withdrawal_discards_pcm_without_disabling_local_transport() {
    let (mut session, mut peer) = fixture(0, true);
    let mut msg = vec![3];
    msg.extend(0u64.to_le_bytes());
    msg.extend([0u8; 4 * FRAMES]);
    write(&mut peer, &msg);
    write(&mut peer, &[4]);
    assert!(matches!(
        session.receive(),
        Ok(Update::Audio {
            result: Ok(Arrival::Accepted),
            ..
        })
    ));
    assert!(matches!(session.receive(), Ok(Update::Revoked)));
    assert_eq!(session.report().unwrap().discarded_on_revoke, 1);
    let mut out = [1.0; FRAMES];
    assert!(session.render(&mut out).is_err());
    assert_eq!(out, [0.0; FRAMES]);
    session.publish(&Host::new(ALICE, 8000).snapshot()).unwrap();
    assert_eq!(read(&mut peer)[0], 2);
}
