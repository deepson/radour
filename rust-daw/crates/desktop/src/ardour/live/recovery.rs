// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs only after the native host exits. Never touch the input recording,
//! session snapshot, Ardour pending state or record log during salvage.
use super::{DawResult, Path, PathBuf, Value, take};
use std::fs;
mod manual;
pub(crate) use manual::extract;

pub(super) const JOURNAL: &str = ".dawlab-recording.json";

pub(super) fn salvage(file: &Path) -> DawResult<Option<PathBuf>> {
    let dir = file.parent().ok_or("Нет папки сессии")?;
    let journal = dir.join(JOURNAL);
    if !journal.try_exists()? {
        return Ok(None);
    }
    let metadata = journal.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > 32768 {
        return Err("Проверьте журнал записи".into());
    }
    let info: Value = serde_json::from_slice(&fs::read(&journal)?)?;
    let folder = tempfile::Builder::new()
        .prefix("recovered-")
        .tempdir_in(dir)?;
    let mut sources = std::collections::HashSet::new();
    let saved = if let Some(batch) = info.get("captures") {
        let rows = batch
            .as_array()
            .filter(|v| (2..=9).contains(&v.len()))
            .ok_or("Проверьте журнал группового дубля")?;
        let mut tracks = std::collections::HashSet::new();
        for (i, lane) in rows.iter().enumerate() {
            let id = lane["track"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("Нет дорожки в журнале")?;
            if !tracks.insert(id)
                || lane["rate"] != rows[0]["rate"]
                || lane["start"] != rows[0]["start"]
            {
                return Err("Не совпадают данные группового дубля".into());
            }
            let dest = folder.path().join(format!("{:02}", i + 1));
            fs::create_dir(&dest)?;
            recover_lane(dir, lane, &dest, &mut sources)?;
        }
        folder.path().to_owned()
    } else {
        recover_lane(dir, &info, folder.path(), &mut sources)?
    };
    fs::rename(journal, folder.keep().join("capture.json"))?;
    Ok(Some(saved))
}
fn channels(info: &Value) -> DawResult<&[Value]> {
    let midi = info["midi"] == true;
    let paths = match info.get("paths") {
        Some(Value::Array(paths))
            if (1..=if midi { 1 } else { 8 }).contains(&paths.len())
                && paths[0] == info["path"] =>
        {
            paths.as_slice()
        }
        None => std::slice::from_ref(&info["path"]),
        _ => return Err("Проверьте перечень каналов в журнале записи".into()),
    };
    Ok(paths)
}
fn recover_lane(
    dir: &Path,
    info: &Value,
    dest: &Path,
    sources: &mut std::collections::HashSet<PathBuf>,
) -> DawResult<PathBuf> {
    let midi = info["midi"] == true;
    let paths = channels(info)?;
    let mut files = Vec::new();
    for entry in paths {
        let path = Path::new(entry.as_str().ok_or("Нет имени входного дубля")?);
        let src = dir.join(path);
        let folder_name = if midi { "midifiles" } else { "audiofiles" };
        if path.components().count() != 4
            || !path.starts_with("interchange")
            || path
                .parent()
                .and_then(Path::file_name)
                .is_none_or(|n| n != folder_name)
            || !path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            || src.canonicalize()? != src
            || !src.is_file()
            || !sources.insert(src.clone())
        {
            return Err("Проверьте путь к источнику в журнале записи".into());
        }

        files.push(src)
    }
    let src = &files[0];
    let at = info["start"].as_u64().ok_or("Нет позиции записи")?;
    let trim = usize::try_from(info["residual"].as_u64().ok_or("Нет поправки")?)?;
    let rate = u32::try_from(info["rate"].as_u64().ok_or("Нет частоты записи")?)?;
    if midi {
        // A running SMF writer can leave an incomplete chunk or no MIDI file
        // at all. Never replace the original or silently accept a partial SMF.
        if trim != 0
            || rate == 0
            || src.metadata()?.len() > 64 * 1024 * 1024
            || src.extension().is_none_or(|x| x != "mid")
        {
            return Err("Проверьте журнал незавершённой записи MIDI".into());
        }
        let bytes = fs::read(src)?;
        let smf = daw_lab_core::midi::PianoRoll::read(&bytes).map_err(|_| {
            format!(
                "Незавершённый MIDI-файл оставлен без изменений в {}",
                src.display()
            )
        })?;
        let mut musical = false;
        smf.visit_events(|_, _, data| {
            musical |= data.first().is_some_and(|s| (0x80..0xf0).contains(s));
        });
        if !musical {
            return Err(
                "В незавершённом дубле нет MIDI-событий. Исходник и журнал сохранены".into(),
            );
        }
        let saved = dest.join("capture.mid");
        let mut archive = fs::File::create_new(&saved)?;
        std::io::Write::write_all(&mut archive, &bytes)?;
        archive.sync_all()?;
        if fs::read(&saved)? != bytes {
            return Err("Не удалось проверить сохранённый MIDI-дубль".into());
        }
        return Ok(saved);
    }
    let raw = crate::ardour::pcm::Reader::recording(src, rate)?.mono_length()?;
    take::bwf::export_channels(&files, dest, at, rate, raw, trim)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn midi_salvage_requires_complete_channel_events() -> DawResult<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let path = "interchange/Test/midifiles/Keys.mid";
        let src = dir.join(path);
        fs::create_dir_all(src.parent().unwrap())?;
        let journal = dir.join(JOURNAL);
        let file = dir.join("Test.ardour");
        fs::write(
            &journal,
            serde_json::json!({"path":path,"start":3400,"rate":48000,"residual":0,"midi":true})
                .to_string(),
        )?;
        let full =
            b"MThd\0\0\0\x06\0\0\0\x01\x4b\0MTrk\0\0\0\x0c\0\x92\x3c\x63\x7f\x82\x3c\0\0\xff\x2f\0";
        fs::write(&src, &full[..26])?;
        assert!(salvage(&file).is_err() && journal.exists());
        fs::write(&src, full)?;
        let out = salvage(&file)?.unwrap();
        assert_eq!(fs::read(&src)?, fs::read(&out)?);
        assert!(out.with_extension("json").exists() && !journal.exists());
        Ok(())
    }
    #[test]
    fn a_stereo_take_is_archived_in_order_or_kept_for_recovery() -> DawResult<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let session = root.join("Base.ardour");
        let journal = root.join(JOURNAL);
        let paths = [
            "interchange/Base/audiofiles/L.wav",
            "interchange/Base/audiofiles/R.wav",
        ];
        fs::create_dir_all(root.join("interchange/Base/audiofiles"))?;
        let save = |paths: [&str; 2]| {
            fs::write(&journal,serde_json::json!({"path":paths[0],"paths":paths,"start":456,"rate":48000,"residual":1}).to_string())
        };
        save(paths)?;
        for (i, p) in paths.iter().enumerate() {
            let mut writer = hound::WavWriter::create(
                root.join(p),
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 48000,
                    bits_per_sample: 32,
                    sample_format: hound::SampleFormat::Float,
                },
            )?;
            for sample in [-0.5f32, 0.25, 0.35] {
                writer.write_sample(if i == 0 { sample } else { -sample })?;
            }
            writer.finalize()?;
            if i == 0 {
                assert!(salvage(&session).is_err() && journal.exists())
            }
        }
        for bad in [paths[0], "../Base.ardour"] {
            save([paths[0], bad])?;
            assert!(salvage(&session).is_err() && journal.exists());
        }
        save(paths)?;
        let out = salvage(&session)?.unwrap();
        let data = hound::WavReader::open(out)?;
        assert_eq!((data.duration(), data.spec().channels), (2, 2));
        assert_eq!(
            data.into_samples::<f32>().collect::<Result<Vec<_>, _>>()?,
            [0.25, -0.25, 0.35, -0.35]
        );
        assert!(!journal.exists() && paths.iter().all(|p| root.join(p).exists()));
        let group = |other: &str| {
            fs::write(
                &journal,
                serde_json::json!({"captures":[
                    {"track":"7","path":paths[0],"start":456,"rate":48000,"residual":1},
                    {"track":"8","path":other,"start":456,"rate":48000,"residual":1}
                ]})
                .to_string(),
            )
        };
        group(paths[0])?;
        assert!(salvage(&session).is_err() && journal.exists());
        group(paths[1])?;
        let dir = salvage(&session)?.unwrap();
        assert!(dir.join("capture.json").is_file() && !journal.exists());
        for sub in ["01", "02"] {
            let path = fs::read_dir(dir.join(sub))?.next().unwrap()?.path();
            let wav = hound::WavReader::open(path)?;
            assert_eq!((wav.duration(), wav.spec().channels), (2, 1));
        }
        Ok(())
    }
    #[test]
    fn lost_device_preserves_original_and_archives_only_on_verified_bwf() -> DawResult<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let session = root.join("Base.ardour");
        let journal = root.join(JOURNAL);
        let wav = root.join("interchange/Base/audiofiles/test.wav");
        fs::create_dir_all(wav.parent().unwrap())?;
        let mut writer = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for sample in [-0.5f32, 0.25, 0.35] {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        let before = fs::read(&wav)?;
        for (path, trim) in [
            ("../Base/test.wav", 0),
            ("interchange/Base/audiofiles/test.wav", 3),
            ("interchange/Base/audiofiles/test.wav", 1),
        ] {
            fs::write(
                &journal,
                serde_json::json!({"path":path,"start":456,"rate":48000,"residual":trim})
                    .to_string(),
            )?;
            if trim != 1 {
                assert!(salvage(&session).is_err() && journal.exists());
            } else {
                let out = salvage(&session)?.unwrap();
                assert!(!journal.exists() && out.with_file_name("capture.json").is_file());
                assert_eq!(hound::WavReader::open(out)?.duration(), 2);
            }
            assert_eq!(fs::read(&wav)?, before);
        }
        Ok(())
    }
}
