// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Cache, Entry, Grid, Hover, Pool, Projection, Scale, point, px, tests};

#[test]
fn stationary_probe_uses_current_columns_and_never_a_drag_preview() {
    let (_dir, mut j, _) = tests::file(5000);
    let scale = Scale {
        dpi: 1.5,
        width: 400.,
        left: 100.,
        start: 17,
        span: 3000,
    };
    let grid = Grid::crop(25, 1000, 3, scale.span, 600).unwrap();
    j.grid = grid;
    let mut pool = Pool::new();
    let mut cache = Cache::default();
    let data = cache.project(&j).unwrap();
    pool.entries.insert(
        j.key.clone(),
        Entry {
            source: j.source.clone(),
            rate: j.rate,
            shape: None,
            grid,
            projection: Projection::Ready(Ok(data.clone())),
            preview: None,
            last: 0,
        },
    );
    let cursor = || Hover {
        key: j.key.clone(),
        grid,
        point: point(px(150.), px(20.)),
        scale,
        gain: 1.,
    };
    pool.hover = Some(cursor());
    let first = pool.probe().unwrap();
    assert!(first.rms > 0.);
    pool.refresh_hover(&j.key.0, grid, scale, -0.5, false);
    let next = pool.probe().unwrap();
    assert_eq!(next.high, -first.low / 2.);
    assert_eq!(next.low, -first.high / 2.);
    assert_eq!(next.rms, first.rms / 2.);
    pool.entries.get_mut(&j.key).unwrap().preview = Some((grid, data));
    pool.entries.get_mut(&j.key).unwrap().projection =
        Projection::Pending(super::slice::Pending::new(&j));
    assert!(pool.probe().is_none());
    j.source.gain = 0.25;
    pool.entries.get_mut(&j.key).unwrap().projection = Projection::Ready(cache.project(&j));
    assert_eq!(pool.probe().unwrap().rms, first.rms / 8.);
    pool.refresh_hover(
        &j.key.0,
        grid,
        Scale {
            left: 103.,
            ..scale
        },
        1.,
        false,
    );
    assert!(pool.probe().is_none());
    pool.hover = Some(cursor());
    pool.refresh_hover(&j.key.0, grid, scale, 1., true);
    assert!(pool.probe().is_none());
}
