// SPDX-License-Identifier: GPL-3.0-or-later
//! Independent, read-only rendering of one saved audio playlist. Never run
//! session code or instantiate processors. Reject unknown audio semantics.
//! AudioRegion::_set_state and get_state in libs/ardour/audioregion.cc,
//! Playlist::relayer in libs/ardour/playlist.cc and the session model
//! supply the source conventions. See CREDITS.md and the layer/fade ports.
use super::{Region, Session, attr, child, recovery_pending, ticks};
#[cfg(unix)]
use daw_lab_audio::library::SourceVersion;
use daw_lab_audio::wave::{
    Encoding,
    writer::{Container, Spec, WaveWriter},
};
use daw_lab_audio::{
    automation::Curve,
    media::Result,
    region::{
        Fade, PreparedRegion, RegionControls,
        disk::{Channel, DiskPlaylist},
        fades,
        layers::{self, Order, Span},
        playlist::{Placement, PreparedPlaylist},
    },
};
#[cfg(not(unix))]
use portable::SourceVersion;
use roxmltree::{Document, Node};
use std::collections::HashMap;
use std::fs::File;
use std::path::Path;

mod delivery;
pub(crate) mod levels;
mod mix;
mod network;
mod strip;

const PAGE: usize = 4096;
const MAX_SEGMENTS: usize = 1 << 20;
const MAX_EVENTS: usize = 1 << 20;

fn flag(value: Option<&str>, default: bool) -> Result<bool> {
    match value {
        None => Ok(default),
        Some("1" | "yes" | "true") => Ok(true),
        Some("0" | "no" | "false") => Ok(false),
        _ => Err("Неизвестный формат переключателя Ardour".into()),
    }
}

fn one<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Result<Option<Node<'a, 'b>>> {
    let mut items = n.children().filter(|x| x.has_tag_name(name));
    let first = items.next();
    if items.next().is_some() {
        return Err(format!("Повтор элемента {name}").into());
    }
    Ok(first)
}

fn events(node: Node<'_, '_>, unit: u64, budget: &mut usize) -> Result<Curve> {
    let list = one(node, "AutomationList")?.ok_or("Нет AutomationList")?;
    if attr(list, "time-domain")? != "AudioTime" {
        return Err("Нужна звуковая шкала времени для огибающей".into());
    }
    let mode = match attr(list, "interpolation-style")? {
        "Linear" => "linear",
        "Curved" => "spline",
        "Discrete" => "step",
        "Exponential" => "gain",
        "Logarithmic" => "log",
        _ => return Err("Неизвестный тип интерполяции Ardour".into()),
    };
    let raw = one(list, "events")?
        .and_then(|n| n.text())
        .ok_or("Пустая огибающая")?;
    let mut points = vec![];
    let mut knots = vec![];
    let mut data = raw.split_ascii_whitespace();
    let mut last = None;
    while let Some(time) = data.next() {
        *budget = budget
            .checked_sub(1)
            .ok_or("Слишком много точек огибающих")?;
        let t = ticks(time)?;
        let value = data
            .next()
            .ok_or("Нет значения огибающей")?
            .parse::<f64>()?;
        if !value.is_finite()
            || !(0.0..=2.0).contains(&value)
            || last.is_some_and(|p| t <= p)
            || t > 1 << 53
        {
            return Err("Некорректная точка огибающей".into());
        }
        last = Some(t);
        points.push(((t / unit) as i64, value));
        knots.push(t as f64 / unit as f64);
    }
    if points.len() < 2 || knots.first() != Some(&0.) {
        return Err("Не заданы границы огибающей".into());
    }
    Ok(Curve {
        mode: mode.into(),
        points,
        knots,
        upper: 2.,
    })
}

struct Edge {
    main: Curve,
    inverse: Option<Curve>,
    active: bool,
}

