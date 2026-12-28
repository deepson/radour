// SPDX-License-Identifier: GPL-3.0-or-later
// AUTO-01/03/04/07. Track-local plugin curves. DSP and the native time
// domain belong to libardour, never to the sample projection below.
use super::*;
use daw_control::engine::{Parameter, PluginLane};
use serde::{Deserialize, Serialize};
use std::{cell::Cell, rc::Rc};

pub(super) const H: f32 = 53.;
// The bottom separator is outside Ardour's editable interval. Match
// the 103-pixel vertical travel at 200%, including the half-pixel inset.
const PAD: f32 = 0.25;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Endpoint {
    pub slot: String,
    pub index: u32,
}
impl Endpoint {
    pub(super) fn storage(&self) -> String {
        format!("{}:{}", self.slot, self.index)
    }
    pub(super) fn find<'a>(
        &self,
        r: &'a Strip,
    ) -> Option<(&'a Slot, &'a Parameter, &'a PluginLane)> {
        let fx = r.slots.iter().find(|f| f.id == self.slot)?;
        let p = fx.controls.iter().find(|p| p.index == self.index)?;
        Some((fx, p, p.automation.as_ref()?))
    }
    fn edit(&self, route: &str, mut cmd: Value) -> Action {
        cmd["route"] = json!(route);
        cmd["slot"] = json!(self.slot);
        cmd["index"] = json!(self.index);
        Action::Console(cmd)
    }
}
#[derive(Clone)]
pub(super) struct Motion {
    route: String,
    key: Endpoint,
    scale: Scale,
    press: Scale,
    pointer: Option<Point<Pixels>>,
    top: f32,
    height: f32,
    held: bool,
    start: Point<Pixels>,
    bypass: bool,
    step: bool,
    pending: Option<rulers::points::Pending>,
    axis: rulers::points::Axis,
    moving: Option<PointMove>,
    revision: u64,
    end: i64,
    range: Option<(i64, i64)>,
    frame: i64,
    unit: f64,
    first: bool,
    stroke: Option<stroke::Stroke>,
    initial: f64,
}

// Like AutomationLine::ContiguousControlPoints in gtk2_ardour/automation_line.cc,
// constrain the two outer knots, then apply one displacement to the entire run.
// Keep the grabbed knot as the snap reference even if it is in the middle.
#[derive(Clone, Copy, Debug)]
struct PointMove {
    from: i64,
    first: i64,
    last: i64,
    left: i64,
    right: i64,
}

impl PointMove {
    fn new(
        points: &[(i64, f64, f64)],
        i: usize,
        span: Option<(i64, i64)>,
        axis: rulers::points::Axis,
        end: i64,
    ) -> Self {
        use rulers::points::Axis;
        let from = points[i].0;
        // Match the half-open selection in rulers::points::Pending. Only
        // a time-constrained drag can move more than one knot. Shift may
        // still resolve to Level, in which case only the grab is edited.
        let (lo, hi) = match span {
            Some((a, b)) if matches!(axis, Axis::Time | Axis::First) && (a..b).contains(&from) => (
                points.partition_point(|p| p.0 < a),
                points.partition_point(|p| p.0 < b),
            ),
            _ => (i, i + 1),
        };
        let first = points[lo].0;
        let last = points[hi - 1].0;
        // Preserve the single-point editor's sample resolution. For a
        // group keep Ardour's 64-sample separation, without pushing an
        // already closer neighbour away or jumping on the first frame.
        let gap = if hi - lo > 1 { 64 } else { 1 };
        let start = lo
            .checked_sub(1)
            .map_or(0, |j| points[j].0.saturating_add(gap).min(first));
        let stop = points
            .get(hi)
            .map_or(end, |p| (p.0 - gap).max(last))
            .min(end);
        Self {
            from,
            first,
            last,
            left: start + (from - first),
            right: stop - (last - from),
        }
    }

    fn preview(self, points: &mut [(i64, f64)], at: i64, unit: f64) {
        if at == self.from || self.first == self.last {
            if let Ok(i) = points.binary_search_by_key(&self.from, |p| p.0) {
                points[i] = (at, unit);
            }
            return;
        }
        let lo = points.partition_point(|p| p.0 < self.first);
        let hi = points.partition_point(|p| p.0 <= self.last);
        for p in &mut points[lo..hi] {
            p.0 += at - self.from;
        }
    }

    fn time_command(self, at: i64) -> Option<Value> {
        (at != self.from).then(|| {
            json!({"op":"console.curve_values","from":self.from,
            "first":self.first,"last":self.last,"at":at,"value":0,"write":false})
        })
    }
}

pub(super) fn y(unit: f64, h: f32) -> f32 {
    PAD + (h - 1.5) * (1. - unit.clamp(0., 1.) as f32)
}
fn unit(top: f32, at: Pixels, dpi: f32, h: f32) -> f64 {
    let pos = (f32::from(at) * dpi).round() / dpi;
    f64::from((1. - (pos - top - PAD) / (h - 1.5)).clamp(0., 1.))
}
fn near(
    points: &[(i64, f64, f64)],
    scale: Scale,
    top: f32,
    at: Point<Pixels>,
    height: f32,
) -> Option<usize> {
    let x = f32::from(at.x) - scale.left;
    let h = f32::from(at.y) - top;
    points
        .iter()
        .enumerate()
        .map(|(i, p)| (i, (scale.x(p.0) - x).hypot(y(p.1, height) - h)))
        .filter(|(_, d)| *d <= 6.)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}
