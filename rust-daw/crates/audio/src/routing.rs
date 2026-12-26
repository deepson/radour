// SPDX-License-Identifier: GPL-3.0-or-later
//! Control-thread routing snapshots and a planar Float32 block engine.
//! This is independent of device ownership. See doc/lab/lanes/routing.md.
mod compile;
mod plan;
mod switch;

use daw_lab_core::pins::{
    ChanMapping, DataType, InputRole, LayoutError, assign_inputs, assign_outputs,
};
use serde::{Deserialize, Serialize};

pub use plan::{BlockError, Plan};
pub use switch::{Engine, Publisher};

/// Stable project identities, independent of vector order and backend handles.
pub type Id = u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Backend {
    Local,
    Jack,
    JackOnPipeWire,
    PipeWire,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum PortClass {
    Physical,
    Application,
    Internal,
}

/// A persistent, backend-qualified identity. A transient numeric port index
/// or a human-readable alias is not a suitable key.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub backend: Backend,
    pub class: PortClass,
    pub key: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Binding {
    pub port: Port,
    /// Already present in the physical signal path, in samples.
    pub latency: u32,
}

/// Current driver layout, in the same order as the slices passed to process.
/// Intentionally separate from the persistent graph.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Ports {
    pub capture: Vec<Binding>,
    pub playback: Vec<Binding>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub id: Id,
    /// Increment when replacing a processor or changing its prepared state.
    pub revision: u64,
    #[serde(with = "map")]
    pub inputs: ChanMapping,
    #[serde(with = "map")]
    pub outputs: ChanMapping,
}

/// A track, bus or insert. Chain nodes for serial processing or a mid-strip tap.
/// Main host buffers precede sidechains. The local pin order is plugin-specific.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub main: u32,
    pub sidechains: u32,
    pub outputs: u32,
    pub copies: Vec<Instance>,
    /// Host output -> host input. Unlike an edge, this has one writer.
    #[serde(with = "map")]
    pub thru: ChanMapping,
}

impl Stage {
    pub fn passthrough(channels: u32) -> Self {
        Self {
            main: channels,
            outputs: channels,
            thru: ChanMapping::identity(daw_lab_core::pins::ChanCount {
                audio: channels,
                midi: 0,
            }),
            ..Self::default()
        }
    }

    /// Explicit non-Split reset. Adding a disconnected copy never calls this.
    /// The original stage survives a failed reset. MIDI assignments survive both.
    pub fn reset_audio(
        &mut self,
        roles: &[InputRole],
        output_pins: u32,
    ) -> Result<(), LayoutError> {
        let mut inputs: Vec<_> = self.copies.iter().map(|c| c.inputs.clone()).collect();
        let mut outputs: Vec<_> = self.copies.iter().map(|c| c.outputs.clone()).collect();
        assign_inputs(
            &mut inputs,
            DataType::Audio,
            roles,
            self.main,
            self.sidechains,
        )?;
        assign_outputs(&mut outputs, DataType::Audio, output_pins, self.outputs)?;
        for ((copy, input), output) in self.copies.iter_mut().zip(inputs).zip(outputs) {
            copy.inputs = input;
            copy.outputs = output;
        }
        self.thru.clear_type(DataType::Audio);
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Capture(Port),
    Playback(Port),
    Track(Stage),
    Bus(Stage),
    Insert(Stage),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: Id,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Endpoint(pub Id, pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub from: Endpoint,
    pub to: Endpoint,
    /// Linear gain, including negative polarity. Sum in project order.
    pub gain: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub connections: Vec<Connection>,
}

/// Called only by the compiler. Latency is produced by the DSP itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Layout {
    pub inputs: u32,
    pub outputs: u32,
    pub latency: u32,
}

/// A host prepares one independent object per instance, outside the callback.
/// Both arrays have tightly packed planes (pin * frames). Inputs include
/// zeroes for missing pins. Outputs start at zero. Process must be bounded,
/// allocation-, lock- and I/O-free, and must not panic.
pub trait Processor: Send {
    fn layout(&self) -> Layout;
    fn process(&mut self, frames: usize, inputs: &[f32], outputs: &mut [f32]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileError {
    DuplicateNode(Id),
    DuplicateInstance(Id),
    InvalidPort(Port),
    InvalidEndpoint(Endpoint),
    InvalidConnection(Endpoint, Endpoint),
    Cycle(Vec<Id>),
    MissingProcessor(Id),
    InvalidMapping(Id),
    MultipleWriters(Endpoint),
    UnsupportedMidi(Id),
    Capacity,
}

// Keep the standalone core pin tests dependency-free. Serialize assignments
// explicitly, including MIDI and sentinel values in non-playable projects.
mod map {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    #[derive(Serialize, Deserialize)]
    enum Entry {
        Audio(u32, u32),
        Midi(u32, u32),
    }

    pub fn serialize<S: Serializer>(map: &ChanMapping, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(map.entries().map(|(kind, pin, buffer)| match kind {
            DataType::Audio => Entry::Audio(pin, buffer),
            DataType::Midi => Entry::Midi(pin, buffer),
        }))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<ChanMapping, D::Error> {
        let mut map = ChanMapping::default();
        for entry in Vec::<Entry>::deserialize(d)? {
            let (kind, pin, buffer) = match entry {
                Entry::Audio(p, b) => (DataType::Audio, p, b),
                Entry::Midi(p, b) => (DataType::Midi, p, b),
            };
            if map.lookup(kind, pin).is_some() {
                return Err(D::Error::custom("duplicate pin assignment"));
            }
            map.set(kind, pin, buffer);
        }
        Ok(map)
    }
}
