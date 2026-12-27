// SPDX-License-Identifier: GPL-3.0-or-later
use super::super::{Levels, Pan, PanLevels, with_bus, with_bus_root, with_pan, with_pan_root};
use super::{change, fixture, io};
use roxmltree::Document;

const VOLUME: &str =
    r#"<Controllable name="mastervolume" flags="GainLike,NotAutomatable" value="1"/>"#;
const RETURN: &str = r#"<Processor type="intreturn" active="1"/>"#;
const METER: &str = r#"<Processor type="meter" active="1"/>"#;

fn session(master: bool, inputs: usize, outputs: usize) -> String {
    let (kind, strict, volume, extra, ret) = if master {
        (
            "MasterOut",
            1,
            VOLUME,
            r#"volume-applies-to-output="1""#,
            "",
        )
    } else {
        ("AudioBus", 0, "", "", RETURN)
    };
    let input = io("Input", inputs);
    let output = io("Output", outputs);
    let bits = if inputs == 1 { "1" } else { "01" };
    format!(
        r#"<Session version="7003">
      <Config><Option name="session-monitoring" value=""/></Config>
      <Routes>
       <Route version="7003" id="26" name="Voice" default-type="audio" strict-io="{strict}" {extra}
           active="1" meter-point="MeterPostFader" disk-io-point="DiskIOPreFader" denormal-protection="0">
        <PresentationInfo flags="{kind},OrderSet"/>
        <Controllable name="solo" value="0" self-solo="0" soloed-by-upstream="0" soloed-by-downstream="0"/>
        <Controllable name="solo-safe" value="0" solo-safe="0"/>
        <Controllable name="solo-iso" value="0" solo-isolated="0"/>
        {input}{output}
        <MuteMaster mute-point="PostFader,Listen,Main,SurroundSend" muted="0"/>
        <Controllable name="mute" value="0"/>
        <Controllable name="phase" value="1" phase-invert="{bits}"/>
        {volume}
        <Pannable>
         <Controllable name="pan-azimuth" value="0.625"/>
         <Controllable name="pan-width" value="0"/>
        </Pannable>
        {ret}
        <Processor type="polarity" active="1"/>
        <Processor type="trim" active="1">
          <Controllable name="trimcontrol" value="1.25"/>
        </Processor>
        <Processor type="amp" active="1">
          <Controllable name="gaincontrol" value="0.75"/>
        </Processor>
        {METER}
        <Processor type="main-outs" active="1" role="Main" own-input="1" own-output="0" output="Voice">
          <PannerShell bypassed="0" user-panner="" linked-to-route="1"/>
        </Processor>
        <Slavable/>
       </Route>
       <Route id="8"><PresentationInfo flags="AudioTrack"/><Processor type="lv2" active="1"/></Route>
      </Routes>
    </Session>"#
    )
}

fn reject(xml: &str, expected: &str) {
    let doc = Document::parse(xml).expect("well-formed test case");
    let err = with_bus_root(doc.root_element(), "26", 2).unwrap_err();
    assert!(err.contains(expected), "expected {expected}, got {err}");
    assert_eq!(with_bus(xml, "26", 2).unwrap_err(), err);
}

