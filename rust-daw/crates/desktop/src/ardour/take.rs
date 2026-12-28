// SPDX-License-Identifier: GPL-3.0-or-later
//! Native take import is a separate, opt-in action for trusted closed sessions.
//! Original and WAV survive even if the native engine exits part way through.
use super::{Audio, Session};
use daw_control::engine::{AudioRegion, Engine, copy_session};
use daw_lab_audio::media::Result;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

pub mod bwf;
pub enum Input {
    File(PathBuf),
    Mic { guide: Option<i32>, bwf: bool },
}
impl Input {
    pub fn bwf(&self) -> bool {
        matches!(self, Self::Mic { bwf: true, .. })
    }
}
pub enum Imported {
    Session(Box<Added>),
    Wav(PathBuf),
}
pub struct Added {
    pub session: Session,
    pub audio: Arc<Audio>,
    pub index: usize,
}

pub fn host() -> Result<PathBuf> {
    let program = std::env::current_exe()?
        .parent()
        .and_then(|p| p.parent())
        .ok_or(crate::tr("Нет папки GPUI"))?
        .join("host/dawlab-engine");
    if !program.is_file() {
        return Err(crate::tr("Нет GPUI/host/dawlab-engine").into());
    }
    Ok(program)
}

pub(super) fn check(snapshot: &Session, actual: &[AudioRegion]) -> Result<()> {
    let by_id: HashMap<_, _> = actual.iter().map(|r| (&r.id, r)).collect();
    if actual.len() != snapshot.regions.len() || by_id.len() != actual.len() {
        return Err(crate::tr("Различается число регионов GPUI и Ardour").into());
    }
    for t in &snapshot.tracks {
        for i in t.regions.clone() {
            let r = &snapshot.regions[i];
            let native = by_id
                .get(&r.id)
                .ok_or(crate::tr("Различаются ID регионов GPUI и Ardour"))?;
            if native.track_id != t.id
                || native.start != snapshot.start(r) as i64
                || native.length != r.frames as i64
                || native.offset != r.offset as i64
                || native.muted != r.state.muted
                || (native.gain - r.state.gain).abs() > 1e-6
            {
                return Err(crate::i18n::message(
                    "Различаются параметры региона {}",
                    &[format_args!("{}", r.id)],
                )
                .into());
            }
        }
    }
    Ok(())
}

fn stage(wav: &Path, staged: &Path, trim: usize) -> Result<()> {
    let mut dst = fs::File::create_new(staged)?;
    if trim == 0 {
        io::copy(&mut fs::File::open(wav)?, &mut dst)?;
    } else {
        // Only our own raw mono Float32 recordings may be time-aligned.
        let mut src = hound::WavReader::open(wav)?;
        let spec = src.spec();
        let length = src.duration() as usize;
        if spec.channels != 1
            || spec.sample_format != hound::SampleFormat::Float
            || spec.bits_per_sample != 32
            || trim >= length
        {
            return Err(crate::tr("Невозможно выровнять входной WAV").into());
        }
        src.seek(trim.try_into()?)?;
        let mut buffer = io::BufWriter::new(&mut dst);
        let mut target = hound::WavWriter::new(&mut buffer, spec)?;
        for v in src.samples::<f32>() {
            target.write_sample(v?)?;
        }
        if target.duration() as usize != length - trim {
            return Err(crate::tr("Обрыв входного WAV").into());
        }
        target.finalize()?;
        io::Write::flush(&mut buffer)?;
    }
    dst.sync_all()?;
    Ok(())
}

pub fn append(s: Session, at: u64, wav: &Path, out: &Path, program: &Path) -> Result<Added> {
    append_aligned(s, at, wav, out, program, 0)
}

