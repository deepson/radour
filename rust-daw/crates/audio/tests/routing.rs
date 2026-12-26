// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::routing::*;
use daw_lab_core::pins::{DataType::*, InputRole::*};
use std::collections::VecDeque;
use std::fs;

fn node(id: Id, kind: Kind) -> Node {
    Node { id, kind }
}

fn wire(a: Id, out: u32, b: Id, input: u32, gain: f32) -> Connection {
    Connection {
        from: Endpoint(a, out),
        to: Endpoint(b, input),
        gain,
    }
}

fn binding(i: usize) -> Binding {
    Binding {
        port: Port {
            backend: Backend::Local,
            class: PortClass::Internal,
            key: format!("port-{i}"),
        },
        latency: 0,
    }
}

// Capture IDs start at 100 and playback at 200. Deliberately put sinks first.
fn patch(ins: usize, outs: usize) -> (Graph, Ports) {
    let ports = Ports {
        capture: (0..ins).map(binding).collect(),
        playback: (0..outs).map(binding).collect(),
    };
    let mut graph = Graph::default();
    for (i, b) in ports.playback.iter().enumerate() {
        graph
            .nodes
            .push(node(200 + i as Id, Kind::Playback(b.port.clone())));
    }
    for (i, b) in ports.capture.iter().enumerate() {
        graph
            .nodes
            .push(node(100 + i as Id, Kind::Capture(b.port.clone())));
    }
    (graph, ports)
}

fn instance(id: Id) -> Instance {
    Instance {
        id,
        ..Default::default()
    }
}

// Independent queue-based DSP reference. A zero-delay instance is a simple gain.
// Optionally read the middle pin as the detector of a stereo ducker.
struct Effect {
    layout: Layout,
    gain: f32,
    queues: Vec<VecDeque<f32>>,
}

impl Effect {
    fn new(delay: u32, stereo: bool, gain: f32) -> Self {
        let outputs = if stereo { 2 } else { 1 };
        let inputs = if stereo { 3 } else { 1 };
        let queues = (0..outputs)
            .map(|_| VecDeque::from(vec![0.; delay as usize]))
            .collect();
        Self {
            layout: Layout {
                inputs,
                outputs,
                latency: delay,
            },
            gain,
            queues,
        }
    }
}

impl Processor for Effect {
    fn layout(&self) -> Layout {
        self.layout
    }

    fn process(&mut self, n: usize, input: &[f32], output: &mut [f32]) {
        for (c, q) in self.queues.iter_mut().enumerate() {
            for i in 0..n {
                let duck = if self.layout.inputs == 3 && input[n + i] > 0. {
                    0.25
                } else {
                    1.
                };
                let x = input[c * 2 * n + i] * self.gain * duck;
                output[c * n + i] = if let Some(y) = q.pop_front() {
                    q.push_back(x);
                    y
                } else {
                    x
                };
            }
        }
    }
}

fn mono(id: Id) -> Stage {
    let mut stage = Stage {
        main: 1,
        outputs: 1,
        copies: vec![instance(id)],
        ..Stage::default()
    };
    stage.reset_audio(&[Main], 1).unwrap();
    stage
}

fn prepare(_: &Instance, _: usize) -> Option<Box<dyn Processor>> {
    Some(Box::new(Effect::new(0, false, 1.)))
}

fn voice() -> (Graph, Ports) {
    let (mut g, ports) = patch(5, 7);
    let mut stage = Stage {
        main: 4,
        sidechains: 1,
        outputs: 6,
        copies: vec![instance(10), instance(11)],
        ..Stage::default()
    };
    stage.reset_audio(&[Main, Sidechain, Main], 2).unwrap();
    for (i, copy) in stage.copies.iter_mut().enumerate() {
        for p in 0..2 {
            copy.outputs.unset(Audio, p);
            copy.outputs.set(Audio, p, 3 - (i as u32 * 2 + p));
        }
    }
    stage.thru.set(Audio, 4, 4);
    g.nodes.extend([
        node(3, Kind::Bus(Stage::passthrough(1))),
        node(2, Kind::Insert(stage)),
        node(1, Kind::Track(Stage::passthrough(4))),
    ]);
    for p in 0..4 {
        g.connections.push(wire(100 + Id::from(p), 0, 1, p, 1.));
        g.connections.push(wire(1, p, 2, p, 1.));
    }
    g.connections.push(wire(104, 0, 2, 4, 1.));
    for p in 0..6 {
        g.connections.push(wire(2, p, 200 + Id::from(p), 0, 1.));
    }
    g.connections.extend([
        // The dry voice also goes straight to the bus. PDC must align it.
        wire(104, 0, 3, 0, 1.),
        wire(2, 0, 3, 0, 0.5),
        wire(2, 3, 3, 0, 1.),
        wire(3, 0, 206, 0, 1.),
    ]);
    (g, ports)
}

