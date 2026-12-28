// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-10, HOST-16. One native control model for the floating window and rack.
// The window keeps identities, not an earlier copy of a plugin's parameters.
use super::*;
mod bank;
use daw_control::engine::Parameter;
use std::{cell::Cell, rc::Rc};

pub(super) struct Panel {
    route: String,
    slot: String,
    query: String,
    position: Point<Pixels>,
    input: Option<Input>,
    error: Option<String>,
    ports: Vec<(u32, f32)>,
    presets: Option<bank::Picker>,
    last_preset: String,
}
enum Input {
    Filter,
    Value {
        index: u32,
        text: String,
        replace: bool,
    },
}
pub(super) enum Motion {
    Inline(inline::Drag),
    Slide(Point<Pixels>),
    Control {
        route: String,
        slot: String,
        index: u32,
        left: f32,
        span: f32,
        preview: f64,
        recording: bool,
    },
}
impl Motion {
    pub(super) fn release(&self, v: &Live) {
        match self {
            Self::Inline(d) => d.release(v),
            Self::Control {
                route,
                slot,
                index,
                preview,
                recording: true,
                ..
            } => v.port_gesture(route, slot, *index, *preview, false),
            _ => (),
        }
    }
    pub(super) fn drag(&mut self, v: &mut Live, at: Point<Pixels>, finish: bool) {
        match self {
            Self::Inline(m) => m.drag(v, at, finish),
            Self::Slide(delta) => {
                if let Some(p) = v.inspector.as_mut() {
                    p.position = at - *delta;
                }
            }
            Self::Control {
                route,
                slot,
                index,
                left,
                span,
                preview,
                recording,
            } => {
                *preview = f64::from(((f32::from(at.x) - *left) / *span).clamp(0., 1.));
                if *recording {
                    v.port_gesture(route, slot, *index, *preview, !finish);
                    return;
                }
                v.audition(Action::Console(json!({"op":"console.parameter","route":route,"slot":slot,"index":index,"value":preview})),finish);
            }
        }
    }
}

fn number(text: &str, p: &Parameter) -> Result<f64, String> {
    let value = text
        .trim()
        .replace(',', ".")
        .replace('−', "-")
        .parse::<f64>()
        .map_err(|_| crate::tr("Введите число"))?;
    if p.entry_steps > 0 {
        let steps = f64::from(p.entry_steps);
        if value.fract() != 0. || !(0. ..=steps).contains(&value) {
            return Err(crate::i18n::message(
                "Введите целое число от 0 до {}",
                &[format_args!("{}", p.entry_steps)],
            ));
        }
        return Ok(value / steps);
    }
    if !value.is_finite() || !(p.min..=p.max).contains(&value) {
        Err(crate::i18n::message(
            "Диапазон от {} до {}",
            &[format_args!("{}", p.min), format_args!("{}", p.max)],
        ))
    } else if p.integer && value.fract() != 0. {
        Err(crate::tr("Нужно целое число").into())
    } else if p.toggle && value != p.min && value != p.max {
        Err(crate::i18n::message(
            "Выберите {} или {}",
            &[format_args!("{}", p.min), format_args!("{}", p.max)],
        ))
    } else {
        Ok(value)
    }
}

pub(super) fn matches(p: &Parameter, query: &str) -> bool {
    let name = p.label.to_lowercase();
    query
        .split_whitespace()
        .all(|word| name.contains(&word.to_lowercase()))
}

impl Panel {
    pub(super) fn meters(&mut self, data: &daw_control::engine::EditorLevels) -> bool {
        if !self.matches(&data.route, &data.slot) || self.ports == data.values {
            return false;
        }
        self.ports.clone_from(&data.values);
        true
    }
    pub(super) fn status(&self) -> Value {
        json!({"route":self.route,"slot":self.slot,"query":self.query,"position":[f32::from(self.position.x),f32::from(self.position.y)],
            "editing":match self.input {Some(Input::Value{index,..})=>Some(index),_=>None},"error":self.error,"ports":self.ports,"presets":self.presets.as_ref().map(|p|p.status())})
    }
    pub(super) fn matches(&self, route: &str, slot: &str) -> bool {
        self.slot == slot && self.route == route
    }
    pub(super) fn instance<'s>(&self, s: &'s State) -> Option<(&'s Strip, &'s Slot)> {
        let r = s.music.console.iter().find(|r| r.id == self.route)?;
        let slot = r
            .slots
            .iter()
            .find(|p| p.id == self.slot && !p.frozen && p.kind == "fx")?;
        Some((r, slot))
    }
    fn blur(&mut self) {
        self.presets = None;
        self.input = None;
        self.error = None;
    }
}

