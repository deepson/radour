// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-12. Review the union in absolute samples. Do not write analysis
//! into the original regions or mutate a playlist before Apply.
use super::*;
use std::collections::BTreeSet;
use std::rc::Rc;

const METHODS: [&str; 8] = [
    "Энергия",
    "Разность спектров",
    "ВЧ-состав",
    "Комплексная область",
    "Отклонение фазы",
    "Кульбак — Лейблер",
    "Модифицированный КЛ",
    "Спектральный поток",
];
const FIELDS: [(&str, &str, f64, f64, f64); 6] = [
    ("Чувствительность", "%", 0., 100., 1.),
    ("Порог разреза", "дБ", -80., -6., 1.),
    ("Интервал после анализа", "мс", 0., 100., 1.),
    ("Порог пика", "", 0., 1., 0.01),
    ("Порог тишины", "дБ", -120., 0., 1.),
    ("Мин. интервал атак", "мс", 0., 40., 1.),
];

#[derive(Clone, Copy)]
pub(in super::super) struct Settings {
    note: bool,
    method: usize,
    values: [f64; 6],
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            note: false,
            method: 3,
            values: [40., -35., 3., 0.3, -90., 4.],
        }
    }
}

type Reply = Rc<Receiver<Result<Value, String>>>;
#[derive(Clone)]
pub(super) struct Panel {
    tracks: Vec<String>,
    regions: Vec<String>,
    settings: Settings,
    row: usize,
    rev: u64,
    request: Option<Reply>,
    points: Vec<i64>,
    excluded: BTreeSet<i64>,
    current: Option<usize>,
    message: String,
}