fn source(c: usize, t: usize) -> f32 {
    if c == 4 {
        if t.is_multiple_of(23) { 0.5 } else { 0. }
    } else {
        (((t * (c + 1) + c) % 97) as i32 - 48) as f32 / 128.
    }
}

fn render(blocks: &[usize]) -> Vec<Vec<f32>> {
    let (graph, ports) = voice();
    let snapshot = serde_json::to_string(&graph).unwrap();
    let saved: Graph = serde_json::from_str(&snapshot).unwrap();
    assert_eq!(saved, graph);
    let mut plan = saved
        .compile(&ports, 127, |_, _| {
            Some(Box::new(Effect::new(37, true, 1.)))
        })
        .unwrap();
    assert_eq!(plan.latency(), 37);
    let mut result = vec![vec![]; 7];
    let mut t = 0;
    for &n in blocks.iter().cycle() {
        let n = n.min(69 * 127 - t);
        let inputs: Vec<Vec<_>> = (0..5)
            .map(|c| (t..t + n).map(|f| source(c, f)).collect())
            .collect();
        let mut outputs = vec![vec![f32::NAN; n]; 7];
        plan.process(
            n,
            &inputs.iter().map(Vec::as_slice).collect::<Vec<_>>(),
            &mut outputs
                .iter_mut()
                .map(Vec::as_mut_slice)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        for (dst, samples) in result.iter_mut().zip(outputs) {
            dst.extend(samples);
        }
        t += n;
        if t == 69 * 127 {
            break;
        }
    }
    result
}

#[test]
fn shared_detector_crossed_outputs_dry_voice_and_mix() {
    let outputs = render(&[127]);
    assert_eq!(outputs, render(&[1, 13, 37, 64, 113, 2]));
    for (t, _) in outputs[0].iter().enumerate() {
        let mut expected = [0.; 7];
        if t >= 37 {
            let f = t - 37;
            let key = source(4, f);
            for (i, value) in expected[..4].iter_mut().enumerate() {
                *value = source(3 - i, f) * if key > 0. { 0.25 } else { 1. };
            }
            expected[4] = key;
            expected[6] = key + 0.5 * expected[0] + expected[3];
        }
        for (c, v) in expected.iter().enumerate() {
            assert_eq!(outputs[c][t], *v, "channel {c}, sample {t}");
        }
    }
}

#[test]
#[ignore = "run tests/routing/native.py against the local libardour build"]
fn native_pcm() {
    let reference = fs::read(std::env::var_os("ROUTING_PCM").expect("missing oracle")).unwrap();
    assert_eq!(reference.len(), 69 * 127 * 7 * 4);
    let outputs = render(&[127]);
    for (i, bytes) in reference.as_chunks::<4>().0.iter().enumerate() {
        let c = i / 127 % 7;
        let t = i / (127 * 7) * 127 + i % 127;
        assert_eq!(
            outputs[c][t].to_ne_bytes(),
            *bytes,
            "channel {c}, sample {t}"
        );
    }
}

#[test]
fn one_two_eight_sixteen_copies_and_different_processor_latencies() {
    for count in [1, 2, 8, 16] {
        let (mut g, ports) = patch(1, count);
        let mut stage = Stage {
            main: 1,
            outputs: count as u32,
            ..Stage::default()
        };
        for i in 0..count {
            let mut copy = instance(i as Id);
            copy.inputs.set(Audio, 0, 0); // fan out
            copy.outputs.set(Audio, 0, (count - 1 - i) as u32);
            stage.copies.push(copy);
            g.connections.push(wire(1, i as u32, 200 + i as Id, 0, 1.));
        }
        g.nodes.push(node(1, Kind::Bus(stage)));
        g.connections.push(wire(100, 0, 1, 0, 1.));
        let mut plan = g
            .compile(&ports, 32, |c, _| {
                Some(Box::new(Effect::new(c.id as u32, false, (c.id + 1) as f32)))
            })
            .unwrap();
        assert_eq!(plan.latency(), count as u32 - 1);
        let mut out = vec![vec![42.; 32]; count];
        let mut input = [0.; 32];
        input[0] = 0.125;
        plan.process(
            32,
            &[&input],
            &mut out.iter_mut().map(Vec::as_mut_slice).collect::<Vec<_>>(),
        )
        .unwrap();
        for (i, channel) in out.iter().enumerate() {
            let mut expected = [0.; 32];
            expected[count - 1] = (count - i) as f32 * 0.125;
            assert_eq!(channel, &expected);
        }
    }
}

#[test]
fn no_stale_pins_with_separate_keys_and_an_unconnected_copy() {
    let (mut g, ports) = patch(4, 3);
    let mut stage = Stage {
        main: 2,
        sidechains: 2,
        outputs: 3,
        copies: vec![instance(10), instance(11)],
        ..Stage::default()
    };
    stage.reset_audio(&[Main, Sidechain], 1).unwrap();
    // Two stereo processors with only their first main pin connected.
    let mut empty = instance(12);
    empty.outputs.set(Audio, 0, 2);
    stage.copies.push(empty);
    g.nodes.push(node(1, Kind::Track(stage)));
    for i in 0..4 {
        g.connections.push(wire(100 + Id::from(i), 0, 1, i, 1.));
    }
    for i in 0..3 {
        g.connections.push(wire(1, i, 200 + Id::from(i), 0, 1.));
    }
    let mut plan = g
        .compile(&ports, 2, |_, _| Some(Box::new(Effect::new(0, true, 1.))))
        .unwrap();
    for _ in 0..2 {
        let (mut a, mut b, mut c) = ([9.; 2], [9.; 2], [9.; 2]);
        plan.process(
            2,
            &[&[1., 1.], &[2., 2.], &[1., 0.], &[0., 1.]],
            &mut [&mut a, &mut b, &mut c],
        )
        .unwrap();
        assert_eq!(a, [0.25, 1.]);
        assert_eq!(b, [2., 0.5]);
        assert_eq!(c, [0.; 2]);
    }
}

#[test]
fn driver_latency_is_not_applied_twice_and_outputs_are_aligned() {
    let (mut g, mut ports) = patch(2, 3);
    ports.capture[1].latency = 3;
    ports.playback[0].latency = 2;
    ports.playback[1].latency = 5;
    ports.playback[2].latency = 70; // unused
    g.nodes.push(node(1, Kind::Track(mono(22))));
    g.connections.extend([
        wire(100, 0, 1, 0, 1.),
        wire(1, 0, 200, 0, 1.),
        wire(101, 0, 200, 0, 1.),
        wire(101, 0, 201, 0, 1.),
    ]);
    let mut plan = g
        .compile(&ports, 16, |_, _| Some(Box::new(Effect::new(4, false, 1.))))
        .unwrap();
    assert_eq!(plan.latency(), 8);
    let (mut a, mut b, mut unused) = ([1.; 16], [1.; 16], [1.; 16]);
    let mut fast = [0.; 16];
    let mut slow = fast;
    fast[0] = 1.;
    slow[3] = 1.;
    plan.process(16, &[&fast, &slow], &mut [&mut a, &mut b, &mut unused])
        .unwrap();
    let mut expected = [0.; 16];
    expected[6] = 2.;
    assert_eq!(a, expected);
    assert_eq!(b, slow);
    assert_eq!(unused, [0.; 16]);
}

#[test]
fn direct_and_delayed_inverted_path_cancel_through_two_inserts() {
    let (mut g, ports) = patch(1, 2);
    g.nodes.extend([
        node(1, Kind::Track(mono(11))),
        node(2, Kind::Insert(mono(12))),
        node(3, Kind::Bus(Stage::passthrough(1))),
    ]);
    g.connections.extend([
        wire(100, 0, 1, 0, 1.),
        wire(1, 0, 2, 0, 1.),
        wire(2, 0, 3, 0, -1.),
        wire(100, 0, 3, 0, 0.5),
        wire(1, 0, 3, 0, 0.5),
        wire(3, 0, 200, 0, 1.),
        wire(2, 0, 201, 0, 1.),
    ]);
    let mut plan = g
        .compile(&ports, 32, |c, _| {
            Some(Box::new(Effect::new(c.id as u32, false, 1.)))
        })
        .unwrap();
    assert_eq!(plan.latency(), 23);
    let mut t = 0;
    for n in [2, 3, 11, 6, 32, 1, 32] {
        let mut bus = [9.; 32];
        let mut wet = [9.; 32];
        let input: Vec<_> = (t..t + n).map(|i| source(0, i)).collect();
        plan.process(n, &[&input], &mut [&mut bus, &mut wet])
            .unwrap();
        for i in 0..n {
            assert_eq!(bus[i], 0.);
            assert_eq!(
                wet[i],
                if t + i >= 23 {
                    source(0, t + i - 23)
                } else {
                    0.
                }
            );
        }
        assert!(wet[n..].iter().all(|&x| x == 9.));
        t += n;
    }
}

#[test]
fn external_ports_are_qualified_and_recover_by_identity() {
    let (mut g, mut ports) = patch(1, 1);
    let p = Port {
        key: "voice".into(),
        backend: Backend::Jack,
        class: PortClass::Application,
    };
    let q = Port {
        key: "mix".into(),
        backend: Backend::PipeWire,
        class: PortClass::Physical,
    };
    g.nodes[0].kind = Kind::Playback(q.clone());
    g.nodes[1].kind = Kind::Capture(p.clone());
    g.connections.push(wire(100, 0, 200, 0, 1.));
    let snapshot = serde_json::to_string(&g).unwrap();
    let g: Graph = serde_json::from_str(&snapshot).unwrap();
    ports.capture[0].port = Port {
        backend: Backend::JackOnPipeWire,
        ..p.clone()
    };
    ports.playback[0].port = Port {
        class: PortClass::Application,
        ..q.clone()
    };
    let absent = g.compile(&ports, 1, prepare).unwrap();
    assert_eq!(absent.missing(), [200, 100]);
    ports.playback.push(Binding {
        port: q,
        latency: 0,
    });
    let mut a = [9.];
    let mut b = [9.];
    let mut partial = g.compile(&ports, 1, prepare).unwrap();
    assert_eq!(partial.missing(), [100]);
    partial.process(1, &[&[7.]], &mut [&mut a, &mut b]).unwrap();
    assert_eq!((a, b), ([0.], [0.]));
    ports.capture.push(Binding {
        port: p,
        latency: 0,
    });
    let mut restored = g.compile(&ports, 1, prepare).unwrap();
    assert!(restored.missing().is_empty());
    restored
        .process(1, &[&[7.], &[1.]], &mut [&mut a, &mut b])
        .unwrap();
    assert_eq!((a, b), ([0.], [1.]));
    ports.capture.push(ports.capture[1].clone());
    assert!(matches!(
        g.compile(&ports, 1, prepare),
        Err(CompileError::InvalidPort(_))
    ));
    assert_eq!(serde_json::to_string(&g).unwrap(), snapshot);
}

#[test]
fn cycle_reports_a_closed_path_and_preserves_the_edit_and_last_plan() {
    let (mut g, ports) = patch(1, 1);
    g.nodes.extend([
        node(1, Kind::Track(mono(15))),
        node(2, Kind::Bus(Stage::passthrough(1))),
        node(3, Kind::Bus(Stage::passthrough(1))),
    ]);
    g.connections.extend([
        wire(100, 0, 1, 0, 1.),
        wire(1, 0, 2, 0, 1.),
        wire(2, 0, 3, 0, 1.),
        wire(3, 0, 200, 0, 1.),
    ]);
    let (mut control, mut audio) = g.compile(&ports, 2, prepare).unwrap().into_engine();
    g.connections.push(wire(3, 0, 1, 0, 1.));
    let bytes = serde_json::to_vec(&g).unwrap();
    let result = g.compile(&ports, 2, |_, _| panic!("DSP prepared for cycle"));
    let Err(CompileError::Cycle(cycle)) = result else {
        panic!("expected cycle")
    };
    assert_eq!(cycle.len(), 4);
    assert_eq!(cycle.first(), cycle.last());
    for pair in cycle.windows(2) {
        assert!(
            g.connections
                .iter()
                .any(|w| w.from.0 == pair[0] && w.to.0 == pair[1])
        );
    }
    assert_eq!(serde_json::from_slice::<Graph>(&bytes).unwrap(), g);
    let mut output = [0.; 2];
    audio.begin_block();
    audio.process(2, &[&[1., 2.]], &mut [&mut output]).unwrap();
    assert_eq!(output, [1., 2.]);
    g.connections.pop();
    g.connections[0].gain = -1.;
    let fixed = g.compile(&ports, 2, prepare).unwrap();
    assert!(control.publish(fixed, true).is_ok());
    audio.begin_block();
    audio.process(2, &[&[1., 2.]], &mut [&mut output]).unwrap();
    assert_eq!(output, [-1., -2.]);
    assert!(control.collect());
    g.connections.push(wire(1, 0, 1, 0, 1.));
    assert_eq!(
        g.compile(&ports, 2, prepare).err(),
        Some(CompileError::Cycle(vec![1, 1]))
    );
}

#[test]
fn bad_layout_or_unsupported_data_never_silently_rewrites_a_snapshot() {
    use CompileError::*;
    let (mut g, ports) = patch(1, 1);
    g.connections
        .extend([wire(100, 0, 1, 0, 1.), wire(1, 0, 200, 0, 1.)]);
    let check = |stage: Stage, expected| {
        let mut graph = g.clone();
        graph.nodes.push(node(1, Kind::Insert(stage)));
        let snapshot = serde_json::to_string(&graph).unwrap();
        assert_eq!(graph.compile(&ports, 1, prepare).err(), Some(expected));
        assert_eq!(serde_json::from_str::<Graph>(&snapshot).unwrap(), graph);
        assert_eq!(serde_json::to_string(&graph).unwrap(), snapshot);
    };
    let mut stage = mono(6);
    stage.thru.set(Audio, 0, 0);
    check(stage, MultipleWriters(Endpoint(1, 0)));
    let mut stage = mono(6);
    stage.copies.push(mono(7).copies.remove(0));
    check(stage.clone(), MultipleWriters(Endpoint(1, 0)));
    stage.copies[1].id = 6;
    check(stage, DuplicateInstance(6));
    let mut stage = mono(6);
    stage.copies[0].inputs.set(Midi, 0, 12);
    check(stage, UnsupportedMidi(6));
    let mut stage = mono(6);
    stage.copies[0].outputs.set(Audio, 1, 0);
    check(stage, InvalidMapping(6));
    let mut stage = mono(6);
    stage.copies[0].inputs.offset_to(Audio, -1);
    check(stage, InvalidMapping(6));
    let mut stage = mono(6);
    stage.sidechains = u32::MAX;
    check(stage, Capacity);
    let mut stage = mono(6);
    stage.outputs = u32::MAX;
    check(stage, Capacity);
    g.nodes.push(node(1, Kind::Track(mono(6))));
    assert_eq!(g.compile(&ports, usize::MAX, prepare).err(), Some(Capacity));
    assert_eq!(g.compile(&ports, 0, prepare).err(), Some(Capacity));
    assert_eq!(
        g.compile(&ports, 1, |_, _| None).err(),
        Some(MissingProcessor(6))
    );
    g.connections.push(g.connections[0]);
    assert!(matches!(
        g.compile(&ports, 1, prepare),
        Err(InvalidConnection(..))
    ));
    g.connections.pop();
    g.connections[0].gain = f32::NAN;
    assert!(matches!(
        g.compile(&ports, 1, prepare),
        Err(InvalidConnection(..))
    ));
    g.connections[0] = wire(200, 0, 1, 0, 1.);
    assert_eq!(
        g.compile(&ports, 1, prepare).err(),
        Some(InvalidEndpoint(Endpoint(200, 0)))
    );
}

#[test]
fn rejected_block_does_not_consume_history_or_modify_driver_buffers() {
    let (mut g, ports) = patch(1, 1);
    g.nodes.push(node(1, Kind::Track(mono(1))));
    g.connections
        .extend([wire(100, 0, 1, 0, 1.), wire(1, 0, 200, 0, 1.)]);
    let mut plan = g
        .compile(&ports, 2, |_, _| Some(Box::new(Effect::new(1, false, 1.))))
        .unwrap();
    let mut out = [0.; 2];
    plan.process(1, &[&[3.]], &mut [&mut out]).unwrap();
    out.fill(9.);
    assert_eq!(plan.process(3, &[], &mut []), Err(BlockError::Frames));
    assert_eq!(plan.process(0, &[], &mut []), Err(BlockError::Frames));
    assert_eq!(
        plan.process(2, &[], &mut [&mut out]),
        Err(BlockError::Channels)
    );
    assert_eq!(
        plan.process(2, &[&[1.]], &mut [&mut out]),
        Err(BlockError::ShortBuffer)
    );
    assert_eq!(
        plan.process(2, &[&[1., 2.]], &mut [&mut out[..1]]),
        Err(BlockError::ShortBuffer)
    );
    assert_eq!(out, [9.; 2]);
    plan.process(2, &[&[4., 5.]], &mut [&mut out]).unwrap();
    assert_eq!(out, [3., 4.]);
}

// Count alloc, realloc and dealloc on this callback thread only. Parallel
// tests and the producer are free to allocate. No logging inside the guard.
mod realtime {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    struct Count;
    #[global_allocator]
    static ALLOCATOR: Count = Count;
    thread_local! {
        static OPS: Cell<Option<usize>> = const { Cell::new(None) };
    }

    fn count() {
        OPS.with(|ops| {
            if let Some(n) = ops.get() {
                ops.set(Some(n + 1));
            }
        });
    }

    // SAFETY: all allocator methods forward the exact pointer, size and
    // alignment to System. The counter uses constant TLS and no allocation.
    unsafe impl GlobalAlloc for Count {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
            count();
            unsafe { System.dealloc(p, layout) }
        }
        unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count();
            unsafe { System.realloc(p, layout, size) }
        }
    }

    pub fn measure(f: impl FnOnce()) -> usize {
        OPS.set(Some(0));
        f();
        OPS.replace(None).unwrap()
    }
}

