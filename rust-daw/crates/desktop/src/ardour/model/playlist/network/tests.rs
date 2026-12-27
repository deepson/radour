// SPDX-License-Identifier: GPL-3.0-or-later
use super::plan;
use std::fmt::Write;

type Strip = (usize, &'static str, usize, usize);
type Edge = (usize, usize, usize, usize);
const MASTER: Strip = (1, "MasterOut", 2, 2);
const TRACK: Strip = (2, "AudioTrack", 1, 2);
const GROUP: Strip = (5, "AudioBus", 1, 1);

// Synthetic, limited to the exact 7003 fields read by the port planner.
// Unit IDs and channel numbers in edges are the one-based XML values.
fn session(strips: &[Strip], edges: &[Edge]) -> String {
    let mut xml = String::from(r#"<Session version="7003"><Routes>"#);
    for &(id, role, inputs, outputs) in strips {
        let playlist = if role == "AudioTrack" {
            r#" audio-playlist="9191""#
        } else {
            ""
        };
        write!(xml,r#"<Route id="{id}" version="7003" name="R{id}" active="1" default-type="audio"{playlist}><PresentationInfo flags="{role},OrderSet"/>"#).unwrap();
        for (dir, kind, count, io) in [
            ("Input", "in", inputs, 10000 + id),
            ("Output", "out", outputs, 20000 + id),
        ] {
            write!(
                xml,
                r#"<IO id="{io}" name="R{id}" direction="{dir}" default-type="audio">"#
            )
            .unwrap();
            for c in 1..=count {
                write!(
                    xml,
                    r#"<Port name="R{id}/audio_{kind} {c}" direction="{dir}" type="audio">"#
                )
                .unwrap();
                for &(src, output, dst, input) in edges {
                    if dir == "Input" && (dst, input) == (id, c) {
                        write!(xml, r#"<Connection other="R{src}/audio_out {output}"/>"#).unwrap();
                    }
                    if dir == "Output" && (src, output) == (id, c) {
                        write!(xml, r#"<Connection other="R{dst}/audio_in {input}"/>"#).unwrap();
                    }
                }
                xml.push_str("</Port>");
            }
            xml.push_str("</IO>");
        }
        if role == "AudioBus" {
            xml.push_str(r#"<Processor type="intreturn" active="1"/>"#);
        }
        write!(xml,r#"<Processor type="main-outs" role="Main" own-input="1" own-output="0" output="R{id}" active="1"/></Route>"#).unwrap();
    }
    xml.push_str("</Routes></Session>");
    xml
}

fn base() -> String {
    session(&[MASTER, TRACK], &[(2, 1, 1, 1), (2, 2, 1, 2)])
}

fn reject_changes(xml: &str, changes: &[(&str, &str)]) {
    assert!(plan(xml, "1").is_ok());
    for &(from, to) in changes {
        let changed = xml.replacen(from, to, 1);
        assert_ne!(xml, changed, "missing fixture pattern {from}");
        assert!(plan(&changed, "1").is_err(), "accepted {from} -> {to}");
    }
}

#[test]
fn shared_strip_fanout_and_registration_order_survive_renumbering() {
    // Group comes before its own source in XML. Track 2 feeds both Group
    // and Master. The topological order cannot be used for summation.
    let xml = session(
        &[
            MASTER,
            GROUP,
            (7, "AudioTrack", 2, 2),
            TRACK,
            (3, "AudioTrack", 1, 1),
        ],
        &[
            (2, 2, 1, 1),
            (7, 2, 1, 1),
            (7, 1, 1, 1),
            (5, 1, 1, 1),
            (5, 1, 1, 2),
            (2, 1, 5, 1),
        ],
    );
    let result = plan(&xml, "1").unwrap();
    assert_eq!(
        result.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        ["2", "5", "7", "1"]
    );
    assert!(result[0].track && result[0].inputs.is_empty() && result[0].outputs == 2);
    assert!(!result[1].track && result[1].outputs == 1);
    assert_eq!(result[1].inputs, [vec![(0, 0)]]);
    assert_eq!(
        result[3].inputs,
        [vec![(1, 0), (2, 0), (2, 1), (0, 1)], vec![(1, 0)]]
    );
    assert_eq!(plan(&xml, "5").unwrap(), result[..2]);
}

#[test]
fn names_restore_channel_numbers_even_if_xml_ports_are_reversed() {
    let xml = session(&[MASTER, TRACK], &[(2, 2, 1, 1)]).replace("R2", "Левый &amp; правый");
    let a = xml.find(r#"<Port name="R1/audio_in 1""#).unwrap();
    let b = xml.find(r#"<Port name="R1/audio_in 2""#).unwrap();
    let end = xml.find("</IO>").unwrap();
    let reversed = [&xml[..a], &xml[b..end], &xml[a..b], &xml[end..]].concat();
    let master = plan(&reversed, "1").unwrap().pop().unwrap();
    assert_eq!(master.inputs, [vec![(0, 1)], vec![]]);
}

#[test]
fn target_is_a_reachable_bus_and_no_cycle_returns_a_partial_mix() {
    for id in ["", "0", "01", " 1", "+1", "2", "99", "R1"] {
        assert!(plan(&base(), id).is_err());
    }
    let routes = [MASTER, TRACK, GROUP, (8, "AudioBus", 1, 1)];
    for edges in [
        vec![],
        vec![(5, 1, 1, 1)],
        vec![(2, 1, 5, 1)],
        vec![(5, 1, 1, 1), (2, 1, 5, 1), (5, 1, 5, 1)],
        vec![(2, 1, 1, 1), (8, 1, 1, 1), (5, 1, 8, 1), (8, 1, 5, 1)],
        vec![(2, 1, 1, 1), (5, 1, 2, 1)],
    ] {
        assert!(plan(&session(&routes, &edges), "1").is_err(), "{edges:?}");
    }
}

#[test]
fn cycle_diagnostic_follows_signal_flow() {
    let xml = session(
        &[
            MASTER,
            GROUP,
            (6, "AudioBus", 1, 1),
            (7, "AudioBus", 1, 1),
            TRACK,
        ],
        &[
            (2, 1, 1, 1),
            (5, 1, 1, 2),
            (5, 1, 6, 1),
            (6, 1, 7, 1),
            (7, 1, 5, 1),
        ],
    );
    assert!(plan(&xml, "1").unwrap_err().contains("5 → 6 → 7 → 5"));
}

#[test]
fn extconnection_markers_and_track_capture_do_not_feed_the_mix() {
    let xml = base()
        .replace(
            "<Connection ",
            r#"<ExtConnection for="Dummy"/><Connection "#,
        )
        .replace(
            r#"type="audio"></Port>"#,
            r#"type="audio"><ExtConnection for="JACK" other="system:physical_1"/></Port>"#,
        );
    assert_eq!(plan(&xml, "1").unwrap(), plan(&base(), "1").unwrap());
    reject_changes(
        &xml,
        &[
            (
                r#"<ExtConnection for="Dummy"/>"#,
                r#"<ExtConnection for="JACK" other="system:capture_2"/>"#,
            ),
            ("system:physical_1", "R2/audio_out 1"),
            ("system:physical_1", "ardour:R1/audio_in 1"),
            (
                r#"<ExtConnection for="Dummy"/>"#,
                r#"<ExtConnection for="Dummy"/><ExtConnection for="Dummy"/>"#,
            ),
        ],
    );
}

#[test]
fn reject_broken_edges_even_when_the_reverse_declaration_is_missing_on_the_bus() {
    let from = r#"<Connection other="R2/audio_out 1"/>"#;
    let to = r#"<Connection other="R1/audio_in 1"/>"#;
    reject_changes(
        &base(),
        &[
            (from, ""),
            (to, ""),
            (from, &from.repeat(2)),
            (to, &to.repeat(2)),
            (from, "<Connection/>"),
            (from, r#"<Connection other=""/>"#),
            (from, r#"<Connection other="system:capture_1"/>"#),
            (from, r#"<Connection other="R2/audio_in 1"/>"#),
            (to, r#"<Connection other="R1/audio_out 1"/>"#),
            (from, r#"<Connection other="R2/audio_out 2"/>"#),
            (to, "<Other/>"),
            (
                "</Routes>",
                r#"</Routes><IOPlugins><Port name="X/audio_send 1"><Connection other="R1/audio_in 1"/></Port></IOPlugins>"#,
            ),
        ],
    );
}

#[test]
fn structural_and_channel_mismatches_are_not_silence() {
    reject_changes(
        &base(),
        &[
            ("7003", "6000"),
            ("<Session ", "<Session xmlns=\"urn:test\" "),
            ("<Routes>", "<Routes/><Routes>"),
            ("<Routes>", "<Routes><NotRoute/>"),
            ("<Routes>", "<Routes xmlns=\"urn:test\">"),
            ("<Routes>", "<Connection other=\"R1/audio_in 1\"/><Routes>"),
            (
                "<Routes>",
                "<Port name=\"X\"><Connection other=\"ardour:R1/audio_in 1\"/></Port><Routes>",
            ),
            ("id=\"2\"", "id=\"1\""),
            ("id=\"2\"", "id=\"02\""),
            ("id=\"10001\"", "id=\"20001\""),
            ("name=\"R2\"", "name=\"R1\""),
            ("<IO ", "<IO connection=\"bundle\" "),
            ("<IO ", "<IO ignore-name=\"1\" "),
            ("<IO ", "<Processor type=\"amp\"><IO/></Processor><IO "),
            ("<Port ", "<Bundle/><Port "),
            ("R1/audio_in 1", "R1/audio_in 2"),
            ("R1/audio_in 1", "R1/audio_in 3"),
            ("direction=\"Input\"", "direction=\"Output\""),
            ("default-type=\"audio\"", "default-type=\"midi\""),
            ("type=\"audio\">", "type=\"midi\">"),
            ("AudioTrack", "MidiTrack"),
            ("AudioTrack", "AudioTrack,MidiTrack"),
            ("MasterOut", "MonitorOut"),
            ("audio-playlist", "midi-playlist"),
            ("audio-playlist", "midi-playlist=\"3\" audio-playlist"),
            ("active=\"1\"", "active=\"0\""),
            ("active=\"1\"/>", "active=\"0\"/>"),
            ("main-outs", "send"),
            ("own-input=\"1\"", "own-input=\"0\""),
            ("own-output=\"0\"", "own-output=\"1\""),
            ("output=\"R1\"", "output=\"R2\""),
            ("role=\"Main\"", "role=\"Listen\""),
            ("<Processor ", "<Processor type=\"port\"/><Processor "),
            ("<Processor ", "<Processor type=\"return\"/><Processor "),
        ],
    );
    for width in [0, 3] {
        let xml = session(&[(1, "AudioBus", 2, width), TRACK], &[(2, 1, 1, 1)]);
        assert!(plan(&xml, "1").is_err());
    }
}

#[test]
fn a_send_in_an_unrelated_strip_can_feed_the_selected_bus_without_port_links() {
    let xml = session(
        &[MASTER, TRACK, GROUP, (3, "AudioTrack", 1, 1)],
        &[(2, 1, 5, 1), (5, 1, 1, 1)],
    );
    let other = xml.replace(
        r#"output="R3" active="1"/>"#,
        r#"output="R3" active="1"/><Processor type="lv2"/>"#,
    );
    assert_eq!(plan(&other, "1").unwrap(), plan(&xml, "1").unwrap());
    reject_changes(
        &other,
        &[
            ("type=\"lv2\"", "type=\"intsend\" target=\"5\""),
            ("type=\"lv2\"", "type=\"intsend\" target=\"05\""),
            ("type=\"lv2\"", "type=\"intsend\""),
        ],
    );
}

#[test]
fn deep_bus_chain_is_iterative() {
    let mut routes = vec![MASTER, TRACK];
    let mut edges = Vec::new();
    for bus in 3..=1024 {
        routes.push((bus, "AudioBus", 1, 1));
        edges.push((bus - 1, 1, bus, 1));
    }
    edges.push((1024, 1, 1, 1));
    let out = plan(&session(&routes, &edges), "1").unwrap();
    assert_eq!(out.len(), 1024);
    assert!(out[0].track);
    for (i, node) in out.iter().enumerate().skip(1) {
        assert_eq!(node.inputs[0], [(i - 1, 0)]);
    }
}
