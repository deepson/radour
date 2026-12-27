// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Check, Xml, attr, child, flag, id_number, nodes, one};

fn control<'a>(parent: Xml<'a>, name: &str) -> Check<Xml<'a>> {
    one(
        nodes(parent, "Controllable").filter(|c| c.attribute("name") == Some(name)),
        name,
    )
}

// PBD::string_to_float uses g_ascii_strtod, then casts to float. Parsing
// directly into f32 can differ at half-way values. Controllable::set_state
// also takes this path for pan controls before widening them to double.
fn value(c: Xml<'_>, lo: f32, hi: f32) -> Check<f32> {
    attr(c, "value")?
        .parse::<f64>()
        .ok()
        .map(|v| v as f32)
        .filter(|v| (lo..=hi).contains(v))
        .ok_or_else(|| {
            format!(
                "Значение {} вне диапазона {lo}…{hi}",
                c.attribute("name").unwrap_or("Controllable")
            )
        })
}

fn toggle(c: Xml<'_>) -> Check<bool> {
    match value(c, 0., 1.)? {
        0. => Ok(false),
        1. => Ok(true),
        _ => Err("Дробное значение переключателя дорожки".into()),
    }
}

fn solo(c: Xml<'_>) -> Check<()> {
    if toggle(c)?
        || flag(c, "self-solo")?
        || attr(c, "soloed-by-upstream")? != "0"
        || attr(c, "soloed-by-downstream")? != "0"
    {
        return Err("Состояние Solo может менять сигнал дорожки".into());
    }
    Ok(())
}

pub(super) fn independent(root: Xml<'_>, routes: Xml<'_>, route: Xml<'_>, id: &str) -> Check<()> {
    // MuteMaster also depends on the session's solo status. Other routes'
    // gains, inserts, mute points and output connections are outside the strip.
    solo(control(route, "solo")?)?;
    for name in ["solo-iso", "solo-safe"] {
        let c = control(route, name)?;
        let key = if name == "solo-iso" {
            "solo-isolated"
        } else {
            "solo-safe"
        };
        if toggle(c)? || flag(c, key)? {
            return Err(format!("Режим {name} не поддерживается"));
        }
    }
    let others = nodes(routes, "Route")
        .filter(|n| n.attribute("id") != Some(id))
        .chain(nodes(root, "VCAManager").flat_map(|m| nodes(m, "VCA")));
    for other in others {
        for c in nodes(other, "Controllable").filter(|c| c.attribute("name") == Some("solo")) {
            solo(c)?;
        }
        if nodes(other, "Automation")
            .flat_map(|a| nodes(a, "AutomationList"))
            .any(|n| {
                n.attribute("automation-id") == Some("solo") && n.attribute("state") != Some("Off")
            })
        {
            return Err("Автоматизация Solo другой дорожки может менять сигнал".into());
        }
    }
    let target = id_number(id)?;
    for g in nodes(root, "RouteGroups").flat_map(|g| nodes(g, "RouteGroup")) {
        for member in g
            .attribute("routes")
            .unwrap_or_default()
            .split_ascii_whitespace()
        {
            if id_number(member)? == target {
                return Err("Дорожка управляется группой RouteGroup".into());
            }
        }
    }
    if route
        .descendants()
        .any(|n| n.has_tag_name("masters") || n.has_tag_name("Master"))
    {
        return Err("Внешнее управление дорожкой через VCA не поддерживается".into());
    }
    Ok(())
}

pub(super) fn switches(route: Xml<'_>) -> Check<()> {
    for c in nodes(route, "Controllable") {
        match attr(c, "name")? {
            "solo" | "solo-iso" | "solo-safe" | "mute" | "phase" | "monitor" | "rec-enable"
            | "rec-safe" => {}
            other => return Err(format!("Неизвестный регулятор дорожки {other}")),
        }
    }
    let monitor = control(route, "monitor")?;
    match (value(monitor, 0., 3.)?, attr(monitor, "monitoring")?) {
        (0., "" | "MonitorAuto") | (2., "MonitorDisk") => {}
        _ => return Err("Нужен мониторинг Auto или Disk без подмешивания входа".into()),
    }
    if toggle(control(route, "rec-enable")?)? {
        return Err("Нужно снять готовность дорожки к записи".into());
    }
    Ok(())
}