#[test]
fn continuous_swap_keeps_wet_and_dry_history_with_no_allocator_calls() {
    assert!(realtime::measure(|| drop(std::hint::black_box(Box::new(1)))) >= 2);
    let (mut g, ports) = patch(1, 2);
    g.nodes.push(node(1, Kind::Track(mono(8))));
    g.connections.extend([
        wire(100, 0, 1, 0, 1.),
        wire(1, 0, 200, 0, 1.),
        wire(100, 0, 201, 0, 1.),
    ]);
    let build = |g: &Graph| {
        g.compile(&ports, 4, |_, _| Some(Box::new(Effect::new(3, false, 1.))))
            .unwrap()
    };
    let (mut tx, mut audio) = build(&g).into_engine();
    let (mut wet, mut dry) = ([9.; 4], [9.; 4]);
    assert_eq!(
        realtime::measure(|| {
            audio.begin_block();
            audio
                .process(2, &[&[1., 2.]], &mut [&mut wet, &mut dry])
                .unwrap();
        }),
        0
    );
    // New processor and delay line move all previous runtime indices.
    g.nodes.insert(0, node(2, Kind::Track(mono(9))));
    g.nodes.insert(1, node(3, Kind::Bus(Stage::passthrough(1))));
    g.connections
        .extend([wire(2, 0, 3, 0, 1.), wire(100, 0, 3, 0, 1.)]);
    g.connections[1].gain = -1.;
    assert!(tx.publish(build(&g), true).is_ok());
    let pending = tx.publish(build(&g), true).err().unwrap();
    assert_eq!(
        realtime::measure(|| {
            audio.begin_block();
            audio
                .process(4, &[&[3., 4., 5., 6.]], &mut [&mut wet, &mut dry])
                .unwrap();
        }),
        0
    );
    assert_eq!(wet, [0., -1., -2., -3.]);
    assert_eq!(dry, [0., 1., 2., 3.]);
    assert!(tx.collect());
    assert!(!tx.collect());
    assert!(tx.publish(*pending, false).is_ok());
    assert_eq!(
        realtime::measure(|| {
            audio.begin_block();
            audio
                .process(4, &[&[7., 8., 9., 10.]], &mut [&mut wet, &mut dry])
                .unwrap();
            for _ in 0..64 {
                audio.begin_block();
                audio
                    .process(4, &[&[7., 8., 9., 10.]], &mut [&mut wet, &mut dry])
                    .unwrap();
            }
        }),
        0
    );
    assert_eq!(wet, [-8., -9., -10., -7.]);
    assert_eq!(dry, [8., 9., 10., 7.]);
    assert!(tx.collect());
}