impl Live {
    pub(super) fn panel_visible(&self, route: &str, id: &str) -> bool {
        self.inspector
            .iter()
            .chain(&self.other_panels)
            .any(|p| p.matches(route, id))
    }
    pub(super) fn editor_capacity(&self, route: &str, id: &str) -> Result<(), String> {
        if self.native_ui.len() + self.other_panels.len() + usize::from(self.inspector.is_some())
            >= 8
            && !self.panel_visible(route, id)
            && !self.editor_visible(route, id)
        {
            return Err(crate::tr("Открыто восемь окон плагинов. Закройте одно из них").into());
        }
        Ok(())
    }
    pub(super) fn close_panel(&mut self, route: &str, slot: &str) -> bool {
        if self
            .inspector
            .as_ref()
            .is_some_and(|p| p.matches(route, slot))
        {
            self.inspector = self.other_panels.pop();
            true
        } else if let Some(i) = self
            .other_panels
            .iter()
            .position(|p| p.matches(route, slot))
        {
            self.other_panels.remove(i);
            true
        } else {
            false
        }
    }
    fn front_panel(&mut self, route: &str, id: &str) {
        if let Some(i) = self.other_panels.iter().position(|p| p.matches(route, id)) {
            let p = self.other_panels.remove(i);
            if let Some(mut old) = self.inspector.replace(p) {
                old.blur();
                self.other_panels.push(old)
            }
        }
    }
    pub(super) fn open_panel(
        &mut self,
        route: &str,
        slot: &str,
        query: &str,
    ) -> Result<(), String> {
        if self.inline_slot(route, slot).is_some_and(|p| p.frozen) {
            return Err(crate::tr("Сначала разморозьте дорожку").into());
        }
        self.editor_capacity(route, slot)?;
        if self.panel_visible(route, slot) {
            self.front_panel(route, slot);
            if let Some(p) = self.inspector.as_mut() {
                p.query = query.into();
                p.blur();
            }
            self.dismiss_menu();
            self.floating = None;
            return Ok(());
        }
        let position = (0..8)
            .map(|i| point(px(186. + 54. * i as f32), px(53. + 34. * i as f32)))
            .find(|at| {
                self.inspector
                    .iter()
                    .chain(&self.other_panels)
                    .all(|p| p.position != *at)
            })
            .unwrap_or(point(px(186.), px(53.)));
        let p = Panel {
            route: route.into(),
            slot: slot.into(),
            query: query.into(),
            input: None,
            position,
            error: None,
            ports: Vec::new(),
            presets: None,
            last_preset: String::new(),
        };
        p.instance(self.state.as_ref().ok_or(crate::tr("Нет сессии"))?)
            .ok_or(crate::tr("Нет эффекта в этом канале"))?;
        if let Some(index) = self
            .native_ui
            .iter()
            .position(|e| e.target() == (route, slot))
        {
            if self.native_ui[index].pending() {
                return Err(crate::tr("Завершите изменение параметра").into());
            }
            self.native_ui.remove(index);
        }
        if let Some(mut old) = self.inspector.replace(p) {
            old.blur();
            self.other_panels.push(old);
        }
        self.dismiss_menu();
        self.floating = None;
        Ok(())
    }
    pub(super) fn inspector_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        if self.floating.is_some() || self.menu.is_some() {
            return false;
        }
        if self.preset_key(k, cx) {
            return true;
        }
        if k.key == "escape"
            && self.gesture.is_none()
            && let Some(panel) = self.inspector.as_ref()
            && panel.input.is_none()
            && self
                .state
                .as_ref()
                .and_then(|s| s.pending_fader.as_ref())
                .is_some_and(|p| {
                    p.slot
                        .as_deref()
                        .is_some_and(|slot| panel.matches(&p.track, slot))
                })
        {
            return self.cancel_prepared();
        }
        let Some(p) = self.inspector.as_mut() else {
            return false;
        };
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if key == "escape" {
            if matches!(self.gesture, Some(Gesture::Inspector(_))) {
                self.cancel_drag();
            } else if p.input.is_some() {
                p.blur();
            } else {
                self.inspector = self.other_panels.pop();
            }
            return true;
        }
        if ctrl && matches!(key, "f" | "а") {
            p.input = Some(Input::Filter);
            p.error = None;
            return true;
        }
        let Some(input) = p.input.as_mut() else {
            return false;
        };
        if matches!(key, "enter" | "return") {
            if let Input::Value { index, text, .. } = input {
                let Some(param) = self
                    .state
                    .as_ref()
                    .and_then(|s| s.music.console.iter().find(|r| r.id == p.route))
                    .and_then(|r| r.slots.iter().find(|fx| fx.id == p.slot))
                    .and_then(|fx| fx.controls.iter().find(|param| param.index == *index))
                else {
                    p.blur();
                    return true;
                };
                match number(text, param) {
                    Ok(n) => {
                        let op = json!({"op":"console.value","route":p.route,"slot":p.slot,"index":index,"value":n});
                        p.blur();
                        self.send(Action::Console(op));
                    }
                    Err(e) => p.error = Some(e),
                }
            } else {
                p.blur();
            }
            return true;
        }
        let filter = matches!(input, Input::Filter);
        let mut no_replace = false;
        let (buf, replace) = match input {
            Input::Filter => (&mut p.query, &mut no_replace),
            Input::Value { text, replace, .. } => (text, replace),
        };
        p.error = None;
        if ctrl && matches!(key, "a" | "ф") {
            if filter { buf.clear() } else { *replace = true }
        } else if matches!(key, "delete" | "backspace") {
            if *replace || ctrl {
                buf.clear()
            } else {
                buf.pop();
            }
            *replace = false;
        } else {
            let value = if ctrl && matches!(key, "v" | "м") {
                cx.read_from_clipboard().and_then(|i| i.text())
            } else if ctrl || k.modifiers.alt {
                None
            } else if key == "space" {
                Some(" ".into())
            } else {
                k.key_char
                    .clone()
                    .or_else(|| (key.chars().count() == 1).then(|| key.to_owned()))
            };
            if let Some(text) = value {
                let mut chars = text
                    .chars()
                    .filter(|c| !c.is_control() && (filter || "0123456789,.-+eE−".contains(*c)))
                    .peekable();
                if chars.peek().is_some() {
                    if *replace {
                        buf.clear();
                        *replace = false;
                    }
                    buf.extend(chars.take(80usize.saturating_sub(buf.chars().count())));
                }
            }
        }
        true
    }
    fn mixer_button(
        &self,
        cx: &Context<Self>,
        route: &str,
        slot: &str,
        p: &Parameter,
    ) -> Stateful<Div> {
        let index = p.index;
        let visible = self
            .views
            .tracks
            .inline(route, slot)
            .is_some_and(|c| c.ports.contains(&index));
        let target = (route.to_owned(), slot.to_owned());
        let action = if visible {
            crate::tr("Скрыть регулятор на полосе микшера")
        } else {
            crate::tr("Показать регулятор на полосе микшера")
        };
        let hint: SharedString = format!("{action}\n{}", p.label).into();
        label(crate::tr("М"), if visible { GREEN } else { MUTED })
            .id(("mixer-param", index as usize))
            .flex_none()
            .w(px(18.))
            .mr(px(3.))
            .h(px(18.))
            .text_size(px(11.))
            .text_center()
            .line_height(px(16.))
            .border_1()
            .border_color(if visible {
                dialog_style::accent(0x79aacb)
            } else {
                dialog_style::edge(BLACK)
            })
            .rounded(px(3.))
            .bg(if visible {
                dialog_style::selected(0x30543f)
            } else {
                dialog_style::button(0x3e4144)
            })
            .cursor_pointer()
            .hover(|b| b.bg(dialog_style::hover(0x526986)))
            .tooltip(move |_, app| app.new(|_| icons::Hint(hint.clone())).into())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    // This also sits inside clickable switch rows. Never
                    // toggle the DSP control or touch its automation lane.
                    cx.stop_propagation();
                    v.change_inline(&target.0, &target.1, inline::Change::Toggle(index));
                    cx.notify()
                }),
            )
    }

    fn line_button(&self, cx: &Context<Self>, route: &str, slot: &str, p: &Parameter) -> Div {
        let id = slot.to_owned();
        let route = route.to_owned();
        let index = p.index;
        let active = p.automation.as_ref().is_some_and(|a| a.play);
        let visible = self
            .shown_lanes(&route)
            .iter()
            .any(|e| e.slot == slot && e.index == index);
        let text = if active { "▶" } else { "A" };
        label(text, if active { GREEN } else { INK })
            .flex_none()
            .w(px(21.))
            .h(px(18.))
            .line_height(px(16.))
            .border_1()
            .border_color(if visible {
                dialog_style::accent(0x79aacb)
            } else {
                dialog_style::edge(BLACK)
            })
            .rounded(px(3.))
            .bg(dialog_style::button(0x3e4144))
            .text_center()
            .text_size(px(11.))
            .cursor_pointer()
            .hover(|b| b.bg(dialog_style::hover(0x526986)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.reveal_parameter(&route, &id, index, true);
                    cx.notify()
                }),
            )
    }
    fn switch_row(&self, cx: &Context<Self>, route: &str, slot: &str, p: &Parameter) -> Div {
        let pass = self.writing_port(route, slot, p.index);
        let recording = pass.is_some();
        let movable = recording || (p.writable && self.fader_pass().is_none());
        let enabled = pass.and_then(|m| m.unit).unwrap_or(p.unit) >= 0.5;
        let pmin = p.min;
        let reset = p.normal;
        let next = if enabled { p.min } else { p.max };
        let index = p.index;
        let (r, s) = (route.to_owned(), slot.to_owned());
        let (rr, ss) = (r.clone(), s.clone());
        let background = if recording {
            dialog_style::current().map_or(rgb(0xb87545), |c| rgb(tint(c.alert(), c.panel, 25)))
        } else if !p.writable {
            dialog_style::button(0x474747)
        } else if enabled {
            dialog_style::selected(0x476b9a)
        } else {
            dialog_style::entry(0x171717)
        };
        pack().flex_none().h(px(23.)).w_full().px_1()
            .child(self.mixer_button(cx,route,slot,p))
            .child(label(p.label.clone(),if p.writable{INK}else{MUTED}).truncate().flex_1().min_w_0())
            .child(label(if enabled{"✓"}else{""},INK).flex_none()
                .text_center().line_height(px(16.)).w(px(21.)).h(px(18.)).rounded(px(3.))
                .border_1().border_color(if enabled {dialog_style::accent(BLACK)} else {dialog_style::edge(BLACK)})
                .bg(background))
            .when(p.automation.is_some(),|b|b.child(self.mode_button(cx,route,slot,p)).child(self.line_button(cx,route,slot,p))
                .on_mouse_down(MouseButton::Right,cx.listener(move|v,_,_,cx|{
                    cx.stop_propagation();
                    v.reveal_parameter(&rr,&ss,index,true);
                    cx.notify()
                })))
            .when(movable,|b|b.cursor_pointer().hover(|b|b.bg(dialog_style::hover(0x42494e)))
                .on_mouse_down(MouseButton::Left,cx.listener(move|v,e:&MouseDownEvent,_,cx|{
                    cx.stop_propagation();
                    if let Some(panel)=v.inspector.as_mut(){panel.blur();}
                    let value=if e.modifiers.control||e.modifiers.platform{reset}else{next};
                    if recording {v.port_gesture(&r,&s,index,if value>pmin {1.}else{0.},false);}
                    else {v.send(Action::Console(json!({"op":"console.value","route":r,"slot":s,"index":index,"value":value})));}
                    cx.notify();
                })))
    }
    pub(super) fn parameter_row(
        &self,
        cx: &Context<Self>,
        route: &str,
        slot: &str,
        p: &Parameter,
        compact: bool,
    ) -> Div {
        let read = Rc::new(Cell::new((0f32, 1f32)));
        let write = read.clone();
        let id = route.to_owned();
        let sid = slot.to_owned();
        let index = p.index;
        let preview = match &self.gesture {
            Some(Gesture::Inspector(Motion::Control {
                slot: s,
                index: i,
                preview,
                ..
            })) if s == slot && *i == index => Some(*preview),
            _ => None,
        };
        let pass = self.writing_port(route, slot, index);
        let recording = pass.is_some();
        let movable = recording || (p.writable && self.fader_pass().is_none());
        let unit = preview
            .or_else(|| pass.and_then(|m| m.unit))
            .unwrap_or(p.unit)
            .clamp(0., 1.) as f32;
        let input = self
            .inspector
            .as_ref()
            .filter(|panel| !compact && panel.matches(route, slot))
            .and_then(|panel| match &panel.input {
                Some(Input::Value {
                    index: i,
                    text,
                    replace,
                }) if index == *i => Some(format!("{}{}", text, if *replace { "" } else { "│" })),
                _ => None,
            });
        let value = input.clone().unwrap_or_else(|| {
            if let Some(display) = pass.and_then(|m| m.display.as_ref()) {
                display.trim().replace('.', ",")
            } else if preview.is_some() {
                format!("{:.1} %", unit * 100.)
            } else if p.display.is_empty() {
                format!("{:.3}", p.value)
            } else {
                p.display.trim().replace('.', ",")
            }
        });
        let normal = p.normal;
        let toggle = p.toggle.then_some(if unit >= 0.5 { p.min } else { p.max });
        let pmin = p.min;
        // A compact row also appears in the dock, outside the overlay scope.
        let _palette = compact.then(|| dialog_style::enter(self.cinema().then(|| self.colors())));
        let fill = if let Some(c) = dialog_style::current() {
            let color = if recording {
                c.alert()
            } else if !p.writable {
                c.dim
            } else if toggle.is_some() {
                c.mint()
            } else {
                c.accent
            };
            rgb(tint(color, c.base, if c.light() { 68 } else { 58 })).into()
        } else if recording {
            shade(0xb87545, 0x9a4935)
        } else if !p.writable {
            shade(0x696969, 0x414141)
        } else if toggle.is_some() {
            shade(0x71a1dc, 0x395b83)
        } else {
            shade(0x587494, 0x384b67)
        };
        let meter=div().relative().flex_1().min_w_0().h(px(if compact {15.}else{18.}))
            .border_1().border_color(dialog_style::edge(BLACK)).rounded(px(3.))
            .bg(dialog_style::entry(0x161617)).overflow_hidden()
            .child(div().absolute().left_0().top_0().bottom_0().w(relative(unit)).bg(fill))
            .child(canvas(|_,_,_|(),move|b,_,_,_|write.set((b.origin.x.into(),b.size.width.into()))).size_full())
            .when(movable,|b|b.cursor_crosshair().on_mouse_down(MouseButton::Left,cx.listener(move|v,e:&MouseDownEvent,_,cx|{
                cx.stop_propagation();
                if let Some(panel)=v.inspector.as_mut(){panel.blur();}
                if let Some(n)=if !recording && (e.modifiers.control||e.modifiers.platform){Some(normal)}else{toggle}{
                    if recording {v.port_gesture(&id,&sid,index,if n>pmin{1.}else{0.},false);}
                    else {v.send(Action::Console(json!({"op":"console.value","route":id,"slot":sid,"index":index,"value":n})));}
                }else{
                    let (x,width)=read.get();
                    let span=width.max(1.)*if e.modifiers.shift{10.}else{1.};
                    let left=if e.modifiers.shift{f32::from(e.position.x)-unit*span}else{x};
                    let mut motion=Motion::Control{route:id.clone(),slot:sid.clone(),index,left,span,recording,preview:f64::from(unit)};
                    motion.drag(v,e.position,false);
                    v.gesture=Some(Gesture::Inspector(motion));
                }
                cx.notify()
            })));
        let route = route.to_owned();
        let slot = slot.to_owned();
        let text = if p.entry_steps > 0 {
            format!("{:.0}", p.value * f64::from(p.entry_steps))
        } else {
            (p.value as f32).to_string()
        };
        let label_filter = p.label.clone();
        let enabled = p.automation.is_some();
        let param_route = route.clone();
        let param_slot = slot.clone();
        let active = p.automation.as_ref().is_some_and(|a| a.play);
        pack()
            .when(enabled, |b| {
                b.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.reveal_parameter(&param_route, &param_slot, index, true);
                        cx.notify()
                    }),
                )
            })
            .flex_none()
            .h(px(if compact { 21. } else { 23. }))
            .px_1()
            .child(
                pack()
                    .when(!compact, |b| {
                        b.child(self.mixer_button(cx, &route, &slot, p))
                    })
                    .child(
                        label(
                            if compact && active {
                                format!("▶ {}", p.label)
                            } else {
                                p.label.clone()
                            },
                            if active {
                                GREEN
                            } else if p.writable {
                                INK
                            } else {
                                MUTED
                            },
                        )
                        .truncate()
                        .flex_1()
                        .min_w_0(),
                    )
                    .when(
                        enabled && !compact && self.inline_slot(&route, &slot).is_some(),
                        |b| b.child(self.mode_button(cx, &route, &slot, p)),
                    )
                    .when(enabled && !compact, |b| {
                        b.child(self.line_button(cx, &route, &slot, p))
                    })
                    .w(if compact {
                        px(97.).into()
                    } else {
                        relative(0.38)
                    })
                    .flex_none(),
            )
            .child(meter)
            .child(
                label(value, if input.is_some() { GREEN } else { INK })
                    .text_size(px(11.))
                    .px_1()
                    .bg(if input.is_some() {
                        dialog_style::selected(0x0d1520)
                    } else {
                        dialog_style::entry(0x222222)
                    })
                    .truncate()
                    .w(px(if compact { 62. } else { 93. }))
                    .flex_none()
                    .when(p.writable && self.fader_pass().is_none(), |b| {
                        b.cursor_pointer()
                            .hover(|b| b.bg(dialog_style::hover(0x42546a)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    cx.stop_propagation();
                                    if v.inspector
                                        .as_ref()
                                        .is_none_or(|p| !p.matches(&route, &slot))
                                        && v.open_panel(&route, &slot, "").is_err()
                                    {
                                        return;
                                    }
                                    if let Some(p) = v.inspector.as_mut() {
                                        if compact {
                                            p.query = label_filter.clone();
                                        }
                                        p.error = None;
                                        p.input = Some(Input::Value {
                                            index,
                                            text: text.clone(),
                                            replace: true,
                                        });
                                    }
                                    cx.notify();
                                }),
                            )
                    }),
            )
    }
}

