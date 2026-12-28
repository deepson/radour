// SPDX-License-Identifier: GPL-3.0-or-later
//! METER-01. Companion to gtk2_ardour/meterbridge.cc and meter_strip.cc
//! at Ardour 22ed8656c2533e325322ff11831448e5123e0d4b. One shared snapshot,
//! no subscriptions to audio ports or extra polling of PeakMeter.
use super::*;
use auxiliary::Chrome;

struct GainDrag {
    id: String,
    rev: u64,
    y: Pixels,
    max: f64,
    db: f64,
    fine: bool,
    moved: bool,
    value: f64,
}
fn opts(s: &State) -> Option<&daw_control::engine::BridgeOptions> {
    s.music.properties.as_ref()?.meterbridge.as_ref()
}
fn gain(db: f64, max: f64) -> f64 {
    if db <= -80. {
        0.
    } else {
        10f64.powf(db / 20.).min(max)
    }
}
fn set_gain(id: &str, x: f64) -> Action {
    Action::Console(json!({"op":"console.gain","route":id,"value":x}))
}
impl Bridge {
    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take()
            && drag.moved
        {
            self.with_live(cx, |v| v.cancel_level());
        }
        cx.notify();
    }
    fn motion(&mut self, cx: &mut Context<Self>, y: Pixels, finish: bool) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        let dy = f64::from(f32::from(drag.y - y));
        if drag.moved || dy.abs() >= 1. {
            drag.value = gain(drag.db + dy * if drag.fine { 0.02 } else { 0.38 }, drag.max);
            drag.moved = true;
            let mut ok = false;
            self.with_live(cx, |v| {
                if v.check_mixer_revision(Some(drag.rev)) && v.fader_pass().is_none() {
                    v.audition(set_gain(&drag.id, drag.value), finish);
                    ok = true;
                } else {
                    v.cancel_level()
                }
            });
            if !ok {
                return;
            }
        }
        if !finish {
            self.drag = Some(drag)
        }
        cx.notify();
    }
    fn dial(&self, ui: Chrome, cx: &Context<Self>, r: &Strip, rev: u64) -> Div {
        let id = r.id.clone();
        let scroll = id.clone();
        let x = self
            .drag
            .as_ref()
            .filter(|d| d.id == id)
            .map_or(r.gain, |d| d.value);
        let max = r.max;
        let db = (20. * x.log10()).max(-80.);
        let writable = r.writable;
        let fraction = daw_lab_core::ardour::gain_to_position((x * 2. / max).clamp(0., 2.)) as f32;
        let value = if x <= 0. {
            "−∞".into()
        } else {
            format!("{db:.1}").replace('.', ",")
        };
        pack()
            .h(px(23.))
            .w_full()
            .justify_between()
            .child(control_room::dial_face(21., fraction))
            .child(
                label(value, if writable { ui.text } else { ui.sub })
                    .truncate()
                    .text_size(px(10.))
                    .pr(px(1.)),
            )
            .when(writable, |b| b.cursor_pointer())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !writable {
                        return;
                    }
                    if e.click_count == 2 || e.modifiers.shift {
                        v.with_live(cx, |live| {
                            if live.check_mixer_revision(Some(rev)) {
                                live.send(set_gain(&id, 1.))
                            }
                        });
                    } else {
                        v.drag = Some(GainDrag {
                            id: id.clone(),
                            rev,
                            y: e.position.y,
                            max,
                            db,
                            fine: e.modifiers.control,
                            moved: false,
                            value: x,
                        });
                    }
                    cx.notify()
                }),
            )
            .on_scroll(cx.listener(move |v, e: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let dy = f32::from(e.delta.pixel_delta(px(28.)).y);
                if writable && dy != 0. && v.drag.is_none() {
                    let delta = if e.modifiers.control { 0.1 } else { 1. };
                    v.with_live(cx, |live| {
                        if live.check_mixer_revision(Some(rev)) {
                            live.send(set_gain(
                                &scroll,
                                gain(db + f64::from(dy.signum()) * delta, max),
                            ));
                        }
                    });
                }
            }))
    }
}
pub(super) struct Bridge {
    drag: Option<GainDrag>,
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    first: usize,
    picker: Option<String>,
}
impl auxiliary::Companion for Bridge {
    const TITLE: &'static str = "Radour · Панель индикаторов";
    const MIN: (f32, f32) = (268., 240.);
    fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
        &mut owner.meterbridge
    }
    fn initial(s: &State) -> (f32, f32) {
        ((s.music.console.len().clamp(4, 14) * 64 + 12) as f32, 356.)
    }
    fn deactivate(&mut self, cx: &mut Context<Self>) {
        self.cancel_drag(cx)
    }
    fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
        Self {
            owner,
            focus,
            first: 0,
            picker: None,
            drag: None,
        }
    }
}

