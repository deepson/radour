// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-01, EDIT-07. Keep native sample coordinates even with millisecond
//! clocks. Only the field explicitly typed by the user is converted.
use super::*;
mod rack;
use std::rc::Rc;

const NAME: usize = 0;
const START: usize = 1;
const LAST: usize = 2;
const LENGTH: usize = 3;
const SYNC: usize = 4;
const OFFSET: usize = 5;
const ABSOLUTE: usize = 6;
const GAIN: usize = 7;

#[derive(Clone, PartialEq)]
struct Data {
    name: String,
    start: i64,
    length: i64,
    offset: i64,
    sync: Option<i64>,
    amplitude: f64,
    invert: bool,
    muted: bool,
    opaque: bool,
    before: bool,
}
impl Data {
    fn number(&self, i: usize) -> i64 {
        match i {
            START => self.start,
            LAST => self.start + self.length - 1,
            LENGTH => self.length,
            OFFSET => self.offset,
            SYNC => self.sync.unwrap_or_default(),
            ABSOLUTE => self.start + self.sync.unwrap_or_default(),
            _ => 0,
        }
    }
    fn set(&mut self, i: usize, n: i64) {
        match i {
            START => self.start = n,
            LAST => self.length = n - self.start + 1,
            LENGTH => self.length = n,
            OFFSET => self.offset = n,
            SYNC => self.sync = Some(n),
            ABSOLUTE => self.sync = Some(n - self.start),
            _ => {}
        }
    }
    fn db(&self) -> String {
        if self.amplitude == 0. {
            "−∞".into()
        } else {
            format!("{:.2}", 20. * self.amplitude.log10()).replace('.', ",")
        }
    }
}

