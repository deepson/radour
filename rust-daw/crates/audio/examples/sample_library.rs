//! Offline client. Supply exactly one match before annotating or exporting.
#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use daw_lab_audio::library::{Library, Query, WaveCache};
    use std::{env, fs::File, io::BufWriter, path::Path};

    let mut args = env::args().skip(1);
    let usage = "sample_library INDEX (ABSOLUTE_DIR|--offline) [--search TEXT] [--id PREFIX] [--find-tag TAG] [--skip N] [--limit N] [--waves DIR [--window START END WIDTH]...] [--favorites] [--favorite] [--tag TAG] [--preview START_FRAME OUTPUT.wav]";
    let index = args.next().ok_or(usage)?;
    let root = args.next().ok_or(usage)?;
    let offline = root == "--offline";
    let mut text = String::new();
    let mut prefix = String::new();
    let mut filters = Vec::new();
    let mut skip = 0usize;
    let mut limit = usize::MAX;
    let mut cache = None;
    let mut windows = Vec::new();
    let mut favorites_only = false;
    let mut favorite = false;
    let mut tags = vec![];
    let mut preview = None;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--search" => text = args.next().ok_or(usage)?,
            "--id" => prefix = args.next().ok_or(usage)?,
            "--find-tag" => filters.push(args.next().ok_or(usage)?),
            "--skip" => skip = args.next().ok_or(usage)?.parse()?,
            "--limit" => limit = args.next().ok_or(usage)?.parse()?,
            "--waves" => {
                cache = Some(WaveCache::new(
                    Path::new(&args.next().ok_or(usage)?),
                    256 * 1024 * 1024,
                )?)
            }
            "--window" => {
                let start: u64 = args.next().ok_or(usage)?.parse()?;
                let end: u64 = args.next().ok_or(usage)?.parse()?;
                let width: u64 = args.next().ok_or(usage)?.parse()?;
                windows.push((start..end, width));
            }
            "--favorites" => favorites_only = true,
            "--favorite" => favorite = true,
            "--tag" => tags.push(args.next().ok_or(usage)?),
            "--preview" => {
                preview = Some((
                    args.next().ok_or(usage)?.parse()?,
                    args.next().ok_or(usage)?,
                ))
            }
            _ => return Err(usage.into()),
        }
    }

    let editing = favorite || !tags.is_empty() || preview.is_some();
    if (!windows.is_empty() && cache.is_none())
        || (offline && preview.is_some())
        || (editing && (skip > 0 || limit != usize::MAX))
    {
        return Err(usage.into());
    }
    let mut lib = Library::open(Path::new(&index))?;
    if !offline {
        let job = lib.start_scan(vec![root.into()])?;
        let report = lib.apply(job)?;
        eprintln!(
            "Файлов {}, из кэша {}, исключено {}, ошибок {}",
            report.indexed, report.reused, report.removed, report.failed
        );
        for (path, error) in report.errors {
            eprintln!("{path:?}: {error}");
        }
    }
    let filters: Vec<_> = filters.iter().map(String::as_str).collect();
    let mut count = 0usize;
    let mut choice = None;
    let mut wave_errors = 0usize;
    for hit in lib
        .search(Query {
            text: &text,
            favorites_only,
            tags: &filters,
        })
        .filter(|hit| hit.id.starts_with(&prefix))
        .skip(skip)
        .take(limit)
    {
        let m = hit.metadata;
        println!(
            "{} {:?}  {:?}  {} Гц, {} кан., {:.3} с  {:?}  {}",
            if hit.notes.favorite { "*" } else { "-" },
            hit.path,
            m.format,
            m.rate,
            m.channels,
            m.seconds(),
            hit.notes.tags,
            hit.id
        );
        if let Some(cache) = &cache
            && let Err(error) = show_wave(&lib, &hit, cache, offline, &windows)
        {
            wave_errors += 1;
            eprintln!("{:?}: {error}", hit.path);
        }
        count += 1;
        choice = Some(hit);
    }
    if wave_errors > 0 {
        if !offline {
            lib.save()?;
        }
        return Err(format!("Ошибок чтения или создания волн: {wave_errors}").into());
    }
    if editing {
        if count != 1 {
            return Err("Для изменения или превью нужен ровно один результат поиска".into());
        }
        let hit = choice.unwrap();
        let id = hit.id.to_owned();
        let mut notes = hit.notes.clone();
        let output = if let Some((start, path)) = preview {
            Some((
                path,
                lib.preview(hit.path, &id, start, hit.metadata.rate, -18.)?,
            ))
        } else {
            None
        };
        if favorite || !tags.is_empty() {
            notes.favorite |= favorite;
            notes.tags.extend(tags);
            lib.set_notes(&id, notes)?;
        }
        lib.save()?;
        if let Some((path, clip)) = output {
            let spec = hound::WavSpec {
                channels: clip.channels as u16,
                sample_rate: clip.rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut writer = hound::WavWriter::new(BufWriter::new(File::create_new(path)?), spec)?;
            for x in clip.interleaved {
                writer.write_sample(x)?;
            }
            writer.finalize()?;
        }
    } else if !offline {
        lib.save()?;
    }
    Ok(())
}

#[cfg(unix)]
fn show_wave(
    lib: &daw_lab_audio::library::Library,
    hit: &daw_lab_audio::library::Hit<'_>,
    cache: &daw_lab_audio::library::WaveCache,
    offline: bool,
    windows: &[(std::ops::Range<u64>, u64)],
) -> std::io::Result<()> {
    let (wave, reused) = if offline {
        (cache.load(hit.id, &|| false)?, true)
    } else {
        cache.prepare(lib, hit.path, hit.id, &|| false)?
    };
    println!(
        "  Волна {} · {} кадров",
        if reused {
            "из кэша"
        } else {
            "создана"
        },
        wave.frames()
    );
    for (range, width) in windows {
        let columns = if offline {
            wave.columns(range.clone(), *width, &|| false)?
        } else {
            lib.wave_columns(hit.path, &wave, range.clone(), *width, &|| false)?
        };
        for col in columns {
            print!("  [{}, {})", col.range.start, col.range.end);
            for (ch, pair) in col.channels.iter().enumerate() {
                print!("  ch{} min={} max={}", ch + 1, pair.min, pair.max);
            }
            println!();
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn main() {
    eprintln!("Локальная библиотека пока доступна только на Unix");
}
