// SPDX-License-Identifier: GPL-3.0-or-later
//! Native project settings, separate from workspace display preferences.
//! Layout follows gtk2_ardour/session_option_editor.cc in this fork.
use super::*;
use daw_control::engine::SessionProperties;

const PAGES: [(&str, &str); 9] = [
    ("Тайм-код", "частота кадров fps смещение время сэмплы"),
    ("Фейды", "стыки щелчки огибающая видимость регионы"),
    ("Медиа", "звук запись формат wav flac глубина бит"),
    ("Имена файлов", "имя дубль номер дорожки префикс"),
    ("Мониторинг", "автовход вход студия монитор"),
    (
        "Индикаторы",
        "панель уровни метр мастер шины mute solo усиление",
    ),
    ("MIDI", "непрозрачные области ноты"),
    (
        "Гамма и строй",
        "лад тональность мажор минор тоника режим mode scale",
    ),
    ("Прочее", "метроном отсчёт перед записью"),
];
#[derive(Clone, Copy, Debug, PartialEq)]
enum Field {
    Query,
    Offset,
    Prefix,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    Rate,
    Bits,
    File,
}
#[derive(Default)]
pub(super) struct Settings {
    tab: usize,
    query: String,
    text: String,
    selected: bool,
    edit: Option<Field>,
    picker: Option<(Choice, usize)>,
    message: String,
    pub(super) scale: key_settings::Editor,
}
impl Choice {
    fn items(self, p: &SessionProperties) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Rate => &[
                ("23.976", "23,976"),
                ("24", "24"),
                ("24.975", "24,975"),
                ("25", "25"),
                ("29.97", "29,97"),
                ("29.97df", "29,97 drop"),
                ("30", "30"),
                ("30df", "30 drop"),
                ("59.94", "59,94"),
                ("60", "60"),
                ("29.97000", "29,97000"),
                ("29.97000df", "29,97000 drop"),
            ],
            Self::File => &[
                ("bwf", "Broadcast WAVE"),
                ("mbwf", "Broadcast RF64"),
                ("wav", "WAVE"),
                ("w64", "WAVE-64"),
                ("caf", "CAF"),
                ("rf64", "RF64"),
                ("rf64wav", "RF64 (совместимый с WAV)"),
                ("flac", "FLAC"),
            ],
            Self::Bits => {
                const BITS: &[(&str, &str)] = &[
                    ("32", "32 бита с плавающей точкой"),
                    ("24", "24 бита"),
                    ("16", "16 бит"),
                ];
                if p.file == "flac" { &BITS[1..] } else { BITS }
            }
        }
    }
    fn index(self, p: &SessionProperties) -> usize {
        self.items(p)
            .iter()
            .position(|(id, _)| match self {
                Self::Rate => p.timecode == *id,
                Self::File => p.file == *id,
                Self::Bits => id.parse() == Ok(p.bits),
            })
            .unwrap_or(0)
    }
    fn command(self, item: usize, p: &SessionProperties) -> Option<Action> {
        let id = self.items(p).get(item)?.0;
        Some(Action::Music(match self {
            Self::Rate => json!({"op":"session.timecode","format":id}),
            Self::File => {
                json!({"op":"session.media","file":id,"bits":if id=="flac"{p.bits.min(24)}else{p.bits}})
            }
            Self::Bits => json!({"op":"session.media","file":p.file,"bits":id.parse::<u8>().ok()?}),
        }))
    }
}
fn offset(text: &str, frames_per_second: f64, drop: bool, rate: u32) -> Option<i64> {
    let normalized = text.trim().replace('−', "-");
    let s = normalized.as_str();
    let limit = i64::from(rate) * 86400;
    if !s.contains(':') {
        return s.parse().ok().filter(|v| (-limit..=limit).contains(v));
    }
    let raw = s.trim_start_matches(['-', '+']);
    if s.len() - raw.len() > s.chars().next()?.len_utf8() {
        return None;
    }
    if raw.contains(['+', '-'])
        || raw.matches(';').count() > 1
        || raw.split_once(';').is_some_and(|(_, f)| f.contains(':'))
    {
        return None;
    }
    let parts = raw
        .split([':', ';'])
        .map(|n| n.parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()?;
    let [h, m, sec, frame]: [u32; 4] = parts.try_into().ok()?;
    let fps = frames_per_second.round() as u32;
    if h > 24 || m > 59 || sec > 59 || frame >= fps {
        return None;
    }
    let minutes = h * 60 + m;
    let mut frames = (minutes * 60 + sec) * fps + frame;
    if drop {
        if !minutes.is_multiple_of(10) && sec == 0 && frame < 2 {
            return None;
        }
        frames -= 2 * (minutes - minutes / 10);
    }
    let samples = (f64::from(frames) * f64::from(rate) / frames_per_second).round() as i64;
    (samples <= limit).then_some(if s.starts_with('-') {
        -samples
    } else {
        samples
    })
}
impl Settings {
    pub(super) fn status(&self) -> Value {
        json!({"tab":self.tab,"query":self.query,"input":self.edit.map(|k|format!("{k:?}")),"list":self.picker.map(|(k,i)|(format!("{k:?}"),i)),"message":self.message,"scale":self.scale.status()})
    }
    fn pages(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        PAGES
            .iter()
            .enumerate()
            .filter(|(_, (name, words))| {
                [name, words].iter().any(|key| {
                    crate::tr(key).to_lowercase().contains(&query)
                        || key.to_lowercase().contains(&query)
                })
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn select(&mut self, tab: usize) {
        self.tab = tab;
        self.scale = Default::default();
        self.edit = None;
        self.picker = None;
        self.message.clear()
    }
    fn start(&mut self, field: Field, text: String) {
        self.edit = Some(field);
        self.picker = None;
        self.text = text;
        self.selected = true;
        self.message.clear()
    }
}
impl Live {
    pub(super) fn open_settings(&mut self) {
        self.dismiss_menu();
        self.floating = None;
        self.reset_modal();
        self.settings = Some(Settings::default());
    }
    fn choose_setting(&mut self, c: Choice, i: usize) {
        if let Some(d) = self.settings.as_mut() {
            d.picker = None;
        }
        if let Some(cmd) = self
            .state
            .as_ref()
            .and_then(|s| s.music.properties.as_ref())
            .and_then(|p| c.command(i, p))
        {
            self.send(cmd)
        }
    }
    pub(super) fn settings_key(&mut self, k: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.settings.as_mut() else {
            return false;
        };
        let Some(s) = self.state.as_ref() else {
            self.settings = None;
            return true;
        };
        let Some(p) = s.music.properties.as_ref() else {
            self.settings = None;
            return true;
        };
        let k = &k.keystroke;
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if d.tab == 7
            && d.edit.is_none()
            && d.picker.is_none()
            && !ctrl
            && !k.modifiers.alt
            && let Some(scale) = p.key.as_ref()
            && let Some(cmd) = d.scale.press(scale, s.snap.version.revision, key)
        {
            if let Some(cmd) = cmd {
                self.send(cmd)
            }
            return true;
        }
        if let Some((c, i)) = d.picker {
            let n = c.items(p).len();
            match key {
                "escape" => d.picker = None,
                "up" => d.picker = Some((c, (i + n - 1) % n)),
                "down" => d.picker = Some((c, (i + 1) % n)),
                "home" => d.picker = Some((c, 0)),
                "end" => d.picker = Some((c, n - 1)),
                "enter" | "return" => self.choose_setting(c, i),
                _ => (),
            }
        } else if let Some(f) = d.edit {
            match key {
                "escape" => {
                    d.edit = None;
                    d.message.clear();
                    if f == Field::Query {
                        d.query.clear()
                    }
                }
                "enter" | "return" => {
                    let cmd = match f {
                        Field::Query => None,
                        Field::Prefix => {
                            Some(json!({"op":"session.take_name","name":d.text.trim()}))
                        }
                        Field::Offset => {
                            let Some(samples) = offset(&d.text, p.frames, p.drop, s.model.rate)
                            else {
                                d.message =
                                    crate::tr("Введите сэмплы или ЧЧ:ММ:СС:КК в пределах суток")
                                        .into();
                                return true;
                            };
                            Some(json!({"op":"session.timecode_offset","samples":samples}))
                        }
                    };
                    d.edit = None;
                    d.message.clear();
                    if let Some(a) = cmd {
                        self.send(Action::Music(a))
                    }
                }
                _ => {
                    version_dialog::edit_name(&mut d.text, &mut d.selected, k, cx);
                    d.message.clear();
                    if f == Field::Query {
                        d.query = d.text.clone();
                        if let Some(i) = d.pages().first() {
                            d.tab = *i;
                        }
                    }
                }
            }
        } else {
            match key {
                "escape" | "enter" | "return" => self.settings = None,
                "o" | "щ" if k.modifiers.alt => self.settings = None,
                "f" | "а" if ctrl => d.start(Field::Query, d.query.clone()),
                "z" | "я" if ctrl => self.send(if k.modifiers.shift {
                    Action::Redo
                } else {
                    Action::Undo
                }),
                "r" | "к" if ctrl => self.send(Action::Redo),
                "s" | "ы" if ctrl => self.send(Action::Save),
                "tab" | "up" | "down" | "left" | "right" => {
                    let pages = d.pages();
                    if let Some(i) = pages.iter().position(|&n| n == d.tab) {
                        let step = if matches!(key, "up" | "left") || k.modifiers.shift {
                            pages.len() - 1
                        } else {
                            1
                        };
                        d.select(pages[(i + step) % pages.len()]);
                    }
                }
                _ => (),
            }
        }
        true
    }
}
impl Settings {
    fn edit_box(
        &self,
        cx: &Context<Live>,
        _id: &'static str,
        f: Field,
        text: String,
        width: f32,
    ) -> Div {
        let editing = self.edit == Some(f);
        let caption = if editing {
            self.text.clone()
        } else if text.is_empty() && f == Field::Query {
            crate::tr("Найти…   Ctrl+F").into()
        } else {
            text.clone()
        };
        let caption = if editing && !self.selected {
            format!("{caption}│")
        } else {
            caption
        };
        field(caption)
            .w(px(width))
            .px_1()
            .justify_start()
            .truncate()
            .bg(if editing && self.selected {
                dialog_style::selected(0x35526b)
            } else {
                dialog_style::entry(BLACK)
            })
            .border_color(if editing {
                dialog_style::accent(0x76afd8)
            } else {
                dialog_style::edge(0x171717)
            })
            .text_color(if f == Field::Offset {
                dialog_style::mint(0x9bdb44)
            } else {
                rgb(surface(INK))
            })
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(d) = v.settings.as_mut() {
                        d.start(f, text.clone());
                    }
                    cx.notify()
                }),
            )
    }
    pub(super) fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let Some(p) = s.music.properties.as_ref() else {
            return div();
        };
        let width = (v.dimensions.0 - 20.).clamp(530., 682.);
        let height = (v.dimensions.1 - 20.).clamp(346., 368.);
        let mut nav = stack()
            .w(px(150.))
            .flex_none()
            .bg(dialog_style::entry(BLACK));
        let pages = self.pages();
        for &i in &pages {
            let active = i == self.tab;
            nav = nav.child(
                label(crate::tr(PAGES[i].0), INK)
                    .h(px(21.))
                    .w_full()
                    .pl_2()
                    .line_height(px(21.))
                    .when(active, |b| {
                        b.bg(shade(0x5ca7c4, 0x4089a4))
                            .text_color(rgb(BLACK))
                            .when_some(dialog_style::current(), |b, c| {
                                b.bg(rgb(c.hot())).text_color(rgb(c.accent))
                            })
                    })
                    .hover(|b| {
                        b.bg(dialog_style::hover(0x537385))
                            .text_color(rgb(surface(INK)))
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(d) = v.settings.as_mut() {
                                d.select(i)
                            }
                            cx.notify()
                        }),
                    ),
            );
        }
        nav = nav.child(div().flex_1()).child(self.edit_box(
            cx,
            "project-query",
            Field::Query,
            self.query.clone(),
            150.,
        ));
        let title = |name| {
            label(name, INK)
                .font_weight(FontWeight::BOLD)
                .text_size(px(12.))
                .h(px(21.))
                .line_height(px(21.))
        };
        let help = |text| {
            label(text, MUTED)
                .pl_2()
                .text_size(px(11.))
                .line_height(px(16.))
        };
        let check = |key: &'static str, caption: &'static str, on: bool| {
            pack()
                .w_full()
                .h(px(24.))
                .pl_2()
                .cursor_pointer()
                .hover(|b| b.bg(dialog_style::hover(0x484848)))
                .child(
                    field(if on { "✓" } else { "" })
                        .size(px(15.))
                        .text_size(px(11.))
                        .text_color(rgb(surface(INK)))
                        .bg(dialog_style::entry(0x181818)),
                )
                .child(label(caption, INK).text_size(px(12.)).pl_1().truncate())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        match key {
                            "auto_input" => v.send(Action::Music(
                                json!({"op":"transport.auto_input","enabled":!on}),
                            )),
                            "monitor" => {
                                v.send(Action::Console(json!({"op":"console.room","enabled":!on})))
                            }
                            _ => v.send(Action::Music(
                                json!({"op":"session.option","key":key,"enabled":!on}),
                            )),
                        }
                        cx.notify()
                    }),
                )
        };
        let row_title = |name| {
            label(name, INK)
                .text_size(px(12.))
                .w(px(177.))
                .text_right()
                .pr_2()
                .truncate()
        };
        let choice = |kind: Choice, name: &'static str| {
            let index = kind.index(p);
            let label = if kind == Choice::File && p.file.is_empty() {
                crate::tr("Другой")
            } else {
                crate::tr(kind.items(p)[index].1)
            };
            let caption = format!("{label}    ▾");
            pack().h(px(26.)).child(row_title(name)).child(
                tool(cx, name, caption, false, move |v, _, _| {
                    if let Some(d) = v.settings.as_mut() {
                        d.edit = None;
                        d.message.clear();
                        d.picker = Some((kind, index));
                    }
                })
                .w(px((width - 361.).min(212.)))
                .justify_between()
                .text_size(px(11.5)),
            )
        };
        let mut pane = stack().flex_1().px(px(11.)).pt(px(12.)).gap(px(2.));
        if pages.is_empty() {
            pane = pane.child(help(crate::tr("Ничего не найдено. Очистите поле поиска.")));
        } else {
            pane=match self.tab{
                0=>pane.child(title(crate::tr("Настройки тайм-кода")))
                    .child(choice(Choice::Rate,crate::tr("Кадров в секунду")))
                    .child(pack().h(px(26.)).child(row_title(crate::tr("Смещение на шкале"))).child(self.edit_box(cx,"project-offset",Field::Offset,p.offset.to_string(),147.)))
                    .child(help(crate::tr("Введите сэмплы или ЧЧ:ММ:СС:КК и нажмите Enter.")))
                    .child(pack().pt(px(14.)).child(row_title(crate::tr("В начале шкалы"))).child(field(rulers::origin_clock(s)).w(px(147.)).text_color(dialog_style::mint(0x97df44)).bg(dialog_style::entry(BLACK))))
                    .child(help(crate::tr("Смещение меняет показания часов и шкалы. Положение аудио сохраняется."))),
                1=>pane.child(title(crate::tr("Аудиофейды")))
                    .child(check("transport_fades",crate::tr("Убирать щелчки при пуске и остановке"),p.transport_fades))
                    .child(check("monitor_fades",crate::tr("Убирать щелчки при смене мониторинга"),p.monitor_fades))
                    .child(check("region_fades",crate::tr("Применять фейды регионов"),p.region_fades))
                    .child(check("show_fades",crate::tr("Показывать фейды регионов"),p.show_fades))
                    .child(help(crate::tr("Если скрыть ручки, на форме волны останется слышимый результат."))),
                2=>pane.child(title(crate::tr("Формат новых аудиофайлов")))
                    .child(choice(Choice::Bits,crate::tr("Разрядность"))).child(choice(Choice::File,crate::tr("Тип файла")))
                    .child(help(crate::tr("Выбор относится к новым записям. Уже записанные файлы сохраняют исходный формат.")))
                    .child(help(match p.file.as_str(){"flac"=>crate::tr("FLAC поддерживает 16 и 24 бита."),"wav"|"bwf"=>crate::tr("Размер файла ограничен 4 ГБ."),_=>crate::tr("Формат экспорта задаётся отдельно.")})),
                3=>pane.child(title(crate::tr("Имена файлов")))
                    .child(check("number",crate::tr("Добавлять номер дорожки"),p.number))
                    .child(check("take",crate::tr("Добавлять имя дубля"),p.take))
                    .child(pack().h(px(26.)).child(row_title(crate::tr("Следующий дубль")))
                        .child(self.edit_box(cx,"project-prefix",Field::Prefix,p.prefix.clone(),165.)))
                    .child(help(crate::tr("После записи число в конце имени увеличится. Нажмите Enter, чтобы применить новое имя."))),
                4=>pane.child(title(crate::tr("Мониторинг")))
                    .child(check("auto_input",crate::tr("Автовход в зависимости от состояния транспорта"),p.auto_input))
                    .child(check("monitor",crate::tr("Использовать секцию мониторинга в этой сессии"),p.monitor))
                    .child(help(crate::tr("Переключатели «Вход» и «Диск» на дорожке имеют приоритет. Автовоспроизведение при переходе к реплике настраивается отдельно."))),
                5=>if let Some(b)=p.meterbridge.as_ref(){
                    pane.pt(px(5.)).gap(px(1.))
                        .child(title(crate::tr("Панель индикаторов · Alt+B")))
                        .child(check("bridge_midi",crate::tr("Показывать MIDI-дорожки"),b.midi).h(px(21.)))
                        .child(check("bridge_busses",crate::tr("Показывать шины"),b.busses).h(px(21.)))
                        .child(check("bridge_master",crate::tr("Включить мастер"),b.master).h(px(21.)))
                        .child(title(crate::tr("Кнопки полосы")))
                        .child(check("bridge_rec",crate::tr("Готовность к записи"),b.rec).h(px(21.)))
                        .child(check("bridge_mute",crate::tr("Молчать"),b.mute).h(px(21.)))
                        .child(check("bridge_solo",crate::tr("Соло"),b.solo).h(px(21.)))
                        .child(check("bridge_monitor",crate::tr("Вход и диск"),b.monitor).h(px(21.)))
                        .child(check("bridge_fader",crate::tr("Регулятор усиления"),b.fader).h(px(21.)))
                        .child(title(crate::tr("Подписи")))
                        .child(check("bridge_name",crate::tr("Названия дорожек"),b.name).h(px(21.)))
                }else{pane.child(help(crate::tr("Настройки индикаторов недоступны в этой версии движка.")))},
                6=>pane.child(title(crate::tr("Параметры MIDI")))
                    .child(check("midi_opaque",crate::tr("Карандаш создаёт непрозрачные MIDI-регионы"),p.midi_opaque))
                    .child(help(crate::tr("В непрозрачной области нижний слой дорожки не звучит."))),
                7=>if let Some(scale)=p.key.as_ref(){
                    pane.pt(px(6.)).child(self.scale.draw(cx,scale,s.snap.version.revision,width))
                }else{pane.child(help(crate::tr("Нет доступной двенадцатитоновой гаммы.")))},
                _=>pane.child(title(crate::tr("Метроном")))
                    .child(check("count_in",crate::tr("Всегда начинать запись с отсчёта"),p.count_in))
                    .child(help(crate::tr("Для записи с предварительным проигрыванием отключите постоянный отсчёт."))),
            };
        }
        let message = if !self.message.is_empty() {
            self.message.clone()
        } else if !v.can_measure() {
            crate::tr("Для изменения свойств остановите транспорт").into()
        } else if v.waiting {
            crate::tr("Применение…").into()
        } else {
            v.status.clone()
        };
        let offset = v.dialog_offset(width, height, false);
        let mut panel = stack()
            .relative()
            .left(offset.x)
            .top(offset.y)
            .w(px(width))
            .h(px(height))
            .p(px(5.))
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .child(
                pack()
                    .h(px(27.))
                    .flex_none()
                    .child(v.dialog_caption(cx, crate::tr("Свойства сессии")))
                    .child(v.dialog_close(cx, |v| v.settings = None)),
            )
            .child(div().flex().flex_1().min_h_0().child(nav).child(pane))
            .child(
                pack()
                    .h(px(28.))
                    .flex_none()
                    .child(label(message, MUTED).text_size(px(11.)).truncate().flex_1())
                    .child(tool(
                        cx,
                        "session-options-done",
                        crate::tr("Закрыть"),
                        false,
                        |v, _, _| v.settings = None,
                    )),
            );
        if let Some((kind, selected)) = self.picker {
            let mut list = stack()
                .absolute()
                .left(px(344.))
                .top(px(if kind == Choice::File { 120. } else { 94. }))
                .w(px((width - 359.).min(224.)))
                .bg(dialog_style::raised(BAR))
                .border_1()
                .border_color(dialog_style::edge(0x202020))
                .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
                .shadow_lg();
            for (i, (_, name)) in kind.items(p).iter().enumerate() {
                let name = crate::tr(name);
                let mark = if kind.index(p) == i { "✓" } else { "  " };
                list = list.child(
                    label(format!(" {mark}  {name}"), INK)
                        .h(px(20.))
                        .line_height(px(20.))
                        .text_size(px(11.))
                        .w_full()
                        .cursor_pointer()
                        .when(i == selected, |b| b.bg(dialog_style::selected(0x497891)))
                        .hover(|b| b.bg(dialog_style::hover(0x4991ac)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.choose_setting(kind, i);
                                cx.notify()
                            }),
                        ),
                );
            }
            panel = panel.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(d) = v.settings.as_mut() {
                                d.picker = None;
                            }
                            cx.notify()
                        }),
                    )
                    .child(list),
            )
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(dialog_style::scrim(0x00000042))
            .child(panel)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
    }
}

#[cfg(test)]
mod tests {
    use super::offset;
    #[test]
    fn offset_supports_negative_labels_and_rejects_nonexistent_frame_numbers() {
        let df = |s| offset(s, 30000. / 1001., true, 48000);
        for bad in [
            "00:01:00;00",
            "00:01:00;01",
            "00:00:00;30",
            "25:00:00:00",
            "00:60:00;00",
            "00:00:+1:03",
            "−+00:00:01:02",
            "1;2:3:4",
            "4147200001",
        ] {
            assert_eq!(df(bad), None, "{bad}");
        }
        assert_eq!(df("−48000"), Some(-48000));
        assert_eq!(df("00:01:00;02"), Some(2882880));
        assert_eq!(df("−00:10:00;00"), Some(-28799971));
        assert_eq!(offset("24:00:00:00", 25., false, 48000), Some(4147200000));
        assert_eq!(offset("-01:02:03:04", 25., false, 48000), Some(-178711680));
    }
}