fn display_time(n: i64, rate: i64) -> String {
    let ms = n.unsigned_abs() * 1000 / rate as u64;
    format!(
        "{}{:02}:{:02}:{:02}.{:03}",
        if n < 0 { "−" } else { "" },
        ms / 3600000,
        ms / 60000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}
fn parse_time(input: &str, rate: i64, samples: bool) -> Option<i64> {
    let value = input.trim().replace(',', ".");
    if samples {
        return value
            .parse::<i64>()
            .ok()
            .filter(|n| (0..=1 << 48).contains(n));
    }
    let fields = value.split(':').collect::<Vec<_>>();
    let (minutes, seconds) = match fields.as_slice() {
        [s] => (0, *s),
        [m, s] => (m.parse::<u32>().ok()?, *s),
        [h, m, s] => {
            let m = m.parse::<u32>().ok()?;
            if m >= 60 {
                return None;
            }
            (h.parse::<u32>().ok()?.checked_mul(60)?.checked_add(m)?, *s)
        }
        _ => return None,
    };
    let seconds = seconds.parse::<f64>().ok()?;
    if seconds < 0. || (fields.len() > 1 && seconds >= 60.) {
        return None;
    }
    let n = ((f64::from(minutes) * 60. + seconds) * rate as f64).round();
    (0.0..=(1u64 << 48) as f64).contains(&n).then_some(n as i64)
}

type Reply = Rc<Receiver<Result<Value, String>>>;
#[derive(Clone)]
pub(super) struct Panel {
    id: String,
    rev: u64,
    data: Data,
    initial: Option<Data>,
    rate: i64,
    limit: i64,
    session_end: i64,
    locked: bool,
    samples: bool,
    current: usize,
    input: Option<String>,
    request: Option<Reply>,
    error: Option<String>,
    files: String,
    rack: rack::Rack,
    peak: Option<f64>,
    source: (i64, i64),
}
impl Panel {
    fn read(&self) -> Option<Data> {
        let mut d = self.data.clone();
        let Some(input) = &self.input else {
            return Some(d);
        };
        match self.current {
            NAME => d.name = input.clone(),
            GAIN => {
                d.amplitude = if matches!(input.as_str(), "−∞" | "-inf" | "−inf") {
                    0.
                } else {
                    let db = input
                        .replace(',', ".")
                        .replace('−', "-")
                        .parse::<f64>()
                        .ok()?;
                    if !(-200.0..=20. * 16f64.log10()).contains(&db) {
                        return None;
                    }
                    10f64.powf(db / 20.)
                };
            }
            i => d.set(i, parse_time(input, self.rate, self.samples)?),
        }
        Some(d)
    }
    fn check(&self) -> Result<Data, &str> {
        if self.locked {
            return Err(crate::tr("Только чтение"));
        }
        if let Some(e) = &self.error {
            return Err(e);
        }
        if self.rack.pending {
            return Err(crate::tr("Обновляю вставки…"));
        }
        if self.request.is_some() {
            return Err(crate::tr("Анализ исходного сигнала…"));
        }
        let d = self.read().ok_or(crate::tr("Проверьте ввод"))?;
        if d.name.trim().is_empty() || d.name.len() > 256 || d.name.chars().any(char::is_control) {
            return Err(crate::tr("Проверьте имя"));
        }
        if d.start < 0
            || d.length <= 0
            || d.start + d.length > self.session_end
            || (d.length < 64 && d.length != self.source.1)
        {
            return Err(crate::tr("Проверьте границы и длину"));
        }
        if d.offset < 0 || d.offset + d.length > self.limit {
            return Err(crate::tr("Область выходит за границы файла"));
        }
        if d.sync.is_some_and(|t| t < 0 || t >= d.length) {
            return Err(crate::tr("Точка синхронизации вне области"));
        }
        Ok(d)
    }
    fn flush(&mut self) -> bool {
        if let Some(d) = self.read() {
            self.data = d;
            self.input = None;
            true
        } else {
            false
        }
    }
    fn focus(&mut self, i: usize) {
        if self.flush() {
            self.current = i
        }
    }
    fn toggle(&mut self, i: usize) {
        if !self.flush() {
            return;
        }
        match i {
            0 => self.samples = !self.samples,
            1 => self.data.invert = !self.data.invert,
            2 if self.request.is_none() => self.data.before = !self.data.before,
            3 => self.data.muted = !self.data.muted,
            4 => self.data.opaque = !self.data.opaque,
            5 => {
                self.data.sync = if self.data.sync.is_some() {
                    None
                } else {
                    Some(0)
                }
            }
            _ => {}
        }
    }
    pub(super) fn key(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let i = self.current;
        match key {
            "tab" => self.focus((i + if k.modifiers.shift { 7 } else { 1 }) % 8),
            "a" | "ф" if ctrl => self.input = None,
            "s" | "ы" if ctrl => self.toggle(0),
            "p" | "з" if ctrl => self.toggle(1),
            "up" | "down" if i != NAME => {
                if !self.flush() {
                    return;
                }
                let delta =
                    if key == "up" { 1 } else { -1 } * if k.modifiers.shift { 10 } else { 1 };
                if i == GAIN {
                    let db = 20. * self.data.amplitude.max(1e-10).log10() + delta as f64 * 0.1;
                    self.data.amplitude = 10f64.powf(db / 20.).min(16.);
                } else {
                    let n = (self.data.number(i) + delta).clamp(0, 1 << 48);
                    self.data.set(i, n);
                }
            }
            "delete" | "backspace" => {
                self.input.get_or_insert_default().pop();
            }
            _ => {
                let text = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.into()))
                };
                let Some(t) = text else { return };
                if t.is_empty()
                    || t.chars().any(char::is_control)
                    || (i != NAME
                        && !t
                            .chars()
                            .all(|c| c.is_ascii_digit() || ":,.-+−∞inf".contains(c)))
                {
                    return;
                }
                let input = self.input.get_or_insert_default();
                if t.len() + input.len() <= if i == NAME { 256 } else { 26 } {
                    input.push_str(&t)
                }
            }
        }
    }
    fn command(&self) -> Option<Value> {
        let d = self.check().ok()?;
        let gain = if d.invert { -d.amplitude } else { d.amplitude };
        Some(
            json!({"op":"clip.properties","region":self.id,"preview_revision":self.rev,"name":d.name,
            "start":d.start,"offset":d.offset,"length":d.length,"marked":d.sync.is_some(),"sync_offset":d.sync.unwrap_or_default(),
            "before_fx":d.before,"opaque":d.opaque,"muted":d.muted,"gain":gain}),
        )
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>, f: &Floating) -> Div {
        if self.fx_open() {
            return self.fx_dialog(v, cx, f);
        }
        let d = self.read().unwrap_or_else(|| self.data.clone());
        let value = |i| {
            let active = i == self.current;
            let name = if i == NAME {
                d.name.clone()
            } else if i == GAIN {
                d.db()
            } else if self.samples {
                d.number(i).to_string()
            } else {
                display_time(d.number(i), self.rate)
            };
            let text = if active && let Some(s) = self.input.as_ref() {
                format!("{s}▏")
            } else {
                name
            };
            label(text, if i == NAME || i == GAIN { INK } else { GREEN })
                .h(px(19.))
                .text_center()
                .text_size(px(11.))
                .truncate()
                .bg(if active && self.input.is_none() {
                    dialog_style::selected(0x29414a)
                } else {
                    dialog_style::entry(BLACK)
                })
                .border_1()
                .border_color(if active {
                    rgb(0x76a6b0)
                } else {
                    dialog_style::edge(BLACK)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| {
                        if let Some(p) = v.property_panel() {
                            p.focus(i)
                        }
                        cx.notify();
                    }),
                )
        };
        let pair = |left, right| {
            row()
                .gap(px(5.))
                .h(px(19.))
                .child(value(left).w(px(173.)))
                .child(value(right).w(px(173.)))
        };
        let title = |left: &'static str, right: &'static str| {
            row()
                .h(px(16.))
                .child(label(left, INK).text_size(px(10.)).flex_1())
                .child(label(right, INK).text_size(px(10.)).text_right())
        };
        let toggle = |i, active: bool, caption: &'static str| {
            btn(cx, ("property-flag", i), caption, active, move |v, _, _| {
                if let Some(p) = v.property_panel() {
                    p.toggle(i)
                }
            })
            .px_1()
            .h(px(20.))
            .text_size(px(11.))
        };
        let peak = if self.source != (d.offset, d.length) {
            crate::tr("После правки").into()
        } else {
            self.peak.map_or_else(
                || "…".into(),
                |x| {
                    if x == 0. {
                        "−∞".to_owned()
                    } else {
                        format!("{:.2} dBFS", 20. * x.log10())
                    }
                },
            )
        };
        let clocks = stack()
            .w(px(351.))
            .gap(px(1.))
            .child(title(crate::tr("Положение"), crate::tr("Конец")))
            .child(pair(START, LAST))
            .child(title(
                crate::tr("Длительность"),
                crate::tr("Точка синхр. (отн.)"),
            ))
            .child(pair(LENGTH, SYNC))
            .child(title(
                crate::tr("Начало файла"),
                crate::tr("Точка синхр. (абс.)"),
            ))
            .child(pair(OFFSET, ABSOLUTE))
            .child(title(
                crate::tr("Усиление области, дБ"),
                crate::tr("Амплитуда пика"),
            ))
            .child(
                row()
                    .h(px(19.))
                    .gap(px(5.))
                    .child(value(GAIN).w(px(173.)))
                    .child(
                        label(peak, INK)
                            .w(px(173.))
                            .text_center()
                            .bg(dialog_style::entry(BLACK))
                            .text_size(px(11.)),
                    ),
            )
            .child(
                row()
                    .gap_1()
                    .h(px(23.))
                    .child(toggle(1, d.invert, crate::tr("Ø  Полярность")))
                    .child(toggle(2, d.before, crate::tr("Фейд до обработки")))
                    .child(toggle(5, d.sync.is_some(), crate::tr("Синхр."))),
            );
        let fx = self.chain_panel(cx);
        let (msg, color) = match self.check() {
            Ok(_) => (
                crate::tr("Tab   Следующее поле     ↑ ↓   Шаг     Enter   Применить"),
                MUTED,
            ),
            Err(e) => (e, GOLD),
        };
        stack()
            .absolute()
            .left(px(f.x.clamp(1., (v.dimensions.0 - 605.).max(1.))))
            .top(px(f.y.clamp(1., (v.dimensions.1 - 296.).max(1.))))
            .w(px(602.))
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
            .child(
                row()
                    .h(px(23.))
                    .gap(px(5.))
                    .child(label(crate::tr("Имя"), INK).text_right().w(px(65.)))
                    .child(value(NAME).w(px(238.)))
                    .child(
                        btn(
                            cx,
                            "region-listen",
                            crate::tr("В миксе  ▶"),
                            false,
                            |v, _, _| v.listen_property(),
                        )
                        .w(px(108.))
                        .h(px(20.)),
                    )
                    .child(
                        label(crate::tr("Эффекты области"), INK)
                            .text_center()
                            .w(px(150.)),
                    ),
            )
            .child(
                row()
                    .h(px(22.))
                    .gap(px(5.))
                    .child(label(crate::tr("Источник"), INK).text_right().w(px(65.)))
                    .child(
                        label(self.files.clone(), INK)
                            .bg(dialog_style::entry(BLACK))
                            .w(px(351.))
                            .text_size(px(11.))
                            .truncate(),
                    ),
            )
            .child(
                row()
                    .gap(px(5.))
                    .child(
                        stack()
                            .w(px(65.))
                            .gap(px(4.))
                            .child(toggle(
                                0,
                                self.samples,
                                if self.samples {
                                    crate::tr("Сэмплы")
                                } else {
                                    crate::tr("Время")
                                },
                            ))
                            .child(toggle(3, d.muted, crate::tr("Молча")))
                            .child(toggle(4, d.opaque, crate::tr("Непрозр."))),
                    )
                    .child(clocks)
                    .child(fx),
            )
            .child(
                row()
                    .gap_1()
                    .h(px(27.))
                    .child(
                        label(msg.to_string(), color)
                            .flex_1()
                            .truncate()
                            .text_size(px(10.)),
                    )
                    .child(
                        btn(
                            cx,
                            "property-cancel",
                            crate::tr("Отмена"),
                            false,
                            |v, _, _| v.floating = None,
                        )
                        .h(px(21.)),
                    )
                    .child(
                        btn(
                            cx,
                            "property-apply",
                            crate::tr("Применить"),
                            false,
                            |v, _, _| v.apply_properties(),
                        )
                        .h(px(21.))
                        .when(self.command().is_none(), |b| b.opacity(0.5)),
                    ),
            )
    }
}

