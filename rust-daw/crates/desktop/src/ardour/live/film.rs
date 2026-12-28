// SPDX-License-Identifier: GPL-3.0-or-later
//! One writer for a pair of project files. Each candidate gets a new immutable
//! name. Only a successful libardour save publishes its key in the snapshot.
use super::*;
use crate::video::Pipe;
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io::Write,
    process::Command,
};
#[derive(Default)]
pub(crate) struct FilmOptions {
    pub movie: Option<PathBuf>,
    pub append: Vec<(PathBuf, Option<PathBuf>)>,
    pub link: bool,
}
fn digest(path: &Path) -> DawResult<String> {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}
fn key(xml: &str) -> DawResult<Option<String>> {
    let doc = roxmltree::Document::parse(xml)?;
    let Some(node) = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("Extra"))
        .and_then(|n| n.children().find(|n| n.has_tag_name("DAWLabFilm")))
    else {
        return Ok(None);
    };
    let key = node
        .attribute("key")
        .filter(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or(crate::tr("Неверная ссылка на монтаж"))?;
    Ok(Some(key.into()))
}
pub(super) fn document(file: &Path, key: &str) -> PathBuf {
    file.with_file_name(format!("DAWLab-Video-{key}.fcproj"))
}
fn rows(cues: Option<&cues::Sheet>) -> Vec<Value> {
    cues.into_iter()
        .flat_map(|s| s.rows.iter())
        .map(|r| json!({"actor":r.actor,"text":r.text,"start_ms":r.start_ms,"end_ms":r.end_ms}))
        .collect()
}
fn stage(path: &Path) -> DawResult<tempfile::TempPath> {
    let f = tempfile::NamedTempFile::new_in(path.parent().ok_or(crate::tr("Нет каталога"))?)?;
    f.into_temp_path().persist_noclobber(path)?;
    Ok(tempfile::TempPath::try_from_path(path)?)
}
fn audio(
    file: &Path,
    token: &str,
    data: &Value,
    paths: &[&Path],
) -> DawResult<Vec<tempfile::TempPath>> {
    let mut files = vec![];
    let clips = data["video"].as_array().ok_or(crate::tr("Нет картинки"))?;
    if clips.len() != paths.len() {
        return Err(crate::tr("Проверьте число импортированных роликов").into());
    }
    let rate = data["rate"].as_u64().ok_or("rate")?;
    for c in data["audio"].as_array().ok_or(crate::tr("Нет звука"))? {
        let id = c["source"].as_u64().ok_or("source")?;
        let i = clips
            .iter()
            .position(|v| v["source"] == id)
            .ok_or(crate::tr("Нет связанного звука"))?;
        let length = c["end"]
            .as_u64()
            .ok_or("end")?
            .checked_sub(c["start"].as_u64().ok_or("start")?)
            .filter(|n| *n > 0 && *n <= rate * 86400)
            .ok_or(crate::tr("Длительность"))?;
        let path = file.with_file_name(format!("DAWLab-Audio-{token}-{id}.wav"));
        files.push(stage(&path)?);
        // Keep the source PTS relative to movie zero, pad codec tails. One
        // extra sample covers the difference of two rounded boundaries.
        let ok = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                "-protocol_whitelist",
                "file,pipe",
                "-copyts",
                "-start_at_zero",
                "-i",
            ])
            .arg(paths[i].canonicalize()?)
            .args([
                "-map",
                "0:a:0",
                "-vn",
                "-ac",
                "2",
                "-af",
                &format!(
                    "aresample={rate}:first_pts=0,apad,atrim=end_sample={}",
                    length + 1
                ),
                "-c:a",
                "pcm_f32le",
                "-rf64",
                "auto",
            ])
            .arg(path)
            .status()?;
        if !ok.success() {
            return Err(crate::tr("Не удалось подготовить звук фильма").into());
        }
    }
    Ok(files)
}
impl Desk {
    pub(super) fn bind(&mut self, options: &FilmOptions) -> DawResult<()> {
        let rate = self.state.model.rate;
        if let Some(token) = key(&self.state.model.xml)? {
            let path = document(&self.state.model.file, &token);
            let sha = digest(&path)?;
            let doc = roxmltree::Document::parse(&self.state.model.xml)?;
            if !doc.descendants().any(|n| {
                n.has_tag_name("DAWLabFilm")
                    && n.attribute("key") == Some(&token)
                    && n.attribute("sha256") == Some(&sha)
            }) {
                return Err(crate::tr("Документ FilmCraft изменён вне проекта. Восстановите согласованную пару файлов").into());
            }
            let mut pipe = Pipe::open(&path)?;
            let (summary, _) = pipe.call(&json!({"op":"conform","edit":"status","rate":rate}))?;
            self.accept(summary, &token)?;
            self.movie = Some(pipe);
        } else if options.link {
            let first = options.movie.as_ref().ok_or(crate::tr("Нет видео"))?;
            let mut paths = vec![first.as_path()];
            let mut append = vec![];
            for (p, subs) in &options.append {
                let captions = if let Some(path) = subs {
                    rows(
                        cues::Sheet::load(
                            "<Session/>",
                            rate,
                            &CueOptions {
                                path: Some(path.clone()),
                                ..Default::default()
                            },
                        )?
                        .as_ref(),
                    )
                } else {
                    vec![]
                };
                paths.push(p.as_path());
                append.push(json!({"path":p.canonicalize()?,"captions":captions}));
            }
            if paths.iter().any(|p| {
                !p.is_file()
                    || p.extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("fcproj"))
            }) {
                return Err(crate::tr("Выберите исходные ролики для нового монтажа").into());
            }
            self.movie = Some(Pipe::open(first)?);
            self.commit_film(json!({"op":"conform","edit":"init","rate":rate,"captions":rows(self.state.cues.as_ref()),"append":append}),&paths)?;
        }
        Ok(())
    }
    fn accept(&mut self, mut data: Value, token: &str) -> DawResult<()> {
        let state = &mut self.state;
        let xml = roxmltree::Document::parse(&state.model.xml)?;
        let node = xml
            .root_element()
            .children()
            .find(|n| n.has_tag_name("Extra"))
            .and_then(|n| n.children().find(|c| c.has_tag_name("DAWLabFilm")))
            .filter(|n| n.attribute("key") == Some(token))
            .ok_or(crate::tr("Не подтверждена ссылка на монтаж"))?;
        let binding: Value = serde_json::from_str(
            node.attribute("binding")
                .ok_or(crate::tr("Нет связей с регионами"))?,
        )?;
        let track = binding["track"].as_str().unwrap_or("");
        let mut actual: Vec<_> = state
            .regions
            .iter()
            .filter(|r| r.track_id == track)
            .map(|r| (r.start, r.start + r.length, r.offset))
            .collect();
        actual.sort_unstable();
        let audio = data["audio"].as_array().ok_or("audio")?;
        if audio.len() != actual.len()
            || audio
                .iter()
                .zip(actual)
                .any(|(c, (a, b, o))| c["start"] != a || c["end"] != b || c["offset"] != o)
        {
            return Err(crate::tr("Монтаж расходится с регионами звука в копии").into());
        }
        let name = state
            .cues
            .as_ref()
            .and_then(|s| state.snap.session.tracks.iter().find(|t| t.id == s.scope))
            .map_or("", |t| &t.name);
        state.cues = Some(cues::Sheet::conform(
            state.cues.as_ref(),
            &data["captions"],
            state.model.rate,
            &self.options,
            name,
        )?);
        data["captions"] = json!(state.cues.as_ref().unwrap().rows.len());
        data["track"] = json!(track);
        data["key"] = json!(token);
        state.film = Some(Arc::new(data));
        Ok(())
    }
    fn commit_film(&mut self, mut job: Value, paths: &[&Path]) -> DawResult<()> {
        let token = format!(
            "{:016x}",
            RandomState::new().hash_one(self.state.model.file.as_os_str())
        );
        let path = document(&self.state.model.file, &token);
        let previous = key(&self.state.model.xml)?.unwrap_or_default();
        job["stage"] = json!(true);
        job["path"] = json!(path);
        let (data, _) = self
            .movie
            .as_mut()
            .ok_or(crate::tr("Нет связанного монтажа"))?
            .call(&job)?;
        let _files = if paths.is_empty() {
            vec![]
        } else {
            audio(&path, &token, &data, paths)?
        };
        let map = path.with_extension("json");
        let _map = stage(&map)?;
        let clips:Vec<_>=data["audio"].as_array().ok_or("audio")?.iter().map(|c|json!({"source":c["source"],"start":c["start"],"end":c["end"],"offset":c["offset"]})).collect();
        let mut out = fs::File::options().write(true).open(map)?;
        write!(
            out,
            "{}",
            json!({"audio":clips,"previous":previous,"end":data["end"],"sha256":digest(&path)?})
        )?;
        out.sync_all()?;
        fs::File::open(&path)?.sync_all()?;
        self.state.snap = self.engine.sync_film(&self.state.snap.version, &token)?;
        self.update_disk()?;
        self.state.music = Arc::new(self.engine.music(&self.state.snap.version)?);
        self.accept(data, &token)?;
        if self
            .movie
            .as_mut()
            .unwrap()
            .call(&json!({"op":"confirm"}))
            .is_err()
        {
            self.movie = Pipe::open(&path).ok();
            return Err(crate::tr(
                "Сохранено, видеопроцесс перезапущен без истории. Переоткройте копию",
            )
            .into());
        }
        Ok(())
    }
    pub(super) fn cut(&mut self, edit: &str) -> DawResult<()> {
        let transport = &self.state.snap.session.transport;
        if transport.rolling || self.state.punch.is_some() {
            return Err(crate::tr("Перед монтажом остановите транспорт").into());
        }
        if !matches!(
            edit,
            "split" | "in" | "out" | "left" | "right" | "remove" | "undo" | "redo"
        ) {
            return Err(crate::tr("Неизвестная правка").into());
        }
        if self.state.film.is_none() {
            return Err(crate::tr("Откройте ролик с --montage").into());
        }
        let job = json!({"op":"conform","edit":edit,"frame":transport.sample,"rate":self.state.model.rate});
        self.commit_film(job, &[])
    }
}