pub(super) fn hold(points: &mut Vec<(i64, f64)>, at: i64, value: f64, base: f64) {
    let n = points.partition_point(|p| p.0 < at);
    let last = n.checked_sub(1).map_or(base, |i| points[i].1);
    let mut put = |t, v| match points.binary_search_by_key(&t, |p| p.0) {
        Ok(i) => points[i].1 = v,
        Err(i) => points.insert(i, (t, v)),
    };
    if at > 0 {
        if n == 0 {
            put(0, last);
        }
        put(at - 1, last);
    }
    put(at, value);
}
impl Motion {
    fn current(&self, v: &Live) -> bool {
        v.state
            .as_ref()
            .is_some_and(|s| s.snap.version.revision == self.revision)
    }

    pub(super) fn edge_pointer(&self) -> Option<Point<Pixels>> {
        self.pointer
    }
    pub(super) fn pan(&mut self, start: i64) {
        self.scale.start = start;
    }
    pub(super) fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        // A newly inserted knot inside the original bounds must never
        // get swept into an outstanding group edit.
        if !self.current(v) {
            self.pointer = None;
            if finish {
                v.status = crate::tr("Сессия изменилась. Повторите жест").into();
            }
            return;
        }
        let dx = f32::from(at.x - self.start.x);
        let dy = f32::from(at.y - self.start.y);
        let stationary = self.press.start == self.scale.start && dx.abs() < 1.5 && dy.abs() < 1.5;
        if !stationary {
            self.pending = None;
        }
        if finish && let Some(panel) = self.pending.take() {
            panel.present(v);
            return;
        }
        // Use the same raw threshold for a click and Shift's first axis.
        // At 2x, rounding a 1.3 px wobble to 1.5 would lock Level early.
        self.axis.motion(dx, dy);
        let dy = (dy * self.scale.dpi).round() / self.scale.dpi;
        let (left, right) = self.moving.map_or((0, self.end), |m| (m.left, m.right));
        let frame = if let Some(m) = self.moving {
            if stationary || self.axis == rulers::points::Axis::First {
                self.frame = m.from;
                self.unit = self.initial;
                self.pointer = None;
                return;
            }
            if self.axis == rulers::points::Axis::Level {
                m.from
            } else {
                let magnet = v
                    .state
                    .as_ref()
                    .and_then(|s| v.views.current.timing.magnet(s, self.bypass, &v.anchors));
                self.scale
                    .drag_curve_sample(m.from, self.press.time(self.start.x), at.x, magnet)
            }
        } else {
            v.snap_pointer(self.scale, at.x, self.bypass)
        };
        self.frame = frame.clamp(left, right);
        // Keep the original sample fixed while the camera moves. A simple
        // click, a locked level or a ramp on a fixed range cannot pan.
        self.pointer = (dx.abs() >= 1.5
            && self.range.is_none()
            && (self.moving.is_none() || self.axis != rulers::points::Axis::Level)
            && if f32::from(at.x) < self.scale.left + 1. {
                self.frame > left
            } else {
                self.frame < right
            })
        .then_some(at);
        let time_only = self.axis == rulers::points::Axis::Time || dy == 0.;
        self.unit = if self.moving.is_some() {
            self.axis.level(self.initial, dy, self.height - 1.5)
        } else if stationary && self.first && !self.held && self.range.is_none() {
            self.initial
        } else {
            unit(self.top, at.y, self.scale.dpi, self.height)
        };
        if self.moving.is_some() && time_only {
            self.unit = self.initial;
        } else if self.step {
            self.unit = self.unit.round();
        }
        if let Some(draw) = self.stroke.as_mut()
            && (!stationary || draw.len() > 1)
        {
            let frame = v
                .snap_pointer(self.press, self.start.x, self.bypass)
                .clamp(left, right);
            // The native brush uses canvas coordinates. Point clicks
            // use the inset hit box, half a device pixel at 200%.
            let initial = unit(self.top - PAD, self.start.y, self.scale.dpi, self.height);
            self.unit = unit(self.top - PAD, at.y, self.scale.dpi, self.height);
            if self.step {
                self.unit = self.unit.round();
            }
            let initial = if self.step { initial.round() } else { initial };
            if draw.push((frame, initial), (self.frame, self.unit)) {
                if finish {
                    v.send(
                        self.key
                            .edit(&self.route, draw.command("console.curve_draw")),
                    );
                }
                return;
            }
        }
        if !finish {
            return;
        }
        let cmd = if self.held {
            json!({"op":"console.curve_step","at":self.frame,"value":self.unit})
        } else if let Some((start, end)) = self.range {
            json!({"op":"console.curve_range","start":start,"end":end,"value":self.unit,"ramp_ms":v.edit.ramp_ms()})
        } else if let Some(m) = self.moving
            && time_only
        {
            let Some(cmd) = m.time_command(self.frame) else {
                return;
            };
            cmd
        } else {
            let from = self.moving.map_or(self.frame, |m| m.from);
            json!({"op":"console.curve_point","from":from,"at":self.frame,"value":self.unit})
        };
        v.send(self.key.edit(&self.route, cmd));
    }
}
impl Live {
    pub(super) fn automation_set(&mut self, route: &str, mode: &str) -> Result<(), String> {
        let r = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == route))
            .ok_or(crate::tr("Нет канала"))?;
        let mut keys = vec![];
        match mode {
            "hide" => (),
            "all" | "existing" => {
                keys = patchbay::automation_choices(r, "")
                    .into_iter()
                    .map(|(key, _)| key)
                    .filter(|key| {
                        mode == "all" || key.find(r).is_some_and(|(_, _, a)| !a.points.is_empty())
                    })
                    .collect();
                if keys.is_empty() {
                    return Err(crate::tr("Нет подходящих полос автоматизации").into());
                }
                if keys.len() > 128 {
                    return Err(crate::tr(
                        "Больше 128 полос. Покажите записанные или воспользуйтесь поиском",
                    )
                    .into());
                }
            }
            _ => return Err(crate::tr("Неизвестный набор полос").into()),
        }
        let master = r.master;
        self.knobs.clear_matching(route, None);
        self.channel_view(route, move |lane| {
            lane.automation = keys;
            if mode != "hide" {
                lane.visible = true;
            }
        });
        if mode != "hide" {
            self.change(|p| {
                if master {
                    p.timing.master = true;
                }
                if !matches!(p.page, Page::Editor | Page::Split) {
                    p.page = Page::Editor;
                }
            });
            self.choose(route);
        }
        Ok(())
    }
    pub(super) fn show_fx_lane(
        &mut self,
        route: &str,
        key: Endpoint,
        show: bool,
    ) -> Result<(), String> {
        let r = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == route))
            .ok_or(crate::tr("Нет канала"))?;
        if !show
            && self
                .edit
                .curve
                .as_ref()
                .is_some_and(|c| c.matches(route, &key))
        {
            self.edit.curve = None;
        }
        if show && key.find(r).is_none() {
            return Err(crate::tr("Параметр защищён или не поддерживает автоматизацию").into());
        }
        let current = self.views.tracks.automation(route);
        if show && current.len() >= 128 && !current.contains(&key) {
            return Err(crate::tr("Сначала скройте часть полос").into());
        }
        let master = r.master;
        let gain = key
            .find(r)
            .is_some_and(|(slot, _, _)| slot.kind == "fader" && key.index == 0);
        self.knobs.clear_matching(route, Some(&key));
        self.channel_view(route, |l| {
            if show {
                if !l.automation.contains(&key) {
                    if gain {
                        l.automation.insert(0, key)
                    } else {
                        l.automation.push(key)
                    }
                }
                l.visible = true;
            } else {
                l.automation.retain(|p| p != &key)
            }
        });
        if show {
            self.change(|p| {
                if master {
                    p.timing.master = true;
                }
                if !matches!(p.page, Page::Editor | Page::Split) {
                    p.page = Page::Editor;
                }
            });
            self.choose(route);
        }
        Ok(())
    }
    pub(super) fn reveal_parameter(&mut self, route: &str, slot: &str, index: u32, explicit: bool) {
        if !explicit {
            let _ = self.touched_lane(route, slot, index);
            return;
        }
        {
            let key = Endpoint {
                slot: slot.into(),
                index,
            };
            match self.show_fx_lane(route, key, true) {
                Ok(()) if explicit => {
                    self.close_panel(route, slot);
                }
                Err(msg) => self.status = msg,
                _ => (),
            }
        }
    }
    fn project_points(
        &self,
        slot: &Slot,
        p: &Parameter,
        lane: &PluginLane,
        preview: Option<&Motion>,
        offset: Option<((i64, i64), f64)>,
    ) -> Vec<(i64, f64)> {
        if let Some((span, delta)) = offset.filter(|item| item.1 != 0.) {
            let end = self.state.as_ref().map_or(0, |s| s.snap.session.end);
            return lift_range(lane, span, delta, p.unit, p.toggle, end);
        }
        let mut line_points: Vec<_> = lane.points.iter().map(|p| (p.0, p.1)).collect();
        if let Some(d) = preview {
            if let Some(stroke) = d.stroke.as_ref().filter(|s| s.len() > 1) {
                let gain = slot.aux.is_some() || (slot.kind == "fader" && p.index == 0);
                let trim = slot.kind == "fader" && p.index == 1;
                stroke.preview(
                    &mut line_points,
                    d.end,
                    if lane.beats { 1 } else { 64 },
                    |pair, t| {
                        if gain {
                            return gain_guard(pair, t, p.max);
                        }
                        // draw_curve gets its interpolation from the descriptor
                        // of a new ControlList, not the current lane display mode.
                        let normal = if trim { 0.5 } else { normal_unit(p) };
                        eval(pair, t, p.toggle, normal)
                    },
                );
                return line_points;
            }
            if d.held {
                hold(&mut line_points, d.frame, d.unit, p.unit);
                return line_points;
            }
            if let Some(range) = d.range {
                let rate = self.state.as_ref().map_or(48_000, |s| s.model.rate);
                curve_selection::preview_range(
                    &mut line_points,
                    range,
                    self.edit.ramp_ms(),
                    rate,
                    d.unit,
                    lane.step,
                    p.unit,
                );
                return line_points;
            }
            if let Some(m) = d.moving {
                m.preview(&mut line_points, d.frame, d.unit);
                return line_points;
            }
            if line_points.is_empty() && d.frame > 0 {
                line_points.push((0, p.unit));
            }
            match line_points.binary_search_by_key(&d.frame, |p| p.0) {
                Ok(i) => line_points[i].1 = d.unit,
                Err(i) => line_points.insert(i, (d.frame, d.unit)),
            }
        }
        line_points
    }
    // Trim uses the logarithmic amplitude mapping from ParameterDescriptor.
    // Keep saved knots in native precision. Convert only provisional edits.
    pub(super) fn mix_curve(&self, r: &Strip, index: u32) -> Option<Arc<clips::Curve>> {
        let slot = r.slots.iter().find(|f| f.kind == "fader")?;
        let p = slot.controls.iter().find(|p| p.index == index)?;
        let lane = p.automation.as_ref()?;
        let preview = match &self.gesture {
            Some(Gesture::Parameter(d))
                if d.route == r.id
                    && d.key.slot == slot.id
                    && d.key.index == index
                    && d.current(self) =>
            {
                Some(d.as_ref())
            }
            _ => None,
        };
        let offset = self.curve_span(
            &r.id,
            &Endpoint {
                slot: slot.id.clone(),
                index,
            },
        );
        let points = if preview.is_some() || offset.is_some_and(|(_, d)| d != 0.) {
            self.project_points(slot, p, lane, preview, offset)
                .into_iter()
                .map(|(x, y)| {
                    let value = if index == 0 {
                        clips::gain(y) * p.max * 0.5
                    } else if index == 1 {
                        10f64.powf(2. * y - 1.)
                    } else {
                        y.round()
                    };
                    (x, value)
                })
                .collect()
        } else if index != 0 && lane.play && !lane.points.is_empty() {
            lane.points.iter().map(|p| (p.0, p.2)).collect()
        } else {
            return None;
        };
        Some(Arc::new(clips::Curve {
            points,
            knots: vec![],
            mode: if index == 0 {
                "gain"
            } else if lane.step {
                "step"
            } else {
                "log"
            }
            .into(),
            upper: p.max,
        }))
    }
    pub(super) fn parameter_lane(
        &self,
        cx: &Context<Live>,
        r: &Strip,
        key: &Endpoint,
        scale: Scale,
        ghost: Div,
        head: f32,
    ) -> Option<Div> {
        let (fx, p, lane) = key.find(r)?;
        let modern = self.cinema();
        let colors = self.colors();
        let hint = if modern { colors.needle } else { GOLD };
        let height = self.views.tracks.fx_height(&r.id, key);
        let gain = fx.kind == "fader" && key.index == 0;
        let ride_gain = gain
            && self
                .state
                .as_ref()
                .is_some_and(|s| s.shapes.lanes.contains_key(&r.id));
        let preview = match &self.gesture {
            Some(Gesture::Parameter(d)) if d.route == r.id && d.key == *key && d.current(self) => {
                Some(d.as_ref())
            }
            _ => None,
        };
        let name = if fx.kind == "fader" {
            crate::tr("Канал").into()
        } else if fx.alias.is_empty() {
            fx.name.clone()
        } else {
            fx.alias.clone()
        };
        // Built-in labels cross the engine boundary in the source language.
        // Leave parameter names supplied by plug-ins untouched.
        let title = match (fx.kind.as_str(), key.index) {
            ("fader", 0) => crate::tr("Фейдер").to_string(),
            ("fader", 2) => crate::tr("Молча").to_string(),
            ("fader", 3) => crate::tr("Панорама").to_string(),
            ("fader", 4) => crate::tr("Ширина").to_string(),
            (_, 0) if fx.aux.is_some() => crate::tr("Посыл").to_string(),
            _ => p.label.clone(),
        };
        let temporary = self.temp_lane(&r.id) == Some(key);
        let route = r.id.clone();
        let k = key.clone();
        let play = lane.play;
        let filled = !lane.points.is_empty();
        let id = format!("automation-{}-{}", key.slot, key.index);
        let header=stack().relative().on_mouse_down(MouseButton::Right,cx.listener({
            let route=r.id.clone();let key=key.clone();
            move |v,e:&MouseDownEvent,_,cx|{
                cx.stop_propagation();
                v.pick(patchbay::Picker::Curve(route.clone(),key.clone(),None),e.position); cx.notify()
            }
        })).h_full().flex_none().w(px(SIDE)).pl(px(40.)).pr(px(2.)).bg(rgb(if modern{colors.raised}else{BAR}))
            .child(pack().child(self.panel_tool(cx,SharedString::from(format!("hide-{id}")),"×",false,move |v,_,_|{
                let _=v.show_fx_lane(&route,k.clone(),false);
            }).w(px(21.)))
            .when(temporary,|bar|bar.child(self.panel_tool(cx,SharedString::from(format!("pin-{id}")),"+",true,{
            let route=r.id.clone();let key=key.clone();
            move|v,_,_|{let _=v.show_fx_lane(&route,key.clone(),true);v.status=crate::tr("Полоса закреплена").into();}
        }).w(px(20.))))
        .child(if gain {self.level(cx,r)}else{self.control_bar(cx,&r.id,&key.slot,p,Some((r,fx,preview.map(|d|d.unit))))}))
            .child(pack().child(stack().flex_1().overflow_hidden()
                .child(label(name,if temporary{hint}else if modern{colors.sub}else{MUTED}).italic().text_size(px(10.)).line_height(px(14.)).truncate())
                .child(label(title.clone(),if modern{colors.text}else{INK}).italic().text_size(px(10.)).line_height(px(14.)).truncate()))
                .child(if ride_gain{self.gain_lane_mode(cx,r,play).into_any_element()}else if !gain{ self.port_menu_button(cx,port_pass::Target{route:r.id.clone(),slot:key.slot.clone(),index:key.index},Some(play)).into_any_element() }else{self.panel_tool(cx,SharedString::from(format!("mode-{id}")),if play{crate::tr("Чтение")}else{crate::tr("Вручную")},play,{
                    let route=r.id.clone();let key=key.clone();
                    move|v,_,_|{
                        if !filled{v.status=crate::tr("Щёлкните на полосе, чтобы добавить первую точку").into();}
                        else{
                            v.send(key.edit(&route,json!({"op":"console.curve_mode","mode":if play{"manual"}else{"play"}})));
                        }
                    }
                }).w(px(59.)).flex_none().text_size(px(11.)).into_any_element()}));
        let resize_route = r.id.clone();
        let storage = key.storage();
        let header = header
            .when(height > 78., |b| {
                b.child(label(crate::tr("Ctrl + щелчок  ·  ступень"), hint).text_size(px(11.)))
            })
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(5.))
                    .bg(rgba(0xffffff15))
                    .hover(|b| b.bg(rgb(GREEN)))
                    .cursor_row_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if e.click_count == 2 {
                                v.channel_view(&resize_route, |l| {
                                    l.set_fx_height(storage.clone(), H as u16)
                                });
                            } else {
                                v.gesture = Some(Gesture::AutomationHeight(
                                    resize_route.clone(),
                                    storage.clone(),
                                    e.position.y.into(),
                                    height as u16,
                                    v.views.tracks.clone(),
                                ));
                                v.status = crate::tr(
                                    "Высота автоматизации   ·   двойной щелчок сбрасывает высоту",
                                )
                                .into();
                            }
                            cx.notify();
                        }),
                    ),
            );
        let top = Rc::new(Cell::new(0.));
        let bounds = top.clone();
        let revision = self.state.as_ref()?.snap.version.revision;
        let data = Arc::new(lane.points.clone());
        let points = data.clone();
        let route = r.id.clone();
        let k = key.clone();
        let step = lane.step && p.toggle;
        let initial = p.unit;
        let offset = self.curve_span(&r.id, key);
        let armed = offset
            .map(|x| x.0)
            .or_else(|| self.edit.range.filter(|_| self.selected_lane(&r.id)));
        let address =
            json!({"op":"console.curve_values","route":r.id,"slot":key.slot,"index":key.index});
        let db = fx.aux.is_some() || (fx.kind == "fader" && key.index <= 1);
        let integer = p.integer || p.toggle;
        let limits = (p.min, p.max);
        let right_title = title.clone();
        let right_address = address.clone();
        let line_points = self.project_points(fx, p, lane, preview, offset);
        let right_route = route.clone();
        let right_key = k.clone();
        let selection = offset.and_then(|((a, b), _)| {
            let x = scale.x(a).clamp(0., scale.width);
            let right = scale.x(b).clamp(0., scale.width);
            (right > x).then_some((x, right - x))
        });
        let trail = self.knobs.trails.visible(&r.id, key, scale);
        let stepwise = lane.step;
        let highlight = preview.map(|d| d.frame);
        let track=div().flex_none().relative().h_full().w(px(scale.width)).overflow_hidden().bg(rgb(if modern{colors.panel}else{0x3d3d3d}))
            .child(ghost)
            .child(canvas(move|b,_,_|bounds.set(f32::from(b.origin.y)),move|b,_,win,_|{
                paint(b,win,scale,&line_points,stepwise,if modern{(if play{colors.needle}else{colors.sub},colors.base)}else if play{(0x3dcc4c,0x396543)}else{(0xaaaaaa,LANE)},highlight);
            if let Some(trail)=trail { trail.paint(b,win,scale,stepwise); }
            }).absolute().top_0().left_0().size_full())
            .when_some(selection,|lane,(x,w)|lane.child(div().absolute().left(px(x)).top_0().h_full().w(px(w))
                .bg(rgba(0xbb282846)).border_color(rgb(0xc02322)).border(px(1./scale.dpi))))
            .child(line(head,if modern{colors.needle}else{0xf10000}).w(px(1./scale.dpi)))
            .cursor_crosshair()
            .map(|track|{
                let mut track=track;
                for button in [MouseButton::Left,MouseButton::Middle] {
                    let points=points.clone();
                    let address=address.clone();
                    let title=title.clone();
                    let route=route.clone();
                    let k=k.clone();
                    track=track.on_mouse_down(button,cx.listener({
                let top=top.clone();
                move|v,e:&MouseDownEvent,_,cx|{
                    cx.stop_propagation();
                    let at=e.position;
                    let top=top.get();
                    let hit=near(&points,scale,top,at,height);
                    let held=button==MouseButton::Left && hit.is_none() && !e.modifiers.shift && (e.modifiers.control || e.modifiers.platform);
                    if !held && v.edit.ranging() && button==MouseButton::Left && !e.modifiers.shift && (hit.is_none() || v.edit.range.is_none()) {
                        v.select_curve(&route,&k,scale,e);cx.notify();return;
                    }
                    let end=v.state.as_ref().map_or(0,|s|s.snap.session.end);
                    let pending=hit.filter(|_|e.click_count==2).map(|i|
                        rulers::points::Pending::new(address.clone(),title.clone(),points.iter().map(|p|p.0).collect(),i,points[i].2,limits,db,integer,0,end,armed,e));
                    if button==MouseButton::Middle && hit.is_none(){return;}
                    let range=if e.modifiers.shift && hit.is_none(){
                        let Some(span)=armed.filter(|&span|span.1<=end && curve_selection::ramp_fits(span)) else {
                            v.status=crate::tr("В режиме R выберите участок длиной хотя бы 3 отсчёта").into();
                            cx.notify();return;
                        };
                        Some(span)
                    }else{None};
                    let axis=rulers::points::Axis::new(e,v.views.current.lock_time);
                    let moving=hit.map(|i| PointMove::new(&points,i,armed,axis,end));
                    if moving.is_some_and(|m| m.first<0 || m.last>end){return;}
                    let mut motion=Motion{
                        route:route.clone(),key:k.clone(),scale,press:scale,pointer:None,top,height,held,start:at,initial:hit.map_or(initial,|i|points[i].1),step,pending,
                        axis,moving,revision,end,bypass:e.modifiers.alt,
                        stroke:(v.edit.drawing() && hit.is_none() && range.is_none()).then(||stroke::Stroke::new(e.modifiers.control || e.modifiers.platform)),
                        range,frame:0,unit:0.,first:points.is_empty(),
                    };
                    motion.drag(v,at,false);
                    v.gesture=Some(Gesture::Parameter(Box::new(motion)));
                    cx.notify()
                }
            }));
                }
                track
            })
            .on_mouse_down(MouseButton::Right,cx.listener({
                move|v,e:&MouseDownEvent,_,cx|{
                    cx.stop_propagation();
                    let hit=near(&data,scale,top.get(),e.position,height);
                    if hit.is_none() || (v.edit.ranging() && v.edit.curve.as_ref().is_some_and(|c|c.matches(&right_route,&right_key))){
                        let t=v.snap_pointer(scale,e.position.x,e.modifiers.alt);
                        v.pick(patchbay::Picker::Curve(right_route.clone(),right_key.clone(),Some(t)),e.position);
                    }else if let Some(i)=hit{
                        let end=v.state.as_ref().map_or(0,|s|s.snap.session.end);
                        rulers::points::Pending::new(right_address.clone(),right_title.clone(),data.iter().map(|p|p.0).collect(),i,data[i].2,limits,db,integer,0,end,armed,e).present(v);
                    }else{v.status=crate::tr("ПКМ на точке открывает меню. Shift + щелчок задаёт уровень выделенного диапазона").into();}
                    cx.notify();
                }
            }));
        Some(
            row()
                .gap_0()
                .w(px(SIDE + scale.width))
                .flex_none()
                .h(px(height))
                .border_b(px(1. / scale.dpi))
                .border_color(rgb(BLACK))
                .child(header)
                .child(track),
        )
    }
}

