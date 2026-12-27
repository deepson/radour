// SPDX-License-Identifier: GPL-3.0-or-later
//! Saved-session analysis. Read exactly the same signal as the
//! independent renderer, including its block boundaries and version checks.
use super::*;
use daw_lab_audio::loudness::edges::{EdgeAnalyzer, EdgeSettings};
use daw_lab_audio::loudness::profile::{LoudnessProfile, ProfilePoint};
use daw_lab_audio::loudness::{ChannelRole, LoudnessMeter, LoudnessReport};
use serde_json::json;

fn roles(layout: &str, channels: usize) -> Result<Vec<ChannelRole>> {
    use ChannelRole::*;
    let roles = layout
        .split(',')
        .map(|r| match r {
            "F" => Ok(Front),
            "S" => Ok(Surround),
            "LFE" => Ok(Lfe),
            _ => Err("Нужны роли F, S или LFE через запятую"),
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if roles.len() != channels || roles.iter().all(|role| *role == Lfe) {
        return Err("Проверьте роли каналов и их количество".into());
    }
    Ok(roles)
}

fn meter(rate: u32, channels: usize, layout: Option<&str>) -> Result<LoudnessMeter> {
    if let Some(layout) = layout {
        Ok(LoudnessMeter::with_roles(rate, &roles(layout, channels)?)?)
    } else {
        Ok(LoudnessMeter::new(rate, channels.try_into()?)?)
    }
}

fn measure(
    reader: &mut TrackReader,
    rate: u32,
    layout: Option<&str>,
    span: (i64, i64),
) -> Result<LoudnessReport> {
    let mut meter = meter(rate, reader.channels, layout)?;
    reader.blocks(span, |data| {
        meter.push_interleaved(data)?;
        Ok(())
    })?;
    Ok(meter.finish())
}

fn profile_line(output: &mut impl std::io::Write, p: ProfilePoint) -> std::io::Result<()> {
    writeln!(
        output,
        "{}",
        json!({
            "start":p.start,"end":p.end,"partial":p.partial,
            "momentary_lufs":p.momentary_lufs,"short_term_lufs":p.short_term_lufs,
            "sample_peak_dbfs":p.sample_peak_dbfs,"peak_frame":p.peak_frame,
            "peak_channel":p.peak_channel,"full_scale_samples":p.full_scale_samples
        })
    )
}

pub(crate) fn analyze(
    point: SignalPoint,
    path: &Path,
    id: &str,
    range: Option<(i64, i64)>,
    layout: Option<&str>,
    profile: Option<&Path>,
    edges: Option<(&str, Option<f32>)>,
) -> Result<()> {
    let s = session_for_audio(path)?;
    let mut playlist = point.reader(&s, id)?;
    let span = range.unwrap_or((0, playlist.end));
    let mut meter = meter(s.rate, playlist.channels, layout)?;
    let mut edge_meter = edges
        .map(|(preset, threshold)| -> Result<EdgeAnalyzer> {
            let mut settings = match preset {
                "strict" => EdgeSettings::default(),
                "voice" => EdgeSettings::voice(s.rate),
                _ => return Err("Неизвестный режим определения границ".into()),
            };
            if let Some(value) = threshold {
                settings.threshold_dbfs = value
            }
            Ok(EdgeAnalyzer::new(
                s.rate,
                playlist.channels.try_into()?,
                settings,
            )?)
        })
        .transpose()?;
    let mut analyze_block = |block: &mut [f32]| -> Result<()> {
        meter.push_interleaved(block)?;
        if let Some(s) = edge_meter.as_mut() {
            s.push_interleaved(block)?;
        }
        Ok(())
    };
    let mut output = None;
    let mut summary = None;
    if let Some(target) = profile {
        if !target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
            || target.try_exists()?
        {
            return Err("Для профиля выберите новый файл .jsonl".into());
        }
        let start = span.0.try_into()?;
        let mut sampler = if let Some(layout) = layout {
            LoudnessProfile::with_roles(s.rate, &roles(layout, playlist.channels)?, start)?
        } else {
            LoudnessProfile::new(s.rate, playlist.channels.try_into()?, start)?
        };
        let dir = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        {
            use std::io::{BufWriter, Write};
            let mut writer = BufWriter::new(temp.as_file_mut());
            playlist.blocks(span, |block| {
                analyze_block(block)?;
                let mut status = Ok(());
                sampler.push_interleaved(block, |point| {
                    if status.is_ok() {
                        status = profile_line(&mut writer, point);
                    }
                })?;
                status?;
                Ok(())
            })?;
            let mut status = Ok(());
            let p = sampler.finish(|point| status = profile_line(&mut writer, point));
            status?;
            writer.flush()?;
            summary = Some(
                json!({"points":p.points,"peak_frame":p.peak_frame,"peak_channel":p.peak_channel,
                "sample_peak_dbfs":p.sample_peak_dbfs,"full_scale_samples":p.full_scale_samples}),
            );
        }
        temp.as_file().sync_all()?;
        output = Some((temp, target));
    } else {
        playlist.blocks(span, analyze_block)?;
    }
    let report = meter.finish();
    let mut result = json!({"track":id,"start":span.0,"end":span.1,"point":"playlist","layout":layout,"levels":report});
    point.annotate(&mut result);
    if matches!(point, SignalPoint::Mix { .. }) {
        result.as_object_mut().unwrap().remove("track");
        result["bus"] = id.into();
    }
    if let (Some(edge_meter), Some((preset, _))) = (edge_meter, edges) {
        let edges = edge_meter.finish()?;
        let absolute = |start: u64, end: u64| -> Result<[u64; 2]> {
            let origin = u64::try_from(span.0)?;
            Ok([
                origin.checked_add(start).ok_or("Слишком позднее начало")?,
                origin.checked_add(end).ok_or("Слишком поздний конец")?,
            ])
        };
        let signal = edges
            .signal_start
            .zip(edges.signal_end)
            .map(|(start, end)| absolute(start, end))
            .transpose()?;
        let keep = edges
            .plan
            .as_ref()
            .map(|plan| absolute(plan.source_start, plan.source_end))
            .transpose()?;
        result["edges"] =
            json!({"preset":preset,"signal_range":signal,"keep_range":keep,"report":edges});
    }
    verify_inputs(&s, path, &playlist.sources)?;
    if let Some((temp, target)) = output {
        temp.persist_noclobber(target)?;
    }
    if let Some(summary) = summary {
        result["profile"] = summary;
    }
    println!("{result}");
    Ok(())
}

pub(crate) fn list_takes(path: &Path, id: &str) -> Result<()> {
    let s = Session::read_session(path, true)?;
    let track = s
        .tracks
        .iter()
        .find(|t| t.id == id)
        .ok_or("Нет аудиодорожки с таким ID")?;
    let takes = s.regions[track.regions.clone()].iter().map(|r|{
        json!({"id":r.id, "name":r.name, "start":s.start(r), "frames":r.frames, "channels":r.channels.len(), "muted":r.state.muted})
    }).collect::<Vec<_>>();
    println!(
        "{}",
        json!({"track":id,"rate":s.rate,"recovery":s.recovery,"regions":takes})
    );
    Ok(())
}

// Open the explicitly named placement only. Playback layers and mute state
// must not turn a rejected take into a silent audition, or mix in its neighbor.
fn take(s: &Session, region: &str) -> Result<(TrackReader, (i64, i64))> {
    let (track, r) = s
        .tracks
        .iter()
        .find_map(|t| {
            s.regions[t.regions.clone()]
                .iter()
                .find(|r| r.id == region)
                .map(|r| (t, r))
        })
        .ok_or("Дубль с таким ID не найден")?;
    let playlist = reader(s, &track.id, Some(region))?;
    let start = i64::try_from(s.start(r))?;
    let end = playlist.end;
    Ok((playlist, (start, end)))
}

fn listen(
    src: &mut TrackReader,
    rate: u32,
    span: (i64, i64),
    gain: f64,
    mut output: Option<&mut WaveWriter<&mut File>>,
) -> Result<LoudnessReport> {
    let mut meter = meter(rate, src.channels, None)?;
    let mut scratch = vec![0.0; src.channels * PAGE];
    src.blocks(span, |data| {
        let block = &mut scratch[..data.len()];
        for (x, y) in data.iter().zip(block.iter_mut()) {
            *y = (f64::from(*x) * gain) as f32;
        }
        meter.push_interleaved(block)?;
        if let Some(w) = output.as_mut() {
            w.write_interleaved(block)?;
        }
        Ok(())
    })?;
    Ok(meter.finish())
}

pub(crate) fn compare(
    path: &Path,
    ids: [&str; 2],
    fps: [u32; 2],
    ceiling: Option<f64>,
    out: Option<&Path>,
) -> Result<()> {
    use daw_lab_audio::loudness::compare;
    if ids[0] == ids[1] {
        return Err("Для сравнения нужны два разных ID регионов".into());
    }
    if ceiling.is_some_and(|db| !(-60.0..=0.0).contains(&db)) {
        return Err("Предел true peak должен быть от −60 до 0 дБТП".into());
    }
    let s = session_for_audio(path)?;
    let (mut a, first) = take(&s, ids[0])?;
    let (mut b, second) = take(&s, ids[1])?;
    let before_a = measure(&mut a, s.rate, None, first)?;
    let before_b = measure(&mut b, s.rate, None, second)?;
    let plan = compare::plan(&before_a, &before_b, fps, ceiling)?;
    let gap = u64::from(s.rate) / 2;
    let frames = plan.a.frames + gap + plan.b.frames;
    let spec = Spec {
        channels: a.channels.try_into()?,
        rate: s.rate,
        encoding: Encoding::F32,
        frames,
        time_reference: None,
        tpdf_seed: None,
    };
    let mut temp = out
        .map(|o| destination(o, Container::Wav, Encoding::F32))
        .transpose()?;
    let mut wav = temp
        .as_mut()
        .map(|t| WaveWriter::new(t.as_file_mut(), spec))
        .transpose()?;
    let after_a = listen(&mut a, s.rate, first, plan.a.gain_linear, wav.as_mut())?;
    if let Some(w) = wav.as_mut() {
        let silence = [0.0; PAGE];
        let mut left = gap as usize * usize::from(plan.channels);
        while left > 0 {
            let n = left.min(PAGE);
            w.write_interleaved(&silence[..n])?;
            left -= n;
        }
    }
    let after_b = listen(&mut b, s.rate, second, plan.b.gain_linear, wav.as_mut())?;
    let measured = plan.verify(&after_a, &after_b)?;
    if let Some(w) = wav {
        w.finish()?;
    }
    if measured.ceiling_met == Some(false) {
        return Err("После выравнивания превышен заданный предел true peak".into());
    }
    if let Some(t) = temp.as_ref() {
        t.as_file().sync_all()?;
        if t.as_file().metadata()?.len() != spec.file_bytes()? {
            return Err("Не удалось полностью записать оба дубля".into());
        }
    }
    verify_inputs(&s, path, &a.sources)?;
    for v in &b.sources {
        v.verify()?;
    }
    if let (Some(t), Some(output)) = (temp, out) {
        t.persist_noclobber(output)?;
    }
    let audition = out.map(|_| json!({"frames":frames,"gap":gap,"start_b":plan.a.frames+gap}));
    println!(
        "{}",
        json!({"regions":ids,"point":"isolated_region","positions":[first,second],
        "plan":plan,"verification":measured,"audition":audition})
    );
    Ok(())
}

pub(super) struct Normalization {
    plan: daw_lab_audio::loudness::normalize::NormalizationPlan,
    meter: LoudnessMeter,
    layout: Option<String>,
}

impl Normalization {
    pub(super) fn prepare(
        input: &mut TrackReader,
        rate: u32,
        range: (i64, i64),
        target: f64,
        ceiling: f64,
        layout: Option<&str>,
    ) -> Result<Self> {
        use daw_lab_audio::loudness::normalize;
        if ![target, ceiling].into_iter().all(|v| v > -70.0 && v <= 0.0) {
            return Err("Для LUFS и dBTP нужны числа больше −70 и не выше нуля".into());
        }
        let mut original = meter(rate, input.channels, layout)?;
        input.blocks(range, |block| {
            original.push_interleaved(block)?;
            Ok(())
        })?;
        let plan = normalize::plan(original, target, ceiling)?;
        Ok(Self {
            plan,
            meter: meter(rate, input.channels, layout)?,
            layout: layout.map(str::to_owned),
        })
    }
    pub(super) fn apply(&mut self, data: &mut [f32]) -> Result<()> {
        self.plan.apply(data)?;
        self.meter.push_interleaved(data)?;
        Ok(())
    }
    pub(super) fn verify(
        self,
        file: &mut File,
        spec: Spec,
        wave: daw_lab_audio::wave::WaveLayout,
    ) -> Result<serde_json::Value> {
        use daw_lab_audio::loudness::normalize::TARGET_TOLERANCE_LU;
        // The gain-only contract is for Float32. Re-read the actual encoded
        // signal separately, including integer rounding and seeded dither.
        let float = self.meter.finish();
        let verification = self.plan.verify(&float)?;
        let channels = usize::from(spec.channels);
        let mut encoded = meter(spec.rate, channels, self.layout.as_deref())?;
        let mut samples = vec![0.; PAGE * channels];
        let mut bytes = vec![0; wave.scratch_bytes(PAGE).ok_or("Размер PCM")?];
        let mut at = 0;
        while at < spec.frames {
            let n = (spec.frames - at).min(PAGE as u64) as usize;
            let block = &mut samples[..n * channels];
            wave.read_interleaved(file, at, block, &mut bytes)?;
            encoded.push_interleaved(block)?;
            at += n as u64;
        }
        let output = encoded.finish();
        let peak = output
            .true_peak_dbtp
            .ok_or("Нет измеримого пика после экспорта")?;
        let level = output
            .integrated_lufs
            .ok_or("Не удалось измерить громкость после экспорта")?;
        if peak > self.plan.ceiling_dbtp {
            return Err(
                "Кодирование превысило предел true peak. Снизьте уровень или выберите Float32"
                    .into(),
            );
        }
        let delta = level - self.plan.target_lufs;
        if delta > TARGET_TOLERANCE_LU
            || (level - float.integrated_lufs.ok_or("Нет исходного уровня")?).abs()
                > TARGET_TOLERANCE_LU
        {
            return Err("Кодирование изменило громкость более чем на 0,01 LU. Выберите более высокую разрядность".into());
        }
        if spec.encoding == Encoding::F32 && output != float {
            return Err("Измерения сохранённого Float32 разошлись с рендером".into());
        }
        Ok(
            json!({"plan":self.plan,"float_verification":verification,"encoded":output,
            "encoded_target_error_lu":delta,"encoded_target_met":delta.abs()<=TARGET_TOLERANCE_LU,
            "encoded_headroom_db":self.plan.ceiling_dbtp-peak,"layout":self.layout}),
        )
    }
}
