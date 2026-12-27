// SPDX-License-Identifier: GPL-3.0-or-later
//! Manually patched JACK input on Linux. Preparation is explicit.
//! It creates input ports on an existing server,
//! without starting a server, choosing a soundcard or connecting ports.
//! Patch and verify the graph before calling [JackCapture::record].
//! An unconnected JACK input can deliver silence without an error.

use super::super::guide::Cycle;
use super::{
    AlignedInput, Alignment, Config, Failure, Input, InputError, Progress, Punch, Recorder, Shared,
    Take,
    group::{self, ArmSet, GroupFailure, GroupRecorder, GroupTake},
    start_with,
};
use cpal::{
    platform::JackHost,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{
            AtomicBool, AtomicUsize,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    time::{Duration, Instant},
};

type Device = <JackHost as HostTrait>::Device;
type Stream = <Device as DeviceTrait>::Stream;
const STALL: Duration = Duration::from_secs(3);

fn notify(status: &Shared, recording: bool, error: cpal::ErrorKind) {
    let cause = match error {
        // JACK can report unrelated xruns while users are still patching.
        cpal::ErrorKind::Xrun if !recording => return,
        cpal::ErrorKind::Xrun => InputError::Xrun,
        cpal::ErrorKind::StreamInvalidated => InputError::ClockChanged,
        _ => InputError::Disconnected,
    };
    status.driver_failure(cause);
}

/// Single-use JACK take. Preparation, control and destruction are offline.
pub type JackCapture = JackSession<Recorder>;

/// A single JACK client for a frozen group. The driver receives the
/// complete physical bus. Only the selected channels enter the disk queue.
pub type JackGroup<'a> = JackSession<GroupRecorder<'a>>;

/// Shared manual driver for [JackCapture] and [JackGroup]. No fallback
/// to a different host or default device.
pub struct JackSession<R> {
    stream: Stream,
    recorder: R,
    name: String,
    inputs: u16,
    config: Config,
    status: Arc<Shared>,
    control: Arc<Control>,
    last: Option<(usize, Instant)>,
}

#[derive(Default)]
struct Control {
    armed: AtomicBool,
    cycles: AtomicUsize,
}

enum Endpoint {
    Direct(Input),
    Aligned(AlignedInput),
}

impl Endpoint {
    fn receive(&mut self, data: &[f32], continuous: bool) {
        let _ = match self {
            Self::Direct(input) if continuous => input.push_interleaved(input.next_frame(), data),
            Self::Aligned(input) if continuous => input.push_interleaved(input.next_frame(), data),
            Self::Direct(input) => input.xrun(0).map(|_| 0),
            Self::Aligned(input) => input.xrun(0).map(|_| 0),
        };
    }
}

impl JackCapture {
    /// Explicit local action only. Check actual ports in the JACK patchbay
    /// after preparation. The stream stays paused until record().
    pub fn prepare(path: impl AsRef<Path>, config: Config) -> io::Result<Self> {
        Self::open(path.as_ref(), config, None)
    }

    /// The same manual patching contract as prepare(). Pre-roll and gaps
    /// advance the clock without storing any input outside the window.
    pub fn prepare_punched(
        path: impl AsRef<Path>,
        config: Config,
        window: Punch,
    ) -> io::Result<Self> {
        Self::open(path.as_ref(), config, Some(window))
    }

    fn open(path: &Path, config: Config, window: Option<Punch>) -> io::Result<Self> {
        let (recorder, input) = start_with(path, config, window, |file| file)?;
        Self::attach(config, recorder, Endpoint::Direct(input))
    }

    /// Stop the driver and join callbacks before final verification.
    pub fn finish(self) -> Result<Take, Box<Failure>> {
        self.close().finish()
    }

    pub fn abort(self) -> io::Result<()> {
        self.close().abort()
    }
}

impl<'a> JackGroup<'a> {
    /// All physical input ports are created paused and unconnected.
    /// No server is started. Verify the patch before calling record().
    pub fn prepare(path: impl AsRef<Path>, config: Config, arm: &'a ArmSet) -> io::Result<Self> {
        let (recorder, input) = group::start(path, config, arm)?;
        Self::attach(config, recorder, Endpoint::Direct(input))
    }

    /// Shared-latency punch. The first accepted JACK cycle starts at
    /// Config::start. Wait for poll().stopping before finalizing so the
    /// delayed tail is included. This does not control JACK transport.
    pub fn prepare_aligned(
        path: impl AsRef<Path>,
        config: Config,
        arm: &'a ArmSet,
        punch_in: i64,
        alignment: Alignment,
    ) -> io::Result<Self> {
        let (recorder, input) = group::start_aligned(path, config, arm, punch_in, alignment)?;
        Self::attach(config, recorder, Endpoint::Aligned(input))
    }

    /// Join the input callback before the group is sealed and published.
    pub fn finish(self) -> Result<GroupTake, GroupFailure> {
        self.close().finish()
    }

    pub fn abort(self) -> io::Result<()> {
        self.close().abort()
    }
}

impl<R> JackSession<R> {
    fn attach(config: Config, recorder: R, mut input: Endpoint) -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let name = format!(
            "RadourTake{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Relaxed)
        );
        // CPAL 0.18.2 JackHost::new caches devices *before* a caller
        // can change its autoconnect flag. Set both flags directly when
        // constructing this device. Never use host.default_input_device().
        let device = Device::default_input_device(&name, false, false).map_err(io::Error::other)?;
        let (disk, status) = match &input {
            Endpoint::Direct(sink) => sink.driver_state(),
            Endpoint::Aligned(sink) => sink.driver_state(),
        };
        let errors = status.clone();
        let control = Arc::new(Control::default());
        let recording = control.clone();
        let callback = control.clone();
        let mut cycle = Cycle::default();
        let stream = device
            .build_input_stream(
                cpal::StreamConfig {
                    channels: config.channels,
                    sample_rate: config.rate,
                    buffer_size: cpal::BufferSize::Default,
                },
                move |samples: &[f32], info| {
                    // The timestamp checks for a skipped or repeated period.
                    // Only the input frame count advances the punch clock.
                    let now = info.timestamp().capture.as_nanos() as u64;
                    let frames = samples.len() / usize::from(config.channels);
                    input.receive(samples, cycle.contiguous(now, frames, config.rate));
                    // Silent pre-roll can last longer than the watchdog.
                    // It advances the input clock, not the written counter.
                    callback.cycles.fetch_add(1, Release);
                },
                move |err| notify(&errors, recording.armed.load(Acquire), err.kind()),
                None,
            )
            .map_err(io::Error::other)?;
        let period = stream.buffer_size().map_err(io::Error::other)? as usize;
        if !(1..=config.max_block).contains(&period) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "JACK period exceeds prepared capture block",
            ));
        }
        Ok(Self {
            stream,
            recorder,
            name,
            inputs: config.channels,
            config: disk,
            status,
            control,
            last: None,
        })
    }

    /// Requested names, in physical input order. A server may disambiguate a name
    /// collision. Never patch blindly or treat these as stable port IDs.
    pub fn port_hints(&self) -> impl Iterator<Item = String> + '_ {
        (0..self.inputs).map(|i| format!("{}_in:in_{i}", self.name))
    }

    /// Start accepting input at Config::start. A stopped take cannot restart.
    pub fn record(&mut self) -> io::Result<()> {
        if self.last.is_some() || self.status.progress(self.config).stopping {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "JACK take is already started or closed",
            ));
        }
        self.control.armed.store(true, Release);
        if let Err(error) = self.stream.play() {
            notify(&self.status, true, error.kind());
            return Err(io::Error::other(error));
        }
        self.last = Some((0, Instant::now()));
        Ok(())
    }

    /// Call periodically from a controller. In addition to JACK errors,
    /// three seconds without an input buffer closes a running input.
    /// For an aligned group received/accepted count session frames only,
    /// excluding pre-roll and any samples after the intended tail.
    pub fn poll(&mut self) -> Progress {
        let progress = self.status.progress(self.config);
        if let Some((last, since)) = &mut self.last
            && !progress.stopping
        {
            let cycles = self.control.cycles.load(Acquire);
            if cycles != *last {
                *last = cycles;
                *since = Instant::now();
            } else if since.elapsed() >= STALL {
                self.status.driver_failure(InputError::Stalled);
                return self.status.progress(self.config);
            }
        }
        progress
    }

    pub fn request_stop(&self) {
        self.status.stop();
    }

    fn close(self) -> R {
        self.request_stop();
        drop(self.stream);
        self.recorder
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::takes::{Loss, start};

    #[test]
    fn variable_period_uses_the_previous_length_and_rejects_repeated_or_missed_cycles() {
        let mut clock = Cycle::default();
        assert!(clock.contiguous(1_000_000_000, 480, 48000));
        assert!(clock.contiguous(1_010_000_000, 96, 48000));
        assert!(clock.contiguous(1_012_000_000, 48, 48000));
        assert!(!clock.contiguous(1_014_000_000, 48, 48000));
        assert!(!clock.contiguous(1_014_000_000, 48, 48000));
    }

    #[test]
    fn missed_physical_cycle_stops_the_whole_aligned_group() {
        let config = Config {
            channels: 2,
            rate: 48000,
            start: 17,
            max_block: 8,
            queue_frames: 16,
            end: Some(33),
        };
        let arm = ArmSet::new(
            2,
            vec![
                group::Track {
                    id: "pair".into(),
                    inputs: vec![1, 0],
                    armed: true,
                    record_safe: false,
                },
                group::Track {
                    id: "copy".into(),
                    inputs: vec![0],
                    armed: true,
                    record_safe: false,
                },
            ],
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not-published");
        let (recorder, sink) = group::start_aligned(
            &path,
            config,
            &arm,
            23,
            Alignment::ExistingMaterial {
                capture: 3,
                playback: 9,
            },
        )
        .unwrap();
        let (disk, status) = sink.driver_state();
        assert_eq!((disk.channels, disk.start), (3, 23));
        let mut endpoint = Endpoint::Aligned(sink);
        endpoint.receive(&[0.5; 16], true);
        assert_eq!(status.progress(disk).accepted, 0);
        endpoint.receive(&[0.5; 16], true);
        assert_eq!(status.progress(disk).accepted, 7);
        endpoint.receive(&[0.5; 16], false);
        endpoint.receive(&[0.5; 16], true);
        let GroupFailure::Capture(failure) = recorder.finish().unwrap_err() else {
            panic!("unexpected batch failure")
        };
        assert_eq!(
            failure.progress.loss,
            Some(Loss {
                cause: InputError::Xrun,
                expected: 30,
                observed: 30,
                frames: 0,
            })
        );
        assert_eq!(failure.partial.unwrap().frames(), 7);
        assert!(!path.exists());
    }

    #[test]
    fn notifications_do_not_turn_failed_takes_into_regular_stops() {
        let config = Config {
            channels: 2,
            rate: 48000,
            start: 17,
            max_block: 8,
            queue_frames: 8,
            end: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not-published.wav");
        for (error, cause) in [
            (cpal::ErrorKind::Xrun, InputError::Xrun),
            (cpal::ErrorKind::StreamInvalidated, InputError::ClockChanged),
            (
                cpal::ErrorKind::DeviceNotAvailable,
                InputError::Disconnected,
            ),
        ] {
            let (recorder, mut input) = start(&path, config).unwrap();
            notify(&recorder.shared, false, cpal::ErrorKind::Xrun);
            assert_eq!(input.push_interleaved(17, &[0.; 8]), Ok(4));
            notify(&recorder.shared, true, error);
            notify(&recorder.shared, true, cpal::ErrorKind::DeviceNotAvailable);
            assert_eq!(
                input.push_interleaved(21, &[0.; 8]),
                Err(InputError::Stopped)
            );
            let failure = recorder.finish().unwrap_err();
            assert_eq!(
                failure.progress.loss,
                Some(Loss {
                    cause,
                    expected: 21,
                    observed: 21,
                    frames: 0
                })
            );
            assert_eq!(failure.partial.unwrap().frames(), 4);
            assert!(!path.exists());
        }
    }
}
