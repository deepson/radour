// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Check, Pan, Xml, attr, child, controls, flag, id_number, nodes, one};
use std::collections::HashSet;

fn ports<'a>(route: Xml<'a>, direction: &str) -> Check<(Xml<'a>, usize)> {
    let io = one(
        nodes(route, "IO").filter(|n| n.attribute("direction") == Some(direction)),
        direction,
    )?;
    if attr(io, "default-type")? != "audio" {
        return Err(format!("Ожидаются аудиопорты {direction}"));
    }
    let mut first = None;
    let mut count = 0;
    for port in nodes(io, "Port") {
        let name = attr(port, "name")?;
        if attr(port, "type")? != "audio" || attr(port, "direction")? != direction {
            return Err(format!("Неоднородные порты {direction}, возможен MIDI"));
        }
        if name.is_empty() || first == Some(name) {
            return Err(format!("Повтор или пустое имя порта {direction}"));
        }
        first = Some(name);
        count += 1;
    }
    if !(1..=2).contains(&count) {
        return Err(format!(
            "Неподдерживаемое число портов {direction} · {count}"
        ));
    }
    Ok((io, count))
}

fn outputs(route: Xml<'_>, channels: usize) -> Check<(&str, usize)> {
    if nodes(route, "IO").count() != 2 {
        return Err("Неоднозначные входы или выходы дорожки".into());
    }
    let (_, inputs) = ports(route, "Input")?;
    let (output, outputs) = ports(route, "Output")?;
    // DiskIOProcessor keeps its channel count. Delivery can expand to the
    // output port count, but an implicit change of disk layout is unsafe.
    if channels != inputs || outputs < inputs {
        return Err(format!(
            "Не совпадают каналы плейлиста ({channels}), входов ({inputs}) и выходов ({outputs})"
        ));
    }
    Ok((attr(output, "name")?, outputs))
}

fn panner(main: Xml<'_>, channels: usize, name: &str, outputs: usize) -> Check<Pan> {
    if attr(main, "role")? != "Main"
        || flag(main, "own-output")?
        || name.is_empty()
        || attr(main, "output")? != name
        || nodes(main, "IO").next().is_some()
        || nodes(main, "Pannable").next().is_some()
    {
        return Err("Ожидается main-outs с выходами самой дорожки".into());
    }
    let shell = child(main, "PannerShell")?;
    // PannerShell::get_state only writes a nested Panner for sends.
    if !flag(shell, "linked-to-route")? || shell.children().any(|c| c.is_element()) {
        return Err("Неоднозначная панорама выхода PannerShell".into());
    }
    // PannerManager::select_panner prefers a matching user URI. For saved
    // version 7003, Stereo Balance has priority 25, Equal Power Stereo 20.
    let mode = match (channels, outputs, attr(shell, "user-panner")?) {
        (1, 1, "") => Pan::Bypass,
        (1, 2, "" | "http://ardour.org/plugin/panner_1in2out") => Pan::Mono,
        (2, 2, "" | "http://ardour.org/plugin/panner_balance") => Pan::Balance,
        (2, 2, "http://ardour.org/plugin/panner_2in2out") => Pan::Stereo,
        _ => {
            return Err(format!(
                "Неизвестный или несовместимый пэннер для {channels}→{outputs}"
            ));
        }
    };
    Ok(if flag(shell, "bypassed")? {
        Pan::Bypass
    } else {
        mode
    })
}

fn empty_triggers(proc: Xml<'_>) -> Check<()> {
    let triggers = child(proc, "Triggers")?;
    if attr(proc, "data-type")? != "audio"
        || triggers
            .children()
            .filter(|n| n.is_element())
            .any(|t| !t.has_tag_name("Trigger") || t.has_attribute("region"))
    {
        return Err("Запуск клипов через TriggerBox не поддерживается".into());
    }
    Ok(())
}

pub(super) fn processors(route: Xml<'_>, channels: usize) -> Check<(f32, f32, Pan, usize)> {
    // Route::setup_invisible_processors places the disk reader before
    // polarity and trim. A meter is transparent at any tap. An unassigned
    // trigger box may occur immediately after the reader.
    const ORDER: [&str; 6] = [
        "diskwriter",
        "diskreader",
        "polarity",
        "trim",
        "amp",
        "main-outs",
    ];
    let (name, outputs) = outputs(route, channels)?;
    let mut insert_ids = HashSet::new();
    let mut path = Vec::with_capacity(ORDER.len());
    let mut meter = false;
    let mut triggers = false;
    for proc in nodes(route, "Processor") {
        let kind = attr(proc, "type")?;
        let active = flag(proc, "active")?;
        if proc.has_attribute("use-user-latency") && flag(proc, "use-user-latency")? {
            return Err(format!(
                "У процессора {kind} задана пользовательская задержка"
            ));
        }
        if let Some(id) = proc.attribute("id")
            && !insert_ids.insert(id_number(id)?)
        {
            return Err("Повтор ID процессора".into());
        }
        if kind == "meter" && !meter {
            meter = true;
            continue;
        }
        if !active {
            // PluginInsert::bypass can still remap or silence channels.
            return Err(format!(
                "Не подтверждён сквозной проход отключённого процессора {kind}"
            ));
        }
        if kind == "triggerbox" && !triggers && ORDER.get(path.len()) == Some(&"polarity") {
            empty_triggers(proc)?;
            triggers = true;
            continue;
        }
        if ORDER.get(path.len()) != Some(&kind) {
            if ORDER.contains(&kind) || matches!(kind, "triggerbox" | "meter") {
                return Err(format!("Нарушен порядок процессоров или повторён {kind}"));
            }
            return Err(format!("Активный процессор {kind} не поддерживается"));
        }
        path.push(proc);
    }
    let [_, _, _, trim, amp, main] = path[..] else {
        return Err(format!(
            "В тракте отсутствует процессор {}",
            ORDER[path.len()]
        ));
    };
    Ok((
        controls::level(trim, true)?,
        controls::level(amp, false)?,
        panner(main, channels, name, outputs)?,
        outputs,
    ))
}