impl Edge {
    fn as_control(&self) -> Option<Fade<'_>> {
        self.active.then_some(Fade {
            forward: &self.main,
            inverse: self.inverse.as_ref(),
        })
    }
}

fn edge(
    n: Node<'_, '_>,
    unit: u64,
    input: bool,
    enabled: bool,
    budget: &mut usize,
) -> Result<Edge> {
    let (main_tag, inverse_tag, key) = if input {
        ("FadeIn", "InverseFadeIn", "fade-in-active")
    } else {
        ("FadeOut", "InverseFadeOut", "fade-out-active")
    };
    let main_node = one(n, main_tag)?;
    let active = enabled
        && flag(
            main_node
                .and_then(|m| m.attribute("active"))
                .or_else(|| n.attribute(key)),
            true,
        )?;
    let explicit = if let Some(m) = main_node {
        !flag(m.attribute("default"), false)?
    } else {
        false
    };
    let (main, fallback) = if let Some(m) = main_node.filter(|_| explicit) {
        (events(m, unit, budget)?, None)
    } else {
        let (first, second) = fades::preset(64, "power", input)?;
        let make = |points| Curve {
            points,
            knots: vec![],
            mode: "spline".into(),
            upper: 2.,
        };
        (make(first), Some(make(second)))
    };
    let inverse = match one(n, inverse_tag)? {
        Some(m) => Some(events(m, unit, budget)?),
        None if explicit && active => return Err("Не сохранён обратный фейд".into()),
        None => fallback,
    };
    if inverse.as_ref().is_some_and(|c| c.len() != main.len()) {
        return Err("Разные длины фейда и обратной кривой".into());
    }
    Ok(Edge {
        main,
        inverse,
        active,
    })
}

fn prepare(
    n: Node<'_, '_>,
    r: &Region,
    unit: u64,
    enabled: bool,
    budget: &mut usize,
) -> Result<(Span, Placement)> {
    if n.children().filter(Node::is_element).any(|x| {
        !matches!(
            x.tag_name().name(),
            "Envelope" | "FadeIn" | "FadeOut" | "InverseFadeIn" | "InverseFadeOut" | "Extra"
        )
    }) || flag(n.attribute("whole-file"), false)?
        || flag(n.attribute("hidden"), false)?
    {
        return Err("Регион с обработкой, вложенными источниками или неизвестными данными".into());
    }
    if !r.state.ticks.is_multiple_of(unit)
        || !r.duration_ticks.is_multiple_of(unit)
        || !ticks(attr(n, "start")?)?.is_multiple_of(unit)
    {
        return Err("Границы региона между отсчётами".into());
    }
    let span = Span {
        start: (r.state.ticks / unit).try_into()?,
        length: r.frames.try_into()?,
        index: n.attribute("layering-index").unwrap_or("0").parse()?,
    };
    let envelope = match one(n, "Envelope")? {
        Some(m)
            if flag(n.attribute("envelope-active"), false)?
                && !flag(m.attribute("default"), false)? =>
        {
            let curve = events(m, unit, budget)?;
            if curve.len() != span.length - 1 {
                return Err("Длина огибающей не совпадает с регионом".into());
            }
            Some(curve)
        }
        _ => None,
    };
    let left = edge(n, unit, true, enabled, budget)?;
    let right = edge(n, unit, false, enabled, budget)?;
    let region = PreparedRegion::new(RegionControls {
        length: span.length,
        ticks_per_sample: unit.try_into()?,
        scale: r.state.gain,
        opaque: flag(n.attribute("opaque"), true)?,
        envelope: envelope.as_ref(),
        fade_in: left.as_control(),
        fade_out: right.as_control(),
    })?;
    Ok((
        span,
        Placement {
            start: span.start,
            layer: 0,
            region,
            audible: !flag(n.attribute("muted"), false)?,
            fades: [left.main.len(), right.main.len()],
        },
    ))
}

// Outside Unix we can only check length and modification time portably.
#[cfg(not(unix))]
mod portable {
    use std::{
        fs::File,
        io,
        path::{Path, PathBuf},
        time::SystemTime,
    };

