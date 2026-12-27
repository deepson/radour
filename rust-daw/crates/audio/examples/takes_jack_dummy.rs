// SPDX-License-Identifier: GPL-3.0-or-later
//! Run only via tests/takes_jack_dummy.py in a private PipeWire namespace.
#[cfg(target_os = "linux")]
mod probe {
    use cpal::{
        platform::JackHost,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    };
    use daw_lab_audio::{
        capture::takes::{
            Alignment, Config, InputError, PassTable, Punch,
            group::{self, ArmSet, GroupFailure, GroupLimits, Manifest, Track},
            jack::{JackCapture, JackGroup, JackSession},
        },
        wave::WaveLayout,
    };
    use std::{
        env, fs,
        path::Path,
        process::Command,
        sync::{
            Arc,
            atomic::{
                AtomicBool, AtomicUsize,
                Ordering::{Acquire, Release},
            },
        },
        thread,
        time::{Duration, Instant},
    };

    type Device = <JackHost as HostTrait>::Device;
    const START: i64 = (1 << 32) + 171;
    const FRAMES: i64 = 48003;

    fn sample(frame: usize, channel: usize) -> f32 {
        // Encode the port and a rolling frame number in exact binary fractions.
        (((channel + 1) << 16) | (frame & 65535)) as f32 / 524288.
    }

    fn verify(path: &Path, channels: usize, frames: u64, punched: bool) {
        let mut reader = hound::WavReader::open(path).unwrap();
        assert_eq!(reader.duration() as u64, frames);
        assert_eq!(reader.spec().channels as usize, channels);
        assert_eq!(reader.spec().sample_rate, 48000);
        let mut first = 0;
        for (i, got) in reader.samples::<f32>().enumerate() {
            let got = got.unwrap();
            if i == 0 {
                first = (got * 524288.) as usize & 65535;
                if punched {
                    assert_eq!(first % 1024, 113);
                }
            }
            // Patch in reverse order to detect routing and interleaving errors.
            let source = i / channels;
            let skipped = if punched { (source / 1000) * 307 } else { 0 };
            let expected = sample(first + source + skipped, channels - 1 - i % channels);
            assert_eq!(
                got.to_bits(),
                expected.to_bits(),
                "sample {i}, expected {expected}, got {got}"
            );
        }
    }

    fn graph() -> String {
        let output = Command::new("jack_lsp").arg("-c").output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    }

