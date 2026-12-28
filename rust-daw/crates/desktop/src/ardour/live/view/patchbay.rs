// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio ports and bundled LV2 inserts in the editor strip and mixer.
use super::*;
use daw_control::engine::Effect;

pub(super) fn sidechain(effect: &Effect) -> bool {
    matches!(
        effect.uri.as_str(),
        "urn:ardour:a-comp"
            | "urn:ardour:a-comp#stereo"
            | "urn:ardour:a-exp"
            | "urn:ardour:a-exp#stereo"
    ) || effect.uri.starts_with("http://lsp-plug.in/plugins/lv2/sc_")
}
pub(super) fn accepts(effect: &Effect, text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let content = plugin_tags::Tags::from(effect).search;
    text.split_whitespace()
        .all(|word| content.contains(&word.to_lowercase()))
}

#[derive(Default)]
pub(super) struct Browser {
    search: HashMap<u16, String>,
    pub index: usize,
    pub scroll: UniformListScrollHandle,
}
impl Browser {
    pub(super) fn with_catalog(effects: &[Effect]) -> Self {
        Self {
            search: effects
                .iter()
                .map(|e| (e.key, plugin_tags::Tags::from(e).search))
                .collect(),
            ..Default::default()
        }
    }
    fn matches(&self, effect: &Effect, lower: &str) -> bool {
        lower.is_empty()
            || self.search.get(&effect.key).map_or_else(
                || accepts(effect, lower),
                |search| lower.split_whitespace().all(|word| search.contains(word)),
            )
    }
    pub(super) fn step(
        &mut self,
        query: &str,
        effects: &[Effect],
        layout: &Layout,
        key: &str,
    ) -> bool {
        let lower = query.to_lowercase();
        let last = effects
            .iter()
            .filter(|e| !layout.hidden(e.key) && self.matches(e, &lower))
            .count()
            .saturating_sub(1);
        self.index = match key {
            "up" => self.index.saturating_sub(1),
            "down" => self.index + 1,
            "pageup" => self.index.saturating_sub(10),
            "pagedown" => self.index + 10,
            "home" => 0,
            "end" => last,
            _ => return false,
        }
        .min(last);
        self.scroll
            .scroll_to_item(self.index, ScrollStrategy::Nearest);
        true
    }
    pub(super) fn status(&self, query: &str, effects: &[Effect], layout: &Layout) -> Value {
        let lower = query.to_lowercase();
        let rows: Vec<_> = effects
            .iter()
            .filter(|e| !layout.hidden(e.key) && self.matches(e, &lower))
            .collect();
        json!({"query":query,"count":rows.len(),"index":self.index,"uri":rows.get(self.index).map(|fx|&fx.uri)})
    }
}
#[derive(Clone, Copy)]
pub(super) struct Side {
    pub input: bool,
    pub midi: bool,
}
impl Side {
    pub(super) fn audio(input: bool) -> Self {
        Self { input, midi: false }
    }
    pub(super) fn resolve(self, r: &Strip) -> Self {
        if self.count(r) == 0 && self.other().count(r) > 0 {
            self.other()
        } else {
            self
        }
    }
    pub(super) fn other(self) -> Self {
        Self {
            midi: !self.midi,
            ..self
        }
    }
    pub(super) fn count(self, r: &Strip) -> u32 {
        match (self.input, self.midi) {
            (true, true) => r.midi_inputs,
            (true, false) => r.inputs,
            (false, true) => r.midi_outputs,
            (false, false) => r.outputs,
        }
    }
    pub(super) fn label(self) -> &'static str {
        if self.midi {
            "MIDI"
        } else {
            crate::tr("Аудио")
        }
    }
}

#[derive(Clone)]
pub(super) enum Picker {
    Pan(String),
    Meter(String, bool, bool),
    MidiFilter(String, bool),
    Record(String),
    Take(String),
    Ports(String, Side, u32),
    Apps(String, Side, u32),
    Matrix(String, Side, usize),
    Automation(String),
    Curve(String, fx_lane::Endpoint, Option<i64>),
    Plugins(String, bool),
    Sends(String),
    Slot(String, String),
    KeySource(String, String),
    Inline(String, String),
}

#[derive(Clone)]
pub(super) struct Insert {
    name: String,
    slot: Option<(String, String)>,
    uri: String,
}
impl Insert {
    pub fn from_slot(route: &str, slot: &Slot) -> Self {
        Self {
            name: slot.name.clone(),
            slot: Some((route.to_owned(), slot.id.clone())),
            uri: String::new(),
        }
    }
    fn new(effect: &Effect) -> Self {
        Self {
            name: effect.name.clone(),
            uri: effect.uri.clone(),
            slot: None,
        }
    }
    fn action(&self, route: &str, post: bool) -> Action {
        Action::Console(json!({"op":"console.insert","uri":self.uri,"route":route,"post":post}))
    }
}
impl Render for Insert {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let sign = if self.slot.is_some() { "↕" } else { "＋" };
        label(format!("{sign} {}", self.name), INK)
            .text_size(px(11.))
            .px_2()
            .py_1()
            .bg(rgb(0x405e39))
            .rounded_sm()
            .shadow_md()
    }
}