#[test]
fn reset_retains_disconnected_maps_and_is_atomic_on_overflow() {
    let mut stage = Stage::passthrough(3);
    stage.copies = vec![instance(1), instance(2)];
    stage.copies[0].outputs.set(Midi, 4, 2);
    let initial = stage.clone();
    assert!(stage.reset_audio(&[Main], u32::MAX).is_err());
    assert_eq!(stage, initial);
    stage.reset_audio(&[Main], 2).unwrap();
    assert_eq!(stage.copies[0].outputs.lookup(Midi, 4), Some(2));
    stage.copies[1].inputs.unset(Audio, 0);
    assert_eq!(stage.thru.n_total(), 0);
    let snapshot = serde_json::to_string(&stage).unwrap();
    assert_eq!(serde_json::from_str::<Stage>(&snapshot).unwrap(), stage);
}

#[test]
fn transparent_paths_preserve_signed_zero_and_muted_edges_do_not_leak() {
    let (mut g, ports) = patch(2, 1);
    g.nodes.push(node(1, Kind::Bus(Stage::passthrough(1))));
    g.connections.extend([
        wire(100, 0, 1, 0, 1.),
        wire(101, 0, 1, 0, 0.),
        wire(1, 0, 200, 0, 1.),
    ]);
    let mut plan = g.compile(&ports, 2, prepare).unwrap();
    let mut out = [9.; 2];
    plan.process(2, &[&[-0., 0.5], &[1., f32::NAN]], &mut [&mut out])
        .unwrap();
    assert_eq!(out.map(f32::to_bits), [-0.0f32, 0.5].map(f32::to_bits));
}

