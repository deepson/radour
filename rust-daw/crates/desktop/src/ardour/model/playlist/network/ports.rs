// SPDX-License-Identifier: GPL-3.0-or-later
//! Index both halves of each internal connection before walking upstream.
//! An output-only edge can otherwise inject sound into a seemingly empty bus.

use super::{Route, Xml, attr, one, valid_id};
use std::collections::{HashMap, HashSet};

const MAX_ROUTES: usize = 4096;
const MAX_PORTS: usize = 32768;
const MAX_CONNECTIONS: usize = 131072;

struct Port<'a, 'xml> {
    xml: Xml<'a, 'xml>,
    route: usize,
    channel: usize,
    input: bool,
}

type Ports<'a, 'xml> = HashMap<&'a str, Port<'a, 'xml>>;

fn register<'a, 'xml>(
    xml: Xml<'a, 'xml>,
    index: usize,
    ports: &mut Ports<'a, 'xml>,
    ids: &mut HashSet<&'a str>,
) -> Result<Route<'a, 'xml>, String> {
    let id = attr(xml, "id")?;
    let name = attr(xml, "name")?.replace(':', "-"); // IO::legalize_io_name
    if !valid_id(id) || !ids.insert(id) {
        return Err("Некорректный или повторяющийся ID маршрута".into());
    }
    if attr(xml, "version")? != "7003" {
        return Err(format!("Маршрут {id} записан в неподдерживаемом формате"));
    }
    let mut plain_audio = attr(xml, "default-type")? == "audio";
    let (mut inputs, mut outputs) = (None, None);
    for io in xml.children().filter(|n| n.has_tag_name("IO")) {
        let io_id = attr(io, "id")?;
        if !valid_id(io_id)
            || !ids.insert(io_id)
            || io.has_attribute("connection")
            || io.has_attribute("ignore-name")
            || attr(io, "name")? != name
        {
            return Err(format!("Неоднозначный блок IO маршрута {id}"));
        }
        let direction = attr(io, "direction")?;
        let (width, suffix) = match direction {
            "Input" => (&mut inputs, "audio_in"),
            "Output" => (&mut outputs, "audio_out"),
            _ => return Err(format!("Неизвестное направление IO маршрута {id}")),
        };
        plain_audio &= attr(io, "default-type")? == "audio";
        // IO::create_ports allocates channels 1..N. IO::set_port_state then
        // looks them up by name, not by their position among XML siblings.
        let mut channels = Vec::new();
        for port in io.children().filter(Xml::is_element) {
            if !port.has_tag_name("Port") || attr(port, "direction")? != direction {
                return Err(format!("Некорректный порт IO маршрута {id}"));
            }
            if ports.len() + channels.len() >= MAX_PORTS {
                return Err("Слишком много портов".into());
            }
            let key = attr(port, "name")?;
            if key.contains(':') || key.len() > 256 {
                return Err(format!("Недопустимое имя порта маршрута {id}"));
            }
            channels.push((key, port));
        }
        if width.replace(channels.len()).is_some() {
            return Err(format!("Повтор IO {direction} маршрута {id}"));
        }
        channels.sort_unstable_by_key(|&(key, _)| key);
        for (channel, (key, port)) in channels.into_iter().enumerate() {
            plain_audio &=
                attr(port, "type")? == "audio" && key == format!("{name}/{suffix} {}", channel + 1);
            if ports
                .insert(
                    key,
                    Port {
                        xml: port,
                        route: index,
                        channel,
                        input: direction == "Input",
                    },
                )
                .is_some()
            {
                return Err(format!("Повтор имени порта {key}"));
            }
        }
    }
    let (Some(inputs), Some(outputs)) = (inputs, outputs) else {
        return Err(format!("У маршрута {id} нет пары входного и выходного IO"));
    };
    Ok(Route {
        xml,
        id,
        inputs: vec![Vec::new(); inputs],
        outputs,
        plain_audio,
        external_input: false,
        receives_aux: false,
    })
}

