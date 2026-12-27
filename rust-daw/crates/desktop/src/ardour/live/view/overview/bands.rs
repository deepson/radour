// SPDX-License-Identifier: GPL-3.0-or-later
//! Static region layer of the full-session summary. The transport, handles
//! and camera are drawn separately, even on a cache hit.
use super::*;
use daw_control::engine::{AudioRegion, Music};

type Band = (i64, i64, bool, u32);

pub(super) struct Summary {
    regions: Arc<[AudioRegion]>,
    music: Arc<Music>,
    lanes: HashMap<String, (usize, u32)>,
    count: usize,
    selected: Vec<String>,
}

struct Projection {
    source: Summary,
    scale: Scale,
    rows: Vec<Vec<Bar>>,
}

impl Summary {
    pub(super) fn new(s: &State, ids: Vec<String>, edit: &edit::Editor) -> Self {
        let count = ids.len();
        let mut lanes: HashMap<_, _> = ids
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, (i, 0x939393ff)))
            .collect();
        for r in &s.music.console {
            if let Some((_, color)) = lanes.get_mut(&r.id) {
                *color = (tint(Live::route_tint(s, r), 0x848484, 58) << 8) | 255;
            }
        }
        // Match Editor::selected even for an empty ID, which selected_ids omits.
        let selected = edit
            .selected_ids()
            .chain(edit.selected("").then_some(""))
            .map(str::to_owned)
            .collect();
        Self {
            regions: s.regions.clone(),
            music: s.music.clone(),
            lanes,
            count,
            selected,
        }
    }

    fn project(&self, scale: Scale) -> Vec<Vec<Bar>> {
        let mut rows = vec![Vec::new(); self.count];
        let many = (self.selected.len() > 1).then(|| self.selected.iter().collect::<HashSet<_>>());
        // One track can contain thousands of consecutive short cuts.
        // Look up each run once, without assuming the entire input is grouped.
        for run in self.regions.chunk_by(|a, b| a.track_id == b.track_id) {
            if let Some(&(i, color)) = self.lanes.get(&run[0].track_id) {
                rows[i].extend(run.iter().map(|r| {
                    (
                        r.start,
                        r.start + r.length,
                        many.as_ref().map_or_else(
                            || self.selected.contains(&r.id),
                            |ids| ids.contains(&r.id),
                        ),
                        if r.muted { 0x535353ff } else { color },
                    )
                }));
            }
        }
        for c in &self.music.clips {
            if let Some(&(i, color)) = self.lanes.get(&c.track) {
                rows[i].push((c.frame, c.end_frame, false, color));
            }
        }
        rows.into_iter()
            .map(|mut row| {
                row.sort_unstable_by_key(|r| (r.2, r.0, r.1));
                project_row(&row, scale)
            })
            .collect()
    }

    fn prepare(self, previous: Option<Projection>, scale: Scale) -> Projection {
        // Keep only this element's last frame. Arc identity covers immutable
        // audio and MIDI data, including changes within the same revision.
        if let Some(p) = previous
            && Arc::ptr_eq(&p.source.regions, &self.regions)
            && Arc::ptr_eq(&p.source.music, &self.music)
            && p.source.count == self.count
            && p.source.lanes == self.lanes
            && p.source.selected == self.selected
            && p.scale.width == scale.width
            && p.scale.dpi == scale.dpi
            && p.scale.left == scale.left
            && p.scale.span == scale.span
            && p.scale.start == scale.start
        {
            return p;
        }
        let rows = self.project(scale);
        Projection {
            source: self,
            scale,
            rows,
        }
    }

    pub(super) fn paint(self, b: Bounds<Pixels>, w: &mut Window, scale: Scale) {
        w.with_global_id("live-summary-bands".into(), |id, w| {
            w.with_element_state(id, |previous, w| {
                let p = self.prepare(previous, scale);
                p.paint(b, w);
                ((), p)
            })
        })
    }
}

impl Projection {
    fn paint(&self, b: Bounds<Pixels>, w: &mut Window) {
        let px1 = 1. / self.scale.dpi;
        let height = f32::from(b.size.height);
        let n = self.rows.len().max(1) as f32;
        for (i, row) in self.rows.iter().enumerate() {
            let y = (height / px1 * i as f32 / n).round() * px1;
            let next = (height / px1 * (i + 1) as f32 / n).round() * px1;
            let h = (next - y).max(px1);
            if h > 4. * px1 {
                column(b, w, 0., y, self.scale.width, h - px1, 0x343434ff);
            }
            let top = b.top() + px(y);
            let height = px((h * 0.8).max(px1));
            for bar in row {
                w.paint_quad(fill(
                    Bounds::new(point(px(bar.x), top), size(px(bar.width), height)),
                    rgba(bar.color),
                ));
            }
        }
    }
}

struct Bar {
    x: f32,
    width: f32,
    color: u32,
}

