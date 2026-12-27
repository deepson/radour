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
    // Reuse the lookup key on warm paints. A stored key owns its pointers.
    scratch: Vec<usize>,
    bytes: usize,
    tick: u64,
}
#[derive(Hash, Eq, PartialEq)]
struct Key {
    columns: usize,
    len: usize,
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

    pub(super) fn group<'a>(
        &self,
        data: &Arc<[Column]>,
        range: std::ops::Range<usize>,
        rest: impl Iterator<Item = &'a Arc<[Column]>> + Clone,
        (w, h): (usize, usize),
        dpi: f32,
        style: Style,
    ) -> Option<Surface> {
        let first = data.get(range)?;
        if !(1..=4096).contains(&w) || !(1..=2048).contains(&h) {
            return None;
        }
        let mut bank = self.0.borrow_mut();
        let used = bank.tick;
        let mut chain = if first.len() < w {
            std::mem::take(&mut bank.scratch)
        } else {
            Vec::new()
        };
        chain.clear();
        chain.reserve(rest.size_hint().0.min(w));
        let mut width = first.len();
        for part in rest.clone() {
            width += part.len();
            if part.is_empty() || width > w {
                return None;
            }
            chain.push(part.as_ptr() as usize);
        }
        if width != w {
            return None;
        }
        let key = Key {
            columns: first.as_ptr() as usize,
            len: first.len(),
            chain,
            height: h,
            dpi: dpi.to_bits(),
            ink: style.ink,
            gain: style.gain.to_bits(),
            magnify: style.magnify,
            flags: [style.log, style.rectified, style.zero, style.rms],
        };
        if let Some(tile) = bank.images.get_mut(&key) {
            tile.used = used;
            let surface = tile.surface.clone();
            if !key.chain.is_empty() {
                bank.scratch = key.chain;
            }
            return Some(surface);
        }
        let bytes = w * h * 4
            + key.chain.capacity() * std::mem::size_of::<usize>()
            + key.chain.len() * std::mem::size_of::<Arc<[Column]>>();
        if bank.bytes + bytes > BUDGET {
            return None;
        }
        let mut joins = Vec::new();
        // Preserve the individual cuts without flattening the columns into
        // another buffer or creating strokes that must be removed afterwards.
        let parts = std::iter::once(first).chain(rest.clone().map(|p| &p[..]));
        let bitmap = bitmap(parts, w, h, dpi, style, &mut joins);
        let image = Arc::new(RenderImage::new([::image::Frame::new(bitmap)]));
        let surface = Surface {
            image,
            joins: joins.into(),
        };
        bank.images.insert(
            key,
            Tile {
                _source: data.clone(),
                _rest: rest.cloned().collect(),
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
fn bitmap<'a>(
    parts: impl Iterator<Item = &'a [Column]>,
    w: usize,
    h: usize,
    dpi: f32,
    s: Style,
    joins: &mut Vec<(f32, f32, f32)>,
) -> ::image::RgbaImage {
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
    let columns = parts.flat_map(|part| part.iter().enumerate());
    for (x, (within, col)) in columns.enumerate() {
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
        if within != 0
            && let Some((prev_top, prev_bottom)) = previous
        {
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

#[cfg(test)]
mod tests {
    use super::{Arc, Column, Scale, Style, Tiles, bitmap};

    fn style(flags: u8) -> Style {
        Style {
            dragging: false,
            copy: false,
            scale: Scale {
                start: 0,
                span: 16384,
                width: 4096.,
                left: 0.,
                dpi: 1.,
            },
            ink: 0x9dab37,
            gain: if flags & 1 == 0 { 1. } else { -1. },
            magnify: 1,
            log: flags & 2 != 0,
            rms: true,
            rectified: flags & 4 != 0,
            zero: flags & 8 != 0,
        }
    }

    #[test]
    fn grouped_micropeaks_match_every_bgra_byte_without_strokes_across_cuts() {
        let w = 4096;
        let columns: Vec<_> = (0..w)
            .map(|x| {
                let v = match x % 256 {
                    0 => 1.25,
                    255 => -1.25,
                    _ if x % 2 == 0 => 0.3,
                    _ => -0.75,
                };
                Column {
                    lo: v,
                    hi: v,
                    rms: v.abs(),
                }
            })
            .collect();
        let tiles = Tiles::default();
        let mut bytes = 0;
        for chunk in [512, 7, 1] {
            let parts: Vec<Arc<[Column]>> = columns.chunks(chunk).map(Arc::from).collect();
            for (flags, h, dpi) in [(0, 37, 1.), (11, 64, 1.5), (15, 17, 2.)] {
                let s = style(flags);
                let mut joins = Vec::new();
                // Reference the previous flat bitmap and remove strokes at cuts.
                let flat = bitmap(
                    std::iter::once(columns.as_slice()),
                    w,
                    h,
                    dpi,
                    s,
                    &mut joins,
                );
                joins.retain(|&(x, _, _)| !(x as usize).is_multiple_of(chunk));
                let draw = || {
                    tiles
                        .group(&parts[0], 0..chunk, parts[1..].iter(), (w, h), dpi, s)
                        .unwrap()
                };
                let actual = draw();
                let pixels = actual.image.as_bytes(0).unwrap();
                assert!(pixels == flat.as_raw().as_slice());
                assert_eq!(&*actual.joins, joins.as_slice());
                if flags == 0 {
                    let red = 0xffff4846u32.to_le_bytes();
                    for x in (0..w).step_by(256) {
                        assert_eq!(&pixels[4 * x..4 * x + 4], &red);
                        let last = (h - 1) * w + x + 255;
                        assert_eq!(&pixels[4 * last..4 * last + 4], &red);
                    }
                }
                bytes += pixels.len();
                assert!(Arc::ptr_eq(&actual.image, &draw().image));
                let scratch = tiles.0.borrow().scratch.as_ptr();
                assert!(Arc::ptr_eq(&actual.image, &draw().image));
                assert_eq!(tiles.0.borrow().scratch.as_ptr(), scratch);
            }
        }
        eprintln!("grouped BGRA bytes checked={bytes}");
    }

    #[test]
    fn cached_crop_identity_includes_both_edges_and_rejects_bad_group_width() {
        let tiles = Tiles::default();
        let data: Arc<[Column]> = vec![
            Column {
                lo: -1.,
                hi: 0.2,
                rms: 0.5
            };
            12
        ]
        .into();
        let get = |a, b, w| tiles.group(&data, a..b, std::iter::empty(), (w, 16), 1.5, style(0));
        let full = get(0, 12, 12).unwrap().image;
        let left = get(0, 11, 11).unwrap().image;
        let right = get(1, 12, 11).unwrap().image;
        assert!(!Arc::ptr_eq(&left, &right));
        assert!(!Arc::ptr_eq(&left, &full));
        assert!(Arc::ptr_eq(&left, &get(0, 11, 11).unwrap().image));
        assert!(get(0, 11, 12).is_none());
        assert!(get(0, 13, 13).is_none());
        assert!(
            tiles
                .group(&data, 0..12, std::iter::once(&data), (23, 16), 1., style(0))
                .is_none()
        );
    }
}