pub(super) fn read<'a, 'xml>(root: Xml<'a, 'xml>) -> Result<Vec<Route<'a, 'xml>>, String> {
    let mut routes = Vec::new();
    let mut ports = HashMap::new();
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut aux = HashSet::new();
    for route in one(root, "Routes")?.children().filter(Xml::is_element) {
        if !route.has_tag_name("Route") || routes.len() >= MAX_ROUTES {
            return Err("Неверная секция Routes или превышен лимит маршрутов".into());
        }
        let name = attr(route, "name")?;
        // Dummy's port-name limit includes the client prefix and channel suffix.
        // Do not guess which truncated name would get registered.
        if name.len() > 224 || !names.insert(name) {
            return Err("Имя маршрута слишком длинное или повторяется".into());
        }
        for p in route.children().filter(|n| n.has_tag_name("Processor")) {
            if p.attribute("type") == Some("intsend") {
                let target = attr(p, "target")?;
                if !valid_id(target) {
                    return Err("Недопустимый адрес внутреннего посыла".into());
                }
                aux.insert(target);
            }
        }
        routes.push(register(route, routes.len(), &mut ports, &mut ids)?);
    }
    connect(root, &ports, &mut routes)?;
    for route in &mut routes {
        route.receives_aux = aux.contains(route.id);
        // Radour DummyAudioPort::get_buffer orders 3+ sources by registration.
        // On reopen Session::load_routes registers each Route in XML order,
        // IO::ensure_ports assigns channel numbers in increasing order.
        // Port::get_state writes Connection in *name* order instead.
        for sources in &mut route.inputs {
            sources.sort_unstable();
        }
    }
    Ok(routes)
}

fn connect<'a, 'xml>(
    root: Xml<'a, 'xml>,
    ports: &Ports<'a, 'xml>,
    routes: &mut [Route<'a, 'xml>],
) -> Result<(), String> {
    let mut internal = HashSet::new();
    let mut external = HashSet::new();
    for xml in root.descendants().filter(Xml::is_element) {
        let tag = xml.tag_name();
        if tag.namespace().is_some()
            && matches!(
                tag.name(),
                "Routes"
                    | "Route"
                    | "PresentationInfo"
                    | "IO"
                    | "Processor"
                    | "Port"
                    | "Connection"
                    | "ExtConnection"
            )
        {
            return Err("Неизвестное пространство имён в коммутации".into());
        }
        if matches!(tag.name(), "Connection" | "ExtConnection")
            && !xml.parent().is_some_and(|p| p.has_tag_name("Port"))
        {
            return Err("Соединение указано вне порта".into());
        }
        if tag.name() != "Port" {
            continue;
        }
        let name = xml.attribute("name").unwrap_or("");
        let local = ports.get(name);
        if local.is_some_and(|p| p.xml != xml) {
            return Err(format!("Порт {name} совпадает с основным портом маршрута"));
        }
        for link in xml.children().filter(Xml::is_element) {
            if internal.len() + external.len() >= MAX_CONNECTIONS {
                return Err("Слишком много соединений портов".into());
            }
            let peer = link.attribute("other");
            // Include declarations on processor/side-chain ports. A one-way
            // reference from them to a direct input must not evade validation.
            if local.is_none()
                && !peer.is_some_and(|p| {
                    // PortManager preserves absolute client:port aliases.
                    let short = p.split_once(':').map_or(p, |(_, name)| name);
                    ports.contains_key(short)
                })
            {
                continue;
            }
            let port = local.ok_or_else(|| format!("Соединение с дополнительным портом {name}"))?;
            if link.children().any(|n| n.is_element()) {
                return Err(format!("Вложенное соединение порта {name}"));
            }
            match link.tag_name().name() {
                "ExtConnection" => {
                    let backend = attr(link, "for")?;
                    if !external.insert((name, backend, peer)) {
                        return Err(format!("Повтор внешнего подключения порта {name}"));
                    }
                    // Without 'other' this records a backend, not a connection.
                    if let Some(other) = peer {
                        if !other.split_once(':').is_some_and(|(client, port)| {
                            !client.is_empty() && !port.is_empty() && !ports.contains_key(port)
                        }) {
                            return Err(format!("Неясный внешний адрес порта {name}"));
                        }
                        if port.input {
                            routes[port.route].external_input = true;
                        }
                    }
                }
                "Connection" => {
                    let other = attr(link, "other")?;
                    let remote = ports
                        .get(other)
                        .ok_or_else(|| format!("Неизвестный порт в подключении {name}"))?;
                    if port.input == remote.input || attr(xml, "type")? != attr(remote.xml, "type")?
                    {
                        return Err(format!("Несовместимые порты {name} и {other}"));
                    }
                    if !internal.insert((name, other)) {
                        return Err(format!("Повтор подключения {name} и {other}"));
                    }
                    if port.input {
                        routes[port.route].inputs[port.channel]
                            .push((remote.route, remote.channel));
                    }
                }
                _ => return Err(format!("Неизвестная запись порта {name}")),
            }
        }
    }
    for &(a, b) in &internal {
        if !internal.contains(&(b, a)) {
            return Err(format!("Односторонняя связь {a} и {b}"));
        }
    }
    Ok(())
}