// Always round the absolute frame address. Accumulating one rounded duration
// would drift by several frames during a long 30000/1001 fps sequence.
pub(super) fn step(film: &Value, here: i64, forward: bool) -> DawResult<i64> {
    let field = |k: &str| {
        film[k]
            .as_u64()
            .filter(|v| *v > 0)
            .map(i128::from)
            .ok_or(crate::tr("Неверная частота"))
    };
    let scale = field("ticks_per_second")?;
    let unit = field("frame_ticks")? * field("rate")?;
    let end = field("end")?;
    let at = i128::from(here).clamp(0, end);
    let sample = |i: i128| (i * unit + scale / 2) / scale;
    let i = (at * scale + unit / 2) / unit;
    let delta = if forward {
        i128::from(sample(i) <= at)
    } else {
        -i128::from(sample(i) >= at)
    };
    Ok(sample(i + delta).clamp(0, end) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ntsc_steps_are_inverse_and_do_not_drift() {
        let film = json!({"rate":48000,"frame_ticks":8475667200i64,"ticks_per_second":254016000000i64,"end":48048000});
        let mut at = 0;
        for i in 1..=30000 {
            let next = step(&film, at, true).unwrap();
            assert_eq!(next, (i * 8008 + 2) / 5);
            assert_eq!(step(&film, next, false).unwrap(), at);
            at = next;
        }
        assert_eq!(step(&film, at, true).unwrap(), 48048000);
        assert_eq!(step(&film, 0, false).unwrap(), 0);
    }
}
