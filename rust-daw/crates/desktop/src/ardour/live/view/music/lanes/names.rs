// SPDX-License-Identifier: GPL-3.0-or-later
//! MIDI-06. A chooser for the lane draft. No MIDI or history until Write.
use super::*;

const PAGE: usize = 9;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Model,
    Mode,
    Bank,
    Patch,
    Control,
    Note,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Self::Model => crate::tr("Модель"),
            Self::Mode => crate::tr("Режим"),
            Self::Bank => crate::tr("Банк"),
            Self::Patch => crate::tr("Звук"),
            Self::Control => "CC",
            Self::Note => crate::tr("Ноты"),
        }
    }
}

#[derive(serde::Deserialize, Default)]
struct Device {
    model: String,
    mode: String,
    modes: Vec<String>,
    set: String,
    channel: i64,
    bank: i64,
    program: i64,
    banks: Vec<(i64, String)>,
    patches: Vec<(i64, i64, String, String)>,
    controls: Vec<(i64, String)>,
    notes: Vec<(i64, String)>,
}

struct Row {
    text: String,
    index: usize,
}

#[derive(Default)]
pub(super) struct Picker {
    tab: Option<Tab>,
    models: Vec<(String, String)>,
    device: Device,
    track: String,
    filter_bank: bool,
    query: String,
    cursor: usize,
    visible: std::cell::OnceCell<Vec<Row>>,
    token: u64,
    loading: bool,
    error: bool,
}

impl Picker {
    pub(super) fn open(&self) -> bool {
        self.tab.is_some()
    }
    pub(super) fn close(&mut self) {
        self.tab = None;
        self.visible.take();
        self.loading = false;
    }
    fn switch(&mut self, tab: Tab) {
        self.tab = Some(tab);
        self.visible.take();
        self.query.clear();
        self.cursor = 0;
    }
    fn lookup(&mut self, tx: &SyncSender<Action>, q: Value) {
        self.visible.take();
        self.token = self.token.wrapping_add(1);
        self.loading = tx.try_send(Action::Midnam(self.token, q)).is_ok();
        self.error = !self.loading;
    }
    fn rows(&self) -> &[Row] {
        // Redrawing meters should not reformat thousands of patch names.
        self.visible.get_or_init(|| self.build_rows())
    }
    fn build_rows(&self) -> Vec<Row> {
        let d = &self.device;
        let mut rows = Vec::new();
        if self.loading || self.error {
            return rows;
        }
        let normalize = |s: &str| {
            s.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        };
        let filter = normalize(&self.query);
        let mut add = |index, text: String| {
            if filter.is_empty() || normalize(&text).contains(&filter) {
                rows.push(Row { index, text });
            }
        };
        match self.tab {
            Some(Tab::Model) => {
                for (i, (maker, model)) in self.models.iter().enumerate() {
                    add(i, format!("{maker}    ·    {model}"));
                }
            }
            Some(Tab::Mode) => {
                for (i, name) in d.modes.iter().enumerate() {
                    add(i, name.clone());
                }
            }
            Some(Tab::Bank) => {
                for (i, (bank, name)) in d.banks.iter().enumerate() {
                    add(
                        i,
                        format!(
                            "{bank}    ·    MSB {}   LSB {}      {name}",
                            bank >> 7,
                            bank & 127
                        ),
                    );
                }
            }
            Some(Tab::Patch) => {
                for (i, (bank, p, name, group)) in d.patches.iter().enumerate() {
                    if !self.filter_bank || *bank == d.bank {
                        add(
                            i,
                            crate::i18n::message(
                                "{name}    ·    {group}    ·    банк {bank}   PC {p}",
                                &[
                                    format_args!("{name}"),
                                    format_args!("{group}"),
                                    format_args!("{bank}"),
                                    format_args!("{p}"),
                                ],
                            ),
                        );
                    }
                }
            }
            Some(Tab::Control) => {
                for (i, (n, name)) in d.controls.iter().enumerate() {
                    if *n < 120 && !matches!(*n, 0 | 32) {
                        add(i, format!("CC {n}    ·    {name}"));
                    }
                }
            }
            Some(Tab::Note) => {
                for (i, (n, name)) in d.notes.iter().enumerate() {
                    add(i, format!("{n}    ·    {name}"));
                }
            }
            None => (),
        }
        rows
    }
    fn step(&mut self, n: isize) {
        let max = self.rows().len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(n).min(max);
    }
    pub(super) fn hint(&self, c: &Clip, edit: &Editor) -> Option<String> {
        let d = &self.device;
        if d.model.is_empty() || self.track != c.track || d.channel != edit.channel {
            return None;
        }
        let name = match edit.kind {
            Lane::Program => {
                let bank = edit.point.msb * 128 + edit.point.lsb;
                &d.patches
                    .iter()
                    .find(|(b, p, ..)| *b == bank && *p == edit.point.value)?
                    .2
            }
            Lane::Cc(n) => &d.controls.iter().find(|(cc, _)| *cc == n)?.1,
            Lane::Poly(n) => &d.notes.iter().find(|(key, _)| *key == n)?.1,
            _ => return None,
        };
        Some(format!("{}    ·    {name}", d.model))
    }
}

