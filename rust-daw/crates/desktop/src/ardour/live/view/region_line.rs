// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-07. The x origin moves with the region. All values use the native
//! control's interface mapping, independently of the waveform and gain.
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/region_fx_line.cc#L47-L84
use super::*;
use daw_control::engine::Parameter;

#[derive(Clone)]
pub(super) struct Line {
    region: String,
    slot: String,
    pub(super) name: String,
    port: u32,
    play: bool,
    step: bool,
    toggle: bool,
    normal: f64,
    base: f64,
    points: Vec<(i64, f64)>,
}
pub(super) struct Active {
    line: Arc<Line>,
    revision: u64,
    request: Option<Receiver<Result<Value, String>>>,
    pub(super) preview: Option<Arc<Line>>,
}
impl Active {
    pub(super) fn status(&self) -> Value {
        let l = &self.line;
        json!({"region":l.region,"slot":l.slot,"index":l.port,"name":l.name,"points":l.points,
            "play":l.play,"step":l.step,"revision":self.revision,"pending":self.request.is_some() || self.preview.is_some()})
    }
}
impl Line {
    fn new(region: &str, slot: &Slot, c: &Parameter) -> Result<Self, &'static str> {
        let lane = c
            .automation
            .as_ref()
            .filter(|l| !l.beats)
            .ok_or(crate::tr("Параметр не поддерживает эту линию"))?;
        Ok(Self {
            region: region.into(),
            slot: slot.id.clone(),
            name: format!("{} · {}", slot.name, c.label),
            port: c.index,
            play: lane.play,
            step: lane.step,
            toggle: c.toggle,
            normal: fx_lane::normal_unit(c),
            base: c.unit,
            points: lane.points.iter().map(|p| (p.0, p.1)).collect(),
        })
    }
    fn read(data: &Value, id: &str, index: u32) -> Result<Self, &'static str> {
        let region = data["region"].as_str().ok_or(crate::tr("Нет области"))?;
        let fx = data["chain"]
            .as_array()
            .and_then(|v| v.iter().find(|f| f["id"] == id))
            .ok_or(crate::tr("Нет вставки в этой области"))?;
        let fx: Slot =
            serde_json::from_value(fx.clone()).map_err(|_| crate::tr("Нет описания вставки"))?;
        let c = fx
            .controls
            .iter()
            .find(|c| c.index == index)
            .ok_or(crate::tr("Нет такого параметра"))?;
        Self::new(region, &fx, c)
    }
    fn action(&self, mut cmd: Value) -> Action {
        cmd["region"] = json!(self.region);
        cmd["slot"] = json!(self.slot);
        cmd["index"] = json!(self.port);
        Action::Clip(cmd)
    }
    pub(super) fn paint(
        &self,
        w: &mut Window,
        b: Bounds<Pixels>,
        scale: Scale,
        start: i64,
        len: i64,
        mark: bool,
    ) {
        if self.points.is_empty() {
            return;
        }
        let left = (scale.start - start).max(0);
        let right = (scale.start + scale.span - start).min(len);
        if left >= right {
            return;
        }
        let h = f32::from(b.size.height);
        let pos = |t: i64, unit: f64| {
            point(
                px(scale.left + scale.x(start + t)),
                b.origin.y + px(y(h, unit)),
            )
        };
        let lo = self.points.partition_point(|p| p.0 < left);
        let hi = self.points.partition_point(|p| p.0 <= right);
        let nodes = &self.points[lo..hi];
        let mut path = PathBuilder::stroke(px(1.));
        let mut u = fx_lane::eval(&self.points, left, self.step, 0.);
        path.move_to(pos(left, u));
        for &(t, next) in nodes {
            if self.step && u != next {
                path.line_to(pos(t, u))
            }
            path.line_to(pos(t, next));
            u = next;
        }
        path.line_to(pos(right, fx_lane::eval(&self.points, right, self.step, u)));
        let color = if self.play { 0x4589ff } else { 0x9bacc3 };
        if let Ok(p) = path.build() {
            w.paint_path(p, rgb(color))
        }
        let mouse = w.mouse_position();
        if mark || b.contains(&mouse) {
            for &(t, unit) in nodes {
                let p = pos(t, unit);
                let hot = (p.x - mouse.x).abs() <= px(6.) && (p.y - mouse.y).abs() <= px(6.);
                let d = px(if hot { 5. } else { 3. });
                w.paint_quad(fill(
                    Bounds::new(p - point(d, d), size(d * 2., d * 2.)),
                    rgb(if hot { 0xe48c20 } else { color }),
                ));
            }
        }
    }
}
fn y(h: f32, u: f64) -> f32 {
    1. + (1. - u.clamp(0., 1.) as f32) * (h - 2.).max(1.)
}
fn unit(h: f32, y: f32) -> f64 {
    (1. - f64::from(y - 1.) / f64::from((h - 2.).max(1.))).clamp(0., 1.)
}
impl Live {
    pub(super) fn active_region_parameter(&self, id: &str) -> bool {
        self.region_line
            .as_ref()
            .is_some_and(|a| a.line.region == id)
    }
    pub(super) fn display_region_line(&self, id: &str) -> Option<Arc<Line>> {
        let l = self.region_line.as_ref()?;
        if l.line.region != id || !self.edit.draws_regions() {
            return None;
        }
        if let Some(Gesture::RegionParameter(d)) = &self.gesture {
            return Some(d.preview.clone());
        }
        Some(l.preview.as_ref().unwrap_or(&l.line).clone())
    }
    pub(super) fn line_for(&self, region: &str, slot: &str, port: u32) -> bool {
        self.region_line
            .as_ref()
            .is_some_and(|a| a.line.region == region && a.line.slot == slot && a.line.port == port)
    }
    pub(super) fn choose_region_line(
        &mut self,
        region: &str,
        fx: Option<(&Slot, &Parameter)>,
    ) -> Result<(), String> {
        let line = fx.map(|(slot, c)| Line::new(region, slot, c)).transpose()?;
        self.use_line(region, line)
    }
    pub(super) fn remote_region_line(&mut self, a: &Value) -> Result<(), String> {
        let id = a["region"].as_str().ok_or(crate::tr("Область"))?;
        let slot = a["slot"].as_str().ok_or(crate::tr("Вставка"))?;
        let port = a["index"].as_u64().ok_or(crate::tr("Параметр"))? as u32;
        let line = if slot.is_empty() {
            if port != 0 {
                return Err(crate::tr("Для усиления укажите индекс 0").into());
            }
            None
        } else {
            let reply = &a["_live_chain"];
            if reply["region"] != id
                || Some(&reply["revision"])
                    != self
                        .state
                        .as_ref()
                        .map(|s| json!(s.snap.version.revision))
                        .as_ref()
            {
                return Err(crate::tr("Область изменилась").into());
            }
            Some(Line::read(reply, slot, port)?)
        };
        self.use_line(id, line)
    }
    fn use_line(&mut self, id: &str, line: Option<Line>) -> Result<(), String> {
        let s = self.state.as_ref().ok_or(crate::tr("Сессия закрыта"))?;
        let r = s
            .regions
            .iter()
            .find(|r| r.id == id)
            .ok_or(crate::tr("Нет аудиообласти"))?;
        if self.gesture.is_some() || self.waiting || s.punch.is_some() {
            return Err(crate::tr("Закончите текущую правку").into());
        }
        self.status = line.as_ref().map_or_else(
            || crate::tr("Огибающая усиления").into(),
            |l| crate::i18n::message("{}   ·   Линия области", &[format_args!("{}", l.name)]),
        );
        self.region_line = line.map(|l| Active {
            line: Arc::new(l),
            revision: s.snap.version.revision,
            request: None,
            preview: None,
        });
        self.edit.clear();
        self.edit.select_inside(id);
        self.selected = r.track_id.clone();
        self.set_tool("draw")?;
        Ok(())
    }
    pub(super) fn poll_region_line(&mut self) -> bool {
        let Some(active) = self.region_line.as_mut() else {
            return false;
        };
        let Some(s) = self.state.as_ref() else {
            return false;
        };
        if self.waiting
            || s.punch.is_some()
            || s.snap.session.transport.rolling
            || s.snap.session.transport.exporting()
        {
            return false;
        }
        if let Some(rx) = &active.request {
            let data = match rx.try_recv() {
                Ok(Ok(reply)) => reply,
                Err(mpsc::TryRecvError::Empty) => return false,
                _ => {
                    self.region_line = None;
                    return true;
                }
            };
            active.request = None;
            if data["revision"] != s.snap.version.revision {
                return false;
            }
            if let Ok(line) = Line::read(&data, &active.line.slot, active.line.port) {
                active.line = Arc::new(line);
                active.preview = None;
                active.revision = s.snap.version.revision;
            } else {
                self.region_line = None
            }
            return true;
        }
        if active.revision == s.snap.version.revision {
            return false;
        }
        if !s
            .shapes
            .get(&active.line.region)
            .is_some_and(|c| c.effects > 0)
        {
            self.region_line = None;
            return true;
        }
        let (tx, rx) = mpsc::channel();
        if self
            .tx
            .try_send(Action::Remote((
                "clip.fx_list".into(),
                json!({"region":active.line.region}),
                tx,
            )))
            .is_ok()
        {
            active.request = Some(rx);
        }
        false
    }
}
pub(super) struct Drag {
    src: Arc<Line>,
    preview: Arc<Line>,
    revision: u64,
    scale: Scale,
    top: f32,
    height: f32,
    start: i64,
    len: i64,
    origin: Point<Pixels>,
    press: i64,
    stroke_start: Option<(i64, f64)>,
    at: Point<Pixels>,
    hit: Option<usize>,
    axis: rulers::points::Axis,
    stroke: stroke::Stroke,
    held: bool,
    range: Option<(i64, i64)>,
    bypass: bool,
}
impl Live {
    pub(super) fn begin_region_line(
        &mut self,
        region: &str,
        scale: Scale,
        span: (i64, i64),
        bounds: (f32, f32),
        e: &MouseDownEvent,
    ) -> bool {
        let Some(active) = &self.region_line else {
            return false;
        };
        if active.line.region != region {
            return false;
        }
        let Some(s) = self.state.as_ref() else {
            return true;
        };
        if self.waiting
            || self.gesture.is_some()
            || active.revision != s.snap.version.revision
            || s.snap.session.transport.rolling
            || s.punch.is_some()
        {
            self.status = crate::tr("Остановите транспорт и дождитесь обновления линии").into();
            return true;
        }
        let (start, len) = span;
        let (top, height) = bounds;
        let line = &active.line;
        let x = f32::from(e.position.x) - scale.left;
        let h = f32::from(e.position.y) - top;
        let hit = line
            .points
            .iter()
            .enumerate()
            .map(|(i, &(t, u))| (i, (x - scale.x(start + t)).hypot(h - y(height, u))))
            .filter(|(_, d)| *d < 6.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);
        if e.button == MouseButton::Right {
            if let Some(i) = hit {
                let t = line.points[i].0;
                if t > 0 && t < len {
                    self.send(line.action(json!({"op":"clip.fx_curve_remove","from":t})));
                } else {
                    self.status =
                        crate::tr("Концевую точку можно перемещать только по вертикали").into()
                }
            } else if e.modifiers.shift {
                self.region_line = None;
                self.status = crate::tr("Огибающая усиления").into();
            } else {
                self.send(line.action(
                    json!({"op":"clip.fx_curve_mode","mode":if line.play{"manual"}else{"play"}}),
                ));
            }
            return true;
        }
        let range = if e.modifiers.shift && hit.is_none() {
            let Some((a, b)) = self
                .edit
                .range
                .filter(|_| self.edit.region_id() == Some(region))
                .map(|(a, b)| ((a - start).max(0), (b - start).min(len)))
                .filter(|&span| curve_selection::ramp_fits(span))
            else {
                self.status =
                    crate::tr("В режиме R выберите участок длиной хотя бы 3 отсчёта").into();
                return true;
            };
            Some((a, b))
        } else {
            None
        };
        let mut d = Drag {
            src: line.clone(),
            preview: line.clone(),
            revision: active.revision,
            scale,
            top,
            height,
            start,
            len,
            origin: e.position,
            press: scale.time(e.position.x),
            stroke_start: None,
            at: e.position,
            hit,
            axis: rulers::points::Axis::new(e, self.views.current.lock_time),
            held: !e.modifiers.shift && (e.modifiers.control || e.modifiers.platform),
            stroke: stroke::Stroke::new(e.modifiers.control || e.modifiers.platform),
            range,
            bypass: e.modifiers.alt,
        };
        d.drag(self, e.position, false);
        self.gesture = Some(Gesture::RegionParameter(Box::new(d)));
        true
    }
}
// Ctrl draws a straight segment only once the snapped endpoints differ.
// A vertical drag at one sample still commits a single-sample step.
impl Line {
    fn draw(
        &self,
        points: &mut Vec<(i64, f64)>,
        stroke: &mut stroke::Stroke,
        held: bool,
        from: Option<(i64, f64)>,
        (at, value): (i64, f64),
        len: i64,
    ) -> Value {
        if from.is_some_and(|start| stroke.push(start, (at, value))) {
            stroke.preview(points, len, 64, |pair, t| {
                fx_lane::eval(pair, t, self.toggle, self.normal)
            });
            return stroke.command("clip.fx_curve_draw");
        }
        if held {
            fx_lane::hold(points, at, value, self.base);
            return json!({"op":"clip.fx_curve_step","at":at,"value":value});
        }
        if points.is_empty() && at > 0 {
            points.push((0, self.base));
        }
        match points.binary_search_by_key(&at, |q| q.0) {
            Ok(i) => points[i].1 = value,
            Err(i) => points.insert(i, (at, value)),
        }
        json!({"op":"clip.fx_curve_point","from":at,"at":at,"value":value})
    }
}
impl Drag {
    fn point_limits(&self, i: usize) -> Option<(i64, i64)> {
        let points = &self.src.points;
        let prior = points[i].0;
        if prior == 0 || prior == self.len || self.axis == rulers::points::Axis::Level {
            return None;
        }
        let a = i.checked_sub(1).map_or(0, |j| points[j].0 + 1);
        let b = points.get(i + 1).map_or(self.len, |p| p.0 - 1);
        (a < b).then_some((a, b))
    }

