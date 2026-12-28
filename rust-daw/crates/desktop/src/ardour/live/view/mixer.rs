// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use daw_lab_core::ardour::gain_to_position;
use std::{cell::Cell, rc::Rc};

// Ordered by track input, never by the JACK server's discovery order.
pub(super) fn take_ports(r: &Strip) -> Option<Vec<&str>> {
    if !(2..=8).contains(&r.inputs) || r.external_in.len() != r.inputs as usize {
        return None;
    }
    (0..r.inputs)
        .map(|i| {
            r.external_in
                .iter()
                .find(|(n, _)| *n == i)
                .map(|(_, p)| p.as_str())
        })
        .collect()
}

pub(super) fn audio_port_name(name: &str) -> &str {
    let suffix = name.rsplit(':').next().unwrap_or(name);
    suffix.strip_prefix("capture_").unwrap_or(suffix)
}

fn port_effect_label(r: &Strip, input: bool) -> Option<String> {
    let mut effects = r.io_processors.iter().filter(|p| p.input == input);
    let point = effects.next()?;
    let count = effects.count() + 1;
    if count > 1 {
        let active = r
            .io_processors
            .iter()
            .filter(|p| p.input == input && p.connected)
            .count();
        return Some(format!("EQ · {active}/{count}"));
    }
    let endpoint = point
        .ports
        .first()
        .map(|name| audio_port_name(name))
        .unwrap_or(crate::tr("нет связи"));
    Some(format!("EQ {} · {endpoint}", point.channel + 1))
}