    #[derive(PartialEq)]
    pub(super) struct SourceVersion(PathBuf, u64, SystemTime);
    impl SourceVersion {
        pub(super) fn open(path: &Path) -> io::Result<(File, Self)> {
            let file = File::open(path)?;
            let info = file.metadata()?;
            if !info.is_file() || !path.symlink_metadata()?.is_file() {
                return Err(io::Error::other("expected regular file"));
            }
            Ok((file, Self(path.to_owned(), info.len(), info.modified()?)))
        }
        pub(super) fn verify(&self) -> io::Result<()> {
            if &Self::open(&self.0)?.1 != self {
                return Err(io::Error::other("source changed"));
            }
            Ok(())
        }
    }
}

// Session::open has already enforced the session XML size limit.
// Cap the node count and share the tree between routes, playlists and ports.
fn parse_graph(xml: &str) -> Result<Document<'_>> {
    Ok(Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 1_000_000,
            ..Default::default()
        },
    )?)
}

enum Source {
    Playlist(Box<DiskPlaylist<File>>),
    Graph(mix::Graph),
}
struct TrackReader {
    source: Source,
    sources: Vec<SourceVersion>,
    channels: usize,
    end: i64,
}
struct DiskTrack {
    disk: DiskPlaylist<File>,
    sources: Vec<SourceVersion>,
    channels: usize,
    end: i64,
}

fn reader(session: &Session, id: &str, isolate: Option<&str>) -> Result<TrackReader> {
    let doc = Document::parse(&session.xml)?;
    let raw = disk_track(session, doc.root_element(), id, isolate)?;
    Ok(TrackReader {
        source: Source::Playlist(Box::new(raw.disk)),
        sources: raw.sources,
        channels: raw.channels,
        end: raw.end,
    })
}

fn disk_track(
    session: &Session,
    root: Node<'_, '_>,
    id: &str,
    isolate: Option<&str>,
) -> Result<DiskTrack> {
    let track = session
        .tracks
        .iter()
        .find(|t| t.id == id)
        .ok_or("Нет аудиодорожки с таким ID")?;
    let unit = session.clock / u64::from(session.rate);
    if !session.clock.is_multiple_of(u64::from(session.rate)) {
        return Err("Дробная шкала superclock не поддерживается".into());
    }
    let enabled = flag(
        child(root, "Config")?
            .children()
            .find(|x| x.has_tag_name("Option") && x.attribute("name") == Some("use-region-fades"))
            .and_then(|x| x.attribute("value")),
        true,
    )?;
    let selected = |n: &Node<'_, '_>| n.has_tag_name("Route") && n.attribute("id") == Some(id);
    let mut routes = child(root, "Routes")?.children().filter(selected);
    let key = attr(routes.next().ok_or("Дорожка не найдена")?, "audio-playlist")?;
    if routes.next().is_some() {
        return Err("Повтор ID дорожки".into());
    }
    let list = child(root, "Playlists")?
        .children()
        .find(|x| x.has_tag_name("Playlist") && x.attribute("id") == Some(key))
        .ok_or("Нет плейлиста")?;
    let mut nodes = list.children().filter(|n| n.has_tag_name("Region"));
    let regions = &session.regions[track.regions.clone()];
    let channels = regions
        .iter()
        .find(|r| isolate.is_none_or(|id| id == r.id))
        .ok_or("Плейлист пуст или дубль не найден")?
        .channels
        .len();
    let mut files = vec![];
    let mut sources = vec![];
    let mut index = HashMap::new();
    let mut inputs = vec![];
    let mut spans = vec![];
    let mut placements = vec![];
    let mut end = 0;
    let mut budget = MAX_EVENTS;
    for r in regions {
        let n = nodes.next().ok_or("Пропущен регион")?;
        if attr(n, "id")? != r.id {
            return Err("Изменённый порядок регионов".into());
        }
        if isolate.is_some_and(|id| id != r.id) {
            continue;
        }
        if r.channels.len() != channels {
            return Err("Смешанные каналы или изменённый порядок регионов".into());
        }
        let (span, mut p) = prepare(n, r, unit, enabled, &mut budget)
            .map_err(|e| format!("Регион {} · {e}", r.id))?;
        end = end.max(
            span.start
                .checked_add(span.length)
                .ok_or("Слишком длинная дорожка")?,
        );
        if isolate.is_some() {
            p.audible = true;
        }
        spans.push(span);
        placements.push(p);
        let mut row = vec![];
        for src in &r.channels {
            let file = match index.get(&src.file) {
                Some(&i) => i,
                None => {
                    let i = files.len();
                    let (file, version) = SourceVersion::open(&src.file)?;
                    files.push(file);
                    sources.push(version);
                    index.insert(&src.file, i);
                    i
                }
            };
            row.push(Channel {
                file,
                channel: src.channel,
                offset: r.offset,
                gain: src.gain,
            });
        }
        inputs.push(row);
    }
    if nodes.next().is_some() {
        return Err("Лишний регион в плейлисте".into());
    }
    for (p, z) in placements
        .iter_mut()
        .zip(layers::assign(&spans, Order::Manual)?)
    {
        p.layer = z;
    }
    let plan = PreparedPlaylist::new(placements, MAX_SEGMENTS)?;
    let disk = DiskPlaylist::from_files(plan, files, inputs, session.rate, channels, PAGE)
        .map_err(|e| format!("Не удалось открыть звуковые источники · {e:?}"))?;
    Ok(DiskTrack {
        disk,
        sources,
        channels,
        end,
    })
}

