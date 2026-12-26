// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use daw_control::live_mic::pipe::{Listener, Source};
use daw_control::local_collab::Link;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::process::{self, Child, Command, Stdio};

const N: usize = 96;
const PERIOD: usize = 64;
const TICKS: usize = 1536;
const SRC: u64 = 1001;
const DST: u64 = 1000;

fn clocked() -> Plan {
    plan(config(N, 8, 3), Some(span(SRC, DST)))
}

fn listen(link: Link) {
    let p = clocked();
    let mut pipe = Listener::join(link, p).unwrap();
    let mut m = Monitor::new(p).unwrap();
    let mut silent = 0;
    let mut out = [0.0; PERIOD];
    for tick in 0..TICKS {
        let batch = pipe.receive().unwrap();
        for packet in batch {
            for (i, s) in packet.pcm.iter().enumerate() {
                assert_eq!(s.to_bits(), value(packet.seq as usize * N + i).to_bits());
            }
            heap::start();
            let status = m.push(packet);
            assert_eq!(heap::stop(), 0);
            match packet.seq {
                80 => assert_eq!(status, Err(Error::Late)),
                18 => assert!(matches!(status, Ok(Arrival::Accepted | Arrival::Duplicate))),
                _ => assert_eq!(status, Ok(Arrival::Accepted)),
            }
        }
        heap::start();
        let reply = m.render(&mut out).unwrap();
        assert_eq!(heap::stop(), 0);
        for (i, actual) in out.iter().enumerate() {
            let at = (tick * PERIOD + i) as u64;
            if at < 385 {
                assert_eq!(actual.to_bits(), 0);
                continue;
            }
            let reference = expected(at - 385, SRC, DST, |f| {
                matches!(f / N as u64, 5 | 80 | 135 | 136)
            });
            match reference {
                None => {
                    silent += 1;
                    assert_eq!(actual.to_bits(), 0, "gap at {at}");
                }
                Some(v) => assert!((*actual - v).abs() <= 2e-7, "{at}: {actual} vs {v}"),
            }
        }
        assert_eq!(reply.silent_frames, silent);
        pipe.reply(reply).unwrap();
    }
    let report = m.report();
    assert!(report.reordered > 0);
    assert_eq!(report.longest_gap, 2);
    assert_eq!(report.duplicates, 1);
    assert_eq!(report.outside, 0);
    assert_eq!(report.invalid, 0);
    println!(
        "Listener pid={}, reordered={}, duplicate={}, longest gap={}, heap=0",
        process::id(),
        report.reordered,
        report.duplicates,
        report.longest_gap
    );
}

fn produce(link: Link) {
    let p = clocked();
    let mut pipe = Source::join(link, p).unwrap();
    let count = TICKS * PERIOD * SRC as usize / (N * DST as usize) + 1;
    let pcm: Vec<_> = (0..count * N).map(value).collect();
    let mut take = vec![0.0; pcm.len()];
    let mut capture = Capture::start(stream(48000), N, 0, &mut take).unwrap();
    let mut local = [0.; N];
    let mut seq = 0;
    let mut pending = Vec::with_capacity(8);
    let mut batch = Vec::with_capacity(8);
    let mut observed = Vec::new();
    let mut status = Feedback::default();
    for tick in 0..TICKS {
        let now = (tick * PERIOD) as u64;
        loop {
            let ready = p.local_frame(((seq + 1) * N) as u64).unwrap();
            if ready > now {
                break;
            }
            let block = &pcm[seq * N..][..N];
            heap::start();
            let Captured::Published(packet) = capture.capture(block).unwrap() else {
                panic!()
            };
            bypass(block, &mut local).unwrap();
            assert_eq!(heap::stop(), 0);
            bits(&local, block);
            // Queue only completed source blocks. All delays are listener
            // frames. The test clock never depends on scheduler or pipe speed.
            let jitter = if seq == 80 {
                720
            } else {
                [144, 0, 20, 96, 0, 30, 0, 144][seq % 8]
            };
            if !matches!(seq, 5 | 135 | 136) {
                pending.push((ready + jitter, packet));
                if seq == 18 {
                    pending.push((ready + jitter, packet));
                }
            }
            seq += 1;
        }
        batch.clear();
        pending.retain(|&(arrival, pkt)| {
            if arrival <= now {
                batch.push(pkt);
                false
            } else {
                true
            }
        });
        let f = pipe.send(&batch).unwrap();
        assert_eq!(f.latency_frames, 385);
        assert_eq!(f.local_frames, now + PERIOD as u64);
        assert!(f.buffered <= 8 && f.peak_buffered <= 8);
        assert_eq!(f.end, None);
        if f.lost != status.lost {
            assert_eq!(f.lost, status.lost + 1);
            observed.push(f.last_gap.unwrap());
        }
        status = f;
    }
    bits(capture.finish().samples(), &pcm[..seq * N]);
    assert_eq!(observed, [5, 80, 135, 136]);
    assert_eq!((status.lost, status.late), (4, 1));
    println!(
        "Source pid={}, local={} exact, periods={TICKS}, gaps={observed:?}, {status:?}",
        process::id(),
        seq * N
    );
}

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
fn two_process_pcm() {
    run_pair("ipc::two_process_pcm", produce, listen);
}