pub fn append_aligned(
    s: Session,
    at: u64,
    wav: &Path,
    out: &Path,
    program: &Path,
    trim: usize,
) -> Result<Added> {
    if s.recovery {
        return Err(crate::tr("Есть данные восстановления. Сначала разберите их в Ardour").into());
    }
    if !wav.symlink_metadata()?.is_file() || wav.metadata()?.len() > 256 * 1024 * 1024 {
        return Err(crate::tr("Нужен локальный WAV без ссылок до 256 МиБ").into());
    }
    let out = out.canonicalize()?;
    if out.starts_with(s.file.parent().unwrap()) {
        return Err(crate::tr("Папка экспорта внутри сессии").into());
    }
    let work = tempfile::Builder::new()
        .prefix("native-")
        .tempdir_in(&out)?;
    let snapshot = copy_session(&s.file, work.path())?;
    if !s.same_file(&snapshot)? {
        return Err(crate::tr("Исходный снимок изменён").into());
    }
    if s.dirty() {
        fs::write(&snapshot, s.patched())?
    }
    let staged = snapshot.with_file_name("DAWLab-Take.wav");
    stage(wav, &staged, trim)?;
    let source = hound::WavReader::open(&staged)?;
    let frames = u64::from(source.duration());
    if source.spec().sample_rate != s.rate
        || !(1..=2).contains(&source.spec().channels)
        || frames == 0
        || frames > 180 * u64::from(s.rate)
    {
        return Err(crate::tr("Нужен WAV с частотой проекта, 1–2 канала, до 180 секунд").into());
    }
    drop(source);
    let mut engine = Engine::open_for_import(program, &snapshot)?;
    let before = engine.snapshot()?;
    if at > before.session.end.max(0) as u64 {
        return Err(crate::tr("Позиция после конца сессии").into());
    }
    let original = engine.regions(&before.version)?;
    check(&s, &original)?;
    engine.seek(&before.version, at.try_into()?)?;
    let changed = engine.append_take(&before.version)?;
    let end = at
        .checked_add(frames)
        .ok_or(crate::tr("Переполнение позиции дубля"))?;
    if changed.session.start != before.session.start
        || changed.session.end < before.session.end
        || changed.session.end < i64::try_from(end)?
        || (end <= before.session.end as u64 && changed.session.end != before.session.end)
    {
        return Err(crate::tr("Неверные границы сессии после импорта").into());
    }
    let edited = engine.regions(&changed.version)?;
    let ids: HashMap<_, _> = edited.iter().map(|r| (&r.id, r)).collect();
    if changed.session.tracks.len() != before.session.tracks.len() + 1
        || edited.len() != original.len() + 1
        || original.iter().any(|r| ids.get(&r.id).copied() != Some(r))
    {
        return Err(crate::tr("Старые регионы изменились при импорте").into());
    }
    let new = edited
        .iter()
        .find(|r| !before.session.tracks.iter().any(|t| t.id == r.track_id))
        .ok_or(crate::tr("Не найден новый дубль"))?;
    if new.start != at as i64 || new.length != frames as i64 || new.offset != 0 {
        return Err(crate::tr("Не совпадают границы дубля").into());
    }
    engine.save(&changed.version)?;
    engine.close()?;
    // Only the file we just created in this private staging folder.
    fs::remove_file(staged)?;
    let session = Session::open(&snapshot)?;
    let mut reopened = Engine::open_for_import(program, &snapshot)?;
    let loaded = reopened.snapshot()?;
    if loaded.session.start != changed.session.start || loaded.session.end != changed.session.end {
        return Err(crate::tr("При повторном открытии изменились границы сессии").into());
    }
    let observed = reopened.regions(&loaded.version)?;
    check(&session, &observed)?;
    if observed.len() != edited.len() || observed.iter().any(|r| ids.get(&r.id).copied() != Some(r))
    {
        return Err(crate::tr("Повторное открытие изменило монтаж").into());
    }
    reopened.close()?;
    let index = session
        .regions
        .iter()
        .position(|r| r.id == new.id)
        .ok_or(crate::tr("Дубль не сохранился"))?;
    let audio = Arc::new(Audio::load(&session));
    if audio.clips[index].is_none() {
        return Err(crate::tr("Не удалось прочитать PCM дубля").into());
    }
    let _ = work.keep();
    Ok(Added {
        session,
        audio,
        index,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skip_raw_preroll_only_in_staging_and_keep_last_sample() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("input.wav");
        let out = dir.path().join("staged.wav");
        let mut writer = hound::WavWriter::create(
            &src,
            hound::WavSpec {
                sample_rate: 48000,
                channels: 1,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        for v in [0.8f32, -0.3, 0., 0.13, -0.92] {
            writer.write_sample(v).unwrap();
        }
        writer.finalize().unwrap();
        let before = fs::read(&src).unwrap();
        stage(&src, &out, 2).unwrap();
        let mut wav = hound::WavReader::open(&out).unwrap();
        assert_eq!(wav.duration(), 3);
        assert_eq!(
            wav.samples::<f32>()
                .collect::<hound::Result<Vec<_>>>()
                .unwrap(),
            vec![0., 0.13, -0.92]
        );
        assert!(stage(&src, &dir.path().join("empty.wav"), 5).is_err());
        assert!(stage(&src, &out, 1).is_err());
        assert_eq!(fs::read(&src).unwrap(), before);
    }
}