#[test]
fn changing_external_identity_flushes_pending_audio() {
    let (mut g, mut ports) = patch(1, 1);
    g.nodes.push(node(1, Kind::Track(mono(9))));
    g.connections
        .extend([wire(100, 0, 1, 0, 1.), wire(1, 0, 200, 0, 1.)]);
    let build = |g: &Graph, ports: &Ports| {
        g.compile(ports, 1, |_, _| Some(Box::new(Effect::new(1, false, 1.))))
            .unwrap()
    };
    let (mut tx, mut audio) = build(&g, &ports).into_engine();
    let mut out = [0.];
    audio.process(1, &[&[1.]], &mut [&mut out]).unwrap();
    ports.playback[0].port.key = "different application".into();
    g.nodes[0].kind = Kind::Playback(ports.playback[0].port.clone());
    assert!(tx.publish(build(&g, &ports), true).is_ok());
    assert_eq!(audio.begin_block().ports(), &ports);
    audio.process(1, &[&[0.]], &mut [&mut out]).unwrap();
    assert_eq!(out, [0.]);
}

#[test]
fn two_threads_publish_ordered_revisions_without_stranding_the_last_plan() {
    let (mut g, ports) = patch(1, 1);
    g.nodes.push(node(1, Kind::Track(mono(1))));
    g.connections
        .extend([wire(100, 0, 1, 0, 1.), wire(1, 0, 200, 0, 1.)]);
    let build = |g: &Graph| {
        g.compile(&ports, 2, |instance, _| {
            Some(Box::new(Effect::new(0, false, instance.revision as f32)))
        })
        .unwrap()
    };
    let (mut tx, mut audio) = build(&g).into_engine();
    // Timeout and scheduling are part of the test harness, outside the measured callback.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let handle = std::thread::spawn(move || {
        let mut last = 0.;
        let mut out = [0.; 2];
        while last != 100. {
            assert!(std::time::Instant::now() < deadline);
            assert_eq!(
                realtime::measure(|| {
                    audio.begin_block();
                    audio.process(2, &[&[1., 1.]], &mut [&mut out]).unwrap();
                }),
                0
            );
            assert_eq!(out[0], out[1]);
            assert!(out[0] == last || out[0] == last + 1.);
            last = out[0];
            std::thread::yield_now();
        }
        audio
    });
    for revision in 1..=100 {
        let Kind::Track(stage) = &mut g.nodes[2].kind else {
            unreachable!()
        };
        stage.copies[0].revision = revision;
        let mut candidate = build(&g);
        while let Err(retry) = tx.publish(candidate, true) {
            assert!(std::time::Instant::now() < deadline);
            candidate = *retry;
            std::thread::yield_now();
        }
    }
    let _stopped = handle.join().unwrap();
    assert!(tx.collect());
}

