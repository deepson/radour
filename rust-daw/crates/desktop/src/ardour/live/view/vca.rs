// SPDX-License-Identifier: GPL-3.0-or-later
// MIX-05. Badges show direct parents, while gain and lamps include indirect
// control. Like Ardour's VCA strip this has no processor box or audio I/O.
use super::*;
use daw_control::engine::Vca;

pub(super) fn number(id: &str) -> Option<u32> {
    id.strip_prefix("vca:")?.parse().ok()
}

// Do not hide a second, direct path to an ancestor. Only descendants and
// the channel itself are invalid. The engine repeats this check on commit.
fn blocked(vcas: &[Vca], route: &str) -> HashSet<String> {
    let mut ids = HashSet::new();
    let mut stack = vec![route];
    while let Some(here) = stack.pop() {
        if !ids.insert(here.to_owned()) {
            continue;
        }
        if let Some(v) = vcas.iter().find(|p| p.id == here) {
            stack.extend(v.members.iter().map(String::as_str));
        }
    }
    ids
}
fn number_plate(v: &Vca) -> Div {
    let c = v.rgb;
    let light = (c >> 16) * 3 + ((c >> 8) & 255) * 6 + (c & 255) > 1430;
    field(v.number.to_string())
        .px_0()
        .flex_1()
        .min_w_0()
        .h_full()
        .text_size(px(11.))
        .bg(shade(tint(c, 0xffffff, 90), tint(c, 0, 85)))
        .text_color(if light { rgb(BLACK) } else { rgb(surface(INK)) })
}

