// SPDX-License-Identifier: GPL-3.0-or-later
//! Run only via tests/takes_jack_dummy.py in a private PipeWire namespace.
#[cfg(target_os = "linux")]
mod probe {
    use cpal::{
        platform::JackHost,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    };
    use daw_lab_audio::capture::takes::{Config, InputError, jack::JackCapture};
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

    fn verify(path: &Path, channels: usize, frames: u64) {
        let mut reader = hound::WavReader::open(path).unwrap();
        assert_eq!(reader.duration() as u64, frames);
        assert_eq!(reader.spec().channels as usize, channels);
        assert_eq!(reader.spec().sample_rate, 48000);
        let mut first = 0;
        for (i, got) in reader.samples::<f32>().enumerate() {
            let got = got.unwrap();
            if i == 0 {
                first = (got * 524288.) as usize & 65535;
            }
            // Patch in reverse order to detect routing and interleaving errors.
            let expected = sample(first + i / channels, channels - 1 - i % channels);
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
        Manual,
        Abort,
        Corrupt,
        Shutdown,
    }

    fn run(channels: usize, case: Case) {
        let dest = format!("take-{channels}-{case:?}.wav");
        let config = Config {
            rate: 48000,
            channels: channels as u16,
            max_block: 2048,
            queue_frames: 65536,
            start: START,
            end: (case == Case::Complete).then_some(START + FRAMES),
        };
        let mut take = JackCapture::prepare(&dest, config).unwrap();
        let inputs: Vec<_> = take.port_hints().collect();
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
        for (source, sink) in outputs.iter().rev().zip(&inputs) {
            assert!(
                Command::new("jack_connect")
                    .args([source, sink])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let after = graph();
        for (source, sink) in outputs.iter().rev().zip(&inputs) {
            assert_eq!(links(&after, sink), [source.as_str()]);
        }
        output.play().unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while counter.load(Acquire) < 8192 {
            assert!(Instant::now() < deadline, "source did not start");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(take.poll().accepted, 0);
        take.record().unwrap();
        assert!(take.record().is_err());
        let mut triggered = false;
        loop {
            let status = take.poll();
            if status.stopping {
                break;
            }
            if status.accepted >= 8192 && !triggered {
                triggered = true;
                match case {
                    Case::Complete => {}
                    Case::Manual => take.request_stop(),
                    Case::Abort => {
                        take.abort().unwrap();
                        assert!(!Path::new(&dest).exists());
                        println!("PASS Abort {channels} inputs, no published file");
                        return;
                    }
                    Case::Corrupt => corrupt.store(true, Release),
                    Case::Shutdown => fs::write("stop-private-server", b"stop").unwrap(),
                }
            }
            assert!(Instant::now() < deadline, "capture stalled: {status:?}");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!Path::new(&dest).exists());
        let result = take.finish();
        drop(output);
        if matches!(case, Case::Complete | Case::Manual) {
            let take = result.unwrap();
            if case == Case::Complete {
                assert_eq!(take.progress.written as i64, FRAMES);
            } else {
                assert!(triggered && take.progress.written >= 8192);
            }
            verify(&take.path, channels, take.progress.written);
            println!(
                "PASS {case:?} {channels} inputs, {} samples, zero automatic connections",
                take.progress.written * channels as u64
            );
        } else {
            let failure = result.unwrap_err();
            assert!(triggered && !Path::new(&dest).exists());
            let loss = failure.progress.loss.unwrap();
            assert_eq!(loss.expected, START + failure.progress.accepted as i64);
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
            verify(Path::new(&saved), channels, recovery.frames());
            println!(
                "PASS {case:?} {channels} inputs, {loss:?}, {} frames recovered",
                recovery.frames()
            );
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
        run(2, Case::Complete);
        run(6, Case::Complete);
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
