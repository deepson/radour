// SPDX-License-Identifier: GPL-3.0-or-later
//! VIDEO-04. One master sequence in FilmCraft ticks. A montage is a permutation
//! of half-open spans. Picture, linked sound and every caption use the same map.
mod pcm;
mod timebase;
use super::*;
use filmcraft_project::{Caption, CaptionTrack, ClipId, Project, Sequence, TrackId, TrackKind};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use timebase::Timebase;

const HISTORY: usize = 64;
// V1 maps one day of picture onto a single stereo playlist (film.inc).
const MAX_CUTS: usize = 4096;
const MAX_SOURCES: usize = 32;
const DAY: Tick = Tick(86_400 * TICKS_PER_SECOND);
#[derive(Default, Clone)]
pub(super) struct Cuts {
    past: VecDeque<Arc<Project>>,
    future: Vec<Arc<Project>>,
}
fn sequence(s: &Session) -> Result<&Sequence> {
    s.active_sequence().ok_or_else(|| "Нет секвенции".into())
}
fn check(q: &Sequence) -> Result<Tick> {
    q.check()?;
    let mut end = Tick::ZERO;
    if q.video_tracks
        .first()
        .is_some_and(|t| t.items.len() > MAX_CUTS)
        || q.audio_tracks.iter().map(|t| t.items.len()).sum::<usize>() > MAX_CUTS
    {
        return Err(format!("Предел в {MAX_CUTS} фрагментов"));
    }
    if q.video_tracks.iter().any(|t| t.kind != TrackKind::Video)
        || q.audio_tracks.iter().any(|t| t.kind != TrackKind::Audio)
    {
        return Err("Не совпадает тип дорожки".into());
    }
    for t in q.all_tracks() {
        // Check before slicing or rounding. Even -1 tick rounds to sample 0.
        if t.items
            .iter()
            .any(|c| c.source_in < Tick::ZERO || c.source_in > Tick::MAX - c.duration)
        {
            return Err("Смещение клипа вне диапазона".into());
        }
        if t.locked
            || !t.transitions.is_empty()
            || t.items
                .iter()
                .any(|i| i.reverse || i.speed != 1. || i.frame_hold.is_some())
        {
            return Err(
                "Для связанного монтажа нужны обычные клипы без переходов и блокировок".into(),
            );
        }
    }
    if q.caption_tracks.iter().any(|t| t.locked)
        || q.video_tracks.iter().skip(1).any(|t| !t.items.is_empty())
    {
        return Err("Нужна одна видеодорожка и доступные субтитры".into());
    }
    for c in &q.video_tracks.first().ok_or("Нет видео")?.items {
        if c.start != end {
            return Err("Промежуток на видеодорожке".into());
        }
        end = c.end();
    }
    if end <= Tick::ZERO || end > DAY {
        return Err(
            "Длительность связанного монтажа должна быть больше нуля и не более суток".into(),
        );
    }
    let mut previous = Tick::ZERO;
    for c in q.audio_tracks.iter().flat_map(|t| &t.items) {
        if c.start < previous || c.end() > end || c.source_in > DAY {
            return Err("Проверьте границы и порядок звуковых фрагментов".into());
        }
        previous = c.end();
    }
    Ok(end)
}
fn sample(t: Tick, rate: u64) -> i64 {
    let n = i128::from(TICKS_PER_SECOND);
    ((i128::from(t.0) * i128::from(rate) + n / 2) / n) as i64
}
/// Recover a frame edge represented by its nearest audio sample (e.g. 29.97 fps).
/// The preceding sample must still resolve to the previous picture.
pub(super) fn frame_request(q: &Sequence, p: &Value) -> Result<(Tick, i64)> {
    let t = ticks(p)?;
    let units = Timebase::new(q)?;
    let nearest = q.settings.frame_rate.snap_nearest(t);
    let rate = p["rate"].as_u64().ok_or("rate")?;
    let at = if nearest <= Tick::MAX
        && rate <= 768000
        && Some(units.sample(nearest, rate)?) == p["frame"].as_i64()
    {
        nearest
    } else {
        t
    };
    Ok((at, units.ticks(at)?))
}
fn clock(q: &Sequence, p: &Value) -> Result<Tick> {
    frame_request(q, p).map(|(at, _)| at)
}
// Keep paths and platform metadata private to the video process. Use the same
// size + quick identity + stamp as FilmCraft. A missing or changed original
// must not silently acquire the notes left on a previous read. No media I/O
// during playback. Revalidate metadata once per item on a conform/status call.
fn revision(project: &Project, item: filmcraft_project::ItemId) -> Option<String> {
    let media = project.item(item)?.as_media()?;
    if media.offline || media.proxy.is_some() {
        return None;
    }
    let record = media.original()?;
    let stamp = record.stamp?;
    let identity = record.identity?;
    let filmcraft_project::MediaRef::File { path } = &media.media else {
        return None;
    };
    let path = Path::new(path);
    if !path.is_absolute() || path.canonicalize().ok()? != Path::new(&record.file) {
        return None;
    }
    let meta = path.metadata().ok()?;
    if !meta.is_file()
        || meta.len() != identity.size
        || stamp != filmcraft_project::FileStamp::new(meta.len(), meta.modified().ok()?)
    {
        return None;
    }
    let mut revision = blake3::Hasher::new();
    revision.update(&identity.size.to_le_bytes());
    revision.update(&identity.fingerprint.to_le_bytes());
    revision.update(&stamp.modified.to_le_bytes());
    Some(revision.finalize().to_hex().to_string())
}
/// Validate the same sequence before publishing the linked map or exporting
/// its picture. Only the map has a host sample rate. An estimated media end
/// can fall within the last program frame, so keep the edit's own duration.
fn linked_end(session: &Session, rate: Option<u64>) -> Result<(Tick, Timebase)> {
    let q = sequence(session)?;
    let end = check(q)?;
    let units = Timebase::new(q)?;
    for track in q.all_tracks() {
        for c in &track.items {
            if let Some(r) = rate
                && units.sample(c.start, r)? >= units.sample(c.end(), r)?
            {
                return Err("Длительность фрагмента меньше одного отсчёта".into());
            }
            let (_, media, _) = session
                .project
                .resolve_media(c.item)
                .ok_or("Нет исходного клипа")?;
            let duration = media.duration();
            if !(Tick(1)..=Tick::MAX).contains(&duration) {
                return Err("Длительность исходного клипа вне диапазона".into());
            }
            // PCM is padded to the last program frame. A rounded offset
            // can be slightly later than the nominal end of a VFR file.
            let source_end = if track.kind == TrackKind::Audio {
                let fps = q.settings.frame_rate;
                fps.tick_of(fps.frame_at(duration - Tick(1)) + 1)
            } else {
                duration
            };
            if c.source_in >= source_end {
                return Err("Начало фрагмента вне исходного клипа".into());
            }
            if track.kind == TrackKind::Video {
                let v = media
                    .info
                    .video
                    .as_ref()
                    .ok_or("Нет исходной видеодорожки")?;
                filmcraft_project::validate_frame_size(v.width, v.height)?;
                if v.frame_rate.num <= 0 || v.frame_rate.den <= 0 {
                    return Err("Некорректная частота исходного видео".into());
                }
            } else {
                // The linked PCM importer always reads the primary audio stream.
                let a = media
                    .info
                    .audio_streams
                    .first()
                    .ok_or("Нет исходной аудиодорожки")?;
                if c.audio_stream != 0 || a.sample_rate == 0 || a.channels == 0 {
                    return Err("Проверьте параметры исходной аудиодорожки".into());
                }
            }
        }
    }
    Ok((end, units))
}
pub(super) fn picture_end(session: &Session) -> Result<(i64, i64)> {
    let (end, units) = linked_end(session, None)?;
    Ok((end.0, units.ticks(end)?))
}
fn caption_rows(q: &Sequence, units: Timebase) -> Result<Vec<Value>> {
    if q.caption_tracks
        .iter()
        .map(|t| t.captions.len())
        .sum::<usize>()
        > daw_cues::MAX_CUES
    {
        return Err("Слишком много реплик".into());
    }
    // Older projects can also have pre-roll captions before time zero.
    let ms = |t: Tick| {
        if t < Tick::ZERO {
            Ok(sample(t, 1000))
        } else {
            units.sample(t, 1000)
        }
    };
    let mut rows: Vec<(&Caption, i64, i64)> = Vec::new();
    for tr in &q.caption_tracks {
        let lane = rows.len();
        for c in &tr.captions {
            let mut start = ms(c.start)?;
            let mut end = ms(c.end())?;
            // Cutting on a fractional millisecond may round a positive
            // fragment to nothing. Use the millisecond containing its
            // midpoint, without changing the saved tick boundaries.
            if start == end && c.duration > Tick::ZERO {
                let mid = c.start + Tick(c.duration.0 / 2);
                start = mid.0.div_euclid(TICKS_PER_SECOND / 1000);
                end = start + 1;
            }
            // Two touching fragments can now share a millisecond. Avoid
            // duplicating that line while the pieces are still together.
            if let Some((prev, _, until)) = rows[lane..].last_mut()
                && prev.end() == c.start
                && start < *until
                && prev.speaker == c.speaker
                && prev.text == c.text
            {
                *until = (*until).max(end);
            } else {
                rows.push((c, start, end));
            }
        }
    }
    rows.sort_by_key(|(c, ..)| c.start);
    Ok(rows
        .into_iter()
        .map(|(c, start, end)| {
            json!({
                "start_ms":start, "end_ms":end,
                "actor":c.speaker.as_deref().unwrap_or_default(), "text":c.text
            })
        })
        .collect())
}

