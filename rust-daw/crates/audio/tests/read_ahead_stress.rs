// SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic playback only. Driver-side checks cover the whole borrowed
//! period, channel order, the untouched guard, and this thread's allocator.
use daw_lab_audio::read_ahead::{Error, FillError, Pass, Playback, Worker, prepare};
#[path = "support/realtime.rs"]
mod realtime;

const PAGE: usize = 127;
const CHANNELS: usize = 6;
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

fn signal(turn: i64, ch: usize, at: i64) -> f32 {
    // Exact, distinct binary fractions for these passes, channels and frames.
    let x = (turn * 65_536 + ch as i64 * 8_192 + at + 1) as f32 / 16_777_216.;
    if ch.is_multiple_of(2) { x } else { -x }
}

fn fill(worker: &mut Worker, turn: i64) -> bool {
    worker
        .fill::<()>(|ch, at, out| {
            for (i, sample) in out.iter_mut().enumerate() {
                *sample = signal(turn, ch, at + i as i64);
            }
            Ok(out.len())
        })
        .unwrap()
}

fn top_up(worker: &mut Worker, turn: i64, depth: usize) {
    for _ in 0..=depth {
        if !fill(worker, turn) {
            return;
        }
    }
    panic!("worker exceeded its page budget");
}

fn primed(playback: &mut Playback, pass: Pass, at: i64, expected: Result<(), Error>) {
    let mut result = Ok(());
    let ops = realtime::measure(|| {
        result = playback.prime(pass, at);
    });
    assert_eq!(ops, 0);
    assert_eq!(result, expected);
}

fn checked(
    playback: &mut Playback,
    pass: Pass,
    at: i64,
    n: usize,
    expected: Result<(), Error>,
    reference: impl Fn(usize, i64) -> f32,
) {
    let mut block = [[f32::NAN; PAGE + 1]; CHANNELS];
    let mut planes = block.each_mut().map(|p| &mut p[..n]);
    let mut result = Ok(());
    let ops = realtime::measure(|| {
        result = playback.render(pass, at, &mut planes);
    });
    assert_eq!(ops, 0);
    assert_eq!(result, expected, "at {at} n {n} pass {pass:?}");
    for (ch, plane) in block.iter().enumerate() {
        for (i, &got) in plane[..n].iter().enumerate() {
            let frame = at + i as i64;
            let want = if expected.is_ok() {
                reference(ch, frame)
            } else {
                0.
            };
            assert_eq!(got.to_bits(), want.to_bits(), "ch {ch} frame {frame}");
        }
        assert!(plane[n..].iter().all(|v| v.is_nan()));
    }
}

#[test]
fn repeated_full_queue_seeks_and_disk_interruptions_preserve_every_selected_sample() {
    const TURNS: i64 = 128;
    let mut verified = 0;
    for depth in [2, 3, 7] {
        let (mut worker, mut playback) = prepare(CHANNELS, PAGE, depth).unwrap();
        let mut previous = worker.locate(0).unwrap();
        let mut prior_start = 0;
        for turn in 1..=TURNS {
            top_up(&mut worker, turn - 1, depth);
            let start = if turn % 3 == 0 {
                prior_start
            } else {
                (turn * 997) % 1024
            };
            let skipped = worker.locate(start).unwrap();
            let pass = worker.locate(start).unwrap();
            // The old head, possibly half used, still owns one pool slot.
            assert!(!worker.fill::<()>(|_, _, _| unreachable!()).unwrap());
            primed(&mut playback, pass, start, Err(Error::Starved));
            let exact = |ch, at| signal(turn, ch, at);
            checked(
                &mut playback,
                previous,
                prior_start,
                1,
                Err(Error::Replaced),
                exact,
            );
            checked(
                &mut playback,
                skipped,
                start,
                PAGE,
                Err(Error::Replaced),
                exact,
            );
            // Dirty all buffers. The final channel fails before publication.
            let error = worker.fill(|ch, at, out| {
                assert_eq!(at, start);
                out.fill(-777.);
                if ch != CHANNELS - 1 {
                    Ok(out.len())
                } else if turn % 2 == 0 {
                    Err("disk")
                } else {
                    Ok(out.len() - 1)
                }
            });
            assert!(matches!(
                error,
                Err(FillError::Short {
                    channel: 5,
                    received: 126,
                    ..
                }) | Err(FillError::Source {
                    channel: 5,
                    error: "disk",
                    ..
                })
            ));
            checked(&mut playback, pass, start, 17, Err(Error::Starved), exact);
            assert!(fill(&mut worker, turn));
            let mut at = start + PAGE as i64 - 2;
            checked(&mut playback, pass, at, 13, Err(Error::Starved), exact);
            assert!(fill(&mut worker, turn));
            // Alternate an offline retry and a real-time advance after a
            // missed period. Never slide the later audio over the gap.
            if turn % 2 == 0 {
                at += 13;
            }
            for n in [13, 1, 127, 2, 63, 117, 5, 120, 27] {
                top_up(&mut worker, turn, depth);
                checked(&mut playback, pass, at, n, Ok(()), exact);
                verified += n * CHANNELS;
                at += n as i64;
            }
            previous = pass;
            prior_start = start;
        }
    }
    assert_eq!(verified, 475 * CHANNELS * TURNS as usize * 3);
    eprintln!(
        "{} seek cycles, {verified} exact samples, zero callback allocator operations",
        TURNS * 3
    );
}

