// SPDX-License-Identifier: GPL-3.0-or-later
use super::super::{Envelope, Levels, envelope, parse, selected, with_levels};
use super::{change, fixture};
use roxmltree::Document;

const GAIN_OFF: &str = r#"<AutomationList automation-id="gain" state="Off"/>"#;

fn play(parameter: &str, id: u64, style: &str, events: &str) -> String {
    format!(
        r#"<AutomationList automation-id="{parameter}" id="{id}" interpolation-style="{style}"
             time-domain="AudioTime" state="Play"><events>{events}</events></AutomationList>"#
    )
}

pub(super) fn gain(style: &str, events: &str) -> String {
    change(&fixture(2, 2), GAIN_OFF, &play("gain", 141, style, events))
}

pub(super) fn trim(xml: &str, events: &str) -> String {
    let control = r#"<Controllable name="trimcontrol" value="1.125"/>"#;
    let list = play("trim", 143, "Logarithmic", events);
    change(
        xml,
        control,
        &format!("<Automation>{list}</Automation>{control}"),
    )
}

#[test]
fn separate_static_levels_and_sample_accurate_playback() {
    // Voice 119 from a 7003 two-channel save. Two adjacent sub-sample
    // positions exercise the superclock precision independently of the rate.
    let xml = trim(
        &gain(
            "Exponential",
            "a0 0.3125\na2957640 1.125\na2957641 0.50000002980232239\n",
        ),
        "a29400000 1.125",
    );
    assert!(parse(&xml, "119", 2).is_err());
    let (strip, levels) = with_levels(&xml, "119", 2).unwrap();
    assert_eq!(strip, parse(&fixture(2, 2), "119", 2).unwrap());
    assert_eq!(
        levels,
        Levels {
            gain: Some(Envelope {
                ticks: vec![
                    (0, 0.3125),
                    (2_957_640, 1.125),
                    (2_957_641, 0.5000000298023224)
                ],
                mode: "gain".into(),
            }),
            trim: Some(Envelope {
                ticks: vec![(29_400_000, 1.125)],
                mode: "log".into(),
            }),
        }
    );
}

#[test]
fn supported_modes_off_and_single_points_are_distinct() {
    for (style, mode) in [
        ("Linear", "linear"),
        ("Exponential", "gain"),
        ("Discrete", "step"),
        ("Curved", "spline"),
        ("Logarithmic", "log"),
    ] {
        let xml = gain(style, "a29400000 3.75e-1");
        assert!(parse(&xml, "119", 2).is_err());
        let (_, levels) = with_levels(&xml, "119", 2).unwrap();
        assert_eq!(
            levels.gain,
            Some(Envelope {
                mode: mode.into(),
                ticks: vec![(29_400_000, 0.375)],
            })
        );
        assert!(levels.trim.is_none());
        let off = change(&xml, "Play\"", "Off\"");
        assert_eq!(with_levels(&off, "119", 2).unwrap().1, Levels::default());
        assert_eq!(parse(&off, "119", 2).unwrap().gain, 0.75);
    }
    let xml = trim(&fixture(2, 2), "a0 0.10000000149011612 a1 10");
    let (_, levels) = with_levels(&xml, "119", 2).unwrap();
    assert!(levels.gain.is_none());
    assert_eq!(
        levels.trim.unwrap().ticks,
        [(0, f64::from(0.1_f32)), (1, 10.)]
    );
}

#[test]
fn saved_play_without_events_uses_unity_instead_of_the_manual_level() {
    // Ardour 7003 preserves Play without events across save/reopen. The
    // empty curve must reach playback even when the gain control is 0.75.
    let xml = change(
        &gain("Exponential", "a0 1"),
        "><events>a0 1</events></AutomationList>",
        "/>",
    );
    assert!(parse(&xml, "119", 2).is_err());
    let (strip, levels) = with_levels(&xml, "119", 2).unwrap();
    assert_eq!(strip.gain, 0.75);
    assert_eq!(
        levels.gain,
        Some(Envelope {
            mode: "gain".into(),
            ticks: vec![]
        })
    );
    assert!(levels.trim.is_none());
}

