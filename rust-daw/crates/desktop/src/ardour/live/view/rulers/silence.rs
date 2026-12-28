// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-13. Request a read-only native analysis on the session owner.
//! Discard obsolete results instead of replacing a more recent overlay.
use super::*;
use std::rc::Rc;
type Gaps = Arc<[(i64, i64)]>;
type Reply = Rc<Receiver<Result<Value, String>>>;
#[derive(Clone)]
pub(super) struct Panel {
    regions: Vec<String>,
    tracks: Vec<String>,
    fields: [String; 3],
    focus: usize,
    replace: bool,
    deadline: Instant,
    revision: u64,
    request: Option<(Value, Reply)>,
    message: String,
    gaps: HashMap<String, Gaps>,
    ready: bool,
    scanned: bool,
}
impl Panel {
    fn args(&self) -> Option<Value> {
        let db = self.fields[0]
            .replace(',', ".")
            .replace('−', "-")
            .parse::<f64>()
            .ok()?;
        let minimum = self.fields[1].parse::<i32>().ok()?;
        let fade = self.fields[2].parse::<i32>().ok()?;
        ((-120.0..=0.).contains(&db) && minimum > 0 && fade >= 0).then(|| {
            json!({
                "tracks":self.tracks,"regions":self.regions,"threshold":db,
                "minimum":minimum,"fade":fade
            })
        })
    }
    fn invalidate(&mut self, delay: u64) {
        self.ready = false;
        self.scanned = false;
        self.gaps.clear();
        self.deadline = Instant::now() + Duration::from_millis(delay);
        self.message = if self.args().is_some() {
            crate::tr("Поиск пауз…")
        } else {
            crate::tr("Порог −120…0, минимум ≥ 1, фейд ≥ 0")
        }
        .into();
    }
    fn select(&mut self, i: usize) {
        self.focus = i;
        self.replace = true;
    }
    pub(super) fn key(&mut self, k: &Keystroke, cx: &mut Context<Live>) {
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let i = self.focus;
        let key = k.key.as_str();
        match key {
            "tab" => return self.select((i + if k.modifiers.shift { 2 } else { 1 }) % 3),
            "a" | "ф" if ctrl => {
                self.replace = true;
                return;
            }
            "up" | "down" => {
                let sign = if key == "up" { 1. } else { -1. };
                let step = if k.modifiers.shift { 10. } else { 1. };
                let n = self.fields[i]
                    .replace(',', ".")
                    .parse::<f64>()
                    .unwrap_or_default()
                    + sign * step;
                self.fields[i] = if i == 0 {
                    n.clamp(-120., 0.).to_string()
                } else {
                    n.round()
                        .clamp(if i == 1 { 1. } else { 0. }, i32::MAX as f64)
                        .to_string()
                };
                self.replace = true;
            }
            "delete" | "backspace" => {
                if self.replace {
                    self.fields[i].clear();
                } else {
                    self.fields[i].pop();
                }
                self.replace = false;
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
                    || t.len() > 16
                    || !t
                        .chars()
                        .all(|c| c.is_ascii_digit() || (i == 0 && "−-+,.".contains(c)))
                {
                    return;
                }
                if self.replace {
                    self.fields[i].clear();
                }
                if self.fields[i].len() + t.len() <= 16 {
                    self.fields[i].push_str(&t);
                }
                self.replace = false;
            }
        }
        self.invalidate(180);
    }
    fn poll(&mut self, rev: u64, tx: &SyncSender<Action>) -> bool {
        if self.revision != rev {
            self.revision = rev;
            self.invalidate(100);
        }
        if let Some((sent, rx)) = &self.request {
            let answer = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(_) => Err(crate::tr("Хост недоступен").into()),
            };
            let current = self.args().as_ref() == Some(sent);
            self.request = None;
            if !current {
                return false;
            }
            self.scanned = true;
            match answer {
                Err(e) => self.message = e,
                Ok(data) if data["revision"] != rev => self.invalidate(180),
                Ok(data) => {
                    if let Some(rows) = data["regions"].as_array() {
                        for row in rows {
                            let Some(id) = row["region"].as_str() else {
                                continue;
                            };
                            if let Ok(gaps) =
                                serde_json::from_value::<Vec<(i64, i64)>>(row["gaps"].clone())
                            {
                                self.gaps.insert(id.into(), gaps.into());
                            }
                        }
                    }
                    self.ready = data["gaps"].as_u64().unwrap_or(0) > 0
                        && self.gaps.len() == self.regions.len();
                    self.message = if !self.ready {
                        crate::tr("Пауз с такими параметрами нет").into()
                    } else if data["pieces"] == 0 {
                        crate::i18n::message(
                            "Будут удалены целиком · {}",
                            &[format_args!("{}", data["changed"])],
                        )
                    } else {
                        crate::i18n::message(
                            "Пауз {}    Фрагментов {}    Изменится {}",
                            &[
                                format_args!("{}", data["gaps"]),
                                format_args!("{}", data["pieces"]),
                                format_args!("{}", data["changed"]),
                            ],
                        )
                    };
                }
            }
            return true;
        }
        if self.scanned || Instant::now() < self.deadline {
            return false;
        }
        let Some(args) = self.args() else {
            return false;
        };
        let (reply, rx) = mpsc::channel();
        if tx
            .try_send(Action::Remote((
                "clip.find_silence".into(),
                args.clone(),
                reply,
            )))
            .is_ok()
        {
            self.request = Some((args, Rc::new(rx)));
        }
        false
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>, f: &Floating) -> Div {
        let mut d = stack()
            .absolute()
            .left(px(f.x.min(v.dimensions.0 - 239.).max(0.)))
            .top(px(f.y.min(v.dimensions.1 - 128.).max(0.)))
            .w(px(237.))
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
            }));
        for (i, (field, unit)) in [
            (crate::tr("Порог"), "dBFS"),
            (crate::tr("Минимальная длина"), crate::tr("сэмп.")),
            (crate::tr("Длина фейда"), crate::tr("сэмп.")),
        ]
        .into_iter()
        .enumerate()
        {
            let focus = i == self.focus;
            let value = format!("{}{}", self.fields[i], if focus { "▏" } else { "" });
            d = d.child(
                row()
                    .h(px(21.))
                    .items_center()
                    .gap_1()
                    .child(label(field, INK).flex_1().text_right().text_size(px(11.)))
                    .child(
                        label(value, if focus { INK } else { GREEN })
                            .w(px(65.))
                            .text_center()
                            .h(px(18.))
                            .overflow_hidden()
                            .bg(if focus && self.replace {
                                dialog_style::selected(0x355d72)
                            } else {
                                dialog_style::entry(BLACK)
                            }),
                    )
                    .child(label(unit, MUTED).w(px(32.)).text_size(px(10.)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            if let Some(p) = v.silence_mut() {
                                p.select(i);
                            }
                            cx.notify();
                        }),
                    ),
            );
        }
        d.child(
            label(self.message.clone(), if self.ready { INK } else { GOLD })
                .h(px(20.))
                .text_size(px(10.))
                .truncate()
                .bg(if self.ready {
                    dialog_style::selected(0x44576f)
                } else {
                    dialog_style::panel(LANE)
                })
                .px_1(),
        )
        .child(
            row()
                .pt_1()
                .justify_end()
                .gap_1()
                .child(
                    btn(
                        cx,
                        "cancel-silence",
                        crate::tr("Отмена"),
                        false,
                        |v, _, _| v.floating = None,
                    )
                    .h(px(22.)),
                )
                .child(
                    btn(
                        cx,
                        "apply-silence",
                        crate::tr("Применить"),
                        false,
                        |v, _, _| v.apply_silence(),
                    )
                    .h(px(22.))
                    .when(!self.ready, |b| b.opacity(0.45)),
                ),
        )
    }
}
impl Live {
    pub(in super::super) fn open_silence(&mut self) {
        let Some((tracks, regions)) = self.region_address() else {
            self.status = crate::tr("Выберите аудиообласти для поиска тишины").into();
            return;
        };
        let Some(s) = self.state.as_ref() else { return };
        if s.snap.session.transport.rolling || s.punch.is_some() {
            self.status = crate::tr("Сначала остановите транспорт").into();
            return;
        }
        let p = Panel {
            regions,
            tracks,
            fields: self.silence_fields.clone(),
            focus: 0,
            replace: true,
            deadline: Instant::now(),
            revision: s.snap.version.revision,
            request: None,
            message: crate::tr("Поиск пауз…").into(),
            gaps: HashMap::new(),
            ready: false,
            scanned: false,
        };
        let at = self.pointer.unwrap_or_else(|| point(px(515.), px(270.)));
        self.float_at(
            Popup::Silence(Box::new(p)),
            point(at.x - px(117.), at.y + px(42.)),
            String::new(),
        );
    }
    fn silence_mut(&mut self) -> Option<&mut Panel> {
        if let Popup::Silence(p) = &mut self.floating.as_mut()?.menu {
            Some(p)
        } else {
            None
        }
    }
    pub(in super::super) fn silence_gaps(&self, id: &str) -> Option<Gaps> {
        let Popup::Silence(p) = &self.floating.as_ref()?.menu else {
            return None;
        };
        p.gaps.get(id).cloned()
    }
    pub(in super::super) fn poll_silence(&mut self) -> bool {
        let Some(Floating {
            menu: Popup::Silence(p),
            ..
        }) = &mut self.floating
        else {
            return false;
        };
        self.state
            .as_ref()
            .is_some_and(|s| p.poll(s.snap.version.revision, &self.tx))
    }
    pub(super) fn apply_silence(&mut self) {
        if self.waiting {
            return;
        }
        let Some(p) = self.silence_mut() else { return };
        if !p.ready {
            return;
        }
        let Some(mut cmd) = p.args() else { return };
        cmd["op"] = json!("clip.strip_silence");
        cmd["preview_revision"] = json!(p.revision);
        self.silence_fields = p.fields.clone();
        self.floating = None;
        self.send(Action::Clip(cmd));
    }
}
