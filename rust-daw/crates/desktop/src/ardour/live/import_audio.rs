// SPDX-License-Identifier: GPL-3.0-or-later
//! MEDIA-01/02/03. Import from file picks or from the session's Import
//! directory. Control clients never supply arbitrary local paths.
use super::*;
use daw_lab_audio::wave::resample::Quality;
use std::fs;
pub(super) mod channels;
mod placement;
mod staging;
pub(super) mod streams;
use channels::Channels;
const LIMIT: u64 = 2 * 1024 * 1024 * 1024;
#[derive(Clone)]
pub(super) struct Batch {
    pub files: Vec<PathBuf>,
    pub track: String,
    pub at: i64,
    pub midi: Option<MidiOptions>,
    pub midi_views: Vec<Arc<MidiPreview>>,
    pub quality: Option<Quality>,
    pub stamped: bool,
    pub relative: bool,
    pub stream: Option<streams::Pick>,
    pub channels: Channels,
    pub preview: Option<Arc<channels::Preview>>,
}
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct MidiOptions {
    pub split: bool,
    pub bare: bool,
}

pub(super) fn pcm_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "wav" | "wave" | "bwf" | "rf64" | "w64" | "aif" | "aiff" | "aifc" | "caf"
            )
        })
}
pub(super) fn midi_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("mid") || s.eq_ignore_ascii_case("midi"))
}
// Retain the identity and small parsed summary, never the source bytes.
pub(super) struct MidiPreview {
    pub path: PathBuf,
    pub info: daw_lab_core::midi::SmfInfo,
    stamp: fs::Metadata,
    file: fs::File,
}

impl MidiPreview {
    pub(super) fn check(&self) -> DawResult<()> {
        if staging::same_file(&self.stamp, &self.file.metadata()?)
            && staging::same_file(&self.stamp, &self.path.symlink_metadata()?)
        {
            Ok(())
        } else {
            Err(crate::tr("Файл MIDI изменился. Выберите его заново").into())
        }
    }
}

pub(super) fn midi_info(path: &Path) -> DawResult<MidiPreview> {
    use std::io::Read;
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || !(1..=64 * 1024 * 1024).contains(&metadata.len()) {
        return Err(crate::tr("Нужен непустой обычный файл MIDI до 64 МиБ").into());
    }
    let mut input = staging::open(path)?;
    if !staging::same_file(&metadata, &input.metadata()?) {
        return Err(crate::tr("Файл MIDI изменился").into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    input
        .by_ref()
        .take(metadata.len() + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len()
        || !staging::same_file(&metadata, &path.symlink_metadata()?)
    {
        return Err(crate::tr("Файл MIDI изменился").into());
    }
    let info = daw_lab_core::midi::inspect_smf(&bytes)
        .map_err(|_| crate::tr("Нужен исправный MIDI-файл типа 0 или 1 с метрическим временем"))?;
    if info.tracks > 64
        || info.ticks > u64::from(info.ppqn) * 100_000
        || info.ticks > i32::MAX as u64
    {
        return Err(crate::tr("Слишком длинный MIDI-файл или больше 64 дорожек").into());
    }
    if info.parts == 0 {
        return Err(crate::tr("В файле нет канальных событий MIDI").into());
    }
    Ok(MidiPreview {
        path: path.into(),
        info,
        stamp: metadata,
        file: input,
    })
}

fn short_name(name: &str) -> bool {
    name.len() <= 128
        && !name.starts_with('.')
        && !name.chars().any(|c| c.is_control() || "/\\:".contains(c))
}
pub(super) fn allowed(name: &str) -> bool {
    short_name(name)
        && Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "wav"
                        | "bwf"
                        | "wave"
                        | "aif"
                        | "aiff"
                        | "aifc"
                        | "caf"
                        | "flac"
                        | "ogg"
                        | "oga"
                        | "mp3"
                        | "m4a"
                        | "aac"
                        | "opus"
                        | "webm"
                        | "mka"
                        | "w64"
                        | "rf64"
                        | "mid"
                        | "midi"
                )
            })
}

