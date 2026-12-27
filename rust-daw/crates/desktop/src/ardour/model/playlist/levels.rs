// SPDX-License-Identifier: GPL-3.0-or-later
//! Saved-session analysis. Read exactly the same raw pre-strip PCM as the
//! independent renderer, including its block boundaries and version checks.
use super::*;
use daw_lab_audio::loudness::{ChannelRole, LoudnessMeter, LoudnessReport};
use serde_json::json;

fn meter(rate: u32, channels: usize, layout: Option<&str>) -> Result<LoudnessMeter> {
    use ChannelRole::*;
    if let Some(layout) = layout {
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
        Ok(LoudnessMeter::with_roles(rate, &roles)?)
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

pub(crate) fn analyze(
    path: &Path,
    id: &str,
    range: Option<(i64, i64)>,
    layout: Option<&str>,
) -> Result<()> {
    let s = session_for_audio(path)?;
    let mut playlist = reader(&s, id, None)?;
    let span = range.unwrap_or((0, playlist.end));
    let report = measure(&mut playlist, s.rate, layout, span)?;
    verify_inputs(&s, path, &playlist.sources)?;
    println!(
        "{}",
        json!({"track":id,"start":span.0,"end":span.1,"point":"playlist","layout":layout,"levels":report})
    );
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
    mut output: Option<&mut hound::WavWriter<BufWriter<&mut File>>>,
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
            for &sample in block.iter() {
                w.write_sample(sample)?;
            }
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
    let mut temp = if let Some(out) = out {
        Some(destination(out, frames, a.channels)?)
    } else {
        None
    };
    let mut wav = temp
        .as_mut()
        .map(|t| float_writer(t.as_file_mut(), s.rate, a.channels))
        .transpose()?;
    let after_a = listen(&mut a, s.rate, first, plan.a.gain_linear, wav.as_mut())?;
    if let Some(w) = wav.as_mut() {
        for _ in 0..gap * u64::from(plan.channels) {
            w.write_sample(0f32)?;
        }
    }
    let after_b = listen(&mut b, s.rate, second, plan.b.gain_linear, wav.as_mut())?;
    let measured = plan.verify(&after_a, &after_b)?;
    wav.map(hound::WavWriter::finalize).transpose()?;
    if measured.ceiling_met == Some(false) {
        return Err("После выравнивания превышен заданный предел true peak".into());
    }
    if let Some(t) = temp.as_ref() {
        t.as_file().sync_all()?;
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
