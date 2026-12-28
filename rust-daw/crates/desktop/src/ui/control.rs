use super::*;
use serde_json::{Value, json};
type Response = Result<Value, String>;
pub(crate) type Request = (String, Value, mpsc::Sender<Response>);
pub(super) fn start(mode: Option<String>) -> mpsc::Receiver<Request> {
    start_with(daw_control::Surface::Project, mode)
}
pub(crate) fn start_with(
    surface: daw_control::Surface,
    mode: Option<String>,
) -> mpsc::Receiver<Request> {
    let (tx, rx) = mpsc::channel::<Request>();
    start_dispatch(surface, mode, move |request| tx.send(request).is_ok());
    rx
}

pub(crate) fn start_dispatch(
    surface: daw_control::Surface,
    mode: Option<String>,
    enqueue: impl Fn(Request) -> bool + Send + 'static,
) {
    std::thread::spawn(move || {
        let invoke = move |name: &str, args: Value| -> Response {
            let (reply, read) = mpsc::channel();
            if !enqueue((name.into(), args, reply)) {
                return Err(crate::tr("Окно закрыто").into());
            }
            read.recv().map_err(|_| crate::tr("Окно закрыто"))?
        };
        if let Some(script) = mode {
            match daw_control::run_lua_with(surface, &script, invoke) {
                Ok(result) => println!("{result}"),
                Err(e) => eprintln!("Lua · {e}"),
            }
        } else {
            daw_control::serve_with(surface, invoke)
        }
    });
}
impl Editor {
    pub(super) fn poll_controls(&mut self, w: &mut Window) {
        if let Some(rx) = &self.control {
            match rx.try_recv() {
                Ok((name, args, reply)) => {
                    let _ = reply.send(self.dispatch(&name, args));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.control = None;
                    return;
                }
                _ => (),
            }
            w.request_animation_frame()
        }
    }
    fn status_json(&self) -> Value {
        json!({
            "name": self.name, "rate": self.p.rate, "frames": self.p.frames,
            "frame": self.pos(), "selected": self.selected, "playing": self.playing(),
            "loop": self.looping, "panel": self.view.panel, "layout": self.view.layout.json(),
            "track": self.track, "region_gain_db": self.p.edit.local_db(self.target(),Param::Gain),
            "bpm": self.p.edit.pattern.bpm, "fader_db": self.p.edit.output_db,
            "labels": self.p.edit.labels, "bypass": self.p.edit.bypass,
            "pending": self.pending, "backend": self.backend
        })
    }
    // Both front ends check their input against the same schema before enqueueing.
    fn dispatch(&mut self, id: &str, a: Value) -> Response {
        let int = |k: &str| {
            a[k].as_u64().ok_or_else(|| {
                crate::i18n::message("Нужно целое число · {k}", &[format_args!("{k}")])
            })
        };
        let delta = || a["delta_db"].as_i64().map(|n| n as i16).ok_or("delta_db");
        match id {
            "session.status" => (),
            "session.regions" => return Ok(json!(self.p.cues)),
            "midi.pattern" => return Ok(json!(self.p.edit.pattern)),
            "transport.play" => {
                if a["playing"] != self.playing() {
                    self.act(Action::Play)
                }
            }
            "transport.loop" => {
                if a["enabled"] != self.looping {
                    self.act(Action::Loop)
                }
            }
            "transport.seek" => {
                let f = int("frame")?;
                if f > self.p.frames {
                    return Err(crate::tr("За пределами сессии").into());
                }
                self.t.seek(f)
            }
            "view.show" => self.show(a["panel"].as_str().ok_or("panel")?),
            "region.select" => {
                let i = int("index")?;
                if i >= self.p.cues.len() as u64 {
                    return Err(crate::tr("Нет такого региона").into());
                }
                self.choose(i as usize)
            }
            "region.gain" => {
                if self.p.edit.spans.len() >= 10000 {
                    return Err(crate::tr("Предел правок").into());
                }
                self.act(Action::Focus(Param::Gain));
                self.act(Action::Level(delta()?))
            }
            "mixer.fader" => self.act(Action::Fader(delta()?)),
            "fx.bypass" => {
                if a["enabled"] != self.p.edit.bypass {
                    self.act(Action::Bypass)
                }
            }
            "fx.rename" => {
                let i = int("slot")? as usize;
                let label = a["label"].as_str().ok_or("label")?.to_owned();
                self.change(|e| e.labels[i] = label)
            }
            "edit.undo" => self.act(Action::Undo),
            "edit.redo" => self.act(Action::Redo),
            "midi.toggle" => {
                let step = int("step")? as u8;
                let note = int("note")? as u8;
                self.change(|e| e.pattern.toggle(step, note))
            }
            "midi.tempo" => {
                let bpm = int("bpm")? as u16;
                self.change(|e| e.pattern.bpm = bpm)
            }
            _ => {
                return Err(crate::i18n::message(
                    "Неизвестный метод {id}",
                    &[format_args!("{id}")],
                ));
            }
        }
        Ok(self.status_json())
    }
}
