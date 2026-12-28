// SPDX-License-Identifier: GPL-3.0-or-later
//! Floating clock and transport. See gtk2_ardour/big_clock_window.cc and
//! gtk2_ardour/big_transport_window.cc, native layout in transport_control_ui.cc.
//! Only the owner window dispatches transport changes or reads engine state.
use super::*;
use auxiliary::Chrome;
use rulers::{CLOCKS, Clock};

pub(super) struct Desk<const CLOCK: bool> {
    owner: WeakEntity<Live>,
    focus: FocusHandle,
    menu: Option<String>,
}
pub(super) type ClockWindow = Desk<true>;
pub(super) type TransportWindow = Desk<false>;

macro_rules! companion {
    ($name:ident,$field:ident,$title:literal,$min:expr,$initial:expr,$offset:expr) => {
        impl auxiliary::Companion for $name {
            const TITLE: &'static str = $title;
            const MIN: (f32, f32) = $min;
            const OFFSET_Y: f32 = $offset;
            fn panel(owner: &mut Live) -> &mut auxiliary::Panel<Self> {
                &mut owner.$field
            }
            fn initial(_: &State) -> (f32, f32) {
                $initial
            }
            fn create(owner: WeakEntity<Live>, focus: FocusHandle) -> Self {
                Self {
                    owner,
                    focus,
                    menu: None,
                }
            }
        }
    };
}
companion!(
    ClockWindow,
    big_clock,
    "Radour · Большой счётчик",
    (274., 74.),
    (528., 110.),
    0.
);
companion!(
    TransportWindow,
    transport_pad,
    "Radour · Управление транспортом",
    (244., 34.),
    (264., 36.),
    86.
);

impl Live {
    pub(super) fn set_big_clock(&mut self, mode: Clock) {
        self.change(|p| p.timing.big_clock = mode)
    }
    pub(super) fn desk_status(&self) -> Value {
        let mut clock = self.big_clock.status();
        let mode = self.views.current.timing.big_clock;
        clock["mode"] = json!(mode);
        if self.big_clock.visible
            && let Some(s) = self.state.as_ref()
        {
            clock["text"] = json!(self.clock_text(s, mode).1);
        }
        json!({"clock":clock,"transport":self.transport_pad.status(),"locations":self.locations.status()})
    }
}

fn action(v: &mut Live, index: usize) {
    match index {
        0 => v.transport_action("panic"),
        1 => v.transport_action("click"),
        2 | 3 => v.session_edge(index == 3),
        4 => v.transport_action("loop"),
        5 => v.transport_action("once"),
        6 => v.toggle(),
        7 => v.send(Action::Stop),
        8 => v.record(),
        _ => (),
    }
}

