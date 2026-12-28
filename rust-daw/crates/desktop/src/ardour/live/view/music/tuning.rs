// SPDX-License-Identifier: GPL-3.0-or-later
//! ROLL-09. Table and roll always show the applied tuning, not a file selection.
use super::*;
use daw_control::engine::Tuning;

#[derive(Clone, serde::Serialize)]
struct Draft {
    before: String,
    scl: String,
    kbm: String,
}
#[derive(serde::Serialize)]
pub(super) struct Editor {
    first: usize,
    draft: Option<Draft>,
}
impl Editor {
    fn page(&mut self, up: bool) {
        self.first = if up {
            (self.first + 12).min(104)
        } else {
            self.first.saturating_sub(12)
        };
    }

    fn select(&mut self, t: &Tuning, scale: bool, file: String) {
        let d = self.draft.get_or_insert_with(|| Draft {
            before: t.id.clone(),
            scl: t.scl.clone(),
            kbm: t.kbm.clone(),
        });
        if scale { d.scl = file } else { d.kbm = file }
    }

    fn changed(&self, t: &Tuning) -> bool {
        self.draft.as_ref().is_some_and(|d| d.before != t.id)
    }
}

impl Live {
    pub(super) fn tuning_button(&self, cx: &Context<Self>, s: &State) -> Stateful<Div> {
        let custom = s.music.tuning.as_ref().is_some_and(|t| !t.scl.is_empty());
        btn(
            cx,
            "roll-tuning",
            if custom {
                crate::tr("Строй · Scala")
            } else {
                crate::tr("Строй")
            },
            self.roll.tuning.is_some(),
            |v, _, _| {
                if v.roll.tuning.take().is_some() {
                    return;
                }
                if v.roll.entry.is_some() {
                    v.status = crate::tr("Сначала завершите пошаговый ввод").into();
                    return;
                }
                if v.state.as_ref().is_none_or(|s| s.music.tuning.is_none()) {
                    v.status =
                        crate::tr("Проверьте версию движка и сохранённую таблицу строя").into();
                    return;
                }
                v.roll.seq.open = false;
                v.roll.tuning = Some(Editor {
                    first: v.roll.bottom.clamp(0, 104) as usize,
                    draft: None,
                });
                v.send(Action::TuningFile(None));
            },
        )
    }

    fn apply_tuning(&mut self, reset: bool) {
        let Some(editor) = &mut self.roll.tuning else {
            return;
        };
        let Some(t) = self.state.as_ref().and_then(|s| s.music.tuning.as_ref()) else {
            return;
        };
        if self.closing || self.waiting {
            return;
        }
        if editor.changed(t) {
            self.status =
                crate::tr("Строй изменился. Сбросьте выбор файлов и проверьте таблицу").into();
            return;
        }
        let (scl, kbm) = if reset {
            (String::new(), String::new())
        } else {
            let Some(d) = editor.draft.as_ref().filter(|d| !d.scl.is_empty()) else {
                self.status = crate::tr("Сначала выберите шкалу SCL").into();
                return;
            };
            (d.scl.clone(), d.kbm.clone())
        };
        editor.draft = None;
        self.send(Action::Music(
            json!({"op":"music.tuning","before":t.id,"scl":scl,"kbm":kbm}),
        ));
    }
    pub(super) fn tuning_key(&mut self, k: &Keystroke) -> bool {
        if matches!(k.key.as_str(), "delete" | "backspace")
            || (k.modifiers.control || k.modifiers.platform)
                && matches!(k.key.as_str(), "x" | "v" | "ч" | "м")
        {
            return true;
        }
        if k.modifiers.alt || k.modifiers.platform || k.modifiers.control {
            return false;
        }
        let Some(editor) = &mut self.roll.tuning else {
            return false;
        };
        match k.key.as_str() {
            "escape" => self.roll.tuning = None,
            "left" | "pageup" => editor.page(false),
            "right" | "pagedown" => editor.page(true),
            "enter" => self.apply_tuning(false),
            _ => return false,
        }
        true
    }

    fn tuning_list(&self, cx: &Context<Self>, files: &[String], scale: bool, current: &str) -> Div {
        let (id, ext, title) = if scale {
            ("scl", ".scl", crate::tr("Шкала · SCL"))
        } else {
            ("kbm", ".kbm", crate::tr("Клавиши · KBM"))
        };
        let mut list = stack().id(id).flex_1().gap(px(2.)).overflow_y_scroll();
        let choose = |i: usize, file: &str| {
            let name = file.to_owned();
            let caption = if file.is_empty() {
                crate::tr("Без карты").to_owned()
            } else {
                name.clone()
            };
            tool(cx, (id, i), caption, current == file, move |v, _, _| {
                if let Some(e) = &mut v.roll.tuning
                    && let Some(t) = v.state.as_ref().and_then(|s| s.music.tuning.as_ref())
                {
                    e.select(t, scale, name.clone());
                }
            })
            .justify_start()
            .w_full()
            .h(px(26.))
            .truncate()
        };
        if !scale {
            list = list.child(choose(128, ""))
        }
        for (i, file) in files
            .iter()
            .enumerate()
            .filter(|(_, name)| name.to_ascii_lowercase().ends_with(ext))
        {
            list = list.child(choose(i, file));
        }
        stack()
            .flex_1()
            .gap_1()
            .h_full()
            .child(label(title, CYAN))
            .child(list)
    }

