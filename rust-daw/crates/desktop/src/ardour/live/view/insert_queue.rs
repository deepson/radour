// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-02. Queue the user's choices before asking libardour to add them.
//! A browser draft never creates processors or changes the session.
use super::*;
use daw_control::engine::Effect;

#[derive(Default)]
pub(super) struct Queue {
    route: String,
    post: bool,
    query: String,
    replace: bool,
    filter: usize,
    index: usize,
    list: UniformListScrollHandle,
    tags: HashMap<u16, plugin_tags::Tags>,
    positions: HashMap<u16, usize>,
    options: [Vec<String>; 3],
    filters: [String; 3],
    menu: Option<usize>,
    facet_cursor: usize,
    facet_scroll: ScrollHandle,
    facet_search: String,
    picks: Vec<String>,
    selected: usize,
    scroll: ScrollHandle,
    pending: Option<Vec<String>>,
    notice: String,
}
const MAX: usize = 16;
const FILTERS: [&str; 5] = [
    "Все эффекты",
    "Только избранные",
    "С боковой цепью",
    "Только моно",
    "Только стерео",
];

impl Queue {
    fn open_facet(&mut self, i: usize) {
        self.menu = Some(i);
        self.facet_search.clear();
        self.facet_cursor = self.options[i]
            .iter()
            .position(|v| v == &self.filters[i])
            .map_or(0, |n| n + 1);
        self.facet_scroll.scroll_to_item(self.facet_cursor);
    }

    fn facet_value(&self, i: usize, n: usize) -> &str {
        n.checked_sub(1)
            .and_then(|j| self.options[i].get(j))
            .map_or("", String::as_str)
    }

    fn apply_facet(&mut self, i: usize, n: usize) {
        self.filters[i] = self.facet_value(i, n).to_owned();
        self.menu = None;
        self.focus(0);
    }

    // Keep navigation and confirmation inside the menu. In particular,
    // Enter here must never insert anything into the live signal path.
    fn facet_key(&mut self, key: &str, text: Option<&str>, shift: bool) {
        let Some(i) = self.menu else { return };
        let n = self.facet_cursor;
        let last = self.options[i].len();
        if matches!(key, "up" | "down" | "pageup" | "pagedown" | "home" | "end") {
            self.facet_search.clear();
        }
        match key {
            "escape" => self.menu = None,
            "enter" | "return" => self.apply_facet(i, n),
            "left" | "right" | "tab" => self.open_facet(
                (i + if key == "left" || key == "tab" && shift {
                    2
                } else {
                    1
                }) % 3,
            ),
            "home" => self.facet_cursor = 0,
            "end" => self.facet_cursor = last,
            "up" => self.facet_cursor = n.saturating_sub(1),
            "down" => self.facet_cursor = (n + 1).min(last),
            "pageup" => self.facet_cursor = n.saturating_sub(9),
            "pagedown" => self.facet_cursor = (n + 9).min(last),
            _ => {
                let mut query = self.facet_search.clone();
                if key == "backspace" {
                    query.pop();
                } else {
                    let c = if key == "space" {
                        " "
                    } else {
                        text.unwrap_or(key)
                    };
                    if c.chars().count() != 1
                        || c.chars().any(char::is_control)
                        || query.len() > 128
                    {
                        return;
                    }
                    query.push_str(&c.to_lowercase());
                }
                if query.is_empty() {
                    self.facet_cursor = 0;
                } else if let Some(found) = self.options[i]
                    .iter()
                    .position(|s| s.to_lowercase().starts_with(&query))
                {
                    self.facet_cursor = found + 1;
                } else {
                    return;
                }
                self.facet_search = query;
            }
        }
        self.facet_scroll.scroll_to_item(self.facet_cursor);
    }

