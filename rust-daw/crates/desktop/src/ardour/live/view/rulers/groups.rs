// SPDX-License-Identifier: GPL-3.0-or-later
//! Native route groups above the strips in the mixer. A tab belongs to one
//! contiguous run. Tracks that are hidden retain their membership.
use super::*;
use daw_control::engine::RouteGroup;

#[derive(Clone)]
struct GroupStart(String);
impl Render for GroupStart {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        label(crate::tr("↔  Группа"), INK)
            .px_2()
            .bg(rgb(BAR))
            .shadow_md()
    }
}
fn command(g: &RouteGroup) -> Action {
    Action::Console(json!({"op":"console.group","group":g.id,"tracks":g.tracks,
        "name":g.name,"rgb":g.rgb,"active":g.active,"gain":g.gain,"relative":g.relative,
        "mute":g.mute,"solo":g.solo,"select":g.select,"color":g.color}))
}
impl Live {
    pub(in super::super) fn route_tint(s: &State, r: &Strip) -> u32 {
        s.music
            .groups
            .iter()
            .find(|g| g.color && g.rgb != 0 && g.tracks.contains(&r.id))
            .map_or_else(|| mixer::color(r), |g| g.rgb)
    }
    pub(in super::super) fn group_tab(
        &self,
        cx: &Context<Self>,
        i: usize,
        r: &Strip,
        group: Option<&RouteGroup>,
    ) -> Div {
        let id = r.id.clone();
        let other = id.clone();
        let base = div()
            .flex()
            .flex_none()
            .w_full()
            .h(px(21.))
            .bg(rgb(BLACK))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.open_group(&id, e.position);
                    cx.stop_propagation();
                    cx.notify()
                }),
            );
        if let Some(g) = group {
            let item = g.clone();
            let color = if g.rgb == 0 { 0xa98e3a } else { g.rgb };
            let text_color = if g.active
                && (color >> 16) * 3 + ((color >> 8) & 255) * 6 + (color & 255) > 1190
            {
                BLACK
            } else {
                INK
            };
            base.child(
                label(g.name.clone(), text_color)
                    .id(("group-tab", i))
                    .w_full()
                    .h_full()
                    .text_size(px(11.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_t(px(16.))
                    .bg(rgb(if g.active {
                        color
                    } else {
                        tint(color, BLACK, 38)
                    }))
                    .truncate()
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if !item.protected {
                            let mut g = item.clone();
                            g.active = !g.active;
                            v.send(command(&g));
                        } else {
                            v.status = crate::tr("Группа с VCA или подгруппой защищена").into()
                        }
                        cx.notify()
                    })),
            )
        } else {
            base.child(
                div()
                    .id(("group-create", i))
                    .size_full()
                    .cursor_crosshair()
                    .hover(|b| b.bg(rgb(0x282828)))
                    .on_drag(GroupStart(r.id.clone()), |g, _, _, cx| {
                        cx.new(|_| g.clone())
                    })
                    .drag_over::<GroupStart>(|s, _, _, _| s.bg(rgb(0x705e36)))
                    .on_drop(cx.listener(move |v, item: &GroupStart, w, cx| {
                        cx.stop_propagation();
                        if let Some(s) = v.state.as_ref() {
                            let rows: Vec<_> = s
                                .music
                                .console
                                .iter()
                                .filter(|r| !r.master && !v.views.tracks.hidden(&r.id))
                                .collect();
                            if let (Some(a), Some(b)) = (
                                rows.iter().position(|r| r.id == item.0),
                                rows.iter().position(|r| r.id == other),
                            ) {
                                let ids = rows[a.min(b)..=a.max(b)]
                                    .iter()
                                    .map(|r| r.id.clone())
                                    .collect();
                                v.new_group(ids, w.mouse_position());
                            }
                        }
                        cx.notify();
                    })),
            )
        }
    }
    fn new_group(&mut self, tracks: Vec<String>, at: Point<Pixels>) {
        let Some(s) = self.state.as_ref() else { return };
        if tracks.is_empty()
            || tracks.len() > 256
            || tracks.iter().any(|id| {
                !s.music.console.iter().any(|r| !r.master && r.id == *id)
                    || s.music.groups.iter().any(|g| g.tracks.contains(id))
            })
        {
            self.status = crate::tr("Выберите до 256 свободных дорожек или шин без мастера").into();
            return;
        }
        let name = (1..)
            .map(|i| crate::i18n::message("Группа {i}", &[format_args!("{i}")]))
            .find(|n| !s.music.groups.iter().any(|g| g.name == *n))
            .unwrap();
        let g = RouteGroup {
            id: String::new(),
            name: name.clone(),
            rgb: 0xa98d39,
            tracks,
            active: true,
            relative: true,
            gain: true,
            mute: true,
            solo: true,
            select: true,
            color: false,
            protected: false,
        };
        self.float_at(Popup::Group(Box::new(g)), at, name);
    }
    pub(in super::super) fn open_group(&mut self, id: &str, at: Point<Pixels>) {
        if let Some(g) = self.state.as_ref().and_then(|s| {
            s.music
                .groups
                .iter()
                .find(|g| g.tracks.iter().any(|k| k == id))
        }) {
            if g.protected {
                self.status = crate::tr("Группа с VCA или подгруппой защищена").into();
                return;
            }
            self.float_at(Popup::Group(Box::new(g.clone())), at, g.name.clone());
        } else {
            let ids = if self.selected_lane(id) {
                self.marked_lanes()
            } else {
                vec![id.to_owned()]
            };
            self.new_group(ids, at);
        }
    }
    fn save_group(&mut self, mut f: Floating) {
        let Popup::Group(g) = &mut f.menu else { return };
        g.name = f.text.trim().to_owned();
        if g.name.is_empty()
            || g.name.len() > 128
            || g.name.contains([':', '/', '\\'])
            || g.tracks.is_empty()
        {
            self.status = crate::tr("Укажите имя и хотя бы одну дорожку").into();
            self.floating = Some(f);
            return;
        }
        self.send(command(g));
    }
    pub(super) fn group_key(&mut self, mut f: Floating, k: &Keystroke, cx: &mut Context<Self>) {
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let key = k.key.as_str();
        match key {
            "enter" | "return" => return self.save_group(f),
            "backspace" | "delete" => {
                if f.replace {
                    f.text.clear()
                } else {
                    f.text.pop();
                }
                f.replace = false;
            }
            "a" | "ф" if ctrl => f.replace = true,
            _ => {
                let text = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|x| x.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else if key == "space" {
                    Some(" ".to_string())
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.to_string()))
                };
                if let Some(s) = text
                    && !s.chars().any(char::is_control)
                    && s.len() + if f.replace { 0 } else { f.text.len() } <= 128
                {
                    if f.replace {
                        f.text.clear();
                    }
                    f.text.push_str(&s);
                    f.replace = false;
                }
            }
        }
        self.floating = Some(f);
    }

    pub(super) fn group_form(&self, cx: &Context<Self>, f: &Floating, g: &RouteGroup) -> Div {
        let id = g.id.clone();
        let width = 354.;
        let height = 264.;
        let mut toggles = stack().w(px(167.)).flex_none().gap(px(2.));
        for (i, (caption, on)) in [
            (crate::tr("Активно"), g.active),
            (crate::tr("Усиление"), g.gain),
            (crate::tr("   Относительное"), g.relative),
            (crate::tr("Приглушение"), g.mute),
            (crate::tr("Солирование"), g.solo),
            (crate::tr("Выделение"), g.select),
            (crate::tr("Общий цвет"), g.color),
        ]
        .into_iter()
        .enumerate()
        {
            toggles = toggles.child(
                tool(
                    cx,
                    ("group-link", i),
                    format!("{}  {caption}", if on { "☑" } else { "□" }),
                    false,
                    move |v, _, _| {
                        if let Some(Floating {
                            menu: Popup::Group(item),
                            ..
                        }) = &mut v.floating
                        {
                            let bit = match i {
                                0 => &mut item.active,
                                1 => &mut item.gain,
                                2 => &mut item.relative,
                                3 => &mut item.mute,
                                4 => &mut item.solo,
                                5 => &mut item.select,
                                _ => &mut item.color,
                            };
                            *bit = !*bit;
                        }
                    },
                )
                .justify_start()
                .h(px(20.))
                .flex_none()
                .text_size(px(11.)),
            );
        }
        let mut members = stack()
            .flex_1()
            .h_full()
            .id("group-members")
            .overflow_y_scroll()
            .bg(dialog_style::entry(BLACK));
        if let Some(s) = self.state.as_ref() {
            for (i, r) in s.music.console.iter().enumerate().filter(|(_, r)| {
                !r.master
                    && !s
                        .music
                        .groups
                        .iter()
                        .any(|k| k.id != id && k.tracks.contains(&r.id))
            }) {
                let key = r.id.clone();
                members = members.child(
                    tool(
                        cx,
                        ("group-member", i),
                        r.name.clone(),
                        g.tracks.contains(&r.id),
                        move |v, _, _| {
                            if let Some(Floating {
                                menu: Popup::Group(item),
                                ..
                            }) = &mut v.floating
                            {
                                if item.tracks.contains(&key) {
                                    item.tracks.retain(|k| k != &key)
                                } else if item.tracks.len() < 256 {
                                    item.tracks.push(key.clone())
                                }
                            }
                        },
                    )
                    .justify_start()
                    .h(px(20.))
                    .flex_none()
                    .truncate()
                    .text_size(px(11.)),
                );
            }
        }
        stack()
            .absolute()
            .left(px(
                (f.x - width / 2.).clamp(0., (self.dimensions.0 - width).max(0.))
            ))
            .top(px(
                (f.y - height / 2.).clamp(0., (self.dimensions.1 - height).max(0.))
            ))
            .w(px(width))
            .h(px(height))
            .gap(px(5.))
            .p_2()
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .occlude()
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }))
            .child(
                pack().child(label(crate::tr("Имя"), INK).w(px(32.))).child(
                    label(format!("{}▏", f.text), INK)
                        .px_1()
                        .flex_1()
                        .bg(if f.replace {
                            dialog_style::selected(0x395f79)
                        } else {
                            dialog_style::entry(BLACK)
                        })
                        .truncate(),
                ),
            )
            .child(
                pack()
                    .child(label(crate::tr("Разделяются"), MUTED).w(px(167.)))
                    .child(label(
                        crate::i18n::message("Каналы · {}", &[format_args!("{}", g.tracks.len())]),
                        MUTED,
                    )),
            )
            .child(
                pack()
                    .items_start()
                    .h(px(153.))
                    .flex_none()
                    .child(toggles)
                    .child(members),
            )
            .child(
                pack().children(
                    [
                        0xa98d39, 0xad4342, 0xdf7a45, 0x985ea1, 0x4562a1, 0x4e8799, 0x368669,
                        0x96a654,
                    ]
                    .into_iter()
                    .map(|color| {
                        div()
                            .flex_1()
                            .h(px(12.))
                            .cursor_pointer()
                            .bg(rgb(color))
                            .border_1()
                            .border_color(if color == g.rgb {
                                rgb(surface(INK))
                            } else {
                                dialog_style::edge(BLACK)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, _, _, cx| {
                                    if let Some(Floating {
                                        menu: Popup::Group(item),
                                        ..
                                    }) = &mut v.floating
                                    {
                                        item.rgb = color
                                    }
                                    cx.notify();
                                }),
                            )
                    }),
                ),
            )
            .child(
                pack()
                    .justify_end()
                    .when(!id.is_empty(), |b| {
                        b.child(
                            tool(
                                cx,
                                "ungroup",
                                crate::tr("Разгруппировать"),
                                false,
                                move |v, _, _| {
                                    v.floating = None;
                                    v.send(Action::Console(
                                        json!({"op":"console.ungroup","group":id}),
                                    ));
                                },
                            )
                            .text_size(px(11.)),
                        )
                    })
                    .child(tool(
                        cx,
                        "cancel-group",
                        crate::tr("Отмена"),
                        false,
                        |v, _, _| v.floating = None,
                    ))
                    .child(tool(
                        cx,
                        "apply-group",
                        if g.id.is_empty() {
                            crate::tr("Создать")
                        } else {
                            crate::tr("Применить")
                        },
                        true,
                        |v, _, _| {
                            if let Some(f) = v.floating.take() {
                                v.save_group(f)
                            }
                        },
                    )),
            )
    }
}
