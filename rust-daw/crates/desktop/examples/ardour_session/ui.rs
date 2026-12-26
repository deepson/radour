// SPDX-License-Identifier: GPL-3.0-or-later
use super::session::{Client, Edit, clock, step, target};
use daw_control::engine::{Snapshot, Track};
use gpui::{prelude::*, *};
use std::time::Duration;

const TEXT: u32 = 0xe9ebef;
const DIM: u32 = 0xb3b6b9;
const BASE: u32 = 0x26282a;
const BAR: u32 = 0x444649;
const MINT: u32 = 0x9bdd91;
const GOLD: u32 = 0xf0c675;

pub fn run(client: Client, source: String, dest: String) {
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1080.), px(628.)), cx);
        let options = WindowOptions {
            titlebar: None,
            window_decorations: Some(WindowDecorations::Client),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(940.), px(430.))),
            ..Default::default()
        };
        let open = cx.open_window(options, move |w, cx| {
            w.set_window_title("DAW Lab · Ardour · Рабочая копия");
            cx.new(|cx: &mut Context<Panel>| {
                let weak = cx.weak_entity();
                w.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |panel, cx| panel.can_close(cx))
                        .unwrap_or(true)
                });
                let focus = cx.focus_handle();
                focus.focus(w, cx);
                Panel {
                    client,
                    source,
                    dest,
                    focus,
                    watching: false,
                    confirm: false,
                }
            })
        });
        cx.spawn(async move |cx| {
            if let Err(e) = open.await {
                eprintln!("DAW Lab · {e}");
                cx.update(|cx| cx.quit());
            } else {
                cx.update(|cx| cx.activate(true));
            }
        })
        .detach();
    });
}

struct Panel {
    client: Client,
    source: String,
    dest: String,
    focus: FocusHandle,
    watching: bool,
    confirm: bool,
}

fn row() -> Div {
    div().flex().items_center().gap_1().flex_none()
}

fn label(text: impl Into<SharedString>, color: u32) -> Div {
    div().text_color(rgb(color)).child(text.into())
}

fn button(
    cx: &Context<Panel>,
    id: impl Into<ElementId>,
    text: &'static str,
    enabled: bool,
    action: impl Fn(&mut Panel, &mut Window, &mut Context<Panel>) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .flex()
        .items_center()
        .flex_none()
        .px_2()
        .rounded_sm()
        .border_1()
        .border_color(rgb(0x171819))
        .bg(rgb(if enabled { BAR } else { BASE }))
        .text_color(rgb(if enabled { TEXT } else { 0x81868a }))
        .when(enabled, |b| {
            b.cursor_pointer()
                .hover(|h| h.bg(rgb(0x585e60)))
                .on_click(cx.listener(move |view, _, w, cx| {
                    action(view, w, cx);
                    view.focus.focus(w, cx);
                    cx.notify();
                }))
        })
        .child(text)
}