fn project_row(row: &[Band], scale: Scale) -> Vec<Bar> {
    let pixel = 1. / scale.dpi;
    // Window::paint_quad snaps the absolute edges of a plain fill. Permit
    // different logical values only strictly inside one nearest-pixel cell,
    // leaving ambiguous half-pixel ties to GPUI.
    let same_edge = |a: f32, b: f32| {
        if a == b {
            return true;
        }
        let a = a * scale.dpi;
        let b = b * scale.dpi;
        let cell = a.round();
        (a - cell).abs() < 0.5 && (b - cell).abs() < 0.5
    };
    let mut right = -1.;
    let mut bars: Vec<Bar> = Vec::new();
    let mut layers: Vec<usize> = Vec::new();
    let mut previous = None;
    let mut depth = 0;
    for &(start, stop, selected, color) in row {
        let left = scale.x(start);
        let end = scale.x(stop);
        if !selected && end < right {
            continue;
        }
        right = end;
        let width = (end - left - if end - left > 4. * pixel { pixel } else { 0. }).max(pixel);
        let x = scale.left + (left * scale.dpi).round() / scale.dpi;
        let color = if selected { 0xd83736ff } else { color };

        // Even a solid fill can inherit opacity from its parent. Keep every
        // overdraw layer. Join only adjacent one-pixel fills of the same ink
        // within one uninterrupted run, never across a wider bar or gap.
        if width == pixel && x + pixel > x {
            if previous != Some((x, color)) {
                let adjacent =
                    previous.is_some_and(|(prev, ink)| ink == color && same_edge(prev + pixel, x));
                layers.truncate(if adjacent { depth } else { 0 });
                depth = 0;
                previous = Some((x, color));
            }
            let layer = depth;
            depth += 1;
            if let Some(index) = layers.get_mut(layer) {
                let bar = &mut bars[*index];
                let joined = (x + pixel) - bar.x;
                // GPUI snaps both absolute edges. Do not shift either one
                // through floating-point cancellation at fractional DPI.
                if same_edge(bar.x + joined, x + pixel) {
                    bar.width = joined;
                    continue;
                }
                *index = bars.len();
            } else {
                layers.push(bars.len());
            }
        } else {
            previous = None;
        }
        bars.push(Bar { x, width, color });
    }
    bars
}

#[cfg(test)]
mod tests {
    use super::{Band, Bar, Scale, project_row};

    // The unbatched summary used a minimum of one device pixel, including
    // overlapping cuts. Compare the ordered paint stack, not just its top.
    fn unbatched(row: &[Band], scale: Scale) -> Vec<Bar> {
        let pixel = 1. / scale.dpi;
        let mut bars = Vec::new();
        let mut right = -1.;
        for &(start, end, selected, color) in row {
            let left = scale.x(start);
            let stop = scale.x(end);
            if !selected && stop < right {
                continue;
            }
            right = stop;
            let mut width = stop - left;
            if width > 4. * pixel {
                width -= pixel;
            }
            bars.push(Bar {
                x: scale.left + (left * scale.dpi).round() / scale.dpi,
                width: width.max(pixel),
                color: if selected { 0xd83736ff } else { color },
            });
        }
        bars
    }

    fn pixels(bars: &[Bar], scale: Scale) -> Vec<Vec<u32>> {
        // GPUI 0.3 snaps absolute rectangle edges, with half-ties toward zero.
        let edge = |x: f32| {
            let v = x * scale.dpi;
            (v.trunc()
                + if v.fract().abs() > 0.5 {
                    v.signum()
                } else {
                    0.
                }) as i32
        };
        let first = edge(scale.left);
        let last = edge(scale.left + scale.width);
        let mut columns = vec![Vec::new(); (last - first) as usize];
        for b in bars {
            for x in edge(b.x).max(first)..edge(b.x + b.width).min(last) {
                columns[(x - first) as usize].push(b.color);
            }
        }
        columns
    }

