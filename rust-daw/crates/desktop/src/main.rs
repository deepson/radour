use gpui::TaskExt;
mod i18n;
use i18n::tr;
mod ardour;
mod delivery;
mod music_import;
mod passes;
mod ui;
mod video;
use daw_lab_audio::{Cache, Pcm, media};
use daw_lab_core::{Cue, Edit, Project, pcm_id, subtitles};
use gpui::{App, AppContext, Bounds, WindowBounds, WindowDecorations, WindowOptions, px, size};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
struct Setup {
    pcm: Pcm,
    project: Project,
    initial_frame: u64,
    name: String,
    backend: String,
    output: PathBuf,
    samples: Vec<PathBuf>,
    video: Option<video::Video>,
    control: Option<Option<String>>,
}
const VERSION: &str = include_str!("../../../../VERSION");
const USAGE: &str = "Radour · Rust / GPUI
  daw-lab                         Radour GPUI · live JACK session
  daw-lab --version
  daw-lab --recover-take JOURNAL --out DIR
  daw-lab --audio-streams FILE
  daw-lab --extract-stream FILE INDEX --out NEW.wav
  daw-lab --encode-set FILE.wav --out NEW_DIR --formats flac,opus,mp3,vorbis [--quality compact|standard|high]
  daw-lab --list-group DIR
  daw-lab --recover-group SPOOL --out NEW_DIR
  daw-lab --list-passes FILE.wav
  daw-lab --split-passes FILE.wav --out NEW_DIR
  daw-lab --recover-passes FILE.partial --out NEW.wav
  daw-lab --list-playlists FILE.ardour
  daw-lab --list-takes FILE.ardour TRACK_ID
  daw-lab --analyze-playlist FILE.ardour TRACK_ID [--range START END] [--layout F,F,F,LFE,S,S] [--profile FILE.jsonl] [--edges strict|voice [--threshold-dbfs DB]]
  daw-lab --analyze-strip FILE.ardour TRACK_ID [--local-spline] [параметры --analyze-playlist]
  daw-lab --analyze-mix FILE.ardour BUS_ID [--local-spline] [параметры --analyze-playlist]
  daw-lab --compare-takes FILE.ardour REGION_A REGION_B --fps 60/1 [--ceiling -1] [--out AB.wav]
  daw-lab --render-playlist FILE.ardour TRACK_ID --out FILE [--container wav|aiff|caf|w64] [--range START END] [--bwf] [--format f32|s16|s24] [--tpdf-seed N] [--normalize LUFS --ceiling DBTP [--layout F,F]]
  daw-lab --render-strip FILE.ardour TRACK_ID --out FILE [--local-spline] [те же параметры]
  daw-lab --render-mix FILE.ardour BUS_ID --out FILE [--local-spline] [параметры --render-playlist]
--render-mix и --analyze-mix обрабатывают внутренние соединения до выбранной шины или мастера. Идентификаторы шин показывает --list-playlists.
--render-playlist сохраняет аудиорегионы до микшера. Границы в отсчётах, END не включён.
--render-strip учитывает трим и фейдер (включая Play в AudioTime), полярность, заглушение и панораму дорожки. --local-spline вычисляет Curved на коротких локальных отрезках. Без мастера. Неподдерживаемая обработка вызывает ошибку.
  daw-lab --new NAME [--out DIR] [--mcp | --lua SCRIPT.lua]
  daw-lab --ardour FILE.ardour --live [--video VIDEO [--montage] [--append-video VIDEO [--append-subs FILE]]...] [--subs FILE.ass|FILE.srt] [--speaker REGEX] [--lead-ms N] [--latency-frames N] [--out DIR] [--mcp | --lua SCRIPT.lua]
  daw-lab --ardour FILE.ardour [--out DIR] [--backend NAME] [--render DRY.wav | --take MONO_OR_STEREO.wav | --mic [--bwf] | --overdub [--bwf] [--latency-frames N]]
  daw-lab [--wav PATH] [--srt PATH | --state PATH]
            [--backend pipewire|jack|alsa|default|silent] [--out DIR]
            [--video VIDEO|SESSION.fcproj] [--samples DIR] [--mcp | --lua SCRIPT.lua]
            [--render TARGET.wav]
