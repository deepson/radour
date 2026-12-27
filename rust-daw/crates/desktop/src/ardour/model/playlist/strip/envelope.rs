// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    Check, Envelope, Levels, Pan, PanLevels, Xml, attr, child, controls, id_number, nodes, one,
};
use std::collections::HashSet;

// PreparedCurve uses doubles for absolute time. Only adjacent integers up
// through this limit can be distinguished at every position.
const MAX_TICK: i64 = (1_i64 << 53) - 1;

fn tick(word: &str) -> Check<i64> {
    word.strip_prefix('a')
        .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
        .filter(|&t| t <= MAX_TICK)
        .ok_or_else(|| "Ожидается точная позиция AudioTime в тиках".into())
}

fn ordinate(word: &str) -> Option<f64> {
    // PBD::string_to_double rejects ERANGE. Rust parses underflow as a
    // subnormal or zero, so distinguish it from an intentional zero.
    let y = word.parse::<f64>().ok()?;
    if y.is_subnormal()
        || y == 0.
            && word
                .bytes()
                .take_while(|c| !matches!(c, b'e' | b'E'))
                .any(|c| matches!(c, b'1'..=b'9'))
    {
        return None;
    }
    Some(y)
}

enum Parameter {
    Level { trim: bool },
    Position,
    Width,
    Hidden,
}

fn events(list: Xml<'_>, parameter: Parameter, budget: &mut usize) -> Check<Envelope> {
    if attr(list, "time-domain")? != "AudioTime" {
        return Err("Для автоматизации требуется AudioTime".into());
    }
    let mode = match attr(list, "interpolation-style")? {
        "Linear" => "linear",
        "Curved" if !matches!(parameter, Parameter::Hidden) => "spline",
        "Discrete" if !matches!(parameter, Parameter::Hidden) => "step",
        "Exponential" if matches!(parameter, Parameter::Level { .. }) => "gain",
        "Logarithmic" if matches!(parameter, Parameter::Level { .. }) => "log",
        _ => return Err("Неподдерживаемая интерполяция для этого параметра Ardour".into()),
    };
    let mut envelope = Envelope {
        ticks: Vec::new(),
        mode: mode.into(),
    };
    let mut children = list
        .children()
        .filter(|n| !n.is_text() || n.text().is_some_and(|s| !s.trim().is_empty()));
    let Some(payload) = children.next() else {
        // AutomationList::state omits events when empty. Play stays active,
        // and Evoral::Curve::_get_vector fills with descriptor.normal.
        return Ok(envelope);
    };
    let (lo, hi) = match parameter {
        Parameter::Level { trim } => controls::bounds(trim),
        Parameter::Position => (0., 1.),
        Parameter::Width => (-1., 1.),
        Parameter::Hidden => return Err("Скрытый параметр панорамы содержит автоматизацию".into()),
    };
    // AutomationList::deserialize_events takes only the first content
    // node. Reject split payloads instead of silently dropping a suffix.
    if !payload.has_tag_name("events") || children.next().is_some() {
        return Err("Неоднозначное содержимое AutomationList".into());
    }
    let text = payload
        .first_child()
        .filter(|n| n.is_text() && n.next_sibling().is_none())
        .and_then(|n| n.text())
        .ok_or("Неоднозначное содержимое events")?;
    let mut words = text.split_ascii_whitespace();
    // Counting is bounded even when a corrupt payload consists of millions
    // of tiny tokens. Stop after the first pair over the shared allowance.
    let count = words.clone().take(2 * (*budget + 1)).count();
    if count == 0 || !count.is_multiple_of(2) {
        return Err("Ожидаются пары времени и уровня автоматизации".into());
    }
    let points = count / 2;
    *budget = budget
        .checked_sub(points)
        .ok_or("Слишком много точек огибающих")?;
    let ticks = &mut envelope.ticks;
    ticks
        .try_reserve_exact(points)
        .map_err(|_| "Недостаточно памяти для огибающей")?;
    // Ardour reads each ordinate as a double, then clamps it to the
    // descriptor's float limits. Reject values that would need clamping.
    let bounds = f64::from(lo)..=f64::from(hi);
    while let Some(time) = words.next() {
        let t = tick(time)?;
        let value = words
            .next()
            .and_then(ordinate)
            .ok_or("Некорректное значение огибающей")?;
        if ticks.last().is_some_and(|&(prev, _)| t <= prev)
            || !bounds.contains(&value)
            || mode == "log" && value as f32 <= 0.
        {
            return Err("Некорректная точка огибающей".into());
        }
        ticks.push((t, value));
    }
    Ok(envelope)
}