// Empty lists evaluate to the descriptor's normal, not the current knob.
// Preserve the native mapping when the snapshot already contains that value.
pub(super) fn normal_unit(p: &Parameter) -> f64 {
    if p.value == p.normal || p.max <= p.min {
        return p.unit;
    }
    let width = p.max - p.min;
    let unit = (p.normal - p.min) / width;
    if p.toggle {
        unit.round()
    } else if p.integer {
        (p.normal - p.min + 0.5) / (width + 1.)
    } else {
        unit
    }
    .clamp(0., 1.)
}

// The fader uses a nonlinear slider. Native guards interpolate the gain
// coefficients, then return to slider coordinates for display.
fn gain_guard(pair: &[(i64, f64)], t: i64, upper: f64) -> f64 {
    let &[(a, x), (b, y)] = pair else {
        return clips::position(2. / upper);
    };
    clips::position(eval(
        &[(a, clips::gain(x)), (b, clips::gain(y))],
        t,
        false,
        1.,
    ))
}

// Copy each model knot once. The original, ordered snapshot is
// available for guard interpolation, including knots inside the lifted span.
fn lift_range(
    lane: &PluginLane,
    (a, b): (i64, i64),
    delta: f64,
    base: f64,
    toggle: bool,
    end: i64,
) -> Vec<(i64, f64)> {
    let source = &lane.points;
    let guard = if lane.beats { 1 } else { 64 };
    let adjusted = |u: f64| {
        let v = (u + delta).clamp(0., 1.);
        if toggle { v.round() } else { v }
    };
    let mut out = Vec::with_capacity(source.len() + 4);
    let sample = |t| eval_lane(lane, t, base);
    let mut right = source.iter().copied().map(|(t, u, _)| (t, u)).peekable();
    while right.peek().is_some_and(|p| p.0 < a) {
        out.push(right.next().unwrap());
    }
    if a >= guard && out.last().is_none_or(|p| p.0 < a - guard) {
        out.push((a - guard, sample(a - guard)));
    }
    out.push((a, adjusted(sample(a))));
    while right.peek().is_some_and(|p| p.0 <= b) {
        let (t, u) = right.next().unwrap();
        if t > a && t < b {
            out.push((t, adjusted(u)));
        }
    }
    out.push((b, adjusted(sample(b))));
    if end - b >= guard && right.peek().is_none_or(|p| p.0 > b + guard) {
        out.push((b + guard, sample(b + guard)));
    }
    out.extend(right);
    out
}

