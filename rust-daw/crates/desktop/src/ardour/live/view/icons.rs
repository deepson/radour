// SPDX-License-Identifier: GPL-3.0-or-later
//! Native artwork Copyright (C) 2017-2019 Robin Gareus, GPL-2.0-or-later.
//! https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/widgets/ardour_icon.cc#L2119
//! Rasterized by tools/lab/engine/render_icons.py from this fork's Waf build.
//! Each icon is a Cairo ARGB32 surface in little-endian byte order.
//! Decode once. GPUI stores the result in its normal image atlas.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Grab,
    Range,
    Cut,
    Draw,
    Content,
    Start,
    Play,
    Stop,
    Record,
    ZoomIn,
    ZoomOut,
    Full,
    Shrink,
    Expand,
    Follow,
    Strip,
    Eye,
    Left,
    Right,
    Bottom,
    Stretch,
    Panic,
    Metronome,
    End,
    Loop,
    PlayRange,
    AutoReturn,
}

const EDGE: u32 = 40;
const BYTES: usize = (EDGE * EDGE * 4) as usize;
const COUNT: usize = Icon::AutoReturn as usize + 1;
static ART: &[u8; BYTES * COUNT] = include_bytes!("icons.bgra");
static GLYPHS: std::sync::LazyLock<Vec<Arc<RenderImage>>> = std::sync::LazyLock::new(|| {
    ART.as_chunks::<BYTES>()
        .0
        .iter()
        .map(|p| {
            let bitmap = ::image::RgbaImage::from_raw(EDGE, EDGE, p.to_vec()).unwrap();
            Arc::new(RenderImage::new([::image::Frame::new(bitmap)]))
        })
        .collect()
});

pub(super) struct Hint(pub(super) SharedString);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        label(self.0.clone(), INK)
            .px_2()
            .py_1()
            .text_size(px(12.))
            .rounded_sm()
            .bg(rgb(0x282929))
            .border_1()
            .border_color(rgb(BLACK))
            .shadow_md()
    }
}
pub(super) fn glyph(icon: Icon) -> impl IntoElement {
    img(GLYPHS[icon as usize].clone()).size(px(19.))
}
pub(super) fn button(
    cx: &Context<Live>,
    id: impl Into<ElementId>,
    icon: Icon,
    caption: impl Into<SharedString>,
    on: bool,
    f: impl Fn(&mut Live) + 'static,
) -> Stateful<Div> {
    let caption = caption.into();
    tool(cx, id, "", on, move |v, _, _| f(v))
        .px_0()
        .w(px(21.))
        .child(glyph(icon))
        .tooltip(move |_, app| app.new(|_| Hint(caption.clone())).into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_icons_are_distinct_nonempty_alpha_masks() {
        let mut set = std::collections::HashSet::new();
        for frame in super::ART.as_chunks::<{ super::BYTES }>().0 {
            assert!(set.insert(frame));
            let coverage = frame
                .iter()
                .skip(3)
                .step_by(4)
                .filter(|a| **a > 127)
                .count();
            assert!((10..1500).contains(&coverage));
        }
    }
}
