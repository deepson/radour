// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Endpoint, Id, Layout, Port, Ports, Processor};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockError {
    Frames,
    Channels,
    ShortBuffer,
}

/// Sample history is owned by a specific wire, never by its place in a vector.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Path {
    Wire(Endpoint, Endpoint),
    Thru(Id, u32, u32),
    Wet(Id, Id, u64, u32, u32),
}

#[derive(Default)]
pub(super) struct Keys {
    // Capture/playback role, persistent identity, presence and device latency.
    pub bindings: BTreeMap<Id, (bool, Port, Option<u32>)>,
    pub delays: BTreeMap<(Path, u32), usize>,
    pub processors: BTreeMap<(Id, u64, Layout), usize>,
}

pub(super) struct Delay {
    pub samples: Vec<f32>,
    pub head: usize,
}

impl Delay {
    fn push(&mut self, input: f32) -> f32 {
        let output = std::mem::replace(&mut self.samples[self.head], input);
        self.head += 1;
        if self.head == self.samples.len() {
            self.head = 0;
        }
        output
    }
}

pub(super) struct Tap {
    pub from: usize,
    pub to: usize,
    pub gain: f32,
    pub first: bool,
    pub delay: Option<usize>,
}

fn plane<T>(pcm: &[T], pin: usize, n: usize) -> &[T] {
    &pcm[pin * n..(pin + 1) * n]
}

fn plane_mut<T>(pcm: &mut [T], pin: usize, n: usize) -> &mut [T] {
    &mut pcm[pin * n..(pin + 1) * n]
}

impl Tap {
    fn add(&self, n: usize, src: &[f32], dst: &mut [f32], delays: &mut [Delay]) {
        let input = plane(src, self.from, n);
        if self.gain == 0. {
            // Clock the ring without writing even a signed zero or NaN to the mix.
            if let Some(index) = self.delay {
                let d = &mut delays[index];
                for &x in input {
                    d.push(x);
                }
            }
            return;
        }
        let output = plane_mut(dst, self.to, n);
        if self.first && self.gain == 1. && self.delay.is_none() {
            output.copy_from_slice(input);
            return;
        }
        let write = |y: &mut f32, x: f32| {
            let value = self.gain * x;
            if self.first {
                *y = value;
            } else {
                *y += value;
            }
        };
        if let Some(index) = self.delay {
            let d = &mut delays[index];
            for (&x, y) in input.iter().zip(output) {
                write(y, d.push(x));
            }
        } else {
            for (&x, y) in input.iter().zip(output) {
                write(y, x);
            }
        }
    }
}

pub(super) struct CopyPlan {
    pub index: usize,
    pub layout: Layout,
    pub inputs: Vec<(usize, usize)>,
    pub outputs: Vec<Tap>,
}

pub(super) enum Step {
    Capture {
        slot: usize,
        channel: usize,
    },
    Run {
        width: usize,
        mix: Vec<Tap>,
        thru: Vec<Tap>,
        copies: Vec<CopyPlan>,
    },
    Playback {
        slot: usize,
        mix: Vec<Tap>,
    },
}

/// A plan owns all PCM scratch space and processor state. Destroy off the audio thread.
pub struct Plan {
    pub(super) ports: Ports,
    pub(super) missing: Vec<Id>,
    pub(super) max_block: usize,
    pub(super) latency: u32,
    pub(super) steps: Vec<Step>,
    pub(super) buffers: Vec<f32>,
    pub(super) mixed: Vec<f32>,
    pub(super) pin_in: Vec<f32>,
    pub(super) pin_out: Vec<f32>,
    pub(super) delays: Vec<Delay>,
    pub(super) processors: Vec<Box<dyn Processor>>,
    pub(super) keys: Keys,
}

impl Plan {
    pub fn ports(&self) -> &Ports {
        &self.ports
    }

    pub fn max_block(&self) -> usize {
        self.max_block
    }

    /// Node IDs whose port is currently absent. Missing captures read silence.
    pub fn missing(&self) -> &[Id] {
        &self.missing
    }

    /// Longest path to a connected playback port, including driver latencies.
    pub fn latency(&self) -> u32 {
        self.latency
    }

    /// Process one period. The driver owns the slices, ordered as in ports().
    /// On a shape error neither state nor caller buffers change. The driver
    /// should silence its outputs on error. A short last block is supported.
    pub fn process(
        &mut self,
        frames: usize,
        capture: &[&[f32]],
        playback: &mut [&mut [f32]],
    ) -> Result<(), BlockError> {
        if frames == 0 || frames > self.max_block {
            return Err(BlockError::Frames);
        }
        if capture.len() != self.ports.capture.len() || playback.len() != self.ports.playback.len()
        {
            return Err(BlockError::Channels);
        }
        if capture.iter().any(|b| b.len() < frames) || playback.iter().any(|b| b.len() < frames) {
            return Err(BlockError::ShortBuffer);
        }
        for out in playback.iter_mut() {
            out[..frames].fill(0.);
        }
        // Only clear the packed planes used in this period, even when the
        // host supports much longer periods for offline export.
        let used = self.buffers.len() / self.max_block * frames;
        self.buffers[..used].fill(0.);
        for step in &self.steps {
            match step {
                Step::Capture { slot, channel } => {
                    plane_mut(&mut self.buffers, *channel, frames)
                        .copy_from_slice(&capture[*slot][..frames]);
                }
                Step::Run {
                    width,
                    mix,
                    thru,
                    copies,
                } => {
                    let mixed = &mut self.mixed[..width * frames];
                    mixed.fill(0.);
                    for tap in mix {
                        tap.add(frames, &self.buffers, mixed, &mut self.delays);
                    }
                    for tap in thru {
                        tap.add(frames, mixed, &mut self.buffers, &mut self.delays);
                    }
                    for copy in copies {
                        let input = &mut self.pin_in[..copy.layout.inputs as usize * frames];
                        let output = &mut self.pin_out[..copy.layout.outputs as usize * frames];
                        input.fill(0.);
                        output.fill(0.);
                        for &(pin, channel) in &copy.inputs {
                            plane_mut(input, pin, frames)
                                .copy_from_slice(plane(mixed, channel, frames));
                        }
                        self.processors[copy.index].process(frames, input, output);
                        for tap in &copy.outputs {
                            tap.add(frames, output, &mut self.buffers, &mut self.delays);
                        }
                    }
                }
                Step::Playback { slot, mix } => {
                    for tap in mix {
                        tap.add(frames, &self.buffers, playback[*slot], &mut self.delays);
                    }
                }
            }
        }
        Ok(())
    }
}
