// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[derive(Default)]
pub(super) struct Picker {
    index: usize,
    scroll: ScrollHandle,
    form: Option<(&'static str, String)>,
    message: String,
}
impl Picker {
    pub(super) fn status(&self) -> Value {
        json!({"row":self.index,"action":self.form.as_ref().map(|(op,_)|op),"message":self.message})
    }
}
impl Panel {
    pub(in super::super) fn accept_preset(&mut self, a: &Value) {
        if a["route"] != self.route || a["slot"] != self.slot {
            return;
        }
        let name = a["name"].as_str().unwrap_or_default();
        match a["action"].as_str().unwrap_or_default() {
            "save" | "apply" | "update" => self.last_preset = name.to_owned(),
            "rename" if self.last_preset == name => {
                self.last_preset = a["new_name"].as_str().unwrap_or_default().into()
            }
            "delete" if self.last_preset == name => self.last_preset.clear(),
            _ => (),
        }
    }
    pub(super) fn preset_button(
        &self,
        s: &State,
        fx: &Slot,
        cx: &Context<Live>,
        width: f32,
    ) -> Stateful<Div> {
        let name = if self.last_preset.is_empty() {
            crate::tr("Пресеты").to_owned()
        } else {
            let modified = !s.presets.matches(fx, &self.last_preset);
            format!("{}{}", if modified { "* " } else { "" }, self.last_preset)
        };
        let open = self.presets.is_some();
        let caption = if width < 445. {
            "▾".to_owned()
        } else {
            let mut short = name.chars().take(17).collect::<String>();
            if short.len() < name.len() {
                short.push('…')
            }
            format!("{short}  ▾")
        };
        tool(cx, "lv2-presets", caption, open, move |v, _, _| {
            let Some(p) = v.inspector.as_mut() else {
                return;
            };
            p.blur();
            if !open {
                let Some(s) = v.state.as_ref() else { return };
                let Some((_, fx)) = p.instance(s) else { return };
                let index = s
                    .presets
                    .entries(fx)
                    .iter()
                    .position(|e| e.name == p.last_preset)
                    .unwrap_or_default();
                let scroll = ScrollHandle::new();
                scroll.scroll_to_item(index);
                p.presets = Some(Picker {
                    index,
                    scroll,
                    ..Picker::default()
                });
            }
        })
        .w(px(if width < 445. { 23. } else { 146. }))
        .overflow_hidden()
    }
}
impl Live {
    fn choose_preset(&mut self, op: &'static str, row: Option<usize>) {
        if self.waiting {
            return;
        }
        let (Some(s), Some(p)) = (&self.state, self.inspector.as_mut()) else {
            return;
        };
        let Some((_, fx)) = p.instance(s) else { return };
        let Some(pick) = p.presets.as_mut() else {
            return;
        };
        let entries = s.presets.entries(fx);
        let last = entries.len().saturating_sub(1);
        pick.index = row.unwrap_or(pick.index).min(last);
        let Some(item) = entries.get(pick.index) else {
            return;
        };
        pick.message.clear();
        if op == "select" {
            pick.form = None;
            pick.scroll.scroll_to_item(pick.index);
            return;
        }
        if op == "back" {
            if pick.form.take().is_none() {
                p.presets = None;
            }
            return;
        }
        if matches!(op, "rename" | "update" | "delete") && !item.user {
            return;
        }
        if matches!(op, "save" | "rename" | "update" | "delete") {
            pick.form = Some((
                op,
                if op == "save" {
                    String::new()
                } else {
                    item.name.to_owned()
                },
            ));
            return;
        }
        let (action, input) = if op == "confirm" {
            let Some((action, input)) = &pick.form else {
                return;
            };
            (*action, input.trim())
        } else {
            (op, "")
        };
        if matches!(action, "rename" | "save")
            && (input.is_empty()
                || entries
                    .iter()
                    .any(|e| e.name.to_lowercase() == input.to_lowercase()))
        {
            pick.message = crate::tr("Укажите новое уникальное имя").into();
            return;
        }
        let name = match action {
            "save" => input,
            "undo" | "redo" => "",
            _ => item.name,
        };
        let new_name = if action == "rename" { input } else { "" };
        let cmd = json!({"op":"console.preset","action":action,"route":p.route,"slot":p.slot,"name":name,"new_name":new_name});
        if action == "apply" || action == "save" {
            p.presets = None;
        } else {
            pick.form = None;
            pick.index = 0;
            pick.scroll.scroll_to_item(0);
        }
        self.send(Action::Console(cmd))
    }
    pub(super) fn preset_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.inspector.as_mut().and_then(|p| p.presets.as_mut()) else {
            return false;
        };
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let index = p.index;
        match key {
            "escape" => self.choose_preset("back", None),
            "enter" | "return" => {
                let action = if p.form.is_some() { "confirm" } else { "apply" };
                self.choose_preset(action, None)
            }
            _ if p.form.is_some() => {
                let Some((action, text)) = &mut p.form else {
                    return true;
                };
                if matches!(*action, "save" | "rename") {
                    p.message.clear();
                    if ctrl && matches!(key, "a" | "ф") {
                        text.clear()
                    } else if matches!(key, "backspace" | "delete") {
                        text.pop();
                    } else {
                        let input = if ctrl && matches!(key, "v" | "м") {
                            cx.read_from_clipboard().and_then(|x| x.text())
                        } else if ctrl || k.modifiers.alt {
                            None
                        } else if key == "space" {
                            Some(" ".to_string())
                        } else {
                            k.key_char
                                .clone()
                                .or_else(|| (key.chars().count() == 1).then(|| key.to_owned()))
                        };
                        if let Some(input) = input {
                            text.extend(
                                input
                                    .chars()
                                    .filter(|c| !c.is_control())
                                    .take(64usize.saturating_sub(text.chars().count())),
                            );
                        }
                    }
                }
            }
            "up" | "down" | "home" | "end" => self.choose_preset(
                "select",
                Some(match key {
                    "up" => index.saturating_sub(1),
                    "down" => index + 1,
                    "home" => 0,
                    _ => usize::MAX,
                }),
            ),
            "z" | "я" if ctrl => {
                self.choose_preset(if k.modifiers.shift { "redo" } else { "undo" }, None)
            }
            "s" | "ы" if ctrl => self.choose_preset("save", None),
            "f2" => self.choose_preset("rename", None),
            "delete" => self.choose_preset("delete", None),
            _ => (),
        }
        true
    }
}
impl Picker {
    pub(super) fn draw(
        &self,
        cx: &Context<Live>,
        fx: &Slot,
        s: &State,
        bounds: Bounds<Pixels>,
        title: Div,
    ) -> Div {
        let bank = &s.presets;
        let entries = bank.entries(fx);
        let current = self.index.min(entries.len() - 1);
        let writable = bank.available();
        let mut list = stack()
            .id("preset-list")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .flex_1()
            .bg(dialog_style::entry(BLACK));
        for (i, p) in entries.iter().enumerate() {
            list = list.child(
                pack()
                    .w_full()
                    .h(px(23.))
                    .flex_none()
                    .px_1()
                    .bg(if current == i {
                        dialog_style::selected(0x345570)
                    } else {
                        dialog_style::entry(BLACK)
                    })
                    .cursor_pointer()
                    .when(current != i, |d| {
                        d.hover(|d| d.bg(dialog_style::hover(0x46525b)))
                    })
                    .child(label(if p.active { "✓" } else { "" }, GREEN).w(px(17.)))
                    .child(label(p.name.to_owned(), INK).flex_1().min_w_0().truncate())
                    .child(
                        label(
                            if p.user {
                                crate::tr("Мои")
                            } else {
                                crate::tr("Заводские")
                            },
                            MUTED,
                        )
                        .text_size(px(11.)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            v.choose_preset(
                                if e.click_count >= 2 {
                                    "apply"
                                } else {
                                    "select"
                                },
                                Some(i),
                            );
                            cx.notify()
                        }),
                    ),
            );
        }
        let button = |id: &'static str, caption: &'static str, accent| {
            tool(cx, id, caption, accent, move |v, _, _| {
                v.choose_preset(id, None)
            })
        };
        let mut bar = pack()
            .w_full()
            .px_1()
            .h(px(28.))
            .flex_none()
            .id("preset-actions")
            .overflow_x_scroll();
        let mut hint = if writable {
            crate::tr("Двойной щелчок или Enter — применить. Ctrl+S — новый пресет.")
        } else {
            crate::tr("Библиотека недоступна для записи. Заводские пресеты доступны.")
        };
        if let Some((action, text)) = &self.form {
            let prompt = match *action {
                "delete" => crate::tr("Удалить"),
                "update" => crate::tr("Перезаписать"),
                "rename" => crate::tr("Новое имя"),
                _ => crate::tr("Сохранить как"),
            };
            let input = matches!(*action, "save" | "rename");
            bar = bar
                .child(label(prompt, INK))
                .child(
                    field(format!("{}{}", text, if input { "│" } else { "" }))
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(button("confirm", crate::tr("ОК"), true))
                .child(button("back", crate::tr("Отмена"), false));
            hint = if input {
                crate::tr("До 64 знаков. Enter — сохранить, Esc — отменить.")
            } else {
                crate::tr("Enter — подтвердить изменение пресета. Esc — отменить.")
            };
        } else {
            bar = bar.child(button("apply", crate::tr("Применить"), true));
            if writable {
                bar = bar.child(button("save", crate::tr("+ Новый"), false));
                if entries[current].user {
                    bar = bar
                        .child(button("update", crate::tr("Обновить"), false))
                        .child(button("rename", crate::tr("Имя"), false))
                        .child(button("delete", crate::tr("Удалить"), false));
                }
                bar = bar.child(div().flex_1());
                if bank.history(&fx.uri, false) {
                    bar = bar.child(button("undo", crate::tr("Отмена"), false))
                }
                if bank.history(&fx.uri, true) {
                    bar = bar.child(button("redo", crate::tr("Повтор"), false))
                }
            }
        }
        if !self.message.is_empty() {
            hint = &self.message;
        }
        stack()
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .occlude()
            .bg(dialog_style::panel(BAR))
            .border_1()
            .border_color(dialog_style::edge(0x0d0e0e))
            .overflow_hidden()
            .rounded(px(5.))
            .shadow_lg()
            .child(title)
            .child(list)
            .child(bar)
            .child(
                label(
                    hint.to_owned(),
                    if self.message.is_empty() { MUTED } else { GOLD },
                )
                .h(px(21.))
                .px_1()
                .text_size(px(11.))
                .truncate(),
            )
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                if let Some(p) = v.inspector.as_mut() {
                    p.blur();
                }
                cx.notify()
            }))
    }
}