// Independent oracle: enumerate paths from the sinks back to the sources.
// For a linear compensated graph all paths reach the same physical time.
// This does not use the compiler's order, intermediate delays or PCM loops.
#[test]
fn generated_dags_match_the_sum_of_paths_and_longest_arrival() {
    fn walk(
        graph: &Graph,
        ports: &Ports,
        id: Id,
        accumulated: u32,
        gain: f32,
        row: &mut [f32; 3],
        longest: &mut u32,
    ) {
        if (100..103).contains(&id) {
            let input = (id - 100) as usize;
            row[input] += gain;
            *longest = (*longest).max(accumulated + ports.capture[input].latency);
            return;
        }
        let latency = if id < 100 { id as u32 % 5 } else { 0 };
        for edge in graph.connections.iter().filter(|e| e.to.0 == id) {
            walk(
                graph,
                ports,
                edge.from.0,
                accumulated + latency,
                gain * edge.gain,
                row,
                longest,
            );
        }
    }
    let mut state = 0x7d8f12b3u32;
    let mut pick = |limit: usize| {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 8) as usize % limit
    };
    for case in 0..48 {
        let (mut g, mut ports) = patch(3, 3);
        for b in ports.capture.iter_mut().chain(&mut ports.playback) {
            b.latency = pick(6) as u32;
        }
        let mut sources = vec![100, 101, 102];
        for dest in (1..=8).chain(200..203) {
            if dest < 100 {
                g.nodes
                    .insert(pick(g.nodes.len()), node(dest, Kind::Insert(mono(dest))));
            }
            let start = pick(sources.len());
            for i in 0..=pick(3) {
                let from = sources[(start + i) % sources.len()];
                let gain = [-1., -0.5, 0.25, 0.5, 1.][pick(5)];
                g.connections.push(wire(from, 0, dest, 0, gain));
            }
            if dest < 100 {
                sources.push(dest);
            }
        }
        let mut matrix = [[0.; 3]; 3];
        let mut longest = 0;
        for (i, row) in matrix.iter_mut().enumerate() {
            walk(
                &g,
                &ports,
                200 + i as Id,
                ports.playback[i].latency,
                1.,
                row,
                &mut longest,
            );
        }
        let mut plan = g
            .compile(&ports, 13, |copy, _| {
                Some(Box::new(Effect::new(copy.id as u32 % 5, false, 1.)))
            })
            .unwrap();
        assert_eq!(plan.latency(), longest, "case {case}");
        let mut inputs = [[0.; 64]; 3];
        let mut expected = [[0.; 64]; 3];
        for (src, samples) in inputs.iter_mut().enumerate() {
            let impulse = 3 * src;
            samples[impulse + ports.capture[src].latency as usize] = 1.;
            for (dst, out) in expected.iter_mut().enumerate() {
                let delay = longest - ports.playback[dst].latency;
                out[impulse + delay as usize] = matrix[dst][src];
            }
        }
        let mut actual = [[0.; 64]; 3];
        let mut offset = 0;
        while offset < 64 {
            let n = (1 + pick(13)).min(64 - offset);
            let input = inputs.each_ref().map(|b| &b[offset..]);
            let mut out = actual.each_mut().map(|b| &mut b[offset..]);
            plan.process(n, &input, &mut out).unwrap();
            offset += n;
        }
        assert_eq!(actual, expected, "case {case}");
    }
}