    fn rows<'a>(&self, s: &'a State, p: &Layout) -> Vec<&'a Effect> {
        let text = self.query.to_lowercase();
        let words = text.split_whitespace().collect::<Vec<_>>();
        s.music
            .effects
            .iter()
            .filter(|e| {
                !p.hidden(e.key)
                    && self.tags.get(&e.key).is_some_and(|tags| {
                        self.filters
                            .iter()
                            .zip(&tags.facets)
                            .all(|(f, t)| f.is_empty() || f == t)
                            && words.iter().all(|w| tags.search.contains(w))
                    })
                    && match self.filter {
                        1 => p.favorite(e.key),
                        2 => patchbay::sidechain(e),
                        3 => e.outputs == 1,
                        4 => e.outputs == 2,
                        _ => true,
                    }
            })
            .collect()
    }
    pub(super) fn selected_uri<'a>(&self, s: &'a State, p: &Layout) -> Option<&'a str> {
        let rows = self.rows(s, p);
        rows.get(self.index.min(rows.len().saturating_sub(1)))
            .map(|fx| fx.uri.as_str())
    }
    fn focus(&mut self, n: usize) {
        self.index = n;
        self.list.scroll_to_item(n, ScrollStrategy::Nearest);
    }
    fn reset_filter(&mut self, n: usize) {
        self.filter = n;
        self.focus(0);
    }
    fn select(&mut self, n: usize) {
        self.selected = n.min(self.picks.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.selected);
    }
    fn add(&mut self, uri: String) {
        if self.picks.len() >= MAX {
            self.notice = crate::tr("В очереди уже 16 вставок").into();
            return;
        }
        self.picks.push(uri);
        self.select(self.picks.len() - 1);
        self.notice.clear();
    }
    fn edit(&mut self, step: isize) {
        let n = self.selected;
        if n >= self.picks.len() {
            return;
        }
        if step == 0 {
            self.picks.remove(n);
            self.select(n);
        } else {
            let t = n.saturating_add_signed(step).min(self.picks.len() - 1);
            self.picks.swap(n, t);
            self.select(t);
        }
        self.notice.clear();
    }
    pub(super) fn status(&self, s: &State, p: &Layout) -> Value {
        let rows = self.rows(s, p);
        let index = self.index.min(rows.len().saturating_sub(1));
        let facet = self.menu.map(|i| {
            json!({"column":i,"index":self.facet_cursor,
            "count":self.options[i].len()+1,"value":self.facet_value(i,self.facet_cursor),
            "search":self.facet_search})
        });
        json!({"query":self.query,"index":index,"count":rows.len(),"uri":rows.get(index).map(|fx|&fx.uri),
           "route":self.route,"post":self.post,"filter":self.filter,"category":self.filters[0],"maker":self.filters[1],"format":self.filters[2],"uris":self.picks,"selected":self.selected,
           "pending":self.pending.is_some(),"notice":self.notice,"facet":facet})
    }
}
impl Live {
    pub(super) fn choose_chain(&mut self, route: String, post: bool, query: String) {
        self.floating = None;
        self.reset_modal();
        self.dismiss_menu();
        if let Some(s) = &self.state {
            self.host.read_pictures(&s.music.effects);
        }
        let tags: HashMap<_, _> = self
            .state
            .iter()
            .flat_map(|s| &s.music.effects)
            .filter(|e| !self.views.current.hidden(e.key))
            .map(|e| (e.key, plugin_tags::Tags::from(e)))
            .collect();
        let options = std::array::from_fn(|i| {
            tags.values()
                .map(|t| t.facets[i].clone())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        });
        let positions = self
            .state
            .iter()
            .flat_map(|s| &s.music.effects)
            .enumerate()
            .map(|(i, e)| (e.key, i))
            .collect();
        self.chain_queue = Some(Queue {
            tags,
            positions,
            options,
            route,
            post,
            query,
            ..Default::default()
        });
    }
    pub(super) fn finish_queue(&mut self, msg: &str) {
        let Some(q) = &mut self.chain_queue else {
            return;
        };
        let Some(old) = q.pending.take() else {
            return;
        };
        let r = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == q.route));
        if r.is_some_and(|r| {
            r.slots
                .iter()
                .filter(|p| !old.contains(&p.id))
                .map(|p| &p.uri)
                .eq(q.picks.iter())
        }) {
            self.chain_queue = None;
        } else {
            q.notice = if msg.is_empty() {
                crate::tr("Канал изменился. Проверьте очередь").into()
            } else {
                msg.to_owned()
            };
        }
    }
    fn add_choice(&mut self) {
        if let (Some(q), Some(s)) = (&mut self.chain_queue, &self.state) {
            let rows = q.rows(s, &self.views.current);
            if let Some(e) = rows.get(q.index.min(rows.len().saturating_sub(1))) {
                q.add(e.uri.clone());
            }
        }
    }
    fn commit_queue(&mut self) {
        let writing = self.fader_pass().is_some();
        let Some(q) = &mut self.chain_queue else {
            return;
        };
        if q.pending.is_some() || self.waiting {
            return;
        }
        let Some(s) = self.state.as_ref() else {
            return;
        };
        let Some(strip) = s.music.console.iter().find(|r| r.id == q.route) else {
            q.notice = crate::tr("Канал уже удалён").into();
            return;
        };
        if s.snap.session.transport.record_enabled
            || s.snap.session.transport.exporting()
            || s.punch.is_some()
            || writing
        {
            if let Some(q) = &mut self.chain_queue {
                q.notice = crate::tr("Завершите запись или экспорт").into();
            }
            return;
        }
        let Some(target) = (if q.post {
            Some("end")
        } else {
            strip
                .slots
                .iter()
                .find(|p| p.kind == "fader")
                .map(|p| p.id.as_str())
        }) else {
            q.notice = crate::tr("На этом канале нет фейдера").into();
            return;
        };
        if q.picks.is_empty() {
            q.notice = crate::tr("Добавьте эффект двойным щелчком").into();
            return;
        }
        if strip.slots.len() + q.picks.len() > 128 {
            q.notice = crate::tr("Слишком много вставок на одном канале").into();
            return;
        }
        let cmd =
            json!({"op":"console.insert_chain","route":q.route,"target":target,"uris":q.picks});
        let old = strip.slots.iter().map(|p| p.id.clone()).collect();
        self.send(Action::Console(cmd));
        if let Some(q) = &mut self.chain_queue {
            if self.waiting {
                q.pending = Some(old);
            } else {
                q.notice = crate::tr("Вставка сейчас недоступна").into();
            }
        }
    }
    pub(super) fn queue_key(&mut self, k: &Keystroke) -> bool {
        let Some(q) = &mut self.chain_queue else {
            return false;
        };
        if q.pending.is_some() {
            return true;
        }
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if k.modifiers.alt && !ctrl && matches!(key, "1" | "2" | "3") {
            q.open_facet((key.as_bytes()[0] - b'1') as usize);
            return true;
        }
        if q.menu.is_some() {
            if !ctrl && !k.modifiers.alt {
                q.facet_key(key, k.key_char.as_deref(), k.modifiers.shift);
            }
            return true;
        }
        let Some(s) = &self.state else {
            self.chain_queue = None;
            return true;
        };
        let rows = q.rows(s, &self.views.current);
        let last = rows.len().saturating_sub(1);
        let i = q.index.min(last);
        match key {
            "escape" => self.chain_queue = None,
            "up" if ctrl => q.edit(-1),
            "down" if ctrl => q.edit(1),
            "up" => q.focus(i.saturating_sub(1)),
            "down" => q.focus((i + 1).min(last)),
            "home" => q.focus(0),
            "end" => q.focus(last),
            "pageup" => q.focus(i.saturating_sub(10)),
            "pagedown" => q.focus((i + 10).min(last)),
            "tab" => q.reset_filter(
                (q.filter
                    + if k.modifiers.shift {
                        FILTERS.len() - 1
                    } else {
                        1
                    })
                    % FILTERS.len(),
            ),
            "delete" => q.edit(0),
            "insert" => self.add_choice(),
            "enter" | "return" if k.modifiers.shift => self.add_choice(),
            "enter" | "return" => {
                if q.picks.is_empty() {
                    self.add_choice();
                }
                self.commit_queue();
            }
            "a" | "ф" | "f" | "а" if ctrl => q.replace = true,
            "backspace" => {
                if q.replace || ctrl {
                    q.query.clear();
                } else {
                    q.query.pop();
                }
                q.replace = false;
                q.focus(0);
            }
            _ if !ctrl && !k.modifiers.alt => {
                let c = if key == "space" {
                    " "
                } else {
                    k.key_char.as_deref().unwrap_or(key)
                };
                if c.chars().count() == 1 && !c.chars().any(char::is_control) {
                    if q.replace {
                        q.query.clear();
                        q.replace = false;
                    }
                    if q.query.chars().count() < 96 {
                        q.query.push_str(c);
                        q.focus(0);
                    }
                }
            }
            _ => (),
        }
        true
    }
}
impl Queue {
    fn button(
        &self,
        cx: &Context<Live>,
        id: &'static str,
        t: &'static str,
        f: impl Fn(&mut Self) + 'static,
    ) -> Stateful<Div> {
        tool(cx, id, t, false, move |v, _, _| {
            if let Some(q) = &mut v.chain_queue
                && q.pending.is_none()
            {
                f(q);
            }
        })
    }
    fn results(&self, rows: &[&Effect], cx: &Context<Live>, w: f32) -> Div {
        let index = self.index.min(rows.len().saturating_sub(1));
        let header =
            |t: &'static str, w: f32| label(t, MUTED).w(px(w)).flex_none().text_size(px(11.));
        let line = pack()
            .h(px(23.))
            .flex_none()
            .child(header(crate::tr("Избр."), 37.))
            .child(label(crate::tr("Имя"), MUTED).text_size(px(11.)).flex_1())
            .when(w >= 690., |b| {
                b.child(header(crate::tr("Назначение"), 165.))
            })
            .when(w >= 840., |b| b.child(header(crate::tr("Создатель"), 148.)))
            .child(header(crate::tr("Формат"), 55.))
            .child(header(crate::tr("Аудио I/O"), 76.))
            .when(w >= 760., |b| b.child(header(crate::tr("Редактор"), 90.)));
        let col = |s: String, w: f32, color| {
            label(s, color)
                .text_size(px(12.))
                .truncate()
                .w(px(w))
                .flex_none()
        };
        let mut body = stack()
            .flex_1()
            .bg(dialog_style::entry(BLACK))
            .overflow_hidden()
            .child(line);
        if rows.is_empty() {
            return body.child(label(
                crate::tr("   Нет совпадений. Сбросьте фильтры или измените поиск"),
                MUTED,
            ));
        }
        let positions = rows.iter().map(|e| e.key).collect::<Vec<_>>();
        let count = positions.len();
        let list = uniform_list(
            "chain-results",
            count,
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                let p = &v.views.current;
                range
                    .filter_map(|i| {
                        let q = v.chain_queue.as_ref()?;
                        let key = positions.get(i)?;
                        let effects = &v.state.as_ref()?.music.effects;
                        let e = effects
                            .get(*q.positions.get(key)?)
                            .filter(|e| e.key == *key)
                            .or_else(|| effects.iter().find(|e| e.key == *key))?;
                        let k = e.key;
                        let category = q.tags.get(&k)?.facets[0].clone();
                        let uri = e.uri.clone();
                        let star = p.favorite(k);
                        Some(
                            pack()
                                .w(px(w - 18.))
                                .h(px(22.))
                                .flex_none()
                                .cursor_pointer()
                                .child(
                                    tool(
                                        cx,
                                        ("q-star", k as usize),
                                        if star { "★" } else { "☆" },
                                        false,
                                        move |v, _, _| {
                                            v.change(|layout| {
                                                layout.set_plugin_flag(k, false, !star)
                                            });
                                        },
                                    )
                                    .w(px(37.))
                                    .h(px(20.))
                                    .bg(dialog_style::entry(BLACK))
                                    .border_0()
                                    .text_color(if star {
                                        dialog_style::accent(GOLD)
                                    } else {
                                        rgb(surface(MUTED))
                                    }),
                                )
                                .child(
                                    pack()
                                        .id(("q-entry", k as usize))
                                        .h(px(22.))
                                        .flex_1()
                                        .min_w_0()
                                        .when(index == i, |b| {
                                            b.bg(dialog_style::selected(0x285473))
                                        })
                                        .when(index != i, |b| {
                                            b.hover(|b| b.bg(dialog_style::hover(0x34455a)))
                                        })
                                        .child(
                                            label(e.name.clone(), INK)
                                                .text_size(px(12.))
                                                .truncate()
                                                .flex_1()
                                                .min_w_0(),
                                        )
                                        .when(w >= 690., |b| b.child(col(category, 165., INK)))
                                        .when(w >= 840., |b| {
                                            b.child(col(plugin_tags::maker(e).into(), 148., INK))
                                        })
                                        .child(col(e.format.replace("Windows ", "W·"), 55., MUTED))
                                        .child(col(
                                            format!("{} / {}", e.inputs, e.outputs),
                                            76.,
                                            INK,
                                        ))
                                        .when(w >= 760., |b| {
                                            b.child(
                                                if native_ui::available()
                                                    && (e.format.starts_with("Windows ")
                                                        || native_ui::has_module(&e.uri))
                                                {
                                                    col(
                                                        crate::i18n::message(
                                                            "Окно {}",
                                                            &[format_args!(
                                                                "{}",
                                                                e.format.replace("Windows ", "W·")
                                                            )],
                                                        ),
                                                        90.,
                                                        GREEN,
                                                    )
                                                } else {
                                                    col(crate::tr("Регуляторы").into(), 90., MUTED)
                                                },
                                            )
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                                if let Some(q) = &mut v.chain_queue
                                                    && q.pending.is_none()
                                                {
                                                    q.menu = None;
                                                    q.index = i;
                                                    if e.click_count == 2 {
                                                        q.add(uri.clone());
                                                    }
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                ),
                        )
                    })
                    .collect::<Vec<Div>>()
            }),
        )
        .track_scroll(&self.list)
        .size_full()
        .min_h_0()
        .flex_1();
        body = body.child(list);
        body
    }
    fn facets(&self, cx: &Context<Live>, w: f32) -> Div {
        let i = self.menu.unwrap();
        let left = (w - 516. + i as f32 * 105.).clamp(0., w - 248.);
        let mut menu = stack()
            .absolute()
            .left(px(left))
            .top(px(34.))
            .w(px(235.))
            .bg(dialog_style::entry(0x202327))
            .border_1()
            .border_color(dialog_style::edge(0x6a7074))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .p_1();
        let mut items = stack()
            .id(("facet-list", i))
            .track_scroll(&self.facet_scroll)
            .overflow_y_scroll()
            .max_h(px(240.));
        for (n, item) in std::iter::once(String::new())
            .chain(self.options[i].iter().cloned())
            .enumerate()
        {
            let mut name = if n == 0 {
                crate::tr("Все").to_string()
            } else {
                item.clone()
            };
            if item == self.filters[i] {
                name.insert_str(0, "✓ ");
            }
            items = items.child(
                tool(
                    cx,
                    ("facet-option", n),
                    name,
                    n == self.facet_cursor,
                    move |v, _, cx| {
                        if let Some(q) = v.chain_queue.as_mut() {
                            q.apply_facet(i, n);
                            cx.notify()
                        }
                    },
                )
                .flex_none()
                .h(px(23.))
                .justify_start()
                .overflow_hidden(),
            );
        }
        menu = menu.child(items).child(
            label(
                if self.facet_search.is_empty() {
                    crate::tr("↑ ↓ выбор   ·   Enter применить").to_string()
                } else {
                    crate::i18n::message("Поиск  {}", &[format_args!("{}", self.facet_search)])
                },
                MUTED,
            )
            .text_size(px(11.))
            .truncate(),
        );
        menu
    }
    fn chosen(&self, s: &State, cx: &Context<Live>, w: f32) -> Div {
        let mut list = stack()
            .flex_1()
            .id("q-picked")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .bg(dialog_style::entry(BLACK));
        for (i, uri) in self.picks.iter().enumerate() {
            let name = s
                .music
                .effects
                .iter()
                .find(|e| &e.uri == uri)
                .map_or(uri, |e| &e.name);
            list = list.child(
                label(format!(" {}   {name}", i + 1), INK)
                    .truncate()
                    .text_size(px(12.))
                    .h(px(21.))
                    .pt(px(2.))
                    .flex_none()
                    .cursor_pointer()
                    .when(i == self.selected, |b| {
                        b.bg(dialog_style::selected(0x285473))
                    })
                    .hover(|b| b.bg(dialog_style::hover(0x35485a)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            if let Some(q) = &mut v.chain_queue {
                                q.selected = i;
                            }
                            cx.notify();
                        }),
                    ),
            );
        }
        stack()
            .w(px((w * 0.32).clamp(222., 344.)))
            .flex_none()
            .gap(px(2.))
            .child(
                label(
                    crate::i18n::message(
                        "Подключаемые плагины   ·   {} / {MAX}",
                        &[format_args!("{}", self.picks.len()), format_args!("{MAX}")],
                    ),
                    INK,
                )
                .text_size(px(12.))
                .flex_none(),
            )
            .child(list)
            .child(
                pack()
                    .flex_none()
                    .child(
                        tool(
                            cx,
                            "q-add",
                            crate::tr("Добавить"),
                            false,
                            |v, _, _| v.add_choice(),
                        )
                        .flex_1(),
                    )
                    .child(
                        self.button(cx, "q-remove", crate::tr("Удалить"), |q| q.edit(0))
                            .flex_1(),
                    )
                    .child(self.button(cx, "q-up", "↑", |q| q.edit(-1)).w(px(35.)))
                    .child(self.button(cx, "q-down", "↓", |q| q.edit(1)).w(px(25.))),
            )
    }
    pub(super) fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let w = (v.dimensions.0 - 40.).clamp(400., 968.);
        let h = (v.dimensions.1 - 40.).clamp(325., 656.);
        let route = s
            .music
            .console
            .iter()
            .find(|r| r.id == self.route)
            .map_or(crate::tr("Канал удалён"), |r| r.name.as_str());
        let search = pack()
            .flex_none()
            .child(
                label(
                    if self.query.is_empty() {
                        crate::tr("Введите название, метку или автора").into()
                    } else {
                        self.query.clone()
                    },
                    if self.query.is_empty() { MUTED } else { INK },
                )
                .bg(if self.replace {
                    dialog_style::selected(0x3e6287)
                } else {
                    dialog_style::entry(0x111111)
                })
                .h(px(23.))
                .pt(px(3.))
                .px_1()
                .flex_1()
                .min_w_0()
                .truncate()
                .cursor_text()
                .text_size(px(12.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, _, _, cx| {
                        if let Some(q) = &mut v.chain_queue {
                            q.replace = true;
                        }
                        cx.notify();
                    }),
                ),
            )
            .child(self.button(cx, "q-clear", crate::tr("Очистить"), |q| {
                q.query.clear();
                q.replace = false;
                q.focus(0);
            }));
        let mut filters = stack().w(px(156.)).flex_none().gap(px(3.)).child(
            label(crate::tr("Фильтр"), INK)
                .text_size(px(12.))
                .flex_none(),
        );
        for (i, t) in FILTERS.iter().enumerate() {
            filters = filters.child(
                tool(
                    cx,
                    ("q-filter", i),
                    crate::tr(t),
                    self.filter == i,
                    move |v, _, _| {
                        if let Some(q) = &mut v.chain_queue {
                            q.reset_filter(i)
                        }
                    },
                )
                .justify_start(),
            );
        }
        let mut terms = stack()
            .flex_1()
            .gap(px(3.))
            .overflow_hidden()
            .child(
                label(crate::tr("Искать"), INK)
                    .text_size(px(12.))
                    .flex_none(),
            )
            .child(search);
        let matches = self.rows(s, &v.views.current);
        let selected = matches.get(self.index.min(matches.len().saturating_sub(1)));
        if let Some(e) = selected {
            let picture = v
                .host
                .thumbnails
                .get(&e.uri)
                .filter(|_| v.host.settings.thumbnails);
            let mut details = stack()
                .flex_1()
                .gap(px(2.))
                .child(label(e.name.clone(), INK).text_size(px(12.)).truncate())
                .child(
                    label(format!("{} · {}", plugin_tags::maker(e), e.format), MUTED)
                        .text_size(px(11.))
                        .truncate(),
                );
            if e.format.starts_with("Windows ") {
                let uri = e.uri.clone();
                let mode = v.host.settings.exceptions.get(&uri).copied();
                let name = match mode {
                    Some(0) => crate::tr("Отдельно"),
                    Some(1) => crate::tr("По автору"),
                    Some(2) => crate::tr("Общая группа"),
                    _ => crate::tr("По умолчанию"),
                };
                details = details.child(
                    tool(
                        cx,
                        "q-isolation",
                        crate::i18n::message("Процесс · {name} ↻", &[format_args!("{name}")]),
                        mode.is_some(),
                        move |v, _, cx| {
                            v.set_host(|p| match mode {
                                Some(2) => {
                                    p.exceptions.remove(&uri);
                                }
                                _ => {
                                    p.exceptions.insert(uri.clone(), mode.map_or(0, |n| n + 1));
                                }
                            });
                            if let Some(q) = &mut v.chain_queue {
                                q.notice = v.host.message.clone();
                            }
                            cx.notify()
                        },
                    )
                    .text_size(px(11.)),
                );
            }
            details = details
                .child(
                    label(crate::tr("Двойной щелчок · в очередь"), MUTED)
                        .text_size(px(11.))
                        .truncate(),
                )
                .child(
                    label(crate::tr("Enter · вставить"), MUTED)
                        .text_size(px(11.))
                        .truncate(),
                );
            terms = terms.child(
                pack()
                    .flex_1()
                    .min_h_0()
                    .when_some(picture, |b, pic| {
                        b.child(
                            div()
                                .bg(dialog_style::entry(BLACK))
                                .w(px(150.))
                                .h_full()
                                .child(img(pic.clone()).size_full().object_fit(ObjectFit::Contain)),
                        )
                    })
                    .child(details),
            );
        }
        let lower = div()
            .flex()
            .gap_2()
            .h(px(if h < 420. { 122. } else { 158. }))
            .flex_none()
            .child(terms)
            .when(w >= 685., |b| b.child(filters))
            .child(self.chosen(s, cx, w));
        let controls = pack()
            .h(px(26.))
            .flex_none()
            .child(
                label(self.notice.clone(), GOLD)
                    .text_size(px(12.))
                    .truncate()
                    .flex_1()
                    .min_w_0(),
            )
            .child(tool(
                cx,
                "q-cancel",
                crate::tr("Закрыть"),
                false,
                |v, _, _| v.chain_queue = None,
            ))
            .child(tool(
                cx,
                "q-commit",
                crate::tr("Вставить плагины"),
                !self.picks.is_empty(),
                |v, _, _| v.commit_queue(),
            ));
        let mut title = pack()
            .h(px(26.))
            .flex_none()
            .child(v.dialog_caption(cx, format!("{}   ·   {route}", matches.len())));
        for (i, name) in [
            crate::tr("Назначение"),
            crate::tr("Автор"),
            crate::tr("Формат"),
        ]
        .iter()
        .enumerate()
        {
            let f = &self.filters[i];
            let title_text = if f.is_empty() {
                name.to_string()
            } else {
                f.chars().take(17).collect()
            };
            title = title.child(
                tool(
                    cx,
                    ("facet", i),
                    format!("{title_text} ▾"),
                    !f.is_empty() || self.menu == Some(i),
                    move |v, _, cx| {
                        if let Some(q) = v.chain_queue.as_mut() {
                            if q.menu == Some(i) {
                                q.menu = None;
                            } else {
                                q.open_facet(i);
                            }
                            cx.notify()
                        }
                    },
                )
                .max_w(px(155.))
                .overflow_hidden(),
            );
        }
        title = title.child(self.button(cx, "reset-facets", crate::tr("Сброс"), |q| {
            q.menu = None;
            q.filters = Default::default();
            q.query.clear();
            q.reset_filter(0);
        }));
        for (i, t) in [crate::tr("До фейдера"), crate::tr("После фейдера")]
            .into_iter()
            .enumerate()
        {
            title = title.child(tool(
                cx,
                ("q-place", i),
                t,
                self.post == (i == 1),
                move |v, _, _| {
                    if let Some(q) = &mut v.chain_queue {
                        q.post = i == 1;
                    }
                },
            ));
        }
        let offset = v.dialog_offset(w, h, false);
        let body = stack()
            .left(offset.x)
            .top(offset.y)
            .w(px(w))
            .h(px(h))
            .p_2()
            .gap_1()
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .bg(dialog_style::raised(0x383839))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .overflow_hidden()
            .relative()
            .child(title)
            .child(self.results(&matches, cx, w))
            .child(lower)
            .child(controls)
            .when(self.menu.is_some(), |b| {
                b.child(
                    div()
                        .absolute()
                        .inset_0()
                        .top(px(34.))
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, _, _, cx| {
                                if let Some(q) = v.chain_queue.as_mut() {
                                    q.menu = None;
                                }
                                cx.stop_propagation();
                                cx.notify()
                            }),
                        ),
                )
                .child(self.facets(cx, w))
            })
            .when(self.pending.is_some(), |b| {
                b.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(rgba(0x15151599))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(label(crate::tr("Подключаю плагины…"), INK)),
                )
            });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(dialog_style::scrim(0x00000040))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::Queue;

    #[test]
    fn menu_search_and_confirmation_leave_the_draft_intact() {
        let mut q = Queue {
            query: "lead".into(),
            picks: vec!["dry".into()],
            index: 4,
            ..Default::default()
        };
        q.options[0] = vec!["Дилей".into(), "Компрессор".into(), "Лимитер".into()];
        q.options[1] = vec!["ACE".into(), "Calf".into()];
        q.open_facet(0);
        for ch in ["К", "о", "м"] {
            q.facet_key(ch, Some(ch), false);
        }
        assert_eq!(q.facet_cursor, 2);
        q.facet_key("escape", None, false);
        assert_eq!(q.filters[0], "");
        assert_eq!(q.index, 4);
        q.open_facet(0);
        q.facet_key("end", None, false);
        q.facet_key("up", None, false);
        q.facet_key("enter", None, false);
        assert_eq!(q.filters[0], "Компрессор");
        assert!(q.menu.is_none());
        assert_eq!(q.index, 0);
        q.open_facet(0);
        assert_eq!(q.facet_cursor, 2);
        q.facet_key("tab", None, false);
        q.facet_key("c", Some("c"), false);
        q.facet_key("return", None, false);
        assert_eq!(q.filters[1], "Calf");
        assert_eq!(q.query, "lead");
        assert_eq!(q.picks, ["dry"]);
        assert!(q.pending.is_none());
    }
}
