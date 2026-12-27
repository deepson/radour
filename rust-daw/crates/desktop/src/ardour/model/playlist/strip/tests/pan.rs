// SPDX-License-Identifier: GPL-3.0-or-later
use super::super::{Envelope, Pan, PanLevels, envelope, parse, selected, with_levels, with_pan};
use super::{change, fixture, levels};
use roxmltree::Document;

fn automation(name: &str, id: u64, text: Option<&str>) -> String {
    let list = format!(
        r#"<AutomationList automation-id="pan-{name}" id="{id}" interpolation-style="Linear" time-domain="AudioTime" state="Play""#
    );
    match text {
        Some(text) => format!("{list}><events>{text}</events></AutomationList>"),
        None => format!("{list}/>"),
    }
}

fn play(xml: &str, uri: &str, position: Option<&str>, width: Option<&str>) -> String {
    let group = format!(
        r#"<Controllable name="pan-elevation" value="0"/>
        <Controllable name="pan-frontback" value="0"/>
        <Controllable name="pan-lfe" value="0"/>
        <Automation>{}{}{}{}{}</Automation>"#,
        automation("azimuth", 156, position),
        automation("elevation", 158, None),
        automation("width", 160, width),
        automation("frontback", 162, None),
        automation("lfe", 164, None),
    );
    let xml = change(
        xml,
        r#"<Automation><AutomationList automation-id="pan-width" state="Off"/></Automation>"#,
        &group,
    );
    let xml = if uri == "2in2out" {
        xml
    } else {
        change(&xml, "-0.625", "0")
    };
    change(
        &xml,
        r#"user-panner="""#,
        &format!(r#"user-panner="http://ardour.org/plugin/panner_{uri}""#),
    )
}

fn linear(ticks: &[(i64, f64)]) -> Envelope {
    Envelope {
        ticks: ticks.to_vec(),
        mode: "linear".into(),
    }
}

#[test]
fn stereo_reads_both_curves_even_when_only_one_has_points() {
    for position in [
        Some("a1749301 0.23719000000000001 a66337717 0.93750999999999995"),
        None,
    ] {
        for width in [Some("a29400000 -0.375"), None] {
            let xml = play(&fixture(2, 2), "2in2out", position, width);
            assert!(parse(&xml, "119", 2).is_err());
            assert!(with_levels(&xml, "119", 2).is_err());
            let (strip, _, pan) = with_pan(&xml, "119", 2).unwrap();
            assert_eq!(strip.pan, Pan::Stereo);
            assert_eq!((strip.position, strip.width), (0.4375, -0.625));
            let expected = if position.is_some() {
                linear(&[(1_749_301, 0.23719), (66_337_717, 0.93751)])
            } else {
                linear(&[])
            };
            assert_eq!(pan.position, Some(expected));
            assert_eq!(
                pan.width,
                Some(if width.is_some() {
                    linear(&[(29_400_000, -0.375)])
                } else {
                    linear(&[])
                })
            );
            let off = xml.replace(r#"state="Play""#, r#"state="Off""#);
            assert_eq!(with_pan(&off, "119", 2).unwrap().2, PanLevels::default());
            assert_eq!(parse(&off, "119", 2).unwrap(), strip);
        }
    }
}

#[test]
fn mono_and_balance_read_only_position_and_refuse_hidden_points() {
    for (channels, uri, kind) in [(1, "1in2out", Pan::Mono), (2, "balance", Pan::Balance)] {
        let xml = play(&fixture(channels, 2), uri, None, None);
        let (strip, _, pan) = with_pan(&xml, "119", channels).unwrap();
        assert_eq!(strip.pan, kind);
        assert_eq!(
            pan,
            PanLevels {
                position: Some(linear(&[])),
                width: None
            }
        );
        for (style, mode) in [
            ("Linear", "linear"),
            ("Discrete", "step"),
            ("Curved", "spline"),
        ] {
            let xml = play(&fixture(channels, 2), uri, Some("a0 0 a1 1"), None);
            let xml = change(&xml, "Linear", style);
            let (_, _, pan) = with_pan(&xml, "119", channels).unwrap();
            let position = pan.position.unwrap();
            assert_eq!(position.ticks, [(0, 0.), (1, 1.)]);
            assert_eq!(position.mode, mode);
            assert!(pan.width.is_none());
        }
        let manual = change(
            &xml,
            r#"name="pan-width" value="0""#,
            r#"name="pan-width" value="0.5""#,
        );
        assert!(with_pan(&manual, "119", channels).is_err());
        let hidden = play(&fixture(channels, 2), uri, Some("a0 1"), Some("a0 0"));
        assert!(with_pan(&hidden, "119", channels).is_err());
    }
}

#[test]
fn levels_and_pan_share_the_budget_and_keep_independent_modes() {
    let levels = levels::trim(&levels::gain("Exponential", "a0 1 a1 0"), "a3 1.25");
    let xml = play(&levels, "2in2out", Some("a0 1 a1 0"), Some("a1 -1 a2 1"));
    let xml = change(
        &xml,
        r#"id="160" interpolation-style="Linear""#,
        r#"id="160" interpolation-style="Discrete""#,
    );
    let (_, active, pan) = with_pan(&xml, "119", 2).unwrap();
    assert_eq!(active, with_levels(&levels, "119", 2).unwrap().1);
    assert_eq!(pan.position.unwrap().mode, "linear");
    let width = pan.width.unwrap();
    assert_eq!(width.mode, "step");
    assert_eq!(width.ticks, [(1, -1.), (2, 1.)]);
    let doc = Document::parse(&xml).unwrap();
    let route = selected(doc.root_element(), "119").unwrap();
    assert!(envelope::read(route, true, Some(Pan::Stereo), 7).is_ok());
    assert!(envelope::read(route, true, Some(Pan::Stereo), 6).is_err());
}

#[test]
fn invalid_play_group_is_never_treated_as_static() {
    let xml = play(
        &fixture(2, 2),
        "2in2out",
        Some("a0 0.375"),
        Some("a1 -0.375"),
    );
    let rejected = |bad: &str| {
        Document::parse(bad).unwrap();
        assert!(with_pan(bad, "119", 2).is_err(), "{bad}");
    };
    for (from, to) in [
        ("Play\"", "Off\""),
        ("Play\"", "Touch\""),
        ("Play\"", "Write\""),
        ("Play\"", "Latch\""),
        ("AudioTime", "BeatTime"),
        ("Linear", "Logarithmic"),
        ("Linear", "Exponential"),
        ("a0 0.375", "a0 -0.0001"),
        ("a0 0.375", "a0 1.0001"),
        ("a1 -0.375", "a1 -1.0001"),
        ("a1 -0.375", "a1 1.0001"),
        ("a1 -0.375", "a1 NaN"),
        ("a1 -0.375", "a1 1 a1 0"),
        ("a1 -0.375", "b1 1"),
        ("a1 -0.375", ""),
        ("bypassed=\"0\"", "bypassed=\"1\""),
        ("</Pannable>", "<Automation/></Pannable>"),
        ("<Slavable/>", r#"<Processor type="lv2" active="0"/>"#),
        (
            "<Pannable>",
            r#"<Pannable><Processor type="lv2" active="0"/>"#,
        ),
        (r#"name="pan-lfe" value="0""#, r#"name="pan-lfe" value="1""#),
        (r#"id="164""#, r#"id="0156""#),
        ("pan-frontback", "pan-elevation"),
        (
            r#"automation-id="pan-elevation""#,
            r#"automation-id="pan-lfe""#,
        ),
        (
            r#"automation-id="pan-elevation""#,
            r#"automation-id="pan-unknown""#,
        ),
    ] {
        rejected(&change(&xml, from, to));
    }
    for (name, id) in [("elevation", 158), ("frontback", 162), ("lfe", 164)] {
        let empty = automation(name, id, None);
        rejected(&change(&xml, &empty, ""));
        rejected(&change(&xml, &empty, &automation(name, id, Some("a0 0"))));
        rejected(&change(&xml, &empty, &empty.replace("Play", "Off")));
    }
    let doc = Document::parse(&xml).unwrap();
    let group = doc
        .descendants()
        .find(|n| {
            n.has_tag_name("Automation")
                && n.parent_element()
                    .is_some_and(|p| p.has_tag_name("Pannable"))
        })
        .unwrap();
    let group = &xml[group.range()];
    let moved = change(&change(&xml, group, ""), "<Slavable/>", group);
    rejected(&moved);
    let list = automation("lfe", 164, None);
    let split_group = change(
        &change(&xml, &list, ""),
        "</Pannable>",
        &format!("<Automation>{list}</Automation></Pannable>"),
    );
    rejected(&split_group);
}
