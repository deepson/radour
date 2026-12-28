// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-03/07. Like Editor::find_and_display_track in Ardour 9.8, a match
//! reveals the lane without disturbing the current edit selection.
use super::*;

const PAGE: usize = 9;
impl Live {
    fn matches_for(&self, query: &str) -> Vec<&Strip> {
        let q = query.trim().to_lowercase();
        let Some(s) = self.state.as_ref() else {
            return Vec::new();
        };
        let mut rows: Vec<_> = s
            .music
            .console
            .iter()
            .filter(|r| r.name.to_lowercase().contains(&q))
            .collect();
        if !q.is_empty() {
            rows.sort_by_key(|r| {
                let name = r.name.to_lowercase();
                (name != q, !name.starts_with(&q))
            });
        }
        rows
    }
    pub(in super::super) fn open_finder(&mut self) {
        self.float_at(Popup::Find(0), point(px(0.), px(0.)), String::new());
    }
    pub(in super::super) fn find_route(
        &mut self,
        query: &str,
        row: usize,
        action: &str,
    ) -> Result<(), String> {
        if action == "cancel" {
            if matches!(
                self.floating.as_ref().map(|f| &f.menu),
                Some(Popup::Find(_))
            ) {
                self.floating = None;
            }
            return Ok(());
        }
        if !matches!(self.views.current.page, Page::Editor | Page::Split) || self.gesture.is_some()
        {
            return Err(crate::tr("Для поиска откройте редактор и завершите жест").into());
        }
        let rows = self.matches_for(query);
        if action == "search" && row < rows.len().max(1) {
            self.float_at(Popup::Find(row), point(px(0.), px(0.)), query.to_owned());
            return Ok(());
        }
        let r = rows.get(row).ok_or(crate::tr("Нет такого совпадения"))?;
        if action != "reveal" {
            return Err(crate::tr("Проверьте номер строки и действие").into());
        }
        let (id, master, name) = (r.id.clone(), r.master, r.name.clone());
        self.floating = None;
        if master {
            self.change(|p| p.timing.master = true);
        } else if self.views.tracks.hidden(&id) {
            self.channel_view(&id, |l| l.visible = true);
        }
        self.reveal_lane.set(Some(id));
        self.status = crate::i18n::message("Показан канал «{name}»", &[format_args!("{name}")]);
        Ok(())
    }
    pub(in super::super) fn finder_status(&self) -> Option<Value> {
        let f = self.floating.as_ref()?;
        let Popup::Find(row) = f.menu else {
            return None;
        };
        let rows = self.matches_for(&f.text);
        Some(
            json!({"query":f.text,"row":row,"matches":rows.iter().map(|r|&r.id).collect::<Vec<_>>()}),
        )
    }
    pub(super) fn finder_key(&mut self, f: &mut Floating, key: &str) -> bool {
        let Popup::Find(i) = &mut f.menu else {
            return false;
        };
        let d = match key {
            "up" => -1,
            "down" => 1,
            "pageup" => -(PAGE as isize),
            "pagedown" => PAGE as isize,
            "home" => isize::MIN,
            "end" => isize::MAX,
            _ => {
                *i = 0;
                return false;
            }
        };
        *i = i
            .saturating_add_signed(d)
            .min(self.matches_for(&f.text).len().saturating_sub(1));
        true
    }
    pub(super) fn render_finder(&self, cx: &Context<Self>, f: &Floating, i: usize) -> Div {
        let rows = self.matches_for(&f.text);
        let mut card = stack()
            .w(px(418.))
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .p_2()
            .gap_1()
            .child(
                pack()
                    .h(px(26.))
                    .child(label(crate::tr("Найти и показать дорожку или шину"), INK).flex_1())
                    .child(tool(cx, "find-x", "×", false, |v, _, _| v.floating = None)),
            )
            .child(
                pack()
                    .h(px(30.))
                    .child(label(crate::tr("Имя"), INK).w(px(48.)))
                    .child(
                        field(format!("{}▏", f.text))
                            .flex_1()
                            .truncate()
                            .text_color(if f.replace {
                                dialog_style::accent(GOLD)
                            } else {
                                rgb(surface(INK))
                            }),
                    )
                    .child(label(format!("  {}", rows.len()), MUTED)),
            );
        if rows.is_empty() {
            card = card.child(label(crate::tr("Совпадений нет"), MUTED).pl_2());
        }
        for (index, r) in rows.iter().enumerate().skip(i / PAGE * PAGE).take(PAGE) {
            let hidden = if r.master {
                !self.views.current.timing.master
            } else {
                self.views.tracks.hidden(&r.id)
            };
            let kind = if hidden {
                crate::tr("скрыта")
            } else if r.master {
                crate::tr("мастер")
            } else if r.bus {
                crate::tr("шина")
            } else {
                crate::tr("дорожка")
            };
            let query = f.text.clone();
            card = card.child(
                pack()
                    .h(px(25.))
                    .px_2()
                    .cursor_pointer()
                    .bg(if i == index {
                        dialog_style::selected(0x466682)
                    } else {
                        dialog_style::entry(0x252729)
                    })
                    .hover(|r| r.bg(dialog_style::hover(0x4c5961)))
                    .child(label(r.name.clone(), INK).truncate().flex_1())
                    .child(label(kind, MUTED))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            if let Err(message) = v.find_route(&query, index, "reveal") {
                                v.status = message;
                            }
                            cx.notify()
                        }),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .child(
                card.child(
                    label(
                        crate::tr("↑ ↓  Выбор      Enter  Показать      Esc  Закрыть"),
                        MUTED,
                    )
                    .pt_1(),
                ),
            )
    }
}
