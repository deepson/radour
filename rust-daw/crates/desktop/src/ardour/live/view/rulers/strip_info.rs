// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

// Logical height for the reference 2x display. Small is 51 physical pixels
// in the GTK theme. Other presets are 106, 216, 416 and 616.
pub(in super::super) const HEIGHTS: [(&str, u16); 6] = [
    ("Огромная", 308),
    ("Больше", 208),
    ("Большая", 108),
    ("Обычный", 53),
    ("Маленькая", 26),
    ("Исходная высота", 0),
];
const COLORS: [u32; 20] = [
    0xaa3939, 0xffaaaa, 0xd46a6a, 0x801515, 0x550000, 0xaa8e39, 0xffeaaa, 0xd4ba6a, 0x806515,
    0x554000, 0x343477, 0x8080b3, 0x565695, 0x1a1a59, 0x09093b, 0x2d882d, 0x88cc88, 0x55aa55,
    0x116611, 0x004400,
];

fn parse_color(text: &str) -> Option<u32> {
    let v = text.trim().strip_prefix('#').unwrap_or(text.trim());
    if v.len() != 6 || !v.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(v, 16).ok()
}

impl Live {
    pub(in super::super) fn open_strip_info(&mut self, id: &str, pos: Point<Pixels>, color: bool) {
        if let Some(r) = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == id))
        {
            let (menu, text) = if color {
                (Popup::Color(id.into()), format!("#{:06X}", r.color))
            } else {
                (Popup::Comment(id.into()), r.comment.clone())
            };
            self.float_at(menu, pos, text);
        }
    }

    fn commit_info(&mut self, f: Floating) {
        match &f.menu {
            Popup::Comment(id) => self.send(Action::Console(
                json!({"op":"console.comment","route":id,"text":f.text}),
            )),
            Popup::Color(id) => {
                if let Some(value) = parse_color(&f.text) {
                    self.send(Action::Console(
                        json!({"op":"console.color","route":id,"rgb":value}),
                    ));
                } else {
                    self.status = crate::tr("Введите шесть цифр RGB, например #565695").into();
                    self.floating = Some(f);
                }
            }
            _ => (),
        }
    }
    pub(super) fn info_key(&mut self, mut f: Floating, k: &Keystroke, cx: &mut Context<Self>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let note = matches!(f.menu, Popup::Comment(_));
        let enter = matches!(key, "enter" | "return");
        if enter && (!note || ctrl) {
            self.commit_info(f);
            return;
        }
        if ctrl && matches!(key, "a" | "ф") {
            f.replace = true;
        } else if ctrl && matches!(key, "c" | "с") {
            cx.write_to_clipboard(ClipboardItem::new_string(f.text.clone()));
        } else if matches!(key, "delete" | "backspace") {
            if f.replace {
                f.text.clear()
            } else {
                f.text.pop();
            }
            f.replace = false;
        } else {
            let input = if ctrl && matches!(key, "v" | "м") {
                cx.read_from_clipboard().and_then(|it| it.text())
            } else if ctrl || k.modifiers.alt {
                None
            } else if enter {
                Some("\n".into())
            } else if key == "space" {
                Some(" ".into())
            } else {
                k.key_char
                    .clone()
                    .or_else(|| (key.chars().count() == 1).then(|| key.to_string()))
            };
            if let Some(text) = input {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                let valid = if note {
                    text.chars()
                        .all(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                } else {
                    text.chars().all(|c| c.is_ascii_hexdigit() || c == '#')
                };
                let n = if f.replace { 0 } else { f.text.len() };
                if valid && !text.is_empty() && n + text.len() <= if note { 16384 } else { 7 } {
                    if f.replace {
                        f.text.clear();
                    }
                    f.replace = false;
                    f.text.push_str(&text)
                } else {
                    self.status = if note {
                        crate::tr("Комментарий до 16 КиБ")
                    } else {
                        crate::tr("Нужен цвет в формате #RRGGBB")
                    }
                    .into();
                }
            }
        }
        self.floating = Some(f);
    }
    pub(super) fn strip_info(&self, cx: &Context<Self>, f: &Floating) -> Div {
        let color = matches!(f.menu, Popup::Color(_));
        let w = if color { 296. } else { 368. };
        let h = if color { 152. } else { 232. };
        let x = f.x.min(self.dimensions.0 - w - 2.).max(0.);
        let y = f.y.min(self.dimensions.1 - h - 2.).max(0.);
        let mut d = stack()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .gap(px(5.))
            .p_2()
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }))
            .child(label(
                if color {
                    crate::tr("Цвет дорожки")
                } else {
                    crate::tr("Комментарии")
                },
                INK,
            ));
        let field = label(format!("{}▏", f.text), INK)
            .bg(if f.replace {
                dialog_style::selected(0x395f79)
            } else {
                dialog_style::entry(BLACK)
            })
            .px_1();
        if color {
            d = d
                .child(
                    pack()
                        .child(
                            div()
                                .w(px(52.))
                                .h(px(23.))
                                .bg(rgb(parse_color(&f.text).unwrap_or(BLACK))),
                        )
                        .child(field.flex_1().h(px(23.))),
                )
                .children(COLORS.chunks(10).map(|colors| {
                    pack().h(px(20.)).children(colors.iter().map(|&c| {
                        div()
                            .h_full()
                            .flex_1()
                            .cursor_pointer()
                            .bg(rgb(c))
                            .border_1()
                            .border_color(if parse_color(&f.text) == Some(c) {
                                rgb(surface(INK))
                            } else {
                                dialog_style::edge(BLACK)
                            })
                            .hover(|b| b.border_color(dialog_style::mint(GREEN)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    if let Some(f) = v.floating.as_mut() {
                                        f.text = format!("#{c:06X}");
                                        f.replace = true
                                    }
                                    cx.stop_propagation();
                                    cx.notify()
                                }),
                            )
                    }))
                }));
        } else {
            d = d
                .child(
                    div()
                        .id("channel-note")
                        .flex_1()
                        .min_h_0()
                        .bg(dialog_style::entry(BLACK))
                        .overflow_y_scroll()
                        .child(field.whitespace_normal().w_full()),
                )
                .child(
                    label(
                        crate::tr("Enter   Новая строка    ·    Ctrl+Enter   Сохранить"),
                        MUTED,
                    )
                    .text_size(px(11.)),
                );
        }
        d.child(
            pack()
                .justify_end()
                .child(tool(
                    cx,
                    "cancel-info",
                    crate::tr("Отмена"),
                    false,
                    |v, _, _| v.floating = None,
                ))
                .child(tool(
                    cx,
                    "apply-info",
                    crate::tr("ОК"),
                    true,
                    |v, _, _| {
                        if let Some(f) = v.floating.take() {
                            v.commit_info(f)
                        }
                    },
                )),
        )
    }
}