#[derive(Copy, Clone)]
enum Hit {
    Select,
    Record,
    Monitor(u8),
    Mute,
    Solo,
    Reset(bool),
    Scale(usize),
}
impl Bridge {
    fn with_live(&self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Live)) {
        let _ = self.owner.update(cx, |v, cx| {
            if !v.failed && !v.closing {
                edit(v);
                cx.notify();
            }
        });
    }
    fn hit(&mut self, cx: &mut Context<Self>, id: &str, hit: Hit) {
        self.picker = None;
        self.with_live(cx,|v|{
            let Some(s)=v.state.as_ref()else{return};
            let Some(r)=s.music.console.iter().find(|r|r.id==id)else{return};
            match hit{
                Hit::Select=>v.choose(id),
                Hit::Reset(all)=>v.send(Action::Console(json!({"op":"console.meter_reset","route":id,"all":all}))),
                Hit::Scale(i)=>v.send(Action::Console(json!({"op":"console.meter_type","route":id,"type":meters::NAMES[i].0,"scope":"strip"}))),
                Hit::Monitor(bit)=>if r.monitor_writable{
                    v.send(Action::Console(json!({"op":"console.monitor","route":id,"choice":r.monitor ^ bit,"scope":"normal","routes":[]})));
                },
                Hit::Record=>{
                    v.toggle_member(id);
                }
                Hit::Mute|Hit::Solo=>{
                    let solo=matches!(hit,Hit::Solo);
                    if solo&&(r.master||r.safe){return;}
                    let active=if solo{r.solo}else{v.strip_muted(r)};
                    v.send(Action::Console(json!({"op":if solo{"console.solo"}else{"console.mute"},"route":id,"enabled":!active})));
                }
            }
        });
        cx.notify();
    }
    fn column(&self, cx: &Context<Self>, v: &Live, s: &State, r: &Strip, height: f32) -> Div {
        let ui = Chrome::from_live(v);
        let selected = v.selected == r.id;
        let armed = v.armed_for(&r.id);
        let tr = &s.snap.session.transport;
        let peak = if r.master {
            tr.master_peak_db
        } else {
            tr.analysis
                .as_ref()
                .and_then(|a| a.maxima.get(&r.id).copied().flatten())
        };
        let colored = if !ui.classic {
            if selected {
                ui.hot()
            } else if r.master {
                ui.dark
            } else {
                ui.base
            }
        } else if selected {
            0x473535
        } else if r.master {
            0x1b1b1b
        } else {
            0x343434
        };
        let press = |text: String, hit: Hit, fg: u32, bg: u32| {
            let id = r.id.clone();
            label(text, fg)
                .flex_1()
                .min_w_0()
                .truncate()
                .text_center()
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(ui.edge))
                .rounded(px(3.))
                .h(px(19.))
                .line_height(px(17.))
                .cursor_pointer()
                .hover(move |b| b.border_color(rgb(ui.accent)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let action = if matches!(hit, Hit::Reset(_)) {
                            Hit::Reset(e.modifiers.control && e.modifiers.shift)
                        } else {
                            hit
                        };
                        v.hit(cx, &id, action);
                    }),
                )
        };
        let mut switches = pack().w_full().h(px(19.));
        let options = opts(s);
        let switches_visible = options.is_none_or(|b| b.rec || b.mute || b.solo);
        let name_visible = options.is_none_or(|b| b.name);
        let monitor_visible = options.is_some_and(|b| b.monitor);
        let dial_visible = options.is_some_and(|b| b.fader);
        let mut monitors = pack().w_full().h(px(19.));
        if monitor_visible && !r.bus && !r.master {
            let state = tr
                .analysis
                .as_ref()
                .and_then(|a| a.monitoring.get(&r.id).copied())
                .unwrap_or(r.monitor_state);
            for (bit, title) in [(1, monitor_input_initial()), (2, crate::tr("Д"))] {
                let on = r.monitor & bit != 0;
                monitors = monitors.child(press(
                    title.into(),
                    Hit::Monitor(bit),
                    if on {
                        BLACK
                    } else if state & bit != 0 {
                        if ui.light() { 0x925000 } else { 0xf39a14 }
                    } else {
                        ui.text
                    },
                    if on { 0xd08312 } else { ui.button },
                ));
            }
        }
        if r.recordable && options.is_none_or(|b| b.rec) {
            switches = switches.child(press(
                "●".into(),
                Hit::Record,
                if armed { 0xffffff } else { ui.alert() },
                if armed { 0xb01e1a } else { ui.button },
            ));
        }
        if options.is_none_or(|b| b.mute) {
            switches = switches.child(press(
                crate::tr("М").into(),
                Hit::Mute,
                if v.strip_muted(r) { BLACK } else { ui.text },
                if v.strip_muted(r) {
                    0xd5cf18
                } else {
                    ui.button
                },
            ));
        }
        if !r.master && !r.safe && options.is_none_or(|b| b.solo) {
            switches = switches.child(press(
                crate::tr("С").into(),
                Hit::Solo,
                if r.solo { BLACK } else { ui.text },
                if r.solo { GREEN } else { ui.button },
            ));
        }
        let reserved = 83.
            + if name_visible { 21. } else { 0. }
            + if switches_visible { 21. } else { 0. }
            + if monitor_visible { 21. } else { 0. }
            + if dial_visible { 25. } else { 0. };
        let id = r.id.clone();
        let select = id.clone();
        let action = id.clone();
        stack()
            .w(px(64.))
            .flex_none()
            .h_full()
            .bg(rgb(colored))
            .border_1()
            .border_color(rgb(if selected { ui.accent } else { ui.edge }))
            .p(px(2.))
            .gap(px(2.))
            .child(
                pack().child(press(
                    peak.filter(|x| *x >= -99.)
                        .map_or_else(|| "−∞".into(), |x| format!("{x:.1}").replace('.', ",")),
                    Hit::Reset(false),
                    INK,
                    if v.views.current.metering.alarm(peak) {
                        0x992d21
                    } else {
                        BLACK
                    },
                )),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .py(px(4.))
                    .justify_center()
                    .when(ui.light(), |b| b.bg(rgb(0x212633)).rounded(px(3.)))
                    .child(v.meter_display(s, r, (height - reserved).max(40.)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, _, _, cx| {
                            v.picker = Some(id.clone());
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| v.hit(cx, &select, Hit::Select)),
                    ),
            )
            .when(dial_visible, |b| {
                b.child(self.dial(ui, cx, r, s.snap.version.revision))
            })
            .when(monitor_visible, |b| b.child(monitors))
            .when(switches_visible, |b| b.child(switches))
            .when(name_visible, |b| {
                b.child(
                    label(r.name.clone(), ui.text)
                        .w_full()
                        .text_center()
                        .text_size(px(10.))
                        .truncate()
                        .py(px(2.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(ui.hot())))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| v.hit(cx, &action, Hit::Select)),
                        ),
                )
            })
            .child(div().w_full().h(px(4.)).bg(rgb(Live::route_tint(s, r))))
    }
    fn contents(&mut self, cx: &Context<Self>, v: &Live, s: &State, w: &Window) -> Div {
        let ui = Chrome::from_live(v);
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        let options = opts(s);
        let master = s
            .music
            .console
            .iter()
            .find(|r| r.master && options.is_none_or(|b| b.master));
        let visible = || {
            s.music.console.iter().filter(|r| {
                !r.master
                    && !v.views.tracks.hidden(&r.id)
                    && options.is_none_or(|b| (!r.bus || b.busses) && (!r.midi_track || b.midi))
            })
        };
        let capacity = ((width - 10.) / 64.) as usize;
        let bank = capacity
            .saturating_sub(usize::from(master.is_some()))
            .max(1);
        let count = visible().count();
        let last = count.saturating_sub(bank);
        self.first = self.first.min(last);
        let mut columns = div().flex().flex_1().min_h_0().justify_center();
        for r in visible().skip(self.first).take(bank).chain(master) {
            columns = columns.child(self.column(cx, v, s, r, height));
        }
        let nav = |t: &str, action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            ui.control(t.to_owned(), false)
                .w(px(23.))
                .h(px(20.))
                .line_height(px(18.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, w, cx| {
                        cx.stop_propagation();
                        action(v, w, cx);
                        cx.notify();
                    }),
                )
        };
        let mut head = ui
            .bar(22.)
            .child(ui.title(crate::tr("Индикаторы")))
            .child(
                label(
                    clock(s.snap.session.transport.sample.max(0) as u64, s.model.rate),
                    ui.accent,
                )
                .px_1(),
            )
            .child(nav(
                if s.snap.session.transport.rolling {
                    "■"
                } else {
                    "▶"
                },
                |v, _, cx| v.with_live(cx, Live::toggle),
            ));
        if count > bank {
            head = head
                .child(nav("‹", |v, _, _| v.first = v.first.saturating_sub(1)))
                .child(nav("›", |v, _, _| v.first = v.first.saturating_add(1)));
        }
        let mut body = stack()
            .p(px(4.))
            .gap(px(3.))
            .size_full()
            .relative()
            .child(head.child(ui.close()))
            .child(columns)
            .child(
                pack()
                    .h(px(16.))
                    .child(
                        label(
                            if self.picker.is_some() {
                                crate::tr("Выберите шкалу")
                            } else {
                                crate::tr("ПКМ · шкала      Ctrl+Shift+щелчок · сброс пиков")
                            },
                            ui.sub,
                        )
                        .truncate()
                        .flex_1()
                        .text_size(px(10.)),
                    )
                    .child(
                        label("◢", ui.sub)
                            .w(px(18.))
                            .text_right()
                            .on_mouse_down(MouseButton::Left, |_, w, _| {
                                w.start_window_resize(ResizeEdge::BottomRight)
                            }),
                    ),
            );
        if let Some(id) = &self.picker
            && let Some(r) = s.music.console.iter().find(|r| r.id == *id)
        {
            let mut rows = stack()
                .w(px(214.))
                .bg(rgb(ui.panel))
                .border_1()
                .border_color(rgb(ui.edge))
                .p_1()
                .shadow_lg()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            for (i, (tag, name)) in meters::NAMES.iter().enumerate() {
                let name = crate::tr(name);
                let id = id.clone();
                rows = rows.child(
                    label(
                        format!("{}  {name}", if r.meter_type == *tag { "✓" } else { "   " }),
                        ui.text,
                    )
                    .text_size(px(11.))
                    .cursor_pointer()
                    .px_1()
                    .w_full()
                    .h(px(19.))
                    .line_height(px(19.))
                    .hover(move |b| b.bg(rgb(ui.hot())))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            v.hit(cx, &id, Hit::Scale(i));
                        }),
                    ),
                );
            }
            body = body.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, _, cx| {
                            v.picker = None;
                            cx.notify();
                        }),
                    )
                    .child(rows),
            );
        }
        body
    }
}
impl Render for Bridge {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = stack()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(0x212121))
            .text_size(px(11.))
            .text_color(rgb(INK))
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                v.motion(cx, e.position.y, false);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, e: &MouseUpEvent, _, cx| v.motion(cx, e.position.y, true)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| v.cancel_drag(cx)),
            )
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                if k.is_held {
                    return;
                }
                match k.keystroke.key.as_str() {
                    "escape" if v.drag.is_some() => v.cancel_drag(cx),
                    "escape" if v.picker.is_some() => v.picker = None,
                    "escape" => w.remove_window(),
                    "b" | "и" if k.keystroke.modifiers.alt => w.remove_window(),
                    "space" if v.picker.is_none() => v.with_live(cx, Live::toggle),
                    "right" => v.first = v.first.saturating_add(1),
                    "left" => v.first = v.first.saturating_sub(1),
                    _ => return,
                }
                cx.notify();
            }));
        if let Some(owner) = self.owner.upgrade() {
            let v = owner.read(cx);
            if let Some(s) = v.state.as_ref() {
                let ui = Chrome::from_live(v);
                body = body
                    .bg(rgb(ui.panel))
                    .text_color(rgb(ui.text))
                    .child(self.contents(cx, v, s, w));
            }
        }
        body
    }
}
