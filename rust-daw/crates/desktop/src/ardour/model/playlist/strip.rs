// SPDX-License-Identifier: GPL-3.0-or-later
//! Read a track or bus from its disk or port input to the main output
//! ports. Never instantiate plug-ins or follow port connections.
//! State conventions: libs/ardour/{route,track,audio_track,delivery}.cc.
#[cfg(test)]
use roxmltree::Document;
use roxmltree::Node;

mod bus;
mod chain;
mod controls;
mod envelope;
#[cfg(test)]
mod tests;

pub(super) fn level_bounds(trim: bool) -> (f32, f32) {
    controls::bounds(trim)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pan {
    Bypass,
    Mono,
    Balance,
    Stereo,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Strip {
    pub(super) trim: f32,
    pub(super) gain: f32,
    pub(super) invert: Vec<bool>,
    pub(super) mute: bool,
    pub(super) position: f64,
    pub(super) width: f64,
    pub(super) pan: Pan,
    pub(super) outputs: usize,
}

/// Absolute AudioTime positions in session superclock ticks. Two distinct
/// points can fall in the same sample. Preserve the automation list's doubles.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Envelope {
    pub(super) ticks: Vec<(i64, f64)>,
    pub(super) mode: String,
}

/// Empty Play envelopes use unity. Only None uses the static level.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Levels {
    pub(super) gain: Option<Envelope>,
    pub(super) trim: Option<Envelope>,
}

/// Play always supplies position. Stereo also reads width, even if one
/// list has no points. Empty lists use 0.5 for position and 0.0 for width.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PanLevels {
    pub(super) position: Option<Envelope>,
    pub(super) width: Option<Envelope>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Track,
    Bus,
    Master,
}

type Xml<'a> = Node<'a, 'a>;
type Check<T> = Result<T, String>;

fn nodes<'a>(parent: Xml<'a>, tag: &'static str) -> impl Iterator<Item = Xml<'a>> {
    parent.children().filter(move |n| n.has_tag_name(tag))
}

fn one<'a>(mut items: impl Iterator<Item = Xml<'a>>, label: &str) -> Check<Xml<'a>> {
    let n = items
        .next()
        .ok_or_else(|| format!("Нет элемента {label}"))?;
    if items.next().is_some() {
        return Err(format!("Повтор элемента {label}"));
    }
    Ok(n)
}

fn child<'a>(parent: Xml<'a>, tag: &'static str) -> Check<Xml<'a>> {
    one(nodes(parent, tag), tag)
}

fn attr<'a>(node: Xml<'a>, key: &str) -> Check<&'a str> {
    node.attribute(key)
        .ok_or_else(|| format!("У элемента {} нет {key}", node.tag_name().name()))
}

fn flag(n: Xml<'_>, key: &str) -> Check<bool> {
    match attr(n, key)? {
        "0" | "false" | "no" => Ok(false),
        "1" | "true" | "yes" => Ok(true),
        _ => Err(format!("Недопустимый флаг {key}")),
    }
}

// PBD::ID is an unsigned decimal number. Textual aliases such as 119
// and 0119 must not select different objects or hide a group membership.
fn id_number(id: &str) -> Check<u64> {
    id.parse::<u64>()
        .map_err(|_| "Некорректный числовой ID Ardour".into())
}

fn identified<'a>(parent: Xml<'a>, tag: &'static str, id: &str) -> Check<Xml<'a>> {
    let target = id_number(id)?;
    let mut found = None;
    for n in nodes(parent, tag) {
        if id_number(attr(n, "id")?)? == target && found.replace(n).is_some() {
            return Err(format!("Повтор числового ID {tag}"));
        }
    }
    found
        .filter(|n| n.attribute("id") == Some(id))
        .ok_or_else(|| format!("Нет {tag} с выбранным ID"))
}

fn lookup<'a>(root: Xml<'a>, id: &str) -> Check<(Xml<'a>, Xml<'a>)> {
    if !root.parent().is_some_and(|p| p.is_root())
        || !root.has_tag_name("Session")
        || root.attribute("version") != Some("7003")
    {
        return Err("Для микса нужна сессия Ardour 7003".into());
    }
    let routes = child(root, "Routes")?;
    let route = identified(routes, "Route", id)?;
    if route.attribute("version") != Some("7003") {
        return Err("Для дорожки требуется версия 7003".into());
    }
    Ok((routes, route))
}