impl TrackReader {
    fn blocks(
        &mut self,
        (start, end): (i64, i64),
        mut sink: impl FnMut(&mut [f32]) -> Result<()>,
    ) -> Result<()> {
        if start < 0 || end <= start || end - start > i64::from(u32::MAX) {
            return Err("Нужен непустой диапазон до 4294967295 отсчётов".into());
        }
        let mut channel = vec![0_f32; PAGE];
        if let Source::Graph(graph) = &mut self.source {
            graph.begin_pass()?;
        }
        let mut pcm = vec![0_f32; PAGE * self.channels];
        let mut at = start;
        while at < end {
            let n = (end - at).min(PAGE as i64) as usize;
            let block = &mut pcm[..n * self.channels];
            match &mut self.source {
                Source::Graph(graph) => graph.read(at, block)?,
                Source::Playlist(disk) => {
                    for c in 0..self.channels {
                        disk.read(c, at, &mut channel[..n])
                            .map_err(|e| format!("Ошибка чтения на позиции {at} · {e:?}"))?;
                        for (&value, frame) in channel[..n]
                            .iter()
                            .zip(block.chunks_exact_mut(self.channels))
                        {
                            if !value.is_finite() {
                                return Err("Недопустимый отсчёт".into());
                            }
                            frame[c] = value;
                        }
                    }
                }
            }
            sink(block)?;
            at += n as i64;
        }
        Ok(())
    }
}

fn session_for_audio(path: &Path) -> Result<Session> {
    let s = Session::open(path)?;
    if s.recovery {
        return Err("Сначала восстановите незавершённый дубль в копии сессии".into());
    }
    Ok(s)
}