impl Panel {
    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.client.busy {
            return false;
        }
        if self
            .client
            .snapshot
            .as_ref()
            .is_some_and(|s| s.session.dirty)
        {
            self.confirm = true;
            cx.notify();
            return false;
        }
        true
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watching || !self.client.active() {
            return;
        }
        self.watching = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let active = this.update(cx, |view, cx| {
                    if view.client.tick() {
                        cx.notify();
                    }
                    view.watching = view.client.active();
                    view.watching
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn edit(
        &self,
        cx: &Context<Self>,
        s: &Snapshot,
        id: impl Into<ElementId>,
        title: &'static str,
        action: Edit,
    ) -> Stateful<Div> {
        let version = s.version.clone();
        let enabled =
            !self.confirm && !self.client.failed && !self.client.busy && action.enabled(s);
        button(cx, id, title, enabled, move |v, _, _| {
            v.client.submit(&version, action.clone())
        })
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let name = self.client.snapshot.as_ref().map_or_else(
            || "Рабочая копия".into(),
            |s| {
                format!(
                    "{}  ·  {} Гц  ·  {} отсч.  ·  r{}{}",
                    s.session.name,
                    s.session.rate,
                    s.session.block_size,
                    s.version.revision,
                    if s.session.dirty { "  *" } else { "" }
                )
            },
        );
        row()
            .h(px(36.))
            .child(
                row()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .on_mouse_down(MouseButton::Left, |e, w, _| {
                        if e.click_count == 2 {
                            w.zoom_window()
                        } else {
                            w.start_window_move()
                        }
                    })
                    .child(
                        label("DAW Lab", MINT)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(16.))
                            .flex_none(),
                    )
                    .child(label(name, TEXT).truncate()),
            )
            .child(label("Dummy · без вывода звука", GOLD).mr_2())
            .child(button(cx, "min", "—", true, |_, w, _| {
                w.minimize_window()
            }))
            .child(button(cx, "zoom", "□", true, |_, w, _| w.zoom_window()))
            .child(button(cx, "close", "×", !self.client.busy, |v, w, cx| {
                if v.can_close(cx) {
                    w.remove_window();
                }
            }))
    }

    fn mixer(&self, cx: &Context<Self>, snap: &Snapshot) -> Div {
        let s = &snap.session;
        let t = &s.transport;
        let time = clock(t.sample, s.rate);
        let end = clock(s.end, s.rate);
        let peak = t
            .master_peak_db
            .map_or_else(|| "—".into(), |db| format!("{db:.1}"));
        let start = s.start.clamp(0, s.end.max(0));
        let controls = row()
            .p_1()
            .bg(rgb(0x353639))
            .child(self.edit(cx, snap, "start", "В начало", Edit::Seek(start)))
            .child(self.edit(cx, snap, "back", "−1 с", Edit::Seek(target(snap, -1))))
            .child(self.edit(cx, snap, "fwd", "+1 с", Edit::Seek(target(snap, 1))))
            .child(self.edit(cx, snap, "play", "▶ Пуск", Edit::Play))
            .child(self.edit(cx, snap, "stop", "■ Стоп", Edit::Stop))
            .child(
                label(time, MINT)
                    .text_size(px(20.))
                    .bg(rgb(0x121314))
                    .px_2()
                    .flex_none(),
            )
            .child(div().flex_1())
            .child(self.edit(cx, snap, "undo", "Отменить", Edit::Undo))
            .child(self.edit(cx, snap, "redo", "Вернуть", Edit::Redo))
            .child(self.edit(cx, snap, "save", "Сохранить копию", Edit::Save));
        let position = (t.sample as f64 / s.end.max(1) as f64).clamp(0., 1.) as f32;
        let status = row()
            .h(px(27.))
            .gap_3()
            .child(label(format!("{} отсч.    ·    Конец  {end}", t.sample), DIM).w(px(288.)))
            .child(
                div()
                    .bg(rgb(0x151618))
                    .h(px(5.))
                    .flex_1()
                    .child(div().h_full().w(relative(position)).bg(rgb(MINT))),
            )
            .child(
                label(format!("Мастер   {peak} дБFS"), TEXT)
                    .w(px(160.))
                    .text_right(),
            );
        let n = s.tracks.len();
        let rows = uniform_list(
            "tracks",
            n,
            cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                let Some(snap) = &view.client.snapshot else {
                    return Vec::new();
                };
                range
                    .filter_map(|index| {
                        snap.session
                            .tracks
                            .get(index)
                            .map(|t| view.track(cx, snap, index, t))
                    })
                    .collect()
            }),
        )
        .w_full()
        .flex_1()
        .min_h_0();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(controls)
            .child(status)
            .child(
                row()
                    .bg(rgb(0x1d1e20))
                    .p_2()
                    .child(label(format!("Дорожки  ·  {n}"), TEXT).flex_1())
                    .child(label(
                        "Уровни на момент остановки   ·   шаг 1 дБ   ·   правка при остановке",
                        DIM,
                    )),
            )
            .child(rows)
    }

    fn track(&self, cx: &Context<Self>, snap: &Snapshot, index: usize, t: &Track) -> Div {
        let color = if t.audio { 0xd9a79a } else { 0x8dbddd };
        let mode = if t.audio { "Аудио" } else { "MIDI" };
        let db = if t.gain > 0. {
            format!("{:+.2} дБ", 20. * t.gain.log10())
        } else {
            "−∞ дБ".into()
        };
        let gain = |key: &'static str, title, value| {
            self.edit(
                cx,
                snap,
                (key, index),
                title,
                Edit::Gain(t.id.clone(), value),
            )
        };
        row()
            .w_full()
            .h(px(43.))
            .bg(rgb(0x353739))
            .border_b_1()
            .border_color(rgb(BASE))
            .pr_2()
            .gap_2()
            .child(div().bg(rgb(color)).h_full().w(px(4.)))
            .child(label(format!("{:02}", index + 1), DIM).w(px(36.)))
            .child(label(mode, color).w(px(54.)))
            .child(label(t.name.clone(), TEXT).flex_1().min_w_0().truncate())
            .child(label(if t.writable { "" } else { "защищено" }, GOLD))
            .child(label(db, TEXT).w(px(112.)).text_right().mr_2())
            .child(gain("silence", "−∞", 0.))
            .child(gain("minus", "−1", step(t, -1)))
            .child(gain("plus", "+1", step(t, 1)))
            .child(gain("unity", "0 дБ", step(t, 0)))
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.watch(cx);
        let view = if let Some(s) = &self.client.snapshot {
            self.mixer(cx, s)
        } else {
            div().flex().flex_col().flex_1().justify_center().items_start().gap_3().px_4()
                .child(label("Открыть сессию Ardour", MINT).text_size(px(22.)))
                .child(label(self.source.clone(), TEXT))
                .child(label(format!("Каталог копий   ·   {}", self.dest), DIM))
                .child(label("Закройте исходную сессию. Будет скопирована вся папка вместе с медиа.", GOLD))
                .child(label("Поддерживаются доверенные локальные проекты без плагинов и готовых к записи дорожек.", DIM))
                .child(button(cx, "open", "Создать копию и открыть", !self.client.busy && !self.client.failed, |v, _, _| v.client.open()))
        };
        let help = "Пробел — пуск или стоп     ← → — переход на секунду     * — есть несохранённые изменения";
        let info = if self.client.message.is_empty() {
            help.to_owned()
        } else {
            self.client.message.clone()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BASE))
            .p_2()
            .gap_1()
            .text_color(rgb(TEXT))
            .font_family("DejaVu Sans")
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|v, key: &KeyDownEvent, _, cx| {
                if v.confirm || key.is_held || key.keystroke.modifiers != Modifiers::default() {
                    return;
                }
                let Some(s) = &v.client.snapshot else { return };
                let cmd = match key.keystroke.key.as_str() {
                    "space" if s.session.transport.stopped => Edit::Play,
                    "space" => Edit::Stop,
                    "left" => Edit::Seek(target(s, -1)),
                    "right" => Edit::Seek(target(s, 1)),
                    "home" => Edit::Seek(s.session.start.clamp(0, s.session.end.max(0))),
                    _ => return,
                };
                v.client.submit(&s.version.clone(), cmd);
                cx.notify();
            }))
            .child(self.header(cx))
            .child(view)
            .when(self.confirm, |b| {
                b.child(
                    row()
                        .bg(rgb(0x482e29))
                        .p_2()
                        .child(label("Закрыть без сохранения изменений?", TEXT).flex_1())
                        .child(button(
                            cx,
                            "cancel",
                            "Продолжить работу",
                            true,
                            |v, _, _| v.confirm = false,
                        ))
                        .child(button(
                            cx,
                            "discard",
                            "Закрыть без сохранения",
                            true,
                            |_, w, _| w.remove_window(),
                        )),
                )
            })
            .when_some(self.client.path.as_ref(), |b, p| {
                b.child(label(format!("Копия   ·   {}", p.display()), DIM).text_size(px(12.)))
            })
            .child(
                row()
                    .h(px(26.))
                    .child(
                        label(info, if self.client.failed { GOLD } else { TEXT })
                            .flex_1()
                            .truncate(),
                    )
                    .child(label("◢", DIM).on_mouse_down(MouseButton::Left, |_, w, _| {
                        w.start_window_resize(ResizeEdge::BottomRight)
                    })),
            )
    }
}