    fn point_sample(&self, i: usize, magnet: Option<rulers::Magnet>) -> i64 {
        let prior = self.src.points[i].0;
        let Some((a, b)) = self.point_limits(i) else {
            return prior;
        };
        let frame = self
            .scale
            .drag_curve_sample(self.start + prior, self.press, self.at.x, magnet);
        (frame - self.start).clamp(a, b)
    }

    fn preview_point(&mut self, i: usize, p: i64, u: f64) -> bool {
        // A locked end, a single-sample gap or a return to the original
        // position must not enable Play or create an undo step.
        if self.src.points[i] == (p, u) {
            self.preview = self.src.clone();
            return false;
        }
        // The hit index and both neighbours are fixed throughout the drag.
        Arc::make_mut(&mut self.preview).points[i] = (p, u);
        true
    }

    pub(super) fn edge_pointer(&self) -> Option<Point<Pixels>> {
        (self.range.is_none()
            && self.axis != rulers::points::Axis::Level
            && f32::from(self.at.x - self.origin.x).abs() >= 1.5
            && self.hit.is_none_or(|i| self.point_limits(i).is_some()))
        .then_some(self.at)
    }

    pub(super) fn pan(&mut self, start: i64) {
        self.scale.start = start;
    }

    pub(super) fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        let Some(s) = v.state.as_ref() else { return };
        if s.snap.version.revision != self.revision {
            return;
        }
        let rate = s.model.rate;
        self.at = at;
        let dx = f32::from(at.x - self.origin.x);
        let dy = f32::from(at.y - self.origin.y);
        let moved =
            dx.abs() >= 1.5 || dy.abs() >= 1.5 || self.scale.time(self.origin.x) != self.press;
        let p = if let Some(i) = self.hit {
            if !moved {
                self.preview = self.src.clone();
                return;
            }
            self.axis.motion(dx, dy);
            self.point_sample(i, v.views.current.timing.magnet(s, self.bypass, &v.anchors))
        } else {
            (v.snap_pointer(self.scale, at.x, self.bypass) - self.start).clamp(0, self.len)
        };
        let force = |value: f64| {
            if self.src.toggle {
                value.round()
            } else {
                value
            }
        };
        let u;
        let change;
        if let Some(i) = self.hit {
            let (prior, value) = self.src.points[i];
            u = force(self.axis.level(value, dy, (self.height - 2.).max(1.)));
            if !self.preview_point(i, p, u) {
                return;
            }
            change = json!({"op":"clip.fx_curve_point","from":prior,"at":p,"value":u});
        } else {
            u = force(unit(self.height, f32::from(at.y) - self.top));
            // Always start replacements from the pristine source, reusing
            // the allocation when the last preview has no other readers.
            if let Some(line) = Arc::get_mut(&mut self.preview) {
                line.points.clone_from(&self.src.points);
            } else {
                self.preview = self.src.clone();
            }
            let points = &mut Arc::make_mut(&mut self.preview).points;
            if let Some((a, b)) = self.range {
                let ms = v.edit.ramp_ms();
                curve_selection::preview_range(
                    points,
                    (a, b),
                    ms,
                    rate,
                    u,
                    self.src.step,
                    self.src.base,
                );
                change =
                    json!({"op":"clip.fx_curve_range","start":a,"end":b,"value":u,"ramp_ms":ms});
            } else {
                // begin_region_line calls drag on mouse-down. Keep that snapped
                // knot even when scrolling or reversing a straight stroke.
                let start = *self.stroke_start.get_or_insert((p, u));
                let from = (moved || self.stroke.len() > 1).then_some(start);
                change = self
                    .src
                    .draw(points, &mut self.stroke, self.held, from, (p, u), self.len);
            }
        }
        Arc::make_mut(&mut self.preview).play = true;
        v.status = format!("{}   ·   +{}   ·   {:.1} %", self.src.name, p, u * 100.);
        if finish {
            v.send(self.src.action(change));
            if v.waiting
                && let Some(l) = v.region_line.as_mut()
            {
                l.preview = Some(self.preview.clone());
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Line, json, stroke, unit, y};

    fn test_line(points: Vec<(i64, f64)>) -> Line {
        Line {
            region: "r".into(),
            slot: "s".into(),
            name: "test".into(),
            port: 1,
            play: true,
            step: false,
            toggle: false,
            normal: 0.25,
            base: 0.125,
            points,
        }
    }

    #[test]
    fn draw_guards_follow_the_native_replacement_list_in_both_directions() {
        // draw_curve constructs a fresh ControlList from the descriptor.
        // An explicitly stepped display need not be a toggled control.
        for (toggle, step, last, expected) in [
            (false, false, 0., [0., 0.]),
            (false, false, 1., [0.215, 0.785]),
            (false, true, 1., [0.215, 0.785]),
            (true, true, 1., [0., 0.]),
        ] {
            let line = Line {
                toggle,
                step,
                ..test_line(vec![(0, 0.), (200, 1.), (400, last)])
            };
            for (from, to) in [((150, 0.), (250, 1.)), ((250, 1.), (150, 0.))] {
                let mut preview = line.points.clone();
                let mut stroke = stroke::Stroke::default();
                let cmd = line.draw(&mut preview, &mut stroke, false, Some(from), to, 400);
                assert_eq!(cmd["times"], json!([150, 250]));
                assert_eq!(cmd["values"], json!([0., 1.]));
                assert_eq!(
                    preview.iter().map(|p| p.0).collect::<Vec<_>>(),
                    [0, 86, 150, 250, 314, 400]
                );
                assert!((preview[1].1 - expected[0]).abs() < 1e-14);
                assert!((preview[4].1 - expected[1]).abs() < 1e-14);
            }
        }
    }

    #[test]
    fn draw_from_zero_uses_the_normal_when_no_knot_survives() {
        let line = test_line(vec![(0, 0.5), (100, 1.)]);
        let mut preview = line.points.clone();
        let mut stroke = stroke::Stroke::default();
        line.draw(
            &mut preview,
            &mut stroke,
            false,
            Some((0, 1.)),
            (205, 0.5),
            400,
        );
        assert_eq!(preview, [(0, 1.), (205, 0.5), (269, 0.25)]);
    }

    #[test]
    fn ctrl_drag_keeps_one_sample_step_when_snapped_times_coincide() {
        let line = test_line(vec![(0, 0.25), (30, 0.5), (32, 1.), (33, 0.75), (64, 0.)]);
        let mut stroke = stroke::Stroke::new(true);
        let mut preview = line.points.clone();
        let start = Some((32, 0.75));
        let cmd = line.draw(&mut preview, &mut stroke, true, start, (32, 0.), 64);
        assert_eq!(cmd, json!({"op":"clip.fx_curve_step","at":32,"value":0.}));
        assert_eq!(
            preview,
            [
                (0, 0.25),
                (30, 0.5),
                (31, 0.5),
                (32, 0.),
                (33, 0.75),
                (64, 0.),
            ]
        );
        let mut segment = line.points.clone();
        let cmd = line.draw(&mut segment, &mut stroke, true, start, (31, 1.), 64);
        assert_eq!(cmd["op"], "clip.fx_curve_draw");
        assert_eq!(cmd["times"], json!([31, 32]));
        let mut back = line.points.clone();
        let cmd = line.draw(&mut back, &mut stroke, true, start, (32, 0.), 64);
        assert_eq!(cmd["op"], "clip.fx_curve_step");
        assert_eq!(back, preview);
        assert_eq!(stroke.len(), 0);

        let empty = Line {
            points: vec![],
            ..line
        };
        let mut point = Vec::new();
        let cmd = empty.draw(&mut point, &mut stroke, false, None, (1, 0.5), 64);
        assert_eq!(cmd["op"], "clip.fx_curve_point");
        assert_eq!(point, [(0, empty.base), (1, 0.5)]);
        for at in [0, 1, 64] {
            let mut points = Vec::new();
            empty.draw(&mut points, &mut stroke, true, None, (at, 1.), 64);
            assert_eq!(points.last(), Some(&(at, 1.)));
            if at > 0 {
                assert_eq!(points[0], (0, empty.base));
                assert_eq!(points[points.len() - 2], (at - 1, empty.base));
            }
            assert!(points.windows(2).all(|pair| pair[0].0 < pair[1].0));
        }
    }

    #[test]
    fn height_is_relative_to_whole_region_and_not_channel_count() {
        for h in [27., 48., 96., 768.] {
            for u in [0., 0.07, 0.5, 0.96, 1.] {
                assert!((unit(h, y(h, u)) - u).abs() < 2e-7);
            }
            assert_eq!(unit(h, -4.), 1.);
            assert_eq!(unit(h, h + 1.), 0.);
        }
    }

    fn test_drag() -> super::Drag {
        use super::{Arc, Drag, Scale, point, px, rulers::points::Axis};
        let line = Arc::new(test_line(vec![
            (0, 0.),
            (1001, 0.5),
            (1800, 0.),
            (1801, 0.),
            (1802, 0.),
            (2000, 1.),
        ]));
        let scale = Scale {
            dpi: 2.,
            start: 51_840_000_000,
            span: 2000,
            width: 100.,
            left: 80.,
        };
        let origin = point(px(131.), px(20.));
        Drag {
            src: line.clone(),
            preview: line,
            revision: 1,
            scale,
            top: 0.,
            height: 40.,
            start: scale.start,
            len: 2000,
            origin,
            press: scale.time(origin.x),
            stroke_start: Some((1000, 0.75)),
            at: origin,
            hit: Some(1),
            axis: Axis::Both,
            stroke: stroke::Stroke::new(false),
            held: false,
            range: None,
            bypass: false,
        }
    }

    #[test]
    fn fixed_region_knots_skip_empty_edits_and_reuse_a_private_preview() {
        use super::{Arc, px};
        let mut drag = test_drag();
        drag.at.x = px(170.);
        for i in [0, 3, 5] {
            drag.hit = Some(i);
            let p = drag.point_sample(i, None);
            let old = drag.src.points[i];
            assert!(!drag.preview_point(i, p, old.1));
            assert!(drag.preview_point(i, p, 0.25));
            let buffer = drag.preview.points.as_ptr();
            assert!(drag.preview_point(i, p, 0.5));
            assert_eq!(drag.preview.points.as_ptr(), buffer);
            assert_eq!(drag.src.points[i], old);
            let held = drag.preview.clone();
            assert!(drag.preview_point(i, p, 0.75));
            assert_eq!(held.points[i], (p, 0.5));
            assert!(!drag.preview_point(i, p, old.1));
            assert!(Arc::ptr_eq(&drag.preview, &drag.src));
        }
    }

    #[test]
    fn pan_keeps_point_offset_and_stroke_start_without_moving_fixed_controls() {
        use super::{px, rulers::points::Axis};
        let mut drag = test_drag();
        let origin = drag.origin;
        let scale = drag.scale;
        assert!(drag.edge_pointer().is_none());
        drag.at.y = px(30.);
        assert!(drag.edge_pointer().is_none());
        drag.at.x = px(184.);
        assert_eq!(drag.edge_pointer(), Some(drag.at));
        drag.axis = Axis::Level;
        assert!(drag.edge_pointer().is_none());
        drag.axis = Axis::Both;
        for i in [0, 3, 5] {
            drag.hit = Some(i);
            assert!(drag.edge_pointer().is_none());
        }
        drag.hit = None;
        drag.range = Some((10, 100));
        assert!(drag.edge_pointer().is_none());
        drag.range = None;
        assert_eq!(drag.edge_pointer(), Some(drag.at));
        drag.pan(scale.start + 41);
        let start = drag.stroke_start.unwrap();
        assert_eq!(start, (1000, 0.75));
        assert!(drag.stroke.push(start, (1041, 0.5)));
        let mut points = Vec::new();
        drag.stroke.preview(&mut points, drag.len, 64, |_, _| 0.);
        assert!(points.contains(&start));
        assert!(points.contains(&(1041, 0.5)));
        drag.hit = Some(1);
        drag.at = origin;
        assert_eq!(drag.point_sample(1, None), 1042);
        drag.pan(scale.start - 12);
        assert_eq!(drag.point_sample(1, None), 989);
        drag.pan(scale.start + 1000);
        assert_eq!(drag.point_sample(1, None), 1799);
        assert_eq!(drag.point_sample(3, None), 1801);
        assert_eq!(drag.point_sample(0, None), 0);
        assert_eq!(drag.point_sample(5, None), 2000);
    }
}