pub(super) fn color(r: &Strip) -> u32 {
    if r.color != 0 {
        r.color
    } else if r.bus {
        0x496777
    } else {
        0x916343
    }
}
fn db(g: f64) -> String {
    if g <= 0.000001 {
        "−∞".into()
    } else {
        format!("{:+.1}", 20. * g.log10())
    }
}
fn title(r: &Strip) -> String {
    if r.master {
        crate::tr("Мастер").into()
    } else {
        r.name.clone()
    }
}
fn slot_color(s: &Slot) -> u32 {
    match s.kind.as_str() {
        "fader" => 0x496486,
        "meter" => 0x316467,
        "send" if s.aux.as_ref().is_some_and(|a| a.target.starts_with("SC:")) => 0xad711c,
        "send" if s.aux.is_some() => 0x536743,
        "send" => 0xae7725,
        _ if s.name.starts_with("ACE ") => 0x753839,
        _ => 0x536743,
    }
}
fn slot_name(s: &Slot) -> String {
    if s.kind == "meter" {
        crate::tr("Индикатор").into()
    } else if s.kind == "fader" {
        "Fader".into()
    } else if s.aux.as_ref().is_some_and(|a| a.target.starts_with("SC:")) {
        format!(">SC {}", s.name)
    } else if let Some(pi) = &s.port_insert {
        if pi.returns < pi.width {
            crate::i18n::message(
                "! Возврат {}/{}",
                &[format_args!("{}", pi.returns), format_args!("{}", pi.width)],
            )
        } else if pi.sends < pi.width {
            crate::i18n::message(
                "! Посыл {}/{}",
                &[format_args!("{}", pi.sends), format_args!("{}", pi.width)],
            )
        } else {
            crate::i18n::message(
                "JACK ↔ {} · {} сэмп.",
                &[
                    format_args!("{}", pi.width),
                    format_args!("{}", pi.measured),
                ],
            )
        }
    } else if let Some(jack) = s.aux.as_ref().and_then(|a| a.jack.as_ref()) {
        let mark = if !jack.connected.is_empty() {
            "✓"
        } else if jack.remembered.is_empty() {
            "—"
        } else {
            "○"
        };
        format!("JACK {mark} {}", s.name)
    } else if s.soundfont_missing {
        crate::i18n::message("! Нет SF2 · {}", &[format_args!("{}", s.soundfont)])
    } else if !s.soundfont.is_empty() {
        format!("SF2 · {}", s.soundfont)
    } else if !s.alias.is_empty() {
        s.alias.clone()
    } else {
        s.name.clone()
    }
}
fn pill(text: impl Into<SharedString>, c: u32) -> Div {
    label(text, INK)
        .truncate()
        .flex_1()
        .min_w_0()
        .bg(shade(tint(c, 0xffffff, 92), tint(c, 0, 72)))
        .border_1()
        .border_color(rgb(0x141414))
        .rounded(px(4.))
        .text_center()
        .text_size(px(11.))
        .line_height(px(18.))
        .h(px(20.))
}
impl Live {
    fn strip_caption(&self, name: impl Into<SharedString>) -> Div {
        let c = self.colors();
        pill(name, 0x4a4949).when(self.cinema(), |b| {
            b.bg(rgb(c.button))
                .border_color(rgb(c.edge))
                .text_color(rgb(c.text))
        })
    }
}
pub(super) fn lamp(on: bool) -> Div {
    div()
        .size(px(9.))
        .flex_none()
        .rounded_full()
        .bg(rgb(if on { 0x44db4e } else { 0x5d5d5d }))
        .border_2()
        .border_color(rgb(0x101010))
}
impl Live {
    pub(super) fn selected_strip<'a>(&self, s: &'a State) -> Option<&'a Strip> {
        s.music
            .console
            .iter()
            .find(|r| r.id == self.selected)
            .or_else(|| s.music.console.first())
    }
    pub(super) fn monitor_button(
        cx: &Context<Self>,
        r: &Strip,
        state: u8,
        bit: u8,
        short: bool,
    ) -> Stateful<Div> {
        let route = r.id.clone();
        let patch = route.clone();
        let title = match (bit, short) {
            (1, true) => monitor_input_initial(),
            (1, false) => crate::tr("Вход"),
            (_, true) => crate::tr("Д"),
            _ => crate::tr("Диск"),
        };
        let explicit = r.monitor & bit != 0;
        let choice = r.monitor ^ bit;
        let writable = r.monitor_writable;
        field(title)
            .id(SharedString::from(format!("monitor-{route}-{bit}")))
            .h(px(20.)).px_0().w_full().text_size(px(11.)).cursor_pointer()
            .when(explicit,|b|b.bg(shade(0x865304,0xf49b00)).text_color(rgb(BLACK)))
            .when(!explicit && state & bit != 0,|b|b.border_2().border_color(rgb(0xe18b00)))
            .hover(|b|b.border_color(rgb(0xffbf4b)))
            .on_mouse_down(MouseButton::Left,cx.listener(move|v,e:&MouseDownEvent,w,cx|{
                cx.stop_propagation();
                v.focus.focus(w,cx);
                cx.notify();
                if !writable {v.status=crate::tr("Мониторинг этой дорожки защищён").into();return;}
                let mut ids=Vec::new();
                let scope=if (e.modifiers.control||e.modifiers.platform)&&e.modifiers.shift{"all"}
                    else if e.modifiers.shift{"inverse"}
                    else {
                        if v.selected_lane(&route)&&let Some(s)=v.state.as_ref(){
                            ids=v.marked_lanes().into_iter().filter(|id|s.music.console.iter().any(|r|!r.bus && r.id==*id)).collect();
                        }
                        if ids.len()>1{"selection"}else {ids.clear();"normal"}
                    };
                v.send(Action::Console(json!({"op":"console.monitor","route":route,"choice":choice,"scope":scope,"routes":ids})));
            }))
            .on_mouse_down(MouseButton::Right,cx.listener(move |v,e:&MouseDownEvent,_,cx|{
                cx.stop_propagation();
                v.pick(patchbay::Picker::Ports(patch.clone(),patchbay::Side::audio(true),0),e.position);
                v.send(Action::Ports);
                cx.notify();
            }))
    }
    pub(super) fn switch(
        &self,
        cx: &Context<Self>,
        r: &Strip,
        solo: bool,
        short: bool,
    ) -> Stateful<Div> {
        let id = r.id.clone();
        let on = if solo { r.solo } else { self.strip_muted(r) };
        let name = match (solo, short) {
            (true, true) => crate::tr("С"),
            (true, false) => crate::tr("Соло"),
            (false, true) => crate::tr("М"),
            _ => crate::tr("Молча"),
        };
        let locked = solo && r.safe;
        let tone = if solo { 0x65cf66 } else { 0xecd829 };
        let indirect = if solo {
            r.implicit_solo
        } else {
            r.implicit_mute
        };
        let mut button = field(name)
            .id(SharedString::from(format!(
                "{}-{id}-{short}",
                if solo { "solo" } else { "mute" }
            )))
            .h(px(21.))
            .px_0()
            .cursor_pointer()
            .text_size(px(if short { 12. } else { 11. }))
            .when(self.cinema(), |b| {
                b.bg(rgb(self.colors().button))
                    .text_color(rgb(self.colors().text))
                    .border_color(rgb(self.colors().edge))
            })
            .when(indirect && !on, |b| b.border_2().border_color(rgb(tone)))
            .when(on, |b| {
                b.bg(shade(tint(tone, 0, 75), tone)).text_color(rgb(BLACK))
            })
            .hover(move |b| {
                if indirect && !on {
                    b.border_color(rgb(tone))
                } else {
                    b.border_color(rgb(0x9ea5ae))
                }
            });
        for key in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            let route = id.clone();
            button=button.on_mouse_down(key,cx.listener(move |v,e:&MouseDownEvent,w,cx|{
                cx.stop_propagation();
                v.focus.focus(w,cx);
                cx.notify();
                if key==MouseButton::Right {
                    v.switch_menu(route.clone(),solo,e.position);
                    return;
                }
                if v.gesture.is_some(){return;}
                let ctrl=e.modifiers.control||e.modifiers.platform;
                let scope=if ctrl && e.modifiers.shift{"all"}
                    else if ctrl&&e.modifiers.alt&&solo{"exclusive"}
                    else if e.modifiers.shift{"inverse"}
                    else if v.selected_lane(&route)&&v.marked_lanes().len()>1{"selection"}
                    else{"normal"};
                if locked&&scope!="all"{
                    v.status=crate::tr("Соло заблокировано · снимите «Блок» на этой полосе").into();return;
                }
                let cmd=if scope=="normal"&&key==MouseButton::Left{
                    json!({"op":if solo{"console.solo"}else{"console.mute"},"route":route,"enabled":!on})
                }else{
                    let ids=if scope=="selection"{v.marked_lanes()}else{vec![]};
                    json!({"op":"console.switch","route":route,"control":if solo{"solo"}else{"mute"},
                        "enabled":scope=="exclusive"||!on,"scope":scope,"routes":ids})
                };
                if key==MouseButton::Middle {
                    v.audition(Action::Console(cmd),false);
                    if v.adjusting.is_some(){v.gesture=Some(Gesture::MixScene);}
                }else{v.send(Action::Console(cmd));}
            }));
        }
        button
    }
    pub(super) fn header_switches(&self, cx: &Context<Self>, r: &Strip) -> Div {
        pack()
            .child(self.switch(cx, r, false, true).w(px(21.)))
            .when(r.can_solo, |b| {
                b.child(self.switch(cx, r, true, true).w(px(21.)))
            })
            .when(!r.can_solo, |b| b.child(div().w(px(21.)).flex_none()))
    }
    fn displayed_gain(&self, r: &Strip) -> f64 {
        self.slide_gain(&r.id, None)
            .or_else(|| {
                self.state
                    .as_ref()?
                    .snap
                    .session
                    .transport
                    .analysis
                    .as_ref()?
                    .moving_faders
                    .get(&r.id)
                    .copied()
            })
            .unwrap_or(r.gain)
    }
    pub(super) fn level(&self, cx: &Context<Self>, r: &Strip) -> Div {
        let max = r.max;
        let g = self.displayed_gain(r);
        let c = self.colors();
        let modern = self.cinema();
        let pos = gain_to_position((g * 2. / max).clamp(0., 2.)) as f32;
        let unity = gain_to_position((2. / max).min(2.)) as f32;
        let bounds = Rc::new(Cell::new(mix_controls::Travel::default()));
        let read = bounds.clone();
        let bar = div()
            .flex_1()
            .min_w_0()
            .h(px(20.))
            .rounded(px(2.))
            .bg(shade(0x282828, 0x151515))
            .when(modern, |b| b.bg(rgb(c.base)))
            .border_1()
            .border_color(rgb(if modern { c.edge } else { BLACK }))
            .overflow_hidden()
            .cursor_col_resize()
            .relative()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let width = f32::from(b.size.width);
                        bounds.set(mix_controls::travel(b, w.scale_factor(), false));
                        for (start, dx, c) in [
                            (0., pos * width, if modern { c.hot() } else { 0x505050 }),
                            (unity * width, 1., 0x888888),
                            (
                                pos * width - 1.,
                                1.,
                                if modern { c.accent } else { 0xc8c8c8 },
                            ),
                        ] {
                            w.paint_quad(fill(
                                Bounds::new(
                                    b.origin + point(px(start), px(0.)),
                                    size(px(dx), b.size.height),
                                ),
                                rgb(c),
                            ));
                        }
                    },
                )
                .size_full(),
            )
            .child(
                label(format!("{} dB", db(g)), if modern { c.text } else { INK })
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .text_center()
                    .line_height(px(18.))
                    .text_size(px(11.)),
            );
        self.watch_gain(cx, r, None, read, bar)
    }
    fn fader(
        &self,
        cx: &Context<Self>,
        r: &Strip,
        gain: f64,
        cue: Option<&daw_control::engine::CueSend>,
    ) -> Div {
        let (max, ink) = cue.map_or((r.max, 0x616161), |f| (f.level.max, 0x3e81ab));
        let (read, bar) = Self::vertical_fader(gain, max, true, ink);
        self.watch_gain(cx, r, cue.map(|f| (f.id.as_str(), &f.level)), read, bar)
    }
    pub(super) fn vertical_fader(
        g: f64,
        max: f64,
        wide: bool,
        fill_color: u32,
    ) -> (Rc<Cell<mix_controls::Travel>>, Div) {
        let pos = gain_to_position((g * 2. / max).clamp(0., 2.)) as f32;
        let bounds = Rc::new(Cell::new(mix_controls::Travel::default()));
        let read = bounds.clone();
        let slider = canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let h = f32::from(b.size.height);
                let width = f32::from(b.size.width);
                bounds.set(mix_controls::travel(b, w.scale_factor(), true));
                let unity = (1. - gain_to_position((2. / max).min(2.)) as f32) * h;
                let y = ((1. - pos) * h).clamp(0., h);
                let mut draw = |y, l, fill_color| {
                    w.paint_quad(fill(
                        Bounds::new(b.origin + point(px(0.), px(y)), size(px(width), px(l))),
                        rgb(fill_color),
                    ))
                };
                draw(0., h, 0x191919);
                draw(y, h - y, fill_color);
                draw(unity, 1., 0x949494);
                if !wide {
                    draw((y - 2.).max(0.), 4., 0xbab9b8);
                    draw(y, 1., 0x212121);
                }
            },
        )
        .size_full();
        let bar = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(BLACK))
            .rounded(px(2.))
            .child(slider)
            .cursor_row_resize();
        (read, bar)
    }
    // Follow ProcessorEntry::PluginInlineDisplay::on_button_press_event
    // https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/processor_box.cc#L2042-L2069
    fn enter_insert(&mut self, route: &str, key: &str, mods: Modifiers) {
        let Some(slot) = self.inline_slot(route, key) else {
            return;
        };
        if slot.frozen {
            self.status =
                crate::tr("Эта вставка уже в звуке. Для редактирования разморозьте дорожку.")
                    .into();
            return;
        }
        if mods.shift && !self.views.current.lab_keys && slot.inline_display {
            self.change_inline(route, key, inline::Change::Display);
            return;
        }
        let native = !mods.shift && !mods.alt && self.preferred_window(slot);
        if native && self.native_editor(route, key, true).is_ok() {
            return;
        }
        if let Err(message) = self.open_panel(route, key, "") {
            self.status = message;
        }
    }
    fn interactive_graph(
        &self,
        cx: &Context<Self>,
        route: &Strip,
        slot: &Slot,
        tile: &super::super::Tile,
        width: f32,
    ) -> impl IntoElement + use<> {
        let id = route.id.clone();
        let key = slot.id.clone();
        let pick = id.clone();
        let menu = key.clone();
        div()
            .flex_none()
            .w_full()
            .h(px(width * tile.1))
            .id(SharedString::from(format!("inline-graph-{key}")))
            .cursor_pointer()
            .child(img(tile.0.clone()).size_full())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.choose(&pick);
                    v.pick(
                        patchbay::Picker::Slot(pick.clone(), menu.clone()),
                        e.position,
                    );
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |v, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                v.choose(&id);
                if e.click_count() == 2 {
                    v.enter_insert(&id, &key, e.modifiers());
                }
                cx.notify();
            }))
    }
    fn slot(&self, cx: &Context<Self>, r: &Strip, slot: &Slot) -> Div {
        let id = r.id.clone();
        let key = slot.id.clone();
        let active = slot.enabled && !slot.frozen;
        let fx = slot.kind == "fx";
        let aux = slot.aux.is_some();
        let c = slot_color(slot);
        let route = id.clone();
        let slot_id = key.clone();
        pack()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.choose(&route);
                    v.pick(
                        patchbay::Picker::Slot(route.clone(), slot_id.clone()),
                        e.position,
                    );
                    cx.notify()
                }),
            )
            .w_full()
            .h(px(17.))
            .px(px(2.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(if fx && (self.editor_visible(&r.id,&slot.id)||self.panel_visible(&r.id,&slot.id)){0x80c7f5}else{BLACK}))
            .bg(if active {
                shade(tint(c, 0xffffff, 93), tint(c, 0, 75))
            } else {
                shade(0x454545, 0x323232)
            })
            .when(self.cinema(),|b|b.bg(rgb(if active{tint(c,self.colors().panel,if self.colors().light(){24}else{42})}else{self.colors().button})))
            .child(lamp(active).when(!slot.frozen && (fx || aux), |d| {
                d.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        v.send(Action::Console(
                            json!({"op":if aux {"console.send_enable"} else {"console.enable"},"route":id,"slot":key,"enabled":!active}),
                        ));
                        cx.notify()
                    }),
                )
            }))
            .child(
                label(
                    format!("{}{}", if slot.frozen {"❄ "} else if active { "" } else { "× " }, slot_name(slot)),
                    if self.cinema(){self.colors().text}else{INK},
                )
                .truncate()
                .flex_1()
                .min_w_0()
                .text_size(px(9.8))
                .cursor_pointer()
                .id(SharedString::from(format!("insert-{}", slot.id)))
                .when(!r.frozen && (fx || aux || slot.port_insert.is_some() || slot.kind=="meter"), |b| {
                    b.on_drag(
                        patchbay::Insert::from_slot(&r.id, slot),
                        |item, _, _, cx| cx.new(|_| item.clone()),
                    )
                })
                .on_click(cx.listener({
                    let id = r.id.clone();
                    let key = slot.id.clone();
                    move |v, e: &ClickEvent, _, cx| {
                        v.choose(&id);
                        if e.click_count() == 2 {
                            if fx {
                                v.enter_insert(&id,&key,e.modifiers());
                            } else {
                                v.show_devices(true);
                            }
                        }
                        cx.notify()
                    }
                })),
            )
    }
    // Show non-standard links on the strip itself. The upper and lower
    // endpoints are the same instance-major pin indices as in the dialog.
    fn wiring(&self, cx: &Context<Self>, route: &Strip, slot: &Slot, input: bool) -> Div {
        let map = slot.pins.as_ref().unwrap();
        let route = route.id.clone();
        let id = slot.id.clone();
        let ns = if input {
            map.sinks.len()
        } else {
            map.sources.len()
        };
        let lanes = if input {
            slot.inputs as usize + map.sc.len()
        } else {
            slot.outputs as usize
        };
        let ports = ns * map.incoming.len();
        let at = |i: usize, n: usize| (i as f32 + 0.5) / n.max(1) as f32;
        let mut lines = vec![];
        for (i, ch) in (if input { &map.incoming } else { &map.outgoing })
            .iter()
            .flatten()
            .enumerate()
        {
            if let Some(ch) = ch {
                let key = input && *ch >= slot.inputs;
                let (x, y) = (at(*ch as usize, lanes), at(i, ports));
                lines.push((
                    if input { x } else { y },
                    if input { y } else { x },
                    if key { 0x4389b2 } else { 0x608431 },
                ));
            }
        }
        for (i, ch) in map.thru.iter().enumerate() {
            if let Some(ch) = ch {
                let x = if input {
                    at(*ch as usize, lanes)
                } else {
                    at(i, lanes)
                };
                lines.push((x, x, 0xc79949));
            }
        }
        div()
            .h(px(10.))
            .w_full()
            .flex_none()
            .cursor_pointer()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let width = f32::from(b.size.width);
                        for &(x, y, color) in &lines {
                            let mut p = PathBuilder::stroke(px(0.8));
                            let top = b.origin + point(px(width * x), px(0.5));
                            let base = b.origin + point(px(width * y), px(9.5));
                            p.move_to(top);
                            for i in 1..=12 {
                                let t = i as f32 / 12.;
                                p.line_to(
                                    b.origin
                                        + point(
                                            px(width * (x + (y - x) * t * t * (3. - 2. * t))),
                                            px(0.5 + 9. * t),
                                        ),
                                );
                            }
                            if let Ok(path) = p.build() {
                                w.paint_path(path, rgb(color));
                            }
                            for pt in [top, base] {
                                w.paint_quad(fill(
                                    Bounds::new(
                                        pt - point(px(1.5), px(0.6)),
                                        size(px(3.), px(1.2)),
                                    ),
                                    rgb(color),
                                ));
                            }
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.open_pins(&route, &id);
                    cx.notify();
                }),
            )
    }
    fn inserts(
        &self,
        cx: &Context<Self>,
        s: &State,
        r: &Strip,
        tall: bool,
        strip_width: f32,
    ) -> Stateful<Div> {
        let route = r.id.clone();
        let mut chain = stack()
            .id(SharedString::from(format!("chain-{}", r.id)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.choose(&route);
                    v.pick(patchbay::Picker::Plugins(route.clone(), false), e.position);
                    cx.notify()
                }),
            )
            .flex_1()
            .bg(rgb(BLACK))
            .overflow_y_scroll();
        for (i, slot) in r.slots.iter().enumerate() {
            let custom = tall
                && slot.pins.as_ref().is_some_and(|p| {
                    p.manual
                        || p.sidechain
                        || p.incoming.len() > 1
                        || p.thru.iter().any(Option::is_some)
                });
            let mut area = stack()
                .flex_none()
                .w_full()
                .when(custom, |a| a.child(self.wiring(cx, r, slot, true)))
                .child(self.slot(cx, r, slot));
            if slot.aux.is_some() {
                area = area.child(self.aux_level(cx, r, slot));
            }
            if slot.kind == "fx" && !slot.frozen {
                let controls = self.views.tracks.inline(&r.id, &slot.id);
                let show = tall && slot.enabled && controls.is_none_or(|c| c.display);
                if show {
                    area = self.displays.watch(area, r, slot);
                }
                if show && let Some(tile) = self.displays.get(s, &slot.id) {
                    area = area.child(self.interactive_graph(cx, r, slot, tile, strip_width - 6.));
                }
                if let Some(c) = controls {
                    for p in &slot.controls {
                        if c.ports.contains(&p.index) {
                            area = area.child(self.inline_bar(cx, &r.id, &slot.id, p));
                        }
                    }
                }
            }
            if slot.name.contains("Octet")
                && let Some(a) = &s.snap.session.transport.analysis
            {
                let mut pads = div()
                    .flex()
                    .gap(px(2.))
                    .items_end()
                    .px(px(3.))
                    .h(px(36.))
                    .flex_none();
                for &bar in &a.pads {
                    pads = pads.child(div().flex_1().bg(rgb(0x74ddaa)).h(px((bar as f32).max(1.))));
                }
                area = area.child(pads);
            }
            if custom {
                area = area.child(self.wiring(cx, r, slot, false));
            } else if tall
                && slot.outputs > 0
                && !r.slots.get(i + 1).is_some_and(|s| s.aux.is_some())
            {
                area = area.child(div().h(px(8.)).flex_none().child({
                    let pins = slot.outputs.min(32);
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, _| {
                            for n in 0..pins {
                                let x = (f32::from(b.size.width) * (n as f32 + 0.5) / pins as f32)
                                    .round();
                                for (y, width, h) in [(0., 3., 2.), (2., 1., 4.), (6., 3., 2.)] {
                                    w.paint_quad(fill(
                                        Bounds::new(
                                            b.origin + point(px(x - width / 2.), px(y)),
                                            size(px(width), px(h)),
                                        ),
                                        rgb(0x608431),
                                    ));
                                }
                            }
                        },
                    )
                    .size_full()
                }));
            }
            chain = chain.child(self.insert_target(cx, &r.id, &slot.id, area));
        }
        let route = r.id.clone();
        let add = route.clone();
        chain.child(
            self.insert_target(
                cx,
                &r.id,
                "end",
                div()
                    .flex_1()
                    .min_h(px(24.))
                    .cursor_pointer()
                    .group("add-insert")
                    .child(
                        label(crate::tr("＋  Плагин"), MUTED)
                            .pl_1()
                            .pt(px(3.))
                            .text_size(px(10.))
                            .opacity(0.65)
                            .group_hover("add-insert", |b| b.opacity(1.0))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    v.choose(&add);
                                    v.pick(
                                        patchbay::Picker::Plugins(add.clone(), false),
                                        e.position,
                                    );
                                    cx.notify()
                                }),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.choose(&route);
                            if e.click_count == 2 {
                                if v.views.current.lab_keys {
                                    v.pick(
                                        patchbay::Picker::Plugins(route.clone(), false),
                                        e.position,
                                    );
                                } else {
                                    v.choose_chain(route.clone(), true, String::new());
                                }
                            }
                            cx.notify()
                        }),
                    ),
            ),
        )
    }
    pub(super) fn strip(
        &self,
        cx: &Context<Self>,
        s: &State,
        r: &Strip,
        width: f32,
        h: f32,
        mixer: bool,
    ) -> Div {
        let tall = h >= 488.;
        let meter_h = (h * 0.30).max(146.) - if s.music.vcas.is_empty() { 10. } else { 8. };
        let large = h >= 640.;
        let medium = h >= 306.;
        let id = r.id.clone();
        let col = Self::route_tint(s, r);
        let selected = self.selected_lane(&id);
        let name = title(r);
        let input = if let Some(label) = port_effect_label(r, true) {
            label
        } else if r.inputs == 0 && r.midi_inputs > 0 && r.input.is_empty() {
            format!("MIDI × {}", r.midi_inputs)
        } else if let Some(ports) = take_ports(r) {
            if ports.len() == 2 {
                format!(
                    "{} / {}",
                    audio_port_name(ports[0]),
                    audio_port_name(ports[1])
                )
            } else {
                crate::i18n::message("Входы 1–{}", &[format_args!("{}", ports.len())])
            }
        } else if r.input.is_empty() {
            crate::i18n::message("Вход  × {}", &[format_args!("{}", r.inputs)])
        } else {
            r.input.clone()
        };
        let output = if let Some(label) = port_effect_label(r, false) {
            label
        } else if r.master {
            "L / R".into()
        } else if r.output.is_empty() && r.outputs == 0 && r.midi_outputs > 0 {
            format!("MIDI × {}", r.midi_outputs)
        } else if r.output.is_empty() {
            crate::i18n::message("Вых. × {}", &[format_args!("{}", r.outputs)])
        } else if r.name == "Octet" && r.outputs == 16 {
            crate::tr("8 × стерео").into()
        } else {
            r.output.clone()
        };
        let cue = if mixer {
            self.foldback.active(s).and_then(|id| foldback::link(r, id))
        } else {
            None
        };
        let gain = cue.map_or_else(
            || self.displayed_gain(r),
            |f| self.slide_gain(&r.id, Some(&f.id)).unwrap_or(f.level.gain),
        );
        let narrow = width < 100.;
        // The master readout follows the current meter including decay.
        // Clipping and reset still refer to the engine's retained maxima.
        let transport = &s.snap.session.transport;
        let peak = if r.master {
            transport.master_peak_db
        } else {
            transport
                .analysis
                .as_ref()
                .and_then(|a| a.maxima.get(&id))
                .copied()
                .flatten()
        }
        .filter(|v| *v > -90.);
        let reset_route = r.id.clone();
        let meter_route = r.id.clone();
        let mut band = pack()
            .gap(px(1.))
            .h(px(if medium { 18. } else { 5. }))
            .px(px(1.));
        let controls = mixer && medium && !r.master && !r.foldback;
        if controls {
            let key = r.id.clone();
            band = band.child(
                icon_btn(
                    cx,
                    SharedString::from(format!("width-{key}")),
                    Icon::Strip,
                    crate::tr("Изменить ширину полосы"),
                    narrow,
                    move |v| v.channel_view(&key, |l| l.narrow = !l.narrow),
                )
                .w(px(17.))
                .h(px(17.))
                .px_0(),
            );
        }
        let shade_key = r.id.clone();
        band = band.child(
            div()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        if e.click_count == 2 {
                            v.open_strip_info(&shade_key, e.position, true);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }),
                )
                .flex_1()
                .h_full()
                .rounded(px(3.))
                .bg(shade(tint(col, 0xffffff, 83), tint(col, 0, 62))),
        );
        if controls {
            let key = r.id.clone();
            band = band.child(
                self.panel_tool(
                    cx,
                    SharedString::from(format!("hide-{key}")),
                    "×",
                    false,
                    move |v, _, _| v.channel_view(&key, |l| l.visible = false),
                )
                .w(px(17.))
                .h(px(17.))
                .px_0(),
            );
        }
        if r.foldback && medium {
            band = self.fold_band(cx, s, r, col);
        }
        let rename = r.id.clone();
        let context = r.id.clone();
        let mut upper = stack()
            .flex_none()
            .gap(px(1.))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.select_header(&id, e);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.track_popup(&context, e.position);
                    cx.notify()
                }),
            )
            .child(band)
            .child(pack().child(self.strip_caption(name).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    if e.click_count == 2 {
                        v.rename_route(&rename, e.position);
                        cx.notify()
                    }
                }),
            )));
        if r.foldback && medium {
            upper = upper.child(self.fold_button(cx, s, r));
        } else if tall {
            upper = upper.child(self.strip_input(cx, r, self.strip_caption(input)));
        }
        if large {
            let count = r.polarity.len();
            if count == 0 {
                if r.inputs > 0 || r.midi_inputs == 0 {
                    upper = upper.child(
                        pack().child(self.strip_caption(format!("{}  →  {}", r.inputs, r.outputs))),
                    );
                }
            } else {
                let mut polarity = pack().w_full().h(px(20.));
                for (ch, &on) in r.polarity.iter().enumerate() {
                    let route = r.id.clone();
                    let key = SharedString::from(format!("polarity-{route}-{ch}"));
                    polarity=polarity.child(self.panel_tool(cx,key,if count==1{"Ø".into()}else{format!("Ø{}",ch+1)},on,
                         move|v,_,_|v.send(Action::Console(json!({"op":"console.polarity","route":route,"channel":ch,"enabled":!on}))))
                         .px_0().h(px(20.)).text_size(px(10.)).min_w(px(22.)).flex_1());
                }
                upper = upper.child(
                    div()
                        .flex_none()
                        .id(SharedString::from(format!("channels-{}", r.id)))
                        .overflow_x_scroll()
                        .child(polarity),
                );
            }
        }
        let mut mute = pack().child(self.switch(cx, r, false, narrow).flex_1());
        if r.can_solo {
            mute = mute.child(self.switch(cx, r, true, narrow).flex_1());
        }
        if let Some(send) = cue {
            let toggle = json!({"op":"console.send_enable","route":r.id,"slot":send.id,"enabled":!send.enabled});
            mute = pack().child(
                self.panel_tool(
                    cx,
                    SharedString::from(format!("cue-mute-{}", send.id)),
                    if send.enabled {
                        crate::tr("Посыл")
                    } else {
                        crate::tr("Выкл.")
                    },
                    send.enabled,
                    move |v, _, _| v.send(Action::Console(toggle.clone())),
                )
                .flex_1()
                .px_0(),
            );
        }
        let mut lower = stack().flex_none().gap(px(2.));
        if let Some(send) = cue.filter(|_| medium) {
            lower = lower.child(self.cue_pan_strip(cx, r, send, false));
        } else if medium && r.outputs > 0 {
            if r.pan.is_some() {
                lower = lower.child(self.pan_strip(cx, r, tall));
            } else {
                lower = lower.child(
                    field(if r.outputs > 2 {
                        crate::tr("Многоканал")
                    } else if r.outputs == 1 {
                        crate::tr("Моно")
                    } else {
                        crate::tr("Стерео")
                    })
                    .h(px(if tall { 34. } else { 20. })),
                );
            }
        }
        if large && !r.master && !r.foldback && cue.is_none() {
            let route = r.id.clone();
            let state = s
                .snap
                .session
                .transport
                .analysis
                .as_ref()
                .and_then(|a| a.monitoring.get(&route))
                .copied()
                .unwrap_or(r.monitor_state);
            let block = pack()
                .h(px(41.))
                .flex_none()
                .when(!r.bus, |b| {
                    b.child(self.arm_button(cx, r, true).when(narrow, |b| b.w(px(24.))))
                        .child(
                            stack()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.))
                                .child(Self::monitor_button(cx, r, state, 1, narrow))
                                .child(Self::monitor_button(cx, r, state, 2, narrow)),
                        )
                })
                .when(r.bus, |b| {
                    b.child(
                        stack()
                            .flex_1()
                            .min_w_0()
                            .child(
                                self.panel_tool(
                                    cx,
                                    SharedString::from(format!("take-port-{route}")),
                                    crate::tr("Входы"),
                                    false,
                                    move |v, _, _| {
                                        let at = v.pointer.unwrap_or(point(px(260.), px(190.)));
                                        v.pick(
                                            patchbay::Picker::Ports(
                                                route.clone(),
                                                patchbay::Side::audio(true),
                                                0,
                                            ),
                                            at,
                                        );
                                        v.send(Action::Ports);
                                    },
                                )
                                .w_full()
                                .h(px(20.)),
                            )
                            .child(
                                label(crate::tr("Шина"), MUTED)
                                    .text_center()
                                    .text_size(px(11.))
                                    .w_full()
                                    .h(px(20.))
                                    .bg(rgb(0x292929)),
                            ),
                    )
                });
            lower = lower.child(block);
        }
        if tall && r.master {
            lower = lower.child(self.master_output(cx, s, narrow));
        }
        if tall && r.can_solo && cue.is_none() {
            let mut guards = pack();
            for (op, title, on) in [
                (
                    "console.isolate",
                    if narrow {
                        crate::tr("И")
                    } else {
                        crate::tr("Изо.")
                    },
                    r.isolate,
                ),
                (
                    "console.safe",
                    if narrow {
                        crate::tr("Б")
                    } else {
                        crate::tr("Блок")
                    },
                    r.safe,
                ),
            ] {
                let route = r.id.clone();
                guards = guards.child(
                    self.panel_tool(
                        cx,
                        SharedString::from(format!("{op}-{route}")),
                        title,
                        false,
                        move |v, _, _| {
                            v.send(Action::Console(
                                json!({"op":op,"route":route,"enabled":!on}),
                            ));
                        },
                    )
                    .flex_1()
                    .text_size(px(10.5))
                    .px_0()
                    .gap(px(4.))
                    .child(lamp(on)),
                );
            }
            lower = lower.child(guards);
        }
        lower = lower
            .child(mute)
            .child(
                pack().h(px(16.)).child(if let Some(send)=cue{self.cue_reading(cx,r,send,gain)}else{self.gain_entry(cx, r, gain)}).child(
                    label(
                        peak.map_or_else(|| "−∞".into(), |x| format!("{x:.1}").replace('.',",")),
                        if self.views.current.metering.alarm(peak) {0xffffff} else {MUTED},
                    )
                    .text_center()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left,cx.listener(move|v,e:&MouseDownEvent,_,cx|{
                        cx.stop_propagation();
                        v.send(Action::Console(json!({"op":"console.meter_reset","route":reset_route,"all":e.modifiers.control && e.modifiers.shift})));
                        cx.notify();
                    }))
                    .bg(rgb(if self.views.current.metering.alarm(peak){0x9a2424}else{BLACK}))
                    .flex_1(),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(7.))
                    .px(px(if narrow { 4. } else { 12. }))
                    .when(tall, |d| d.pt(px(2.5)))
                    .h(px(if tall {
                        meter_h
                    } else if medium {
                        84.
                    } else {
                        (h - 118.).clamp(32., 74.)
                    }))
                    .child(self.fader(cx, r, gain,cue))
                    .child(self.meter(cx, s, r, if tall && !narrow {meter_h-4.5}else{0.})),
            );
        if !s.music.vcas.is_empty() && medium {
            lower = lower.child(if r.master {
                div().h(px(18.)).flex_none()
            } else {
                self.vca_badge(cx, s, &r.id)
            });
        }
        if tall {
            let tag = match r.meter_point.as_str() {
                "input" => "In",
                "pre" => "Pre",
                "post" => "Post",
                "output" => "Out",
                "custom" => "Cust",
                _ => "—",
            };
            lower = lower.child(
                pack()
                    .h(px(12.))
                    .mt(px(-4.))
                    .child(if let Some(send) = cue {
                        label(
                            if send.post {
                                crate::tr("После")
                            } else {
                                crate::tr("До")
                            },
                            0x9bd3f4,
                        )
                        .text_size(px(9.))
                        .flex_1()
                    } else {
                        self.fader_badge(cx, &r.id, narrow)
                    })
                    .child(
                        label(tag, INK)
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .flex_1()
                            .h_full()
                            .text_center()
                            .bg(rgb(0x282828))
                            .cursor_pointer()
                            .hover(|b| b.bg(rgb(0x51637a)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    v.choose(&meter_route);
                                    v.pick(
                                        patchbay::Picker::Meter(
                                            meter_route.clone(),
                                            e.modifiers.control && e.modifiers.shift,
                                            false,
                                        ),
                                        e.position,
                                    );
                                    cx.notify();
                                }),
                            ),
                    ),
            );
        }
        if medium {
            lower = lower.child(pack().child(self.port_button(
                cx,
                &r.id,
                false,
                self.strip_caption(output),
            )));
        }
        if tall {
            let key = r.id.clone();
            let note = key.clone();
            let button = self
                .panel_tool(
                    cx,
                    SharedString::from(format!("fx-{key}")),
                    "FX",
                    selected && self.views.current.devices,
                    move |v, _, _| {
                        let same = v.selected == key;
                        v.choose(&key);
                        v.show_devices(!same || !v.views.current.devices)
                    },
                )
                .px_0();
            lower = lower.child(pack().child(button.when(!narrow, |b| b.w(px(23.)))).when(
                !narrow,
                |b| {
                    b.child(
                        self.panel_tool(
                            cx,
                            SharedString::from(format!("note-{note}")),
                            if r.outputs > 0 {
                                crate::tr("Заметка")
                            } else {
                                crate::tr("Комментарии")
                            },
                            !r.comment.is_empty(),
                            move |v, w, _| v.open_strip_info(&note, w.mouse_position(), false),
                        )
                        .px_0()
                        .flex_1()
                        .text_size(px(10.)),
                    )
                    .when(r.outputs > 0, |b| b.child(self.spectrum_button(cx, r)))
                },
            ));
        }
        stack()
            .w(px(width))
            .h_full()
            .flex_none()
            .px(px(1.))
            .py(px(1.))
            .gap(px(2.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(if self.cinema() {
                if selected {
                    self.colors().accent
                } else {
                    self.colors().edge
                }
            } else if selected {
                0xc34a44
            } else {
                0x171717
            }))
            .bg(rgb(if self.cinema() {
                if r.master {
                    self.colors().panel
                } else {
                    self.colors().raised
                }
            } else if r.master {
                0x20262b
            } else {
                0x383838
            }))
            .child(upper)
            .child(if r.foldback {
                self.fold_rows(cx, s, r).into_any_element()
            } else {
                self.inserts(cx, s, r, tall, width).into_any_element()
            })
            .child(lower)
            .when(!r.active, |b| {
                let id = r.id.clone();
                b.relative().child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(rgba(0x27272787))
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.choose(&id);
                                cx.notify()
                            }),
                        )
                        .on_mouse_down(MouseButton::Right, {
                            let key = r.id.clone();
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                v.track_popup(&key, e.position);
                                cx.notify()
                            })
                        }),
                )
            })
    }
    pub(super) fn mixer(&self, cx: &Context<Self>, s: &State, p: Layout, h: f32) -> Div {
        let grouped = p.page == Page::Mixer && p.routes && p.list >= 204;
        let mut main = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(rgb(if self.cinema() {
                self.colors().base
            } else {
                BAR
            }));
        if p.routes {
            let mut routes = stack()
                .w(px(p.list as f32))
                .flex_none()
                .h_full()
                .bg(rgb(if self.cinema() {
                    self.colors().panel
                } else {
                    BLACK
                }))
                .border_r_1()
                .border_color(rgb(0x535353))
                .when(grouped && !self.cinema(), |b| {
                    b.child(self.toolbar(cx, s, p, self.dimensions.0).flex_none())
                })
                .when(self.cinema(), |b| {
                    b.child(
                        pack()
                            .h(px(if grouped { 41. } else { 22. }))
                            .px_2()
                            .child(
                                label(crate::tr("Каналы"), self.colors().text)
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(label(
                                format!(
                                    "  {}",
                                    s.music
                                        .console
                                        .iter()
                                        .filter(|r| !r.master && !r.foldback)
                                        .count()
                                ),
                                self.colors().sub,
                            )),
                    )
                })
                .when(!self.cinema(), |b| {
                    b.child(
                        pack()
                            .child(self.strip_caption(crate::tr("Показать")))
                            .child(self.strip_caption(crate::tr("Каналы"))),
                    )
                });
            let mut list = stack().flex_1().id("mixer-routes").overflow_y_scroll();
            for (i, r) in s
                .music
                .console
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.master && !r.foldback)
            {
                let show = !self.views.tracks.hidden(&r.id);
                let id = r.id.clone();
                let key = id.clone();
                let popup = id.clone();
                let name = id.clone();
                let body = pack()
                    .h(px(18.5))
                    .flex_none()
                    .px(px(11.))
                    .bg(rgb(if self.cinema() {
                        if self.selected_lane(&id) {
                            self.colors().hot()
                        } else {
                            self.colors().panel
                        }
                    } else if self.selected_lane(&id) {
                        0x423536
                    } else {
                        BLACK
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.track_popup(&popup, e.position);
                            cx.notify()
                        }),
                    )
                    .child(
                        self.panel_tool(
                            cx,
                            ("toggle-channel", i),
                            if show { "☑" } else { "□" },
                            false,
                            move |v, _, _| {
                                v.channel_view(&id, |l| l.visible = !show);
                            },
                        )
                        .bg(rgb(if self.cinema() {
                            self.colors().panel
                        } else {
                            BLACK
                        }))
                        .border_0()
                        .h(px(18.))
                        .w(px(30.)),
                    )
                    .child(div().size(px(8.)).bg(rgb(color(r))))
                    .child(
                        label(
                            r.name.clone(),
                            if self.cinema() {
                                self.colors().text
                            } else {
                                INK
                            },
                        )
                        .id(("order-strip", i))
                        .flex_1()
                        .truncate()
                        .cursor_pointer()
                        .on_drag(order::Moving::from_strip(r), |item, _, _, cx| {
                            cx.new(|_| item.clone())
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                if !v.selected_lane(&key)
                                    || e.modifiers.shift
                                    || e.modifiers.control
                                    || e.modifiers.platform
                                {
                                    v.select_header(&key, e);
                                }
                                if e.click_count == 2 {
                                    v.rename_route(&key, e.position);
                                }
                                cx.notify()
                            }),
                        )
                        .on_click(cx.listener(
                            move |v, e: &ClickEvent, _, cx| {
                                if let ClickEvent::Mouse(MouseClickEvent { down: mouse, .. }) = e
                                    && !mouse.modifiers.shift
                                    && !mouse.modifiers.control
                                    && !mouse.modifiers.platform
                                    && v.marked_lanes().len() > 1
                                {
                                    v.select_header(&name, mouse);
                                    cx.notify()
                                }
                            },
                        )),
                    );
                list = list.child(Self::drop_rows(cx, body, r));
            }
            routes = routes.child(list).child(self.panel_tool(
                cx,
                "all",
                crate::tr("Показать все"),
                false,
                |v, _, _| v.reveal_all(),
            ));
            if !s.music.scenes.is_empty() {
                let mut scenes = pack().h(px(29.)).child(label(
                    crate::tr("Сцены"),
                    if self.cinema() {
                        self.colors().sub
                    } else {
                        MUTED
                    },
                ));
                for &n in s.music.scenes.iter().take(6) {
                    scenes = scenes.child(self.panel_tool(
                        cx,
                        ("play-row", n as usize),
                        format!("▶ {}", n + 1),
                        false,
                        move |v, _, _| v.send(Action::Scene(n)),
                    ));
                }
                routes = routes.child(scenes);
            }
            if h > 565. && p.list >= 142 {
                routes = routes.child(self.favorites(cx));
            }
            if h > 215. && !s.music.mixes.is_empty() {
                routes = routes.child(self.mixer_memory(cx, s, h < 615. || p.list < 142));
            }
            main = main.child(routes).child(self.divider(cx, Edge::List));
        }
        let mut strips = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .id("mixer-strips")
            .overflow_x_scroll();
        let target = self.foldback.active(s);
        let rows: Vec<_> = s
            .music
            .console
            .iter()
            .filter(|r| {
                !r.master
                    && !r.foldback
                    && !self.views.tracks.hidden(&r.id)
                    && target.is_none_or(|id| foldback::link(r, id).is_some())
            })
            .collect();
        let size_for = |r: &Strip| {
            if self.views.tracks.narrow(&r.id) {
                72.
            } else {
                p.width as f32
            }
        };
        let membership: std::collections::HashMap<_, _> = s
            .music
            .groups
            .iter()
            .flat_map(|g| g.tracks.iter().map(move |id| (id, g)))
            .collect();
        let mut i = 0;
        while i < rows.len() {
            let r = rows[i];
            let linked = membership.get(&r.id).copied();
            let mut j = i + 1;
            if grouped && linked.is_some() {
                while j < rows.len() && membership.get(&rows[j].id).copied() == linked {
                    j += 1;
                }
            }
            if grouped {
                let w = rows[i..j].iter().map(|r| size_for(r)).sum::<f32>();
                let content = row().gap_0().w_full().h(px(h)).flex_none().children(
                    rows[i..j]
                        .iter()
                        .map(|r| self.strip(cx, s, r, size_for(r), h, true)),
                );
                strips = strips.child(
                    stack()
                        .w(px(w))
                        .flex_none()
                        .child(self.group_tab(cx, i, r, linked))
                        .child(content),
                );
            } else {
                strips = strips.child(self.strip(cx, s, r, size_for(r), h, true));
            }
            i = j;
        }
        for vca in s.music.vcas.iter().filter(|_| target.is_none()) {
            let column = self.vca_strip(cx, s, vca, h);
            strips = strips.child(if grouped {
                stack()
                    .w(px(51.))
                    .flex_none()
                    .pt(px(21.))
                    .bg(rgb(BLACK))
                    .child(column)
            } else {
                column
            });
        }
        let blank = stack()
            .h_full()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .when(self.cinema(), |b| {
                b.child(
                    label("+", self.colors().dim)
                        .text_size(px(55.))
                        .line_height(px(51.)),
                )
                .child(
                    label(crate::tr("Двойной щелчок"), self.colors().sub)
                        .truncate()
                        .max_w_full(),
                )
                .child(
                    label(crate::tr("Дорожка, шина или VCA"), self.colors().sub)
                        .truncate()
                        .max_w_full(),
                )
            })
            .when(!self.cinema(), |b| {
                b.child(label("+", 0x5b5b5b).text_size(px(82.)).line_height(px(71.)))
                    .child(
                        label(crate::tr("Двойной щелчок или правая кнопка мыши"), 0x999999)
                            .whitespace_nowrap(),
                    )
                    .child(
                        label(crate::tr("добавят дорожку, шину или VCA"), 0x999999)
                            .whitespace_nowrap(),
                    )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    if e.click_count == 2 {
                        cx.stop_propagation();
                        v.add_channels(Some(e.position));
                        cx.notify()
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.add_channels(Some(e.position));
                    cx.notify()
                }),
            );
        main = main.child(strips.child(blank));
        if let Some(bus) = self.foldback.dock(s) {
            let width = (p.width as f32).max(124.);
            let strip = self.strip(cx, s, bus, width, h, true);
            main = main.child(if grouped {
                stack()
                    .w(px(width))
                    .flex_none()
                    .pt(px(21.))
                    .bg(rgb(BLACK))
                    .child(strip)
            } else {
                strip
            });
        }
        if let Some(master) = s.music.console.iter().find(|r| r.master) {
            let strip = self.strip(cx, s, master, p.width as f32, h, true);
            main = main.child(if grouped {
                stack()
                    .w(px(p.width as f32))
                    .flex_none()
                    .pt(px(21.))
                    .bg(rgb(BLACK))
                    .child(strip)
            } else {
                strip
            });
        }
        if let Some(room) = &s.music.room {
            main = main.child(self.room_strip(cx, s, room, h));
        }
        main
    }
}
// Keep the headers and pin controls legible. Only inline editors can
// give up width. The row still scrolls when even the minimum will not fit.
const MIN_EDITOR: f32 = 315.;
fn chain_widths(cards: &mut [(f32, bool)], room: f32) {
    let extra: f32 = cards
        .iter()
        .filter(|(_, inside)| *inside)
        .map(|(width, _)| (width - MIN_EDITOR).max(0.))
        .sum();
    let used: f32 = cards.iter().map(|(width, _)| *width).sum();
    if extra <= 0. || used <= room {
        return;
    }
    let reduce = ((used - room) / extra).min(1.);
    for (width, inside) in cards {
        if *inside {
            *width = (*width - reduce * (*width - MIN_EDITOR).max(0.)).floor();
        }
    }
}