pub(crate) fn list(path: &Path) -> Result<()> {
    let s = Session::read_session(path, true)?;
    let tracks: Vec<_> = s
        .tracks
        .iter()
        .map(|t| {
            serde_json::json!({
                "id":t.id,"name":t.name,"regions":t.regions.len(),"muted":t.muted
            })
        })
        .collect();
    let doc = Document::parse(&s.xml)?;
    let buses: Vec<_> = child(doc.root_element(), "Routes")?
        .children()
        .filter(|r| r.has_tag_name("Route"))
        .filter_map(|r| {
            let info = r.children().find(|p| p.has_tag_name("PresentationInfo"))?;
            let flags = info.attribute("flags")?;
            let master = flags.split(',').any(|f| f == "MasterOut");
            if !master && !flags.split(',').any(|f| f == "AudioBus") {
                return None;
            }
            Some(serde_json::json!({
                "id": r.attribute("id")?, "name": r.attribute("name")?, "master": master
            }))
        })
        .collect();
    println!(
        "{}",
        serde_json::json!({"rate":s.rate,"recovery":s.recovery,"tracks":tracks,"buses":buses})
    );
    Ok(())
}

fn verify_inputs(s: &Session, path: &Path, sources: &[SourceVersion]) -> Result<()> {
    for version in sources {
        version
            .verify()
            .map_err(|e| format!("Звуковой источник изменён или недоступен · {e}"))?;
    }
    if path.canonicalize()? != s.file || !s.same_file(path)? {
        return Err("Сессия изменена во время рендера".into());
    }
    if recovery_pending(s.file.parent().ok_or("Нет папки сессии")?)? {
        return Err("Во время рендера появилась незавершённая запись".into());
    }
    Ok(())
}

fn destination(
    out: &Path,
    container: Container,
    encoding: Encoding,
) -> Result<tempfile::NamedTempFile> {
    let extensions: &[&str] = match (container, encoding) {
        (Container::Wav, _) => &["wav"],
        (Container::Aiff, Encoding::F32) => &["aifc"],
        (Container::Aiff, _) => &["aif", "aiff"],
        (Container::Caf, _) => &["caf"],
        (Container::Wave64, _) => &["w64"],
    };
    if !out
        .extension()
        .is_some_and(|x| extensions.iter().any(|e| x.eq_ignore_ascii_case(e)))
        || out.try_exists()?
    {
        return Err(format!("Выберите новый файл .{}", extensions[0]).into());
    }
    let dir = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(tempfile::NamedTempFile::new_in(dir)?)
}

/// The same signal point and quantum drive file export and loudness reports.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignalPoint {
    Playlist,
    Strip { local_spline: bool },
    Mix { local_spline: bool },
}

impl SignalPoint {
    fn reader(self, session: &Session, id: &str) -> Result<TrackReader> {
        match self {
            Self::Playlist => reader(session, id, None),
            Self::Strip { local_spline } => mix::Graph::prepare(session, id, false, local_spline),
            Self::Mix { local_spline } => mix::Graph::prepare(session, id, true, local_spline),
        }
    }

    fn annotate(self, report: &mut serde_json::Value) {
        let (point, local) = match self {
            Self::Playlist => return,
            Self::Strip { local_spline } => ("strip", local_spline),
            Self::Mix { local_spline } => ("mix", local_spline),
        };
        report["point"] = point.into();
        report["local_spline"] = local.into();
    }
}

pub(crate) struct Format {
    pub point: SignalPoint,
    pub container: Container,
    pub encoding: Encoding,
    pub bwf: bool,
    pub tpdf_seed: Option<u64>,
    pub normalize: Option<(f64, f64, Option<String>)>,
}