impl<const CLOCK: bool> Desk<CLOCK> {
    fn edit(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Live)) {
        let _ = self.owner.update(cx, |v, cx| {
            if !v.closing && !v.failed {
                f(v);
                cx.notify()
            }
        });
    }
    fn buttons(&self, ui: Chrome, cx: &Context<Self>, s: &State) -> Div {
        let t = &s.snap.session.transport;
        let a = t.analysis.as_ref();
        let looping = a.is_some_and(|a| a.loop_play);
        let once = a.is_some_and(|a| a.range_play);
        let mut strip = pack().flex_1().h_full().min_w_0();
        for (index, (icon, caption, on)) in [
            (
                Icon::Panic,
                crate::tr("Остановить зависшие MIDI-ноты"),
                false,
            ),
            (
                Icon::Metronome,
                crate::tr("Метроном"),
                a.is_some_and(|a| a.click),
            ),
            (Icon::Start, crate::tr("В начало сессии"), false),
            (Icon::End, crate::tr("В конец сессии"), false),
            (Icon::Loop, crate::tr("Петля"), looping),
            (Icon::PlayRange, crate::tr("Воспроизвести выделение"), once),
            (
                Icon::Play,
                crate::tr("Воспроизведение"),
                t.rolling && !looping && !once,
            ),
            (Icon::Stop, crate::tr("Стоп"), t.stopped),
            (Icon::Record, crate::tr("Запись"), s.punch.is_some()),
        ]
        .into_iter()
        .enumerate()
        {
            strip = strip.child(
                div()
                    .flex_1()
                    .h(px(26.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(BLACK))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(if index == 8 && on {
                        shade(0xb72d20, 0xfa5248)
                    } else if on {
                        shade(0x235928, 0x3fca48)
                    } else {
                        shade(0x505054, 0x343434)
                    })
                    .when(!ui.classic, |b| {
                        // This icon atlas is white, including in the light palette.
                        let bg = if on && index == 8 {
                            0xb13954
                        } else if on {
                            tint(ui.accent, 0x151921, if ui.light() { 85 } else { 43 })
                        } else if ui.light() {
                            ui.sub
                        } else {
                            ui.button
                        };
                        b.bg(rgb(bg)).border_color(rgb(ui.edge))
                    })
                    .hover(move |b| b.border_color(rgb(ui.accent)))
                    .cursor_pointer()
                    .child(icons::glyph(icon))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            v.edit(cx, |owner| action(owner, index))
                        }),
                    )
                    .when(index == 2 || index == 3, |b| {
                        b.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.edit(cx, |owner| owner.jump(index == 3));
                            }),
                        )
                    })
                    .id(("pad", index))
                    .tooltip(move |_, app| app.new(|_| icons::Hint(caption.into())).into()),
            );
        }
        strip
    }
    fn face(&self, cx: &Context<Self>, live: &Live, s: &State, w: &Window) -> Div {
        let ui = Chrome::from_live(live);
        let mode = live.views.current.timing.big_clock;
        let text = live.clock_text(s, mode).1;
        let size = w.viewport_size();
        let h = f32::from(size.height);
        let width = f32::from(size.width);
        let font = ((width - 34.) * 1.52 / text.chars().count() as f32).min(h * 0.86);
        let mut body = div()
            .flex()
            .relative()
            .size_full()
            .bg(rgb(ui.dark))
            .items_center()
            .child(
                label(
                    text.clone(),
                    if s.punch.is_some() {
                        ui.alert()
                    } else {
                        ui.accent
                    },
                )
                .w_full()
                .text_center()
                .font_family("DejaVu Sans Mono")
                .text_size(px(font))
                .line_height(px(h)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, w, cx| {
                    if v.menu.take().is_none() {
                        w.start_window_move()
                    }
                    cx.notify()
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, _, _, cx| {
                    v.menu = if v.menu.is_some() {
                        None
                    } else {
                        Some(text.clone())
                    };
                    cx.notify()
                }),
            )
            .child(ui.close().absolute().top_0().right_0())
            .child(
                label("◢", ui.sub)
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .text_size(px(12.))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        cx.stop_propagation();
                        w.start_window_resize(ResizeEdge::BottomRight)
                    }),
            );
        if let Some(copy) = &self.menu {
            let mut list = stack()
                .absolute()
                .left_0()
                .top_0()
                .p(px(3.))
                .w(px(256.))
                .occlude()
                .bg(rgb(ui.panel))
                .border_1()
                .border_color(rgb(ui.dark))
                .shadow_md();
            for row in 0..3 {
                let mut line = pack().h(px(21.));
                for col in 0..2 {
                    let entry = CLOCKS
                        .get(row + col * 3)
                        .map(|&(id, name)| (id, crate::tr(name)));
                    let copy = copy.clone();
                    let caption = entry.map_or(crate::tr("Копировать"), |e| e.1);
                    line = line.child(
                        label(
                            caption,
                            if entry.is_some_and(|e| e.0 == mode) {
                                ui.accent
                            } else {
                                ui.text
                            },
                        )
                        .flex_1()
                        .text_size(px(12.))
                        .line_height(px(21.))
                        .px_1()
                        .cursor_pointer()
                        .hover(move |b| b.bg(rgb(ui.hot())))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.menu = None;
                                if let Some((m, _)) = entry {
                                    v.edit(cx, |owner| owner.set_big_clock(m))
                                } else {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                }
                                cx.notify()
                            }),
                        ),
                    );
                }
                list = list.child(line);
            }
            body = body.child(list);
        }
        body
    }
}

impl<const CLOCK: bool> Render for Desk<CLOCK> {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = stack()
            .size_full()
            .bg(rgb(BAR))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|v, k: &KeyDownEvent, w, cx| {
                if k.is_held {
                    return;
                }
                let key = k.keystroke.key.as_str();
                let mods = k.keystroke.modifiers;
                match key {
                    "escape" if v.menu.is_some() => v.menu = None,
                    "escape" => w.remove_window(),
                    "c" | "с" if CLOCK && (mods.control || mods.platform) => {
                        if let Some(owner) = v.owner.upgrade() {
                            let live = owner.read(cx);
                            if let Some(s) = live.state.as_ref() {
                                let text =
                                    live.clock_text(s, live.views.current.timing.big_clock).1;
                                cx.write_to_clipboard(ClipboardItem::new_string(text))
                            }
                        }
                    }
                    "space" if v.menu.is_none() && !mods.alt && !mods.shift && !mods.control => {
                        v.edit(cx, Live::toggle)
                    }
                    "home" | "end" if v.menu.is_none() => {
                        v.edit(cx, |owner| owner.session_edge(key == "end"))
                    }
                    _ => return,
                }
                cx.notify();
            }));
        if let Some(owner) = self.owner.upgrade() {
            let live = owner.read(cx);
            if let Some(s) = live.state.as_ref() {
                let ui = Chrome::from_live(live);
                body = body.bg(rgb(ui.panel)).child(if CLOCK {
                    self.face(cx, live, s, w)
                } else {
                    pack()
                        .size_full()
                        .px(px(2.))
                        .child(
                            label("⠿", ui.sub)
                                .text_size(px(13.))
                                .cursor_move()
                                .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move()),
                        )
                        .child(self.buttons(ui, cx, s))
                        .child(ui.close().w(px(18.)))
                });
            }
        }
        body
    }
}