fn selected<'a>(root: Xml<'a>, id: &str) -> Check<Xml<'a>> {
    let (routes, route) = lookup(root, id)?;
    if route.attribute("default-type") != Some("audio")
        || route.has_attribute("midi-playlist")
        || !route.has_attribute("audio-playlist")
    {
        return Err("Ожидается аудиодорожка без MIDI, шин и мастера".into());
    }
    let flags = attr(child(route, "PresentationInfo")?, "flags")?;
    if !flags.split(',').any(|f| f == "AudioTrack")
        || flags
            .split(',')
            .any(|f| !matches!(f, "AudioTrack" | "OrderSet" | "Hidden" | "TriggerTrack"))
    {
        return Err("Нужна обычная аудиодорожка AudioTrack".into());
    }
    if !flag(route, "active")?
        || attr(route, "mode")? != "Normal"
        || nodes(route, "freeze-info").next().is_some()
    {
        return Err("Нужна активная незамороженная дорожка в режиме Normal".into());
    }
    if route.has_attribute("denormal-protection") && flag(route, "denormal-protection")? {
        return Err("Добавление шума защиты от денормализации не поддерживается".into());
    }
    if attr(route, "disk-io-point")? != "DiskIOPreFader" {
        return Err("Поддерживается только чтение с диска до фейдера (DiskIOPreFader)".into());
    }

    let key = attr(route, "audio-playlist")?;
    let playlist = identified(child(root, "Playlists")?, "Playlist", key)?;
    if playlist.attribute("type") != Some("audio")
        || (playlist.has_attribute("frozen") && flag(playlist, "frozen")?)
    {
        return Err("Нужен незамороженный аудиоплейлист".into());
    }
    controls::independent(root, routes, route, id)?;
    Ok(route)
}

/// `channels` is the number of source channels in the prepared playlist.
/// The output count comes from the saved route, independently of its wiring.
#[cfg(test)]
pub(super) fn parse(xml: &str, id: &str, channels: usize) -> Result<Strip, String> {
    read(xml, id, channels, false, false).map(|(strip, _, _)| strip)
}

/// Allow Play automation for the selected track's gain and trim. Strip
/// retains the saved static settings even if an envelope drives the level.
#[cfg(test)]
pub(super) fn with_levels(xml: &str, id: &str, channels: usize) -> Result<(Strip, Levels), String> {
    read(xml, id, channels, true, false).map(|(strip, levels, _)| (strip, levels))
}

/// Accept the synchronized Play group written by Pannable in Ardour 7003.
#[cfg(test)]
pub(super) fn with_pan(
    xml: &str,
    id: &str,
    channels: usize,
) -> Result<(Strip, Levels, PanLevels), String> {
    read(xml, id, channels, true, true)
}

#[cfg(test)]
fn read(
    xml: &str,
    id: &str,
    channels: usize,
    allow_levels: bool,
    allow_pan: bool,
) -> Check<(Strip, Levels, PanLevels)> {
    let doc = document(xml)?;
    stage(
        selected(doc.root_element(), id)?,
        Source::Track,
        channels,
        allow_levels,
        allow_pan,
    )
}

#[cfg(test)]
fn document(xml: &str) -> Check<Document<'_>> {
    Document::parse(xml).map_err(|e| format!("Ошибка XML сессии · {e}"))
}

/// Use the same Session element across a graph of disk tracks and buses.
pub(super) fn with_pan_root(
    root: Node<'_, '_>,
    id: &str,
    channels: usize,
) -> Check<(Strip, Levels, PanLevels)> {
    stage(selected(root, id)?, Source::Track, channels, true, true)
}

/// The input count is the number of main audio input ports, before panning.
#[cfg(test)]
pub(super) fn with_bus(xml: &str, id: &str, channels: usize) -> Check<(Strip, Levels, PanLevels)> {
    with_bus_root(document(xml)?.root_element(), id, channels)
}

pub(super) fn with_bus_root(
    root: Node<'_, '_>,
    id: &str,
    channels: usize,
) -> Check<(Strip, Levels, PanLevels)> {
    let (route, source) = bus::selected(root, id)?;
    stage(route, source, channels, true, true)
}

fn stage(
    route: Xml<'_>,
    source: Source,
    channels: usize,
    allow_levels: bool,
    allow_pan: bool,
) -> Check<(Strip, Levels, PanLevels)> {
    if !(1..=2).contains(&channels) {
        return Err("Микс поддерживает моно и стерео".into());
    }
    let (trim, gain, pan, outputs) = chain::processors(route, channels, source)?;
    match source {
        Source::Track => controls::switches(route)?,
        Source::Bus | Source::Master => controls::bus_switches(route, source == Source::Master)?,
    }
    let (position, width) = controls::pan(route)?;
    let strip = Strip {
        trim,
        gain,
        invert: controls::polarity(route, channels)?,
        mute: controls::mute_main(route)?,
        position,
        width,
        pan,
        outputs,
    };
    let (levels, panning) = envelope::read(
        route,
        allow_levels,
        allow_pan.then_some(pan),
        super::MAX_EVENTS,
    )?;
    if panning.position.is_some() && pan != Pan::Stereo && width != 0. {
        return Err("Для автоматизации моно и баланса нужна нулевая ширина".into());
    }
    Ok((strip, levels, panning))
}
