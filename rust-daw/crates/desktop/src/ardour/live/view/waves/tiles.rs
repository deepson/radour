// SPDX-License-Identifier: GPL-3.0-or-later
//! Retain projected peaks across paints. Each bitmap is in physical pixels.
//! No decoded audio or file handles are held here.
use super::*;
use std::cell::RefCell;
use std::rc::Rc;
const BUDGET: usize = 48 * 1024 * 1024;
#[derive(Clone, Default)]
pub(super) struct Tiles(Rc<RefCell<Bank>>);
#[derive(Default)]
struct Bank {
    images: HashMap<Key, Tile>,
    bytes: usize,
    tick: u64,
}
#[derive(Hash, Eq, PartialEq)]
struct Key {
    columns: usize,
    chain: Vec<usize>,
    height: usize,
    dpi: u32,
    ink: u32,
    gain: u32,
    magnify: u16,
    flags: [bool; 4],
}
#[derive(Clone)]
pub(super) struct Surface {
    pub image: Arc<RenderImage>,
    pub joins: Arc<[(f32, f32, f32)]>,
}
struct Tile {
    // Keep allocation alive: its address identifies this immutable projection.
    _source: Arc<[Column]>,
    _rest: Vec<Arc<[Column]>>,
    surface: Surface,
    used: u64,
    bytes: usize,
}
impl Tiles {
    pub(super) fn begin(&self, window: &mut Window) {
        let mut bank = self.0.borrow_mut();
        bank.tick += 1;
        let tick = bank.tick;
        let mut bytes = bank.bytes;
        bank.images.retain(|_, tile| {
            if tick - tile.used <= 2 {
                return true;
            }
            bytes -= tile.bytes;
            let _ = window.drop_image(tile.surface.image.clone());
            false
        });
        bank.bytes = bytes;
    }

    pub(super) fn get(
        &self,
        data: &Arc<[Column]>,
        h: usize,
        dpi: f32,
        style: Style,
    ) -> Option<Surface> {
        self.group(data, &[], h, dpi, style)
    }
    pub(super) fn group(
        &self,
        data: &Arc<[Column]>,
        rest: &[Arc<[Column]>],
        h: usize,
        dpi: f32,
        style: Style,
    ) -> Option<Surface> {
        let w = data.len() + rest.iter().map(|a| a.len()).sum::<usize>();
        if !(1..=4096).contains(&w) || !(1..=2048).contains(&h) {
            return None;
        }
        let mut bank = self.0.borrow_mut();
        let used = bank.tick;
        let key = Key {
            columns: data.as_ptr() as usize,
            chain: rest.iter().map(|a| a.as_ptr() as usize).collect(),
            height: h,
            dpi: dpi.to_bits(),
            ink: style.ink,
            gain: style.gain.to_bits(),
            magnify: style.magnify,
            flags: [style.log, style.rectified, style.zero, style.rms],
        };
        if let Some(tile) = bank.images.get_mut(&key) {
            tile.used = used;
            return Some(tile.surface.clone());
        }
        let bytes = w * h * 4
            + rest.len() * (std::mem::size_of::<usize>() + std::mem::size_of::<Arc<[Column]>>());
        if bank.bytes + bytes > BUDGET {
            return None;
        }
        let mut joins = Vec::new();
        let bitmap = if rest.is_empty() {
            bitmap(data, h, dpi, style, &mut joins)
        } else {
            // Same column/gain transfer as one region. Suppress interpolating
            // strokes across cuts, even for abutting clips from one source.
            let mut columns = Vec::with_capacity(w);
            let mut cuts = Vec::with_capacity(rest.len());
            columns.extend_from_slice(data);
            for part in rest {
                cuts.push(columns.len());
                columns.extend_from_slice(part);
            }
            let image = bitmap(&columns, h, dpi, style, &mut joins);
            joins.retain(|p| cuts.binary_search(&(p.0 as usize)).is_err());
            image
        };
        let image = Arc::new(RenderImage::new([::image::Frame::new(bitmap)]));
        let surface = Surface {
            image,
            joins: joins.into(),
        };
        bank.images.insert(
            key,
            Tile {
                _source: data.clone(),
                _rest: rest.to_vec(),
                surface: surface.clone(),
                used,
                bytes,
            },
        );
        bank.bytes += bytes;
        Some(surface)
    }
}

// Same signed extrema, terminal, RMS and clipping rules as WaveView. GPUI
// consumes BGRA. Use transparent pixels outside the waveform so the gradient,
// selection, automation and underlying non-opaque layers remain visible.
fn bitmap(
    data: &[Column],
    h: usize,
    dpi: f32,
    s: Style,
    joins: &mut Vec<(f32, f32, f32)>,
) -> ::image::RgbaImage {
    let w = data.len();
    let mut pixels = vec![0u8; w * h * 4];
    let mid = (h - 1) / 2;
    let y = |v: f32| {
        let v = transfer(v * f32::from(s.magnify), s.log);
        if s.rectified {
            ((1. - v.abs()) * h as f32).floor() as usize
        } else {
            (mid as f32 * (1. - v)).round_ties_even() as usize
        }
        .min(h - 1)
    };
    let clip = ((h as f32 * 0.055).clamp(2., 5. * dpi).round() as usize).min(h);
    let inner = tint(s.ink, 0xfff9ea, 60);
    let mut previous = None;
    for (x, col) in data.iter().enumerate() {
        let mut fill = |a: usize, b: usize, c: u32| {
            let color = (c | 0xff000000).to_le_bytes();
            for row in a..=b {
                let i = 4 * (row * w + x);
                pixels[i..i + 4].copy_from_slice(&color);
            }
        };
        let a = col.lo * s.gain;
        let b = col.hi * s.gain;
        let (lo, hi) = (a.min(b), a.max(b));
        let (top, bottom) = if s.rectified {
            (y(hi.abs().max(lo.abs())), h - 1)
        } else {
            (y(hi), y(lo))
        };
        if let Some((prev_top, prev_bottom)) = previous {
            if prev_bottom + 1 < top {
                joins.push((x as f32, prev_bottom as f32, top as f32))
            } else if bottom + 1 < prev_top {
                joins.push((x as f32, prev_top as f32, bottom as f32))
            }
        }
        previous = Some((top, bottom));
        fill(top, bottom, s.ink);
        if s.rectified || bottom > top + 2 {
            fill(top, top, 0x101010);
            if !s.rectified {
                fill(bottom, bottom, 0x101010)
            }
            if s.rms {
                let rms = col.rms * s.gain.abs();
                let end = if s.rectified {
                    bottom
                } else {
                    y(-rms).min(bottom - 1)
                };
                fill(y(rms).max(top + 1), end, inner);
            }
        }
        if s.zero && !s.rectified && (bottom - top >= 5 || top > mid || bottom < mid) {
            fill(mid, mid, 0x6c6c6c)
        }
        if hi >= 1. || (s.rectified && lo <= -1.) {
            fill(0, clip - 1, 0xff4846)
        }
        if !s.rectified && lo <= -1. {
            fill(h - clip, h - 1, 0xff4846)
        }
    }
    ::image::RgbaImage::from_raw(w as u32, h as u32, pixels).unwrap()
}