    fn compare(row: &[Band], scale: Scale) -> usize {
        let expected = pixels(&unbatched(row, scale), scale);
        let bars = project_row(row, scale);
        let actual = pixels(&bars, scale);
        for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
            assert_eq!(a, b, "column {i} at {}x, origin {}", scale.dpi, scale.left);
        }
        bars.len()
    }

    #[test]
    fn fifteen_thousand_cuts_keep_all_overdraw_layers() {
        let row: Vec<_> = (0..15_000)
            .map(|i| {
                let start = 2_880_000 + i * 4800;
                (start, start + 4800, false, 0x939393ff)
            })
            .collect();
        for dpi in [1., 1.5, 2.] {
            let scale = Scale {
                left: 133.25,
                width: 1600.,
                start: 0,
                span: 74_880_000,
                dpi,
            };
            let count = compare(&row, scale);
            eprintln!("{dpi}x, 15000 one-pixel cuts: {count} region fills");
            assert!(count < row.len() / 4, "{count} commands at {dpi}x");
        }
    }

    #[test]
    fn one_sample_muted_nested_and_selected_edges_keep_paint_order() {
        let row = [
            (-7, 3, false, 0x535353ff),
            (1, 380, false, 0x939393ff),
            (142, 200, false, 0x535353ff),
            (390, 391, false, 0x535353ff),
            (391, 392, false, 0x939393ff),
            (392, 393, false, 0x535353ff),
            (400, 401, false, 0x535353ff),
            (500, 682, false, 0x939393ff),
            (992, 1020, false, 0x535353ff),
            (1023, 1024, false, 0x939393ff),
            (12, 13, true, 0),
            (18, 132, true, 0),
            (19, 20, true, 0),
            (1023, 1024, true, 0),
        ];
        for dpi in [1., 1.25, 1.5, 1.75, 2.] {
            for left in [-4.5, 0., 0.5 / dpi, 101.375] {
                for width in [44., 127.25, 512., 1024.] {
                    compare(
                        &row,
                        Scale {
                            left,
                            width,
                            start: 0,
                            span: 1024,
                            dpi,
                        },
                    );
                }
            }
        }
    }

    #[test]
    fn translucent_runs_break_on_missing_layers_and_gaps() {
        let ink = 0x33559980;
        let mut row = Vec::new();
        let depths = [2, 3, 1, 0, 2, 2, 1];
        for (x, &count) in depths.iter().enumerate() {
            let start = x as i64 * 100;
            row.extend(std::iter::repeat_n((start, start + 1, false, ink), count));
        }
        let scale = Scale {
            left: 0.,
            width: 7.,
            start: 0,
            span: 700,
            dpi: 1.,
        };
        let bars = project_row(&row, scale);
        assert_eq!(bars.len(), 5);
        assert_eq!(pixels(&bars, scale), depths.map(|count| vec![ink; count]));
    }

    #[test]
    fn only_unchanged_sources_and_projection_reuse_the_painted_rows() {
        use super::{Arc, AudioRegion, Music, Summary};
        let fixture = r#"{
            "console":[], "markers":[], "ranges":[], "origin":0, "fps":24,
            "tc_rate":24, "drop":false, "offset":0, "tempos":[], "bpm":120,
            "ppqn":960, "meter":[4,4], "simple":true, "scenes":[], "buses":[],
            "clips":[{"id":"c","frame":500,"end_frame":700,"track":"m",
            "source":"s","name":"m","start":0,"length":200,"offset":0,
            "outputs":1,"locked":false,"notes":[],"cc":[],"pins":[],"octet":false}]
        }"#;
        let music = Arc::new(serde_json::from_str::<Music>(fixture).unwrap());
        let regions: Arc<[AudioRegion]> = [AudioRegion {
            id: "r".into(),
            track_id: "a".into(),
            start: 100,
            length: 1,
            offset: 0,
            gain: 1.,
            muted: false,
        }]
        .into();
        let source = || Summary {
            music: music.clone(),
            regions: regions.clone(),
            count: 2,
            lanes: [("a".into(), (0, 0x939393ff)), ("m".into(), (1, 0x535353ff))].into(),
            selected: Vec::new(),
        };
        let scale = Scale {
            left: 10.,
            width: 100.,
            start: 0,
            span: 1000,
            dpi: 1.,
        };
        let cached = || source().prepare(None, scale);
        let mut first = cached();
        first.rows[0].reserve(32);
        let capacity = first.rows[0].capacity();
        let next = source().prepare(Some(first), scale);
        assert_eq!(next.rows[0].capacity(), capacity);

        let mut cut = source();
        cut.regions = Arc::from([]);
        assert!(cut.prepare(Some(cached()), scale).rows[0].is_empty());
        let mut midi = source();
        Arc::make_mut(&mut midi.music).clips[0].frame = 400;
        assert_eq!(midi.prepare(Some(cached()), scale).rows[1][0].x, 50.);
        let mut selection = source();
        selection.selected.push("r".into());
        assert_eq!(
            selection.prepare(Some(cached()), scale).rows[0][0].color,
            0xd83736ff
        );
        let mut tinted = source();
        tinted.lanes.insert("a".into(), (0, 0x889933ff));
        assert_eq!(
            tinted.prepare(Some(cached()), scale).rows[0][0].color,
            0x889933ff
        );
        let mut hidden = source();
        hidden.lanes.remove("a");
        assert!(hidden.prepare(Some(cached()), scale).rows[0].is_empty());
        let change = |scale| source().prepare(Some(cached()), scale);
        assert_eq!(change(Scale { dpi: 2., ..scale }).rows[0][0].width, 0.5);
        for geometry in [
            Scale {
                width: 200.,
                ..scale
            },
            Scale { span: 500, ..scale },
            Scale { left: 20., ..scale },
        ] {
            assert_eq!(change(geometry).rows[0][0].x, 30.);
        }
    }
}