    fn links<'a>(graph: &'a str, name: &str) -> Vec<&'a str> {
        let mut lines = graph.lines();
        assert!(lines.any(|s| s == name), "missing {name} in {graph}");
        lines
            .take_while(|line| line.starts_with(char::is_whitespace))
            .map(str::trim)
            .collect()
    }

    #[derive(Debug, Copy, Clone, PartialEq)]
    enum Case {
        Complete,
        Loop,
        Aligned,
        Manual,
        Abort,
        Corrupt,
        Shutdown,
    }

    fn patch(
        channels: usize,
        inputs: &[String],
    ) -> (<Device as DeviceTrait>::Stream, Arc<AtomicBool>) {
        assert_eq!(inputs.len(), channels);
        let device = Device::default_output_device("RadourProbe", false, false).unwrap();
        let outputs: Vec<_> = (0..channels)
            .map(|i| format!("RadourProbe_out:out_{i}"))
            .collect();
        let counter = Arc::new(AtomicUsize::new(0));
        let corrupt = Arc::new(AtomicBool::new(false));
        let (position, fault) = (counter.clone(), corrupt.clone());
        let mut frame = 0;
        let output = device
            .build_output_stream(
                cpal::StreamConfig {
                    channels: channels as u16,
                    sample_rate: 48000,
                    buffer_size: cpal::BufferSize::Default,
                },
                move |block: &mut [f32], _| {
                    let fail = fault.load(Acquire);
                    for row in block.chunks_exact_mut(channels) {
                        for (ch, out) in row.iter_mut().enumerate() {
                            *out = if fail && ch == 0 {
                                33.
                            } else {
                                sample(frame, ch)
                            };
                        }
                        frame += 1;
                    }
                    position.store(frame, Release);
                },
                |_| {},
                None,
            )
            .unwrap();
        let before = graph();
        for port in inputs.iter().chain(&outputs) {
            assert!(
                links(&before, port).is_empty(),
                "automatic connection on {port}"
            );
        }
        for (source, sink) in outputs.iter().rev().zip(inputs) {
            assert!(
                Command::new("jack_connect")
                    .args([source, sink])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let after = graph();
        for (source, sink) in outputs.iter().rev().zip(inputs) {
            assert_eq!(links(&after, sink), [source.as_str()]);
        }
        output.play().unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while counter.load(Acquire) < 8192 {
            assert!(Instant::now() < deadline, "source did not start");
            thread::sleep(Duration::from_millis(5));
        }
        (output, corrupt)
    }

    fn drive<R>(take: &mut JackSession<R>, case: Case, corrupt: &AtomicBool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(8);
        assert_eq!(take.poll().accepted, 0);
        take.record().unwrap();
        assert!(take.record().is_err());
        let mut triggered = false;
        loop {
            let status = take.poll();
            if status.stopping {
                break;
            }
            if status.accepted >= 8192
                && !triggered
                && (case != Case::Manual || !status.accepted.is_multiple_of(1000))
            {
                triggered = true;
                match case {
                    Case::Complete | Case::Loop | Case::Aligned => {}
                    Case::Manual => take.request_stop(),
                    Case::Abort => return true,
                    Case::Corrupt => corrupt.store(true, Release),
                    Case::Shutdown => fs::write("stop-private-server", b"stop").unwrap(),
                }
            }
            assert!(Instant::now() < deadline, "capture stalled: {status:?}");
            thread::sleep(Duration::from_millis(5));
        }
        triggered
    }

    fn run(channels: usize, case: Case) {
        let dest = format!("take-{channels}-{case:?}.wav");
        let config = Config {
            rate: 48000,
            channels: channels as u16,
            max_block: 2048,
            queue_frames: 65536,
            start: START,
            end: match case {
                Case::Complete => Some(START + FRAMES),
                Case::Loop => Some(START + 113 + 4 * 1307 + 500),
                _ => None,
            },
        };
        let punched = matches!(
            case,
            Case::Loop | Case::Manual | Case::Corrupt | Case::Shutdown
        );
        let mut take = if punched {
            JackCapture::prepare_punched(
                &dest,
                config,
                Punch {
                    start: START + 113,
                    end: Some(START + 1113),
                    repeat_every: Some(1307),
                },
            )
        } else {
            JackCapture::prepare(&dest, config)
        }
        .unwrap();
        let inputs: Vec<_> = take.port_hints().collect();
        let (output, corrupt) = patch(channels, &inputs);
        let triggered = drive(&mut take, case, &corrupt);
        if case == Case::Abort {
            assert!(triggered);
            take.abort().unwrap();
            assert!(!Path::new(&dest).exists());
            println!("PASS Abort {channels} inputs, no published file");
            return;
        }
        assert!(!Path::new(&dest).exists());
        let result = take.finish();
        drop(output);
        if matches!(case, Case::Complete | Case::Loop | Case::Manual) {
            let take = result.unwrap();
            if case == Case::Complete {
                assert_eq!(take.progress.written as i64, FRAMES);
            } else if case == Case::Loop {
                assert_eq!(take.progress.received, 113 + 4 * 1307 + 500);
                assert_eq!(take.progress.written, 4500);
                assert_eq!(take.passes.len(), 5);
                assert_eq!(take.passes.get(4).unwrap().source, 4000..4500);
            } else {
                assert!(triggered && take.progress.written >= 8192);
            }
            if punched {
                assert_eq!(PassTable::read(&take.path).unwrap(), take.passes);
                let last = take.passes.iter().next_back().unwrap();
                println!("PASS {case:?} {} passes, last {last:?}", take.passes.len());
            }
            verify(&take.path, channels, take.progress.written, punched);
            println!(
                "PASS {case:?} {channels} inputs, {} samples, zero automatic connections",
                take.progress.written * channels as u64
            );
        } else {
            let failure = result.unwrap_err();
            assert!(triggered && !Path::new(&dest).exists());
            let loss = failure.progress.loss.unwrap();
            assert_eq!(loss.expected, START + failure.progress.received as i64);
            if case == Case::Corrupt {
                assert_eq!(loss.cause, InputError::Sample);
            } else {
                assert!(matches!(
                    loss.cause,
                    InputError::Disconnected | InputError::Stalled | InputError::Xrun
                ));
            }
            let recovery = failure.partial.unwrap();
            let saved = format!("saved-{case:?}.wav");
            recovery.save_as(&saved).unwrap();
            assert_eq!(PassTable::read(&saved).unwrap(), recovery.passes());
            verify(Path::new(&saved), channels, recovery.frames(), punched);
            println!(
                "PASS {case:?} {channels} inputs, {loss:?}, {} frames recovered",
                recovery.frames()
            );
        }
    }

    fn selection(channels: usize) -> ArmSet {
        let track = |id: &str, inputs| Track {
            id: id.into(),
            inputs,
            armed: false,
            record_safe: false,
        };
        let tracks = match channels {
            2 => vec![
                track("left", vec![0]),
                track("safe", vec![0, 1]),
                track("right", vec![1]),
            ],
            6 => vec![
                track("left", vec![0]),
                track("safe", vec![2, 3]),
                track("room", vec![5, 1]),
                track("right", vec![4]),
            ],
            _ => unreachable!(),
        };
        let ids: Vec<_> = tracks.iter().map(|t| t.id.clone()).collect();
        let mut arm = ArmSet::new(channels as u16, tracks).unwrap();
        arm.set_record_safe("safe", true).unwrap();
        let report = arm
            .arm_group(&ids.iter().map(String::as_str).collect::<Vec<_>>(), true)
            .unwrap();
        assert_eq!(report.protected, ["safe"]);
        arm
    }

    fn verify_group(dest: &Path, arm: &ArmSet, case: Case, frames: u64) {
        let manifest = Manifest::read(dest).unwrap();
        let aligned = case == Case::Aligned;
        let start = START + if aligned { 150 * 1024 + 113 } else { 0 };
        assert_eq!(manifest.start, start);
        assert_eq!(manifest.frames, frames);
        assert_eq!(manifest.arming().unwrap(), *arm);
        assert_eq!(manifest.files.len() + 1, arm.tracks().len());
        assert!(!dest.join("track-0002.wav").exists());
        let mut origin = None;
        let mut count = 0;
        for (track, file) in arm.tracks().iter().filter(|t| t.armed).zip(&manifest.files) {
            assert_eq!(file.id, track.id);
            let path = dest.join(&file.name);
            let mut wav = fs::File::open(&path).unwrap();
            let layout = WaveLayout::inspect(&mut wav).unwrap();
            assert_eq!(layout.time_reference(&mut wav).unwrap(), Some(start as u64));
            let mut reader = hound::WavReader::open(&path).unwrap();
            let mut pcm = reader.samples::<f32>();
            for frame in 0..frames as usize {
                for &port in &track.inputs {
                    let got = pcm.next().unwrap().unwrap();
                    let first = *origin.get_or_insert((got * 524288.) as usize & 65535);
                    let channel = usize::from(arm.inputs() - 1 - port);
                    assert_eq!(
                        got.to_bits(),
                        sample(first + frame, channel).to_bits(),
                        "track {} port {port}, frame {frame}",
                        track.id
                    );
                    count += 1;
                }
            }
            assert!(pcm.next().is_none());
        }
        let offset = origin.unwrap() % 1024;
        assert_eq!(offset, if aligned { 113 + 281 } else { 0 });
        println!(
            "PASS group {case:?} {} inputs, {} tracks, {frames} frames, {count} samples, first offset {offset}, no auto-links",
            arm.inputs(),
            manifest.files.len()
        );
    }

    fn run_group(channels: usize, case: Case) {
        let dir = format!("group-{channels}-{case:?}");
        let dest = Path::new(&dir);
        let arm = selection(channels);
        // More than three seconds of pre-roll prove the watchdog tracks
        // physical callbacks. The final JACK block has one selected frame.
        const PREROLL: i64 = 150 * 1024;
        const OUT: i64 = START + PREROLL + 14 * 1024 + 1 - 281;
        const IN: i64 = START + PREROLL + 113;
        let config = Config {
            rate: 48000,
            channels: channels as u16,
            max_block: 2048,
            queue_frames: 65536,
            start: START,
            end: match case {
                Case::Complete => Some(START + FRAMES),
                Case::Aligned => Some(OUT),
                _ => None,
            },
        };
        let mut take = if case == Case::Aligned {
            JackGroup::prepare_aligned(
                dest,
                config,
                &arm,
                IN,
                Alignment::ExistingMaterial {
                    capture: 281,
                    playback: 148,
                },
            )
        } else {
            JackGroup::prepare(dest, config, &arm)
        }
        .unwrap();
        let inputs: Vec<_> = take.port_hints().collect();
        let (output, corrupt) = patch(channels, &inputs);
        let triggered = drive(&mut take, case, &corrupt);
        assert!(!dest.exists());
        if case == Case::Abort {
            assert!(triggered);
            take.abort().unwrap();
            assert!(!dest.exists());
            println!("PASS group Abort {channels} inputs, no published directory");
            return;
        }
        let result = take.finish();
        drop(output);
        if matches!(case, Case::Corrupt | Case::Shutdown) {
            let GroupFailure::Capture(failure) = result.unwrap_err() else {
                panic!("unexpected group publication error");
            };
            assert!(triggered && !dest.exists());
            let loss = failure.progress.loss.unwrap();
            assert_eq!(loss.expected, START + failure.progress.received as i64);
            if case == Case::Corrupt {
                assert_eq!(loss.cause, InputError::Sample);
            } else {
                assert!(matches!(
                    loss.cause,
                    InputError::Disconnected | InputError::Stalled | InputError::Xrun
                ));
            }
            let prefix = failure.partial.unwrap();
            let spool = prefix.path().parent().unwrap();
            let restored = format!("saved-group-{case:?}");
            let info = group::recover_group(spool, &restored, GroupLimits::default()).unwrap();
            assert!(info.recovered && info.partial);
            assert_eq!(info.frames, prefix.frames());
            assert!(!dest.exists());
            println!("PASS group recovery after {loss:?}");
            verify_group(Path::new(&restored), &arm, case, info.frames);
        } else {
            let saved = result.unwrap();
            let frames = saved.progress.written;
            match case {
                Case::Complete => assert_eq!(frames, FRAMES as u64),
                Case::Aligned => assert_eq!(frames, (OUT - IN) as u64),
                Case::Manual => assert!(triggered && frames >= 8192),
                _ => unreachable!(),
            }
            verify_group(&saved.path, &arm, case, frames);
        }
    }

    pub fn private() {
        // The outer launcher mounts this binary and nothing from the host
        // project or user profile. Refuse an ordinary cargo run.
        assert_eq!(env::current_exe().unwrap(), Path::new("/takes-dummy"));
        assert_eq!(env::current_dir().unwrap(), Path::new("/tmp/takes"));
        assert_eq!(env::var("XDG_RUNTIME_DIR").unwrap(), "/tmp/takes/runtime");
        assert_eq!(env::var("HOME").unwrap(), "/tmp/takes/home");
        assert_eq!(env::var("JACK_NO_START_SERVER").unwrap(), "1");
        assert!(!Path::new("/dev/snd").exists());
        let config = Config {
            rate: 48000,
            channels: 2,
            max_block: 2048,
            queue_frames: 4096,
            start: 0,
            end: None,
        };
        let invalid = "invalid.wav";
        assert!(
            JackCapture::prepare(
                invalid,
                Config {
                    rate: 44100,
                    ..config
                }
            )
            .is_err()
        );
        assert!(
            JackCapture::prepare(
                invalid,
                Config {
                    max_block: 1,
                    ..config
                }
            )
            .is_err()
        );
        assert!(!Path::new(invalid).exists());
        println!("PASS incompatible sample rate and period rejected");
        if env::args().nth(1).as_deref() == Some("--group") {
            let arm = selection(2);
            for invalid in [
                Config {
                    rate: 44100,
                    ..config
                },
                Config {
                    max_block: 1,
                    ..config
                },
            ] {
                assert!(JackGroup::prepare("invalid-group", invalid, &arm).is_err());
                assert!(!Path::new("invalid-group").exists());
                assert!(!fs::read_dir(".").unwrap().any(|e| {
                    e.unwrap()
                        .file_name()
                        .as_encoded_bytes()
                        .starts_with(b".radour-group-")
                }));
            }
            println!("PASS group incompatible sample rate and period rejected, no spool");
            run_group(2, Case::Complete);
            run_group(6, Case::Complete);
            run_group(6, Case::Aligned);
            run_group(2, Case::Manual);
            run_group(6, Case::Abort);
            run_group(6, Case::Corrupt);
            run_group(6, Case::Shutdown);
            return;
        }
        run(2, Case::Complete);
        run(6, Case::Complete);
        run(6, Case::Loop);
        run(2, Case::Manual);
        run(6, Case::Abort);
        run(2, Case::Corrupt);
        run(6, Case::Shutdown);
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    probe::private();
    #[cfg(not(target_os = "linux"))]
    panic!("Linux with PipeWire JACK is required")
}