// Only a local file picker may supply a path. Keep the private inbox
// independent of the original and never overwrite a namesake.
pub(super) fn stage_soundfont(project: &Path, src: &Path) -> DawResult<String> {
    use std::io::Read;
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| {
            !n.starts_with('.')
                && n.len() <= 200
                && n.len() > 4
                && !n.chars().any(|c| c.is_control() || c == ':' || c == '\\')
                && n.to_ascii_lowercase().ends_with(".sf2")
        })
        .ok_or(crate::tr("Нужен файл SoundFont с расширением .sf2"))?;
    let meta = src.symlink_metadata()?;
    if !meta.is_file() || !(128..=512 * 1024 * 1024).contains(&meta.len()) {
        return Err(crate::tr("Нужен обычный файл SF2 до 512 МиБ").into());
    }
    let mut input = fs::File::open(src)?;
    let mut header = [0; 12];
    input.read_exact(&mut header)?;
    if &header[..4] != b"RIFF"
        || &header[8..] != b"sfbk"
        || u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap())) + 8 != meta.len()
    {
        return Err(crate::tr("Проверьте заголовок SF2").into());
    }
    let dir = project.with_file_name("Import");
    if !dir.try_exists()? {
        fs::create_dir(&dir)?;
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err(crate::tr("Папка Import недоступна").into());
    }
    let dest = dir.join(name);
    if src != dest {
        let mut staged = tempfile::NamedTempFile::new_in(&dir)?;
        let mut stream = header.as_slice().chain(input).take(meta.len() + 1);
        if std::io::copy(&mut stream, &mut staged)? != meta.len() {
            return Err(crate::tr("Размер банка изменился").into());
        }
        staged.as_file().sync_all()?;
        staged
            .persist_noclobber(dest)
            .map_err(|_| crate::tr("В Import уже есть такой банк или папка недоступна"))?;
    }
    Ok(name.into())
}

pub(super) fn inbox(file: &Path) -> DawResult<Vec<PathBuf>> {
    inbox_matching(file, allowed)
}
pub(super) fn inbox_matching(file: &Path, allowed: fn(&str) -> bool) -> DawResult<Vec<PathBuf>> {
    let dir = file.with_file_name("Import");
    match dir.symlink_metadata() {
        Ok(meta) if meta.is_dir() => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        _ => return Err(crate::tr("Папка Import недоступна").into()),
    }
    let mut list = Vec::new();
    for child in fs::read_dir(dir)? {
        let child = child?;
        if child.file_type()?.is_file() && child.file_name().to_str().is_some_and(allowed) {
            list.push(child.path());
            if list.len() > 4096 {
                return Err(crate::tr("Более 4096 файлов в папке Import").into());
            }
        }
    }
    list.sort();
    Ok(list)
}

impl Desk {
    pub(super) fn imports(&self) -> DawResult<Value> {
        let list = inbox(&self.state.model.file)?;
        Ok(json!({"files":list.iter().filter_map(|p|p.file_name()?.to_str()).collect::<Vec<_>>()}))
    }
    pub(super) fn incoming(&self, a: &Value, midi: bool, stamped: bool) -> DawResult<Batch> {
        let list = inbox(&self.state.model.file)?;
        let mut files = Vec::new();
        for entry in a["files"].as_array().ok_or("files")? {
            let item = entry.as_str().ok_or("file")?;
            files.push(
                list.iter()
                    .find(|p| p.file_name().and_then(|s| s.to_str()) == Some(item))
                    .ok_or(crate::tr("Файл отсутствует в Import"))?
                    .clone(),
            );
        }
        Ok(Batch {
            stream: None,
            channels: Channels::Native,
            preview: None,
            stamped,
            relative: false,
            quality: match a.get("quality").and_then(Value::as_str) {
                Some("standard") => Some(Quality::Standard),
                Some("high") => Some(Quality::High),
                Some("native") if stamped => None,
                None if !stamped => None,
                _ => return Err(crate::tr("Неизвестный режим конвертации").into()),
            },
            midi_views: Vec::new(),
            midi: midi.then(|| MidiOptions {
                bare: a["instrument"] == "none",
                split: a["split"] == true,
            }),
            files,
            track: a["track"].as_str().ok_or("track")?.into(),
            at: if stamped {
                0
            } else {
                a["at"].as_i64().ok_or("at")?
            },
        })
    }
    pub(super) fn import_audio(&mut self, batch: Batch) -> DawResult<String> {
        let n = batch.files.len();
        if !(1..=16).contains(&n) {
            return Err(crate::tr("Выберите от 1 до 16 файлов").into());
        }
        let session = &self.state.snap.session;
        if !(session.transport.stopped || session.transport.rolling)
            || session.transport.adjusting
            || session.transport.exporting()
            || session.transport.record_enabled
        {
            return Err(crate::tr("Завершите запись, экспорт или правку перед импортом").into());
        }
        if session.transport.rolling && batch.files.iter().any(|path| midi_path(path)) {
            return Err(crate::tr("Для импорта MIDI остановите транспорт").into());
        }
        let root = self
            .state
            .model
            .file
            .parent()
            .ok_or(crate::tr("Нет папки сессии"))?
            .to_owned();
        let (rate, start, end) = (session.rate, session.start, session.end);
        let result = with_stage(&root, |dir| {
            let (command, message) = batch.prepare(dir, rate, start, end)?;
            self.execute(Action::Clip(command))?;
            Ok(message)
        });
        if let Err(error) = &result
            && let Some(io) = error.downcast_ref::<std::io::Error>()
        {
            if io.kind() == std::io::ErrorKind::StorageFull {
                return Err(crate::tr("Не хватает места на диске для импорта").into());
            }
            #[cfg(unix)]
            if io.raw_os_error().is_some_and(|code| {
                use rustix::io::Errno;
                code == Errno::MFILE.raw_os_error() || code == Errno::NFILE.raw_os_error()
            }) {
                return Err(crate::tr(
                    "Слишком много открытых файлов. Уменьшите набор для импорта",
                )
                .into());
            }
        }
        result
    }
}

