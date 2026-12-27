// SPDX-License-Identifier: GPL-3.0-or-later
//! Saved main-output wiring for the offline mixer (IO-01, IO-09).
//! Strip processing, disk monitoring and session-wide solo are checked separately.
//! Route indices in the XML and in the returned schedule are different spaces.

mod ports;
#[cfg(test)]
mod tests;

use roxmltree::{Document, Node as Xml, ParsingOptions};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Node {
    pub(super) id: String,
    pub(super) outputs: usize,
    /// Per input channel, (earlier node, output channel) in accumulation order.
    /// Disk tracks have no graph inputs. An empty bus channel supplies silence.
    pub(super) inputs: Vec<Vec<(usize, usize)>>,
    pub(super) track: bool,
}

struct Route<'a, 'xml> {
    xml: Xml<'a, 'xml>,
    id: &'a str,
    inputs: Vec<Vec<(usize, usize)>>,
    outputs: usize,
    plain_audio: bool,
    external_input: bool,
    receives_aux: bool,
}

fn attr<'a>(node: Xml<'a, '_>, key: &str) -> Result<&'a str, String> {
    node.attribute(key)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("Нет атрибута {key} у {}", node.tag_name().name()))
}

fn one<'a, 'xml>(node: Xml<'a, 'xml>, tag: &str) -> Result<Xml<'a, 'xml>, String> {
    let mut matches = node.children().filter(|n| n.has_tag_name(tag));
    match (matches.next(), matches.next()) {
        (Some(child), None) => Ok(child),
        _ => Err(format!(
            "В {} нужна одна секция {tag}",
            node.tag_name().name()
        )),
    }
}

// Ardour reads these as numeric IDs. Do not treat aliases such as 026 as
// independent routes (in particular when checking internal send targets).
fn valid_id(id: &str) -> bool {
    !id.starts_with(['0', '+']) && id.parse::<u64>().is_ok()
}

impl Route<'_, '_> {
    /// Validate the part of the routing represented by this node. Returns
    /// true for a disk track, whose recording inputs are not playback edges.
    fn check(&self, target: bool) -> Result<bool, String> {
        let id = self.id;
        let xml = self.xml;
        let flags = attr(one(xml, "PresentationInfo")?, "flags")?;
        let mut roles = flags
            .split(',')
            .filter(|f| !matches!(*f, "OrderSet" | "Hidden"));
        let role = roles.next();
        let track = match (role, xml.attribute("audio-playlist")) {
            (Some("AudioTrack"), Some(playlist)) if valid_id(playlist) => {
                if target {
                    return Err(format!("Маршрут {id} — дорожка, выберите шину"));
                }
                true
            }
            (Some("AudioBus"), None) => false,
            (Some("MasterOut"), None) if target => false,
            (Some("MasterOut"), None) => {
                return Err(format!("Мастер {id} подключён ко входу другой шины"));
            }
            _ => {
                return Err(format!(
                    "Маршрут {id} не является обычной аудиодорожкой или шиной"
                ));
            }
        };
        if roles.next().is_some()
            || !self.plain_audio
            || xml.has_attribute("midi-playlist")
            || !(1..=2).contains(&self.inputs.len())
            || !(1..=2).contains(&self.outputs)
        {
            return Err(format!(
                "Маршрут {id} требует обычных моно- или стереопортов аудио"
            ));
        }
        if attr(xml, "active")? != "1" {
            return Err(format!("Маршрут {id} выключен"));
        }
        if track && self.inputs.iter().any(|channel| !channel.is_empty()) {
            return Err(format!(
                "Внутренний вход дисковой дорожки {id} не поддержан"
            ));
        }
        if !track && self.external_input {
            return Err(format!("На входе шины {id} есть внешний источник"));
        }
        if self.receives_aux {
            return Err(format!("К маршруту {id} подключён внутренний посыл"));
        }
        if xml
            .descendants()
            .any(|n| n.has_tag_name("IO") && n.parent() != Some(xml))
        {
            return Err(format!(
                "В маршруте {id} есть дополнительные входы или выходы"
            ));
        }
        let mut main = false;
        let mut internal_return = false;
        for processor in xml.children().filter(|n| n.has_tag_name("Processor")) {
            match attr(processor, "type")? {
                "main-outs" => {
                    if main
                        || attr(processor, "active")? != "1"
                        || attr(processor, "role")? != "Main"
                        || attr(processor, "own-input")? != "1"
                        || attr(processor, "own-output")? != "0"
                        || attr(processor, "output")? != attr(xml, "name")?.replace(':', "-")
                    {
                        return Err(format!(
                            "Неоднозначный или выключенный основной выход маршрута {id}"
                        ));
                    }
                    main = true;
                }
                // Session::new_audio_route installs an empty InternalReturn.
                // Its sends have no port edges, so check the session-wide index.
                "intreturn" if role == Some("AudioBus") && !internal_return => {
                    internal_return = true
                }
                "diskreader" | "diskwriter" | "triggerbox" if track => (),
                "polarity" | "meter" | "trim" | "amp" => (),
                kind => {
                    return Err(format!(
                        "Маршрут {id} содержит неподдерживаемый процессор {kind}"
                    ));
                }
            }
        }
        if !main {
            return Err(format!("Нет активного основного выхода маршрута {id}"));
        }
        Ok(track)
    }
}

