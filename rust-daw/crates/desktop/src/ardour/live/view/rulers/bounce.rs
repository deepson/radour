// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-14. Snapshot the destination when the naming prompt opens.
use super::*;

#[derive(Clone)]
pub(super) struct Panel {
    revision: u64,
    tracks: Vec<String>,
    start: i64,
    end: i64,
    rate: u32,
    replace: bool,
    processed: bool,
}
fn valid(text: &str) -> bool {
    let s = text.trim();
    !matches!(s, "" | "." | "..")
        && s.len() <= 128
        && !s.contains(['\\', '/'])
        && !s.chars().any(char::is_control)
}
impl Live {
    pub(super) fn start_bounce(&mut self, replace: bool, processed: bool) {
        let Some(s) = self.state.as_ref() else { return };
        if self.waiting || s.snap.session.transport.rolling || s.punch.is_some() {
            self.status = crate::tr("Перед сведением остановите транспорт").into();
            return;
        }
        let tracks = self.audio_lanes();
        let Some((start, end)) = self.audio_range().filter(|(a, b)| {
            b - a >= 64 && self.edit.spans().len() == 1 && (1..=32).contains(&tracks.len())
        }) else {
            self.status =
                crate::tr("Выберите один диапазон от 64 отсчётов на 1–32 аудиодорожках").into();
            return;
        };
        let panel = Panel {
            tracks,
            start,
            end,
            rate: s.model.rate,
            replace,
            processed,
            revision: s.snap.version.revision,
        };
        let at = self
            .pointer
            .unwrap_or_else(|| point(px(self.dimensions.0 / 2.), px(self.dimensions.1 / 2.)));
        self.float_at(
            Popup::Bounce(Box::new(panel)),
            point(at.x - px(168.), at.y - px(81.)),
            if replace {
                crate::tr("Объединено")
            } else {
                crate::tr("Сведение")
            }
            .into(),
        );
    }
    pub(super) fn submit_bounce(&mut self) {
        let Some(Floating {
            menu: Popup::Bounce(p),
            text,
            ..
        }) = &self.floating
        else {
            return;
        };
        if !valid(text) || self.waiting {
            return;
        }
        if self
            .state
            .as_ref()
            .is_none_or(|s| s.snap.version.revision != p.revision)
        {
            self.status = crate::tr("Сессия изменилась. Выделите диапазон заново").into();
            self.floating = None;
            return;
        }
        let a = json!({"op":"clip.bounce","tracks":p.tracks,"start":p.start,"end":p.end,"name":text.trim(),
            "replace":p.replace,"processed":p.processed});
        self.floating = None;
        self.status = crate::tr("Сведение в новые аудиофайлы…").into();
        self.send(Action::Clip(a));
    }
    pub(super) fn render_bounce(&self, cx: &Context<Self>, f: &Floating, p: &Panel) -> Div {
        let ok = valid(&f.text);
        let warning = p.replace && p.processed;
        let msg = if warning {
            crate::tr("Вставки останутся включены и обработают звук повторно.")
        } else if !ok {
            crate::tr("Задайте имя без косых черт, до 128 байт UTF-8.")
        } else if p.replace {
            crate::tr("Ctrl+Z вернёт исходные области. Звук останется в списке источников.")
        } else {
            crate::tr("Сведение появится в списке «Источники». Плейлист сохранится.")
        };
        stack()
            .absolute()
            .left(px(f.x.clamp(0., (self.dimensions.0 - 336.).max(0.))))
            .top(px(f.y.clamp(0., (self.dimensions.1 - 172.).max(0.))))
            .w(px(336.))
            .p_2()
            .gap(px(4.))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .bg(dialog_style::raised(BAR))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }))
            .child(
                row()
                    .w_full()
                    .h(px(23.))
                    .child(label(crate::tr("Название"), INK))
                    .child(
                        label(format!("{}▏", f.text), if ok { INK } else { RED })
                            .flex_1()
                            .min_w_0()
                            .px_1()
                            .h(px(22.))
                            .truncate()
                            .bg(if f.replace {
                                dialog_style::selected(0x395f79)
                            } else {
                                dialog_style::entry(BLACK)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|v, _, _, cx| {
                                    if let Some(f) = v.floating.as_mut() {
                                        f.replace = true;
                                    }
                                    cx.notify();
                                }),
                            ),
                    ),
            )
            .child(
                label(
                    crate::i18n::message(
                        "{}  —  {}     ·     дорожек {}",
                        &[
                            format_args!("{}", clock(p.start as u64, p.rate)),
                            format_args!("{}", clock(p.end as u64, p.rate)),
                            format_args!("{}", p.tracks.len()),
                        ],
                    ),
                    MUTED,
                )
                .text_size(px(11.))
                .h(px(18.)),
            )
            .child(
                row()
                    .h(px(22.))
                    .child(
                        tool(
                            cx,
                            "bounce-fx",
                            crate::tr("С обработкой"),
                            p.processed,
                            |v, _, _| {
                                if let Some(Floating {
                                    menu: Popup::Bounce(p),
                                    ..
                                }) = v.floating.as_mut()
                                {
                                    p.processed = !p.processed;
                                }
                            },
                        )
                        .flex_1(),
                    )
                    .child(
                        tool(
                            cx,
                            "bounce-replace",
                            crate::tr("Заменить выделение"),
                            p.replace,
                            |v, _, _| {
                                if let Some(Floating {
                                    menu: Popup::Bounce(p),
                                    ..
                                }) = v.floating.as_mut()
                                {
                                    p.replace = !p.replace;
                                }
                            },
                        )
                        .flex_1(),
                    ),
            )
            .child(
                label(msg, if warning || !ok { GOLD } else { INK })
                    .text_size(px(11.))
                    .h(px(38.)),
            )
            .child(
                row()
                    .h(px(23.))
                    .justify_end()
                    .child(
                        tool(
                            cx,
                            "bounce-cancel",
                            crate::tr("Отмена"),
                            false,
                            |v, _, _| v.floating = None,
                        )
                        .w(px(93.)),
                    )
                    .child(
                        tool(
                            cx,
                            "bounce-confirm",
                            if p.replace {
                                crate::tr("Объединить")
                            } else {
                                crate::tr("Свести")
                            },
                            ok,
                            |v, _, _| v.submit_bounce(),
                        )
                        .w(px(104.))
                        .opacity(if ok { 1. } else { 0.4 }),
                    ),
            )
    }
}