impl Batch {
    // All copies, conversions and validation finish before one undoable edit.
    fn prepare(self, dir: &Path, rate: u32, start: i64, end: i64) -> DawResult<(Value, String)> {
        let mut batch = self;
        let n = batch.files.len();
        if batch.channels != Channels::Native {
            if batch.midi.is_some()
                || batch.stream.is_none() && !batch.files.iter().all(|p| channels::supported(p))
            {
                return Err(crate::tr(
                    "Для выбора каналов нужен PCM, FLAC или выбранный звук видео",
                )
                .into());
            }
            if batch.channels == Channels::Split
                && !matches!(batch.track.as_str(), "new" | "sources")
            {
                return Err(crate::tr(
                    "Для разделения каналов выберите новые дорожки или источники",
                )
                .into());
            }
        } else if batch.quality.is_some() && !batch.files.iter().all(|p| pcm_path(p)) {
            return Err(crate::tr(
                "Для этого формата выберите режим Ardour. Пересчёт в Rust доступен для PCM",
            )
            .into());
        }
        if batch.relative && (!batch.stamped || batch.preview.is_none()) {
            return Err(crate::tr("Для размещения от точки проверьте метки BWF заново").into());
        }
        let anchor = batch.relative.then_some(batch.at);
        let mut expected = None;
        let mut files = if let Some(stream) = &batch.stream {
            if n != 1 || batch.midi.is_some() || batch.quality.is_some() || batch.stamped {
                return Err(crate::tr("Выберите один контейнер и одну звуковую дорожку").into());
            }
            vec![stream.stage(&batch.files[0], dir)?]
        } else if batch.channels != Channels::Native || batch.preview.is_some() {
            // Release pinned source descriptors before opening the derived WAVs.
            let preview = batch
                .preview
                .take()
                .ok_or(crate::tr("Проверьте каналы заново"))?;
            if batch.stamped {
                expected = Some(preview.expected_origins(batch.channels, anchor, batch.quality)?);
            }
            stage_inputs(dir, &batch.files, Some(&preview))?
        } else {
            for shown in &batch.midi_views {
                shown.check()?;
            }
            let staged = stage(dir, &batch.files)?;
            for shown in batch.midi_views.drain(..) {
                shown.check()?;
            }
            staged
        };
        let placement = if batch.stamped {
            if batch.track == "sources" || batch.midi.is_some() {
                return Err(
                    crate::tr("Для меток BWF выберите аудиодорожку или новые дорожки").into(),
                );
            }
            // Resolve every original clock before either splitting or SRC.
            let stamps = placement::read(dir, &files)?;
            if batch.channels == Channels::Native && stamps.iter().any(|s| s.width > 2) {
                return Err(crate::tr(
                    "Для BWF с тремя и более каналами разделите звук или выберите канал",
                )
                .into());
            }
            let positions = placement::positions(
                &stamps,
                rate,
                start,
                end,
                anchor,
                batch.channels,
                batch.quality,
            )?;
            if expected.is_some_and(|shown| shown != positions) {
                return Err(crate::tr("Метки BWF изменились. Проверьте позиции заново").into());
            }
            Some((stamps, positions))
        } else {
            None
        };
        let mut converted = 0;
        if batch.channels != Channels::Native {
            (files, converted) =
                channels::prepare(dir, &files, rate, batch.quality, batch.channels)?;
        } else if let Some(q) = batch.quality {
            converted = convert(dir, &mut files, rate, q)?;
        }
        if let Some((stamps, _)) = &placement {
            placement::verify(stamps, dir, &files, rate, batch.quality, batch.channels)?;
        }
        let midi = files.iter().any(|name| midi_path(Path::new(name)));
        let options = batch.midi.unwrap_or_default();
        if (midi || batch.midi.is_some()) && !files.iter().all(|name| midi_path(Path::new(name))) {
            return Err(crate::tr("Выберите отдельно MIDI или аудио").into());
        }
        if midi {
            let mut parts = 0;
            let mut events = 0;
            let mut sources = 0;
            for name in &files {
                let info = midi_info(&dir.join(name))?.info;
                parts += if options.split {
                    info.split_parts
                } else {
                    info.parts
                };
                events += info.events;
                sources += info.tracks * if options.split { 16 } else { 1 };
            }
            if parts > 32 || events >= 50000 || sources > 512 {
                return Err(crate::tr(
                    "Импорт MIDI · до 32 партий и менее 50 000 канальных событий",
                )
                .into());
            }
        }
        let mut command = json!({"op":"clip.import_batch","directory":dir.file_name().and_then(|f|f.to_str()),"files":files,"track":batch.track,"at":batch.at,"midi":midi,"synth":!options.bare,"split":options.split});
        if let Some((_, positions)) = placement {
            command["op"] = json!("clip.import_stamped");
            command["at"] = json!(positions[0]);
            command["positions"] = json!(positions);
        }
        let mut extra = if let Some(stream) = batch.stream {
            crate::i18n::message(
                "   ·   Звук #{}",
                &[format_args!("{}", stream.selected().index)],
            )
        } else if converted > 0 {
            crate::i18n::message(
                "   ·   Изменена частота · {converted}",
                &[format_args!("{converted}")],
            )
        } else {
            String::new()
        };
        match batch.channels {
            Channels::Split => extra.push_str(&crate::i18n::message(
                "   ·   Монофайлов · {}",
                &[format_args!("{}", files.len())],
            )),
            Channels::Mono(c) => extra.push_str(&crate::i18n::message(
                "   ·   Только канал {c}",
                &[format_args!("{c}")],
            )),
            Channels::Native => (),
        }
        Ok((
            command,
            crate::i18n::message(
                "Импортировано файлов · {n}{extra}   ·   Ctrl+Z отменяет всю вставку",
                &[format_args!("{n}"), format_args!("{extra}")],
            ),
        ))
    }
}
// Only a single flat staging directory is permitted. On Unix reserve two
// descriptors for remove_dir_all before creating it, even at the process
// descriptor limit. The closure drops all readers and sinks before cleanup.
fn with_stage(root: &Path, work: impl FnOnce(&Path) -> DawResult<String>) -> DawResult<String> {
    #[cfg(unix)]
    let reserve = [fs::File::open(root)?, fs::File::open(root)?];
    let tmp = tempfile::Builder::new()
        .prefix(".dawlab-import-0")
        .rand_bytes(6)
        .tempdir_in(root)?;
    // Declare after tmp so unwinding also frees the descriptors first.
    #[cfg(unix)]
    let cleanup = reserve;
    let result = work(tmp.path());
    #[cfg(unix)]
    drop(cleanup);
    let name = tmp
        .path()
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    match tmp.close() {
        Ok(()) => result,
        Err(error) => {
            // A successful engine edit is still committed. Don't encourage
            // retrying the import and duplicating clips after a cleanup error.
            let warning = crate::i18n::message(
                "Не удалось удалить временную папку {name} · {}",
                &[format_args!("{name}"), format_args!("{}", error.kind())],
            );
            match result {
                Ok(message) => Ok(format!("{message} · {warning}")),
                Err(reason) => Err(format!("{reason} · {warning}").into()),
            }
        }
    }
}

