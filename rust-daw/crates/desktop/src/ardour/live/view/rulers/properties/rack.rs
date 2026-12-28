// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-06. Region inserts and controls in the property sheet. Keep the
//! original property draft separate from immediate, undoable FX edits.
use super::*;
use daw_control::engine::{Effect, Parameter};

#[derive(Clone, Default)]
pub(super) struct Rack {
    slots: Vec<Slot>,
    selected: Option<String>,
    chain_top: usize,
    open: bool,
    picker: bool,
    query: String,
    row: usize,
    top: usize,
    number: Option<String>,
    pub(super) pending: bool,
    request: Option<Reply>,
    notice: String,
    history: i8,
    depth: usize,
    redo: usize,
}
impl Rack {
    fn index(&self) -> Option<usize> {
        self.slots
            .iter()
            .position(|p| Some(&p.id) == self.selected.as_ref())
    }
    fn current(&self) -> Option<&Slot> {
        self.slots.get(self.index()?)
    }
    fn port(&self) -> Option<&Parameter> {
        self.current()?.controls.get(self.row)
    }
    fn select(&mut self, n: usize) {
        self.selected = self.slots.get(n).map(|p| p.id.clone());
        self.chain_top = self.chain_top.min(n).max(n.saturating_sub(5));
        self.reset();
    }
    fn reset(&mut self) {
        self.row = 0;
        self.top = 0;
        self.number = None;
        self.query.clear();
        self.notice.clear();
    }
    fn focus(&mut self, n: usize) {
        self.row = n;
        self.top = self.top.min(n).max(n.saturating_sub(8));
        self.number = None;
    }
    fn matches<'a>(&self, s: &'a State, layout: &Layout) -> Vec<&'a Effect> {
        s.music
            .effects
            .iter()
            .filter(|e| {
                !layout.hidden(e.key)
                    && e.format == "LV2"
                    && !e.uri.contains("/lv2/sc_")
                    && patchbay::accepts(e, &self.query)
            })
            .collect()
    }
    pub(super) fn status(&self) -> Value {
        json!({"slots":self.slots.iter().map(|s|&s.id).collect::<Vec<_>>(),
        "selection":self.selected,"open":self.open,"picker":self.picker,"query":self.query,
        "row":self.row,"input":self.number,"pending":self.pending,"notice":self.notice,
        "undo":self.depth,"redo":self.redo})
    }
}
impl Panel {
    pub(in super::super) fn fx_open(&self) -> bool {
        self.rack.open
    }
    pub(super) fn read_chain(&mut self, v: &Value) {
        let Ok(slots) = serde_json::from_value::<Vec<Slot>>(v["chain"].clone()) else {
            self.error = Some(crate::tr("Не удалось прочитать эффекты области").into());
            return;
        };
        let rack = &mut self.rack;
        let old = rack.index().unwrap_or(0);
        let new = rack.slots.len() < slots.len();
        rack.slots = slots;
        if rack.index().is_none() || new {
            let last = rack.slots.len().saturating_sub(1);
            rack.select(if new { last } else { old.min(last) });
        }
        if let Some(i) = rack.index() {
            rack.chain_top = rack.chain_top.min(i).max(i.saturating_sub(5));
        } else if rack.open {
            rack.picker = true;
        }
    }
    pub(super) fn chain_panel(&self, cx: &Context<Live>) -> Div {
        let rack = &self.rack;
        let mut list = stack()
            .h(px(147.))
            .w_full()
            .overflow_hidden()
            .bg(dialog_style::entry(BLACK))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    if e.click_count == 2 {
                        v.choose_region_fx();
                        cx.notify()
                    }
                    cx.stop_propagation();
                }),
            )
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                if let Some(p) = v.property_panel() {
                    let r = &mut p.rack;
                    let up = e.delta.pixel_delta(px(24.)).y > px(0.);
                    r.chain_top = r
                        .chain_top
                        .saturating_add_signed(if up { -1 } else { 1 })
                        .min(r.slots.len().saturating_sub(6));
                    cx.notify();
                }
                cx.stop_propagation();
            }));
        for (i, p) in rack.slots.iter().enumerate().skip(rack.chain_top).take(6) {
            let on = rack.index() == Some(i);
            list = list.child(
                label(p.name.clone(), INK)
                    .text_size(px(11.))
                    .text_center()
                    .truncate()
                    .w_full()
                    .flex_none()
                    .h(px(23.))
                    .bg(shade(0x687d53, 0x405036))
                    .border_1()
                    .rounded_sm()
                    .border_color(if on {
                        dialog_style::accent(0xd5a95b)
                    } else {
                        dialog_style::edge(BLACK)
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            if let Some(p) = v.property_panel() {
                                p.rack.select(i);
                                if p.rack.open {
                                    p.rack.picker = false
                                }
                            }
                            if e.click_count == 2 {
                                v.edit_region_fx(!e.modifiers.shift)
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, _, _, cx| {
                            if let Some(p) = v.property_panel() {
                                p.rack.select(i);
                            }
                            v.edit_region_fx(false);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        if rack.slots.is_empty() {
            list = list.child(
                label(crate::tr("Двойной щелчок"), MUTED)
                    .text_size(px(11.))
                    .text_center()
                    .mt_2(),
            );
        }
        let mut tools = pack().h(px(23.));
        for (i, name) in ["+", crate::tr("Откр."), "↑", "↓", "×"].iter().enumerate() {
            let disabled = match (i, rack.index()) {
                (0, _) => rack.slots.len() >= 16,
                (_, None) => true,
                (2, Some(n)) => n == 0,
                (3, Some(n)) => n + 1 >= rack.slots.len(),
                _ => false,
            } || self.locked
                || rack.pending;
            tools = tools.child(
                btn(cx, ("region-fx-action", i), *name, false, move |v, _, _| {
                    if disabled {
                        return;
                    }
                    match i {
                        0 => v.choose_region_fx(),
                        1 => v.edit_region_fx(false),
                        2 | 3 => v.shift_region_fx(i == 3),
                        _ => v.remove_region_fx(),
                    }
                })
                .h(px(21.))
                .px_0()
                .text_size(px(11.))
                .w(px(if i == 1 { 39. } else { 25. }))
                .when(disabled, |b| b.opacity(0.45)),
            );
        }
        stack()
            .w(px(150.))
            .h(px(174.))
            .p(px(1.))
            .bg(dialog_style::entry(BLACK))
            .child(list)
            .child(tools)
    }
}
impl Live {
    #[cfg(target_os = "linux")]
    pub(in super::super::super) fn region_fx_pending(&self) -> bool {
        matches!(self.floating.as_ref().map(|f|&f.menu),Some(Popup::Properties(p)) if p.rack.pending)
    }
    pub(in super::super::super) fn region_slot<'a>(
        f: Option<&'a Floating>,
        region: &str,
        id: &str,
    ) -> Option<&'a Slot> {
        let Popup::Properties(panel) = &f?.menu else {
            return None;
        };
        if panel.id != region || panel.locked || panel.error.is_some() {
            return None;
        }
        panel.rack.slots.iter().find(|p| p.id == id)
    }
    fn show_region_parameter(&mut self) {
        let Some(p) = self.property_panel() else {
            return;
        };
        if p.rack.pending {
            return;
        }
        if p.read() != p.initial {
            p.rack.notice = crate::tr("Сначала примените свойства области").into();
            return;
        }
        let Some(fx) = p.rack.current().cloned() else {
            return;
        };
        let Some(c) = fx.controls.get(p.rack.row) else {
            return;
        };
        let region = p.id.clone();
        let rev = p.rev;
        if self
            .state
            .as_ref()
            .is_none_or(|s| s.snap.version.revision != rev)
        {
            return;
        }
        let show = !self.line_for(&region, &fx.id, c.index);
        match self.choose_region_line(&region, show.then_some((&fx, c))) {
            Ok(()) => self.floating = None,
            Err(e) => {
                if let Some(p) = self.property_panel() {
                    p.rack.notice = e
                }
            }
        }
    }
    fn choose_region_fx(&mut self) {
        let Some(p) = self.property_panel() else {
            return;
        };
        if p.locked || p.rack.pending || p.request.is_some() {
            return;
        }
        p.rack.reset();
        p.rack.open = true;
        p.rack.picker = true;
    }
    fn edit_region_fx(&mut self, native: bool) {
        let Some(p) = self.property_panel() else {
            return;
        };
        let Some(slot) = p.rack.current().cloned() else {
            return;
        };
        let id = p.id.clone();
        let try_window = native && !p.locked;
        p.rack.reset();
        p.rack.picker = false;
        p.rack.open = true;
        if try_window
            && self.preferred_window(&slot)
            && let Err(e) = self.native_editor(&format!("region:{id}"), &slot.id, true)
            && let Some(p) = self.property_panel()
        {
            p.rack.notice = e
        }
    }
    fn shift_region_fx(&mut self, down: bool) {
        let Some(p) = self.property_panel() else {
            return;
        };
        let Some(i) = p.rack.index() else { return };
        let at = i.saturating_add_signed(if down { 1 } else { -1 });
        if at == i || at >= p.rack.slots.len() {
            return;
        }
        self.change_region_fx(json!({"op":"clip.fx_move","target":at}));
    }
    fn remove_region_fx(&mut self) {
        self.change_region_fx(json!({"op":"clip.fx_remove"}));
    }
    fn change_region_fx(&mut self, mut a: Value) {
        let Some(p) = self.property_panel() else {
            return;
        };
        a["region"] = json!(p.id);
        if a["op"] != "clip.fx_insert" && a["op"] != "clip.fx_fade" {
            a["slot"] = json!(p.rack.selected);
        }
        self.issue_region_fx(Action::Clip(a), 0);
    }
    pub(in super::super::super) fn issue_region_fx(&mut self, cmd: Action, history: i8) {
        if self.waiting {
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let rev = s.snap.version.revision;
        let rolling = s.snap.session.transport.rolling || s.punch.is_some();
        let Some(p) = self.property_panel() else {
            return;
        };
        if p.rack.pending || p.locked || p.request.is_some() || p.error.is_some() {
            return;
        }
        if rolling {
            p.rack.notice = crate::tr("Остановите воспроизведение").into();
            return;
        }
        if p.rev != rev {
            p.error = Some(crate::tr("Область изменилась. Откройте её снова").into());
            return;
        }
        if history < 0 && p.rack.depth == 0 || history > 0 && p.rack.redo == 0 {
            return;
        }
        p.rack.history = history;
        p.rack.pending = true;
        p.rack.notice.clear();
        self.send(cmd);
    }
    pub(super) fn refresh_region_chain(&mut self) -> bool {
        if self.waiting
            || !matches!(self.floating.as_ref().map(|f|&f.menu),Some(Popup::Properties(p)) if p.rack.pending)
        {
            return false;
        }
        let tx = self.tx.clone();
        let revision = self.state.as_ref().map(|s| s.snap.version.revision);
        let Some(p) = self.property_panel() else {
            return false;
        };
        if let Some(rx) = &p.rack.request {
            let result = match rx.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(_) => Err(crate::tr("Хост недоступен").into()),
            };
            p.rack.request = None;
            p.rack.pending = false;
            match result {
                Ok(v) if v["revision"] == p.rev + 1 && v["region"] == p.id => {
                    p.rev += 1;
                    p.read_chain(&v);
                    let rack = &mut p.rack;
                    if rack.history < 0 {
                        rack.depth -= 1;
                        rack.redo += 1
                    } else {
                        rack.depth += 1;
                        if rack.history > 0 {
                            rack.redo -= 1
                        } else {
                            rack.redo = 0
                        }
                    }
                    rack.number = None;
                }
                _ => p.error = Some(crate::tr("Цепочка изменилась. Откройте область снова").into()),
            }
            return true;
        }
        if revision == Some(p.rev) {
            p.rack.pending = false;
            p.rack.notice = crate::tr("Без изменений. Проверьте параметр и каналы").into();
            return true;
        }
        let (reply, rx) = mpsc::channel();
        if tx
            .try_send(Action::Remote((
                "clip.fx_list".into(),
                json!({"region":p.id}),
                reply,
            )))
            .is_ok()
        {
            p.rack.request = Some(Rc::new(rx));
        }
        false
    }
}
impl Live {
    fn choose_row(&mut self, n: usize, apply: bool) {
        if let Some(p) = self.property_panel() {
            p.rack.focus(n)
        }
        if !apply {
            return;
        }
        self.commit_fx_row();
    }
    fn commit_fx_row(&mut self) {
        let Some(s) = self.state.as_ref() else { return };
        let Some(Floating {
            menu: Popup::Properties(p),
            ..
        }) = &self.floating
        else {
            return;
        };
        let rack = &p.rack;
        if rack.picker {
            let Some(fx) = rack.matches(s, &self.views.current).get(rack.row).copied() else {
                return;
            };
            let uri = fx.uri.clone();
            self.change_region_fx(json!({"op":"clip.fx_insert","uri":uri}));
        } else if let Some(c) = rack.port() {
            let val = if c.toggle {
                if c.value == c.min { c.max } else { c.min }
            } else if let Some(n) = &rack.number {
                let Ok(val) = n.replace(',', ".").parse::<f64>() else {
                    return;
                };
                if !val.is_finite() || !(c.min..=c.max).contains(&val) {
                    return;
                }
                val
            } else {
                return;
            };
            self.change_region_fx(
                json!({"op":"clip.fx_values","indices":[c.index],"values":[val]}),
            );
        }
    }
    fn fx_scroll(&mut self, delta: isize) {
        let Some(Floating {
            menu: Popup::Properties(p),
            ..
        }) = &mut self.floating
        else {
            return;
        };
        let r = &mut p.rack;
        let len = if r.picker {
            self.state
                .as_ref()
                .map_or(0, |s| r.matches(s, &self.views.current).len())
        } else {
            r.current().map_or(0, |p| p.controls.len())
        };
        r.focus(
            r.row
                .saturating_add_signed(delta)
                .min(len.saturating_sub(1)),
        );
    }
    pub(in super::super) fn fx_key(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let Some(p) = self.property_panel() else {
            return;
        };
        let rack = &mut p.rack;
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        match key {
            "escape" => {
                if rack.number.take().is_none() {
                    rack.open = false;
                    rack.picker = false;
                    rack.reset();
                }
            }
            "z" | "я" if ctrl && !k.modifiers.shift => self.issue_region_fx(Action::Undo, -1),
            "r" | "к" | "z" | "я" if ctrl => self.issue_region_fx(Action::Redo, 1),
            "a" | "ф" if ctrl => {
                if rack.picker {
                    rack.reset()
                } else {
                    rack.number = Some(String::new())
                }
            }
            "enter" | "return" | "kp_enter" => self.commit_fx_row(),
            "up" | "down" if k.modifiers.alt => self.shift_region_fx(key == "down"),
            "up" => self.fx_scroll(-1),
            "down" => self.fx_scroll(1),
            "pageup" => self.fx_scroll(-9),
            "pagedown" => self.fx_scroll(9),
            "home" => self.fx_scroll(-10000),
            "end" => self.fx_scroll(10000),
            "left" | "right" if !rack.picker => {
                let Some(c) = rack.port() else { return };
                let delta = if key == "right" { 1. } else { -1. }
                    * if k.modifiers.shift { 0.001 } else { 0.01 };
                let edit = json!({"op":"clip.fx_parameter","index":c.index,"value":(c.unit+delta).clamp(0.,1.)});
                self.change_region_fx(edit);
            }
            "delete" if !rack.picker && rack.number.is_none() => self.remove_region_fx(),
            "backspace" | "delete" => {
                if rack.picker {
                    rack.query.pop();
                    rack.focus(0)
                } else {
                    rack.number.get_or_insert_default().pop();
                }
            }
            _ => {
                let text = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else if key == "space" {
                    Some(" ".into())
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.into()))
                };
                let Some(t) = text else { return };
                if rack.picker {
                    if rack.query.len() + t.len() <= 128 && !t.chars().any(char::is_control) {
                        rack.query.push_str(&t);
                        rack.focus(0)
                    }
                } else if t.chars().all(|c| c.is_ascii_digit() || ".,-+".contains(c)) {
                    let n = rack.number.get_or_insert_default();
                    if n.len() + t.len() <= 20 {
                        n.push_str(&t)
                    }
                }
            }
        }
        cx.notify();
    }
}
impl Panel {
    pub(super) fn fx_dialog(&self, v: &Live, cx: &Context<Live>, f: &Floating) -> Div {
        let r = &self.rack;
        let origin = point(
            px(f.x.clamp(1., (v.dimensions.0 - 605.).max(1.))),
            px(f.y.clamp(1., (v.dimensions.1 - 322.).max(1.))),
        );
        let mut list = stack()
            .w(px(427.))
            .h(px(234.))
            .bg(dialog_style::entry(BLACK))
            .overflow_hidden()
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                v.fx_scroll(if e.delta.pixel_delta(px(24.)).y > px(0.) {
                    -1
                } else {
                    1
                });
                cx.notify();
                cx.stop_propagation();
            }));
        let title = if r.picker {
            if let Some(s) = v.state.as_ref() {
                for (i, p) in r
                    .matches(s, &v.views.current)
                    .into_iter()
                    .enumerate()
                    .skip(r.top)
                    .take(9)
                {
                    list = list.child(
                        row()
                            .h(px(26.))
                            .w_full()
                            .cursor_pointer()
                            .bg(if i == r.row {
                                dialog_style::selected(0x36647a)
                            } else {
                                dialog_style::entry(BLACK)
                            })
                            .px_1()
                            .child(label(p.name.clone(), INK).truncate().w(px(242.)))
                            .child(label(p.maker.clone(), MUTED).truncate().w(px(122.)))
                            .child(label(format!("{} / {}", p.inputs, p.outputs), INK))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                    v.choose_row(i, e.click_count == 2);
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            ),
                    );
                }
            }
            crate::i18n::message("Искать   {}▏", &[format_args!("{}", r.query)])
        } else if let Some(slot) = r.current() {
            for (i, p) in slot.controls.iter().enumerate().skip(r.top).take(9) {
                let on = i == r.row;
                let port = p.index;
                let input = on.then_some(r.number.as_ref()).flatten();
                let display = input.map_or_else(|| p.display.clone(), |s| format!("{s}▏"));
                let start = origin.x + px(197.);
                let toggle = p.toggle;
                let normal = p.normal;
                let bar=div().w(px(127.)).h(px(17.)).bg(dialog_style::entry(0x181818)).cursor_pointer()
                    .child(div().h_full().bg(rgb(0x47638a)).w(px((127.*p.unit.clamp(0.,1.)) as f32)))
                    .on_mouse_down(MouseButton::Left,cx.listener(move|v,e:&MouseDownEvent,_,cx|{
                        v.choose_row(i,false);
                        if toggle {v.commit_fx_row()}
                        else if e.click_count==2 || e.modifiers.control {
                            v.change_region_fx(json!({"op":"clip.fx_values","indices":[port],"values":[normal]}));
                        }else{
                            let u=(f32::from(e.position.x-start)/127.).clamp(0.,1.);
                            v.change_region_fx(json!({"op":"clip.fx_parameter","index":port,"value":u}));
                        }
                        cx.notify();cx.stop_propagation();
                    }));
                list = list.child(
                    row()
                        .h(px(26.))
                        .w_full()
                        .bg(if on {
                            dialog_style::selected(0x385158)
                        } else {
                            dialog_style::entry(BLACK)
                        })
                        .child(
                            label(p.label.clone(), if p.writable { INK } else { MUTED })
                                .truncate()
                                .w(px(188.))
                                .pl_1(),
                        )
                        .child(bar)
                        .child(
                            label(display, if input.is_some() { GOLD } else { INK })
                                .truncate()
                                .text_right()
                                .w(px(110.))
                                .pr_1(),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                v.choose_row(i, toggle && e.click_count == 1);
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                );
            }
            slot.name.clone()
        } else {
            crate::tr("Выберите эффект").into()
        };
        let hint = if let Some(e) = &self.error {
            e.to_owned()
        } else if r.pending {
            crate::tr("Обновляю вставки…").into()
        } else if !r.notice.is_empty() {
            r.notice.clone()
        } else if self.locked {
            crate::tr("Только чтение").into()
        } else if r.picker
            && v.state
                .as_ref()
                .is_some_and(|s| r.matches(s, &v.views.current).is_empty())
        {
            crate::tr("Не найдено. Ctrl+A очищает поиск").into()
        } else if r.picker {
            crate::tr("Двойной щелчок или Enter добавит эффект").into()
        } else if let Some(c) = r.port() {
            crate::i18n::message(
                "{} … {}   ·   ввод числа и Enter",
                &[
                    format_args!("{}", c.min as f32),
                    format_args!("{}", c.max as f32),
                ],
            )
        } else {
            String::new()
        };
        let mut extra = stack().w(px(150.)).child(self.chain_panel(cx));
        if let Some(slot) = r.current()
            && !self.locked
            && native_ui::supported(slot)
        {
            let id = slot.id.clone();
            let route = format!("region:{}", self.id);
            extra = extra.child(
                btn(
                    cx,
                    "region-native",
                    crate::tr("Окно LV2"),
                    false,
                    move |v, _, _| {
                        if let Err(e) = v.native_editor(&route, &id, true)
                            && let Some(p) = v.property_panel()
                        {
                            p.rack.notice = e
                        }
                    },
                )
                .h(px(22.)),
            );
        }
        if !r.picker
            && let Some(slot) = r.current()
            && let Some(c) = r.port()
            && c.automation.is_some()
        {
            let active = v.line_for(&self.id, &slot.id, c.index);
            extra = extra.child(
                btn(
                    cx,
                    "region-line",
                    if active {
                        crate::tr("К усилению")
                    } else {
                        crate::tr("Линия области")
                    },
                    active,
                    |v, _, _| v.show_region_parameter(),
                )
                .h(px(21.)),
            );
        }
        extra = extra.child(
            label(crate::tr("Правки сразу в истории"), MUTED)
                .text_size(px(10.))
                .mt_1()
                .text_center(),
        );
        let title = label(title, INK)
            .truncate()
            .bg(dialog_style::entry(0x151515))
            .w(px(427.))
            .px_1()
            .h(px(23.));
        stack()
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(px(602.))
            .p_2()
            .text_size(px(11.))
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify()
            }))
            .child(
                row().h(px(28.)).gap(px(5.)).child(title).child(
                    label(crate::tr("Эффекты области"), INK)
                        .text_center()
                        .w(px(150.)),
                ),
            )
            .child(row().gap(px(5.)).child(list).child(extra))
            .child(
                row()
                    .gap(px(3.))
                    .h(px(28.))
                    .child(
                        label(
                            hint,
                            if self.error.is_some() || !r.notice.is_empty() {
                                GOLD
                            } else {
                                MUTED
                            },
                        )
                        .flex_1()
                        .truncate(),
                    )
                    .child(
                        btn(cx, "rfx-undo", "↶", false, |v, _, _| {
                            v.issue_region_fx(Action::Undo, -1)
                        })
                        .h(px(22.))
                        .when(r.depth == 0, |b| b.opacity(0.45)),
                    )
                    .child(
                        btn(cx, "rfx-redo", "↷", false, |v, _, _| {
                            v.issue_region_fx(Action::Redo, 1)
                        })
                        .h(px(22.))
                        .when(r.redo == 0, |b| b.opacity(0.45)),
                    )
                    .child(
                        btn(
                            cx,
                            "rfx-commit",
                            if r.picker {
                                crate::tr("Добавить")
                            } else {
                                crate::tr("Ввести")
                            },
                            false,
                            |v, _, _| v.commit_fx_row(),
                        )
                        .h(px(22.)),
                    )
                    .child(
                        btn(
                            cx,
                            "rfx-back",
                            crate::tr("К области"),
                            false,
                            |v, _, _| {
                                if let Some(p) = v.property_panel() {
                                    p.rack.open = false;
                                    p.rack.picker = false;
                                    p.rack.reset()
                                }
                            },
                        )
                        .h(px(22.)),
                    ),
            )
    }
}