fn summary(session: &Session, rate: u64) -> Result<Value> {
    let q = sequence(session)?;
    let (end, units) = linked_end(session, Some(rate))?;
    let records = |tracks: &[filmcraft_project::Track]| -> Result<Vec<Value>> {
        let mut rows = Vec::new();
        for (lane, track) in tracks.iter().enumerate() {
            for c in &track.items {
                let start = units.ticks(c.start)?;
                rows.push(json!({
                    "lane":lane, "id":c.id.0, "source":c.item.0, "name":c.name,
                    "start":units.sample(c.start, rate)?, "end":units.sample(c.end(), rate)?,
                    "offset":units.sample(c.source_in, rate)?, "ticks":start,
                    "duration_ticks":units.ticks(c.end())? - start,
                    "in_ticks":units.ticks(c.source_in)?
                }));
            }
        }
        Ok(rows)
    };
    let mut video = records(&q.video_tracks)?;
    let mut revisions = BTreeMap::new();
    let mut originals = BTreeMap::new();
    let track = &q.video_tracks[0]; // checked above, the single V1 video lane
    let size = &q.settings;
    for (row, clip) in video
        .iter_mut()
        .zip(q.video_tracks.iter().flat_map(|t| &t.items))
    {
        let version = revisions
            .entry(clip.item.0)
            .or_insert_with(|| revision(&session.project, clip.item));
        row["media_revision"] = json!(version);
        // A rectangle in program space only transfers to another plain cut
        // with the same canvas. Never guess a crop, retime or camera angle.
        let baseline = originals.entry(clip.item.0).or_insert_with(|| {
            let source = session.project.source_size(clip.item)?;
            let mut effects = filmcraft_project::effect::intrinsic_video();
            // The new Motion template contains unresolved NaN anchor points.
            // Compare against a placed clip with the actual frame and source.
            for effect in &mut effects {
                filmcraft_project::resolve_auto_points(effect, (size.width, size.height), source);
            }
            Some(effects)
        });
        if version.is_some()
            && track.enabled
            && !track.muted
            && track.effects.is_empty()
            && clip.enabled
            && baseline.as_ref() == Some(&clip.effects)
            && clip.field_options.is_none()
            && clip.multicam.is_none()
            && clip.graphic.is_none()
            && session
                .project
                .item(clip.item)
                .and_then(|i| i.as_media())
                .is_some_and(|m| m.interpret == Default::default())
        {
            row["framing"] = json!([
                size.width,
                size.height,
                size.par.0,
                size.par.1,
                u32::from(clip.scale_to_frame)
            ]);
        }
    }
    let rows = caption_rows(q, units)?;
    Ok(
        json!({"rate":rate,"fps":q.settings.frame_rate.as_f64(),"end":units.sample(end,rate)?,"ticks_per_second":units.scale,"frame_ticks":units.period,
              "video":video,"audio":records(&q.audio_tracks)?,"captions":rows}),
    )
}
type Span = (Tick, Tick);
// Before the edit, validated picture spans are ordered and half-open.
fn span_at(parts: &[Span], t: Tick) -> Option<usize> {
    let i = parts.partition_point(|&(_, end)| end <= t);
    let &(start, _) = parts.get(i)?;
    (start <= t).then_some(i)
}