impl Live {
    pub(super) fn vca_badge(&self, cx: &Context<Self>, s: &State, id: &str) -> Div {
        let mut badges = pack().w_full().h(px(18.)).gap(px(1.)).overflow_hidden();
        let assigned = s
            .music
            .vcas
            .iter()
            .filter(|v| v.members.iter().any(|m| m == id))
            .collect::<Vec<_>>();
        let count = assigned.len();
        let limit = if number(id).is_some() {
            2
        } else if self.views.tracks.narrow(id) {
            3
        } else {
            4
        };
        if count == 0 {
            badges = badges.child(field("‐VCA‐").h_full().px_0().text_size(px(11.)).flex_1());
        } else {
            let show = if count > limit { limit - 1 } else { count };
            for v in assigned.iter().take(show) {
                badges = badges.child(number_plate(v));
            }
            if count > show {
                badges = badges.child(
                    field(format!("+{}", count - show))
                        .h_full()
                        .text_size(px(10.))
                        .flex_1()
                        .px_0(),
                );
            }
        }
        for button in [MouseButton::Left, MouseButton::Right] {
            let target = id.to_owned();
            badges = badges.on_mouse_down(
                button,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.vca_menu(&target, e.position, false);
                    cx.notify()
                }),
            );
        }
        badges.cursor_pointer().hover(|b| b.bg(rgb(0x71a1b7)))
    }

    pub(super) fn vca_popup(
        &self,
        cx: &Context<Self>,
        route: &str,
        pos: Point<Pixels>,
        edit: bool,
    ) -> Div {
        let Some(s) = self.state.as_ref() else {
            return div();
        };
        let vcas = &s.music.vcas;
        let mut items = Vec::new();
        let item = |title: String, on: bool| {
            pack()
                .h(px(20.))
                .w_full()
                .px(px(4.))
                .cursor_pointer()
                .child(label(if on { "✓" } else { "" }, INK).w(px(14.)))
                .child(label(title, INK).truncate().flex_1())
                .hover(|b| b.bg(rgb(0x476879)))
        };
        let apply = |title: String, on: bool, action: Value| {
            item(title, on).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.floating = None;
                    v.send(Action::Console(action.clone()));
                    cx.notify();
                }),
            )
        };
        if edit {
            let Some(vca) = vcas.iter().find(|v| v.id == route) else {
                return div();
            };
            let id = route.to_owned();
            let name = vca.name.clone();
            items.push(
                item(crate::tr("Переименовать…").into(), false).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.rename_vca(&id, &name, pos);
                        cx.notify()
                    }),
                ),
            );
            if vca.removable {
                items.push(apply(
                    crate::tr("Удалить VCA").into(),
                    false,
                    json!({"op":"console.vca_remove","number":vca.number}),
                ));
            } else {
                items.push(
                    label(crate::tr("VCA используется"), MUTED)
                        .pl(px(18.))
                        .h(px(20.)),
                );
            }
        } else {
            let exclude = blocked(vcas, route);
            let mut detach = false;
            for v in vcas.iter().filter(|v| !exclude.contains(&v.id)) {
                let active = v.members.iter().any(|x| x == route);
                detach |= active;
                items.push(apply(v.name.clone(),active,json!({"op":"console.vca_assign","route":route,"number":v.number,"enabled":!active})));
            }
            if detach {
                items.push(apply(
                    crate::tr("Снять все назначения").into(),
                    false,
                    json!({"op":"console.vca_assign","route":route,"number":0,"enabled":false}),
                ));
            }
            if items.is_empty() {
                items.push(
                    label(crate::tr("Нет доступных VCA"), MUTED)
                        .px_1()
                        .h(px(20.)),
                );
            }
        }
        let width = 183.;
        let height = (items.len() as f32 * 20. + 6.).min(self.dimensions.1 - 4.);
        stack()
            .absolute()
            .left(px(f32::from(pos.x).min(self.dimensions.0 - width).max(0.)))
            .top(px(f32::from(pos.y).min(self.dimensions.1 - height).max(0.)))
            .w(px(width))
            .h(px(height))
            .p(px(2.))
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
                stack()
                    .flex_1()
                    .id(SharedString::from(format!("vca-menu-{route}")))
                    .overflow_y_scroll()
                    .children(items),
            )
    }

    pub(super) fn vca_strip(&self, cx: &Context<Self>, s: &State, vca: &Vca, h: f32) -> Div {
        let g = self.slide_gain(&vca.id, None).unwrap_or(vca.gain);
        let (bounds, bar) = Self::vertical_fader(g, vca.max, true, 0x40516a);
        let slider = self.watch_vca(cx, vca, bounds, bar);
        let mut switches = pack().h(px(21.));
        for (text, op, on, indirect, tone) in [
            (
                crate::tr("М"),
                "console.vca_mute",
                vca.mute,
                vca.implicit_mute,
                0xecd829,
            ),
            (
                crate::tr("С"),
                "console.vca_solo",
                vca.solo,
                vca.implicit_solo,
                0x65cf66,
            ),
        ] {
            let n = vca.number;
            switches = switches.child(
                field(text)
                    .flex_1()
                    .px_0()
                    .cursor_pointer()
                    .when(indirect && !on, |b| b.border_2().border_color(rgb(tone)))
                    .when(on, |b| {
                        b.bg(shade(tint(tone, 0, 75), tone)).text_color(rgb(BLACK))
                    })
                    .hover(|b| b.border_color(rgb(surface(INK))))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            v.send(Action::Console(json!({"op":op,"number":n,"enabled":!on})));
                            cx.notify();
                        }),
                    ),
            );
        }
        let id = vca.id.clone();
        let key = id.clone();
        let name = vca.name.clone();
        let tall = h >= 488.;
        let medium = h >= 306.;
        let slide = if tall {
            (h * 0.30).max(146.) - 8.
        } else if medium {
            84.
        } else {
            (h - 118.).clamp(32., 74.)
        };
        let mut header = stack()
            .w_full()
            .flex_1()
            .gap(px(2.))
            .cursor_pointer()
            .child(pack().h(px(18.)).child(number_plate(vca)))
            .child(
                stack()
                    .flex_1()
                    .border_1()
                    .border_color(dialog_style::edge(BLACK))
                    .rounded(px(3.))
                    .bg(shade(0x515151, 0x373737))
                    .overflow_hidden()
                    .justify_center()
                    .items_center()
                    .child(
                        label(vca.name.clone(), INK)
                            .w_full()
                            .text_center()
                            .text_size(px(11.))
                            .line_height(px(14.)),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count == 2 {
                        v.rename_vca(&id, &name, e.position);
                    }
                    cx.notify();
                }),
            );
        header = header.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                v.vca_menu(&key, e.position, true);
                cx.notify();
            }),
        );
        let scale = stack().w(px(21.)).h_full().relative().flex_none().children(
            [3, 0, -3, -5, -10, -15, -18, -20, -25, -30, -40, -50]
                .into_iter()
                .filter_map(|db| {
                    let gain = 10f64.powf(f64::from(db) / 20.);
                    let pos = 1.
                        - daw_lab_core::ardour::gain_to_position(
                            (gain * 2. / vca.max).clamp(0., 2.),
                        ) as f32;
                    (slide >= 220. || (slide >= 165. && db % 5 == 0) || db % 20 == 0).then(|| {
                        label(format!("{db:+}"), if db >= 0 { 0xf04c4c } else { MUTED })
                            .pl(px(4.))
                            .absolute()
                            .top(px((pos * slide - 5.).clamp(0., slide - 11.)))
                            .text_size(px(9.))
                            .line_height(px(10.))
                    })
                }),
        );
        stack()
            .w(px(51.))
            .h_full()
            .p(px(1.))
            .gap(px(2.))
            .border_1()
            .border_color(dialog_style::edge(0x171717))
            .flex_none()
            .bg(rgb(0x383838))
            .overflow_hidden()
            .child(header)
            .child(switches)
            .child(pack().h(px(16.)).child(self.vca_reading(cx, vca, g)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(slide))
                    .when(tall, |d| d.pt(px(2.5)))
                    .child(slider)
                    .child(scale),
            )
            .child(self.vca_badge(cx, s, &vca.id))
            .when(medium, |d| {
                d.child(div().flex_none().h(px(if tall { 54. } else { 20. })))
            })
    }
}
#[cfg(test)]
mod tests {
    use super::{Vca, blocked};
    #[test]
    fn block_only_descendants() {
        let make = |n: u32, members: Vec<&str>| Vca {
            id: format!("vca:{n}"),
            number: n,
            name: String::new(),
            rgb: 0,
            gain: 1.,
            max: 2.,
            writable: true,
            removable: false,
            solo: false,
            mute: false,
            implicit_mute: false,
            implicit_solo: false,
            members: members.into_iter().map(str::to_owned).collect(),
        };
        let graph = vec![
            make(1, vec!["17"]),
            make(2, vec!["vca:1"]),
            make(3, vec!["vca:2", "17"]),
            make(4, vec![]),
        ];
        let denied = blocked(&graph, "vca:3");
        assert!(
            denied.contains("vca:1")
                && denied.contains("vca:2")
                && denied.contains("vca:3")
                && !denied.contains("vca:4")
        );
        assert!(!blocked(&graph, "vca:1").contains("vca:3"));
        assert_eq!(blocked(&graph, "17").len(), 1);
    }
}