#[test]
fn delayed_last_channel_does_not_block_or_publish_a_partial_period() {
    use std::{sync::mpsc::sync_channel, thread};
    let (mut worker, mut playback) = prepare(CHANNELS, PAGE, 2).unwrap();
    let pass = worker.locate(0).unwrap();
    assert!(fill(&mut worker, 3));
    let (started, waiting) = sync_channel(1);
    let (release, permit) = sync_channel(1);
    let disk = thread::spawn(move || {
        assert!(
            worker
                .fill::<()>(|ch, at, out| {
                    if ch == CHANNELS - 1 {
                        started.send(()).unwrap();
                        permit
                            .recv_timeout(TIMEOUT)
                            .expect("playback waited on the disk");
                    }
                    for (i, x) in out.iter_mut().enumerate() {
                        *x = signal(3, ch, at + i as i64);
                    }
                    Ok(out.len())
                })
                .unwrap()
        );
    });
    waiting.recv_timeout(TIMEOUT).unwrap();
    let exact = |ch, at| signal(3, ch, at);
    for _ in 0..128 {
        checked(&mut playback, pass, 126, PAGE, Err(Error::Starved), exact);
    }
    release.send(()).unwrap();
    disk.join().unwrap();
    checked(&mut playback, pass, 126, PAGE, Ok(()), exact);
    checked(&mut playback, pass, 253, 1, Ok(()), exact);
    checked(&mut playback, pass, 254, 1, Err(Error::Replaced), exact);
}

#[test]
fn full_maximum_depth_is_retired_in_one_stopped_prime() {
    const DEPTH: usize = 512;
    let (mut worker, mut playback) = prepare(CHANNELS, PAGE, DEPTH).unwrap();
    worker.locate(0).unwrap();
    top_up(&mut worker, 1, DEPTH);
    let latest = worker.locate(410).unwrap();
    primed(&mut playback, latest, 410, Err(Error::Starved));
    for _ in 0..DEPTH {
        assert!(fill(&mut worker, 2));
    }
    assert!(!fill(&mut worker, 2));
    checked(&mut playback, latest, 411, PAGE, Ok(()), |ch, at| {
        signal(2, ch, at)
    });
}

#[test]
fn short_last_wav_then_retry_seek_to_eof_and_back_keep_the_absolute_timeline() {
    use daw_lab_audio::region::{
        PreparedRegion, RegionControls,
        disk::{Channel, DiskPlaylist},
        playlist::{Placement, PreparedPlaylist},
    };
    use std::io::{Seek, SeekFrom, Write};
    const START: i64 = 41;
    const LEN: i64 = 265;
    const END: i64 = START + LEN;
    let mut files = Vec::new();
    let mut channels = Vec::new();
    for ch in 0..CHANNELS {
        let mut file = tempfile::tempfile().unwrap();
        let mut writer = hound::WavWriter::new(
            &mut file,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        for frame in 0..LEN {
            writer.write_sample(signal(9, ch, frame)).unwrap();
        }
        writer.finalize().unwrap();
        channels.push(Channel {
            file: ch,
            channel: 0,
            offset: 0,
            gain: 1.,
        });
        files.push(file);
    }
    let mut last = files[CHANNELS - 1].try_clone().unwrap();
    let region = PreparedRegion::new(RegionControls {
        length: LEN,
        ticks_per_sample: 5880,
        scale: 1.,
        opaque: true,
        envelope: None,
        fade_in: None,
        fade_out: None,
    })
    .unwrap();
    let plan = PreparedPlaylist::new(
        vec![Placement {
            start: START,
            layer: 0,
            audible: true,
            fades: [0; 2],
            region,
        }],
        8,
    )
    .unwrap();
    let mut disk = DiskPlaylist::new(plan, files, vec![channels], 48000, CHANNELS, PAGE).unwrap();
    let (mut worker, mut playback) = prepare(CHANNELS, PAGE, 2).unwrap();
    let at = END - 8;
    let pass = worker.locate(at).unwrap();
    let exact = |ch, t| {
        if (START..END).contains(&t) {
            signal(9, ch, t - START)
        } else {
            0.
        }
    };
    // The open layouts are valid. Remove one byte from only the last
    // channel while rendering a page straddling the real source boundary.
    let bytes = last.metadata().unwrap().len();
    last.set_len(bytes - 1).unwrap();
    assert!(matches!(disk.fill(&mut worker),
        Err(FillError::Source { channel: 5, start, .. }) if start == at
    ));
    checked(&mut playback, pass, at, PAGE, Err(Error::Starved), exact);
    last.seek(SeekFrom::Start(bytes - 4)).unwrap();
    last.write_all(&signal(9, CHANNELS - 1, LEN - 1).to_le_bytes())
        .unwrap();
    assert!(disk.fill(&mut worker).unwrap());
    assert!(disk.fill(&mut worker).unwrap());
    checked(&mut playback, pass, at, 17, Ok(()), exact);
    // A real end-of-clip gap is a successful period of silence. Unlike
    // starvation, it does advance the accepted position.
    for target in [END, END + 1, 1_000_000_000, END - 1, 0, START, START + 11] {
        let next = worker.locate(target).unwrap();
        primed(&mut playback, next, target, Err(Error::Starved));
        assert!(disk.fill(&mut worker).unwrap());
        assert!(disk.fill(&mut worker).unwrap());
        assert!(!disk.fill(&mut worker).unwrap());
        checked(&mut playback, next, target, 1, Ok(()), exact);
        checked(&mut playback, next, target, 1, Err(Error::Behind), exact);
        checked(&mut playback, next, target + 1, PAGE, Ok(()), exact);
    }
}
