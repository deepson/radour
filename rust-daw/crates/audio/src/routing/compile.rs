// SPDX-License-Identifier: GPL-3.0-or-later
use super::plan::{CopyPlan, Delay, Keys, Path, Step, Tap};
use super::{
    Binding, CompileError as Error, Connection, Endpoint, Graph, Id, Kind, Plan, Port, Ports,
    Processor, Stage,
};
use daw_lab_core::pins::{ChanMapping, DataType};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Result<T> = std::result::Result<T, Error>;

// Bound PCM storage even for unreasonable widths or delay reports in a snapshot.
// This limit is per plan and excludes host-owned DSP memory.
const MAX_SAMPLES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct Vertex<'a> {
    inputs: u32,
    outputs: u32,
    first: usize,
    slot: Option<usize>,
    incoming: Vec<(usize, &'a Connection)>,
    outgoing: Vec<usize>,
    latency: u32,
}

fn bindings(ports: &[Binding]) -> Result<BTreeMap<&Port, usize>> {
    let mut result = BTreeMap::new();
    for (i, b) in ports.iter().enumerate() {
        if b.port.key.is_empty() || result.insert(&b.port, i).is_some() {
            return Err(Error::InvalidPort(b.port.clone()));
        }
    }
    Ok(result)
}

fn order(graph: &Graph, vertices: &[Vertex<'_>]) -> Result<Vec<usize>> {
    let mut degree: Vec<_> = vertices.iter().map(|v| v.incoming.len()).collect();
    let mut ready: VecDeque<_> = (0..degree.len()).filter(|&i| degree[i] == 0).collect();
    let mut sorted = Vec::with_capacity(vertices.len());
    while let Some(i) = ready.pop_front() {
        sorted.push(i);
        for &dest in &vertices[i].outgoing {
            degree[dest] -= 1;
            if degree[dest] == 0 {
                ready.push_back(dest);
            }
        }
    }
    if let Some(mut i) = degree.iter().position(|&n| n != 0) {
        // Every remaining node has a remaining parent. Walk backwards until
        // a node repeats, discard any downstream tail and report forward edges.
        let mut seen = BTreeMap::new();
        let mut path = vec![];
        loop {
            let id = graph.nodes[i].id;
            if let Some(start) = seen.insert(i, path.len()) {
                let mut cycle = path.split_off(start);
                cycle.push(id);
                cycle.reverse();
                return Err(Error::Cycle(cycle));
            }
            path.push(id);
            i = vertices[i]
                .incoming
                .iter()
                .find(|(j, _)| degree[*j] != 0)
                .unwrap()
                .0;
        }
    }
    Ok(sorted)
}

fn assignments(map: &ChanMapping, id: Id, pins: u32, buffers: u32) -> Result<Vec<(usize, usize)>> {
    map.entries()
        .map(|(kind, pin, buffer)| {
            if kind != DataType::Audio {
                Err(Error::UnsupportedMidi(id))
            } else if pin >= pins || buffer >= buffers {
                Err(Error::InvalidMapping(id))
            } else {
                Ok((pin as usize, buffer as usize))
            }
        })
        .collect()
}

#[derive(Default)]
struct Compiler {
    keys: Keys,
    processors: Vec<Box<dyn Processor>>,
    delays: Vec<Delay>,
    in_width: usize,
    out_width: usize,
    samples: usize,
}

impl Compiler {
    fn allocate(&mut self, width: usize, n: usize) -> Result<Vec<f32>> {
        let size = width.checked_mul(n).ok_or(Error::Capacity)?;
        if size > MAX_SAMPLES - self.samples {
            return Err(Error::Capacity);
        }
        self.samples += size;
        let mut data = Vec::new();
        data.try_reserve_exact(size).map_err(|_| Error::Capacity)?;
        data.resize(size, 0.);
        Ok(data)
    }

    fn tap(&mut self, path: Path, from: usize, to: usize, gain: f32, latency: u32) -> Result<Tap> {
        let delay = if latency == 0 {
            None
        } else {
            let index = self.delays.len();
            let samples = self.allocate(1, latency as usize)?;
            self.delays.push(Delay { samples, head: 0 });
            self.keys.delays.insert((path, latency), index);
            Some(index)
        };
        Ok(Tap {
            from,
            to,
            gain,
            first: true,
            delay,
        })
    }

    fn mix(&mut self, vertices: &[Vertex<'_>], i: usize, arrival: u32) -> Result<Vec<Tap>> {
        let mut written = BTreeSet::new();
        vertices[i]
            .incoming
            .iter()
            // Gain is applied at the receiving end. A muted wire still needs
            // its compensation history when a continuous edit unmutes it.
            .filter(|(source, wire)| wire.gain != 0. || arrival > vertices[*source].latency)
            .map(|&(source, wire)| {
                let src = &vertices[source];
                let mut tap = self.tap(
                    Path::Wire(wire.from, wire.to),
                    src.first + wire.from.1 as usize,
                    wire.to.1 as usize,
                    wire.gain,
                    arrival - src.latency,
                )?;
                tap.first = wire.gain != 0. && written.insert(wire.to.1);
                Ok(tap)
            })
            .collect()
    }

    fn stage(
        &mut self,
        id: Id,
        stage: &Stage,
        v: &Vertex<'_>,
        mix: Vec<Tap>,
        mut prepare: impl FnMut(&super::Instance) -> Option<Box<dyn Processor>>,
    ) -> Result<(Step, u32)> {
        let mut latency = 0;
        let mut prepared = Vec::new();
        for copy in &stage.copies {
            let processor = prepare(copy).ok_or(Error::MissingProcessor(copy.id))?;
            let layout = processor.layout();
            let index = self.processors.len();
            self.keys
                .processors
                .insert((copy.id, copy.revision, layout), index);
            self.processors.push(processor);
            self.in_width = self.in_width.max(layout.inputs as usize);
            self.out_width = self.out_width.max(layout.outputs as usize);
            latency = latency.max(layout.latency);
            prepared.push((copy, index, layout));
        }
        let mut writers = BTreeSet::new();
        let mut claim = |channel: usize| {
            if writers.insert(channel) {
                Ok(v.first + channel)
            } else {
                Err(Error::MultipleWriters(Endpoint(id, channel as u32)))
            }
        };
        let mut thru = Vec::new();
        for (out, input) in assignments(&stage.thru, id, v.outputs, v.inputs)? {
            thru.push(self.tap(
                Path::Thru(id, input as u32, out as u32),
                input,
                claim(out)?,
                1.,
                latency,
            )?);
        }
        let mut copies = Vec::new();
        for (copy, index, layout) in prepared {
            let inputs = assignments(&copy.inputs, copy.id, layout.inputs, v.inputs)?;
            let mut outputs = Vec::new();
            for (pin, out) in assignments(&copy.outputs, copy.id, layout.outputs, v.outputs)? {
                outputs.push(self.tap(
                    Path::Wet(id, copy.id, copy.revision, pin as u32, out as u32),
                    pin,
                    claim(out)?,
                    1.,
                    latency - layout.latency,
                )?);
            }
            copies.push(CopyPlan {
                index,
                layout,
                inputs,
                outputs,
            });
        }
        Ok((
            Step::Run {
                width: v.inputs as usize,
                mix,
                thru,
                copies,
            },
            latency,
        ))
    }
}

impl Graph {
    /// Compile an immutable snapshot on the control thread. The factory supplies
    /// fresh DSP state even for a graph which may subsequently fail validation.
    /// No part of the project or currently playing plan is changed on failure.
    pub fn compile(
        &self,
        ports: &Ports,
        max_block: usize,
        mut prepare: impl FnMut(&super::Instance, usize) -> Option<Box<dyn Processor>>,
    ) -> Result<Plan> {
        if max_block == 0 || max_block > MAX_SAMPLES {
            return Err(Error::Capacity);
        }
        let capture = bindings(&ports.capture)?;
        let playback = bindings(&ports.playback)?;
        let mut compiler = Compiler::default();
        let mut used = BTreeSet::new();
        let mut ids = BTreeMap::new();
        let mut instances = BTreeSet::new();
        let mut missing = vec![];
        let mut vertices = Vec::with_capacity(self.nodes.len());
        let mut channels = 0usize;
        let mut width = 0;
        for node in &self.nodes {
            if ids.insert(node.id, vertices.len()).is_some() {
                return Err(Error::DuplicateNode(node.id));
            }
            let mut v = Vertex {
                first: channels,
                ..Default::default()
            };
            match &node.kind {
                Kind::Capture(port) | Kind::Playback(port) => {
                    let source = matches!(node.kind, Kind::Capture(_));
                    if port.key.is_empty() || !used.insert((source, port)) {
                        return Err(Error::InvalidPort(port.clone()));
                    }
                    if source {
                        v.outputs = 1;
                        v.slot = capture.get(port).copied();
                    } else {
                        v.inputs = 1;
                        v.slot = playback.get(port).copied();
                    }
                    let device = if source {
                        &ports.capture
                    } else {
                        &ports.playback
                    };
                    let latency = v.slot.map(|i| device[i].latency);
                    compiler
                        .keys
                        .bindings
                        .insert(node.id, (source, port.clone(), latency));
                    if v.slot.is_none() {
                        missing.push(node.id);
                    }
                }
                Kind::Track(stage) | Kind::Bus(stage) | Kind::Insert(stage) => {
                    for copy in &stage.copies {
                        if !instances.insert(copy.id) {
                            return Err(Error::DuplicateInstance(copy.id));
                        }
                    }
                    v.inputs = stage
                        .main
                        .checked_add(stage.sidechains)
                        .ok_or(Error::Capacity)?;
                    v.outputs = stage.outputs;
                    width = width.max(v.inputs as usize);
                }
            }
            channels = channels
                .checked_add(v.outputs as usize)
                .ok_or(Error::Capacity)?;
            vertices.push(v);
        }
        let mut wires = BTreeSet::new();
        for wire in &self.connections {
            let from = wire.from;
            let to = wire.to;
            let &a = ids
                .get(&from.0)
                .filter(|&&i| from.1 < vertices[i].outputs)
                .ok_or(Error::InvalidEndpoint(from))?;
            let &b = ids
                .get(&to.0)
                .filter(|&&i| to.1 < vertices[i].inputs)
                .ok_or(Error::InvalidEndpoint(to))?;
            if !wire.gain.is_finite() || !wires.insert((from, to)) {
                return Err(Error::InvalidConnection(from, to));
            }
            vertices[a].outgoing.push(b);
            vertices[b].incoming.push((a, wire));
        }

        let sorted = order(self, &vertices)?;
        let buffers = compiler.allocate(channels, max_block)?;
        let mixed = compiler.allocate(width, max_block)?;
        let mut steps = Vec::new();
        let mut latency = 0;
        let mut sinks = Vec::new();
        for i in sorted {
            let node = &self.nodes[i];
            let v = &vertices[i];
            let arrival = v
                .incoming
                .iter()
                .map(|(src, _)| vertices[*src].latency)
                .max()
                .unwrap_or(0);
            let extra = match &node.kind {
                Kind::Capture(_) => {
                    let Some(slot) = v.slot else { continue };
                    steps.push(Step::Capture {
                        slot,
                        channel: v.first,
                    });
                    ports.capture[slot].latency
                }
                Kind::Playback(_) => {
                    let Some(slot) = v.slot else { continue };
                    if !v.incoming.is_empty() {
                        let driver = ports.playback[slot].latency;
                        latency = latency.max(arrival.checked_add(driver).ok_or(Error::Capacity)?);
                        sinks.push((i, slot, driver));
                    }
                    continue;
                }
                Kind::Track(stage) | Kind::Bus(stage) | Kind::Insert(stage) => {
                    let mix = compiler.mix(&vertices, i, arrival)?;
                    let (step, delay) = compiler.stage(node.id, stage, v, mix, |instance| {
                        prepare(instance, max_block)
                    })?;
                    steps.push(step);
                    delay
                }
            };
            vertices[i].latency = arrival.checked_add(extra).ok_or(Error::Capacity)?;
        }
        // Every playback port gets the same physical arrival time. Do not
        // insert the device's or the processor's own latency a second time.
        for (i, slot, driver) in sinks {
            steps.push(Step::Playback {
                slot,
                mix: compiler.mix(&vertices, i, latency - driver)?,
            });
        }
        Ok(Plan {
            ports: ports.clone(),
            missing,
            max_block,
            latency,
            steps,
            buffers,
            mixed,
            pin_in: compiler.allocate(compiler.in_width, max_block)?,
            pin_out: compiler.allocate(compiler.out_width, max_block)?,
            delays: compiler.delays,
            processors: compiler.processors,
            keys: compiler.keys,
        })
    }
}