#[test]
fn invalid_or_ambiguous_time_value_pairs_fail_closed() {
    for text in [
        "",
        "   ",
        "a0",
        "a0 1 a1",
        "a0 1 1",
        "1 0.5",
        "b0 0.5",
        "a-1 0.5",
        "a+1 0.5",
        "a1.5 0.5",
        "a1 1 a1 0.125",
        "a1 0 a0 0.5",
        "a9007199254740992 1",
        "a18446744073709551615 0",
        "a0 -0.5",
        "a0 2.0000000001",
        "a0 NaN",
        "a0 1e500",
        "a0 2.4e-310",
        "a0 1e-500",
        "a0 -1e-500",
        "a0 inf",
        "a0 .5<!-- gap -->a1 1",
        "a0 .5<point/>a1 1",
    ] {
        assert!(
            with_levels(&gain("Exponential", text), "119", 2).is_err(),
            "{text}"
        );
    }
    assert!(with_levels(&gain("Logarithmic", "a0 0"), "119", 2).is_err());
    for text in ["a0 0", "a0 0.099", "a0 10.01"] {
        assert!(with_levels(&trim(&fixture(2, 2), text), "119", 2).is_err());
    }
    let xml = gain("Linear", "a0 0 a9007199254740991 2");
    let (_, levels) = with_levels(&xml, "119", 2).unwrap();
    assert_eq!(levels.gain.unwrap().ticks, [(0, 0.), ((1 << 53) - 1, 2.)]);
}

#[test]
fn only_the_direct_amp_and_trim_owners_can_supply_playback() {
    let xml = gain("Exponential", "a0 1");
    for (from, to) in [
        ("AudioTime", "BeatTime"),
        (r#"time-domain="AudioTime""#, ""),
        (r#"interpolation-style="Exponential""#, ""),
        (r#"automation-id="gain""#, ""),
        ("Exponential", "Unknown"),
        ("state=\"Play\"", "state=\"Touch\""),
        ("state=\"Play\"", "state=\"Latch\""),
        ("state=\"Play\"", "state=\"Write\""),
        ("state=\"Play\"", "state=\"Unexpected\""),
        ("state=\"Play\"", ""),
        ("<events>a0 1</events>", "<events/>"),
        ("<events>a0 1</events>", "a0 1"),
        ("<events>a0 1</events>", "<points/>"),
        ("</events>", "</events><events>a1 0</events>"),
        ("</events>", "</events><point/>"),
        ("automation-id=\"gain\"", "automation-id=\"trim\""),
        ("automation-id=\"gain\"", "automation-id=\"send\""),
        (
            "</Automation>",
            "</Automation><Automation><AutomationList automation-id=\"gain\" state=\"Off\"/></Automation>",
        ),
        (
            "<Controllable name=\"gaincontrol\"",
            "<Automation/><Controllable name=\"gaincontrol\"",
        ),
    ] {
        let bad = change(&xml, from, to);
        assert!(with_levels(&bad, "119", 2).is_err(), "{from} → {to}");
    }
    let both = trim(&xml, "a0 1");
    let repeated = change(&both, "id=\"143\"", "id=\"0141\"");
    assert!(with_levels(&repeated, "119", 2).is_err());
    let list = play("gain", 141, "Exponential", "a0 1");
    let nested = change(
        &xml,
        &list,
        &format!("<Processor type=\"amp\"><Automation>{list}</Automation></Processor>"),
    );
    assert!(with_levels(&nested, "119", 2).is_err());
}

#[test]
fn lists_on_other_routes_do_not_drive_the_selected_strip() {
    let xml = gain("Linear", "a0 0.375");
    let other = play("gain", 141, "Linear", "a0 1");
    let xml = change(
        &xml,
        "</Route>",
        &format!("<Automation>{other}</Automation></Route>"),
    );
    let (_, levels) = with_levels(&xml, "119", 2).unwrap();
    assert_eq!(levels.gain.unwrap().ticks, [(0, 0.375)]);
}

#[test]
fn excessive_inactive_lists_are_also_bounded() {
    use std::fmt::Write;
    let mut extra = String::new();
    for index in 0..64 {
        write!(
            extra,
            r#"<AutomationList automation-id="extra-{index}" state="Off"/>"#
        )
        .unwrap();
    }
    let xml = change(
        &fixture(2, 2),
        "</Automation>",
        &format!("{extra}</Automation>"),
    );
    assert!(parse(&xml, "119", 2).is_err());
    assert!(with_levels(&xml, "119", 2).is_err());
}

#[test]
fn the_two_envelopes_share_one_point_budget() {
    let xml = trim(&gain("Linear", "a0 1 a1 0.875 a2 0.5"), "a3 1 a4 0.375");
    let document = Document::parse(&xml).unwrap();
    let route = selected(document.root_element(), "119").unwrap();
    assert!(envelope::read(route, true, None, 5).is_ok());
    assert!(envelope::read(route, true, None, 4).is_err());
}