impl Panel {
    fn args(&self) -> Value {
        let [sensitivity, threshold, gap, peak, silence, interval] = self.settings.values;
        json!({"tracks":self.tracks,"regions":self.regions,"mode":if self.settings.note{"note"}else{"percussion"},
            "threshold":threshold,"sensitivity":sensitivity,"function":self.settings.method,
            "gap":gap,"peak":peak,"silence":silence,"interval":interval})
    }
    fn clear(&mut self) {
        self.points.clear();
        self.excluded.clear();
        self.current = None;
        self.message = crate::tr("Проанализировать   ↵").into();
    }
    fn mode(&mut self) {
        self.settings.note = !self.settings.note;
        self.row = if self.settings.note { 2 } else { 0 };
        self.clear();
    }
    fn method(&mut self, step: isize) {
        if self.settings.note {
            self.settings.method =
                (self.settings.method as isize + step).rem_euclid(METHODS.len() as isize) as usize;
            self.clear();
        }
    }
    fn active(&self, i: usize) -> bool {
        self.settings.note == (i >= 2)
    }
    fn set(&mut self, i: usize, value: f64) {
        if !self.active(i) {
            return;
        }
        let (_, _, lo, hi, step) = FIELDS[i];
        self.row = i;
        self.settings.values[i] = ((value / step).round() * step).clamp(lo, hi);
        self.clear();
    }
    fn next(&mut self, forward: bool) {
        if self.points.is_empty() {
            return;
        }
        let n = self.points.len();
        self.current = Some(self.current.map_or(if forward { 0 } else { n - 1 }, |i| {
            if forward {
                (i + 1) % n
            } else {
                (i + n - 1) % n
            }
        }));
    }
    fn toggle(&mut self) {
        if let Some(i) = self.current {
            let at = self.points[i];
            if !self.excluded.remove(&at) {
                self.excluded.insert(at);
            }
        }
    }
    fn count(&self) -> usize {
        self.points.len() - self.excluded.len()
    }
    pub(super) fn key(&mut self, k: &Keystroke) {
        if self.request.is_some() {
            return;
        }
        let i = self.row;
        let sign = if matches!(k.key.as_str(), "up" | "right") {
            1.
        } else {
            -1.
        };
        match k.key.as_str() {
            "tab" => {
                let mut next = i;
                loop {
                    next = (next + if k.modifiers.shift { 5 } else { 1 }) % 6;
                    if self.active(next) {
                        break;
                    }
                }
                self.row = next;
            }
            "m" | "ь" => self.mode(),
            "f" | "а" => self.method(if k.modifiers.shift { -1 } else { 1 }),
            "left" | "right" if !self.points.is_empty() => self.next(sign > 0.),
            "up" | "down" | "left" | "right" => self.set(
                i,
                self.settings.values[i]
                    + sign * FIELDS[i].4 * if k.modifiers.shift { 10. } else { 1. },
            ),
            "space" | "delete" | "backspace" => self.toggle(),
            _ => {}
        }
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>, f: &Floating) -> Div {
        let x = f.x.clamp(1., (v.dimensions.0 - 397.).max(1.));
        let y = f.y.clamp(1., (v.dimensions.1 - 322.).max(1.));
        let mut d = stack()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(394.))
            .p_1()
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
            .child(
                row()
                    .h(px(23.))
                    .px_1()
                    .child(label(crate::tr("Анализ атак   ·   Rhythm Ferret"), INK).flex_1())
                    .child(label(
                        crate::i18n::message(
                            "Областей {}",
                            &[format_args!("{}", self.regions.len())],
                        ),
                        MUTED,
                    )),
            )
            .child(
                row()
                    .h(px(26.))
                    .child(label(crate::tr("Режим    M"), INK).w(px(143.)).text_right())
                    .child(
                        btn(
                            cx,
                            "onset-mode",
                            if self.settings.note {
                                crate::tr("Начало ноты   ▾")
                            } else {
                                crate::tr("Атака перкуссии   ▾")
                            },
                            false,
                            |v, _, _| {
                                if let Some(p) = v.onsets_mut() {
                                    p.mode();
                                }
                            },
                        )
                        .h(px(22.))
                        .w(px(212.)),
                    ),
            )
            .child(
                row()
                    .h(px(26.))
                    .child(
                        label(crate::tr("Функция    F"), INK)
                            .w(px(143.))
                            .text_right(),
                    )
                    .child(
                        btn(
                            cx,
                            "onset-function",
                            format!("{}   ▾", crate::tr(METHODS[self.settings.method])),
                            false,
                            |v, _, _| {
                                if let Some(p) = v.onsets_mut() {
                                    p.method(1);
                                }
                            },
                        )
                        .h(px(22.))
                        .w(px(212.)),
                    )
                    .when(!self.settings.note, |b| b.opacity(0.42)),
            );
        for i in [2, 3, 4, 5, 0, 1] {
            let (field, unit, low, high, _) = FIELDS[i];
            let (field, unit) = (crate::tr(field), crate::tr(unit));
            let value = self.settings.values[i];
            let pos = ((value - low) / (high - low)) as f32;
            let number = if i == 3 {
                format!("{value:.2}")
            } else {
                format!("{value:.1}")
            }
            .replace('.', ",");
            let mut slider = div()
                .relative()
                .w(px(212.))
                .h(px(23.))
                .bg(dialog_style::panel(0x303030))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .bottom(px(3.))
                        .w(relative(pos))
                        .h(px(2.))
                        .bg(rgb(0x96bfd6)),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(206. * pos))
                        .w(px(6.))
                        .h(px(8.))
                        .bg(if self.row == i {
                            dialog_style::accent(GOLD)
                        } else {
                            rgb(surface(INK))
                        }),
                )
                .child(label(number, INK).text_center().text_size(px(11.)).w_full());
            if self.active(i) {
                let left = Rc::new(std::cell::Cell::new(0.));
                let coord = left.clone();
                let origin = left.clone();
                slider = slider
                    .cursor_pointer()
                    .child(
                        canvas(
                            move |b, _, _| coord.set(f32::from(b.origin.x)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                        if e.dragging()
                            && let Some(p) = v.onsets_mut()
                            && p.row == i
                        {
                            let ratio = f64::from((f32::from(e.position.x) - origin.get()) / 212.);
                            p.set(i, low + ratio * (high - low));
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            if let Some(p) = v.onsets_mut() {
                                let ratio =
                                    f64::from((f32::from(e.position.x) - left.get()) / 212.);
                                p.set(i, low + ratio * (high - low));
                                cx.notify();
                            }
                        }),
                    );
            }
            d = d.child(
                row()
                    .h(px(26.))
                    .child(
                        label(field, if self.row == i { GOLD } else { INK })
                            .w(px(143.))
                            .text_right()
                            .text_size(px(11.)),
                    )
                    .child(slider)
                    .child(label(unit, MUTED).text_size(px(10.)))
                    .when(!self.active(i), |b| b.opacity(0.42)),
            );
        }
        let message = if let Some(i) = self.current {
            let at = self.points[i];
            crate::i18n::message(
                "{} из {}   ·   {} сэмп.   ·   {}",
                &[
                    format_args!("{}", i + 1),
                    format_args!("{}", self.points.len()),
                    format_args!("{}", at),
                    format_args!(
                        "{}",
                        if self.excluded.contains(&at) {
                            crate::tr("пропуск")
                        } else {
                            crate::tr("разрез")
                        }
                    ),
                ],
            )
        } else {
            self.message.clone()
        };
        d.child(
            row()
                .h(px(23.))
                .bg(dialog_style::panel(LANE))
                .child(
                    btn(cx, "onset-prev", "‹", false, |v, _, _| {
                        if let Some(p) = v.onsets_mut() {
                            p.next(false)
                        }
                    })
                    .h(px(20.)),
                )
                .child(
                    label(message, INK)
                        .text_size(px(11.))
                        .flex_1()
                        .truncate()
                        .text_center(),
                )
                .child(
                    btn(cx, "onset-next", "›", false, |v, _, _| {
                        if let Some(p) = v.onsets_mut() {
                            p.next(true)
                        }
                    })
                    .h(px(20.)),
                ),
        )
        .child(
            row().h(px(23.)).child(
                label(
                    crate::tr("← →   Выбрать атаку    ·    Пробел   Пропустить / вернуть"),
                    MUTED,
                )
                .text_size(px(11.)),
            ),
        )
        .child(
            row()
                .h(px(26.))
                .justify_end()
                .child(
                    btn(
                        cx,
                        "onset-cancel",
                        crate::tr("Отмена"),
                        false,
                        |v, _, _| v.floating = None,
                    )
                    .h(px(22.)),
                )
                .child(
                    btn(
                        cx,
                        "onset-analyze",
                        crate::tr("Проанализировать"),
                        false,
                        |v, _, _| v.run_onsets(false),
                    )
                    .h(px(22.)),
                )
                .child(
                    btn(
                        cx,
                        "onset-apply",
                        crate::i18n::message(
                            "Разрезать  ·  {}",
                            &[format_args!("{}", self.count())],
                        ),
                        self.count() > 0,
                        |v, _, _| v.run_onsets(true),
                    )
                    .h(px(22.))
                    .when(self.count() == 0, |b| b.opacity(0.45)),
                ),
        )
    }
}