pub(super) fn run_pair(test: &str, produce: fn(Link), listen: fn(Link)) {
    const ROLE: &str = "DAWLAB_SYNTHETIC_LISTENER";
    if std::env::var(ROLE).as_deref() == Ok("yes") {
        // libtest prints to stdout. Only the child uses stderr as a pipe.
        listen(Link {
            inbound: io::stdin().as_fd().try_clone_to_owned().unwrap().into(),
            outbound: io::stderr().as_fd().try_clone_to_owned().unwrap().into(),
        });
        return;
    }
    let (here, there) = Link::pair().unwrap();
    let mut guest = Guest(Some(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture", "--test-threads=1"])
            .env_clear()
            .env(ROLE, "yes")
            .stdin(there.inbound)
            .stderr(there.outbound)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    let pid = guest.0.as_ref().unwrap().id();
    assert_ne!(pid, process::id());
    produce(here);
    let result = guest.0.take().unwrap().wait_with_output().unwrap();
    let log = String::from_utf8(result.stdout).unwrap();
    assert!(
        result.status.success() && log.contains(&format!("Listener pid={pid},")),
        "{log}"
    );
    println!("{log}");
}

// Independent wire fixture for the measured 1001:1000 source.
fn hello(sender: bool) -> Vec<u8> {
    let mut buf = b"DLMI\x01".to_vec();
    buf.push(u8::from(sender));
    for n in [49u128, 11, 22, 17] {
        buf.extend(n.to_le_bytes());
    }
    for _ in 0..2 {
        buf.extend(48000u32.to_le_bytes());
    }
    buf.extend(SRC.to_le_bytes());
    buf.extend(DST.to_le_bytes());
    buf.extend((N as u16).to_le_bytes());
    buf.extend([8, 3]);
    buf.extend(4u32.to_le_bytes());
    buf
}

#[test]
fn incompatible_clocks_epoch_or_buffering_fail_before_pcm() {
    for index in [0, 4, 5, 6, 22, 38, 54, 70, 74, 78, 86, 94, 96, 97, 98] {
        let (here, mut peer) = Link::pair().unwrap();
        let mut data = hello(true);
        data[index] ^= 1;
        peer.outbound.write_all(&data).unwrap();
        assert!(Listener::join(here, clocked()).is_err());
    }
}

#[test]
fn partial_or_nonfinite_batches_never_publish_their_first_packet() {
    for case in 0..3 {
        let (here, mut peer) = Link::pair().unwrap();
        peer.outbound.write_all(&hello(true)).unwrap();
        let mut listener = Listener::join(here, clocked()).unwrap();
        let mut frame = vec![0u8; 1 + 2 * (8 + 4 * N)];
        frame[0] = 2;
        match case {
            0 => {
                frame[0] = 9;
            }
            1 => {
                frame.pop();
            }
            _ => {
                let n = frame.len();
                frame[n - 4..].copy_from_slice(&f32::NAN.to_le_bytes());
            }
        }
        peer.outbound.write_all(&frame).unwrap();
        drop(peer.outbound);
        assert!(listener.receive().is_err());
        assert!(listener.receive().is_err());
    }
}

#[test]
fn truncated_and_inconsistent_feedback_closes_the_stream() {
    for case in 0..6 {
        let (here, mut peer) = Link::pair().unwrap();
        peer.outbound.write_all(&hello(false)).unwrap();
        let mut source = Source::join(here, clocked()).unwrap();
        let mut got = [0; 102];
        peer.inbound.read_exact(&mut got).unwrap();
        assert_eq!(got.as_slice(), hello(true));
        let mut reply = [385u64, 512, 0, 1, 2, 2, 0, 0, 0, 0];
        match case {
            0 => reply[0] = 384,
            1 => reply[2] = 128,
            2 => reply[4] = 9,
            3 => reply[7] = 7,
            4 => reply[9] = 42,
            _ => {}
        }
        let mut data: Vec<_> = reply.into_iter().flat_map(u64::to_le_bytes).collect();
        if case == 5 {
            data.pop();
        }
        peer.outbound.write_all(&data).unwrap();
        drop(peer.outbound);
        assert!(source.send(&[]).is_err());
        assert!(source.send(&[]).is_err());
    }
}

#[test]
fn old_feedback_stops_publication_but_not_the_local_take() {
    let (here, mut peer) = Link::pair().unwrap();
    peer.outbound.write_all(&hello(false)).unwrap();
    let mut source = Source::join(here, clocked()).unwrap();
    let mut storage = [0.; N * 3];
    let mut capture = Capture::start(stream(48000), N, 0, &mut storage).unwrap();
    let pcm: [f32; N * 3] = std::array::from_fn(value);
    for (tick, block) in pcm.as_chunks::<N>().0.iter().enumerate() {
        let Captured::Published(p) = capture.capture(block).unwrap() else {
            panic!()
        };
        if tick < 2 {
            for w in [385u64, 64, 0, 1, 1, 0, 0, 0, 0, 0] {
                peer.outbound.write_all(&w.to_le_bytes()).unwrap();
            }
        }
        let echo = source.send(&[p]);
        if tick == 0 {
            assert_eq!(echo.unwrap().local_frames, 64);
        } else {
            assert!(echo.is_err());
        }
        // A missing second-tick check must fail before attempting a third read.
    }
    bits(capture.finish().samples(), &pcm);
}
