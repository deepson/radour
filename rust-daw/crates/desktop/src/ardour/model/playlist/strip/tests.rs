// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Levels, Pan, PanLevels, Strip, parse, with_levels, with_pan};

mod levels;
mod pan;

fn fixture(inputs: usize, outputs: usize) -> String {
    fn io(direction: &str, count: usize) -> String {
        let mut io = format!(r#"<IO direction="{direction}" name="Voice" default-type="audio">"#);
        for n in 1..=count {
            io.push_str(&format!(
                r#"<Port name="{direction}{n}" direction="{direction}" type="audio"/>"#
            ));
        }
        io + "</IO>"
    }
    let input = io("Input", inputs);
    let output = io("Output", outputs);
    let phase = "0".repeat(inputs);
    format!(
        r#"<Session version="7003">
      <Routes>
       <Route id="8" default-type="midi"><Processor type="lv2" active="1"/></Route>
       <Route version="7003" id="119" default-type="audio" mode="Normal" active="1"
              disk-io-point="DiskIOPreFader" audio-playlist="182" denormal-protection="0">
        <PresentationInfo flags="AudioTrack,OrderSet"/>
        <Controllable name="solo" value="0" self-solo="0" soloed-by-upstream="0" soloed-by-downstream="0"/>
        <Controllable name="solo-safe" value="0" solo-safe="0"/>
        <Controllable name="solo-iso" value="0" solo-isolated="0"/>
        {input}{output}
        <MuteMaster mute-point="PostFader,Listen,Main,SurroundSend" muted="0"/>
        <Controllable name="mute" value="0"/>
        <Controllable name="phase" value="0" phase-invert="{phase}"/>
        <Automation><AutomationList automation-id="mute" state="Off"/></Automation>
        <Pannable>
         <Controllable name="pan-azimuth" value="0.4375"/>
         <Controllable name="pan-width" value="-0.625"/>
         <Automation><AutomationList automation-id="pan-width" state="Off"/></Automation>
        </Pannable>
        <Processor id="1" type="diskwriter" active="1"/>
        <Processor id="2" type="diskreader" active="1"/>
        <Processor id="3" type="triggerbox" data-type="audio" active="1">
          <Triggers><Trigger index="0"/></Triggers>
        </Processor>
        <Processor id="4" type="polarity" active="1"/>
        <Processor id="5" type="trim" active="1">
          <Controllable name="trimcontrol" value="1.125"/>
        </Processor>
        <Processor id="6" type="amp" active="1">
          <Controllable name="gaincontrol" value="0.75"/>
          <Automation><AutomationList automation-id="gain" state="Off"/></Automation>
        </Processor>
        <Processor id="7" type="meter" active="1"/>
        <Processor id="9" type="main-outs" active="1" role="Main" own-output="0" output="Voice">
          <PannerShell bypassed="0" user-panner="" linked-to-route="1"/>
        </Processor>
        <Slavable/>
        <Controllable name="monitor" value="0" monitoring=""/>
        <Controllable name="rec-enable" value="0"/>
       </Route>
      </Routes>
      <Playlists><Playlist id="182" type="audio" frozen="0"/></Playlists>
      <RouteGroups><RouteGroup routes="11 1190 "/></RouteGroups>
    </Session>"#
    )
}

fn change(xml: &str, from: &str, to: &str) -> String {
    assert!(xml.contains(from), "missing test marker {from}");
    xml.replacen(from, to, 1)
}

fn selection(xml: &str, channels: usize) -> Strip {
    let strip = parse(xml, "119", channels).unwrap();
    assert_eq!(
        with_levels(xml, "119", channels).unwrap(),
        (strip.clone(), Levels::default())
    );
    assert_eq!(
        with_pan(xml, "119", channels).unwrap(),
        (strip.clone(), Levels::default(), PanLevels::default())
    );
    strip
}

fn rejects(changes: &[(&str, &str, &str)]) {
    let xml = fixture(2, 2);
    for &(from, to, expected) in changes {
        let bad = change(&xml, from, to);
        for err in [
            parse(&bad, "119", 2).expect_err(to),
            with_levels(&bad, "119", 2).expect_err(to),
            with_pan(&bad, "119", 2).expect_err(to),
        ] {
            assert!(err.contains(expected), "{from} → {to} · {err}");
        }
    }
}

#[test]
fn empty_user_panner_selects_the_highest_priority_matching_geometry() {
    for (inputs, outputs, pan) in [(1, 1, Pan::Bypass), (1, 2, Pan::Mono), (2, 2, Pan::Balance)] {
        let xml = fixture(inputs, outputs);
        let state = selection(&xml, inputs);
        assert_eq!(
            state,
            Strip {
                trim: 1.125,
                gain: 0.75,
                invert: vec![false; inputs],
                mute: false,
                position: 0.4375,
                width: -0.625,
                pan,
                outputs,
            }
        );
        let bypass = change(&xml, "bypassed=\"0\"", "bypassed=\"1\"");
        assert_eq!(
            selection(&bypass, inputs),
            Strip {
                pan: Pan::Bypass,
                ..state
            }
        );
    }
}

#[test]
fn explicit_panners_and_loaded_float_precision() {
    for (inputs, uri, pan) in [
        (1, "1in2out", Pan::Mono),
        (2, "balance", Pan::Balance),
        (2, "2in2out", Pan::Stereo),
    ] {
        let xml = change(
            &fixture(inputs, 2),
            "user-panner=\"\"",
            &format!("user-panner=\"http://ardour.org/plugin/panner_{uri}\""),
        );
        let xml = xml.replace("0.4375", "0.3381").replace("-0.625", "-0.4147");
        let s = selection(&xml, inputs);
        assert_eq!(s.pan, pan);
        assert_eq!(s.position, f64::from(0.3381f32));
        assert_eq!(s.width, f64::from(-0.4147f32));
    }
}

#[test]
fn phase_bit_zero_is_the_first_channel_and_only_main_mutes_the_output() {
    let xml = fixture(2, 2);
    for mask in 0..4 {
        let xml = change(
            &xml,
            r#"phase" value="0" phase-invert="00"#,
            &format!(r#"phase" value="{mask}" phase-invert="{mask:02b}"#),
        );
        assert_eq!(selection(&xml, 2).invert, [mask & 1 != 0, mask & 2 != 0]);
    }
    let muted = change(&xml, r#"mute" value="0"#, r#"mute" value="1"#)
        .replace("muted=\"0\"", "muted=\"1\"");
    assert!(selection(&muted, 2).mute);
    assert!(!selection(&change(&muted, ",Main", ""), 2).mute);
    assert_eq!(selection(&change(&xml, "0.75", "0"), 2).gain, 0.);
}

#[test]
fn geometry_and_identity_must_be_unambiguous() {
    for (i, o, channels) in [
        (1, 2, 0),
        (1, 2, 2),
        (2, 2, 1),
        (2, 1, 2),
        (2, 3, 2),
        (2, 0, 2),
        (3, 2, 3),
    ] {
        assert!(parse(&fixture(i, o), "119", channels).is_err());
    }
    assert!(parse(&fixture(2, 2), "999", 2).is_err());
    assert!(parse("<Session/>", "119", 2).is_err());
    assert!(parse("<Session>", "119", 2).is_err());
    rejects(&[
        ("7003", "7002", "7003"),
        ("id=\"8\"", "id=\"119\"", "Повтор"),
        ("AudioTrack", "AudioBus", "AudioTrack"),
        ("audio-playlist", "midi-playlist", "MIDI"),
        ("<Playlists>", "<Playlists><Playlist id=\"182\"/>", "Повтор"),
        ("frozen=\"0\"", "frozen=\"1\"", "плейлист"),
        ("<Slavable/>", "<freeze-info/>", "заморожен"),
        (
            "denormal-protection=\"0\"",
            "denormal-protection=\"1\"",
            "денормализации",
        ),
        ("Output2", "Output1", "Повтор"),
        ("type=\"audio\"/>", "type=\"midi\"/>", "MIDI"),
        ("own-output=\"0\"", "own-output=\"1\"", "main-outs"),
        (
            "linked-to-route=\"1\"",
            "linked-to-route=\"0\"",
            "PannerShell",
        ),
        ("user-panner=\"\"", "user-panner=\"unknown\"", "пэннер"),
        (
            "user-panner=\"\"",
            "user-panner=\"http://ardour.org/plugin/panner_1in2out\"",
            "пэннер",
        ),
    ]);
}

#[test]
fn no_hidden_processing_or_unverified_channel_remap() {
    rejects(&[
        ("DiskIOPreFader", "DiskIOPostFader", "DiskIOPreFader"),
        ("DiskIOPreFader", "DiskIOCustom", "DiskIOPreFader"),
        ("type=\"diskreader\"", "type=\"amp\"", "порядок"),
        ("type=\"amp\"", "type=\"trim\"", "порядок"),
        (
            "type=\"amp\" active=\"1\"",
            "type=\"amp\" active=\"0\"",
            "отключённого",
        ),
        (
            "type=\"diskreader\"",
            "type=\"diskreader\" use-user-latency=\"1\"",
            "задержк",
        ),
        (
            "<Trigger index",
            "<Trigger region=\"300\" index",
            "TriggerBox",
        ),
        (
            "<Slavable/>",
            "<Processor type=\"lv2\" active=\"1\"/>",
            "lv2",
        ),
        (
            "<Slavable/>",
            "<Processor type=\"vst3\" active=\"0\"/>",
            "vst3",
        ),
        (
            "<Slavable/>",
            "<Processor type=\"send\" active=\"1\"/>",
            "send",
        ),
        ("<Slavable/>", "<Processor type=\"return\"/>", "active"),
        (
            "<Slavable/>",
            "<Processor type=\"meter\" active=\"1\"/>",
            "meter",
        ),
    ]);
}

#[test]
fn reject_dynamic_and_external_controls() {
    rejects(&[
        ("1190 ", "119 ", "RouteGroup"),
        (
            "<Slavable/>",
            "<Slavable><Master number=\"1\"/></Slavable>",
            "VCA",
        ),
        (
            "0.75\"/>",
            "0.75\"><masters><master id=\"42\"/></masters></Controllable>",
            "VCA",
        ),
        ("self-solo=\"0\"", "self-solo=\"1\"", "Solo"),
        (
            "soloed-by-upstream=\"0\"",
            "soloed-by-upstream=\"2\"",
            "Solo",
        ),
        ("solo-isolated=\"0\"", "solo-isolated=\"1\"", "solo-iso"),
        (
            "<Processor type=\"lv2\"",
            "<Controllable name=\"solo\" value=\"1\"/><Processor type=\"lv2\"",
            "Solo",
        ),
        (
            "monitoring=\"\"",
            "monitoring=\"MonitorInput\"",
            "мониторинг",
        ),
        (
            "rec-enable\" value=\"0\"",
            "rec-enable\" value=\"1\"",
            "записи",
        ),
        (
            "mute\" state=\"Off\"",
            "mute\" state=\"Play\"",
            "автоматизац",
        ),
        (
            "gain\" state=\"Off\"",
            "gain\" state=\"Write\"",
            "автоматизац",
        ),
        (
            "pan-width\" state=\"Off\"",
            "pan-width\" state=\"Touch\"",
            "автоматизац",
        ),
        ("state=\"Off\"", "", "автоматизац"),
    ]);
}

#[test]
fn controls_and_routing_cannot_be_guessed_or_clamped() {
    rejects(&[
        ("1.125", "0.099", "trimcontrol"),
        ("1.125", "10.001", "trimcontrol"),
        ("0.75", "NaN", "gaincontrol"),
        ("0.75", "2.1", "gaincontrol"),
        ("0.75", "-0.1", "gaincontrol"),
        ("0.4375", "inf", "pan-azimuth"),
        ("-0.625", "-1.1", "pan-width"),
        ("phase-invert=\"00\"", "phase-invert=\"0\"", "phase-invert"),
        ("phase-invert=\"00\"", "phase-invert=\"01\"", "phase-invert"),
        ("phase-invert=\"00\"", "phase-invert=\"ab\"", "phase-invert"),
        ("muted=\"0\"", "muted=\"1\"", "MuteMaster"),
        ("PostFader,Listen", "Sidechain", "mute-point"),
        ("bypassed=\"0\"", "bypassed=\"unknown\"", "bypassed"),
        (
            "<Pannable>",
            "<Pannable><Controllable name=\"pan-width\" value=\"1\"/>",
            "Повтор",
        ),
        ("<Slavable/>", "<MuteMaster muted=\"0\"/>", "Повтор"),
        (
            r#"value="1.125"/>"#,
            r#"value="1.125"/><Controllable name="other"/>"#,
            "Повтор",
        ),
    ]);
}

#[test]
fn no_conflicting_numeric_ids_controls_or_main_outs() {
    rejects(&[
        (r#"id="8""#, r#"id="0119""#, "Повтор"),
        (r#"id="6" type="amp""#, r#"id="05" type="amp""#, "ID"),
        ("1190 ", "0119 ", "RouteGroup"),
        (r#"output="Voice""#, r#"output="Other""#, "main-outs"),
        (
            "</Processor>\n        <Slavable",
            "<IO/></Processor>\n        <Slavable",
            "main-outs",
        ),
        (
            "<Pannable>",
            r#"<Controllable name="gaincontrol" value="0.5"/><Pannable>"#,
            "gaincontrol",
        ),
        (
            "</Automation>",
            r#"<AutomationList automation-id="mute" state="Off"/></Automation>"#,
            "автоматизац",
        ),
    ]);
}

#[test]
fn decimal_rounding_at_a_binary32_midpoint_matches_the_pbd_loader() {
    // Decimal representations of two exactly half-way binary64 values as
    // written with 17 significant digits. Direct decimal → f32 rounds up.
    let xml = fixture(2, 2)
        .replace("0.4375", "0.50000002980232239")
        .replace("1.125", "1.0000000596046448");
    let state = selection(&xml, 2);
    assert_eq!(state.position, 0.5);
    assert_eq!(state.trim, 1.);
}
