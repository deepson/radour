// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-07/08. Two separate navigation widgets. See Ardour MiniTimeline
//! (gtk2_ardour/mini_timeline.cc) and EditorSummary (editor_summary.cc).
use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
pub(super) const SPANS: [u32; 6] = [30, 60, 120, 300, 600, 1200];
pub(super) fn default_height() -> u16 {
    21
}
pub(super) fn default_span() -> u32 {
    120
}

#[derive(Default)]
struct Map {
    bounds: Cell<Bounds<Pixels>>,
    hits: RefCell<Vec<(f32, f32, i64)>>,
}
impl Map {
    fn scale(&self, dpi: f32, start: i64, span: i64) -> Scale {
        let b = self.bounds.get();
        Scale {
            left: b.left().into(),
            width: f32::from(b.size.width).max(1.),
            start,
            span,
            dpi,
        }
    }
    fn flag(&self, point: Point<Pixels>) -> Option<i64> {
        let b = self.bounds.get();
        let x = f32::from(point.x - b.left());
        if point.y - b.top() > px(18.) {
            return None;
        }
        self.hits
            .borrow()
            .iter()
            .rev()
            .find(|&&(l, r, _)| l <= x && x < r)
            .map(|p| p.2)
    }
}
fn column(b: Bounds<Pixels>, w: &mut Window, x: f32, y: f32, width: f32, height: f32, c: u32) {
    let dpi = w.scale_factor();
    let x = (x * dpi).round() / dpi;
    w.paint_quad(fill(
        Bounds::new(b.origin + point(px(x), px(y)), size(px(width), px(height))),
        rgba(c),
    ));
}
fn text(w: &Window, line: String, fg: u32) -> ShapedLine {
    let mut run = w.text_style().to_run(line.len());
    run.color = rgb(fg).into();
    w.text_system()
        .shape_line(line.into(), px(10.), &[run], None)
}
impl Live {
    // The full-screen arrows have their own stride and repeat delay. See
    // gtk2_ardour/editor.cc Editor::scroll_press and Editor::scroll_release.
    fn screen_button(&self, cx: &Context<Self>, right: bool) -> Stateful<Div> {
        let (id, symbol, cmd, tip) = if right {
            ("screen-next", "›", "screen_forward", "На экран вправо")
        } else {
            ("screen-prev", "‹", "screen_back", "На экран влево")
        };
        let pressed = self.screen_hold.is_some_and(|(r, _)| r == right);
        tool(cx, id, symbol, pressed, |_, _, _| {})
            .w(px(20.))
            .px_0()
            .text_size(px(19.))
            .line_height(px(18.))
            .tooltip(move |_, app| app.new(|_| icons::Hint(tip.into())).into())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, w, cx| {
                    cx.stop_propagation();
                    v.focus.focus(w, cx);
                    if v.navigate(cmd).is_err() {
                        return;
                    }
                    let token = Some((right, std::time::Instant::now()));
                    v.screen_hold = token;
                    cx.notify();
                    cx.spawn(async move |this, cx| {
                        let mut delay = 500;
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(delay))
                                .await;
                            if !matches!(
                                this.update(cx, |v, cx| {
                                    if v.screen_hold != token {
                                        return false;
                                    }
                                    if v.views.current.hide_summary || v.navigate(cmd).is_err() {
                                        v.screen_hold = None;
                                        cx.notify();
                                        return false;
                                    }
                                    cx.notify();
                                    true
                                }),
                                Ok(true)
                            ) {
                                break;
                            }
                            delay = 100;
                        }
                    })
                    .detach();
                }),
            )
    }
    fn zoom_buttons(&self, cx: &Context<Self>) -> Div {
        pack()
            .flex_none()
            .child(icon_btn(
                cx,
                "less-z",
                Icon::ZoomOut,
                "Отдалить",
                false,
                |v| v.zoom(-1),
            ))
            .child(icon_btn(
                cx,
                "more-z",
                Icon::ZoomIn,
                "Приблизить",
                false,
                |v| v.zoom(1),
            ))
            .child(icon_btn(
                cx,
                "unity",
                Icon::Full,
                "Вся сессия",
                false,
                |v| v.zoom(0),
            ))
    }
    pub(super) fn zoom_focus_picker(&self, cx: &Context<Self>, p: Layout) -> Stateful<Div> {
        let name = navigation::FOCUS
            .iter()
            .find(|(f, _)| *f == p.zoom_focus)
            .unwrap()
            .1;
        let anchor = Rc::new(Cell::new(Point::default()));
        let painted = anchor.clone();
        tool(
            cx,
            "zoom-anchor",
            name,
            self.menu == Some(14),
            move |v, w, _| {
                v.floating = None;
                v.menus.begin(true, w.mouse_position());
                v.menu_sample = None;
                v.menu_at = anchor.get();
                v.menu = Some(14);
            },
        )
        .relative()
        .w(px(117.))
        .px_1()
        .justify_between()
        .child(label("▾", MUTED))
        .child(
            canvas(|_, _, _| (), move |b, _, _, _| painted.set(b.bottom_left()))
                .absolute()
                .inset_0(),
        )
    }
    pub(super) fn zoom_cluster(&self, cx: &Context<Self>, arrows: bool) -> Div {
        pack()
            .flex_none()
            .when(arrows, |b| b.child(self.screen_button(cx, false)))
            .child(self.zoom_buttons(cx))
            .when(arrows, |b| b.child(self.screen_button(cx, true)))
    }
    pub(super) fn overview(&self, cx: &Context<Self>, s: &State, top: bool) -> Div {
        let here = self.visible_head(self.display_sample);
        let full = s.snap.session.end.max(1);
        let seconds = i64::from(self.views.current.mini_seconds);
        let rate = i64::from(s.snap.session.rate);
        let span = if top { seconds * rate } else { full };
        let start = if top { here - span / 2 } else { 0 };
        let map = Rc::new(Map::default());
        let read = map.clone();
        let mut bar = div()
            .flex_1()
            .min_w_0()
            .h(px(if top {
                52.
            } else {
                let p = self.views.current;
                if matches!(p.page, Page::Editor | Page::Split) {
                    p.fitted(self.dimensions.0, self.dimensions.1)
                        .summary_height as f32
                } else {
                    21.
                }
            }))
            .bg(rgb(if top { BLACK } else { 0x222222 }))
            .relative()
            .overflow_hidden()
            .rounded(px(2.))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.overview_menu(top, e.position);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if v.gesture.is_some() {
                        return;
                    }
                    let scale = read.scale(v.factor, start, span);
                    let sample = scale.time(e.position.x).clamp(0, full);
                    let a = v.camera.start;
                    let z = a + v.camera.span();
                    let seek = top || e.modifiers.alt;
                    if top
                        && v.state
                            .as_ref()
                            .is_some_and(|s| s.snap.session.transport.recording)
                    {
                        return;
                    }
                    if top && let Some(at) = read.flag(e.position) {
                        v.send(Action::Seek(at.clamp(0, full)));
                    } else if !seek && e.click_count == 2 {
                        v.zoom(0);
                    } else if !seek && let Some(d) = Trim::begin(v, scale, e.position.x, a, z) {
                        v.gesture = Some(Gesture::ResizeSummary(Box::new(d)));
                    } else {
                        let grab = if (a..z).contains(&sample) {
                            sample - a
                        } else {
                            v.camera.span() / 2
                        };
                        v.gesture = Some(Gesture::Overview {
                            scale,
                            original: a,
                            grab,
                            x: e.position.x,
                            seek,
                        });
                        v.drag(e.position, false);
                    }
                    cx.notify()
                }),
            )
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                if v.gesture.is_some() || v.floating.is_some() || v.menu.is_some() {
                    return;
                }
                let d = e.delta.pixel_delta(px(28.));
                let dx = f32::from(d.x);
                let dy = f32::from(d.y);
                let direction = if dx.abs() > dy.abs() { -dx } else { dy };
                if direction == 0. {
                    return;
                }
                let sign = if direction > 0. { 1 } else { -1 };
                if top && let Some(state) = v.state.as_ref() {
                    if state.snap.session.transport.recording {
                        return;
                    }
                    let fine = e.modifiers.control || e.modifiers.platform;
                    let step = match (fine, e.modifiers.alt) {
                        (true, true) => rate / 10,
                        (true, false) => rate / 2,
                        _ => seconds * rate / 60,
                    };
                    let a = v.visible_head(state.snap.session.transport.sample);
                    v.send(Action::Seek((a + sign * step).clamp(0, full)));
                } else if let Some(scale) = v.last_timeline {
                    v.zoom_at(scale, sign as i32, None);
                }
                cx.notify()
            }));
        if top {
            let frozen = matches!(self.gesture, Some(Gesture::Overview { seek: true, .. }));
            let start = if frozen && let Some(Gesture::Overview { scale, .. }) = &self.gesture {
                scale.start
            } else {
                start
            };
            let mode = self.views.current.timing.clocks[0];
            let every = rate * (seconds / 10);
            let first = (start.max(0) + every - 1) / every * every;
            let labels = (0..=10)
                .map(|n| first + n * every)
                .take_while(|t| *t <= start + span)
                .map(|t| Self::mini_label(s, mode, t))
                .collect::<Vec<_>>();
            let mut marks = vec![
                (s.music.origin, String::from("Начало")),
                (full, String::from("Конец")),
            ];
            marks.extend(
                s.music
                    .markers
                    .iter()
                    .filter(|m| (start..start + span).contains(&m.frame))
                    .map(|m| (m.frame, m.name.clone())),
            );
            marks.sort_by_key(|m| m.0);
            bar = bar.child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, cx| {
                        map.bounds.set(b);
                        let mut hits = map.hits.borrow_mut();
                        hits.clear();
                        let scale = map.scale(w.scale_factor(), start, span);
                        let width = scale.width;
                        let height = f32::from(b.size.height);
                        let pixel = 1. / w.scale_factor();
                        column(b, w, 0., height - 8., width, pixel, 0x353535ff);
                        let mut last = -1.;
                        for (t, name) in labels {
                            let s = text(w, name, 0x929292);
                            let label_width = f32::from(s.width);
                            let x = scale.x(t) - label_width / 2.;
                            if x < last || x + label_width > width {
                                continue;
                            }
                            column(
                                b,
                                w,
                                x - 2.,
                                height - 15.,
                                label_width + 4.,
                                15.,
                                0x101010ff,
                            );
                            let _ = s.paint(
                                b.origin + point(px(x), px(height - 15.)),
                                px(14.),
                                TextAlign::Left,
                                None,
                                w,
                                cx,
                            );
                            last = x + label_width + 6.;
                        }
                        let mut prev = -5.;
                        for (i, (frame, name)) in marks.iter().enumerate() {
                            let x = scale.x(*frame);
                            if x < 0. || x >= width || x - prev < 3. {
                                continue;
                            }
                            prev = x;
                            let next = marks.get(i + 1).map_or(width, |p| scale.x(p.0)).min(width);
                            let room = (next - x - 1.).max(2.);
                            let title = text(w, name.chars().take(80).collect(), 0x101512);
                            let len = (f32::from(title.width) + 6.).min(room);
                            column(b, w, x, 1., len, 12., 0x55b85aff);
                            for j in 0..4 {
                                column(
                                    b,
                                    w,
                                    x + j as f32 * 0.5,
                                    13. + j as f32,
                                    (4 - j) as f32,
                                    1.,
                                    0x55b85aff,
                                );
                            }
                            if len > 6. {
                                let p = b.origin + point(px(x + 3.), px(0.));
                                let mask = ContentMask {
                                    bounds: Bounds::new(p, size(px(len - 3.), px(14.))),
                                };
                                w.with_content_mask(Some(mask), |w| {
                                    let _ = title.paint(p, px(14.), TextAlign::Left, None, w, cx);
                                });
                            }
                            hits.push((x, x + len.max(3.), *frame));
                        }
                        column(b, w, scale.x(here), 0., pixel, height, 0xed3535ff);
                    },
                )
                .size_full(),
            );
            return bar;
        }
        let summary_bounds = self.summary_bounds.clone();
        let bands = summary(s, &self.lane_ids(s), &self.edit);
        let a = self.camera.start;
        let z = a + self.camera.span();
        let first = s.music.origin;
        bar.child(
            canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    map.bounds.set(b);
                    summary_bounds.set(Some([
                        b.left().into(),
                        b.top().into(),
                        b.size.width.into(),
                        b.size.height.into(),
                    ]));
                    let scale = map.scale(w.scale_factor(), 0, full);
                    let px1 = 1. / w.scale_factor();
                    let height = f32::from(b.size.height);
                    let n = bands.len().max(1) as f32;
                    for (i, row) in bands.iter().enumerate() {
                        let y = (height / px1 * i as f32 / n).round() * px1;
                        let next = (height / px1 * (i + 1) as f32 / n).round() * px1;
                        let h = (next - y).max(px1);
                        if h > 4. * px1 {
                            column(b, w, 0., y, scale.width, h - px1, 0x343434ff);
                        }
                        let mut right = -1.;
                        for r in row {
                            let left = scale.x(r.0);
                            let end = scale.x(r.1);
                            if !r.2 && end < right {
                                continue;
                            }
                            right = end;
                            let len = (end - left - if end - left > 4. * px1 { px1 } else { 0. })
                                .max(px1);
                            column(
                                b,
                                w,
                                left,
                                y,
                                len,
                                (h * 0.8).max(px1),
                                if r.2 { 0xd83736ff } else { r.3 },
                            );
                        }
                    }
                    column(b, w, scale.x(first), 0., px1, height, 0x54a65eff);
                    column(b, w, scale.width - px1, 0., px1, height, 0x54a65eff);
                    let x = scale.x(a);
                    let right = scale.x(z).min(scale.width);
                    let len = (right - x).max(px1);
                    column(b, w, x, 0., len, height, 0xffffff22);
                    for edge in [x, right - px1] {
                        column(b, w, edge, 0., px1, height, 0xbdbdbdff);
                    }
                    for edge in [0., height - px1] {
                        column(b, w, x, edge, len, px1, 0xaaaaaaff);
                    }
                    column(b, w, scale.x(here), 0., px1, height, 0xef3434ff);
                },
            )
            .size_full(),
        )
    }
}

