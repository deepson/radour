// SPDX-License-Identifier: GPL-3.0-or-later
//! Original 24-unit symbols from the Cinema prototype. Cache per UI thread,
//! so repainting a playhead never reparses a path or allocates new textures.
use super::*;
use std::cell::RefCell;

type Atlas = HashMap<(&'static str, u32), Arc<RenderImage>>;
thread_local! { static ATLAS: RefCell<Atlas> = RefCell::new(HashMap::new()); }
pub(in super::super) fn glyph(id: &'static str, ink: u32, size: f32) -> impl IntoElement {
    let image = ATLAS.with_borrow_mut(|cache| {
        cache
            .entry((id, ink))
            .or_insert_with(|| draw(id, ink))
            .clone()
    });
    img(image).size(px(size)).flex_none()
}
fn draw(id: &str, ink: u32) -> Arc<RenderImage> {
    let d = match id {
        "wave" => "M2 10v4m4-8v12m4-15v18m4-13v8m4-11v14m4-10v6",
        "menu" => "M3 6h18M3 12h18M3 18h18",
        "pointer" => "M5 3l15 10-7 1-4 7z",
        "smart" => "M4 3l14 9-7 1-3 7zM16 3v5M13.5 5.5h5m1 11v5m-2.5-2.5h5",
        "select" => "M5 4v16M19 4v16M2 4h6M16 4h6M2 20h6M16 20h6M5 12h14",
        "pen" => "M4 16L17 3l4 4L8 20l-5 1zM14 6l4 4",
        "stretch" => "M3 12h18M7 8l-4 4 4 4m10-8 4 4-4 4M12 3v18",
        "cut" => {
            "M9 8a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0M9 18a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0M8 10l13 11M8 16L21 3"
        }
        "curve" => {
            "M2 17h4m3-2 6-7m3-1h4M6 17a1.6 1.6 0 1 0 3 0 1.6 1.6 0 1 0-3 0M15 7a1.6 1.6 0 1 0 3 0 1.6 1.6 0 1 0-3 0"
        }
        "magnet" => "M3 4v9a9 9 0 0 0 18 0V4h-5v9a4 4 0 0 1-8 0V4zM3 8h5M16 8h5",
        "play" => "M6 3l14 9-14 9z",
        "stop" => "M5 5h14v14H5z",
        "rec" => "M20 12a8 8 0 1 1-16 0 8 8 0 1 1 16 0",
        "prev" => "M5 4v16M19 4L8 12l11 8z",
        "next" => "M19 4v16M5 4l11 8-11 8z",
        "loop" => "M4 10V7q0-2 3-2h13m-4-3 4 3-4 3m4 6v3q0 2-3 2H4m4-3-4 3 4 3",
        "metro" => "M3 21h18L14 3h-4zM8 17l11-12M6 17h12",
        "plus" => "M4 12h16M12 4v16",
        "minus" => "M4 12h16",
        "close" => "M5 5l14 14M19 5L5 19",
        "win" => "M5 5h14v14H5z",
        "undo" => "M9 5L3 11l6 6M4 11h10q7 0 7 8",
        "redo" => "M15 5l6 6-6 6m5-6H10q-7 0-7 8",
        "edit" => "M3 5h10v4H3zM6 15h15v4H6zM16 4v8",
        "mixer" => "M5 3v6m0 5v7m7-18v11m0 5v2m7-18v3m0 5v10M3 9h4v5H3zM10 14h4v5h-4zM17 6h4v5h-4z",
        "video" => "M2 5h14v14H2zM16 10l6-4v12l-6-4z",
        "cue" => "M3 4h18v13H9l-5 4v-4H3zM7 9h10M7 13h6",
        "mic" => "M9 5a3 3 0 0 1 6 0v7a3 3 0 0 1-6 0zM5 10v2a7 7 0 0 0 14 0v-2m-7 9v3m-4 0h8",
        "fx" => "M4 20L19 5M6 3v6M3 6h6M18 14v7M15 17h6",
        "piano" => "M2 5h20v14H2zM7 5v7m1-7v7m7-7v7m1-7v7m-9 0v7m9-7v7",
        "panel" => "M3 4h18v16H3zM10 4v16",
        "panelR" => "M3 4h18v16H3zM15 4v16",
        "bottom" => "M3 4h18v16H3zM3 14h18",
        "folder" => "M2 5h8l2 3h10v12H2z",
        "gear" => {
            "M10 2h4l.6 2.4 2 .9 2.2-1.2 2.9 3-1.2 2.2.9 1.8 2 .6v2.7l-2.4.4-1.1 2.1 1 1.9-2.8 2.6-2.2-1.3-1.7.7L13.5 23H10l-.6-2.6-2-.9-2.1 1.2-2.6-2.8 1.2-2-.9-2L1 13v-3l2.4-.5.9-1.9-1-2L6 3.2l2 1.1 1.6-.7zM15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0"
        }
        "route" => {
            "M3 3h6v5H3zM15 16h6v5h-6zM9 5h6a4 4 0 0 1 0 8H9a3 3 0 0 0 0 6h6M16 3h5v5M3 16v5h4"
        }
        "chain" => "M2 5h20v14H2zM3 12h4m10 0h4M7 9h10v6H7z",
        "queue" => "M3 4h6v6H3zM3 14h6v6H3zM14 4h7v6h-7zM14 14h7v6h-7z",
        "down" => "M6 9l6 6 6-6",
        "grid" => "M4 4h16v16H4zM4 12h16M12 4v16",
        "fit" => "M3 5v14m18-14v14M6 12h12m-9-3-3 3 3 3m6-6 3 3-3 3",
        "key" => "M2 5h20v14H2zM6 9h1m4 0h2m4 0h1m-12 3h1m4 0h2m4 0h1M8 15h8",
        "phone" => "M3 16v-4a9 9 0 0 1 18 0v4M3 14h4v7H3zM17 14h4v7h-4z",
        _ => unreachable!("unknown Cinema icon {id}"),
    };
    let fill = if matches!(id, "play" | "stop" | "rec" | "pointer") {
        format!("#{ink:06x}")
    } else {
        "none".to_owned()
    };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 24 24"><path d="{d}" fill="{fill}" stroke="#{ink:06x}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
    );
    let tree = resvg::usvg::Tree::from_str(&svg, &Default::default()).expect("Cinema glyph");
    let mut surface = resvg::tiny_skia::Pixmap::new(48, 48).unwrap();
    resvg::render(&tree, Default::default(), &mut surface.as_mut());
    let mut data = surface.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let bitmap = ::image::RgbaImage::from_raw(48, 48, data).unwrap();
    Arc::new(RenderImage::new([::image::Frame::new(bitmap)]))
}
