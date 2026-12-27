// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Axis, Drag, ListOffset, Rc, RouteGroup, group_colors, in_order, px};

#[test]
fn last_track_aligns_to_top_and_taller_tracks_can_scroll() {
    let mut a = Axis::default();
    a.push(100., 1, None);
    a.push(320., 2, None);
    a.push(40., 3, None);
    assert_eq!(a.padding(240.), 200.);
    let bottom = a.locate(1000., 240.);
    assert_eq!(bottom.item_ix, 2);
    assert_eq!(bottom.offset_in_item, px(0.));
    assert_eq!(a.offset(a.locate(212.25, 240.)), 212.25);
    a.push(500., 4, None);
    assert_eq!(a.padding(240.), 0.);
    assert_eq!(a.offset(a.locate(1000., 240.)), 720.);
}

#[test]
fn timeline_ids_include_the_master_in_place_and_exclude_hidden_and_foldback() {
    // The last lane in the console has a visible 80 px automation lane.
    let console = [
        ("tall", 300.),
        ("foldback", 500.),
        ("hidden", 200.),
        ("master", 70.),
        ("tiny", 30. + 80.),
    ];
    let ids = ["tiny", "master", "tall"].map(String::from);
    let mut a = Axis::default();
    for &(_, height) in in_order(&ids, &console, |t| t.0) {
        a.push(height, 0, None);
    }
    assert_eq!(a.bands.len(), 3);
    assert_eq!(a.padding(320.), 20.);
    assert_eq!(a.locate(109.75, 320.).item_ix, 0);
    assert_eq!(a.locate(110., 320.).item_ix, 1);
    assert_eq!(a.locate(180., 320.).item_ix, 2);
    assert_eq!(a.limit(320.), 180.);
    assert_eq!(in_order(&[], &console, |t| t.0).count(), 0);
}

#[test]
fn dragging_the_painted_thumb_does_not_jump_on_dense_tracks() {
    let mut a = Axis::default();
    for _ in 0..10_000 {
        a.push(100., 1, None);
    }
    let a = Rc::new(a);
    let original = ListOffset {
        item_ix: 5000,
        offset_in_item: px(11.25),
    };
    for factor in [1., 1.25, 1.5, 2.] {
        let rail = a.rail(0., 400., 1. / factor);
        assert_eq!(rail.thumb, 2. / factor);
        assert_eq!(rail.top(rail.limit) + rail.thumb, rail.height);
        let y = rail.top(a.offset(original)) + 1.5 / factor;
        let drag = Drag::begin(a.clone(), original, &rail, y);
        assert_eq!(drag.target(&rail, y), original);
        assert_eq!(drag.target(&rail, 0.), ListOffset::default());
        let end = drag.target(&rail, 400.);
        assert_eq!(end.item_ix, 9999);
        assert_eq!(end.offset_in_item, px(0.));
        assert_eq!(drag.target(&rail, y), original);
    }
}

#[test]
fn edge_clicks_follow_the_next_movement_without_a_dead_zone() {
    let mut a = Axis::default();
    for h in [100., 300., 600.] {
        a.push(h, 1, None);
    }
    let a = Rc::new(a);
    let rail = a.rail(0., 250., 1.);
    let original = a.locate(300., 250.);
    let first = Drag::begin(a.clone(), original, &rail, 2.);
    assert_eq!(first.target(&rail, 2.), ListOffset::default());
    assert_eq!(a.offset(first.target(&rail, 3.)), 4.);
    let last = Drag::begin(a.clone(), original, &rail, 249.);
    assert_eq!(last.target(&rail, 249.).offset_in_item, px(350.));
    assert_eq!(last.target(&rail, 248.).offset_in_item, px(346.));
    let middle = Drag::begin(a.clone(), ListOffset::default(), &rail, 125.);
    assert_eq!(a.offset(middle.target(&rail, 125.)), 375.);
}