--bwf сохраняет отдельный WAV с позицией курсора без создания сессии и запуска libardour.
--overdub включает фонограмму при записи через PipeWire. Поправка в отсчётах, плюс сдвигает звук раньше.
Без WAV играет демонстрация с басом и MIDI-паттерном.
--state требует тот же источник. --render не открывает окно и устройство.
--out задаёт папку для кнопок «Сохранить» и «WAV». Новые файлы не перезаписываются.";
fn next(args: &mut impl Iterator<Item = OsString>) -> media::Result<PathBuf> {
    Ok(PathBuf::from(
        args.next().ok_or("Пропущено значение аргумента")?,
    ))
}
fn text(p: &Path) -> media::Result<String> {
    if p.metadata()?.len() > 8 * 1024 * 1024 {
        return Err("Текстовый вход больше 8 МиБ".into());
    }
    Ok(std::fs::read_to_string(p)?)
}
fn run() -> media::Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_none() {
        return ardour::live::run(
            ardour::live::Source::Empty("Untitled".to_string()),
            std::env::current_dir()?,
            0,
            None,
            Default::default(),
            Default::default(),
        );
    }
    if args.peek().and_then(|a| a.to_str()).is_some_and(|a| {
        matches!(
            a,
            "--list-passes"
                | "--split-passes"
                | "--recover-passes"
                | "--list-group"
                | "--recover-group"
        )
    }) {
        return passes::run(args);
    }
    if args
        .peek()
        .and_then(|v| v.to_str())
        .is_some_and(|s| matches!(s, "--encode-set" | "--audio-streams" | "--extract-stream"))
    {
        return delivery::run(args);
    }
    if args.peek().is_some_and(|s| s == "--list-playlists") {
        args.next();
        let path = next(&mut args)?;
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        return ardour::playlist::list(&path);
    }
    if args.peek().is_some_and(|s| s == "--list-takes") {
        args.next();
        let path = next(&mut args)?;
        let track = args
            .next()
            .and_then(|s| s.into_string().ok())
            .ok_or(USAGE)?;
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        return ardour::playlist::levels::list_takes(&path, &track);
    }
    use ardour::playlist::SignalPoint;
    let analyze_mix = args.peek().is_some_and(|s| s == "--analyze-mix");
    let analyze_strip = analyze_mix || args.peek().is_some_and(|s| s == "--analyze-strip");
    if analyze_strip || args.peek().is_some_and(|s| s == "--analyze-playlist") {
        args.next();
        let path = next(&mut args)?;
        let track = args
            .next()
            .and_then(|s| s.into_string().ok())
            .ok_or(USAGE)?;
        let mut range = None;
        let mut layout = None;
        let mut profile = None;
        let mut edges = None;
        let mut threshold = None;
        let mut local_spline = false;
        while let Some(flag) = args.next() {
            if flag == "--range" && range.is_none() {
                let mut sample = || {
                    args.next()
                        .and_then(|s| s.to_str()?.parse::<i64>().ok())
                        .ok_or(USAGE)
                };
                range = Some((sample()?, sample()?));
            } else if analyze_strip && flag == "--local-spline" && !local_spline {
                local_spline = true;
            } else if flag == "--profile" && profile.is_none() {
                profile = Some(next(&mut args)?);
            } else if flag == "--edges" && edges.is_none() {
                edges = Some(match args.next().as_deref().and_then(|v| v.to_str()) {
                    Some("strict") => "strict",
                    Some("voice") => "voice",
                    _ => return Err("Для --edges выберите strict или voice".into()),
                });
            } else if flag == "--threshold-dbfs" && threshold.is_none() {
                threshold = Some(
                    args.next()
                        .and_then(|v| v.to_str()?.parse::<f32>().ok())
                        .filter(|v| (-320.0..0.0).contains(v))
                        .ok_or("Порог должен быть от −320 до 0 дБFS, не включая 0")?,
                );
            } else if flag == "--layout" && layout.is_none() {
                layout = Some(
                    args.next()
                        .and_then(|s| s.into_string().ok())
                        .ok_or(USAGE)?,
                );
            } else {
                return Err(USAGE.into());
            }
        }
        if threshold.is_some() && edges.is_none() {
            return Err("Порог --threshold-dbfs применим только вместе с --edges".into());
        }
        return ardour::playlist::levels::analyze(
            if analyze_mix {
                SignalPoint::Mix { local_spline }
            } else if analyze_strip {
                SignalPoint::Strip { local_spline }
            } else {
                SignalPoint::Playlist
            },
            &path,
            &track,
            range,
            layout.as_deref(),
            profile.as_deref(),
            edges.map(|preset| (preset, threshold)),
        );
    }
    if args.peek().is_some_and(|s| s == "--compare-takes") {
        args.next();
        let path = next(&mut args)?;
        let mut word = || args.next().and_then(|s| s.into_string().ok()).ok_or(USAGE);
        let a = word()?;
        let b = word()?;
        if word()? != "--fps" {
            return Err(USAGE.into());
        }
        let fps = word()?;
        let (num, den) = fps.split_once('/').unwrap_or((&fps, "1"));
        let fps = [num.parse()?, den.parse()?];
        let mut ceiling = None;
        let mut out = None;
        while let Some(flag) = args.next() {
            if flag == "--out" && out.is_none() {
                out = Some(next(&mut args)?);
            } else if flag == "--ceiling" && ceiling.is_none() {
                ceiling = Some(
                    args.next()
                        .and_then(|s| s.to_str()?.parse::<f64>().ok())
                        .ok_or(USAGE)?,
                );
            } else {
                return Err(USAGE.into());
            }
        }
        return ardour::playlist::levels::compare(&path, [&a, &b], fps, ceiling, out.as_deref());
    }
    let render_mix = args.peek().is_some_and(|s| s == "--render-mix");
    let after_strip = render_mix || args.peek().is_some_and(|s| s == "--render-strip");
    if after_strip || args.peek().is_some_and(|s| s == "--render-playlist") {
        args.next();
        let path = next(&mut args)?;
        let track = args
            .next()
            .and_then(|s| s.into_string().ok())
            .ok_or(USAGE)?;
        if args.next().as_deref() != Some(std::ffi::OsStr::new("--out")) {
            return Err(USAGE.into());
        }
        let out = next(&mut args)?;
        use daw_lab_audio::wave::{Encoding, writer::Container};
        let mut container = None;
        let mut range = None;
        let mut encoding = None;
        let mut bwf = false;
        let mut local_spline = false;
        let mut tpdf_seed = None;
        let mut target = None;
        let mut ceiling = None;
        let mut layout = None;
        while let Some(flag) = args.next() {
            if flag == "--range" && range.is_none() {
                let mut sample = || {
                    args.next()
                        .and_then(|s| s.to_str()?.parse::<i64>().ok())
                        .ok_or(USAGE)
                };
                range = Some((sample()?, sample()?));
            } else if flag == "--container" && container.is_none() {
                container = Some(match args.next().as_deref().and_then(|s| s.to_str()) {
                    Some("wav") => Container::Wav,
                    Some("aiff") => Container::Aiff,
                    Some("caf") => Container::Caf,
                    Some("w64") => Container::Wave64,
                    _ => return Err(USAGE.into()),
                });
            } else if flag == "--format" && encoding.is_none() {
                encoding = Some(match args.next().as_deref().and_then(|s| s.to_str()) {
                    Some("f32") => Encoding::F32,
                    Some("s16") => Encoding::I16,
                    Some("s24") => Encoding::I24,
                    _ => return Err(USAGE.into()),
                });
            } else if after_strip && flag == "--local-spline" && !local_spline {
                local_spline = true;
            } else if flag == "--normalize" && target.is_none() {
                target = Some(
                    args.next()
                        .and_then(|s| s.to_str()?.parse::<f64>().ok())
                        .ok_or(USAGE)?,
                );
            } else if flag == "--ceiling" && ceiling.is_none() {
                ceiling = Some(
                    args.next()
                        .and_then(|s| s.to_str()?.parse::<f64>().ok())
                        .ok_or(USAGE)?,
                );
            } else if flag == "--layout" && layout.is_none() {
                layout = Some(
                    args.next()
                        .and_then(|s| s.into_string().ok())
                        .ok_or(USAGE)?,
                );
            } else if flag == "--bwf" && !bwf {
                bwf = true;
            } else if flag == "--tpdf-seed" && tpdf_seed.is_none() {
                tpdf_seed = Some(
                    args.next()
                        .and_then(|s| s.to_str()?.parse::<u64>().ok())
                        .ok_or(USAGE)?,
                );
            } else {
                return Err(USAGE.into());
            }
        }
        let normalize = match (target, ceiling) {
            (Some(t), Some(c)) => Some((t, c, layout)),
            (None, None) if layout.is_none() => None,
            _ => return Err(USAGE.into()),
        };
        let format = ardour::playlist::Format {
            point: if render_mix {
                SignalPoint::Mix { local_spline }
            } else if after_strip {
                SignalPoint::Strip { local_spline }
            } else {
                SignalPoint::Playlist
            },
            container: container.unwrap_or(Container::Wav),
            normalize,
            encoding: encoding.unwrap_or(Encoding::F32),
            bwf,
            tpdf_seed,
        };
        return ardour::playlist::render(&path, &track, &out, range, format);
    }
    if args.peek().is_some_and(|s| s == "--recover-take") {
        args.next();
        let log = next(&mut args)?;
        if args.len() != 2 || args.next().as_deref() != Some(std::ffi::OsStr::new("--out")) {
            return Err("Для восстановления укажите --out и существующую папку вне сессии".into());
        }
        let (dir, saved, total) = ardour::live::extract_take(&log, &next(&mut args)?)?;
        println!(
            "Извлечено каналов {saved} из {total}. Проверьте длительность и позицию каждого файла. Отчёт в {}",
            dir.join("report.json").display()
        );
        if saved != total {
            return Err("Часть каналов недоступна. Исходная сессия сохранена без изменений".into());
        }
        return Ok(());
    }
    let (mut wav, mut srt, mut state, mut render) = (None, None, None, None);
    let mut backend = if cfg!(target_os = "linux") {
        "pipewire"
    } else {
        "default"
    }
    .to_string();
    let mut output = std::env::current_dir()?;
    let mut session = None;
    let mut blank = None;
    let mut input = None;
    let mut correction = None;
    let mut live = false;
    let mut cues = ardour::live::CueOptions::default();
    let mut backend_given = false;
    let mut bwf = false;
    let mut movie = None;
    let mut film = ardour::live::FilmOptions::default();
    let mut library = None;
    let mut control = None;
    while let Some(k) = args.next() {
        match k.to_str().ok_or("Недопустимый ключ")? {
            "--version" | "-V" => {
                println!("Radour {}", VERSION.trim());
                return Ok(());
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--music-smf" => {
                let input = next(&mut args)?;
                if args.next().is_some() {
                    return Err("Укажите один файл MIDI".into());
                }
                return music_import::dump(&input);
            }
            "--live" if !live => live = true,
            "--new" if blank.is_none() && session.is_none() => {
                let name = next(&mut args)?;
                blank = Some(
                    name.to_str()
                        .filter(|s| ardour::live::valid_name(s))
                        .ok_or("Недопустимое имя сессии")?
                        .to_owned(),
                );
                live = true;
            }
            "--take" if input.is_none() => {
                input = Some(ardour::take::Input::File(next(&mut args)?))
            }
            "--mic" | "--overdub" if input.is_none() => {
                input = Some(ardour::take::Input::Mic {
                    guide: (k == "--overdub").then_some(0),
                    bwf: false,
                })
            }
            "--bwf" if !bwf => bwf = true,
            "--latency-frames" if correction.is_none() => {
                correction = Some(
                    next(&mut args)?
                        .to_str()
                        .ok_or("Нужно целое число отсчётов")?
                        .parse::<i32>()?,
                );
            }
            "--ardour" if session.is_none() && blank.is_none() => session = Some(next(&mut args)?),
            "--video" => movie = Some(next(&mut args)?),
            "--montage" => film.link = true,
            "--append-video" if film.append.len() < 31 => {
                film.link = true;
                film.append.push((next(&mut args)?, None));
            }
            "--append-subs" => {
                let last = film.append.last_mut().ok_or("Сначала --append-video")?;
                last.1 = Some(next(&mut args)?);
            }
            "--samples" => library = Some(next(&mut args)?),
            "--mcp" if control.is_none() => control = Some(None),
            "--lua" if control.is_none() => control = Some(Some(text(&next(&mut args)?)?)),
            "--wav" => wav = Some(next(&mut args)?),
            "--subs" if cues.path.is_none() => cues.path = Some(next(&mut args)?),
            "--speaker" if cues.pattern.is_none() => {
                cues.pattern = Some(
                    args.next()
                        .and_then(|s| s.into_string().ok())
                        .ok_or("Укажите фильтр роли")?,
                )
            }
            "--lead-ms" if cues.lead.is_none() => {
                cues.lead = Some(
                    next(&mut args)?
                        .to_str()
                        .ok_or("Укажите отступ в мс")?
                        .parse::<u32>()?,
                )
            }
            "--srt" => srt = Some(next(&mut args)?),
            "--state" => state = Some(next(&mut args)?),
            "--out" => output = next(&mut args)?,
            "--render" => render = Some(next(&mut args)?),
            "--backend" => {
                backend_given = true;
                backend = next(&mut args)?.to_string_lossy().to_string()
            }
            _ => return Err(format!("Неизвестный параметр {k:?}\n{USAGE}").into()),
        }
    }
    if film.link && (!live || movie.is_none()) {
        return Err("Для монтажа нужны --live и --video".into());
    }
    if !live && cues != Default::default() {
        return Err("Параметры --subs, --speaker и --lead-ms требуют --live".into());
    }
    if live {
        if cues.path.is_none() {
            cues.path = srt.take();
        }
        if cues.lead.is_some_and(|ms| ms > 30000) {
            return Err("Отступ должен быть от 0 до 30 000 мс".into());
        }
        if input.is_some()
            || render.is_some()
            || state.is_some()
            || srt.is_some()
            || wav.is_some()
            || bwf
            || (backend_given && backend != "jack")
        {
            return Err("Для --live нужен отдельный запуск с --ardour и JACK".into());
        }
        return ardour::live::run(
            match blank {
                Some(name) => ardour::live::Source::Empty(name),
                None => {
                    ardour::live::Source::Existing(session.ok_or("Для --live выберите --ardour")?)
                }
            },
            output,
            correction.unwrap_or(0).try_into().map_err(
                |_| "Для --live укажите дополнительную задержку от 0 до 0,5 с в отсчётах",
            )?,
            control,
            cues,
            {
                film.movie = movie;
                film
            },
        );
    }
    if bwf {
        let Some(ardour::take::Input::Mic { bwf, .. }) = &mut input else {
            return Err("Для --bwf укажите --mic или --overdub".into());
        };
        *bwf = true;
    }
    if let Some(value) = correction {
        let Some(ardour::take::Input::Mic {
            guide: Some(frames),
            ..
        }) = &mut input
        else {
            return Err("Для --latency-frames укажите --overdub".into());
        };
        *frames = value;
    }
    if state.is_some() && srt.is_some() {
        return Err("Укажите SRT или состояние с уже сохранёнными репликами".into());
    }
    if !matches!(
        backend.as_str(),
        "jack" | "pipewire" | "alsa" | "default" | "silent"
    ) {
        return Err("Неизвестный бэкенд".into());
    }
    if render.is_some() && control.is_some() {
        return Err("MCP и Lua запускаются вместе с редактором".into());
    }
    if input.is_some() && (session.is_none() || render.is_some()) {
        return Err("Для дубля нужен режим --ardour с окном".into());
    }
    if let Some(path) = session {
        if wav.is_some() || srt.is_some() || state.is_some() || movie.is_some() {
            return Err("Для --ardour выберите один сохранённый снимок".into());
        }
        return ardour::run(&path, output, backend, render, control, input);
    }
    let mut samples = vec![];
    if let Some(dir) = library.or_else(|| {
        std::env::current_exe()
            .ok()?
            .parent()?
            .parent()
            .map(|p| p.join("examples"))
            .filter(|p| p.is_dir())
    }) {
        for entry in std::fs::read_dir(dir)?.take(10000) {
            let item = entry?;
            let path = item.path();
            if item.file_type()?.is_file()
                && path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("wav"))
            {
                samples.push(path)
            }
        }
        samples.sort();
    }
    let demo = wav.is_none() && movie.is_none();
    let (video, sound) = match &movie {
        Some(path) => {
            let (v, a) = video::Video::open(path, wav.is_none())?;
            (Some(v), a)
        }
        None => (None, None),
    };
    let (rate, pcm, mut cues, name) = if let Some((rate, pcm)) = sound {
        let cue = Cue {
            start: 0,
            end: pcm.len() as u64,
            text: "Видеоряд · исходный звук / тишина".into(),
        };
        (
            rate,
            pcm,
            vec![cue],
            movie
                .unwrap()
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
        )
    } else if let Some(path) = wav {
        let (rate, pcm) = media::read(&path)?;
        let cue = Cue {
            start: 0,
            end: pcm.len() as u64,
            text: "Вся дорожка".into(),
        };
        (
            rate,
            pcm,
            vec![cue],
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        )
    } else {
        let (rate, pcm, cues) = media::demo();
        (
            rate,
            pcm,
            cues,
            "Этюд в до миноре    ·    8 тактов".to_string(),
        )
    };
    let frames = pcm.len() as u64;
    let id = pcm_id(&pcm);
    if let Some(path) = srt {
        cues = subtitles::parse(&text(&path)?, rate, frames)?
    }
    let project = if let Some(path) = state {
        Project::from_json(&text(&path)?, &id, rate, frames)?
    } else {
        Project {
            version: 1,
            rate,
            frames,
            pcm: id,
            cues,
            edit: Edit {
                pattern: if demo {
                    daw_lab_core::midi::Pattern::demo()
                } else {
                    Default::default()
                },
                ..Default::default()
            },
        }
    };
    if let Some(path) = render {
        let r = Cache::default().render(&pcm, &project.pcm, rate, &project.edit);
        let clipped = media::write(&path, &r.samples, rate, project.edit.output_db)?;
        println!(
            "{} · {} Hz · {} frames · clipped {}",
            path.display(),
            rate,
            frames,
            clipped
        );
        return Ok(());
    }
    if !output.is_dir() {
        return Err("Папка для сохранения не существует".into());
    }
    let initial_frame = ui::session::initial_frame(&project, pcm.len())?;
    let setup = Setup {
        initial_frame,
        pcm,
        project,
        name,
        backend,
        output,
        samples,
        video,
        control,
    };
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1260.), px(776.)), cx);
        cx.open_window(
            WindowOptions {
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(ui::layout::MIN_WIDTH), px(ui::layout::MIN_HEIGHT))),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| ui::Editor::new(setup, window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}
fn main() -> std::process::ExitCode {
    // A failed persist_noclobber returns the temporary file inside the
    // error. Let its destructor unlink the losing export before exiting.
    i18n::init();
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Radour: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