    pub(super) fn tuning_view(
        &self,
        cx: &Context<Self>,
        s: &State,
        top: Div,
        e: &Editor,
        width: f32,
    ) -> Div {
        let header = row()
            .gap_0()
            .bg(rgb(BAR))
            .child(div().w(px(SIDE_BAR)))
            .child(top.flex_1());
        let mut panel = stack().flex_1().child(header);
        let Some(t) = s.music.tuning.as_ref() else {
            return panel.child(label(
                crate::tr("Недоступная таблица строя · Esc для выхода"),
                RED,
            ));
        };
        let (scl, kbm) = e
            .draft
            .as_ref()
            .map_or((&t.scl, &t.kbm), |d| (&d.scl, &d.kbm));
        let current = if t.scl.is_empty() {
            crate::tr("Гамма проекта · 12 равных полутонов · A4 = 440 Гц").into()
        } else {
            format!(
                "{} · {}",
                t.scl,
                if t.kbm.is_empty() {
                    crate::tr("без карты KBM")
                } else {
                    t.kbm.as_str()
                }
            )
        };
        let buttons = row()
            .h(px(34.))
            .child(btn(
                cx,
                "stage-scala",
                crate::tr("+ Файл…"),
                false,
                |_, _, cx| {
                    let prompt = cx.prompt_for_paths(PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: Some(crate::tr("Добавить SCL или KBM в Import").into()),
                    });
                    cx.spawn(async move |this, cx| {
                        let result = prompt.await;
                        let _ = this.update(cx, |v, cx| {
                            if v.roll.tuning.is_none() {
                                return;
                            }
                            match result {
                                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                                    v.send(Action::TuningFile(paths.pop()))
                                }
                                Ok(Ok(None)) => (),
                                _ => v.status = crate::tr("Не удалось выбрать файл Scala").into(),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                },
            ))
            .child(btn(
                cx,
                "scan-scala",
                crate::tr("Обновить"),
                false,
                |v, _, _| v.send(Action::TuningFile(None)),
            ))
            .child(btn(
                cx,
                "clear-scala",
                crate::tr("Сбросить выбор"),
                false,
                |v, _, _| {
                    if let Some(editor) = &mut v.roll.tuning {
                        editor.draft = None;
                    }
                },
            ));
        let list = row()
            .items_start()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(self.tuning_list(cx, &s.music.tunings, true, scl))
            .child(self.tuning_list(cx, &s.music.tunings, false, kbm));
        let files = stack()
            .w(px(416.))
            .flex_shrink_0()
            .gap_2()
            .bg(rgb(0x272a2c))
            .p_3()
            .child(label(crate::tr("Строй клавиатуры"), INK).text_size(px(17.)))
            .child(
                label(
                    crate::tr("Добавьте SCL, при необходимости выберите KBM."),
                    MUTED,
                )
                .text_size(px(12.)),
            )
            .child(buttons)
            .child(list)
            .when(e.changed(t), |p| {
                p.child(label(crate::tr("Строй изменился · сбросьте выбор"), RED))
            })
            .child(
                row()
                    .child(btn(
                        cx,
                        "use-scala",
                        crate::tr("Применить"),
                        e.draft.is_some() && !scl.is_empty() && !e.changed(t),
                        |v, _, _| v.apply_tuning(false),
                    ))
                    .child(btn(
                        cx,
                        "restore-key",
                        crate::tr("Вернуть гамму проекта"),
                        false,
                        |v, _, _| v.apply_tuning(true),
                    )),
            )
            .child(
                label(crate::tr("Тоника и лад в Alt+O → Гамма и строй"), MUTED).text_size(px(12.)),
            );
        let head = row()
            .h(px(31.))
            .child(label(crate::tr("Сейчас"), MUTED))
            .child(label(current, CYAN).truncate().flex_1())
            .child(btn(cx, "tune-down", "‹", false, |v, _, _| {
                if let Some(ed) = &mut v.roll.tuning {
                    ed.page(false)
                }
            }))
            .child(label(format!("{}–{}", e.first, e.first + 23), INK))
            .child(btn(cx, "tune-up", "›", false, |v, _, _| {
                if let Some(ed) = &mut v.roll.tuning {
                    ed.page(true)
                }
            }))
            .child(btn(
                cx,
                "tune-close",
                crate::tr("Закрыть"),
                false,
                |v, _, _| v.roll.tuning = None,
            ));
        let cents = width >= 1310.;
        let table = row()
            .items_start()
            .gap_3()
            .child(tuning_table(t, e.first, cents))
            .child(tuning_table(t, e.first + 12, cents));
        let right = stack()
            .flex_1()
            .p_3()
            .gap_2()
            .bg(rgb(0x1d2123))
            .child(head)
            .child(
                stack()
                    .id("tuning-pitches")
                    .overflow_y_scroll()
                    .child(table),
            )
            .child(
                label(
                    if cents { crate::tr("Зелёный · тоника     × · нет привязки     ← → · 12 клавиш     Δ · отклонение от 12 равных полутонов, A4 = 440 Гц") }
                    else { crate::tr("Зелёный · тоника     × · нет привязки     ← → · 12 клавиш") },
                    MUTED,
                )
                .text_size(px(12.)),
            )
            .child(
                label(
                    crate::tr("Таблица меняет подсветку. Звучание инструмента и ноты сохраняются."),
                    GOLD,
                )
                .text_size(px(12.)),
            );
        panel = panel.child(div().flex().flex_1().min_h_0().child(files).child(right));
        panel
    }
}
fn deviation(key: usize, micro: i64) -> String {
    if micro <= 0 {
        return "—".into();
    }
    let delta = 1200.0 * (micro as f64 / 440e6).log2() - 100.0 * (key as f64 - 69.);
    if delta.abs() < 0.005 {
        "0.00".into()
    } else {
        format!("{delta:+.2}")
    }
}
fn tuning_table(t: &Tuning, start: usize, cents: bool) -> Div {
    let line = |cells: [String; 5], color: u32| {
        row().h(px(29.)).px_2().text_size(px(12.)).children(
            cells
                .into_iter()
                .take(if cents { 5 } else { 4 })
                .zip([46., 55., 62., 117., 106.])
                .map(|(text, width)| label(text, color).w(px(width)).truncate()),
        )
    };
    let mut col = stack().flex_1().min_w(px(280.)).child(line(
        [
            "MIDI",
            crate::tr("Нота"),
            if t.scl.is_empty() {
                crate::tr("Δ клав.")
            } else {
                crate::tr("Ступень")
            },
            crate::tr("Частота, Гц"),
            crate::tr("Δ, центов"),
        ]
        .map(String::from),
        MUTED,
    ));
    for (i, &[mark, degree, micro]) in t.keys.iter().enumerate().skip(start).take(12) {
        let cells = [
            i.to_string(),
            name(i as i64),
            if mark < 0 {
                "×".into()
            } else {
                format!("{degree:+}")
            },
            if mark < 0 {
                "—".into()
            } else {
                format!("{:.6}", micro as f64 / 1e6)
            },
            deviation(i, micro),
        ];
        col = col.child(
            line(
                cells,
                match mark {
                    2 => GREEN,
                    1 => INK,
                    _ => MUTED,
                },
            )
            .bg(rgb(if mark == 2 {
                0x334737
            } else if i % 2 == 0 {
                0x292f33
            } else {
                0x25292c
            })),
        );
    }
    col
}
#[cfg(test)]
mod tests {
    use super::{Editor, Tuning, deviation};
    #[test]
    fn cents_relative_to_a4() {
        assert_eq!(deviation(69, 440000000), "0.00");
        assert_eq!(deviation(60, 261625565), "0.00");
        assert_eq!(deviation(62, 0), "—");
        assert_eq!(deviation(68, 440000000), "+100.00");
        assert_eq!(deviation(70, 440000000), "-100.00");
    }
    #[test]
    fn retaining_a_file_selection_does_not_authorize_overwriting_a_changed_map() {
        let mut e = Editor {
            first: 96,
            draft: None,
        };
        let mut t = Tuning {
            id: "default".into(),
            scl: String::new(),
            kbm: String::new(),
            keys: vec![],
        };
        e.select(&t, true, "S.scl".into());
        e.select(&t, false, "M.kbm".into());
        assert!(!e.changed(&t));
        t.id = "updated".into();
        e.select(&t, false, String::new());
        assert!(e.changed(&t));
        e.draft = None;
        e.select(&t, true, "S.scl".into());
        assert!(!e.changed(&t));
        e.page(true);
        assert_eq!(e.first, 104);
        for _ in 0..10 {
            e.page(false);
        }
        assert_eq!(e.first, 0);
    }
}