#[test]
fn changed_processor_latency_and_period_realign_parallel_paths() {
    let (mut g, ports) = patch(1, 2);
    g.nodes.push(node(1, Kind::Track(mono(11))));
    g.connections.extend([
        wire(100, 0, 1, 0, 1.),
        wire(1, 0, 200, 0, 1.),
        wire(100, 0, 201, 0, 1.),
    ]);
    let build = |delay, n| {
        g.compile(&ports, n, |_, _| {
            Some(Box::new(Effect::new(delay, false, 1.)))
        })
        .unwrap()
    };
    let (mut tx, mut audio) = build(3, 5).into_engine();
    let mut wet = [0.; 8];
    let mut dry = [0.; 8];
    audio
        .process(2, &[&[1., 2.]], &mut [&mut wet, &mut dry])
        .unwrap();
    for (delay, n) in [(2, 5), (2, 8), (0, 8)] {
        assert!(tx.publish(build(delay, n), true).is_ok());
        let next = audio.begin_block();
        assert_eq!((next.latency(), next.max_block()), (delay, n));
        audio
            .process(n, &[&[1.; 8]], &mut [&mut wet, &mut dry])
            .unwrap();
        assert_eq!(dry, wet);
        for (i, &v) in wet[..n].iter().enumerate() {
            assert_eq!(v, if i < delay as usize { 0. } else { 1. });
        }
    }
}