type Band = (i64, i64, bool, u32);
fn summary(s: &State, ids: &[String], edit: &edit::Editor) -> Vec<Vec<Band>> {
    let mut rows = vec![Vec::new(); ids.len()];
    let names: HashMap<_, _> = ids.iter().enumerate().map(|(i, id)| (id, i)).collect();
    let mut colors = vec![0x939393ff; ids.len()];
    for r in &s.music.console {
        if let Some(&i) = names.get(&r.id) {
            colors[i] = (tint(Live::route_tint(s, r), 0x848484, 58) << 8) | 255;
        }
    }
    for r in s.regions.iter() {
        if let Some(&i) = names.get(&r.track_id) {
            rows[i].push((
                r.start,
                r.start + r.length,
                edit.selected(&r.id),
                if r.muted { 0x535353ff } else { colors[i] },
            ));
        }
    }
    for c in &s.music.clips {
        if let Some(&i) = names.get(&c.track) {
            rows[i].push((c.frame, c.end_frame, false, colors[i]));
        }
    }
    for row in &mut rows {
        row.sort_unstable_by_key(|r| (r.2, r.0, r.1));
    }
    rows
}

// Keep one edge fixed. No session commands while adjusting the viewport.
// The existing resolution and power-of-two scale can jointly represent
// fractional samples per physical pixel, even for very short selections.
pub(super) struct Trim {
    left: bool,
    scale: Scale,
    original: Layout,
    start: i64,
    fixed: i64,
    press: i64,
    edge: i64,
    pixels: i64,
    moved: bool,
}
fn fit(span: i64, width: i64, total: i64) -> (u32, u32, u8) {
    let span = span.max(1);
    let mut zoom = 1i64;
    let high = 1048576 * width;
    if span >= total {
        return (0, 1, 0);
    }
    if span > high {
        // A long session can exceed the largest absolute resolution.
        // Compare its neighbouring session-relative quarter stops with
        // the absolute limit instead of jumping to that limit on first drag.
        let level = (4. * (total as f64 / span as f64).log2()).floor() as u32;
        let mut best = (1048576, 1, 0);
        let mut error = span.abs_diff(high);
        for step in level..=(level + 1).min(120) {
            let zoom = 1u32 << (step / 4);
            let quarters = (step % 4) as u8;
            let base = total / i64::from(zoom);
            let actual = (base as f64 / (f64::from(quarters) / 4.).exp2()).round() as i64;
            if actual.abs_diff(span) < error {
                best = (0, zoom, quarters);
                error = actual.abs_diff(span);
            }
        }
        return best;
    }
    // One unit of the rounded resolution should move the far edge by
    // at most one physical pixel, even on a wide summary at low zoom.
    let target = total.max(width.saturating_mul(width));
    while zoom < 1 << 30
        && zoom.saturating_mul(span) < target
        && zoom.saturating_mul(span) <= high / 2
    {
        zoom *= 2;
    }
    let spp = ((span.saturating_mul(zoom).saturating_add(width / 2)) / width).clamp(1, 1048576);
    (spp as u32, zoom as u32, 0)
}
impl Trim {
    fn begin(v: &Live, scale: Scale, x: Pixels, a: i64, z: i64) -> Option<Self> {
        let t = v.last_timeline?;
        let pixels = (t.width * t.dpi).round().max(1.) as i64;
        Self::at_edge(scale, x, a, z, v.views.current, pixels)
    }
    fn at_edge(
        scale: Scale,
        x: Pixels,
        a: i64,
        z: i64,
        original: Layout,
        pixels: i64,
    ) -> Option<Self> {
        // Manual panning may put the end of the viewport past the session.
        // Hit-test the right edge at the same clipped position we paint.
        let z = z.min(scale.span);
        let at = f32::from(x) - scale.left;
        let l = (at - scale.x(a)).abs();
        let r = (at - scale.x(z)).abs();
        if l.min(r) > 5. {
            return None;
        }
        let left = l <= r;
        Some(Self {
            left,
            scale,
            start: a,
            fixed: if left { z } else { a },
            original,
            press: scale.time(x),
            edge: if left { a } else { z },
            pixels,
            moved: false,
        })
    }
    pub(super) fn cancel(&self, v: &mut Live) {
        v.views.current = self.original;
        v.camera.anchor(self.start, 0.);
    }
    fn span_at(&self, x: Pixels) -> Option<i64> {
        let delta = self.scale.time(x) - self.press;
        let t = self.edge.saturating_add(delta).clamp(0, self.scale.span);
        (t != self.edge).then_some(if self.left {
            self.fixed - t
        } else {
            t - self.fixed
        })
    }
    pub(super) fn drag(&mut self, v: &mut Live, x: Pixels, finish: bool) {
        let Some(span) = self.span_at(x) else {
            // A click is not a resize. Returning to the press point also
            // restores the exact layout instead of fitting the clipped span.
            if self.moved {
                self.cancel(v);
                self.moved = false;
            }
            return;
        };
        self.moved = true;
        let p = &mut v.views.current;
        (p.timing.samples_per_pixel, p.zoom, p.zoom_quarters) =
            fit(span, self.pixels, self.scale.span);
        v.camera.anchor(self.fixed, if self.left { 1. } else { 0. });
        if finish && *p != self.original {
            v.last_zoom = Some(navigation::Snapshot::new(self.original, self.start));
            v.views.commit(self.original);
            v.save_view();
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn wide_summary_resize_keeps_the_far_edge_within_one_physical_pixel() {
        for width in [1280, 3212, 6424] {
            for n in [168901, 348781, 742199] {
                let (spp, zoom, _) = super::fit(n, width, 768000);
                let actual = width * i64::from(spp) / i64::from(zoom);
                assert!(actual.abs_diff(n) as i64 <= n / width);
            }
        }
    }
    #[test]
    fn fit_preserves_subsample_resolution_and_returns_to_full_zoom() {
        for n in [1i64, 2, 56, 1234, 17249, 272811, 755200] {
            let (spp, zoom, _) = super::fit(n, 3200, 768000);
            assert!(spp > 0 && zoom.is_power_of_two());
            let actual = 3200 * i64::from(spp) / i64::from(zoom);
            assert!(actual.abs_diff(n) <= 1 + 1600 / u64::from(zoom));
        }
    }

    #[test]
    fn long_session_resize_does_not_jump_to_the_resolution_limit() {
        use super::{Camera, Layout, fit};
        use std::time::Instant;

        let total = 12 * 3600 * 48000;
        let width = 1280;
        let mut camera = Camera::default();
        let mut previous = total;
        // A one-pixel resize at full zoom must stay near full zoom.
        // Zooming further uses quarter stops, then the absolute range.
        for pixel in (1..=width).rev() {
            let requested = total * pixel / width;
            let (spp, zoom, zoom_quarters) = fit(requested, width, total);
            let layout = Layout {
                zoom,
                zoom_quarters,
                ..Layout::default()
            };
            camera.base_span = (spp != 0).then_some(width * i64::from(spp));
            let (_, actual, _) = camera.update(layout, 0, total, false, Instant::now());
            assert!(actual <= previous, "{actual} > {previous}");
            if pixel >= width - 1 {
                assert!(actual.abs_diff(requested) <= (total / width) as u64);
            }
            if requested <= width * 1048576 {
                assert!(actual.abs_diff(requested) <= (width / 2) as u64);
            }
            previous = actual;
        }
    }

    #[test]
    fn clipped_summary_handles_use_the_painted_edges() {
        use super::{Layout, Scale, Trim, px};
        let scale = Scale {
            left: 0.,
            width: 960.,
            start: 0,
            span: 96000,
            dpi: 1.,
        };
        // Manual pan leaves 12000 samples of blank space after the end.
        // The right handle is painted at the session edge, not at 108000.
        for (down, dragged) in [(600., 610.), (959., 949.)] {
            let trim =
                Trim::at_edge(scale, px(down), 60000, 108000, Layout::default(), 960).unwrap();
            assert_eq!(trim.span_at(px(down)), None);
            assert_eq!(trim.span_at(px(dragged)), Some(35000));
            assert_eq!(trim.span_at(px(down)), None);
        }
    }
}
