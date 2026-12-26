// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline extraction for failed writes, including a partial stereo pair.
//! Automatic, all-or-nothing recovery after a disconnect stays separate.
use super::{DawResult, JOURNAL, Path, PathBuf, Value, fs, recover_lane};
use serde_json::json;
use std::io::{Read, Write};

fn load(file: &Path) -> DawResult<(PathBuf, Value)> {
    let bad = "Укажите журнал .dawlab-recording.json или failed-take-*/capture.json";
    let dir = file.parent().ok_or(bad)?;
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    }
    .canonicalize()?;
    let session = match file.file_name().and_then(|s| s.to_str()) {
        Some(JOURNAL) => dir,
        Some("capture.json")
            if dir
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("failed-take-")) =>
        {
            dir.parent().ok_or(bad)?.to_path_buf()
        }
        _ => return Err(bad.into()),
    };
    if !file.symlink_metadata()?.is_file() {
        return Err(bad.into());
    }
    let mut buf = Vec::new();
    fs::File::open(file)?.take(32769).read_to_end(&mut buf)?;
    if buf.len() > 32768 {
        return Err("Журнал больше 32 КиБ".into());
    }
    Ok((session, serde_json::from_slice(&buf)?))
}

pub(crate) fn extract(file: &Path, out: &Path) -> DawResult<(PathBuf, usize, usize)> {
    let (session, info) = load(file)?;
    let out = out.canonicalize()?;
    if out.starts_with(&session) {
        return Err("Выберите папку вне исходной сессии".into());
    }
    let lanes = match info.get("captures") {
        None => std::slice::from_ref(&info),
        Some(Value::Array(rows)) if (2..=9).contains(&rows.len()) => rows.as_slice(),
        _ => return Err("Некорректный список дорожек в журнале".into()),
    };
    let folder = tempfile::Builder::new()
        .prefix("recovered-")
        .tempdir_in(&out)?;
    let mut used = std::collections::HashSet::new();
    let mut report = vec![];
    let mut saved = 0;
    for (i, lane) in lanes.iter().enumerate() {
        let paths = super::channels(lane)?;
        for (c, path) in paths.iter().enumerate() {
            let item = format!("track-{:02}-ch-{:02}", i + 1, c + 1);
            let dest = folder.path().join(&item);
            let staging = tempfile::tempdir_in(folder.path())?;
            let mut mono = lane.clone();
            let entry = mono.as_object_mut().ok_or("Некорректный журнал записи")?;
            entry.remove("paths");
            entry.insert("path".to_owned(), path.clone());
            let mut row = json!({"lane":i+1, "track":lane["track"], "channel":c+1,
                "start":lane["start"], "rate":lane["rate"], "residual":lane["residual"]});
            match recover_lane(&session, &mono, staging.path(), &mut used) {
                Ok(result) => {
                    let name = result.strip_prefix(staging.path())?;
                    let relative = Path::new(&item).join(name);
                    if lane["midi"] != true {
                        row["frames"] = json!(hound::WavReader::open(&result)?.duration());
                    }
                    fs::rename(staging.path(), &dest)?;
                    row["output"] = json!(relative);
                    saved += 1;
                }
                Err(e) => {
                    // A partially written SMF must never look like a rescued channel.
                    row["error"] = json!(e.to_string());
                }
            }
            report.push(row);
        }
    }
    let total = report.len();
    let mut receipt = fs::File::create_new(folder.path().join("report.json"))?;
    serde_json::to_writer_pretty(
        &mut receipt,
        &json!({"saved":saved,"total":total,"channels":report}),
    )?;
    receipt.write_all(b"\n")?;
    receipt.sync_all()?;
    Ok((folder.keep(), saved, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn individual_channels_survive_a_failed_partner_and_a_bad_lane() -> DawResult<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let session = root.join("Сессия");
        let archive = session.join("failed-take-abcdef");
        let journal = archive.join("capture.json");
        fs::create_dir_all(&archive)?;
        let paths = [
            "interchange/Base/audiofiles/L.wav",
            "interchange/Base/audiofiles/R.wav",
        ];
        let left = session.join(paths[0]);
        fs::create_dir_all(left.parent().unwrap())?;
        let mut writer = hound::WavWriter::create(
            &left,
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
        let original = fs::read(&left)?;
        let log = json!({"captures":[
            {"track":"a", "path":paths[0], "paths":paths,"start":456,"rate":48000,"residual":1},
            {"track":"b", "path":"../outside.wav","start":456,"rate":48000,"residual":1},
        ]})
        .to_string();
        fs::write(&journal, &log)?;
        assert!(extract(&journal, &session).is_err());
        let (saved, ok, total) = extract(&journal, &root)?;
        assert_eq!((ok, total), (1, 3));
        let report: Value = serde_json::from_slice(&fs::read(saved.join("report.json"))?)?;
        let rows = &report["channels"];
        let output = saved.join(rows[0]["output"].as_str().unwrap());
        assert_eq!(rows[0]["frames"], 2);
        let wav = hound::WavReader::open(&output)?;
        assert_eq!(
            wav.into_samples::<f32>().collect::<Result<Vec<_>, _>>()?,
            [0.25, 0.35]
        );
        let bytes = fs::read(output)?;
        let i = bytes.windows(4).position(|w| w == b"bext").unwrap() + 8 + 338;
        assert_eq!(u64::from_le_bytes(bytes[i..i + 8].try_into()?), 456);
        for n in [1, 2] {
            assert!(rows[n]["error"].is_string() && rows[n]["output"].is_null());
        }
        assert_eq!(fs::read_dir(&saved)?.count(), 2);
        assert_eq!(fs::read(&left)?, original);
        assert_eq!(fs::read_to_string(&journal)?, log);
        let crash = session.join(JOURNAL);
        fs::write(&crash, &log)?;
        let (repeat, ok, total) = extract(&crash, &root)?;
        assert_ne!(saved, repeat);
        assert_eq!((ok, total), (1, 3));
        assert_eq!(fs::read_to_string(&crash)?, log);
        fs::write(&crash, [b' '; 32769])?;
        assert!(extract(&crash, &root).is_err());
        Ok(())
    }
}