impl Live {
    pub(in super::super) fn open_onsets(&mut self) {
        let Some((tracks, regions)) = self.region_address() else {
            self.status = crate::tr("Выберите аудиообласти для поиска атак").into();
            return;
        };
        let Some(s) = self.state.as_ref() else { return };
        if s.snap.session.transport.rolling || s.punch.is_some() {
            self.status = crate::tr("Сначала остановите транспорт").into();
            return;
        }
        let panel = Panel {
            tracks,
            regions,
            settings: self.onset_settings,
            row: if self.onset_settings.note { 2 } else { 0 },
            rev: s.snap.version.revision,
            request: None,
            points: vec![],
            excluded: BTreeSet::new(),
            current: None,
            message: crate::tr("Проанализировать   ↵").into(),
        };
        let at = self.pointer.unwrap_or_else(|| point(px(515.), px(270.)));
        self.float_at(
            Popup::Onsets(Box::new(panel)),
            point(at.x - px(197.), at.y - px(149.)),
            String::new(),
        );
    }
    fn onsets_mut(&mut self) -> Option<&mut Panel> {
        if let Popup::Onsets(p) = &mut self.floating.as_mut()?.menu
            && p.request.is_none()
        {
            Some(p)
        } else {
            None
        }
    }
    pub(super) fn run_onsets(&mut self, apply: bool) {
        if self.waiting {
            return;
        }
        let Some(p) = self.onsets_mut() else { return };
        if apply {
            if p.count() == 0 {
                return;
            }
            let times: Vec<_> = p
                .points
                .iter()
                .filter(|t| !p.excluded.contains(t))
                .copied()
                .collect();
            let cmd = json!({"op":"clip.split_onsets","tracks":p.tracks,"regions":p.regions,"preview_revision":p.rev,"times":times});
            self.onset_settings = p.settings;
            self.floating = None;
            self.send(Action::Clip(cmd));
        } else {
            let args = p.args();
            let (reply, rx) = mpsc::channel();
            if self
                .tx
                .try_send(Action::Remote(("clip.find_onsets".into(), args, reply)))
                .is_ok()
                && let Some(p) = self.onsets_mut()
            {
                p.clear();
                p.request = Some(Rc::new(rx));
                p.message = crate::tr("Поиск атак…").into();
            }
        }
    }
    pub(in super::super) fn poll_onsets(&mut self) -> bool {
        let Some(Floating {
            menu: Popup::Onsets(p),
            ..
        }) = &mut self.floating
        else {
            return false;
        };
        let Some(s) = self.state.as_ref() else {
            return false;
        };
        let rev = s.snap.version.revision;
        if rev != p.rev {
            p.rev = rev;
            p.request = None;
            p.clear();
            p.message = crate::tr("Сессия изменена. Повторите анализ").into();
            return true;
        }
        let Some(rx) = &p.request else { return false };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(_) => Err(crate::tr("Хост недоступен").into()),
        };
        p.request = None;
        match result {
            Err(e) => p.message = e,
            Ok(data) if data["revision"] != p.rev => {
                p.message = crate::tr("Повторите анализ").into()
            }
            Ok(data) => {
                p.points = serde_json::from_value(data["times"].clone()).unwrap_or_default();
                p.message = if p.points.is_empty() {
                    crate::tr("Атаки не найдены").into()
                } else {
                    crate::i18n::message("Найдено атак   {}", &[format_args!("{}", p.points.len())])
                };
            }
        }
        true
    }
    pub(in super::super) fn onset_status(&self) -> Value {
        let Some(Floating {
            menu: Popup::Onsets(p),
            ..
        }) = &self.floating
        else {
            return Value::Null;
        };
        json!({"busy":p.request.is_some(),"times":p.points,"excluded":p.excluded,"index":p.current,
            "parameters":p.args(),"revision":p.rev,"message":p.message})
    }
    pub(in super::super) fn onset_marks(
        &self,
        mut body: Div,
        id: &str,
        start: i64,
        end: i64,
        left: f32,
        scale: Scale,
    ) -> Div {
        let Some(Floating {
            menu: Popup::Onsets(p),
            ..
        }) = &self.floating
        else {
            return body;
        };
        if !p.regions.iter().any(|r| r == id) {
            return body;
        }
        let mut last = None;
        for (i, t) in p.points.iter().copied().enumerate() {
            if t <= start || t >= end || t < scale.start || t >= scale.start + scale.span {
                continue;
            }
            let x = (scale.x(t) * scale.dpi).round() as i64;
            let current = p.current == Some(i);
            if last == Some(x) && !current {
                continue;
            }
            let color = if current {
                GOLD
            } else if p.excluded.contains(&t) {
                0x979797
            } else {
                0xf6a37f
            };
            body = body.child(line(x as f32 / scale.dpi - left, color).w(px(if current {
                2.
            } else {
                1. / scale.dpi
            })));
            last = Some(x);
        }
        body
    }
}
impl Panel {
    pub(super) fn analyzed(&self) -> bool {
        !self.points.is_empty()
    }
}