impl Live {
    pub(super) fn favorites(&self, cx: &Context<Self>) -> Div {
        let mut group = stack()
            .flex_none()
            .border_t_1()
            .border_color(rgb(BAR))
            .child(
                label(
                    crate::tr("   Избранные   ·   перетащите на канал"),
                    if self.cinema() {
                        self.colors().sub
                    } else {
                        MUTED
                    },
                )
                .h(px(22.))
                .text_size(px(11.))
                .pt(px(3.))
                .truncate(),
            );
        let Some(s) = self.state.as_ref() else {
            return group;
        };
        let mut rows = stack().h(px(147.)).id("favorites-list").overflow_y_scroll();
        for effect in s
            .music
            .effects
            .iter()
            .filter(|e| self.views.current.favorite(e.key))
        {
            let fx = Insert::new(effect);
            let add = fx.clone();
            rows = rows.child(
                label(
                    format!("   ＋   {}", effect.name),
                    if self.cinema() {
                        self.colors().text
                    } else {
                        INK
                    },
                )
                .id(("favorite", effect.key as usize))
                .h(px(21.))
                .flex_none()
                .text_size(px(11.))
                .pt(px(3.))
                .truncate()
                .cursor_pointer()
                .hover(|b| {
                    b.bg(rgb(if self.cinema() {
                        self.colors().hot()
                    } else {
                        0x465640
                    }))
                })
                .on_drag(fx, |fx, _, _, cx| cx.new(|_| fx.clone()))
                .on_click(cx.listener(move |v, e: &ClickEvent, _, cx| {
                    if e.click_count() == 2 && !v.selected.is_empty() {
                        v.send(add.action(&v.selected, false));
                        cx.notify();
                    }
                })),
            );
        }
        group = group.child(rows);
        group
    }
    pub(super) fn can_feed_key(slot: &Slot) -> bool {
        slot.pins.as_ref().is_some_and(|p| {
            !p.manual
                && p.incoming.len() == 1
                && (1..=2).contains(&p.sinks.iter().filter(|(_, key)| *key).count())
                && p.sc.iter().all(Vec::is_empty)
                && p.keys.iter().all(Vec::is_empty)
                && p.external_count.iter().all(|n| *n == 0)
        })
    }
    pub(super) fn apply_effect(
        &mut self,
        route: &str,
        post: bool,
        text: &str,
        index: usize,
    ) -> bool {
        if let Some(e) = self.state.as_ref().and_then(|s| {
            s.music
                .effects
                .iter()
                .filter(|e| !self.views.current.hidden(e.key) && accepts(e, text))
                .nth(index)
        }) {
            self.send(Insert::new(e).action(route, post));
            return true;
        }
        false
    }
    pub(super) fn insert_target(
        &self,
        cx: &Context<Self>,
        id: &str,
        target: &str,
        body: Div,
    ) -> Div {
        let route = id.to_owned();
        let target = target.to_owned();
        // Keep a fixed-size marker. Changing the layout under the pointer
        // during a drag would change the target of the drop itself.
        body.relative().group("slot-drop").child(
            div().absolute().top_0().left_0().right_0().h(px(2.)).bg(rgb(0x9ef794))
                // GPUI only evaluates group_drag_over on children with
                // a hitbox. The direct hover handles the line itself.
                .opacity(0.)
                .drag_over::<Insert>(|style,_,_,_|style.opacity(1.))
                .group_drag_over::<Insert>("slot-drop",|b| b.opacity(1.))
        ).on_drop(cx.listener(move |v,item:&Insert,w,cx| {
            cx.stop_propagation();
            let command=match &item.slot {
                Some((source,slot)) if source == &route && !w.modifiers().control =>
                    json!({"op":"console.place","route":route,"slot":slot,"target":target}),
                Some((_,slot)) =>
                    json!({"op":"console.clone_at","route":route,"slot":slot,"target":target}),
                None => json!({"op":"console.insert_at","route":route,"uri":item.uri,"target":target}),
            };
            v.choose(&route);
            v.send(Action::Console(command));
            cx.notify()
        }))
    }
    pub(super) fn transport_ports(&mut self, record: bool, pos: Point<Pixels>) {
        if let Some(master) = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.master))
        {
            let multi = self.record_targets.first().and_then(|id| {
                self.state.as_ref()?.music.console.iter().find(|r| {
                    &r.id == id && !r.midi_track && (r.inputs > 1 || self.record_targets.len() > 1)
                })
            });
            self.pick(
                if record && let Some(track) = multi {
                    Picker::Ports(track.id.clone(), Side::audio(true), 0)
                } else if record {
                    Picker::Record(master.id.clone())
                } else {
                    Picker::Ports(master.id.clone(), Side::audio(false), 0)
                },
                pos,
            );
            self.send(Action::Ports);
        }
    }
    pub(super) fn port_button(
        &self,
        cx: &Context<Self>,
        route: &str,
        input: bool,
        button: Div,
    ) -> Div {
        let id = route.to_owned();
        let graph = id.clone();
        button
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.choose(&graph);
                    v.pick(
                        Picker::Matrix(graph.clone(), Side::audio(input), 0),
                        e.position,
                    );
                    v.send(Action::Ports);
                    cx.notify()
                }),
            )
            .cursor_pointer()
            .hover(|b| b.bg(rgb(0x51637a)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.choose(&id);
                    v.pick(Picker::Ports(id.clone(), Side::audio(input), 0), e.position);
                    v.send(Action::Ports);
                    cx.notify()
                }),
            )
    }
    pub(super) fn patch_popup(
        &self,
        cx: &Context<Self>,
        picker: &Picker,
        at: Point<Pixels>,
        query: &str,
        browser: &Browser,
    ) -> Div {
        let Some(s) = self.state.as_ref() else {
            return div();
        };
        let id = match picker {
            Picker::Pan(id)
            | Picker::MidiFilter(id, ..)
            | Picker::Meter(id, ..)
            | Picker::Record(id)
            | Picker::Take(id)
            | Picker::Matrix(id, ..)
            | Picker::Apps(id, ..)
            | Picker::Ports(id, ..)
            | Picker::Sends(id)
            | Picker::Plugins(id, ..)
            | Picker::Curve(id, ..)
            | Picker::Automation(id)
            | Picker::KeySource(id, ..)
            | Picker::Inline(id, ..)
            | Picker::Slot(id, ..) => id,
        };
        let Some(route) = s.music.console.iter().find(|r| &r.id == id) else {
            return div();
        };
        let mut entries = Vec::<Div>::new();
        let mut tabs = pack().h(px(25.)).px_1();
        let mut header = String::new();
        let mut title = |name: &str| {
            header = format!("{}    ·    {}", route.name, name);
        };
        let mut plugin_list = None;
        let mut plugin_count = 0;
        let plugins = matches!(picker, Picker::Plugins(..));
        let parameters = matches!(picker, Picker::Automation(..) | Picker::Inline(..));
        let patching = matches!(picker, Picker::Ports(..) | Picker::Apps(..));
        let mut add = |name: String, active: bool, cmd: Action| {
            // A new popup is built after every edit. Keep a single owner
            // command per click, including when a long list is scrolled.
            let cmd = std::cell::RefCell::new(Some(cmd));
            entries.push(
                pack()
                    .h(px(25.))
                    .px_1()
                    .cursor_pointer()
                    .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                    .child(
                        label(if active { "✓" } else { "" }, GREEN)
                            .w(px(18.))
                            .flex_none(),
                    )
                    .child(label(name, INK).truncate().text_size(px(12.)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if !patching || !e.modifiers.shift {
                                v.floating = None;
                            }
                            if let Some(cmd) = cmd.take() {
                                v.patch_selected(cmd, e.modifiers.control, e.modifiers.alt)
                            }
                            cx.notify()
                        }),
                    ),
            );
        };
        match picker {
            Picker::MidiFilter(_, input) => {
                let Some(filters) = &route.midi_filter else {
                    return div();
                };
                title(crate::tr("Каналы MIDI"));
                for (capture, text) in [
                    (true, crate::tr("Вход до записи")),
                    (false, crate::tr("Воспроизведение")),
                ] {
                    let pick = Picker::MidiFilter(id.clone(), capture);
                    tabs = tabs.child(
                        tool(
                            cx,
                            ("midi-source", capture as usize),
                            text,
                            capture == *input,
                            move |v, _, _| v.pick(pick.clone(), at),
                        )
                        .flex_1(),
                    );
                }
                let selection = if *input {
                    &filters.input
                } else {
                    &filters.playback
                };
                let source = if *input { "input" } else { "playback" };
                let mask = if selection.mode == "all" {
                    u16::MAX
                } else {
                    selection.mask
                };
                let write = |route: &str, mode: &str, mask: u16| {
                    Action::Console(json!({
                        "op":"console.midi_filter","route":route,"source":source,"mode":mode,"mask":mask
                    }))
                };
                let mut modes = pack().h(px(25.)).px_1();
                for (mode, text, target) in [
                    ("all", crate::tr("Все"), u16::MAX),
                    ("filter", crate::tr("Пропускать"), mask),
                    (
                        "force",
                        crate::tr("Перевести на"),
                        1 << mask.max(1).trailing_zeros(),
                    ),
                ] {
                    let action = write(id, mode, target);
                    modes = modes.child(
                        tool(cx, mode, text, selection.mode == mode, move |v, _, _| {
                            if !v.waiting {
                                v.send(action.clone());
                            }
                        })
                        .flex_1(),
                    );
                }
                entries.push(modes);
                for first in [0, 8] {
                    let mut row = pack().h(px(25.)).px_1();
                    for i in first..first + 8 {
                        let bit = 1u16 << i;
                        let force = selection.mode == "force";
                        let single = write(id, if force { "force" } else { "filter" }, bit);
                        let toggle = write(id, "filter", mask ^ bit);
                        let choose = force || selection.mode == "all";
                        row = row.child(
                            tool(
                                cx,
                                ("midi-channel", i as usize),
                                (i + 1).to_string(),
                                mask & bit != 0,
                                move |v, w, _| {
                                    if !v.waiting {
                                        v.send(if choose || w.modifiers().shift {
                                            single.clone()
                                        } else {
                                            toggle.clone()
                                        });
                                    }
                                },
                            )
                            .flex_1(),
                        );
                    }
                    entries.push(row);
                }
                let hint = match selection.mode.as_str() {
                    "all" => crate::tr("Нажмите номер, чтобы оставить один канал"),
                    "force" => crate::tr("Ноты и контроллеры пойдут на один канал"),
                    _ if mask == 0 => crate::tr("Ни один канал не проходит"),
                    _ => crate::tr("Shift и номер оставят один канал"),
                };
                entries.push(label(hint, MUTED).pl_1().text_size(px(11.)).h(px(25.)));
                if !*input && let Some(chase) = &route.midi_chase {
                    let action = Action::Console(json!({
                        "op":"console.midi_chase","route":id,"enabled":!chase.enabled
                    }));
                    let button = tool(
                        cx,
                        "midi-chase",
                        crate::tr("Подхват нот с середины"),
                        chase.enabled,
                        move |v, _, _| {
                            if !v.waiting {
                                v.send(action.clone());
                            }
                        },
                    );
                    entries.push(pack().h(px(25.)).px_1().child(button.flex_1()));
                    if !chase.available {
                        entries.push(
                            label(crate::tr("Подхват выключен в движке"), MUTED)
                                .pl_1()
                                .text_size(px(11.))
                                .h(px(25.)),
                        );
                    }
                }
            }
            Picker::Meter(_, all, expanded) => {
                title(if *all {
                    crate::tr("Все индикаторы")
                } else {
                    crate::tr("Точка измерения")
                });
                tabs = tabs.child(
                    label(
                        if *all {
                            crate::tr("Сразу на всех полосах")
                        } else {
                            crate::tr("Ctrl+Shift · на всех полосах")
                        },
                        MUTED,
                    )
                    .text_size(px(11.)),
                );
                if !expanded {
                    let pick = Picker::Meter(id.clone(), *all, true);
                    tabs = tabs.child(
                        tool(
                            cx,
                            "meter-mode",
                            crate::tr("Шкала…"),
                            false,
                            move |v, _, _| v.pick(pick.clone(), at),
                        )
                        .text_size(px(11.)),
                    );
                }
                for (key, name) in [
                    ("input", crate::tr("Вход")),
                    ("pre", crate::tr("Предфейдер")),
                    ("post", crate::tr("Послефейдер")),
                    ("output", crate::tr("Выход")),
                    ("custom", crate::tr("На заказ · в цепочке")),
                ] {
                    add(
                        name.into(),
                        route.meter_point == key,
                        Action::Console(
                            json!({"op":"console.meter_point","route":id,"point":key,"all":all}),
                        ),
                    );
                }
                if *expanded {
                    if !*all {
                        title(crate::tr("Измеритель"));
                    }
                    let mut current = "";
                    for (tag, name) in meters::NAMES {
                        let name = crate::tr(name);
                        if tag == route.meter_type {
                            current = name;
                        }
                        add(
                            name.into(),
                            route.meter_type == tag,
                            Action::Console(
                                json!({"op":"console.meter_type","route":id,"type":tag,"scope":if *all{"all"}else{"strip"}}),
                            ),
                        );
                    }
                    if !current.is_empty() && !*all {
                        for (scope, caption) in [
                            ("group", crate::tr("На группу")),
                            ("all", crate::tr("На все полосы")),
                            ("kind", crate::tr("На полосы того же типа")),
                        ] {
                            if scope == "group"
                                && !s.music.groups.iter().any(|g| g.tracks.contains(id))
                            {
                                continue;
                            }
                            add(
                                format!("{caption} · {current}"),
                                false,
                                Action::Console(
                                    json!({"op":"console.meter_type","route":id,"scope":scope,"type":route.meter_type}),
                                ),
                            );
                        }
                    }
                }
            }
            Picker::Pan(_) => {
                title(crate::tr("Панорама"));
                for width in [false, true] {
                    if width && route.width.is_none() {
                        continue;
                    }
                    let target = id.clone();
                    tabs = tabs.child(
                        tool(
                            cx,
                            ("set-pan", width as usize),
                            if width {
                                crate::tr("Ширина…")
                            } else {
                                crate::tr("Положение…")
                            },
                            false,
                            move |v, _, _| {
                                v.floating = None;
                                v.edit_pan(&target, width);
                            },
                        )
                        .flex_1(),
                    );
                }
                for (mode, caption) in [
                    ("balance", crate::tr("Баланс стерео")),
                    ("stereo", crate::tr("Панорама и ширина")),
                ] {
                    add(
                        caption.into(),
                        route.stereo_mode == mode,
                        Action::Console(json!({"op":"console.panner","route":id,"mode":mode})),
                    );
                }
            }
            Picker::Take(_) => {
                title(crate::tr("Режим записи"));
                let target = id.clone();
                let can_arm = !route.master && !route.bus && route.recordable;
                let arm = (self.record_targets.len() > 1 || !self.armed_for(id)) && can_arm;
                tabs = tabs.child(
                    tool(
                        cx,
                        "choose-take",
                        if arm {
                            crate::tr("Дубль на эту дорожку")
                        } else {
                            crate::tr("Новая дорожка")
                        },
                        false,
                        move |v, _, _| {
                            v.floating = None;
                            if let Err(message) = v.set_take_target(if arm { &target } else { "" })
                            {
                                v.status = message;
                            }
                        },
                    )
                    .flex_1(),
                );
                if !route.master && !route.bus && (route.inputs > 0 || route.record_safe) {
                    add(
                        crate::tr("Защита от записи").into(),
                        route.record_safe,
                        Action::Console(
                            json!({"op":"console.record_safe","route":id,"enabled":!route.record_safe}),
                        ),
                    );
                }
                for (mode, caption) in [
                    ("layered", crate::tr("С наслоением")),
                    ("sound_on_sound", crate::tr("Звук на звук")),
                    ("replace", crate::tr("Замена · одна MIDI-дорожка без петли")),
                ] {
                    if mode == "replace" && (route.midi_inputs != 1 || route.bus || route.master) {
                        continue;
                    }
                    add(
                        caption.into(),
                        s.music.record_mode == mode,
                        Action::Music(json!({"op":"transport.record_mode","mode":mode})),
                    );
                }
            }
            Picker::Record(_) => {
                header = crate::tr("Вход для нового дубля").into();
                tabs = tabs.child(tool(
                    cx,
                    "refresh-inputs",
                    crate::tr("Обновить список"),
                    false,
                    |v, _, _| v.send(Action::Ports),
                ));
                for source in &s.ports.inputs {
                    let active = self.input.as_ref() == Some(source);
                    let source = source.clone();
                    entries.push(
                        pack()
                            .h(px(25.))
                            .px_1()
                            .cursor_pointer()
                            .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                            .child(
                                label(if active { "✓" } else { "" }, GREEN)
                                    .w(px(18.))
                                    .flex_none(),
                            )
                            .child(label(source.clone(), INK).truncate().text_size(px(12.)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    cx.stop_propagation();
                                    if v.state.as_ref().is_some_and(|s| {
                                        s.punch.is_none() && s.ports.inputs.contains(&source)
                                    }) {
                                        v.input = Some(source.clone());
                                        v.status = crate::i18n::message(
                                            "Вход записи   ·   {source}",
                                            &[format_args!("{source}")],
                                        );
                                    }
                                    v.floating = None;
                                    cx.notify();
                                }),
                            ),
                    );
                }
            }
            Picker::Curve(_, key, at) => {
                let Some((fx, param, lane)) = key.find(route) else {
                    return div();
                };
                title(&format!("{}  ·  {}", fx.name, param.label));
                if let Some(at) = *at {
                    let span = self.curve_span(id, key).map(|p| p.0);
                    let choice = curve_selection::Selection {
                        route: id.clone(),
                        key: key.clone(),
                        span,
                    };
                    for (mode, caption) in [
                        ("copy", crate::tr("Копировать точки    Ctrl+C")),
                        ("cut", crate::tr("Вырезать точки    Ctrl+X")),
                        ("paste", crate::tr("Вставить здесь    Ctrl+V")),
                        ("delete", crate::tr("Удалить точки    Del")),
                    ] {
                        if let Some(cmd) = choice.edit(mode, at, 0.) {
                            add(caption.into(), false, cmd);
                        }
                    }
                }
                let route = id.clone();
                let target = key.clone();
                tabs = tabs.child(
                    tool(
                        cx,
                        "hide-curve",
                        crate::tr("Скрыть полосу"),
                        false,
                        move |v, _, _| {
                            v.floating = None;
                            let _ = v.show_fx_lane(&route, target.clone(), false);
                        },
                    )
                    .flex_1(),
                );
                if !lane.points.is_empty() {
                    for (mode, caption, on) in [
                        ("manual", crate::tr("Вручную"), !lane.play),
                        ("play", crate::tr("Чтение"), lane.play),
                        ("clear", crate::tr("Очистить точки"), false),
                    ] {
                        add(
                            caption.into(),
                            on,
                            Action::Console(
                                json!({"op":"console.curve_mode","route":id,"slot":key.slot,"index":key.index,"mode":mode}),
                            ),
                        );
                    }
                }
            }
            Picker::Automation(_) => {
                title(if query.is_empty() {
                    crate::tr("Автоматизация · поиск")
                } else {
                    query
                });
                let gain = route
                    .slots
                    .iter()
                    .find(|fx| {
                        fx.kind == "fader"
                            && fx
                                .controls
                                .iter()
                                .any(|p| p.index == 0 && p.automation.is_some())
                    })
                    .map(|s| fx_lane::Endpoint {
                        slot: s.id.clone(),
                        index: 0,
                    });
                if gain.is_some() || s.shapes.lanes.contains_key(id) {
                    let track = id.clone();
                    tabs = tabs.child(
                        tool(
                            cx,
                            "auto-gain",
                            if gain.is_some() {
                                crate::tr("Фейдер")
                            } else {
                                crate::tr("Фейдер   A")
                            },
                            self.has_gain_lane(id)
                                || (gain.is_none() && self.edit.status()["track"] == *id),
                            move |v, _, _| {
                                v.floating = None;
                                v.choose(&track);
                                if let Some(key) = &gain {
                                    let show = !v.has_gain_lane(&track);
                                    if let Err(message) = v.show_fx_lane(&track, key.clone(), show)
                                    {
                                        v.status = message;
                                    }
                                } else {
                                    v.toggle_lane();
                                }
                            },
                        )
                        .flex_1(),
                    );
                }
                for (mode, label) in [
                    ("all", crate::tr("Все")),
                    ("existing", crate::tr("С точками")),
                    ("hide", crate::tr("Скрыть")),
                ] {
                    let track = id.clone();
                    tabs = tabs.child(
                        tool(cx, mode, label, false, move |v, _, _| {
                            v.floating = None;
                            if let Err(message) = v.automation_set(&track, mode) {
                                v.status = message;
                            }
                        })
                        .flex_1(),
                    );
                }
                for (key, mut caption) in self.sorted_controls(route, query) {
                    if query.is_empty()
                        && key.index == 0
                        && key.find(route).is_some_and(|(fx, _, _)| fx.kind == "fader")
                        && !caption.starts_with('↺')
                    {
                        continue;
                    }
                    if self.temp_lane(id) == Some(&key) {
                        caption.insert_str(0, crate::tr("Закрепить · "));
                    }
                    let on = self.views.tracks.automation(id).contains(&key);
                    let track = id.clone();
                    let query = query.to_owned();
                    entries.push(
                        pack()
                            .h(px(25.))
                            .px_1()
                            .cursor_pointer()
                            .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                            .child(
                                label(if on { "✓" } else { "" }, GREEN)
                                    .w(px(18.))
                                    .flex_none(),
                            )
                            .child(label(caption, INK).truncate().text_size(px(12.)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if let Err(message) = v.show_fx_lane(&track, key.clone(), !on) {
                                        v.status = message;
                                    }
                                    if e.modifiers.shift {
                                        v.repeat_automation(track.clone(), at, query.clone());
                                    } else {
                                        v.floating = None;
                                    }
                                    cx.notify();
                                }),
                            ),
                    );
                }
            }
            Picker::Sends(_) => {
                title(crate::tr("Посылы и внешние вставки"));
                let rid = id.clone();
                tabs = tabs.child(
                    tool(
                        cx,
                        "aux-add",
                        crate::tr("＋ Дорожки и шины…"),
                        false,
                        move |v, _, _| v.add_channels(Some(at)),
                    )
                    .flex_1(),
                );
                tabs = tabs.child(tool(
                    cx,
                    "aux-back",
                    crate::tr("Плагины…"),
                    false,
                    move |v, _, _| v.pick(Picker::Plugins(rid.clone(), false), at),
                ));
                for bus in s.music.console.iter().filter(|b| {
                    b.bus && !b.master && !b.foldback && b.inputs > 0 && b.id != route.id
                }) {
                    if route
                        .slots
                        .iter()
                        .any(|slot| slot.aux.as_ref().is_some_and(|a| a.target == bus.id))
                    {
                        continue;
                    }
                    for post in [true, false] {
                        add(
                            format!(
                                "{}    ·    {}",
                                bus.name,
                                if post {
                                    crate::tr("после фейдера")
                                } else {
                                    crate::tr("до фейдера")
                                }
                            ),
                            false,
                            Action::Console(
                                json!({"op":"console.send","route":id,"target":bus.id,"post":post}),
                            ),
                        );
                    }
                }
                if !route.master
                    && !route.foldback
                    && route.midi_inputs == 0
                    && (1..=2).contains(&route.inputs)
                {
                    for post in [true, false] {
                        add(
                            crate::i18n::message(
                                "Внешний JACK  ·  {}",
                                &[format_args!(
                                    "{}",
                                    if post {
                                        crate::tr("после фейдера")
                                    } else {
                                        crate::tr("до фейдера")
                                    }
                                )],
                            ),
                            false,
                            Action::Console(
                                json!({"op":"console.send_external","route":id,"post":post}),
                            ),
                        );
                    }
                    for post in [false, true] {
                        let when = if post {
                            crate::tr("после")
                        } else {
                            crate::tr("до")
                        };
                        add(
                            crate::i18n::message(
                                "Вставка JACK  ·  {when} фейдера",
                                &[format_args!("{when}")],
                            ),
                            false,
                            Action::Console(
                                json!({"op":"console.port_insert","route":id,"post":post}),
                            ),
                        );
                    }
                }
            }
            Picker::Plugins(_, post) => {
                title(if query.is_empty() {
                    crate::tr("Поиск · начните печатать")
                } else {
                    query
                });
                for (i, name) in [crate::tr("До фейдера"), crate::tr("После фейдера")]
                    .into_iter()
                    .enumerate()
                {
                    let route = id.clone();
                    tabs = tabs.child(
                        tool(
                            cx,
                            ("placement", i),
                            name,
                            *post == (i == 1),
                            move |v, _, _| {
                                v.plugin_placement(route.clone(), i == 1, at);
                            },
                        )
                        .flex_1(),
                    );
                }
                if !route.master && route.outputs > 0 {
                    let rid = id.clone();
                    tabs = tabs.child(tool(
                        cx,
                        "open-sends",
                        crate::tr("Посыл…"),
                        false,
                        move |v, _, _| v.pick(Picker::Sends(rid.clone()), at),
                    ));
                }
                let lower = query.to_lowercase();
                let keys = s
                    .music
                    .effects
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| {
                        !self.views.current.hidden(e.key) && browser.matches(e, &lower)
                    })
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                let selected = browser.index;
                let route_id = id.clone();
                let after = *post;
                plugin_count = keys.len();
                plugin_list = Some(
                    uniform_list(
                        "quick-plugin-list",
                        plugin_count,
                        cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|i| {
                                    let fx = v.state.as_ref()?.music.effects.get(*keys.get(i)?)?;
                                    let on = v.views.current.favorite(fx.key);
                                    let k = fx.key;
                                    let cmd = Insert::new(fx).action(&route_id, after);
                                    let cmd = std::cell::RefCell::new(Some(cmd));
                                    Some(
                                        pack()
                                            .w_full()
                                            .h(px(25.))
                                            .flex_none()
                                            .when(i == selected, |b| {
                                                b.bg(dialog_style::selected(0x33465a))
                                            })
                                            .child(
                                                tool(
                                                    cx,
                                                    ("star", k as usize),
                                                    if on { "★" } else { "☆" },
                                                    false,
                                                    move |v, _, _| {
                                                        let pick = v.floating.take();
                                                        v.change(|p| {
                                                            p.set_plugin_flag(k, false, !on)
                                                        });
                                                        v.floating = pick;
                                                    },
                                                )
                                                .w(px(25.))
                                                .text_color(if on {
                                                    dialog_style::accent(GOLD)
                                                } else {
                                                    rgb(surface(MUTED))
                                                }),
                                            )
                                            .child(
                                                pack()
                                                    .child(
                                                        label(fx.name.clone(), INK)
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate(),
                                                    )
                                                    .child(
                                                        label(
                                                            format!("{}→{}", fx.inputs, fx.outputs),
                                                            MUTED,
                                                        )
                                                        .w(px(37.))
                                                        .text_size(px(11.))
                                                        .flex_none(),
                                                    )
                                                    .child(
                                                        if native_ui::available()
                                                            && (fx.format.starts_with("Windows ")
                                                                || native_ui::has_module(&fx.uri))
                                                        {
                                                            label(
                                                                if fx.format.starts_with("Windows ")
                                                                {
                                                                    "Win UI"
                                                                } else if fx.format == "VST3" {
                                                                    "VST3 UI"
                                                                } else {
                                                                    crate::tr("Окно LV2")
                                                                },
                                                                GREEN,
                                                            )
                                                        } else {
                                                            label(crate::tr("Панель"), MUTED)
                                                        }
                                                        .text_size(px(11.))
                                                        .w(px(58.))
                                                        .flex_none(),
                                                    )
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .cursor_pointer()
                                                    .h(px(24.))
                                                    .pt(px(3.))
                                                    .when(i != selected, |b| {
                                                        b.hover(|b| {
                                                            b.bg(dialog_style::hover(0x51575f))
                                                        })
                                                    })
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |v, _, _, cx| {
                                                            cx.stop_propagation();
                                                            v.floating = None;
                                                            if let Some(cmd) = cmd.take() {
                                                                v.send(cmd)
                                                            }
                                                            cx.notify();
                                                        }),
                                                    ),
                                            ),
                                    )
                                })
                                .collect::<Vec<Div>>()
                        }),
                    )
                    .track_scroll(&browser.scroll)
                    .size_full(),
                );
            }
            Picker::KeySource(_, key) => {
                let Some(slot) = route.slots.iter().find(|x| &x.id == key) else {
                    return div();
                };
                title(crate::tr("Боковая цепь"));
                tabs = tabs.child(label(crate::tr("Посыл до фейдера на каждый вход"), GOLD).pl_1());
                if Self::can_feed_key(slot) {
                    for source in s
                        .music
                        .console
                        .iter()
                        .filter(|ch| &ch.id != id && !ch.master && ch.outputs > 0)
                    {
                        add(
                            source.name.clone(),
                            false,
                            Action::Console(
                                json!({"op":"console.pin_key","route":id,"slot":key,"source":source.id}),
                            ),
                        );
                    }
                }
            }
            Picker::Inline(_, key) => {
                let Some(slot) = self.inline_slot(id, key) else {
                    return div();
                };
                title(if query.is_empty() {
                    crate::tr("Управление внутри канала · поиск")
                } else {
                    query
                });
                let controls = self.views.tracks.inline(id, key);
                let graph = controls.is_none_or(|c| c.display);
                for (name, button, action) in [
                    (crate::tr("Все"), "all", inline::Change::Show(true)),
                    (crate::tr("Скрыть все"), "hide", inline::Change::Show(false)),
                    (
                        crate::tr("Встроенный дисплей"),
                        "graph",
                        inline::Change::Display,
                    ),
                ] {
                    if button == "graph" && !slot.inline_display && !s.inline.contains_key(key) {
                        continue;
                    }
                    let (r, s) = (id.clone(), key.clone());
                    tabs = tabs.child(
                        tool(
                            cx,
                            button,
                            name,
                            button == "graph" && graph,
                            move |v, _, cx| {
                                v.change_inline(&r, &s, action);
                                cx.notify();
                            },
                        )
                        .flex_1(),
                    );
                }
                for p in slot
                    .controls
                    .iter()
                    .filter(|p| inspector::matches(p, query))
                {
                    let (r, s) = (id.clone(), key.clone());
                    let index = p.index;
                    let on = controls.is_some_and(|c| c.ports.contains(&index));
                    entries.push(
                        pack()
                            .h(px(25.))
                            .px_1()
                            .cursor_pointer()
                            .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                            .child(
                                label(if on { "✓" } else { "□" }, if on { GREEN } else { MUTED })
                                    .w(px(18.))
                                    .flex_none(),
                            )
                            .child(label(p.label.clone(), INK).truncate().flex_1().min_w_0())
                            .child(
                                label(p.display.trim().replace('.', ","), MUTED)
                                    .truncate()
                                    .max_w(px(130.)),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    cx.stop_propagation();
                                    v.change_inline(&r, &s, inline::Change::Toggle(index));
                                    cx.notify();
                                }),
                            ),
                    );
                }
            }
            Picker::Slot(_, key) => {
                let Some(slot) = route.slots.iter().find(|x| &x.id == key) else {
                    return div();
                };
                title(&slot.name);
                let bus = route.bus;
                let midi_filter = route.midi_filter.as_ref();
                let pre = route
                    .slots
                    .iter()
                    .take_while(|x| x.kind != "fader")
                    .any(|x| &x.id == key);
                let route = id.clone();
                tabs = tabs.child(
                    tool(
                        cx,
                        "more-inserts",
                        if slot.kind == "instrument" && midi_filter.is_some() {
                            crate::tr("＋ Плагин…")
                        } else {
                            crate::tr("＋ Добавить плагин…")
                        },
                        false,
                        move |v, _, _| v.pick(Picker::Plugins(route.clone(), false), at),
                    )
                    .flex_1(),
                );
                if slot.kind == "meter" {
                    add(
                        crate::tr("После фейдера").into(),
                        false,
                        Action::Console(
                            json!({"op":"console.meter_point","route":id,"point":"post","all":false}),
                        ),
                    );
                }
                if slot.aux.is_some() {
                    let route = id.clone();
                    let sid = key.clone();
                    tabs = tabs.child(tool(
                        cx,
                        "aux-lane",
                        crate::tr("Автоматизация"),
                        false,
                        move |v, _, _| {
                            v.floating = None;
                            v.reveal_parameter(&route, &sid, 0, true);
                        },
                    ));
                    add(
                        crate::tr("Включён").into(),
                        slot.enabled,
                        Action::Console(
                            json!({"op":"console.send_enable","route":id,"slot":key,"enabled":!slot.enabled}),
                        ),
                    );
                    for (name, value) in [
                        (crate::tr("Уровень 0 дБ"), 1.),
                        (crate::tr("Уровень −∞ дБ"), 0.),
                    ] {
                        add(
                            name.into(),
                            false,
                            Action::Console(
                                json!({"op":"console.send_gain","route":id,"slot":key,"value":value}),
                            ),
                        );
                    }
                    for post in [false, true] {
                        add(
                            if post {
                                crate::tr("После фейдера").into()
                            } else {
                                crate::tr("До фейдера").into()
                            },
                            pre != post,
                            Action::Console(
                                json!({"op":"console.send_place","route":id,"slot":key,"post":post}),
                            ),
                        );
                    }
                    if let Some(pan) = slot.aux.as_ref().and_then(|a| a.panning.as_ref()) {
                        let linked = pan.linked;
                        add(
                            crate::tr("Следовать панораме полосы").into(),
                            linked,
                            Action::Console(
                                json!({"op":"console.send_link","route":id,"slot":key,"enabled":!linked}),
                            ),
                        );
                        if pan.writable {
                            for (label, pos) in [
                                (crate::tr("Влево"), 0.),
                                (crate::tr("По центру"), 0.5),
                                (crate::tr("Вправо"), 1.),
                            ] {
                                add(
                                    label.into(),
                                    (pan.position - pos).abs() < 1e-6,
                                    Action::Console(
                                        json!({"op":"console.send_pan","route":id,"slot":key,"value":pos}),
                                    ),
                                );
                            }
                        }
                    }
                    if let Some(jack) = slot.aux.as_ref().and_then(|a| a.jack.as_ref()) {
                        tabs = tabs.child(tool(cx, "refresh-send", "↻", false, |v, _, _| {
                            v.send(Action::Ports)
                        }));
                        let apps = s
                            .ports
                            .app_sinks
                            .chunk_by(|a, b| a.split(':').next() == b.split(':').next())
                            .flat_map(|group| group.as_chunks::<2>().0)
                            .map(|pair| pair.as_slice());
                        let mut seen = std::collections::BTreeSet::new();
                        for pair in apps.chain(s.ports.pairs.iter().map(|p| p.as_slice())) {
                            seen.extend(pair.iter());
                            let on = pair.iter().enumerate().all(|(i, name)| {
                                jack.connected
                                    .iter()
                                    .any(|(n, p)| *n == i as u32 && p == name)
                            });
                            let hint = pair.iter().enumerate().any(|(i, name)| {
                                jack.remembered
                                    .iter()
                                    .any(|(n, p)| *n == i as u32 && p == name)
                            });
                            let mark = if !on && hint { "○ " } else { "" };
                            add(
                                format!(
                                    "{mark}JACK  ·  {} / {}",
                                    pair[0],
                                    pair[1].split_once(':').map_or(&pair[1][..], |x| x.1)
                                ),
                                on,
                                Action::Console(
                                    json!({"op":"device.send_pair","route":id,"slot":key,
                                "type":"audio","input":false,"channel":0,"ports":pair,"enabled":!on}),
                                ),
                            );
                        }
                        if let Some((_, missing)) =
                            jack.remembered.iter().find(|(_, p)| !seen.contains(p))
                        {
                            title(&crate::i18n::message(
                                "Нет пары · {missing}",
                                &[format_args!("{missing}")],
                            ));
                        }
                    }
                    add(
                        crate::tr("Удалить посыл").into(),
                        false,
                        Action::Console(json!({"op":"console.send_remove","route":id,"slot":key})),
                    );
                }
                if let Some(pi) = &slot.port_insert {
                    let width = pi.width as usize;
                    title(&crate::i18n::message(
                        "{} сэмп. · ↑{}/{} ↓{}/{}",
                        &[
                            format_args!("{}", pi.measured),
                            format_args!("{}", pi.sends),
                            format_args!("{}", width),
                            format_args!("{}", pi.returns),
                            format_args!("{}", width),
                        ],
                    ));
                    tabs = tabs.child(tool(cx, "refresh-insert", "↻ JACK", false, |v, _, _| {
                        v.send(Action::Ports)
                    }));
                    add(
                        if slot.enabled {
                            crate::tr("Выключить вставку")
                        } else {
                            crate::tr("Включить вставку")
                        }
                        .into(),
                        slot.enabled,
                        Action::Console(
                            json!({"op":"device.insert_enable","route":id,"slot":key,"enabled":!slot.enabled}),
                        ),
                    );
                    if !slot.enabled && (1..=2).contains(&width) {
                        add(
                            crate::tr("Измерить · тестовый сигнал на выход 1").into(),
                            false,
                            Action::Console(
                                json!({"op":"device.insert_measure","route":id,"slot":key}),
                            ),
                        );
                        add(
                            crate::tr("Удалить выключенную вставку").into(),
                            false,
                            Action::Console(
                                json!({"op":"console.port_remove","route":id,"slot":key}),
                            ),
                        );
                        for (input, label, jack, apps, devices) in [
                            (
                                false,
                                crate::tr("Посыл"),
                                &pi.output,
                                &s.ports.app_sinks,
                                &s.ports.outputs,
                            ),
                            (
                                true,
                                crate::tr("Возврат"),
                                &pi.input,
                                &s.ports.app_sources,
                                &s.ports.inputs,
                            ),
                        ] {
                            let mut missing = jack
                                .remembered
                                .iter()
                                .map(|(_, port)| port)
                                .collect::<std::collections::BTreeSet<_>>();
                            for group in [apps, devices]
                                .into_iter()
                                .flat_map(|ports| {
                                    ports
                                        .chunk_by(|a, b| a.split(':').next() == b.split(':').next())
                                })
                                .flat_map(|group| group.chunks_exact(width))
                            {
                                let on = group.iter().enumerate().all(|(i, name)| {
                                    jack.connected
                                        .iter()
                                        .any(|(n, p)| *n == i as u32 && p == name)
                                });
                                let hint = group.iter().enumerate().any(|(i, name)| {
                                    jack.remembered
                                        .iter()
                                        .any(|(n, p)| *n == i as u32 && p == name)
                                });
                                for port in group {
                                    missing.remove(port);
                                }
                                let mark = if !on && hint { "○ " } else { "" };
                                add(
                                    format!("{mark}{label} · {}", group.join(" / ")),
                                    on,
                                    Action::Console(
                                        json!({"op":"device.insert_pair","route":id,"slot":key,"type":"audio",
                                        "input":input,"channel":0,"ports":group,"enabled":!on}),
                                    ),
                                );
                            }
                            if let Some(name) = missing.first() {
                                title(&crate::i18n::message(
                                    "Нет порта · {name}",
                                    &[format_args!("{name}")],
                                ));
                            }
                        }
                    }
                }
                let instrument =
                    slot.kind == "instrument" && slot.pins.is_some() && !slot.frozen && !bus;
                if instrument && let Some(filters) = midi_filter {
                    let pick = Picker::MidiFilter(id.clone(), false);
                    let active = filters.playback.mode != "all" || filters.input.mode != "all";
                    tabs = tabs.child(tool(
                        cx,
                        "midi-filter",
                        crate::tr("Каналы"),
                        active,
                        move |v, _, _| v.pick(pick.clone(), at),
                    ));
                }
                if slot.pins.is_some() && !slot.frozen {
                    let route = id.clone();
                    let sid = key.clone();
                    tabs = tabs.child(tool(
                        cx,
                        "pinout",
                        crate::tr("Порты"),
                        false,
                        move |v, _, _| v.open_pins(&route, &sid),
                    ));
                }
                if instrument {
                    let change = match slot.uri.as_str() {
                        "urn:dawlab:octet" | "urn:ardour:a-fluidsynth" => Some((
                            crate::tr("ACE Reasonable Synth · 2 выхода"),
                            "reasonable",
                            2,
                        )),
                        "https://community.ardour.org/node/7596" => {
                            Some((crate::tr("Octet · 16 выходов"), "octet", 16))
                        }
                        _ => None,
                    };
                    if matches!(
                        slot.uri.as_str(),
                        "https://community.ardour.org/node/7596" | "urn:ardour:a-fluidsynth"
                    ) {
                        let rid = id.clone();
                        let sid = key.clone();
                        tabs =
                            tabs.child(tool(cx, "soundfont", "SF2…", false, move |v, _, cx| {
                                v.floating = None;
                                let (route, slot) = (rid.clone(), sid.clone());
                                let prompt = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: false,
                                    prompt: Some(
                                        crate::tr("Банк SoundFont для ACE Fluid Synth").into(),
                                    ),
                                });
                                cx.spawn(async move |this, cx| {
                                    let choice = prompt.await;
                                    let _ = this.update(cx, |v, cx| {
                                        match choice {
                                            Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                                                v.send(Action::SoundFont(
                                                    paths.remove(0),
                                                    route,
                                                    slot,
                                                ));
                                            }
                                            Ok(Ok(None)) => (),
                                            _ => {
                                                v.status =
                                                    crate::tr("Не удалось выбрать банк SF2").into()
                                            }
                                        }
                                        cx.notify()
                                    });
                                })
                                .detach();
                            }));
                        if slot.soundfont_missing {
                            title(&crate::i18n::message(
                                "Нет банка · {}",
                                &[format_args!("{}", slot.soundfont)],
                            ));
                        } else if !slot.soundfont.is_empty() {
                            title(&format!("ACE Fluid Synth · {}", slot.soundfont));
                        }
                        for file in &s.music.soundfonts {
                            add(
                                format!("SF2 · {file}"),
                                !slot.soundfont_missing && slot.soundfont == *file,
                                Action::Console(
                                    json!({"op":"console.soundfont","slot":key,"route":id,"file":file}),
                                ),
                            );
                        }
                    }
                    if let Some((name, instrument, outputs)) = change {
                        add(
                            crate::i18n::message("Заменить на {name}", &[format_args!("{name}")]),
                            false,
                            Action::Console(json!({"op":"console.instrument",
                            "slot":key,"route":id,"instrument":instrument,"outputs":outputs})),
                        );
                    }
                }
                if slot.kind == "fx" {
                    let route = id.clone();
                    let sid = key.clone();
                    let name = if slot.alias.is_empty() {
                        slot.name.clone()
                    } else {
                        slot.alias.clone()
                    };
                    tabs = tabs.child(tool(
                        cx,
                        "slot-caption",
                        crate::tr("Подпись…"),
                        !slot.alias.is_empty(),
                        move |v, _, _| {
                            v.alias_popup(&route, &sid, &name, at);
                        },
                    ));
                    add(
                        crate::tr("Включён").into(),
                        slot.enabled,
                        Action::Console(
                            json!({"op":"console.enable","route":id,"slot":key,"enabled":!slot.enabled}),
                        ),
                    );
                    for (before, label) in [
                        (true, crate::tr("Переместить выше")),
                        (false, crate::tr("Переместить ниже")),
                    ] {
                        add(
                            label.into(),
                            false,
                            Action::Console(
                                json!({"op":"console.move","route":id,"slot":key,"before":before}),
                            ),
                        );
                    }
                    add(
                        crate::tr("Дублировать до фейдера").into(),
                        false,
                        Action::Console(
                            json!({"op":"console.clone","slot":key,"route":id,"post":false}),
                        ),
                    );
                    add(
                        crate::tr("Убрать из цепочки").into(),
                        false,
                        Action::Console(json!({"op":"console.remove","route":id,"slot":key})),
                    );
                    let visible = self.editor_visible(id, key);
                    for (external, name) in [
                        (
                            true,
                            if visible {
                                crate::tr("Показать открытое окно плагина")
                            } else {
                                crate::tr("Изменить в окне плагина…")
                            },
                        ),
                        (false, crate::tr("Изменить с интерфейсом хоста…")),
                    ] {
                        if external && !native_ui::supported(slot) {
                            continue;
                        }
                        let rid = id.clone();
                        let sid = key.clone();
                        let preferred = external == self.preferred_window(slot);
                        entries.push(
                            pack()
                                .h(px(25.))
                                .px_1()
                                .cursor_pointer()
                                .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                                .child(
                                    label(if preferred { "✓" } else { "" }, GREEN)
                                        .w(px(18.))
                                        .flex_none(),
                                )
                                .child(label(name, INK).truncate().text_size(px(12.)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, _, _, cx| {
                                        cx.stop_propagation();
                                        let result = if external {
                                            v.native_editor(&rid, &sid, true)
                                        } else {
                                            v.open_panel(&rid, &sid, "")
                                        };
                                        if let Err(message) = result {
                                            v.status = message;
                                        }
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                    if visible {
                        let rid = id.clone();
                        let sid = key.clone();
                        entries.push(
                            pack()
                                .h(px(25.))
                                .pl(px(22.))
                                .flex_none()
                                .cursor_pointer()
                                .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                                .child(
                                    label(crate::tr("Закрыть окно плагина"), INK)
                                        .text_size(px(12.)),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Err(message) = v.native_editor(&rid, &sid, false) {
                                            v.status = message;
                                        }
                                        v.floating = None;
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                    if Self::can_feed_key(slot) {
                        let pick = Picker::KeySource(id.clone(), key.clone());
                        entries.push(
                            pack()
                                .h(px(25.))
                                .pl(px(22.))
                                .flex_none()
                                .cursor_pointer()
                                .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                                .child(
                                    label(crate::tr("Подать на боковую цепь из…"), INK)
                                        .text_size(px(12.)),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, _, _, cx| {
                                        cx.stop_propagation();
                                        v.pick(pick.clone(), at);
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                    if slot.windows || native_ui::has_module(&slot.uri) {
                        entries.push(
                            pack()
                                .h(px(25.))
                                .pl(px(22.))
                                .cursor_pointer()
                                .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                                .child(
                                    label(crate::tr("Параметры окон плагинов…"), INK)
                                        .text_size(px(12.)),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|v, _, _, cx| {
                                        cx.stop_propagation();
                                        v.show_preferences(5);
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                    if !slot.controls.is_empty()
                        || slot.inline_display
                        || s.inline.contains_key(key)
                    {
                        let pick = Picker::Inline(id.clone(), key.clone());
                        entries.push(
                            pack()
                                .h(px(25.))
                                .pl(px(22.))
                                .flex_none()
                                .cursor_pointer()
                                .hover(|b| b.bg(dialog_style::hover(0x51575f)))
                                .child(
                                    label(crate::tr("Управление внутри канала…"), INK)
                                        .text_size(px(12.)),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, _, _, cx| {
                                        cx.stop_propagation();
                                        v.pick(pick.clone(), at);
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                }
            }
            Picker::Matrix(_, input, page) => return self.matrix(cx, s, route, *input, *page, at),
            Picker::Ports(_, side, _) if route.master && !side.input => {
                title(if s.music.room.is_some() {
                    crate::tr("Выход монитора")
                } else {
                    crate::tr("Выход мастера")
                });
                tabs = tabs.child(label(crate::tr("Стереопара JACK / PipeWire"), MUTED));
                for pair in &s.ports.pairs {
                    add(
                        format!("{}  /  {}", pair[0], pair[1]),
                        pair == &s.ports.active_output,
                        Action::Output(pair.clone()),
                    );
                }
            }
            Picker::Ports(_, side, ch) | Picker::Apps(_, side, ch) => {
                let apps = matches!(picker, Picker::Apps(..));
                let side = side.resolve(route);
                let channels = side.count(route);
                title(match (side.input, side.midi) {
                    (true, true) => crate::tr("Входы MIDI"),
                    (false, true) => crate::tr("Выходы MIDI"),
                    (true, false) => crate::tr("Входы"),
                    (false, false) => crate::tr("Выходы"),
                });
                let mut ports = pack().id("port-tabs").overflow_x_scroll().flex_1();
                for n in 0..channels {
                    let route_has_eq = route
                        .io_processors
                        .iter()
                        .any(|fx| fx.input == side.input && fx.channel == n);
                    let route = id.clone();
                    let input = side.input;
                    ports = ports.child(tool(
                        cx,
                        ("port", n as usize),
                        format!(
                            "{} {}{}",
                            if input {
                                crate::tr("Вх.")
                            } else {
                                crate::tr("Вых.")
                            },
                            n + 1,
                            if !side.midi && route_has_eq {
                                " EQ"
                            } else {
                                ""
                            }
                        ),
                        n == *ch,
                        move |v, _, _| {
                            v.pick(
                                if apps {
                                    Picker::Apps(route.clone(), side, n)
                                } else {
                                    Picker::Ports(route.clone(), side, n)
                                },
                                at,
                            )
                        },
                    ));
                }
                tabs = tabs.child(ports);
                if side.midi
                    && !apps
                    && !route.frozen
                    && let Some(filters) = &route.midi_filter
                {
                    let pick = Picker::MidiFilter(id.clone(), side.input);
                    let active = if side.input {
                        filters.input.mode != "all"
                    } else {
                        filters.playback.mode != "all"
                    };
                    tabs = tabs.child(tool(
                        cx,
                        "midi-filter",
                        crate::tr("Каналы"),
                        active,
                        move |v, _, _| v.pick(pick.clone(), at),
                    ));
                }
                if !route.master
                    && !route.foldback
                    && !side.midi
                    && !apps
                    && *ch < channels
                    && !route
                        .io_processors
                        .iter()
                        .any(|fx| fx.input == side.input && fx.channel == *ch)
                {
                    let route = id.clone();
                    let input = side.input;
                    let channel = *ch;
                    let hint = if input {
                        crate::tr("Добавить ACE EQ до записи")
                    } else {
                        crate::tr("Добавить ACE EQ после полосы")
                    };
                    tabs = tabs.child(
                        tool(cx, "port-add-eq", "＋ EQ", false, move |v, _, _| {
                            if !v.waiting {
                                v.floating = None;
                                v.send(Action::Console(
                                    json!({"op":"console.io_add","route":route,
                                "input":input,"channel":channel}),
                                ));
                            }
                        })
                        .flex_none()
                        .tooltip(move |_, app| app.new(|_| icons::Hint(hint.into())).into()),
                    );
                }
                if !route.master {
                    let other = if apps {
                        Picker::Ports(id.clone(), side, *ch)
                    } else {
                        Picker::Apps(id.clone(), side, *ch)
                    };
                    tabs = tabs
                        .child(
                            tool(
                                cx,
                                "client-ports",
                                if apps {
                                    crate::tr("Каналы")
                                } else {
                                    crate::tr("Приложения")
                                },
                                apps,
                                move |v, _, _| {
                                    v.pick(other.clone(), at);
                                    v.send(Action::Ports);
                                },
                            )
                            .flex_none(),
                        )
                        .child(
                            tool(cx, "refresh-ports", "↻", false, |v, _, _| {
                                v.send(Action::Ports)
                            })
                            .flex_none(),
                        );
                }
                if !apps && side.input && !side.midi && !route.master && (2..=8).contains(&channels)
                {
                    let wired = mixer::take_ports(route);
                    // The JACK graph can change outside our revision history,
                    // including between drawing this entry and clicking it.
                    let expected: Vec<_> = (0..channels)
                        .map(|ch| {
                            route
                                .external_in
                                .iter()
                                .find(|(i, _)| *i == ch)
                                .map_or("", |(_, p)| p.as_str())
                        })
                        .collect();
                    for bank in s
                        .ports
                        .inputs
                        .chunk_by(|a, b| a.split(':').next() == b.split(':').next())
                        .flat_map(|group| group.chunks_exact(channels as usize))
                    {
                        let on = wired
                            .as_ref()
                            .is_some_and(|p| p.iter().zip(bank).all(|(a, b)| *a == b));
                        let first = mixer::audio_port_name(&bank[0]);
                        let last = mixer::audio_port_name(&bank[bank.len() - 1]);
                        let name = if channels == 2 {
                            crate::i18n::message(
                                "Стерео   {first} + {last}",
                                &[format_args!("{first}"), format_args!("{last}")],
                            )
                        } else {
                            crate::i18n::message(
                                "{channels} вх.   {first} … {last}",
                                &[
                                    format_args!("{channels}"),
                                    format_args!("{first}"),
                                    format_args!("{last}"),
                                ],
                            )
                        };
                        let device = bank[0].split(':').next().unwrap_or_default();
                        let replace = expected
                            .iter()
                            .zip(bank)
                            .any(|(old, new)| !old.is_empty() && *old != new);
                        let prefix = if replace {
                            crate::tr("Заменить на ")
                        } else {
                            ""
                        };
                        add(
                            format!("{prefix}{name}   ·   {device}"),
                            on,
                            Action::Console(
                                json!({"op":"device.input_bank_checked","route":route.id,
                                       "ports":bank,"enabled":!on,"expected":expected}),
                            ),
                        );
                    }
                }
                if *ch < channels {
                    let mut missing = Vec::new();
                    if !route.master && !route.foldback && !side.midi {
                        let input = side.input;
                        let channel = *ch;
                        let point = route
                            .io_processors
                            .iter()
                            .find(|p| p.input == input && p.channel == channel);
                        let when = if input {
                            crate::tr("до записи")
                        } else {
                            crate::tr("после полосы")
                        };
                        if let Some(p) = point {
                            title(&crate::i18n::message(
                                "EQ {:+.0} дБ",
                                &[format_args!("{:+.0}", p.value)],
                            ));
                            let slot = &p.slot;
                            if !apps {
                                for gain in [-12., -6., 0., 6.] {
                                    add(
                                        crate::i18n::message(
                                            "ACE EQ {when} · {gain:+.0} дБ",
                                            &[format_args!("{when}"), format_args!("{gain:+.0}")],
                                        ),
                                        (p.value - gain).abs() < 0.001,
                                        Action::Console(
                                            json!({"op":"console.io_level","route":id,"input":input,"channel":channel,"slot":slot,"value":gain}),
                                        ),
                                    );
                                }
                                add(
                                    crate::tr("Убрать ACE EQ с порта").into(),
                                    false,
                                    Action::Console(
                                        json!({"op":"console.io_remove","route":id,"input":input,"channel":channel,"slot":slot}),
                                    ),
                                );
                            }
                        }
                    }
                    for &page in if apps { &[2][..] } else { &[1, 0][..] } {
                        for row in matrix::endpoints(s, route, side, page, *ch..*ch + 1) {
                            if let Some((on, action)) = row.cells.into_iter().next() {
                                let label = if page == 0 {
                                    row.label
                                } else if matches!(&action,Action::Console(a) if a["op"]=="device.io_patch")
                                {
                                    crate::i18n::message(
                                        "Через EQ · {}",
                                        &[format_args!("{}", row.label)],
                                    )
                                } else {
                                    format!("JACK   ·   {}", row.label)
                                };
                                add(label, on, action);
                            } else {
                                missing.push(label(row.label, MUTED).h(px(25.)).truncate());
                            }
                        }
                    }
                    entries.extend(missing);
                }
            }
        }
        let cap = if plugins {
            275.
        } else if matches!(picker, Picker::Meter(_, _, true)) {
            475.
        } else {
            425.
        };
        let h = (entries.len().max(plugin_count).max(1) as f32 * 25.)
            .min((self.dimensions.1 - 100.).clamp(50., cap));
        let mut rows = stack()
            .id("picker-list")
            .h(px(h))
            .when(!plugins, |b| b.overflow_y_scroll());
        if let Some(list) = plugin_list
            && plugin_count > 0
        {
            rows = rows.child(list);
        }
        if entries.is_empty() && plugin_count == 0 {
            rows = rows.child(label(
                if matches!(picker, Picker::Slot(..)) {
                    crate::tr("Входы и выходы — в «Портах»")
                } else if matches!(picker, Picker::Curve(..)) {
                    crate::tr("На полосе ещё нет точек")
                } else if matches!(picker, Picker::KeySource(..)) {
                    crate::tr("Нет свободных входов или источников")
                } else if matches!(picker, Picker::Sends(..)) {
                    crate::tr("Нет свободных шин")
                } else if parameters {
                    crate::tr("Нет подходящих параметров")
                } else if plugins {
                    crate::tr("Эффекты не найдены")
                } else {
                    crate::tr("Нет доступных портов")
                },
                MUTED,
            ));
        }
        stack()
            .absolute()
            .w(px(if parameters || plugins { 380. } else { 286. }))
            .p_1()
            .bg(dialog_style::raised(0x303031))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .occlude()
            .left(at.x.min(px(
                (self.dimensions.0 - if parameters || plugins { 384. } else { 290. }).max(0.),
            )))
            .top(at.y.min(px((self.dimensions.1 - h - 65.).max(0.))))
            .child(
                pack()
                    .h(px(23.))
                    .child(label(header, GOLD).pl_1().truncate().flex_1())
                    .when(plugins, |b| {
                        let target = id.clone();
                        let post = matches!(picker, Picker::Plugins(_, true));
                        let query = query.to_owned();
                        b.child(tool(
                            cx,
                            "open-chain",
                            crate::tr("Тип, автор, цепочка…"),
                            false,
                            move |v, _, _| v.choose_chain(target.clone(), post, query.clone()),
                        ))
                    })
                    .when(patching, |b| {
                        let side = match picker {
                            Picker::Ports(_, side, _) | Picker::Apps(_, side, _) => {
                                side.resolve(route)
                            }
                            _ => return b,
                        };
                        let target = id.clone();
                        let other = id.clone();
                        let selected = id.clone();
                        let channel = match picker {
                            Picker::Ports(_, _, ch) | Picker::Apps(_, _, ch) => *ch,
                            _ => 0,
                        };
                        b.when(!route.master, |b| {
                            b.child(
                                tool(
                                    cx,
                                    "port-groups",
                                    crate::tr("Группы…"),
                                    false,
                                    move |v, _, _| v.open_bundles(selected.clone(), side, channel),
                                )
                                .text_size(px(11.)),
                            )
                        })
                        .when(side.other().count(route) > 0, |b| {
                            b.child(
                                tool(
                                    cx,
                                    "ports-kind",
                                    side.other().label(),
                                    false,
                                    move |v, _, _| {
                                        v.pick(Picker::Ports(other.clone(), side.other(), 0), at);
                                        v.send(Action::Ports);
                                    },
                                )
                                .text_size(px(11.)),
                            )
                        })
                        .child(
                            tool(
                                cx,
                                "matrix",
                                crate::tr("Матрица…"),
                                false,
                                move |v, _, _| {
                                    v.pick(Picker::Matrix(target.clone(), side, 0), at);
                                    v.send(Action::Ports);
                                },
                            )
                            .text_size(px(11.)),
                        )
                    }),
            )
            .child(tabs)
            .child(rows.children(entries))
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }))
    }
}

pub(super) fn automation_choices(route: &Strip, query: &str) -> Vec<(fx_lane::Endpoint, String)> {
    let words = query.to_lowercase();
    let mut res = Vec::new();
    let mut ordered: Vec<_> = route.slots.iter().enumerate().collect();
    ordered.sort_by_key(|(_, s)| match s.kind.as_str() {
        "fader" => 0,
        "send" => 1,
        _ => 2,
    });
    for (i, fx) in ordered {
        let name = if fx.kind == "fader" {
            crate::tr("Канал")
        } else if fx.alias.is_empty() {
            &fx.name
        } else {
            &fx.alias
        };
        for p in &fx.controls {
            if p.automation.is_none() {
                continue;
            }
            let synonyms = match (fx.kind.as_str(), p.index) {
                ("fader", 0) => crate::tr("громкость уровень фейдер gain volume fader"),
                ("fader", 1) => crate::tr("вход усиление trim"),
                ("fader", 2) => crate::tr("выключить mute"),
                ("fader", 3) => crate::tr("азимут pan balance"),
                ("fader", 4) => crate::tr("ширина width"),
                ("send", 0) => crate::tr("send aux уровень"),
                _ => "",
            };
            let key = format!("{} {} {} {}", fx.name, name, p.label, synonyms).to_lowercase();
            if !words.split_whitespace().all(|w| key.contains(w)) {
                continue;
            }
            res.push((
                fx_lane::Endpoint {
                    slot: fx.id.clone(),
                    index: p.index,
                },
                format!(
                    "{} · {}     {}  {}",
                    i + 1,
                    name,
                    p.label,
                    if p.automation.as_ref().is_some_and(|a| a.play) {
                        "▶"
                    } else {
                        ""
                    }
                ),
            ));
        }
    }
    res
}