impl Live {
    pub(super) fn devices(
        &self,
        cx: &Context<Self>,
        s: &State,
        height: f32,
        available: f32,
    ) -> Div {
        let Some(r) = self.selected_strip(s) else {
            return div();
        };
        let modern = self.cinema();
        let colors = self.colors();
        let fg = if modern { colors.text } else { INK };
        let secondary = if modern { colors.sub } else { MUTED };
        let mut cards = div()
            .flex()
            .flex_1()
            .min_w_0()
            .id("devices-row")
            .track_scroll(&self.host.scroll)
            .overflow_x_scroll()
            .gap(px(4.))
            .h_full()
            .bg(rgb(if self.cinema() {
                self.colors().dark
            } else {
                0x1b1b1b
            }));
        let fit = self.views.current.fit_chain;
        let mut widths: Vec<_> = r
            .slots
            .iter()
            .map(|slot| {
                if self.folded.contains(&slot.id) {
                    (125., false)
                } else if self.host.inline(&r.id, &slot.id) {
                    (self.host.width(&r.id, &slot.id, height), true)
                } else if slot.kind == "fx" {
                    (350., false)
                } else {
                    (170., false)
                }
            })
            .collect();
        if fit {
            // 150 px channel, outer padding, four px between each pair.
            chain_widths(&mut widths, available - 158. - 4. * r.slots.len() as f32);
        }
        for (i, slot) in r.slots.iter().enumerate() {
            let id = r.id.clone();
            let key = slot.id.clone();
            let folded = self.folded.contains(&key);
            let mut top = pack()
                .h(px(23.))
                .bg(rgb(if modern {
                    tint(colors.tracks[i % 9], colors.raised, 18)
                } else {
                    slot_color(slot)
                }))
                .child(self.panel_tool(
                    cx,
                    ("fold", i),
                    if folded { "›" } else { "⌄" },
                    false,
                    {
                        let key = key.clone();
                        move |v, _, _| {
                            if !v.folded.remove(&key) {
                                v.folded.insert(key.clone());
                            }
                        }
                    },
                ))
                .child(
                    label(slot_name(slot), fg)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(slot.kind == "fx", |b| {
                            b.cursor_move().on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let id = id.clone();
                                    let key = key.clone();
                                    move |v, e: &MouseDownEvent, _, cx| {
                                        if e.click_count == 2 {
                                            v.enter_insert(&id, &key, e.modifiers);
                                            cx.stop_propagation();
                                            cx.notify();
                                            return;
                                        }
                                        v.gesture = Some(Gesture::Move(
                                            id.clone(),
                                            key.clone(),
                                            e.position.x.into(),
                                        ));
                                        cx.notify();
                                    }
                                }),
                            )
                        }),
                );
            if slot.kind == "fx" && !folded && !slot.frozen {
                let active = slot.enabled;
                top=top.child(self.panel_tool(cx,("power",i),if active{crate::tr("Вкл")}else{crate::tr("Выкл")},active,{let id=id.clone();let key=key.clone();move|v,_,_|v.send(Action::Console(json!({"op":"console.enable","route":id,"slot":key,"enabled":!active})))}));
                for (j, before, txt) in [(0, true, "‹"), (1, false, "›")] {
                    let route = id.clone();
                    let slot = key.clone();
                    top = top.child(self.panel_tool(
                        cx,
                        ("swap", 2 * i + j),
                        txt,
                        false,
                        move |v, _, _| {
                            v.send(Action::Console(
                            json!({"op":"console.move","route":route,"slot":slot,"before":before}),
                        ))
                        },
                    ));
                }
            }
            let (surface_width, inside) = widths[i];
            let mut card = stack()
                .h_full()
                .w(px(surface_width))
                .flex_none()
                .bg(rgb(if modern { colors.raised } else { 0x343434 }))
                .rounded(px(4.))
                .overflow_hidden()
                .child(top);
            if slot.frozen {
                card = card.child(label(crate::tr("Заморожено"), fg).px_1());
            } else if !folded {
                let compact = |text: String, color: u32| {
                    label(text, color)
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .flex_none()
                        .px_1()
                        .truncate()
                };
                let mut info = pack().h(px(20.)).flex_none().bg(rgb(if modern {
                    colors.panel
                } else {
                    0x232527
                }));
                let io = format!(
                    "{} → {}{}",
                    slot.inputs,
                    slot.outputs,
                    if slot.midi_in + slot.midi_out > 0 {
                        format!("   MIDI {} → {}", slot.midi_in, slot.midi_out)
                    } else {
                        String::new()
                    }
                );
                info = info.child(compact(io, fg));
                if slot.instances > 0 {
                    info = info.child(compact(
                        format!("×{}", slot.instances),
                        if modern { colors.mint() } else { GREEN },
                    ));
                }
                if slot.latency > 0 {
                    info = info.child(compact(
                        crate::i18n::message(
                            "{:.2} мс",
                            &[format_args!(
                                "{:.2}",
                                1000. * slot.latency as f64 / s.model.rate as f64
                            )],
                        ),
                        GOLD,
                    ));
                }
                if let Some(button) = self.host.keyboard_button(&id, &key, i) {
                    info = info.child(div().flex_1()).child(button);
                }
                if slot.pins.is_some() {
                    let route = id.clone();
                    let slot_id = key.clone();
                    if !inside {
                        info = info.child(div().flex_1());
                    }
                    info = info.child(
                        self.panel_tool(
                            cx,
                            ("device-pins", i),
                            crate::tr("Пины"),
                            false,
                            move |v, _, _| v.open_pins(&route, &slot_id),
                        )
                        .text_size(px(11.)),
                    );
                }
                card = card.child(info);
                if slot.kind == "fx" {
                    let route = id.clone();
                    let slot_id = key.clone();
                    let mut bar = pack().h(px(23.)).flex_none().child(self.panel_tool(
                        cx,
                        ("device-params", i),
                        crate::tr("Параметры"),
                        self.panel_visible(&id, &key),
                        move |v, _, _| {
                            if let Err(e) = v.open_panel(&route, &slot_id, "") {
                                v.status = e;
                            }
                        },
                    ));
                    if native_ui::supported(slot) {
                        let route = id.clone();
                        let slot_id = key.clone();
                        bar = bar.child(self.panel_tool(
                            cx,
                            ("device-window", i),
                            crate::tr("Окно"),
                            self.editor_visible(&id, &key) && !inside,
                            move |v, _, _| {
                                if let Err(e) = v.native_editor(&route, &slot_id, true) {
                                    v.status = e;
                                }
                            },
                        ));
                    }
                    if native_ui::supported(slot) {
                        let (r, k) = (id.clone(), key.clone());
                        bar = bar.child(self.panel_tool(
                            cx,
                            ("device-rack", i),
                            if inside {
                                crate::tr("Свернуть")
                            } else {
                                crate::tr("В цепи")
                            },
                            inside,
                            move |v, _, cx| {
                                let result = if inside {
                                    v.native_editor(&r, &k, false)
                                } else {
                                    v.rack_open(&r, &k, false)
                                };
                                if let Err(e) = result {
                                    v.status = e
                                }
                                cx.notify()
                            },
                        ));
                    }
                    if inside && self.host.settings.thumbnails {
                        let (r, k) = (id.clone(), key.clone());
                        bar = bar.child(self.panel_tool(
                            cx,
                            ("device-snapshot", i),
                            crate::tr("Снимок"),
                            false,
                            move |v, _, _| v.save_preview(&r, &k),
                        ));
                    }
                    if let Some(pins) = slot.pins.as_ref() {
                        let detectors = pins.sinks.iter().filter(|(_, sc)| *sc).count();
                        let sc = pins.sc.len();
                        let mode = if sc > 0 {
                            format!("SC ×{sc}")
                        } else if detectors > 0 {
                            crate::tr("SC выкл").into()
                        } else if pins.manual {
                            crate::tr("Вручную").into()
                        } else {
                            crate::tr("Авто").into()
                        };
                        bar = bar.child(compact(
                            mode,
                            if sc > 0 {
                                if modern { colors.needle } else { GOLD }
                            } else {
                                secondary
                            },
                        ));
                    }
                    card = card.child(bar);
                }
                if inside {
                    cards =
                        cards.child(card.child(self.host.card(&id, &key, surface_width, height)));
                    continue;
                }
                let mut params = stack()
                    .flex_1()
                    .min_h_0()
                    .id(("params", i))
                    .overflow_y_scroll();
                if let Some(pins) = &slot.pins {
                    let mut mapping = stack()
                        .bg(rgb(0x171b1e))
                        .flex_none()
                        .child(self.wiring(cx, r, slot, true));
                    let pins_text = |xs: &[Option<u32>], input: bool| {
                        xs.iter()
                            .map(|p| match p {
                                Some(n) if input && *n >= slot.inputs => {
                                    format!("SC{}", n - slot.inputs + 1)
                                }
                                Some(n) => (n + 1).to_string(),
                                None => "–".to_owned(),
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    for (n, (ins, outs)) in pins.incoming.iter().zip(&pins.outgoing).enumerate() {
                        mapping = mapping.child(compact(
                            crate::i18n::message(
                                "#{}    [ {} ]  →  {} вх. / {} вых.  →  [ {} ]",
                                &[
                                    format_args!("{}", n + 1),
                                    format_args!("{}", pins_text(ins, true)),
                                    format_args!("{}", ins.len()),
                                    format_args!("{}", outs.len()),
                                    format_args!("{}", pins_text(outs, false)),
                                ],
                            ),
                            INK,
                        ));
                    }
                    if pins.thru.iter().any(Option::is_some) {
                        mapping = mapping.child(compact(
                            crate::i18n::message(
                                "Сквозные   {}",
                                &[format_args!("{}", pins_text(&pins.thru, false))],
                            ),
                            GOLD,
                        ));
                    }
                    for (n, links) in pins.sc.iter().enumerate() {
                        let mut names = vec![];
                        for (src, out) in links {
                            if let Some(from) = s.music.console.iter().find(|r| &r.id == src) {
                                names.push(format!("{} / {}", title(from), out + 1));
                            }
                        }
                        if let Some(keys) = pins.keys.get(n) {
                            for (src, _) in keys {
                                if let Some(from) = s.music.console.iter().find(|r| &r.id == src) {
                                    names.push(crate::i18n::message(
                                        "посыл {}",
                                        &[format_args!("{}", title(from))],
                                    ));
                                }
                            }
                        }
                        mapping = mapping.child(compact(
                            format!(
                                "SC {}   ←   {}",
                                n + 1,
                                if names.is_empty() {
                                    crate::tr("нет связи").into()
                                } else {
                                    names.join(", ")
                                }
                            ),
                            GOLD,
                        ));
                    }
                    params = params.child(mapping.child(self.wiring(cx, r, slot, false)));
                }
                if let Some(send) = &slot.aux {
                    let target = s
                        .music
                        .console
                        .iter()
                        .find(|t| t.id == send.target)
                        .map(title)
                        .or_else(|| {
                            s.music.console.iter().find_map(|t| {
                                t.slots
                                    .iter()
                                    .find(|fx| {
                                        fx.pins.as_ref().is_some_and(|p| {
                                            p.keys
                                                .iter()
                                                .flatten()
                                                .any(|(src, k)| *src == r.id && *k == slot.id)
                                        })
                                    })
                                    .map(|fx| format!("{} / {}", title(t), slot_name(fx)))
                            })
                        })
                        .unwrap_or_else(|| slot.name.clone());
                    let mode = if send.jack.is_some() {
                        crate::tr("Внешний посыл")
                    } else if send.target.starts_with("SC:") {
                        crate::tr("Сайдчейн")
                    } else {
                        crate::tr("Посыл")
                    };
                    let pre = r.slots[..i].iter().all(|x| x.kind != "fader");
                    params = params
                        .child(compact(
                            crate::i18n::message(
                                "{mode}  ·  {} фейдера",
                                &[
                                    format_args!("{mode}"),
                                    format_args!(
                                        "{}",
                                        if pre {
                                            crate::tr("до")
                                        } else {
                                            crate::tr("после")
                                        }
                                    ),
                                ],
                            ),
                            if modern { colors.needle } else { GOLD },
                        ))
                        .child(compact(format!("→ {target}"), fg))
                        .child(self.aux_level(cx, r, slot));
                }
                if slot.inline_display && slot.enabled {
                    let mut preview = div()
                        .flex_none()
                        .w_full()
                        .flex()
                        .justify_center()
                        .bg(rgb(BLACK));
                    let width = (height - 126.).clamp(96., 200.);
                    if let Some(tile) = self.displays.get(s, &slot.id) {
                        preview = preview.child(
                            div()
                                .w(px(width))
                                .child(self.interactive_graph(cx, r, slot, tile, width)),
                        );
                    } else {
                        preview = preview.h(px(26.));
                    }
                    params = params.child(self.displays.watch(preview, r, slot));
                }
                if slot.kind == "fader" {
                    let gain = r.gain;
                    params = params.child(
                        label(format!("{}    {} dB", r.name, db(gain)), fg)
                            .truncate()
                            .px_1(),
                    );
                    let mut line = pack().px_1();
                    for (n, title, level) in [
                        (0, "−1", gain / 1.122018),
                        (1, "0 dB", 1.),
                        (2, "+1", (gain.max(0.0001) * 1.122018).min(r.max)),
                    ] {
                        let id = id.clone();
                        line = line.child(self.panel_tool(
                            cx,
                            ("level", n as usize),
                            title,
                            false,
                            move |v, _, _| {
                                v.send(Action::Console(
                                    json!({"op":"console.gain","route":id,"value":level}),
                                ))
                            },
                        ));
                    }
                    params = params.child(line);
                }
                if slot.kind == "fx" || slot.uri == "urn:ardour:a-fluidsynth" {
                    for p in &slot.controls {
                        params = params.child(self.parameter_row(cx, &id, &key, p, true));
                    }
                }
                card = card.child(params);
            }
            cards = cards.child(card);
        }
        let mut channel = stack()
            .w(px(150.))
            .flex_none()
            .gap(px(2.))
            .id("device-channel")
            .overflow_y_scroll()
            .child(
                label(title(r), fg)
                    .truncate()
                    .bg(rgb(if modern {
                        colors.hot()
                    } else {
                        tint(Self::route_tint(s, r), 0x212121, 60)
                    }))
                    .px_1(),
            );
        for input in [true, false] {
            let route = r.id.clone();
            let text = if let Some(label) = port_effect_label(r, input) {
                format!(
                    "{} · {label}",
                    if input {
                        crate::tr("Вх.")
                    } else {
                        crate::tr("Вых.")
                    }
                )
            } else if input {
                crate::i18n::message(
                    "Вход {} · {}",
                    &[format_args!("{}", r.inputs), format_args!("{}", r.input)],
                )
            } else {
                crate::i18n::message(
                    "Выход {} · {}",
                    &[format_args!("{}", r.outputs), format_args!("{}", r.output)],
                )
            };
            channel = channel.child(
                self.panel_tool(
                    cx,
                    ("device-io", input as usize),
                    text,
                    false,
                    move |v, w, _| {
                        v.pick(
                            patchbay::Picker::Ports(route.clone(), patchbay::Side::audio(input), 0),
                            w.mouse_position(),
                        );
                    },
                )
                .text_size(px(11.))
                .truncate()
                .flex_none(),
            );
        }
        let route = r.id.clone();
        let send = r.id.clone();
        let count = r.slots.iter().filter(|p| p.kind == "fx").count();
        let sends = r.slots.iter().filter(|p| p.kind == "send").count();
        channel = channel
            .child(
                label(
                    crate::i18n::message(
                        "Вставки {count}   Посылы {sends}",
                        &[format_args!("{count}"), format_args!("{sends}")],
                    ),
                    secondary,
                )
                .text_size(px(11.)),
            )
            .child(
                self.panel_tool(
                    cx,
                    "device-add",
                    crate::tr("+ Плагин"),
                    false,
                    move |v, _, _| v.choose_chain(route.clone(), false, String::new()),
                )
                .flex_none(),
            )
            .child(
                self.panel_tool(
                    cx,
                    "device-send",
                    crate::tr("+ Посыл"),
                    false,
                    move |v, w, _| {
                        v.pick(patchbay::Picker::Sends(send.clone()), w.mouse_position())
                    },
                )
                .flex_none(),
            )
            .when(
                r.slots
                    .iter()
                    .any(|slot| slot.kind == "fx" && native_ui::supported(slot)),
                |b| {
                    let all = r.id.clone();
                    let collapse = r.id.clone();
                    let open = r.slots.iter().any(|slot| self.host.inline(&r.id, &slot.id));
                    b.child(
                        self.panel_tool(
                            cx,
                            "chain-open",
                            crate::tr("Раскрыть все"),
                            false,
                            move |v, _, cx| {
                                if let Err(e) = v.show_chain(&all, true) {
                                    v.status = e;
                                }
                                cx.notify()
                            },
                        )
                        .flex_none(),
                    )
                    .when(open, |b| {
                        b.child(
                            self.panel_tool(
                                cx,
                                "chain-close",
                                crate::tr("Свернуть все"),
                                false,
                                move |v, _, cx| {
                                    if let Err(e) = v.show_chain(&collapse, false) {
                                        v.status = e;
                                    }
                                    cx.notify()
                                },
                            )
                            .flex_none(),
                        )
                    })
                },
            )
            .child({
                let scroll_button = |text: &'static str, dir: f32| {
                    self.panel_tool(cx, text, text, false, move |v, _, cx| {
                        let scroll = &v.host.scroll;
                        let offset = scroll.offset().x - px(dir * 320.);
                        scroll.set_offset(point(
                            offset.clamp(-scroll.max_offset().x, px(0.)),
                            px(0.),
                        ));
                        cx.notify();
                    })
                    .flex_1()
                };
                pack()
                    .flex_none()
                    .child(scroll_button("‹", -1.))
                    .child(
                        self.panel_tool(
                            cx,
                            "chain-fit",
                            crate::tr("Вписать"),
                            fit,
                            move |v, _, cx| {
                                v.host.scroll.set_offset(point(px(0.), px(0.)));
                                v.change(|p| p.fit_chain = !fit);
                                cx.notify();
                            },
                        )
                        .w(px(86.))
                        .flex_none(),
                    )
                    .child(scroll_button("›", 1.))
            })
            .when(!modern || self.views.current.page != Page::Editor, |b| {
                b.child(
                    self.panel_tool(
                        cx,
                        "hide-tray",
                        crate::tr("Скрыть   F6"),
                        false,
                        |v, _, _| v.change(|p| p.devices = false),
                    )
                    .flex_none(),
                )
            });
        div()
            .flex()
            .flex_none()
            .h(px(height))
            .bg(rgb(if self.cinema() {
                self.colors().dark
            } else {
                0x222222
            }))
            .p_1()
            .gap(px(4.))
            .child(channel)
            .child(cards)
    }
}