#[test]
fn shared_root_distinguishes_main_buses_from_disk_tracks() {
    for (master, inputs, outputs, pan) in [
        (true, 2, 2, Pan::Balance),
        (true, 1, 1, Pan::Bypass),
        (false, 1, 1, Pan::Bypass),
        (false, 1, 2, Pan::Mono),
        (false, 2, 2, Pan::Balance),
    ] {
        let xml = session(master, inputs, outputs);
        let doc = Document::parse(&xml).unwrap();
        let root = doc.root_element();
        let (strip, levels, pan_levels) = with_bus_root(root, "26", inputs).unwrap();
        assert_eq!(
            (strip.trim, strip.gain, strip.position),
            (1.25, 0.75, 0.625)
        );
        assert_eq!(
            (strip.pan, strip.outputs, strip.mute),
            (pan, outputs, false)
        );
        assert_eq!(
            strip.invert,
            if inputs == 1 {
                vec![true]
            } else {
                vec![true, false]
            }
        );
        assert_eq!(levels, Levels::default());
        assert_eq!(pan_levels, PanLevels::default());
        assert_eq!(
            with_bus(&xml, "26", inputs).unwrap(),
            (strip, levels, pan_levels)
        );
        assert!(with_pan_root(root, "26", inputs).is_err());
        assert!(with_bus_root(doc.root(), "26", inputs).is_err());
        for other in [0, 3 - inputs, 3] {
            assert!(with_bus_root(root, "26", other).is_err());
        }
    }
    let xml = fixture(2, 2);
    let doc = Document::parse(&xml).unwrap();
    let root = doc.root_element();
    assert_eq!(
        with_pan_root(root, "119", 2).unwrap(),
        with_pan(&xml, "119", 2).unwrap()
    );
    assert!(with_bus_root(root, "119", 2).is_err());
    let nested = format!("<wrap>{xml}</wrap>");
    let doc = Document::parse(&nested).unwrap();
    assert!(with_pan_root(doc.root_element().first_element_child().unwrap(), "119", 2).is_err());
}