fn demuxer(name: &str) -> Option<&'static str> {
    match Path::new(name)
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "m4a" => Some("mov"),
        "opus" => Some("ogg"),
        "aac" => Some("aac"),
        "mka" | "webm" => Some("matroska"),
        _ => None,
    }
}
fn stage(dir: &Path, files: &[PathBuf]) -> DawResult<Vec<String>> {
    stage_inputs(dir, files, None)
}

// Some FFmpeg versions can return success after logging a decoder error
// and writing only the good packets. At loglevel error any diagnostic is a
// failed import. Drain stderr before wait without buffering the whole log.
fn run_decoder(cmd: &mut std::process::Command) -> DawResult<()> {
    let mut child = cmd
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| crate::tr("Для декодирования этого формата нужен FFmpeg"))?;
    let mut diagnostics = child.stderr.take().expect("piped decoder stderr");
    let bytes = std::io::copy(&mut diagnostics, &mut std::io::sink());
    drop(diagnostics);
    let status = child.wait()?;
    if !status.success() || !matches!(bytes, Ok(0)) {
        return Err(crate::tr("FFmpeg не смог прочитать аудиодорожку").into());
    }
    Ok(())
}

fn stage_inputs(
    dir: &Path,
    files: &[PathBuf],
    preview: Option<&channels::Preview>,
) -> DawResult<Vec<String>> {
    if let Some(info) = preview {
        info.check(files)?;
    }
    let (mut total, entries) = staging::plan(files)?;
    let mut names = vec![];
    for (index, entry) in entries.iter().enumerate() {
        let pinned = preview.map(|p| p.cursor(index, entry.path)).transpose()?;
        entry.copy(dir, pinned)?;
        // Keep lossless originals on libardour's native path. Only decode
        // unsupported containers in the private import directory.
        if let Some((wave, format)) = &entry.decode {
            if dir.join(wave).try_exists()? {
                return Err(crate::tr("Переименуйте файл для преобразования в WAV").into());
            }
            let remaining = LIMIT - total;
            if remaining < 4096 {
                return Err(crate::tr("Нет места для преобразования в пределах 2 ГиБ").into());
            }
            let mut decoder = std::process::Command::new("ffmpeg");
            decoder
                .args([
                    "-nostdin",
                    "-loglevel",
                    "error",
                    "-n",
                    "-xerror",
                    "-max_error_rate",
                    "0",
                    "-err_detect",
                    "explode",
                    "-protocol_whitelist",
                    "file",
                    "-format_whitelist",
                    format,
                    "-f",
                    format,
                    "-i",
                ])
                .arg(dir.join(&entry.leaf))
                .args([
                    "-map",
                    "0:a:0",
                    "-vn",
                    "-sn",
                    "-dn",
                    "-map_metadata",
                    "-1",
                    "-c:a",
                    "pcm_f32le",
                    "-fs",
                ])
                .arg(remaining.to_string())
                .arg(dir.join(wave));
            run_decoder(&mut decoder)?;
            let mut file = staging::open(&dir.join(wave))?;
            let n = file.metadata()?.len();
            if n == 0 || n >= remaining {
                return Err(crate::tr("Неполное преобразование или превышен лимит 2 ГиБ").into());
            }
            use daw_lab_audio::wave::{Encoding, WaveLayout};
            let layout = WaveLayout::inspect(&mut file)
                .map_err(|_| crate::tr("Пустой или неполный WAV после декодирования"))?;
            if layout.encoding() != Encoding::F32 {
                return Err(crate::tr("Неверный формат WAV после декодирования").into());
            }
            total += n;
            names.push(wave.clone());
        } else {
            names.push(entry.leaf.clone());
        }
    }
    if let Some(info) = preview {
        info.check(files)?;
    } else {
        for entry in entries {
            entry.check()?;
        }
    }
    Ok(names)
}
#[cfg(test)]
fn origins(dir: &Path, names: &[String], rate: u32, start: i64, end: i64) -> DawResult<Vec<i64>> {
    Ok(placement::positions(
        &placement::read(dir, names)?,
        rate,
        start,
        end,
        None,
        Channels::Native,
        None,
    )?)
}