/// Plan only the upstream closure of the requested bus. The caller must sum
/// each nonempty channel by copying the first buffer, then adding in f32 order.
pub(super) fn plan(xml: &str, target: &str) -> Result<Vec<Node>, String> {
    if !valid_id(target) {
        return Err("Укажите числовой ID выходной шины".into());
    }
    if xml.len() > 64 * 1024 * 1024 {
        return Err("XML сессии больше 64 МиБ".into());
    }
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 1_000_000,
            ..Default::default()
        },
    )
    .map_err(|e| format!("Ошибка XML сессии Ardour — {e}"))?;
    let root = doc.root_element();
    if !root.has_tag_name("Session")
        || root.tag_name().namespace().is_some()
        || attr(root, "version")? != "7003"
    {
        return Err("Нужна сессия Ardour формата 7003".into());
    }
    let mut routes = ports::read(root)?;
    let end = routes
        .iter()
        .position(|r| r.id == target)
        .ok_or_else(|| format!("Шина {target} не найдена"))?;

    // Iterative postorder: a deep chain must not consume the call stack.
    #[derive(Clone, Copy)]
    enum Visit {
        New,
        Visiting,
        Done(usize),
    }
    let mut state = vec![Visit::New; routes.len()];
    let mut stack = vec![(end, false)];
    let mut result = Vec::new();
    while let Some((index, leaving)) = stack.pop() {
        if !leaving {
            match state[index] {
                Visit::Done(_) => continue,
                Visit::Visiting => {
                    let mut path = stack
                        .iter()
                        .filter_map(|&(i, leaving)| leaving.then_some(i))
                        .skip_while(|&i| i != index)
                        .map(|i| routes[i].id)
                        .collect::<Vec<_>>();
                    path.push(routes[index].id);
                    path.reverse(); // report the direction of signal flow
                    return Err(format!(
                        "Петля подключений между маршрутами {}",
                        path.join(" → ")
                    ));
                }
                Visit::New => (),
            }
            let route = &mut routes[index];
            if route.check(index == end)? {
                route.inputs.clear();
            }
            state[index] = Visit::Visiting;
            stack.push((index, true));
            stack.extend(
                route
                    .inputs
                    .iter()
                    .flatten()
                    .rev()
                    .map(|&(source, _)| (source, false)),
            );
            continue;
        }

        // Preserve the port registration order even when shared dependencies
        // made the schedule visit a later XML route first.
        let route = &mut routes[index];
        for (source, _) in route.inputs.iter_mut().flatten() {
            let Visit::Done(previous) = state[*source] else {
                return Err("Ошибка порядка маршрутов".into());
            };
            *source = previous;
        }
        state[index] = Visit::Done(result.len());
        result.push(Node {
            id: route.id.to_owned(),
            outputs: route.outputs,
            track: route.inputs.is_empty(),
            inputs: std::mem::take(&mut route.inputs),
        });
    }
    if !result.iter().any(|node| node.track) {
        return Err(format!(
            "К шине {target} не подключено ни одной аудиодорожки"
        ));
    }
    Ok(result)
}