pub(super) fn bus_switches(route: Xml<'_>, master: bool) -> Check<()> {
    for c in nodes(route, "Controllable") {
        match attr(c, "name")? {
            "solo" | "solo-iso" | "solo-safe" | "mute" | "phase" => {}
            "mastervolume" if master => {}
            other => return Err(format!("Неподдерживаемый регулятор шины {other:.64}")),
        }
    }
    if master {
        // Delivery::run applies this separate Amp between mute and pan.
        // Folding it into the fader changes the order of float operations.
        let volume = control(route, "mastervolume")?;
        if !flag(route, "volume-applies-to-output")?
            || attr(volume, "value")?.parse::<f64>() != Ok(1.)
            || volume.children().any(|n| n.is_element())
        {
            return Err("Нужен mastervolume=1 на выходе Master (volume-applies-to-output)".into());
        }
    }
    Ok(())
}

pub(super) fn polarity(route: Xml<'_>, channels: usize) -> Check<Vec<bool>> {
    let c = control(route, "phase")?;
    let bits = attr(c, "phase-invert")?;
    // PhaseControl serializes boost::dynamic_bitset with bit zero on the right.
    if bits.len() != channels || !bits.bytes().all(|b| matches!(b, b'0' | b'1')) {
        return Err("Маска phase-invert не соответствует числу каналов".into());
    }
    let mask = u8::from_str_radix(bits, 2).map_err(|_| "Неверная маска phase-invert")?;
    if value(c, 0., 3.)? != f32::from(mask) {
        return Err("Значение phase не совпадает с phase-invert".into());
    }
    Ok(bits.bytes().rev().map(|b| b == b'1').collect())
}

pub(super) fn mute_main(route: Xml<'_>) -> Check<bool> {
    let master = child(route, "MuteMaster")?;
    let muted = flag(master, "muted")?;
    if muted != toggle(control(route, "mute")?)? {
        return Err("Значения mute и MuteMaster не совпадают".into());
    }
    // Delivery::target_gain checks MuteMaster::Main at this tap.
    let points = attr(master, "mute-point")?;
    let mut main = false;
    if !points.is_empty() {
        for point in points.split(',') {
            match point {
                "Main" => main = true,
                "PreFader" | "PostFader" | "Listen" | "SurroundSend" => {}
                _ => return Err("Неизвестная точка mute-point".into()),
            }
        }
    }
    Ok(muted && main)
}

// ParameterDescriptor and stock max-gain define the same float bounds
// for Controllable and AutomationList.
pub(super) fn bounds(trim: bool) -> (f32, f32) {
    if trim { (0.1, 10.) } else { (0., 2.) }
}

pub(super) fn level(processor: Xml<'_>, trim: bool) -> Check<f32> {
    // Amp::set_state takes the first Controllable. Reject a second one even
    // under a different name.
    let c = child(processor, "Controllable")?;
    let (lo, hi) = bounds(trim);
    let name = if trim { "trimcontrol" } else { "gaincontrol" };
    if attr(c, "name")? != name {
        return Err(format!("Ожидается {name}"));
    }
    value(c, lo, hi)
}

pub(super) fn pan(route: Xml<'_>) -> Check<(f64, f64)> {
    let p = child(route, "Pannable")?;
    let position = value(control(p, "pan-azimuth")?, 0., 1.)?;
    let width = value(control(p, "pan-width")?, -1., 1.)?;
    for c in p.children().filter(|n| n.is_element()) {
        if c.has_tag_name("Automation") {
            continue;
        }
        if !c.has_tag_name("Controllable") {
            return Err("Неоднозначное состояние Pannable".into());
        }
        match attr(c, "name")? {
            "pan-azimuth" | "pan-width" => {}
            "pan-elevation" | "pan-frontback" | "pan-lfe" => {
                value(c, 0., 0.)?;
            }
            _ => return Err("Пространственная панорама не поддерживается".into()),
        }
    }
    Ok((f64::from(position), f64::from(width)))
}
