// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::routing::*;

// The second capture has already incurred three samples of driver latency.
// Route it to the second output and optionally mix it into the first bus.
fn plan(gain: f32, mix: bool) -> Plan {
    let port = |i: u64| Port {
        backend: Backend::Local,
        class: PortClass::Internal,
        key: i.to_string(),
    };
    let binding = |i| Binding {
        port: port(i),
        latency: if i == 2 { 3 } else { 0 },
    };
    let ports = Ports {
        capture: vec![binding(1), binding(2)],
        playback: vec![binding(3), binding(4)],
    };
    let node = |id, kind| Node { id, kind };
    let wire = |from, to, gain| Connection {
        from: Endpoint(from, 0),
        to: Endpoint(to, 0),
        gain,
    };
    let mut graph = Graph {
        nodes: vec![
            node(1, Kind::Capture(port(1))),
            node(2, Kind::Capture(port(2))),
            node(3, Kind::Playback(port(3))),
            node(4, Kind::Playback(port(4))),
        ],
        connections: vec![wire(1, if mix { 5 } else { 3 }, gain), wire(2, 4, 1.)],
    };
    if mix {
        graph.nodes.push(node(5, Kind::Bus(Stage::passthrough(1))));
        graph.connections.extend([wire(2, 5, 1.), wire(5, 3, 1.)]);
    }
    let plan = graph.compile(&ports, 8, |_, _| None).unwrap();
    assert_eq!(plan.latency(), 3);
    plan
}

fn block<const N: usize>(engine: &mut Engine, dry: [f32; N], wet: [f32; N]) -> [f32; N] {
    let mut out = [99.; N];
    let mut other = [99.; N];
    engine.begin_block();
    engine
        .process(N, &[&dry, &wet], &mut [&mut out, &mut other])
        .unwrap();
    assert_eq!(other.map(f32::to_bits), wet.map(f32::to_bits));
    out
}

#[test]
fn unmuting_keeps_compensation_across_short_blocks() {
    let (mut control, mut engine) = plan(1., false).into_engine();
    assert_eq!(block(&mut engine, [1., 2.], [0., 0.]), [0., 0.]);
    assert!(control.publish(plan(0., false), true).is_ok());
    assert_eq!(block(&mut engine, [3., 4.], [0., 1.]), [0., 0.]);
    assert!(control.publish(plan(1., false), true).is_ok());
    assert_eq!(block(&mut engine, [5., 6.], [2., 3.]), [2., 3.]);
}

#[test]
fn muted_bus_tap_tracks_wraps_without_writing_to_the_sum() {
    let (mut control, mut engine) = plan(-0., true).into_engine();
    // A silent tap must not contaminate the next writer with NaN or erase -0.
    let wet = [-0., 2., -3., -0., 4., -0., 5.];
    let out = block(&mut engine, [f32::NAN, 1., 2., 3., 4., 5., 6.], wet);
    assert_eq!(out.map(f32::to_bits), wet.map(f32::to_bits));
    assert!(control.publish(plan(-1., true), true).is_ok());
    assert_eq!(block(&mut engine, [7.], [14.]), [10.]);
    assert_eq!(block(&mut engine, [8., 9.], [10., 4.]), [5., -2.]);
    // A discontinuity (e.g. seek) must still flush all pending samples.
    assert!(control.publish(plan(1., true), false).is_ok());
    assert_eq!(block(&mut engine, [1., 2., 3.], [1., 1., 1.]), [1.; 3]);
}