// REC-03/07. This is the destination of a *local* take. Disk writers
// and ports are not armed by remote commands or when loading a layout.
impl Live {
    pub(super) fn switch_selected(&mut self, solo: bool) {
        let ids = self.marked_lanes();
        let Some(s) = self.state.as_ref() else { return };
        let Some(r) = s
            .music
            .console
            .iter()
            .find(|r| r.id == self.selected && ids.contains(&r.id))
            .or_else(|| s.music.console.iter().find(|r| ids.contains(&r.id)))
        else {
            return;
        };
        if solo && (r.safe || r.master) {
            self.status = crate::tr("На этой полосе недоступно соло").into();
            return;
        }
        let active = if solo { r.solo } else { self.strip_muted(r) };
        let command = if ids.len() == 1 {
            json!({"op":if solo{"console.solo"}else{"console.mute"},"route":r.id,"enabled":!active})
        } else {
            json!({"op":"console.switch","route":r.id,"control":if solo{"solo"}else{"mute"},"enabled":!active,"scope":"selection","routes":ids})
        };
        self.send(Action::Console(command));
    }
    pub(super) fn check_take_target(&self, id: &str) -> Result<(), String> {
        self.check_writer(id, false)
    }
    pub(super) fn check_writer(&self, id: &str, grouped: bool) -> Result<(), String> {
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        let r = s
            .music
            .console
            .iter()
            .find(|r| r.id == id)
            .ok_or(crate::tr("Дорожка записи отсутствует"))?;
        if r.record_safe {
            return Err(crate::tr(
                "Защита от записи включена. Проверьте меню кнопки записи дорожки",
            )
            .into());
        }
        if r.midi_track {
            if !r.recordable {
                return Err(crate::tr(
                    "Нужна активная MIDI-дорожка с одним входом и доступным плейлистом",
                )
                .into());
            }
            if r.midi_external_in.is_empty()
                && !s
                    .music
                    .console
                    .iter()
                    .any(|src| src.midi_patch.iter().any(|(_, to, _)| to == id))
            {
                return Err(
                    crate::tr("Подключите MIDI-вход дорожки через Alt+K или Alt+Shift+M").into(),
                );
            }
            return Ok(());
        }
        if r.io_processors.iter().any(|p| p.input && !p.connected) {
            return Err(crate::tr("Подключите источник к эффекту на входе").into());
        }
        if !r.recordable {
            return Err(
                crate::tr("Проверьте доступность дорожки и подключение аудиовходов").into(),
            );
        }
        if s.music
            .console
            .iter()
            .any(|src| src.patch.iter().any(|(_, to, _)| to == id))
        {
            return Err(crate::tr(
                "На дорожку подан сигнал другой полосы. Для дубля нужны отдельные внешние входы",
            )
            .into());
        }
        if r.inputs > 1 {
            return take_ports(r).map(|_|()).ok_or_else(||crate::tr("Подключите по одному источнику на каждый вход. Нажмите на вход полосы и выберите группу или матрицу").into());
        }
        if grouped {
            if r.inputs != 1 || r.external_in.len() != 1 || r.external_in[0].0 != 0 {
                return Err(crate::tr(
                    "Для совместной записи подключите ровно один источник к каждому входу",
                )
                .into());
            }
        } else if !r.external_in.is_empty() && (r.external_in.len() != 1 || r.external_in[0].0 != 0)
        {
            return Err(
                crate::tr("Для дубля подключите один источник к монофоническому входу").into(),
            );
        }
        Ok(())
    }
    pub(super) fn arm_button(&self, cx: &Context<Self>, r: &Strip, large: bool) -> Stateful<Div> {
        let id = r.id.clone();
        let armed = self.armed_for(&id);
        let available = r.recordable;
        let key = id.clone();
        let active = armed && self.state.as_ref().is_some_and(|s| s.punch.is_some());
        let d = if large {
            24.
        } else if self.cinema() && !armed {
            9.
        } else {
            12.
        };
        self.panel_tool(
            cx,
            SharedString::from(format!("take-arm-{id}-{large}")),
            "",
            false,
            move |v, _, _| {
                v.toggle_member(&id);
            },
        )
        .px_0()
        .flex_none()
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                v.pick(patchbay::Picker::Take(key.clone()), e.position);
                cx.notify()
            }),
        )
        .w(px(if large { 52. } else { 21. }))
        .h(px(if large { 41. } else { 21. }))
        .border_color(rgb(if armed {
            0xe43332
        } else if self.cinema() {
            self.colors().edge
        } else {
            BLACK
        }))
        .border(px(if armed { 2. } else { 1. }))
        .when(active, |b| b.bg(rgb(0x9b2625)))
        .child(
            div()
                .w(px(d))
                .h(px(d))
                .rounded_full()
                .border_1()
                .border_color(rgb(BLACK))
                .bg(rgb(if r.record_safe {
                    0xecbb5b
                } else if armed {
                    0xe94c4c
                } else if available && self.cinema() {
                    self.colors().alert()
                } else if available {
                    0x6a4b4b
                } else {
                    0x353535
                })),
        )
    }
}

#[cfg(test)]
mod chain_tests {
    use super::{MIN_EDITOR, chain_widths};
    #[test]
    fn chain_fits_editors_without_squeezing_the_controls() {
        let original = [
            (377., true),
            (377., true),
            (663., true),
            (450., true),
            (170., false),
        ];
        let mut cards = original;
        chain_widths(&mut cards, 3000.);
        assert_eq!(cards, original);
        chain_widths(&mut cards, 1622.);
        assert!(cards.iter().map(|c| c.0).sum::<f32>() <= 1622.);
        assert!(cards[2].0 > cards[0].0);
        assert_eq!(cards[4], original[4]);
        chain_widths(&mut cards, 600.);
        assert!(cards[..4].iter().all(|c| c.0 == MIN_EDITOR));
    }
}
