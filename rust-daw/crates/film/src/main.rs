//! Native FilmCraft adapter. GUI pipe carries length-delimited BGRA and control replies.
//! The complete command registry is available only in the explicitly requested local CLI.
mod conform;
use filmcraft_engine::{Session, commands};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::Path;
type Result<T> = std::result::Result<T, String>;
fn exec(s: &mut Session, id: &str, p: Value) -> Result<Value> {
    s.execute(id, p).map_err(|e| format!("{id}: {e}"))
}
fn open(path: &str) -> Result<Session> {
    let mut s = Session::default();
    let path = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
    if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("fcproj"))
    {
        exec(&mut s, "file.open", json!({"path":path}))?;
    } else {
        let r = exec(&mut s, "file.import", json!({"paths":[path]}))?;
        let id = r["items"][0]
            .as_u64()
            .ok_or_else(|| format!("Импорт не удался: {r}"))?;
        exec(&mut s, "file.newSequenceFromClip", json!({"items":[id]}))?;
        conform::include_last_frame(&mut s, id)?;
    }
    // Opening a project only checks numeric bounds in FilmCraft. A seek
    // also relies on sorted, non-overlapping items in every track.
    s.active_sequence()
        .ok_or("Нет активной секвенции")?
        .check()?;
    Ok(s)
}
fn info(s: &Session) -> Result<Value> {
    let q = s.active_sequence().ok_or("Нет активной секвенции")?;
    let clips:Vec<_>=q.video_tracks.iter().flat_map(|t|t.items.iter()).map(|c|json!({
        "id":c.id.0,"start":c.start.seconds(),"duration":c.duration.seconds(),"in":c.source_in.seconds()
    })).collect();
    Ok(
        json!({"width":q.settings.width,"height":q.settings.height,"seconds":q.duration().seconds(),
        "fps":q.settings.frame_rate.as_f64(),"video":clips,
        "audio_clips":q.audio_tracks.iter().map(|t|t.items.len()).sum::<usize>(),
        "commands":commands::command_specs().len()}),
    )
}
fn ticks(p: &Value) -> Result<Tick> {
    let sample = p["frame"].as_u64().ok_or("frame")?;
    let rate = p["rate"].as_u64().filter(|n| *n > 0).ok_or("rate")?;
    let t = i128::from(sample) * i128::from(TICKS_PER_SECOND) / i128::from(rate);
    if t > i128::from(Tick::MAX.0) {
        return Err("Позиция вне диапазона".into());
    }
    Ok(Tick(t as i64))
}
fn destination(p: &Value) -> Result<&str> {
    let f = p["path"].as_str().ok_or("path")?;
    if Path::new(f).try_exists().map_err(|e| e.to_string())? {
        return Err("Путь занят, выбери новый файл".into());
    }
    Ok(f)
}
// Replace the soundtrack in a private copy. Keep the original media, undo log and mix intact.
fn mixed_export(src: &Session, p: &Value) -> Result<Value> {
    let path = Path::new(destination(p)?);
    let parent = path
        .parent()
        .filter(|v| !v.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let dir = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    let staging = dir.path().join("render.mp4");
    let wav = std::fs::canonicalize(p["wav"].as_str().ok_or("wav")?).map_err(|e| e.to_string())?;
    let id = src.state.active_sequence.ok_or("Нет секвенции")?;
    let mut s = Session::new(src.services.clone());
    s.project = src.project.clone();
    s.state.active_sequence = Some(id);
    s.media.add_stored(&s.project, src.path.as_deref());
    let project = std::sync::Arc::make_mut(&mut s.project);
    project.settings.ingest.enabled = false;
    let q = project.sequence_mut(id).ok_or("Нет секвенции")?;
    let end = q
        .video_tracks
        .iter()
        .map(|t| t.end().0)
        .max()
        .filter(|n| *n > 0)
        .ok_or("Нет видеоклипов")?;
    for t in q.audio_tracks.iter_mut().chain(q.submix_tracks.iter_mut()) {
        t.muted = true;
        t.solo = false;
        t.enabled = false;
        t.mixer = Default::default();
    }
    q.master_volume_db = 0.;
    q.master_mixer = Default::default();
    q.master_effects.clear();
    let r = exec(&mut s, "file.import", json!({"paths":[wav]}))?;
    if r["errors"].as_array().is_some_and(|x| !x.is_empty()) {
        return Err(r.to_string());
    }
    let item = r["items"][0].as_u64().ok_or("Нет аудио")?;
    let placed = exec(
        &mut s,
        "timeline.place",
        json!({"item":item,"audioTrack":"new","video":false,"audio":true,"time":0,"insert":false}),
    )?;
    if !placed["clips"].as_array().is_some_and(|x| !x.is_empty()) {
        return Err(format!("Нет клипа: {placed}"));
    }
    let v = exec(
        &mut s,
        "file.exportMedia",
        json!({"path":staging,"format":"h264","audioCodec":"aac","audio":true,"wait":true,"range":"custom","startTime":0,"endTime":end}),
    )?;
    if !v["result"].is_object()
        || v["offlineMedia"].as_array().is_some_and(|a| !a.is_empty())
        || !std::fs::metadata(&staging).is_ok_and(|f| f.len() > 0)
    {
        return Err(format!("Ошибка экспорта: {v}"));
    }
    std::fs::hard_link(&staging, path)
        .map_err(|e| format!("Не удалось сохранить MP4 на этом диске: {e}"))?;
    Ok(json!({"path":path,"end":end}))
}
fn trim_clip(q: &filmcraft_project::Sequence, snap: Tick) -> Option<&filmcraft_project::TrackItem> {
    // Track::item_at includes the left edge. Trimming needs the first
    // track with a clip strictly spanning the requested frame.
    q.video_tracks
        .iter()
        .filter_map(|t| t.item_at(snap))
        .find(|c| c.start < snap)
}
fn call(s: &mut Session, p: &Value, local: bool) -> Result<(Value, Vec<u8>)> {
    let op = p["op"].as_str().ok_or("op")?;
    let v = match op {
        "info" => info(s)?,
        "frame" => {
            let q = s.active_sequence().ok_or("Нет секвенции")?;
            let (t, stamp) = conform::frame_request(q, p)?;
            let mw = p["width"].as_u64().unwrap_or(640).clamp(32, 1920) as f32;
            let scale = (mw / q.settings.width as f32)
                .min(1080. / q.settings.height as f32)
                .min(1.);
            let frame = s
                .try_render_program_at(scale, t)
                .map_err(|e| e.to_string())?;
            let mut raw = frame.to_rgba8();
            for px in raw.as_chunks_mut::<4>().0 {
                px.swap(0, 2)
            }
            return Ok((
                json!({"width":frame.w,"height":frame.h,"ticks":stamp,"bytes":raw.len()}),
                raw,
            ));
        }
        "split" => exec(s, "sequence.addEditAllTracks", json!({"time":ticks(p)?.0}))?,
        "trim" => {
            let t = ticks(p)?;
            let q = s.active_sequence().ok_or("Нет секвенции")?;
            let snap = q.settings.frame_rate.snap_nearest(t);
            let clip = trim_clip(q, snap).ok_or("Для подрезки выбери точку внутри клипа")?;
            let side = p["edge"].as_str().unwrap_or("out");
            let delta = match side {
                "in" => snap - clip.start,
                "out" => snap - clip.start - clip.duration,
                _ => return Err("edge: in / out".into()),
            };
            exec(
                s,
                "timeline.trim",
                json!({"clip":clip.id.0,"edge":side,"delta":delta.0,"mode":"regular"}),
            )?
        }
        "undo" => exec(s, "edit.undo", json!({}))?,
        "redo" => exec(s, "edit.redo", json!({}))?,
        "save" => exec(s, "file.saveCopy", json!({"path":destination(p)?}))?,
        "mix" => mixed_export(s, p)?,
        "picture" => {
            let path = destination(p)?;
            let (end, stamp) = conform::picture_end(s)?;
            let v = exec(
                s,
                "file.exportMedia",
                json!({"path":path,"format":"h264","audio":false,"wait":true,"range":"custom","startTime":0,"endTime":end}),
            )?;
            if !v["result"].is_object()
                || v["offlineMedia"].as_array().is_some_and(|a| !a.is_empty())
                || !std::fs::metadata(path).is_ok_and(|f| f.len() > 0)
            {
                return Err(format!("Ошибка вывода видео: {v}"));
            }
            json!({"ticks":stamp})
        }
        "mp4" | "wav" => {
            let path = destination(p)?;
            let fmt = if op == "mp4" { "h264" } else { "wav" };
            let v = exec(
                s,
                "file.exportMedia",
                json!({"path":path,"format":fmt,"wait":true}),
            )?;
            if !v["result"].is_object() || !std::fs::metadata(path).is_ok_and(|f| f.len() > 0) {
                return Err(format!("Ошибка экспорта: {v}"));
            }
            v
        }
        "execute" if local => exec(
            s,
            p["id"].as_str().ok_or("id")?,
            p.get("params").cloned().unwrap_or(json!({})),
        )?,
        _ => return Err(format!("Неизвестная операция {op}")),
    };
    Ok((v, vec![]))
}
fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let arg = args.next().unwrap_or_default();
    if arg == "--catalog" {
        let v: Vec<_> = commands::command_specs()
            .iter()
            .map(|c| json!({"id":c.id,"label":c.label,"params":c.params,"menu":c.menu}))
            .collect();
        println!("{}", json!(v));
        return Ok(());
    }
    if arg.is_empty() || arg == "--help" {
        println!(
            "daw-video --catalog | PATH [--pipe | --batch] | PATH --cut SEC --save NEW.fcproj --mp4 NEW.mp4"
        );
        return Ok(());
    }
    if std::env::var_os("DAW_HW_VIDEO").is_some() {
        let _ = filmcraft_platform::register();
    }
    let mut s = open(&arg)?;
    let actions = args.collect::<Vec<_>>();
    if actions
        .first()
        .is_some_and(|x| x == "--pipe" || x == "--batch")
    {
        let local = actions[0] == "--batch";
        let mut cuts = conform::Cuts::default();
        let mut pending = None;
        let mut out = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines() {
            let line = line.map_err(|e| e.to_string())?;
            let response = serde_json::from_str::<Value>(&line)
                .map_err(|e| e.to_string())
                .and_then(|p| {
                    if p["op"] == "confirm" {
                        let (session, history) =
                            pending.take().ok_or("Нет подготовленного монтажа")?;
                        s = session;
                        cuts = history;
                        Ok((json!(true), vec![]))
                    } else if p["op"] == "conform" {
                        // Only the native snapshot can publish an edit. Dropping
                        // an unconfirmed proposal leaves both history stacks intact.
                        pending = None;
                        if p["stage"] == true {
                            let mut next = Session::new(s.services.clone());
                            next.state.active_sequence = s.state.active_sequence;
                            next.project = s.project.clone();
                            next.path = s.path.clone();
                            let mut history = cuts.clone();
                            let data = history.edit(&mut next, &p)?;
                            pending = Some((next, history));
                            Ok((data, vec![]))
                        } else {
                            cuts.edit(&mut s, &p).map(|v| (v, vec![]))
                        }
                    } else {
                        call(&mut s, &p, local)
                    }
                });
            let (header, bytes) = match response {
                Ok((result, bytes)) => (
                    json!({"ok":true,"result":result,"bytes":bytes.len()}),
                    bytes,
                ),
                Err(message) => (json!({"ok":false,"error":message}), vec![]),
            };
            writeln!(out, "{header}")
                .and_then(|_| out.write_all(&bytes))
                .and_then(|_| out.flush())
                .map_err(|e| e.to_string())?;
        }
    } else {
        let (pairs, rest) = actions.as_chunks::<2>();
        if !rest.is_empty() {
            return Err("Пропущено значение аргумента".into());
        }
        for pair in pairs {
            let arg = &pair[1];
            let p = match pair[0].as_str() {
                "--cut" | "--trim-in" | "--trim-out" => {
                    let sec = arg.parse::<f64>().map_err(|e| e.to_string())?;
                    if !sec.is_finite() || sec < 0. {
                        return Err("Недопустимая позиция".into());
                    }
                    json!({"op":if pair[0]=="--cut"{"split"}else{"trim"},"frame":(sec*1e6).round() as u64,"rate":1000000,"edge":if pair[0]=="--trim-in"{"in"}else{"out"}})
                }
                "--save" | "--mp4" | "--wav" => json!({"op":&pair[0][2..],"path":arg}),
                _ => return Err(format!("Неизвестная опция {}", pair[0])),
            };
            call(&mut s, &p, false)?;
        }
        println!("{}", info(&s)?);
    }
    Ok(())
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("FilmCraft · {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tick_mapping() {
        assert_eq!(
            ticks(&json!({"frame":48000,"rate":48000})).unwrap().0,
            TICKS_PER_SECOND
        );
        assert!(ticks(&json!({"frame":1,"rate":0})).is_err())
    }
    #[test]
    fn pipe_cannot_forward_raw_calls() {
        assert!(
            call(
                &mut Session::default(),
                &json!({"op":"execute","id":"file.openDemoProject"}),
                false
            )
            .is_err()
        )
    }
}