impl Panel {
    pub(super) fn window(&self, v: &Live, cx: &Context<Live>) -> Stateful<Div> {
        let route = self.route.clone();
        let slot = self.slot.clone();
        // An element-id scope for every panel keeps buttons, focus and scroll
        // positions independent, including duplicate instances of the same LV2.
        div()
            .id(SharedString::from(format!("editor-{route}-{slot}")))
            .absolute()
            .inset_0()
            .child(self.render_panel(v, cx).capture_any_mouse_down(cx.listener(
                move |v, _, _, cx| {
                    v.front_panel(&route, &slot);
                    cx.notify()
                },
            )))
    }
    fn render_panel(&self, v: &Live, cx: &Context<Live>) -> Div {
        let Some(s) = v.state.as_ref() else {
            return div();
        };
        let Some((r, fx)) = self.instance(s) else {
            return div();
        };
        let graph = v.displays.get(s, &fx.id);
        let meters = if fx.meters.is_empty() {
            0.
        } else {
            (fx.meters.len().min(5) as f32 * 42.).max(95.)
        };
        let full_width = if graph.is_some() { 668. } else { 525. };
        let width = (v.dimensions.0 - 8.).clamp(240., full_width + meters);
        let height = (fx.controls.len() as f32 * 23. + 90.)
            .max(if self.presets.is_some() { 259. } else { 0. })
            .clamp(if graph.is_some() { 256. } else { 157. }, 487.)
            .min((v.dimensions.1 - 40.).max(96.));
        let probe = v.probe.matches(&r.id, &fx.id) && self.presets.is_none();
        let extra = if probe {
            (v.dimensions.1 - 40. - height.min(162.)).clamp(0., 286.)
        } else {
            0.
        };
        let height = (height + extra).min((v.dimensions.1 - 40.).max(96.));
        let origin = point(
            self.position
                .x
                .clamp(px(4.), px((v.dimensions.0 - width - 4.).max(4.))),
            self.position
                .y
                .clamp(px(30.), px((v.dimensions.1 - height - 4.).max(30.))),
        );
        let route = r.id.clone();
        let slot = fx.id.clone();
        let enabled = fx.enabled;
        let name = if fx.alias.is_empty() {
            fx.name.clone()
        } else {
            format!("{}  ·  {}", fx.alias, fx.name)
        };
        let title = pack()
            .w_full()
            .h(px(26.))
            .flex_none()
            .px_1()
            .bg(
                if v.inspector
                    .as_ref()
                    .is_some_and(|p| p.matches(&r.id, &fx.id))
                {
                    dialog_style::selected(0x30363c)
                } else {
                    dialog_style::raised(0x28292b)
                },
            )
            .child(tool(
                cx,
                "inspector-enable",
                if enabled {
                    crate::tr("Вкл")
                } else {
                    crate::tr("Обход")
                },
                enabled,
                move |v, _, _| {
                    v.send(Action::Console(
                        json!({"op":"console.enable","route":route,"slot":slot,"enabled":!enabled}),
                    ));
                },
            ))
            .child(
                label(
                    if fx.latency > 0 {
                        crate::i18n::message(
                            "{:.1} мс  ·  {}  ·  {}",
                            &[
                                format_args!(
                                    "{:.1}",
                                    fx.latency as f64 * 1000. / s.model.rate as f64
                                ),
                                format_args!("{}", r.name),
                                format_args!("{}", name),
                            ],
                        )
                    } else {
                        format!("{}    ·    {}", r.name, name)
                    },
                    INK,
                )
                .truncate()
                .flex_1()
                .min_w_0()
                .pl_1()
                .cursor_move()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        if let Some(p) = v.inspector.as_mut() {
                            p.blur();
                        }
                        v.gesture = Some(Gesture::Inspector(Motion::Slide(e.position - origin)));
                        cx.notify()
                    }),
                ),
            )
            .when(!fx.uri.is_empty() && !fx.controls.is_empty(), |title| {
                title.child(self.preset_button(s, fx, cx, width))
            })
            .when(native_ui::supported(fx), |title| {
                let route = r.id.clone();
                let slot = fx.id.clone();
                title.child(tool(
                    cx,
                    "native-ui",
                    if fx.windows {
                        crate::tr("Окно VST")
                    } else if fx.vst3 {
                        crate::tr("Окно VST3")
                    } else {
                        crate::tr("Окно LV2")
                    },
                    false,
                    move |v, _, _| {
                        if let Err(message) = v.native_editor(&route, &slot, true) {
                            v.status = message;
                        }
                    },
                ))
            })
            .when(fx.pins.is_some(), |title| {
                let route = r.id.clone();
                let slot = fx.id.clone();
                title.child(tool(
                    cx,
                    "inspector-pins",
                    crate::tr("Порты"),
                    false,
                    move |v, _, _| v.open_pins(&route, &slot),
                ))
            })
            .child(tool(cx, "inspector-close", "×", false, |v, _, _| {
                v.inspector = v.other_panels.pop()
            }));
        if let Some(picker) = &self.presets {
            return picker.draw(
                cx,
                fx,
                s,
                Bounds::new(origin, size(px(width), px(height))),
                title,
            );
        }
        let controls = fx
            .controls
            .iter()
            .filter(|p| matches(p, &self.query))
            .collect::<Vec<_>>();
        let mut rows = stack()
            .p_1()
            .h_full()
            .flex_1()
            .id(SharedString::from(format!(
                "params-{}-{}",
                fx.id, self.query
            )))
            .overflow_y_scroll();
        if controls.is_empty() {
            rows = rows.child(label(crate::tr("Параметры не найдены"), MUTED).pl_1());
        }
        // Keep a dedicated switch column for plugin families with many
        // toggles. Small panels and filtered searches keep the one-column list.
        let toggles = controls.iter().filter(|p| p.toggle).count();
        let spare = width
            - if meters > 0. && width >= full_width + meters - 1. {
                meters
            } else {
                0.
            }
            - if width > 575. && graph.is_some() {
                156.
            } else {
                0.
            };
        let separate =
            self.query.is_empty() && spare >= 490. && toggles >= 3 && toggles < controls.len();
        let mut switches = stack()
            .p_1()
            .w(px(141.))
            .flex_none()
            .h_full()
            .id("editor-switches")
            .overflow_y_scroll();
        for p in &controls {
            if separate && p.toggle {
                switches = switches.child(v.switch_row(cx, &r.id, &fx.id, p));
            } else {
                rows = rows.child(v.parameter_row(cx, &r.id, &fx.id, p, false));
            }
        }
        let mut body = pack()
            .items_start()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when(separate, |b| b.child(switches))
            .child(rows);
        if width > 575. {
            body = v.displays.watch(body, r, fx);
        }
        if width > 575.
            && let Some((image, ratio)) = graph
        {
            body = body.child(
                div()
                    .flex_none()
                    .mt_1()
                    .mr_1()
                    .w(px(150.))
                    .h(px((150. * ratio).min(height - 82.)))
                    .bg(rgb(BLACK))
                    .child(img(image.clone()).size_full()),
            );
        }
        if meters > 0. && width >= full_width + meters - 1. {
            let mut section = pack()
                .flex_none()
                .w(px(meters))
                .h_full()
                .id("live-outputs")
                .overflow_x_scroll()
                .px_1();
            for meta in &fx.meters {
                let read = self
                    .ports
                    .iter()
                    .find(|(port, _)| *port == meta.index)
                    .map(|p| p.1);
                let normalized = read.map_or(0., |p| {
                    if meta.max > meta.min {
                        ((p - meta.min) / (meta.max - meta.min)).clamp(0., 1.)
                    } else {
                        0.
                    }
                });
                let title = match meta.label.as_str() {
                    "Gain Reduction" => "GR",
                    "Input Level" => crate::tr("Вход"),
                    "Output Level" => crate::tr("Выход"),
                    name => name,
                };
                let db = matches!(
                    meta.label.as_str(),
                    "Gain Reduction" | "Input Level" | "Output Level"
                ) && fx.uri.starts_with("urn:ardour:a-");
                let color = if meta.label == "Gain Reduction" {
                    if v.cinema() && v.colors().light() {
                        0xb47c10
                    } else {
                        0xe5bb55
                    }
                } else if db && read.is_some_and(|p| p >= 0.) {
                    if v.cinema() {
                        v.colors().alert()
                    } else {
                        0xea524b
                    }
                } else if v.cinema() {
                    v.colors().mint()
                } else {
                    0x70b398
                };
                let value = read.map_or_else(
                    || "—".to_string(),
                    |n| {
                        if db && n <= -100. {
                            "−∞".into()
                        } else if n.abs() >= 1000. {
                            format!("{:.1}k", n / 1000.)
                        } else {
                            format!("{n:.1}")
                        }
                    },
                );
                section = section.child(
                    stack()
                        .flex_none()
                        .w(px(40.))
                        .h_full()
                        .items_center()
                        .py_1()
                        .child(
                            label(title.to_owned(), INK)
                                .w_full()
                                .truncate()
                                .text_center()
                                .text_size(px(10.)),
                        )
                        .child(
                            div()
                                .mt_1()
                                .w(px(16.))
                                .flex_1()
                                .bg(dialog_style::entry(0x161717))
                                .border_1()
                                .border_color(dialog_style::edge(0x101010))
                                .flex()
                                .items_end()
                                .child(div().w_full().h(relative(normalized)).bg(rgb(color))),
                        )
                        .child(label(value, INK).text_size(px(10.)).mt_1())
                        .child(label(if db { "dB" } else { "" }, MUTED).text_size(px(9.))),
                );
            }
            body = body.child(section);
        }
        let editing = matches!(self.input, Some(Input::Filter));
        let filter = if self.query.is_empty() && !editing {
            crate::tr("Поиск параметра    Ctrl+F").into()
        } else {
            format!("{}{}", self.query, if editing { "│" } else { "" })
        };
        let bar = pack()
            .px_1()
            .child(
                tool(
                    cx,
                    "auto-touch",
                    crate::tr("А при касании"),
                    v.views.current.follow_knob,
                    |v, _, _| v.change(|p| p.follow_knob = !p.follow_knob),
                )
                .flex_none(),
            )
            .h(px(26.))
            .flex_none()
            .child(label(
                crate::i18n::message(
                    "Управление   {}/{}   ",
                    &[
                        format_args!("{}", controls.len()),
                        format_args!("{}", fx.controls.len()),
                    ],
                ),
                MUTED,
            ))
            .child(
                label(filter, if editing { GREEN } else { INK })
                    .bg(dialog_style::entry(0x141414))
                    .rounded(px(3.))
                    .px_1()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, _, cx| {
                            if let Some(p) = v.inspector.as_mut() {
                                p.error = None;
                                p.input = Some(Input::Filter);
                            }
                            cx.notify()
                        }),
                    ),
            )
            .when(
                fx.kind == "fx" && !fx.uri.is_empty() && !fx.vst3 && !fx.windows,
                |bar| {
                    let route = r.id.clone();
                    let slot = fx.id.clone();
                    bar.child(tool(
                        cx,
                        "inspector-response",
                        crate::tr("АЧХ"),
                        probe,
                        move |v, _, _| {
                            v.probe.toggle(&route, &slot);
                        },
                    ))
                },
            )
            .child(tool(
                cx,
                "inspector-clear",
                crate::tr("Очистить"),
                false,
                |v, _, _| {
                    if let Some(p) = v.inspector.as_mut() {
                        p.query.clear();
                        p.blur();
                    }
                },
            ));
        let hint = if let Some(e) = &self.error {
            e.clone()
        } else if let Some(Input::Value { index, .. }) = self.input
            && let Some(p) = fx.controls.iter().find(|p| p.index == index)
        {
            crate::i18n::message(
                "{}   [{} … {}]    Enter — применить    Esc — отменить",
                &[
                    format_args!("{}", p.label),
                    format_args!("{}", p.min),
                    format_args!("{}", p.max),
                ],
            )
        } else {
            crate::tr(
                "М — микшер    A — автоматизация    Shift — точно    Ctrl — сброс    Число — ввод",
            )
            .into()
        };
        stack()
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(px(width))
            .h(px(height))
            .occlude()
            .bg(dialog_style::panel(BAR))
            .border_1()
            .border_color(dialog_style::edge(0x0d0e0e))
            .rounded(px(5.))
            .overflow_hidden()
            .shadow_lg()
            .child(title)
            .child(bar)
            .child(body)
            .when(extra > 45., |b| {
                b.child(v.probe.draw(cx, origin.x.into(), width, extra))
            })
            .child(
                if fx.kind == "fx"
                    && self.input.is_none()
                    && self.error.is_none()
                    && width >= 310.
                    && fx.controls.iter().any(|p| p.automation.is_some())
                {
                    v.group_bar(cx, &r.id, &fx.id, width)
                } else {
                    label(hint, if self.error.is_some() { GOLD } else { MUTED })
                        .truncate()
                        .px_2()
                        .text_size(px(11.))
                        .flex_none()
                        .h(px(22.))
                },
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                if matches!(v.gesture, Some(Gesture::Inspector(_))) && e.dragging() {
                    v.drag(e.position, false);
                    cx.notify()
                }
            }))
            .on_mouse_down_out(cx.listener({
                let id = r.id.clone();
                let slot = fx.id.clone();
                move |v, _, _, cx| {
                    if let Some(p) = v.inspector.as_mut().filter(|p| p.matches(&id, &slot)) {
                        p.blur();
                        cx.notify();
                    }
                }
            }))
    }
}
#[cfg(test)]
mod tests {
    use super::{Parameter, matches, number};
    #[test]
    fn plugin_units_and_search() {
        let mut p = Parameter {
            entry_steps: 0,
            increments: [0.; 2],
            label: "Threshold · Left".into(),
            index: 5,
            value: 0.,
            unit: 1.,
            min: -60.,
            max: 0.,
            normal: 0.,
            integer: false,
            toggle: false,
            writable: true,
            display: "0 dB".into(),
            automation: None,
        };
        assert!(matches(&p, "le THR"));
        assert!(!matches(&p, "right thr"));
        assert_eq!(number("−12,45", &p), Ok(-12.45));
        for v in ["nan", "inf", "1", "-61", "-7dB"] {
            assert!(number(v, &p).is_err());
        }
        p.integer = true;
        assert!(number("-7.2", &p).is_err());
        p.toggle = true;
        assert!(number("-4", &p).is_err());
        assert_eq!(number("-60", &p), Ok(-60.));
        p.integer = false;
        p.toggle = false;
        p.min = 0.;
        p.max = 1.;
        p.entry_steps = 500;
        assert_eq!(number("20", &p), Ok(0.04));
        assert_eq!(number("500", &p), Ok(1.));
        assert!(number("20,5", &p).is_err());
        assert!(number("501", &p).is_err());
        assert!(number("-1", &p).is_err());
    }
}