#[test]
fn master_output_volume_is_a_separate_stage() {
    let xml = session(true, 2, 2);
    for value in ["0.6875", "1.000000001", "2", "NaN"] {
        let altered = VOLUME.replace(r#"value="1""#, &format!(r#"value="{value}""#));
        reject(&change(&xml, VOLUME, &altered), "mastervolume");
    }
    for (from, to, expected) in [
        (VOLUME, "", "mastervolume"),
        (
            VOLUME,
            "<Controllable name=\"mastervolume\" value=\"1\"/><Controllable name=\"mastervolume\" value=\"1\"/>",
            "Повтор",
        ),
        (
            "volume-applies-to-output=\"1\"",
            "volume-applies-to-output=\"0\"",
            "volume-applies-to-output",
        ),
        ("strict-io=\"1\"", "strict-io=\"0\"", "strict-io"),
        ("AudioTrack", "MasterOut", "MasterOut"),
        ("MasterOut", "MasterOut,AudioBus", "AudioBus"),
        ("<Slavable/>", RETURN, "intreturn"),
        (
            "<Slavable/>",
            r#"<Processor type="main-volume" active="1"/>"#,
            "main-volume",
        ),
    ] {
        reject(&change(&xml, from, to), expected);
    }
    assert!(with_bus(&session(true, 1, 2), "26", 1).is_err());
    reject(
        &change(&session(false, 2, 2), "<Slavable/>", VOLUME),
        "mastervolume",
    );
}

#[test]
fn only_main_mute_applies_and_meter_position_is_transparent() {
    let xml = session(false, 2, 2)
        .replace("muted=\"0\"", "muted=\"1\"")
        .replace("name=\"mute\" value=\"0\"", "name=\"mute\" value=\"1\"");
    assert!(with_bus(&xml, "26", 2).unwrap().0.mute);
    let xml = change(&xml, ",Main", "");
    let xml = change(&xml, "bypassed=\"0\"", "bypassed=\"1\"");
    let xml = change(&xml, METER, "");
    for tap in [
        "MeterInput",
        "MeterPreFader",
        "MeterPostFader",
        "MeterOutput",
        "MeterCustom",
    ] {
        let data = change(&xml, "MeterPostFader", tap);
        let data = change(&data, "<Slavable/>", METER);
        let strip = with_bus(&data, "26", 2).unwrap().0;
        assert!(!strip.mute);
        assert_eq!(strip.pan, Pan::Bypass);
    }
}

#[test]
fn bus_automation_uses_the_track_gain_and_trim_interpolators() {
    let xml = session(false, 2, 2);
    let mut xml = xml;
    for (name, events) in [
        ("gain", "a0 0.75 a2957640 0.3125"),
        ("trim", "a0 0.8125 a2957640 1.25"),
    ] {
        let control = format!(r#"<Controllable name="{name}control""#);
        xml = change(
            &xml,
            &control,
            &format!(
                r#"<Automation><AutomationList automation-id="{name}" state="Play" time-domain="AudioTime" interpolation-style="Linear"><events>{events}</events></AutomationList></Automation>{control}"#
            ),
        );
    }
    let (_, levels, _) = with_bus(&xml, "26", 2).unwrap();
    assert_eq!(levels.gain.unwrap().ticks, [(0, 0.75), (2_957_640, 0.3125)]);
    assert_eq!(levels.trim.unwrap().ticks, [(0, 0.8125), (2_957_640, 1.25)]);
    reject(&change(&xml, "AudioTime", "BeatTime"), "AudioTime");
    reject(
        &change(&xml, r#"state="Play""#, r#"state="Touch""#),
        "автоматизац",
    );
}

#[test]
fn internal_return_requires_an_empty_input_and_correct_order() {
    let xml = session(false, 2, 2);
    let no_return = change(&xml, RETURN, "");
    assert_eq!(with_bus(&xml, "26", 2), with_bus(&no_return, "26", 2));
    reject(&change(&xml, "<Slavable/>", RETURN), "intreturn");
    reject(&change(&no_return, METER, RETURN), "intreturn");
    reject(
        &change(
            &xml,
            RETURN,
            r#"<Processor type="intreturn" active="1"><IO/></Processor>"#,
        ),
        "intreturn",
    );
    reject(
        &change(&xml, RETURN, r#"<Processor type="intreturn" active="0"/>"#),
        "intreturn",
    );
    let other = r#"<Processor type="lv2" active="1"/>"#;
    for target in ["26", "026", "invalid"] {
        let send = format!(r#"<Processor type="intsend" active="1" target="{target}"/>"#);
        let expected = if target == "invalid" { "ID" } else { "intsend" };
        reject(&change(&xml, other, &send), expected);
    }
    let unrelated = change(
        &xml,
        other,
        r#"<Processor type="intsend" active="1" target="999"/>"#,
    );
    assert_eq!(with_bus(&xml, "26", 2), with_bus(&unrelated, "26", 2));
}

#[test]
fn ambiguous_monitoring_solo_and_external_controls_are_rejected() {
    let xml = session(false, 2, 2);
    for (from, to, expected) in [
        ("AudioTrack", "MonitorOut", "MonitorOut"),
        ("AudioTrack", "SurroundMaster", "SurroundMaster"),
        (
            "session-monitoring\" value=\"\"",
            "session-monitoring\" value=\"MonitorInput\"",
            "мониторинг",
        ),
        (
            "</Config>",
            r#"<Option name="use-surround-master" value="1"/></Config>"#,
            "Surround",
        ),
        ("type=\"lv2\"", "type=\"listen\"", "Listen"),
        ("type=\"lv2\"", "type=\"intsend\" role=\"Listen\"", "Listen"),
        ("self-solo=\"0\"", "self-solo=\"1\"", "Solo"),
        ("solo-safe=\"0\"", "solo-safe=\"1\"", "solo-safe"),
        (
            "<Slavable/>",
            r#"<Slavable><Master number="1"/></Slavable>"#,
            "VCA",
        ),
        (
            "<Slavable/>",
            r#"<Controllable name="monitor" value="1"/>"#,
            "monitor",
        ),
        (
            "</Routes>",
            r#"</Routes><RouteGroups><RouteGroup routes="026"/></RouteGroups>"#,
            "RouteGroup",
        ),
        ("muted=\"0\"", "muted=\"1\"", "mute"),
        ("phase-invert=\"01\"", "phase-invert=\"10\"", "phase-invert"),
        (
            "id=\"8\">",
            r#"id="8"><Controllable name="solo" value="1"/>"#,
            "Solo",
        ),
        (
            "id=\"8\">",
            r#"id="8"><Automation><AutomationList automation-id="solo" state="Play"/></Automation>"#,
            "Solo",
        ),
    ] {
        reject(&change(&xml, from, to), expected);
    }
}

#[test]
fn bus_rejects_mixed_paths_hidden_processing_and_bad_layouts() {
    let xml = session(false, 2, 2);
    for (from, to, expected) in [
        ("id=\"8\"", "id=\"026\"", "Повтор"),
        ("AudioBus", "AudioTrack", "AudioBus"),
        ("AudioBus", "MidiBus", "AudioBus"),
        ("AudioBus", "AudioBus,AudioBus", "AudioBus"),
        (
            "strict-io=\"0\"",
            "strict-io=\"0\" audio-playlist=\"101\"",
            "плейлиста",
        ),
        (
            "strict-io=\"0\"",
            "strict-io=\"0\" midi-playlist=\"101\"",
            "плейлиста",
        ),
        (
            "strict-io=\"0\"",
            "strict-io=\"0\" route-group=\"Other\"",
            "группы",
        ),
        ("active=\"1\"", "active=\"0\"", "активн"),
        ("MeterPostFader", "BadMeter", "измерения"),
        (
            "denormal-protection=\"0\"",
            "denormal-protection=\"1\"",
            "денормализации",
        ),
        ("type=\"audio\"/>", "type=\"midi\"/>", "MIDI"),
        ("Output2", "Output1", "Повтор"),
        ("own-input=\"1\"", "own-input=\"0\"", "вход"),
        ("own-output=\"0\"", "own-output=\"1\"", "main-outs"),
        ("role=\"Main\"", "role=\"Send\"", "main-outs"),
        ("<PannerShell", "<Controllable/><PannerShell", "main-outs"),
        (
            RETURN,
            r#"<Processor type="diskreader" active="1"/>"#,
            "порядок",
        ),
        (
            RETURN,
            r#"<Processor type="triggerbox" active="1"/>"#,
            "порядок",
        ),
        (
            "<Slavable/>",
            r#"<Processor type="send" active="1"/>"#,
            "send",
        ),
        (
            "<Slavable/>",
            r#"<Processor type="lv2" active="0"/>"#,
            "lv2",
        ),
        ("<Slavable/>", METER, "meter"),
        (
            "type=\"amp\"",
            "type=\"amp\" use-user-latency=\"1\"",
            "задержка",
        ),
        (
            "type=\"trim\"",
            "type=\"trim\" target=\"1\"",
            "маршрутизация",
        ),
    ] {
        reject(&change(&xml, from, to), expected);
    }
    assert!(with_bus(&session(false, 2, 1), "26", 2).is_err());
    let mono = change(&session(false, 1, 1), "strict-io=\"0\"", "strict-io=\"1\"");
    let master = format!(
        r#"<Route id="9"><PresentationInfo flags="MasterOut"/>{}</Route></Routes>"#,
        io("Input", 2)
    );
    assert!(with_bus(&change(&mono, "</Routes>", &master), "26", 1).is_err());
    let expanded = change(&session(false, 1, 2), "strict-io=\"0\"", "strict-io=\"1\"");
    assert!(with_bus(&change(&expanded, "</Routes>", &master), "26", 1).is_ok());
}

#[test]
fn legacy_processor_overrides_cannot_change_the_render_silently() {
    for (xml, id) in [(session(false, 2, 2), "26"), (fixture(2, 2), "119")] {
        let read = |xml: &str| {
            if id == "26" {
                with_bus(xml, id, 2)
            } else {
                with_pan(xml, id, 2)
            }
        };
        let latency = change(&xml, r#"type="amp""#, r#"type="amp" user-latency="1024""#);
        assert!(read(&latency).unwrap_err().contains("задержка"));
        let disabled = change(
            &latency,
            r#"type="amp""#,
            r#"type="amp" use-user-latency="0""#,
        );
        assert_eq!(read(&disabled).unwrap(), read(&xml).unwrap());
        let external = change(
            &xml,
            r#"<Controllable name="gaincontrol""#,
            r#"<Automation path="external"/><Controllable name="gaincontrol""#,
        );
        assert!(read(&external).unwrap_err().contains("Внешний"));
    }
}
