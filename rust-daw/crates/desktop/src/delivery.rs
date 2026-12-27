// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline delivery runs before starting GPUI and does not open the project.
use daw_lab_audio::media::Result;
use std::ffi::OsString;

#[cfg(not(target_os = "linux"))]
pub(crate) fn run(_: impl Iterator<Item = OsString>) -> Result<()> {
    Err("Пакетное кодирование и выбор звуковой дорожки доступны в сборке для Linux".into())
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use daw_lab_audio::wave::delivery::{Codec, Quality, encode_set};
    use daw_lab_audio::wave::streams;
    use std::{io::Write, path::PathBuf};

    const USAGE: &str =
        "--encode-set FILE.wav --out NEW_DIR --formats flac,opus,mp3,vorbis [--quality standard]";

    #[derive(Debug)]
    struct Request {
        input: PathBuf,
        output: PathBuf,
        formats: Vec<Codec>,
        quality: Quality,
    }

    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Request> {
        let path = |v: OsString| -> Result<PathBuf> {
            if v.is_empty() || v.as_encoded_bytes().starts_with(b"--") {
                return Err(USAGE.into());
            }
            Ok(v.into())
        };
        let input = path(args.next().ok_or(USAGE)?)?;
        let (mut output, mut formats, mut quality) = (None, None, None);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or(USAGE)?;
            match flag.to_str() {
                Some("--out") if output.is_none() => output = Some(path(value)?),
                Some("--formats") if formats.is_none() => {
                    let mut list = Vec::new();
                    for name in value.to_str().ok_or(USAGE)?.split(',') {
                        let codec = name.parse::<Codec>().map_err(|_| USAGE)?;
                        if list.contains(&codec) {
                            return Err("Повтор формата в --formats".into());
                        }
                        list.push(codec);
                    }
                    formats = Some(list);
                }
                Some("--quality") if quality.is_none() => {
                    quality = Some(
                        value
                            .to_str()
                            .ok_or(USAGE)?
                            .parse::<Quality>()
                            .map_err(|_| "Укажите --quality compact, standard или high")?,
                    );
                }
                _ => return Err(USAGE.into()),
            }
        }
        Ok(Request {
            input,
            output: output.ok_or(USAGE)?,
            formats: formats.ok_or(USAGE)?,
            quality: quality.unwrap_or_default(),
        })
    }

    pub(super) fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
        const SELECT: &str = "--audio-streams FILE или --extract-stream FILE INDEX --out NEW.wav";
        let action = args.next().ok_or(SELECT)?;
        if action == "--audio-streams" || action == "--extract-stream" {
            let path = PathBuf::from(args.next().ok_or(SELECT)?);
            if action == "--audio-streams" {
                if args.next().is_some() {
                    return Err(SELECT.into());
                }
                let report = streams::probe(&path)?;
                let mut out = std::io::stdout().lock();
                serde_json::to_writer(&mut out, &report)?;
                writeln!(out)?;
                return Ok(());
            }
            let index = args
                .next()
                .and_then(|v| v.to_str()?.parse::<u32>().ok())
                .ok_or(SELECT)?;
            if args.next().as_deref() != Some(std::ffi::OsStr::new("--out")) {
                return Err(SELECT.into());
            }
            let output = PathBuf::from(args.next().ok_or(SELECT)?);
            if args.next().is_some()
                || !output
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("wav"))
            {
                return Err(SELECT.into());
            }
            let report = streams::extract(&path, index, &output)?;
            if !report.directory_synced {
                eprintln!("Файл сохранён. Не удалось подтвердить запись каталога на диск.");
            }
            let mut out = std::io::stdout().lock();
            serde_json::to_writer(&mut out, &report)?;
            writeln!(out)?;
            return Ok(());
        }
        if action != "--encode-set" {
            return Err(USAGE.into());
        }
        let req = parse(args)?;
        let report = encode_set(&req.input, &req.output, &req.formats, req.quality)?;
        if !report.directory_synced {
            eprintln!("Файлы опубликованы. Не удалось подтвердить запись каталога на диск.");
        }
        let mut out = std::io::stdout().lock();
        serde_json::to_writer(&mut out, &report)?;
        writeln!(out)?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn preserves_paths_and_format_order() {
            use std::os::unix::ffi::OsStringExt;
            let source = OsString::from_vec(vec![0xff, b' ', b'1']);
            let req = parse(
                [
                    source.clone(),
                    "--formats".into(),
                    "mp3,flac".into(),
                    "--out".into(),
                    "новый каталог".into(),
                ]
                .into_iter(),
            )
            .unwrap();
            assert_eq!(req.input, PathBuf::from(source));
            assert_eq!(req.output, PathBuf::from("новый каталог"));
            assert_eq!(req.quality, Quality::Standard);
            assert_eq!(req.formats, [Codec::Mp3, Codec::Flac]);
        }

        #[test]
        fn rejects_ambiguous_requests_before_encoding() {
            for args in [
                "s --formats flac --out",
                "s --out t --formats ,opus",
                "s --formats flac,flac --out t",
                "s --out t --formats opus --formats mp3",
                "s --formats aac --out t",
                "s --formats flac --quality veryhigh --out t",
                "s --formats mp3 --out t --out t",
                "s --out t --formats opus --extra p",
                "s --out --formats flac",
                "--formats mp3 --out t",
                "s --formats vorbis --quality compact --quality high --out t",
            ] {
                assert!(
                    parse(args.split_whitespace().map(OsString::from)).is_err(),
                    "{args}"
                );
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<()> {
    linux::run(args)
}
