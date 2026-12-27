// SPDX-License-Identifier: GPL-3.0-or-later
//! Saved main-output processing only. Connections, dependency order and
//! per-port summation are resolved separately by the routing graph.
use super::{Check, Source, Xml, attr, chain, child, controls, flag, id_number, lookup, nodes};

fn kind(route: Xml<'_>) -> Check<Source> {
    let mut source = None;
    for name in attr(child(route, "PresentationInfo")?, "flags")?.split(',') {
        match name {
            "OrderSet" | "Hidden" => {}
            "MasterOut" if source.is_none() => source = Some(Source::Master),
            "AudioBus" if source.is_none() => source = Some(Source::Bus),
            _ => return Err("Нужна обычная шина AudioBus или MasterOut".into()),
        }
    }
    source.ok_or_else(|| "Отсутствует тип аудиошины".into())
}

fn session(root: Xml<'_>) -> Check<()> {
    for option in nodes(root, "Config").flat_map(|config| nodes(config, "Option")) {
        match option.attribute("name") {
            Some("session-monitoring")
                if !matches!(attr(option, "value")?, "" | "MonitorAuto" | "MonitorDisk") =>
            {
                return Err("Нужен мониторинг сессии Auto или Disk".into());
            }
            Some("use-surround-master" | "use-monitor-section") if flag(option, "value")? => {
                return Err("Микс с Surround или мониторной секцией не поддерживается".into());
            }
            _ => {}
        }
    }
    Ok(())
}

fn master<'a>(routes: Xml<'a>, target: u64) -> Check<Option<Xml<'a>>> {
    let mut master = None;
    for route in nodes(routes, "Route") {
        for info in nodes(route, "PresentationInfo") {
            for flag in info.attribute("flags").unwrap_or_default().split(',') {
                match flag {
                    "MonitorOut" | "SurroundMaster" => {
                        return Err("Выходы MonitorOut и SurroundMaster не поддерживаются".into());
                    }
                    "MasterOut" if master.is_some() => return Err("Неоднозначный MasterOut".into()),
                    "MasterOut" => master = Some(route),
                    _ => {}
                }
            }
        }
        for proc in nodes(route, "Processor") {
            if proc.attribute("type") == Some("listen") || proc.attribute("role") == Some("Listen")
            {
                return Err("Маршрут Listen не поддерживается".into());
            }
            // InternalReturn::run sums the buffers of InternalSend sources
            // independently of the visible main port connections.
            if proc.attribute("type") == Some("intsend")
                && id_number(attr(proc, "target")?)? == target
            {
                return Err("Входящий intsend добавляет сигнал вне основных портов".into());
            }
        }
    }
    Ok(master)
}

pub(super) fn selected<'a>(root: Xml<'a>, id: &str) -> Check<(Xml<'a>, Source)> {
    let (routes, route) = lookup(root, id)?;
    let source = kind(route)?;
    if !flag(route, "active")?
        || attr(route, "default-type")? != "audio"
        || [
            "audio-playlist",
            "midi-playlist",
            "mode",
            "phase-invert",
            "route-group",
        ]
        .iter()
        .any(|key| route.has_attribute(*key))
        || nodes(route, "freeze-info").next().is_some()
        || attr(route, "disk-io-point")? != "DiskIOPreFader"
    {
        return Err("Нужна активная аудиошина без плейлиста и группы".into());
    }
    if route.has_attribute("denormal-protection") && flag(route, "denormal-protection")? {
        return Err("Добавление шума защиты от денормализации не поддерживается".into());
    }
    if !matches!(
        attr(route, "meter-point")?,
        "MeterInput" | "MeterPreFader" | "MeterPostFader" | "MeterOutput" | "MeterCustom"
    ) {
        return Err("Неизвестная точка измерения шины".into());
    }
    session(root)?;
    let master = master(routes, id_number(id)?)?;
    let strict = flag(route, "strict-io")?;
    if source == Source::Master && !strict {
        return Err("Для Master требуется strict-io".into());
    }
    if source != Source::Master && route.has_attribute("volume-applies-to-output") {
        return Err("Отдельная выходная громкость допустима только на Master".into());
    }
    // Route::try_configure_processors forces strict main outputs to match
    // input width, with at least the master's input count on other buses.
    if strict {
        let (_, inputs) = chain::ports(route, "Input")?;
        let (_, outputs) = chain::ports(route, "Output")?;
        let required = match master {
            Some(other) if other != route => inputs.max(chain::ports(other, "Input")?.1),
            _ => inputs,
        };
        if outputs != required {
            return Err("Число выходов не соответствует strict-io шины".into());
        }
    }
    controls::independent(root, routes, route, id)?;
    Ok((route, source))
}

pub(super) fn processor(proc: Xml<'_>, kind: &str) -> Check<()> {
    if kind == "main-outs" {
        if !flag(proc, "own-input")? || proc.has_attribute("input") {
            return Err("Отдельный вход main-outs не поддерживается".into());
        }
    } else if [
        "input",
        "output",
        "target",
        "role",
        "own-input",
        "own-output",
    ]
    .iter()
    .any(|key| proc.has_attribute(*key))
    {
        return Err(format!("Сторонняя маршрутизация в процессоре {kind:.64}"));
    }
    for node in proc.children().filter(|n| n.is_element()) {
        match (kind, node.tag_name().name()) {
            ("main-outs", "PannerShell") | ("amp" | "trim", "Controllable" | "Automation") => {}
            _ => {
                return Err(format!(
                    "Неизвестная обработка внутри процессора {kind:.64}"
                ));
            }
        }
    }
    Ok(())
}