/// Index of the first item that can intersect the next source span. Advance
/// once along each sorted lane, retaining a clip or cue that crosses a cut.
/// A neighbour swap makes one backward jump, confined to the visited prefix.
fn cut_search<T>(source: &[T], mut end: impl FnMut(&T) -> Tick) -> impl FnMut(Tick) -> usize {
    let mut first = 0;
    let mut previous = Tick::MIN;
    move |at| {
        if at < previous {
            first = source[..first].partition_point(|c| end(c) <= at);
        } else {
            while first < source.len() && end(&source[first]) <= at {
                first += 1;
            }
        }
        previous = at;
        first
    }
}

fn spans(q: &Sequence, p: &Value, end: Tick) -> Result<Vec<Span>> {
    let t = clock(q, p)?;
    if t < Tick::ZERO || t >= end {
        return Err("Указатель за пределами видео".into());
    }
    let mut parts: Vec<_> = q.video_tracks[0]
        .items
        .iter()
        .map(|c| (c.start, c.end()))
        .collect();
    let i = span_at(&parts, t).ok_or("Нет клипа")?;
    let (a, b) = parts[i];
    match p["edit"].as_str().ok_or("edit")? {
        "split" | "in" | "out" => {
            let at = q.settings.frame_rate.snap_nearest(t);
            if !(a < at && at < b) {
                return Err("Поставьте курсор внутри клипа, хотя бы в кадре от края".into());
            }
            if p["edit"] == "in" {
                parts[i].0 = at
            } else {
                parts[i].1 = at;
                if p["edit"] == "split" {
                    parts.insert(i + 1, (at, b))
                }
            }
        }
        "left" if i > 0 => parts.swap(i - 1, i),
        "right" if i + 1 < parts.len() => parts.swap(i, i + 1),
        "remove" if parts.len() > 1 => {
            parts.remove(i);
        }
        _ => return Err("Нет соседнего клипа или это последний фрагмент".into()),
    }
    if parts.len() > MAX_CUTS {
        return Err(format!("Предел в {MAX_CUTS} фрагментов"));
    }
    Ok(parts)
}
fn conform(s: &mut Session, p: &Value, rate: u64) -> Result<()> {
    let (end, units) = linked_end(s, Some(rate))?;
    let parts = spans(sequence(s)?, p, end)?;
    let id = s.state.active_sequence.ok_or("Нет секвенции")?;
    let project = Arc::make_mut(&mut s.project);
    let mut q = project.sequence(id).ok_or("Нет секвенции")?.clone();
    let mut links = BTreeMap::new();
    let mut sound = pcm::Pcm::new(&q, units, rate)?;
    for tr in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        sound.start_lane();
        let old = std::mem::take(&mut tr.items);
        let mut from = cut_search(&old, |c| c.end());
        let mut dest = Tick::ZERO;
        for &(a, b) in &parts {
            for c in old[from(a)..].iter().take_while(|c| c.start < b) {
                let lo = c.start.max(a);
                let mut piece = c.clone();
                piece.start = units.rebase(lo, a, dest);
                piece.source_in = units.rebase(lo, c.start, c.source_in);
                piece.duration = units.rebase(c.end().min(b), a, dest) - piece.start;
                if lo != c.start {
                    piece.id = ClipId(project.alloc_id());
                    piece.link = c
                        .link
                        .map(|k| *links.entry((k, a)).or_insert_with(|| project.alloc_id()));
                }
                if tr.kind == TrackKind::Audio {
                    sound.place(c, lo, &mut piece)?;
                }
                tr.items.push(piece);
            }
            dest = units.rebase(b, a, dest);
        }
    }
    for tr in &mut q.caption_tracks {
        let old = std::mem::take(&mut tr.captions);
        let mut from = cut_search(&old, |c| c.end());
        let mut dest = Tick::ZERO;
        for &(a, b) in &parts {
            for c in old[from(a)..].iter().take_while(|c| c.start < b) {
                let lo = c.start.max(a);
                let mut piece = c.clone();
                piece.start = units.rebase_cue(lo, a, dest);
                piece.duration = units.rebase_cue(c.end().min(b), a, dest) - piece.start;
                if lo != c.start {
                    piece.id = ClipId(project.alloc_id())
                }
                tr.captions.push(piece);
            }
            dest = units.rebase(b, a, dest);
        }
    }
    // Cuts::edit validates the result in summary before publishing.
    *project.sequence_mut(id).ok_or("Нет секвенции")? = q;
    Ok(())
}
fn captions(s: &mut Session, rows: &Value, start: Tick) -> Result<()> {
    if rows.is_null() {
        return Ok(());
    }
    let end = check(sequence(s)?)?;
    let id = s.state.active_sequence.ok_or("Нет секвенции")?;
    let project = Arc::make_mut(&mut s.project);
    let mut tracks = std::mem::take(
        &mut project
            .sequence_mut(id)
            .ok_or("Нет секвенции")?
            .caption_tracks,
    );
    let ms = |v: &Value| {
        v.as_i64()
            .filter(|n| *n >= 0)
            .and_then(|n| n.checked_mul(TICKS_PER_SECOND / 1000))
            .and_then(|v| v.checked_add(start.0))
            .map(Tick)
            .ok_or("Граница субтитров")
    };
    for r in rows.as_array().ok_or("captions")? {
        let a = ms(&r["start_ms"])?;
        let b = ms(&r["end_ms"])?.min(end);
        if a >= b {
            continue;
        }
        let lane = tracks
            .iter()
            .position(|t| t.captions.last().is_none_or(|c| c.end() <= a))
            .unwrap_or(tracks.len());
        if lane == tracks.len() {
            if lane >= 64 {
                return Err("Слишком много одновременных реплик".into());
            }
            let mut tr = CaptionTrack::new(
                TrackId(project.alloc_id()),
                format!("DAW Lab {}", lane + 1),
                Default::default(),
            );
            tr.enabled = false; // the DAW overlays dialogue; do not burn into exports
            tr.language.clear();
            tracks.push(tr);
        }
        tracks[lane].captions.push(Caption {
            id: ClipId(project.alloc_id()),
            start: a,
            duration: b - a,
            text: r["text"].as_str().ok_or("text")?.into(),
            speaker: r["actor"]
                .as_str()
                .filter(|x| !x.is_empty())
                .map(String::from),
            cue_id: None,
            settings: String::new(),
        });
    }
    project
        .sequence_mut(id)
        .ok_or("Нет секвенции")?
        .caption_tracks = tracks;
    Ok(())
}
// FilmCraft places a new item by rounding its duration to the nearest
// program frame. A short last VFR picture may start exactly at that
// (exclusive) end. Cover all program frame starts below the media end,
// using the same half-open interval as picture export. Only do this on
// import, never when reopening a trimmed project or reading its status.
pub(super) fn include_last_frame(s: &mut Session, item: u64) -> Result<()> {
    let q = sequence(s)?;
    let Some(clip) = q.video_tracks.first().and_then(|t| t.items.last()) else {
        return Ok(());
    };
    if clip.item.0 != item || clip.source_in != Tick::ZERO {
        return Ok(());
    }
    let Some(media) = s.project.item(clip.item).and_then(|i| i.as_media()) else {
        return Ok(());
    };
    if media.mark_out.is_some() || media.duration() <= Tick::ZERO {
        return Ok(());
    }
    let rate = q.settings.frame_rate;
    if media.duration() > Tick::MAX {
        return Err("Длительность видео вне диапазона".into());
    }
    // Count relative frames before converting the absolute end to ticks.
    // Two rounded tick addresses need not add up on non-integral grids.
    let frames = rate.frame_at(media.duration() - Tick(1)) + 1;
    let end = rate.tick_of(rate.frame_at(clip.start) + frames);
    if end > Tick::MAX {
        return Err("Длительность видео вне диапазона".into());
    }
    // Placement can also overshoot by one tick when adding the source
    // duration to a rounded start. That tick would repeat the last frame.
    if end == clip.end() || clip.end() > end + Tick(1) {
        return Ok(());
    }
    let start = clip.start;
    let id = s.state.active_sequence.ok_or("Нет секвенции")?;
    let q = Arc::make_mut(&mut s.project)
        .sequence_mut(id)
        .ok_or("Нет секвенции")?;
    for track in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        if let Some(c) = track.items.last_mut()
            && c.item.0 == item
            && c.start == start
        {
            c.duration = end - start;
        }
    }
    Ok(())
}
fn init(s: &mut Session, p: &Value) -> Result<()> {
    captions(s, &p["captions"], Tick::ZERO)?;
    if !p["append"].is_null() {
        let paths = p["append"].as_array().ok_or("append")?;
        // The first input is already open (desktop --append-video).
        if paths.len() >= MAX_SOURCES {
            return Err(format!("Предел в {MAX_SOURCES} исходных ролика"));
        }
        for file in paths {
            let at = check(sequence(s)?)?;
            let path = std::fs::canonicalize(file["path"].as_str().ok_or("path")?)
                .map_err(|e| e.to_string())?;
            let r = exec(s, "file.import", json!({"paths":[path]}))?;
            let item = r["items"][0]
                .as_u64()
                .ok_or_else(|| format!("Импорт: {r}"))?;
            exec(
                s,
                "timeline.place",
                json!({"item":item,"time":at.0,"audio":true,"video":true,"insert":false}),
            )?;
            include_last_frame(s, item)?;
            if check(sequence(s)?)? <= at {
                return Err("Нет нового видеоклипа".into());
            }
            captions(s, &file["captions"], at)?;
        }
    }
    Ok(())
}
impl Cuts {
    pub fn edit(&mut self, src: &mut Session, p: &Value) -> Result<Value> {
        let edit = p["edit"].as_str().ok_or("edit")?;
        let rate = p["rate"]
            .as_u64()
            .filter(|n| (1..=768000).contains(n))
            .ok_or("rate")?;
        let mut s = Session::new(src.services.clone());
        s.state.active_sequence = src.state.active_sequence;
        s.project = match edit {
            "undo" => self.past.back().ok_or("Нет видеоправок для отмены")?,
            "redo" => self.future.last().ok_or("Нет видеоправок для повтора")?,
            _ => &src.project,
        }
        .clone();
        s.media.add_stored(&s.project, src.path.as_deref());
        match edit {
            "init" => init(&mut s, p)?,
            "undo" | "redo" | "status" => (),
            _ => conform(&mut s, p, rate)?,
        }
        let mut result = summary(&s, rate)?;
        if edit != "status" {
            if p.get("path").is_some() {
                let path = destination(p)?;
                exec(&mut s, "file.saveCopy", json!({"path":path}))?;
                let read = open(path)?;
                if summary(&read, rate)? != result {
                    return Err("Не совпали данные после открытия монтажа".into());
                }
            }
            match edit {
                "init" => {
                    self.past.clear();
                    self.future.clear();
                }
                "undo" => {
                    self.past.pop_back();
                    self.future.push(src.project.clone());
                }
                _ => {
                    if edit == "redo" {
                        self.future.pop();
                    } else {
                        self.future.clear();
                    }
                    if self.past.len() == HISTORY {
                        self.past.pop_front();
                    }
                    self.past.push_back(src.project.clone());
                }
            }
            *src = s;
        }
        result["undo"] = json!(self.past.len());
        result["redo"] = json!(self.future.len());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod grid;
    mod lookup;
    mod recut;
    mod validation;
    fn example() -> Session {
        open(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/grid.mp4"
        ))
        .unwrap()
    }
    #[test]
    fn checked_revision_requires_the_same_original() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("input.mp4");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/grid.mp4"),
            &file,
        )
        .unwrap();
        let session = open(file.to_str().unwrap()).unwrap();
        let key = |s: &Session| summary(s, 48000).unwrap()["video"][0]["media_revision"].clone();
        let first = key(&session);
        assert!(summary(&session, 48000).unwrap()["video"][0]["framing"].is_array());
        assert_eq!(first.as_str().unwrap().len(), 64);
        assert_eq!(key(&open(file.to_str().unwrap()).unwrap()), first);
        std::fs::write(&file, b"another version").unwrap();
        assert_eq!(key(&session), Value::Null);
    }

    #[test]
    fn exact_audio_edge_under_fractional_frame_rate() {
        // 44100 / (24000/1001) has a fractional number of samples per frame.
        let s = example();
        let q = sequence(&s).unwrap();
        for i in 1..96 {
            let target = q.settings.frame_rate.tick_of(i);
            let audio = sample(target, 44100);
            let tick = |n| clock(q, &json!({"rate":44100,"frame":n})).unwrap();
            assert_eq!(tick(audio), target);
            assert!(tick(audio - 1) < target);
            assert!(tick(audio + 1) > target);
        }
    }
    #[test]
    fn two_overlap_lanes_follow_the_same_spans_and_survive_reopen() {
        let mut s = example();
        let mut cuts = Cuts::default();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("joined.fcproj");
        let mut send = |edit: &str, frame: u64, extra: Value| {
            let mut p = json!({"edit":edit,"frame":frame,"rate":48000});
            p.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            cuts.edit(&mut s, &p)
        };
        let original = send(
            "init",
            0,
            json!({"captions":[
                {"actor":"А","text":"А1","start_ms":0,"end_ms":2000},
                {"actor":"Б","text":"Б1","start_ms":900,"end_ms":1400}
            ]}),
        )
        .unwrap();
        let split = send("split", 48048, json!({})).unwrap();
        assert_eq!(split["captions"].as_array().unwrap().len(), 4);
        assert!(send("split", 48048, json!({})).is_err());
        let moved = send("left", 48048, json!({"path":path})).unwrap();
        assert_eq!(moved["video"][0]["offset"], 48048);
        assert_eq!(moved["audio"][0]["offset"], 48048);
        assert_eq!(moved["captions"][1]["actor"], "Б");
        assert_eq!(moved["captions"][1]["end_ms"], 399);
        assert_eq!(moved["captions"][3]["end_ms"], 4004);
        assert!(send("in", 24000, json!({"path":path})).is_err());
        assert_eq!(send("undo", 0, json!({})).unwrap()["video"], split["video"]);
        assert_eq!(
            send("undo", 0, json!({})).unwrap()["captions"],
            original["captions"]
        );
        assert_eq!(send("redo", 0, json!({})).unwrap()["audio"], split["audio"]);
        let saved = open(path.to_str().unwrap()).unwrap();
        let read = summary(&saved, 48000).unwrap();
        assert_eq!(read["captions"], moved["captions"]);
        assert_eq!(read["audio"], moved["audio"]);
        assert_eq!(read["video"], moved["video"]);
    }

    #[test]
    fn new_media_keeps_the_last_started_frame_on_the_program_grid() {
        let mut s = example();
        let id = s.state.active_sequence.unwrap();
        let item = sequence(&s).unwrap().video_tracks[0].items[0].item;
        let rate = filmcraft_time::FrameRate::FPS_29_97;
        let edge = rate.tick_of(6);
        for extra in [Tick::ZERO, Tick(1), rate.frame_duration().mul_ratio(1, 4)] {
            // Simulate FilmCraft placing the full source at the nearest
            // frame. Only a strictly positive tail needs a seventh frame.
            let p = Arc::make_mut(&mut s.project);
            p.item_mut(item)
                .unwrap()
                .as_media_mut()
                .unwrap()
                .info
                .duration = edge + extra;
            let q = p.sequence_mut(id).unwrap();
            q.settings.frame_rate = rate;
            for track in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
                track.items[0].duration = edge;
            }
            include_last_frame(&mut s, item.0).unwrap();
            let q = sequence(&s).unwrap();
            let expected = if extra == Tick::ZERO {
                edge
            } else {
                rate.tick_of(7)
            };
            assert_eq!(check(q).unwrap(), expected);
            assert_eq!(q.audio_tracks[0].end(), expected);
        }
    }

    #[test]
    fn splitting_appended_audio_preserves_every_pcm_sample() {
        let temp = tempfile::tempdir().unwrap();
        let other = temp.path().join("second.mp4");
        let saved = temp.path().join("cut.fcproj");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/grid.mp4"),
            &other,
        )
        .unwrap();
        let mut s = example();
        let mut cuts = Cuts::default();
        let original = cuts
            .edit(
                &mut s,
                &json!({"edit":"init","rate":44100,"append":[{"path":other}]}),
            )
            .unwrap();
        // 24000/1001 fps. Frame 96 starts at 176576.4 samples, frame 97
        // at 178415.7375. Their rounded addresses are 1840 samples apart
        // even though rounding just one frame gives 1839.
        let edge = 178416;
        let split = cuts
            .edit(
                &mut s,
                &json!({"edit":"split","rate":44100,"frame":edge,"path":saved}),
            )
            .unwrap();
        assert_eq!(split["audio"][1]["start"], 176576);
        assert_eq!(split["audio"][1]["end"], edge);
        assert_eq!(split["audio"][2]["start"], edge);
        assert_eq!(split["audio"][2]["offset"], 1840);
        assert_eq!(split["video"][2]["in_ticks"], split["frame_ticks"]);
        // Render a synthetic ramp of source sample indices using the same
        // start, end and offset the host receives for each linked region.
        fn pcm(data: &Value) -> impl Iterator<Item = i64> + '_ {
            data["audio"]
                .as_array()
                .unwrap()
                .iter()
                .skip(1)
                .flat_map(|c| {
                    let first = c["offset"].as_i64().unwrap();
                    let len = c["end"].as_i64().unwrap() - c["start"].as_i64().unwrap();
                    first..first + len
                })
        }
        assert!(pcm(&split).eq(pcm(&original)));
        let reopened = open(saved.to_str().unwrap()).unwrap();
        assert_eq!(summary(&reopened, 44100).unwrap()["audio"], split["audio"]);
        for (edit, data) in [("undo", &original), ("redo", &split)] {
            let result = cuts
                .edit(&mut s, &json!({"edit":edit,"rate":44100}))
                .unwrap();
            assert_eq!(result["audio"], data["audio"]);
        }
    }
}