#[test]
fn empty_and_short_lists_have_no_scroll_travel() {
    let mut a = Axis::default();
    for height in [None, Some(40.)] {
        if let Some(h) = height {
            a.push(h, 1, None);
        }
        let rail = a.rail(0., 300., 0.8);
        assert_eq!(rail.thumb, 300.);
        assert_eq!(rail.top(999.), 0.);
        assert_eq!(
            a.locate(rail.shift(0., 100.), rail.height),
            ListOffset::default()
        );
    }
}

#[test]
fn both_thumb_edges_preserve_fractional_offsets_and_reach_exact_limits() {
    let mut a = Axis::default();
    for _ in 0..10_000 {
        a.push(91.3, 1, None);
    }
    let a = Rc::new(a);
    for factor in [1., 1.25, 1.5, 2.] {
        let rail = a.rail(172., 369., 1. / factor);
        for item_ix in [3, 20, 110, 310, 1398, 5012, 7890, 9876] {
            let at = ListOffset {
                item_ix,
                offset_in_item: px(11.25),
            };
            let top = rail.origin + rail.top(a.offset(at));
            for y in [top, top + rail.thumb] {
                let d = Drag::begin(a.clone(), at, &rail, y);
                assert_eq!(d.target(&rail, y), at);
                assert_eq!(d.target(&rail, rail.origin), ListOffset::default());
                assert_eq!(
                    d.target(&rail, rail.origin + rail.height),
                    ListOffset {
                        item_ix: 9999,
                        offset_in_item: px(0.)
                    }
                );
            }
        }
    }
}

#[test]
fn group_stripe_and_enabled_tint_choose_first_matches_independently() {
    let group = |rgb, color, tracks: &[&str]| RouteGroup {
        id: String::new(),
        name: String::new(),
        tracks: tracks.iter().map(|t| t.to_string()).collect(),
        rgb,
        color,
        active: true,
        gain: false,
        relative: false,
        mute: false,
        solo: false,
        select: false,
        protected: false,
    };
    let groups = [
        group(0, true, &["a", "b", "c"]),
        group(1, false, &["a", "b"]),
        group(2, true, &["a", "d"]),
        group(3, true, &["a", "d"]),
    ];
    let colors = group_colors(&groups);
    assert_eq!(colors["a"].stripe, 1);
    assert_eq!(colors["a"].tint, Some(2));
    assert_eq!(colors["b"].stripe, 1);
    assert_eq!(colors["b"].tint, None);
    assert!(!colors.contains_key("c"));
    assert_eq!(colors["d"].stripe, 2);
    assert_eq!(colors["d"].tint, Some(2));
}

#[test]
fn dense_bands_match_pixel_centers_without_repeated_paint() {
    let mut a = Axis::default();
    for i in 0..10_000 {
        a.push([29., 48.5, 77., 331.25][i % 4], i as u32, None);
    }
    for factor in [1., 1.25, 1.5, 2.] {
        let rail = a.rail(172., 400., 1. / factor);
        let mut row = 0;
        a.paint_bands(&rail, factor, |band, top, height| {
            assert_eq!((top * factor).round() as u32, row);
            assert_eq!(height, 1. / factor);
            let center = (f64::from(row) + 0.5) / f64::from(factor) / rail.scale;
            let at = a.locate(center, rail.height);
            assert_eq!(band.color as usize, at.item_ix);
            row += 1;
        });
        assert_eq!(row, (rail.height * factor) as u32);
        assert_eq!(a.bands.len(), 10_000);
    }
}

#[test]
fn growing_viewport_during_drag_moves_from_the_new_limit() {
    let mut a = Axis::default();
    a.push(600., 1, None);
    a.push(600., 2, None);
    let a = Rc::new(a);
    let before = a.rail(172., 250., 1.);
    let original = a.locate(before.limit, before.height);
    let d = Drag::begin(a.clone(), original, &before, 382.);
    let after = a.rail(172., 400., 1.);
    assert_eq!(d.target(&after, 382.).offset_in_item, px(200.));
    assert_eq!(d.target(&after, 381.).offset_in_item, px(197.));
    assert_eq!(d.target(&before, 382.), original);
}