fn pan_group(
    route: Xml<'_>,
    automation: Xml<'_>,
    pan: Pan,
    budget: &mut usize,
) -> Check<PanLevels> {
    // Pannable::control_auto_state_changed propagates each state to the
    // other four lists. Mixed states would depend on XML load order.
    const NAMES: [&str; 5] = [
        "pan-azimuth",
        "pan-width",
        "pan-elevation",
        "pan-frontback",
        "pan-lfe",
    ];
    if pan == Pan::Bypass {
        return Err("Нельзя воспроизвести автоматизацию при отключённой панораме".into());
    }
    let pannable = child(route, "Pannable")?;
    if child(pannable, "Automation")? != automation
        || automation.children().filter(|n| n.is_element()).count() != NAMES.len()
    {
        return Err("Нужна группа пяти списков автоматизации Pannable".into());
    }
    let mut result = PanLevels::default();
    for name in NAMES {
        one(
            nodes(pannable, "Controllable").filter(|c| c.attribute("name") == Some(name)),
            name,
        )?;
        let list = one(
            nodes(automation, "AutomationList")
                .filter(|n| n.attribute("automation-id") == Some(name)),
            name,
        )?;
        if attr(list, "state")? != "Play" {
            return Err("Для автоматизации у всех списков Pannable нужен Play".into());
        }
        // 1in2out and Stereo Balance read only azimuth. 2in2out reads
        // both curves regardless of point count, never the manual values.
        match name {
            "pan-azimuth" => result.position = Some(events(list, Parameter::Position, budget)?),
            "pan-width" if pan == Pan::Stereo => {
                result.width = Some(events(list, Parameter::Width, budget)?)
            }
            _ => {
                events(list, Parameter::Hidden, budget)?;
            }
        }
    }
    Ok(result)
}

pub(super) fn read(
    route: Xml<'_>,
    allow_levels: bool,
    pan: Option<Pan>,
    mut budget: usize,
) -> Check<(Levels, PanLevels)> {
    // A stock 7003 track in the reference sessions has 15 lists. Bound
    // metadata even if a file introduces many distinct inactive controls.
    const MAX_LISTS: usize = 64;
    let mut parameters = HashSet::new();
    let mut ids = HashSet::new();
    let mut levels = Levels::default();
    let mut active_pan = None;
    for list in route
        .descendants()
        .filter(|n| n.has_tag_name("AutomationList"))
    {
        let name = attr(list, "automation-id")?;
        let automation = list
            .parent_element()
            .filter(|p| p.has_tag_name("Automation"))
            .ok_or("Неоднозначная автоматизация дорожки")?;
        if parameters.len() >= MAX_LISTS
            || !parameters.insert(name)
            || list
                .attribute("id")
                .map(id_number)
                .transpose()?
                .is_some_and(|id| !ids.insert(id))
        {
            return Err("Повтор или избыток списков автоматизации дорожки".into());
        }
        match (list.attribute("state"), pan) {
            (Some("Off"), _) => continue,
            (Some("Play"), _) if allow_levels && matches!(name, "gain" | "trim") => {}
            (Some("Play"), Some(kind)) if name.starts_with("pan-") => {
                if active_pan
                    .replace((automation, kind))
                    .is_some_and(|(prev, _)| prev != automation)
                {
                    return Err("Несколько групп автоматизации панорамы".into());
                }
                continue;
            }
            _ => return Err(format!("Требуется отключить автоматизацию {name:.64}")),
        }
        // Processor::set_state reads its own Automation child. The validated
        // chain contains exactly one active processor of either type.
        let trim = name == "trim";
        let kind = if trim { "trim" } else { "amp" };
        let owner = automation
            .parent_element()
            .filter(|p| {
                p.has_tag_name("Processor")
                    && p.parent_element() == Some(route)
                    && p.attribute("type") == Some(kind)
            })
            .ok_or_else(|| format!("Автоматизация {name} должна принадлежать процессору {kind}"))?;
        if child(owner, "Automation")? != automation
            || automation.children().any(|n| n.is_element() && n != list)
        {
            return Err(format!("Неоднозначная автоматизация {name}"));
        }
        let target = if trim {
            &mut levels.trim
        } else {
            &mut levels.gain
        };
        *target = Some(events(list, Parameter::Level { trim }, &mut budget)?);
    }
    let panning = match active_pan {
        Some((group, kind)) => pan_group(route, group, kind, &mut budget)?,
        None => PanLevels::default(),
    };
    Ok((levels, panning))
}