#[test]
fn delayed_detector_controls_the_corresponding_main_sample_only() {
    let (mut g, ports) = patch(3, 2);
    let mut duck = Stage {
        main: 2,
        sidechains: 1,
        outputs: 2,
        copies: vec![instance(11)],
        ..Stage::default()
    };
    duck.reset_audio(&[Main, Sidechain, Main], 2).unwrap();
    g.nodes
        .extend([node(2, Kind::Bus(duck)), node(1, Kind::Track(mono(10)))]);
    g.connections.extend([
        wire(100, 0, 2, 0, 1.),
        wire(101, 0, 2, 1, 1.),
        wire(102, 0, 1, 0, 1.),
        wire(1, 0, 2, 2, 1.),
        wire(2, 0, 200, 0, 1.),
        wire(2, 1, 201, 0, 1.),
    ]);
    let mut plan = g
        .compile(&ports, 6, |copy, _| {
            Some(Box::new(if copy.id == 10 {
                Effect::new(2, false, 1.)
            } else {
                Effect::new(0, true, 1.)
            }))
        })
        .unwrap();
    let mut left = [0.; 6];
    let mut right = [0.; 6];
    plan.process(
        6,
        &[&[1.; 6], &[2.; 6], &[0., 1., 0., 0., 0., 0.]],
        &mut [&mut left, &mut right],
    )
    .unwrap();
    assert_eq!(left, [0., 0., 1., 0.25, 1., 1.]);
    assert_eq!(right, [0., 0., 2., 0.5, 2., 2.]);
}

#[path = "routing/insert.rs"]
mod insert_reference;