pub(crate) fn render(
    path: &Path,
    id: &str,
    out: &Path,
    range: Option<(i64, i64)>,
    format: Format,
) -> Result<()> {
    let s = session_for_audio(path)?;
    let mut playlist = format.point.reader(&s, id)?;
    let (start, end) = range.unwrap_or((0, playlist.end));
    let channels = playlist.channels;
    if start < 0 || end <= start {
        return Err("Нужен непустой диапазон".into());
    }
    if format.encoding == Encoding::F32 && format.tpdf_seed.is_some() {
        return Err("Дизеринг применим только к s16 и s24".into());
    }
    let spec = Spec {
        rate: s.rate,
        channels: channels.try_into()?,
        frames: (end - start) as u64,
        encoding: format.encoding,
        time_reference: format.bwf.then_some(start as u64),
        tpdf_seed: format.tpdf_seed,
    };
    if format.bwf && format.container != Container::Wav {
        return Err("Метка BWF поддерживается только в WAV и RF64".into());
    }
    let expected = spec.file_bytes_for(format.container)?;
    let mut temp = destination(out, format.container, spec.encoding)?;
    let mut normalization = format
        .normalize
        .map(|(target, ceiling, layout)| {
            levels::Normalization::prepare(
                &mut playlist,
                s.rate,
                (start, end),
                target,
                ceiling,
                layout.as_deref(),
            )
        })
        .transpose()?;
    let mut wav = WaveWriter::new_in(temp.as_file_mut(), spec, format.container)?;
    playlist.blocks((start, end), |pcm| {
        if let Some(n) = normalization.as_mut() {
            n.apply(pcm)?;
        }
        wav.write_interleaved(pcm)?;
        Ok(())
    })?;
    let report = wav.finish()?;
    temp.as_file().sync_all()?;
    if temp.as_file().metadata()?.len() != expected || report.frames != spec.frames {
        return Err("Неполный файл после рендера".into());
    }
    let layout = spec.verify_header(format.container, temp.as_file_mut())?;
    let name = match (format.container, spec.encoding) {
        (Container::Wav, _) if report.rf64 => "RF64",
        (Container::Wav, _) => "WAV",
        (Container::Aiff, Encoding::F32) => "AIFC",
        (Container::Aiff, _) => "AIFF",
        (Container::Caf, _) => "CAF",
        (Container::Wave64, _) => "Wave64",
    };
    let levels = normalization
        .map(|n| n.verify(temp.as_file_mut(), spec, layout))
        .transpose()?;
    verify_inputs(&s, path, &playlist.sources)?;
    temp.persist_noclobber(out)?;
    if let Some(levels) = levels {
        let mut result = serde_json::json!({"frames":report.frames,"rf64":report.rf64,"container":name,
            "saturated_samples":report.saturated_samples,"normalization":levels});
        format.point.annotate(&mut result);
        println!("{result}");
        return Ok(());
    }
    println!(
        "{} Гц · {} каналов · [{}, {}) · {} · {} {:?}{} · ограничено отсчётов {}",
        s.rate,
        channels,
        start,
        end,
        match format.point {
            SignalPoint::Mix {
                local_spline: false,
            } => "выход шины",
            SignalPoint::Mix { local_spline: true } => "выход шины · локальные сплайны",
            SignalPoint::Playlist => "до обработки дорожки",
            SignalPoint::Strip {
                local_spline: false,
            } => "выход дорожки до мастера",
            SignalPoint::Strip { local_spline: true } =>
                "выход дорожки до мастера · локальные сплайны",
        },
        name,
        spec.encoding,
        if format.bwf { " BWF" } else { "" },
        report.saturated_samples
    );
    Ok(())
}

#[test]
fn recheck_both_media_and_recovery_before_wav_publication() {
    use std::fs;
    let (_tmp, s) = crate::ardour::tests::fixture();
    let dir = s.file.parent().unwrap();
    let media = &s.regions[0].channels[0].file;
    let (_f, version) = SourceVersion::open(media).unwrap();
    let check = || verify_inputs(&s, &s.file, std::slice::from_ref(&version));
    assert!(check().is_err());
    fs::remove_file(dir.join("Studio.pending")).unwrap();
    check().unwrap();
    fs::write(dir.join("Take.reclog"), "started").unwrap();
    assert!(check().is_err());
    fs::remove_file(dir.join("Take.reclog")).unwrap();
    fs::write(&s.file, "changed").unwrap();
    assert!(check().is_err());
    fs::write(&s.file, s.xml.as_bytes()).unwrap();
    check().unwrap();
    fs::write(media, "changed").unwrap();
    assert!(check().is_err());
}
