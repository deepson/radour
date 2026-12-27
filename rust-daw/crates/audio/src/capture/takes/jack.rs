// SPDX-License-Identifier: GPL-3.0-or-later
//! Manually patched JACK input on Linux. Preparation is explicit.
//! It creates input ports on an existing server,
//! without starting a server, choosing a soundcard or connecting ports.
//! Patch and verify the graph before calling [JackCapture::record].
//! An unconnected JACK input can deliver silence without an error.

use super::super::guide::Cycle;
use super::{
    Config, Failure, InputError, Plan, Progress, Punch, Recorder, Shared, Take, start_with,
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

/// Single-use JACK take. All methods and final destruction run off the
/// audio thread. No fallback to a different host or default device.
pub struct JackCapture {
    stream: Stream,
    recorder: Recorder,
    name: String,
    armed: Arc<AtomicBool>,
    last: Option<(u64, Instant)>,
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
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        Plan::new(config, window)?;
        let name = format!(
            "RadourTake{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Relaxed)
        );
        // CPAL 0.18.2 JackHost::new caches devices *before* a caller
        // can change its autoconnect flag. Set both flags directly when
        // constructing this device. Never use host.default_input_device().
        let device = Device::default_input_device(&name, false, false).map_err(io::Error::other)?;
        let (recorder, mut input) = start_with(path, config, window, |file| file)?;
        let status = recorder.shared.clone();
        let armed = Arc::new(AtomicBool::new(false));
        let recording = armed.clone();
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
                    if !cycle.contiguous(now, frames, config.rate) {
                        let _ = input.xrun(0);
                    } else {
                        let _ = input.push_interleaved(input.next_frame(), samples);
                    }
                },
                move |err| notify(&status, recording.load(Acquire), err.kind()),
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
            armed,
            last: None,
        })
    }

    /// Requested names, in write order. A server may disambiguate a name
    /// collision. Never patch blindly or treat these as stable port IDs.
    pub fn port_hints(&self) -> impl Iterator<Item = String> + '_ {
        (0..self.recorder.plan.config.channels).map(|i| format!("{}_in:in_{i}", self.name))
    }

    /// Start accepting input at Config::start. A stopped take cannot restart.
    pub fn record(&mut self) -> io::Result<()> {
        if self.last.is_some() || self.recorder.progress().stopping {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "JACK take is already started or closed",
            ));
        }
        self.armed.store(true, Release);
        if let Err(error) = self.stream.play() {
            notify(&self.recorder.shared, true, error.kind());
            return Err(io::Error::other(error));
        }
        self.last = Some((0, Instant::now()));
        Ok(())
    }

    /// Call periodically from a controller. In addition to JACK errors,
    /// three seconds without an input buffer closes a running input.
    pub fn poll(&mut self) -> Progress {
        let progress = self.recorder.progress();
        if let Some((frames, since)) = &mut self.last
            && !progress.stopping
        {
            if progress.received != *frames {
                *frames = progress.received;
                *since = Instant::now();
            } else if since.elapsed() >= STALL {
                self.recorder.shared.driver_failure(InputError::Stalled);
                return self.recorder.progress();
            }
        }
        progress
    }

    pub fn request_stop(&self) {
        self.recorder.request_stop();
    }

    /// Stop the driver and join callbacks before final verification.
    pub fn finish(self) -> Result<Take, Box<Failure>> {
        self.request_stop();
        drop(self.stream);
        self.recorder.finish()
    }

    pub fn abort(self) -> io::Result<()> {
        self.request_stop();
        drop(self.stream);
        self.recorder.abort()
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