fn eval_lane(lane: &PluginLane, t: i64, base: f64) -> f64 {
    sample_curve(&lane.points, t, lane.step, base, |&(t, u, _)| (t, u))
}

pub(super) fn eval(points: &[(i64, f64)], t: i64, step: bool, default: f64) -> f64 {
    sample_curve(points, t, step, default, |&p| p)
}

fn sample_curve<P>(
    points: &[P],
    t: i64,
    step: bool,
    default: f64,
    point: impl Fn(&P) -> (i64, f64),
) -> f64 {
    let next = points.partition_point(|p| point(p).0 <= t);
    if next == 0 {
        return points.first().map_or(default, |p| point(p).1);
    }
    let (a, left) = point(&points[next - 1]);
    if step || next == points.len() {
        return left;
    }
    let (b, right) = point(&points[next]);
    left + (right - left) * (t - a) as f64 / (b - a) as f64
}

// Evaluate window boundaries before projection. At sample zoom a point
// several hours away won't be converted to an enormous GPU coordinate.
fn paint(
    b: Bounds<Pixels>,
    w: &mut Window,
    s: Scale,
    points: &[(i64, f64)],
    step: bool,
    (color, center): (u32, u32),
    marked: Option<i64>,
) {
    if points.is_empty() {
        return;
    }
    let h = f32::from(b.size.height) + 1. / s.dpi;
    let y = |u| y(u, h);
    let pos = |x: f32, y: f32| b.origin + point(px(x), px(y));
    let end = s.start + s.span;
    let visible =
        &points[points.partition_point(|p| p.0 < s.start)..points.partition_point(|p| p.0 <= end)];
    let mut previous = eval(points, s.start, step, 0.);
    let first = pos(0., y(previous));
    let mut path = PathBuilder::stroke(px(1.));
    let mut area = PathBuilder::fill();
    // Ardour shades the constant extension, but the green line joins
    // real nodes only. Do not draw a line out to the viewport boundaries.
    let start_point = points[0].0;
    let last_point = points[points.len() - 1].0;
    path.move_to(first);
    area.move_to(pos(0., h));
    area.line_to(first);
    for &(t, u) in visible
        .iter()
        .filter(|(t, _)| *t > s.start && *t < end)
        .chain(std::iter::once(&(end, eval(points, end, step, 0.))))
    {
        let x = s.x(t);
        if step && u != previous && t > start_point && t <= last_point {
            let at = pos(x, y(previous));
            path.line_to(at);
            area.line_to(at);
        }
        let at = pos(x, y(u));
        if t == start_point {
            path.move_to(at);
        } else if t > start_point && t <= last_point {
            path.line_to(at);
        }
        area.line_to(at);
        previous = u;
    }
    area.line_to(pos(s.width, h));
    area.close();
    if let Ok(p) = area.build() {
        w.paint_path(
            p,
            rgba(match color {
                0x3dcc4c => 0x3dcc4c4d,
                0xaaaaaa => 0x88888832,
                _ => color << 8 | 0x25,
            }),
        );
    }
    if start_point < end
        && last_point > s.start
        && start_point < last_point
        && let Ok(p) = path.build()
    {
        w.paint_path(p, rgb(color));
    }
    for &(t, u) in visible {
        let x = s.x(t);
        let y = y(u);
        let active = marked == Some(t);
        w.paint_quad(fill(
            Bounds::new(pos(x - 5., y - 5.), size(px(10.), px(10.))),
            rgb(if active { 0xff9030 } else { color }),
        ));
        if !active {
            w.paint_quad(fill(
                Bounds::new(pos(x - 4.25, y - 4.25), size(px(8.5), px(8.5))),
                rgb(center),
            ));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{eval, unit, y};
    #[test]
    fn shift_time_drag_moves_the_run_across_its_old_knots_as_one_native_edit() {
        use super::{PointMove, rulers::points::Axis};
        let points = [
            (0, 0., 0.),
            (200, 0.25, 0.125),
            (300, 0.75, 0.375),
            (301, 0.125, 0.0625),
            (600, 1., 0.5),
        ];
        let span = Some((200, 600));
        let m = PointMove::new(&points, 2, span, Axis::First, 1024);
        assert_eq!((m.left, m.right), (164, 535));
        for (request, to) in [(-100, 164), (450, 450), (999, 535)] {
            let at = request.clamp(m.left, m.right);
            let mut line = points.map(|(t, u, _)| (t, u));
            m.preview(&mut line, at, 0.75);
            assert_eq!(
                line,
                [
                    (0, 0.),
                    (to - 100, 0.25),
                    (to, 0.75),
                    (to + 1, 0.125),
                    (600, 1.)
                ]
            );
            assert_eq!(
                m.time_command(at),
                Some(super::json!({
                    "op":"console.curve_values","from":300,"first":200,
                    "last":301,"at":to,"write":false,"value":0
                }))
            );
        }
        // The right edge is excluded just as in the numeric point editor.
        let outside = PointMove::new(&points, 4, span, Axis::Time, 1024);
        assert_eq!((outside.first, outside.last, outside.left), (600, 600, 302));
        let ordinary = PointMove::new(&points, 2, span, Axis::Both, 1024);
        assert_eq!((ordinary.left, ordinary.right), (201, 300));
        // A Shift gesture resolving vertically edits only the grabbed level.
        let mut line = points.map(|(t, u, _)| (t, u));
        m.preview(&mut line, 300, 0.5);
        assert_eq!(line[1..4], [(200, 0.25), (300, 0.5), (301, 0.125)]);
    }

    #[test]
    fn group_motion_respects_one_sample_steps_and_session_edges_without_jumping() {
        use super::{PointMove, rulers::points::Axis};
        let points = [(199, 0., 0.), (200, 0., 0.), (201, 1., 1.), (202, 1., 1.)];
        let pinned = PointMove::new(&points, 1, Some((200, 202)), Axis::Time, 500);
        assert_eq!((pinned.left, pinned.right), (200, 200));
        assert!(pinned.time_command(200).is_none());
        let all = PointMove::new(&points, 2, Some((0, 500)), Axis::Time, 500);
        assert_eq!((all.left, all.right), (2, 499));
        for at in [all.left, all.right] {
            let mut line = points.map(|(t, u, _)| (t, u));
            all.preview(&mut line, at, 1.);
            assert_eq!(line, [(at - 2, 0.), (at - 1, 0.), (at, 1.), (at + 1, 1.)]);
        }
    }

    #[test]
    fn lifted_preview_preserves_neighbours_and_stops_at_session_end() {
        let mut lane = super::PluginLane {
            play: true,
            step: false,
            beats: false,
            points: vec![(0, 0., 0.), (128, 0.5, 0.), (256, 1., 0.), (512, 0., 0.)],
        };
        // Both guards interpolate the untouched curve, before adding delta.
        let visible = super::lift_range(&lane, (128, 256), 0.25, 0., false, 512);
        assert_eq!(
            visible,
            [
                (0, 0.),
                (64, 0.25),
                (128, 0.75),
                (256, 1.),
                (320, 0.75),
                (512, 0.)
            ]
        );
        lane.step = true;
        let edge = super::lift_range(&lane, (32, 480), -0.25, 0., false, 512);
        assert_eq!(
            edge,
            [
                (0, 0.),
                (32, 0.),
                (128, 0.25),
                (256, 0.75),
                (480, 0.75),
                (512, 0.)
            ]
        );
        let close = super::lift_range(&lane, (160, 192), 0.1, 0., true, 512);
        assert_eq!(
            close,
            [
                (0, 0.),
                (128, 0.5),
                (160, 1.),
                (192, 1.),
                (256, 1.),
                (512, 0.)
            ]
        );
        let last = super::lift_range(&lane, (256, 512), -0.5, 0., false, 512);
        assert_eq!(last.last(), Some(&(512, 0.)));
        assert_eq!(lane.points[1].1, 0.5);
    }
    #[test]
    fn step_insertion_and_scaled_hits() {
        let mut points = vec![(0, 0.2), (100, 0.8)];
        super::hold(&mut points, 50, 0.6, 1.);
        assert_eq!(points, [(0, 0.2), (49, 0.2), (50, 0.6), (100, 0.8)]);
        super::hold(&mut points, 50, 0.4, 1.);
        assert_eq!(points[1..3], [(49, 0.2), (50, 0.4)]);
        super::hold(&mut points, 0, 0.1, 1.);
        assert_eq!(points[0], (0, 0.1));
        for h in [53., 190., 768.] {
            for u in [0., 0.25, 0.5, 1.] {
                assert!((unit(12., gpui::px(y(u, h) + 12.), 2., h) - u).abs() < 0.006);
            }
        }
    }
    #[test]
    fn fader_guards_interpolate_amplitude_before_mapping_to_the_slider() {
        let pair = [(0, 0.), (400, 1.)];
        for t in [86, 314] {
            let unit = super::gain_guard(&pair, t, 2.);
            assert!((super::clips::gain(unit) - t as f64 / 200.).abs() < 1e-12);
        }
        assert_eq!(super::gain_guard(&[], 64, 2.), super::clips::position(1.));
    }

    #[test]
    fn interpolation_and_native_pointer() {
        assert_eq!(eval(&[], 60, false, 0.4), 0.4);
        let points = [(75, 0.25), (175, 0.75)];
        assert_eq!(eval(&points, 60, false, 0.), 0.25);
        assert_eq!(eval(&points, 125, false, 0.), 0.5);
        assert_eq!(eval(&points, 125, true, 0.), 0.25);
        assert_eq!(eval(&points, 175, true, 0.), 0.75);
        assert_eq!(eval(&points, 80000, false, 0.), 0.75);
        let value = unit(360.5, gpui::px(401.), 2., super::H);
        assert!((value * 60. - 60. + 46.89320373535).abs() < 0.00001);
        assert_eq!(y(value, super::H), 40.5);
    }
}