impl Live {
    pub(in super::super) fn open_properties(&mut self, where_: Point<Pixels>) {
        let Some((s, r, h)) = self.active_clip() else {
            self.status = crate::tr("Выберите аудиообласть").into();
            return;
        };
        if s.snap.session.transport.rolling || s.punch.is_some() {
            self.status = crate::tr("Сначала остановите транспорт").into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        if self
            .tx
            .try_send(Action::Remote((
                "clip.inspect".into(),
                json!({"region":r.id}),
                tx,
            )))
            .is_err()
        {
            self.status = crate::tr("Хост занят").into();
            return;
        }
        let data = Data {
            name: h.name.clone(),
            start: r.start,
            length: r.length,
            offset: r.offset,
            sync: h.sync.map(|t| t - r.start),
            amplitude: f64::from(r.gain.abs()),
            invert: r.gain < 0.,
            muted: r.muted,
            opaque: h.opaque,
            before: false,
        };
        let panel = Panel {
            id: r.id.clone(),
            rev: s.snap.version.revision,
            data,
            initial: None,
            rate: i64::from(s.model.rate),
            limit: h.limit,
            session_end: s.snap.session.end,
            locked: h.locked,
            samples: false,
            current: NAME,
            input: None,
            request: Some(Rc::new(rx)),
            error: None,
            files: "…".into(),
            rack: rack::Rack::default(),
            peak: None,
            source: (r.offset, r.length),
        };
        self.float_at(
            Popup::Properties(Box::new(panel)),
            where_ - point(px(301.), px(128.)),
            String::new(),
        );
    }
    fn property_panel(&mut self) -> Option<&mut Panel> {
        if let Popup::Properties(p) = &mut self.floating.as_mut()?.menu {
            Some(p)
        } else {
            None
        }
    }
    pub(in super::super) fn poll_properties(&mut self) -> bool {
        if self.refresh_region_chain() {
            return true;
        }
        let Some(p) = self.property_panel() else {
            return false;
        };
        let Some(rx) = &p.request else { return false };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(_) => Err(crate::tr("Хост недоступен").into()),
        };
        p.request = None;
        match result {
            Err(e) => p.error = Some(e),
            Ok(v) if v["revision"] != p.rev => {
                p.error = Some(crate::tr("Откройте область снова").into())
            }
            Ok(v) => {
                p.files = serde_json::from_value::<Vec<String>>(v["files"].clone())
                    .unwrap_or_default()
                    .join(" · ");
                p.read_chain(&v);
                p.peak = v["peak"].as_f64();
                p.data.before = v["before_fx"] == true;
                p.initial = Some(p.data.clone());
            }
        }
        true
    }
    pub(in super::super) fn property_status(&self) -> Value {
        let Some(Floating {
            menu: Popup::Properties(p),
            ..
        }) = &self.floating
        else {
            return Value::Null;
        };
        json!({"region":p.id,"revision":p.rev,"peak":p.peak,"samples":p.samples,"field":p.current,
            "fx":p.rack.status(),"error":p.error,"valid":p.check().is_ok(),"pending":p.command()})
    }
    fn listen_property(&mut self) {
        let Some(p) = self.property_panel() else {
            return;
        };
        let id = p.id.clone();
        let Some(r) = self
            .state
            .as_ref()
            .and_then(|s| s.regions.iter().find(|r| r.id == id))
        else {
            return;
        };
        let (a, b) = (r.start, r.start + r.length);
        self.audition_range(a, b);
    }
    pub(super) fn apply_properties(&mut self) {
        let Some(p) = self.property_panel() else {
            return;
        };
        let Some(cmd) = p.command() else { return };
        self.floating = None;
        self.send(Action::Clip(cmd));
    }
}
#[cfg(test)]
mod tests {
    use super::{display_time, parse_time};
    #[test]
    fn native_inclusive_end_and_fractional_input() {
        assert_eq!(display_time(297599, 48000), "00:00:06.199");
        assert_eq!(parse_time("00:00:03,500", 48000, false), Some(168000));
        assert_eq!(parse_time("0:60", 48000, false), None);
        assert_eq!(parse_time("1.2", 48000, true), None);
        assert_eq!(parse_time("167999", 48000, true), Some(167999));
    }
}