impl Lanes {
    pub(in super::super) fn names_status(&self) -> Value {
        let p = &self.names;
        if self.editor.is_none() || !p.open() {
            return Value::Null;
        }
        json!({"tab":p.tab.map(Tab::title),"model":p.device.model,"mode":p.device.mode,
               "loading":p.loading,"error":p.error,"query":p.query,"cursor":p.cursor,
               "channel":self.editor.as_ref().map(|e|e.channel),"bank":p.device.bank})
    }
}

fn lookup(model: &str, mode: &str, channel: i64, bank: i64, program: i64) -> Value {
    json!({"model":model,"mode":mode,"channel":channel,"bank":bank,"program":program})
}

impl Live {
    pub(super) fn open_midnam(&mut self) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        let lanes = &mut self.roll.lanes;
        let Some(edit) = lanes.editor.as_ref() else {
            return;
        };
        if !s.snap.session.transport.stopped || s.punch.is_some() || s.midi_take.is_some() {
            self.status = crate::tr("Для выбора устройства остановите транспорт").into();
            return;
        }
        let p = &mut lanes.names;
        if p.track != c.track {
            p.track = c.track.clone();
            p.device = Device::default();
        }
        p.filter_bank = false;
        p.error = false;
        if p.device.model.is_empty() {
            p.switch(Tab::Model);
            if p.models.is_empty() {
                p.lookup(&self.tx, lookup("", "", edit.channel, -1, -1));
            }
        } else {
            p.switch(match edit.kind {
                Lane::Poly(_) => Tab::Note,
                Lane::Cc(_) => Tab::Control,
                _ => Tab::Patch,
            });
            let d = &p.device;
            let (bank, program) = if edit.kind == Lane::Program {
                (edit.point.msb * 128 + edit.point.lsb, edit.point.value)
            } else if let Some([_, msb, lsb, pc, _]) = c
                .programs
                .iter()
                .rev()
                .find(|r| r[4] == edit.channel && r[0] <= edit.point.tick)
            {
                (*msb * 128 + *lsb, *pc)
            } else if edit.channel == d.channel {
                (d.bank, d.program)
            } else {
                (-1, -1)
            };
            let q = lookup(&d.model, &d.mode, edit.channel, bank, program);
            p.lookup(&self.tx, q);
        }
    }
    pub(in super::super::super) fn receive_midnam(&mut self, token: u64, reply: Value) -> bool {
        let l = &mut self.roll.lanes;
        let p = &mut l.names;
        if l.editor.is_none() || !p.open() || !p.loading || p.token != token {
            return false;
        }
        p.loading = false;
        p.visible.take();
        if p.tab == Some(Tab::Model) {
            match serde_json::from_value(reply["models"].clone()) {
                Ok(list) => p.models = list,
                Err(_) => p.error = true,
            }
        } else {
            match serde_json::from_value(reply) {
                Ok(device) => p.device = device,
                Err(_) => p.error = true,
            }
        }
        true
    }
    fn select_midnam(&mut self, index: usize) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(c) = self.roll.clip(s) else { return };
        let l = &mut self.roll.lanes;
        let Some(edit) = l.editor.as_mut() else {
            return;
        };
        let p = &mut l.names;
        let Some(tab) = p.tab else { return };
        if p.loading || p.error || edit.clip != c.id || edit.rev != s.snap.version.revision {
            if edit.rev != s.snap.version.revision {
                self.status = crate::tr("Клип изменился. Откройте событие заново").into();
                l.editor = None;
            }
            return;
        }
        let d = &p.device;
        let channel = edit.channel;
        let mut next = Tab::Patch;
        let q = match tab {
            Tab::Model => {
                let Some((_, model)) = p.models.get(index) else {
                    return;
                };
                p.filter_bank = false;
                lookup(model, "", channel, -1, -1)
            }
            Tab::Mode => {
                let Some(mode) = d.modes.get(index) else {
                    return;
                };
                p.filter_bank = false;
                lookup(&d.model, mode, channel, -1, -1)
            }
            Tab::Bank => {
                let Some((bank, _)) = d.banks.get(index) else {
                    return;
                };
                p.filter_bank = true;
                lookup(&d.model, &d.mode, channel, *bank, -1)
            }
            Tab::Patch => {
                let Some((bank, pc, ..)) = d.patches.get(index) else {
                    return;
                };
                edit.kind = Lane::Program;
                edit.point.msb = bank >> 7;
                edit.point.lsb = bank & 127;
                edit.point.value = *pc;
                edit.field = Field::Value;
                edit.replace = true;
                p.close();
                return;
            }
            Tab::Note | Tab::Control => {
                let rows = if tab == Tab::Note {
                    &d.notes
                } else {
                    &d.controls
                };
                let Some((number, _)) = rows.get(index) else {
                    return;
                };
                let kind = if tab == Tab::Note {
                    Lane::Poly(*number)
                } else {
                    Lane::Cc(*number)
                };
                if kind != edit.kind {
                    edit.kind = kind;
                    edit.point.value = 0;
                    edit.reload(c);
                }
                edit.field = Field::Value;
                edit.replace = true;
                p.close();
                return;
            }
        };
        if tab != Tab::Bank {
            next = match edit.kind {
                Lane::Poly(_) => Tab::Note,
                Lane::Cc(_) => Tab::Control,
                _ => Tab::Patch,
            };
        }
        p.switch(next);
        p.lookup(&self.tx, q);
    }
    pub(super) fn midnam_key(&mut self, k: &Keystroke) {
        let p = &mut self.roll.lanes.names;
        let key = k.key.as_str();
        match key {
            "escape" => p.close(),
            "up" => p.step(-1),
            "down" => p.step(1),
            "pageup" => p.step(-(PAGE as isize)),
            "pagedown" => p.step(PAGE as isize),
            "home" => p.cursor = 0,
            "end" => p.step(isize::MAX),
            "return" | "enter" => {
                if let Some(index) = p.rows().get(p.cursor).map(|row| row.index) {
                    self.select_midnam(index);
                }
            }
            "backspace" => {
                p.visible.take();
                p.query.pop();
                p.cursor = 0;
            }
            "delete" => {
                p.query.clear();
                p.visible.take();
                p.cursor = 0;
            }
            _ => {
                let text = if key == "space" {
                    " "
                } else {
                    k.key_char.as_deref().unwrap_or(key)
                };
                if text.chars().count() == 1 && p.query.len() < 96 {
                    p.visible.take();
                    p.query.push_str(text);
                    p.cursor = 0;
                }
            }
        }
    }
    pub(super) fn midnam_panel(&self, cx: &Context<Self>, edit: &Editor) -> Div {
        let p = &self.roll.lanes.names;
        let d = &p.device;
        let mut head = pack()
            .child(
                label(
                    crate::i18n::message(
                        "MIDNAM   ·   Канал {}    {}    {}    {}",
                        &[
                            format_args!("{}", edit.channel + 1),
                            format_args!("{}", d.model),
                            format_args!("{}", d.mode),
                            format_args!("{}", d.set),
                        ],
                    ),
                    GOLD,
                )
                .flex_1()
                .truncate(),
            )
            .child(tool(
                cx,
                "name-close",
                crate::tr("К событию"),
                false,
                |v, _, _| v.roll.lanes.names.close(),
            ));
        let mut tabs = pack();
        for (i, t) in [
            Tab::Model,
            Tab::Mode,
            Tab::Bank,
            Tab::Patch,
            Tab::Control,
            Tab::Note,
        ]
        .into_iter()
        .enumerate()
        {
            let enabled = !p.loading && (t == Tab::Model || !d.model.is_empty());
            let item = tool(
                cx,
                ("name-tab", i),
                t.title(),
                p.tab == Some(t),
                move |v, _, _| {
                    if !enabled {
                        return;
                    }
                    let p = &mut v.roll.lanes.names;
                    p.error = false;
                    p.switch(t);
                    if t == Tab::Patch {
                        p.filter_bank = false
                    }
                },
            )
            .flex_1();
            tabs = tabs.child(if enabled { item } else { item.opacity(0.5) });
        }
        let rows = p.rows();
        let page = p.cursor / PAGE;
        let pages = rows.len().div_ceil(PAGE).max(1);
        if p.filter_bank && p.tab == Some(Tab::Patch) {
            head = head.child(tool(
                cx,
                "name-all",
                crate::i18n::message("Банк {}  ×", &[format_args!("{}", d.bank)]),
                true,
                |v, _, _| {
                    let p = &mut v.roll.lanes.names;
                    p.filter_bank = false;
                    p.switch(Tab::Patch);
                },
            ));
        }
        let query = if p.query.is_empty() {
            crate::tr("Введите имя или номер для поиска").to_string()
        } else {
            crate::i18n::message("Поиск    {}│", &[format_args!("{}", p.query)])
        };
        let mut list = stack()
            .h(px(23. * PAGE as f32))
            .gap(px(2.))
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                let dy = f32::from(e.delta.pixel_delta(px(24.)).y);
                if dy != 0. {
                    v.roll.lanes.names.step(if dy < 0. { 1 } else { -1 });
                    cx.notify()
                }
            }));
        if rows.is_empty() {
            let text = if p.loading {
                crate::tr("Читаю описания…")
            } else if p.error {
                crate::tr("Описание недоступно. Проверьте транспорт и комплект хоста.")
            } else if !p.query.is_empty() {
                crate::tr("Совпадений нет")
            } else {
                crate::tr("В описании нет имён для этого канала")
            };
            list = list.child(label(text, MUTED));
        }
        for (j, row) in rows.iter().enumerate().skip(page * PAGE).take(PAGE) {
            let i = row.index;
            list = list.child(
                tool(
                    cx,
                    ("name-row", i),
                    row.text.clone(),
                    p.cursor == j,
                    move |v, _, _| v.select_midnam(i),
                )
                .justify_start()
                .truncate(),
            );
        }
        let hint = match p.tab {
            Some(Tab::Note) => crate::tr("Клавиша для полифонического давления"),
            Some(Tab::Control) => crate::tr("Выбрать контроллер для события"),
            Some(Tab::Patch) => crate::tr("Перенести банк и программу в черновик"),
            _ => crate::tr("Enter выбирает, Esc возвращает к событию"),
        };
        stack()
            .absolute()
            .bottom(px(96.))
            .left(px(4.))
            .w(px(552.))
            .bg(dialog_style::raised(0x303031))
            .p_2()
            .gap(px(4.))
            .shadow_lg()
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.roll.lanes.names.close();
                cx.notify()
            }))
            .child(head)
            .child(tabs)
            .child(
                pack()
                    .child(label(query, INK).flex_1().truncate())
                    .child(tool(
                        cx,
                        "name-clear",
                        crate::tr("Сбросить поиск"),
                        false,
                        |v, _, _| {
                            let p = &mut v.roll.lanes.names;
                            p.visible.take();
                            p.query.clear();
                            p.cursor = 0;
                        },
                    )),
            )
            .child(list)
            .child(
                pack()
                    .child(label(hint, MUTED).text_size(px(11.)).flex_1())
                    .child(tool(cx, "name-prev", "‹", false, |v, _, _| {
                        v.roll.lanes.names.step(-(PAGE as isize))
                    }))
                    .child(field(format!("{} / {}", page + 1, pages)).w(px(76.)))
                    .child(tool(cx, "name-next", "›", false, |v, _, _| {
                        v.roll.lanes.names.step(PAGE as isize)
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Picker, Tab};
    #[test]
    fn search_across_banks_keeps_the_native_index_and_controller_limits() {
        let mut p = Picker {
            models: vec![("Roland".into(), "SC-88 Pro".into())],
            ..Picker::default()
        };
        p.switch(Tab::Model);
        p.query = "sc88pro".into();
        assert_eq!(p.rows().len(), 1);
        p.device.patches = vec![
            (0, 8, "Celesta".into(), "Bells".into()),
            (131, 8, "Pop Celesta".into(), "Bells".into()),
        ];
        p.device.bank = 131;
        p.switch(Tab::Patch);
        p.filter_bank = true;
        assert_eq!(p.rows()[0].index, 1);
        p.switch(Tab::Control);
        p.device.controls = [0, 32, 1, 119, 120, 127]
            .into_iter()
            .map(|n| (n, "cc".into()))
            .collect();
        assert_eq!(p.rows().iter().map(|r| r.index).collect::<Vec<_>>(), [2, 3]);
        p.step(10);
        assert_eq!(p.cursor, 1);
        p.close();
        assert!(p.rows().is_empty());
    }
}