// An explicit import option only. The default continues to hand originals
// to Ardour. The temporary WAV is a staging copy, never the source file.
fn convert(dir: &Path, names: &mut [String], rate: u32, quality: Quality) -> DawResult<usize> {
    let (outputs, count) = channels::prepare(dir, names, rate, Some(quality), Channels::Native)?;
    names.clone_from_slice(&outputs);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_rate_conversion_is_explicit_stereo_and_page_independent() {
        let tmp = tempfile::tempdir().unwrap();
        let original = tmp.path().join("Дубль.wav");
        let mut writer = hound::WavWriter::create(
            &original,
            hound::WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for i in 0..8820 {
            writer
                .write_sample(if i % 2 == 0 { 9000i16 } else { -9000i16 })
                .unwrap();
            writer.write_sample(-4096i16).unwrap();
        }
        writer.finalize().unwrap();
        let reference = fs::read(&original).unwrap();
        let mut names = ["Дубль.wav".to_owned()];
        assert_eq!(
            convert(tmp.path(), &mut names, 44100, Quality::High).unwrap(),
            0
        );
        assert_eq!(names, ["Дубль.wav"]);
        assert_eq!(
            convert(tmp.path(), &mut names, 48000, Quality::High).unwrap(),
            1
        );
        assert_eq!(fs::read(&original).unwrap(), reference);
        let mut wav = hound::WavReader::open(tmp.path().join(&names[0])).unwrap();
        assert_eq!(wav.spec().sample_rate, 48000);
        assert_eq!(wav.spec().channels, 2);
        assert_eq!(wav.duration(), 9600);
        let data = wav.samples::<f32>().collect::<Result<Vec<_>, _>>().unwrap();
        assert!(data.iter().all(|v| v.is_finite()));
        for frame in data.as_chunks::<2>().0.iter().skip(500).take(8600) {
            assert!((frame[1] + 0.125).abs() < 0.0001);
        }
        let mut again = ["Дубль.wav".to_owned()];
        assert!(convert(tmp.path(), &mut again, 48000, Quality::Standard).is_err());
        assert_eq!(again, ["Дубль.wav"]);
        fs::write(&original, &reference[..reference.len() - 1]).unwrap();
        assert!(convert(tmp.path(), &mut again, 32000, Quality::High).is_err());
        fs::write(&original, []).unwrap();
        assert!(convert(tmp.path(), &mut again, 32000, Quality::High).is_err());
    }
    #[test]
    fn original_position_survives_explicit_conversion() {
        use daw_lab_audio::wave::{
            Encoding,
            writer::{Spec, WaveWriter},
        };
        let tmp = tempfile::tempdir().unwrap();
        let mut names = ["field.wav".to_owned()];
        let path = tmp.path().join(&names[0]);
        let spec = Spec {
            rate: 44100,
            channels: 1,
            frames: 441,
            encoding: Encoding::I24,
            time_reference: Some(110250),
            tpdf_seed: None,
        };
        let mut writer = WaveWriter::new(fs::File::create_new(&path).unwrap(), spec).unwrap();
        writer.write_interleaved(&[0.125; 441]).unwrap();
        writer.finish().unwrap();
        assert_eq!(
            origins(tmp.path(), &names, 48000, 0, 500000).unwrap(),
            [120000]
        );
        assert!(origins(tmp.path(), &names, 48000, 120001, 500000).is_err());
        assert_eq!(
            convert(tmp.path(), &mut names, 48000, Quality::High).unwrap(),
            1
        );
        assert_eq!(
            origins(tmp.path(), &names, 48000, 0, 500000).unwrap(),
            [120000]
        );
        let raw = fs::read(path).unwrap();
        let pos = raw.windows(4).position(|s| s == b"bext").unwrap() + 8 + 338;
        let mut stamp = raw.clone();
        for malformed in [u64::MAX, (1 << 48) + 1] {
            stamp[pos..pos + 8].copy_from_slice(&u64::to_le_bytes(malformed));
            fs::write(tmp.path().join("bad.wav"), &stamp).unwrap();
            assert!(
                origins(
                    tmp.path(),
                    &[names[0].clone(), "bad.wav".into()],
                    48000,
                    0,
                    500000
                )
                .is_err()
            );
        }
    }

    #[test]
    fn soundfont_stage_checks_header_and_keeps_existing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Demo.ardour");
        let src = tmp.path().join("Тембр.SF2");
        let dest = tmp.path().join("Import/Тембр.SF2");
        let mut data = [0; 128];
        data[..12].copy_from_slice(b"RIFFx\0\0\0sfbk");
        fs::write(&src, data).unwrap();
        assert_eq!(stage_soundfont(&file, &src).unwrap(), "Тембр.SF2");
        assert_eq!(stage_soundfont(&file, &dest).unwrap(), "Тембр.SF2");
        let mut other = data;
        other[64] = 37;
        fs::write(&src, other).unwrap();
        assert!(stage_soundfont(&file, &src).is_err());
        assert_eq!(fs::read(&dest).unwrap(), data);
        for name in [".A.sf2", "A:2.sf2", "A.sf3", "A.sf2\n"] {
            let path = tmp.path().join(name);
            fs::write(&path, data).unwrap();
            assert!(stage_soundfont(&file, &path).is_err());
        }
        let short = tmp.path().join("Wrong.sf2");
        other[4] = 119;
        fs::write(&short, other).unwrap();
        assert!(stage_soundfont(&file, &short).is_err());
        #[cfg(unix)]
        {
            let link = tmp.path().join("Link.sf2");
            std::os::unix::fs::symlink(src, &link).unwrap();
            assert!(stage_soundfont(&file, &link).is_err());
        }
    }

    #[test]
    #[cfg(unix)]
    fn reject_decoder_diagnostics_even_on_zero_exit() {
        let run = |program| run_decoder(std::process::Command::new("sh").args(["-c", program]));
        run("exit 0").unwrap();
        for program in ["exit 1", "echo 'Invalid AAC packet' >&2; exit 0"] {
            assert!(run(program).unwrap_err().to_string().contains("FFmpeg"));
        }
    }

    #[test]
    fn explicit_decoder_for_compressed_audio() {
        assert_eq!(demuxer("Песня.M4A"), Some("mov"));
        assert_eq!(demuxer("a.wav"), None);
        assert!(!allowed("a.m3u8"));
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Голос с пробелами.m4a");
        assert!(
            std::process::Command::new("ffmpeg")
                .args([
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=340:duration=0.25",
                    "-c:a",
                    "aac"
                ])
                .arg(&file)
                .status()
                .unwrap()
                .success()
        );
        let target = tempfile::tempdir().unwrap();
        let names = stage(target.path(), std::slice::from_ref(&file)).unwrap();
        assert_eq!(names.len(), 1);
        let wav = fs::read(target.path().join(&names[0])).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert!(wav.len() > 40000);

        // Only this synthetic single-track MP4. Destroy one complete AAC
        // packet: a permissive decoder can exit successfully with fewer frames.
        let mut bytes = fs::read(&file).unwrap();
        let data = bytes.windows(4).position(|w| w == b"mdat").unwrap() + 4;
        let table = bytes.windows(4).position(|w| w == b"stsz").unwrap() + 8;
        let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(word(table), 0);
        let packet = word(table + 4) / 2;
        assert!(packet > 1);
        let size = |i| word(table + 8 + 4 * i);
        let offset = data + (0..packet).map(size).sum::<usize>();
        let end = offset + size(packet);
        bytes[offset..end].fill(0);
        fs::write(&file, &bytes).unwrap();
        let result = with_stage(tmp.path(), |dir| {
            stage(dir, &[target.path().join(&names[0]), file.clone()])?;
            Ok("unexpected partial decode".into())
        });
        assert!(result.unwrap_err().to_string().contains("FFmpeg"));
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        assert_eq!(fs::read(file).unwrap(), bytes);
    }
    #[test]
    fn only_regular_media_from_the_dedicated_folder() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Mix.ardour");
        let folder = file.with_file_name("Import");
        assert!(inbox(&file).unwrap().is_empty());
        fs::create_dir(&folder).unwrap();
        for name in [
            "vox.wav",
            "ROOM.FLAC",
            "private.txt",
            ".hidden.wav",
            "midi.mid",
        ] {
            fs::write(folder.join(name), name).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(folder.join("vox.wav"), folder.join("link.wav")).unwrap();
        let list = inbox(&file).unwrap();
        assert_eq!(
            list,
            vec![
                folder.join("ROOM.FLAC"),
                folder.join("midi.mid"),
                folder.join("vox.wav")
            ]
        );
        assert!(midi_info(&list[1]).is_err());
        assert!(!allowed("../audio.wav"));
        let target = tempfile::tempdir().unwrap();
        assert_eq!(
            stage(target.path(), &list).unwrap(),
            ["ROOM.FLAC", "midi.mid", "vox.wav"]
        );
        assert!(stage(target.path(), &list).is_err());
    }
}
