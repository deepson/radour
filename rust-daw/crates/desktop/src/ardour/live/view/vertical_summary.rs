// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-07. EditorVSummary in gtk2_ardour/editor_vsummary.cc. One rail for
//! the visible track list, including automation, independent of transport.
use super::*;
use std::rc::Rc;

pub(super) const WIDTH: f32 = 20.;

struct Band {
    y: f32,
    color: u32,
    group: Option<u32>,
}
#[derive(Default)]
struct Axis {
    bands: Vec<Band>,
    total: f32,
}
impl Axis {
    fn push(&mut self, height: f32, color: u32, group: Option<u32>) {
        self.bands.push(Band {
            y: self.total,
            color,
            group,
        });
        self.total += height;
    }
    fn offset(&self, p: ListOffset) -> f32 {
        self.bands
            .get(p.item_ix)
            .map_or(self.total, |b| b.y + f32::from(p.offset_in_item))
    }
    fn padding(&self, h: f32) -> f32 {
        self.bands
            .last()
            .map_or(0., |b| (h - (self.total - b.y)).max(0.))
    }
    fn extent(&self, h: f32) -> f32 {
        (self.total + self.padding(h)).max(h).max(1.)
    }
    fn locate(&self, y: f32, h: f32) -> ListOffset {
        let y = y.clamp(0., self.extent(h) - h);
        let item_ix = self.bands.partition_point(|b| b.y <= y).saturating_sub(1);
        let offset_in_item = px(self.bands.get(item_ix).map_or(0., |b| y - b.y));
        ListOffset {
            item_ix,
            offset_in_item,
        }
    }
}
pub(super) struct Drag {
    axis: Rc<Axis>,
    original: ListOffset,
    height: f32,
    grip: f32,
}
impl Drag {
    pub(super) fn drag(&self, live: &Live, y: Pixels) {
        let at = (f32::from(y) - self.grip) * self.axis.extent(self.height) / self.height;
        live.scroll.scroll_to(self.axis.locate(at, self.height));
    }
    pub(super) fn cancel(&self, live: &Live) {
        live.scroll.scroll_to(self.original);
    }
}
impl Live {
    pub(super) fn lane_size(&self, s: &State, id: &str, default: f32) -> f32 {
        self.views
            .tracks
            .height(id)
            .map(f32::from)
            .unwrap_or_else(|| {
                if self.views.current.timing.heights {
                    s.model
                        .route_heights
                        .get(id)
                        .map(|height| (f32::from(*height) / self.factor).clamp(26., 768.))
                        .unwrap_or(53.)
                } else {
                    default
                }
            })
    }
    pub(super) fn vertical_bar(
        &self,
        cx: &Context<Self>,
        s: &State,
        ids: &[String],
        height: f32,
    ) -> (Div, f32) {
        let mut a = Axis::default();
        let master = s
            .music
            .console
            .iter()
            .find(|r| r.master && ids.first() == Some(&r.id));
        let add = |axis: &mut Axis, t: &Strip| {
            let h = self.lane_size(s, &t.id, height);
            let fx = self
                .shown_lanes(&t.id)
                .iter()
                .filter(|e| e.find(t).is_some())
                .map(|e| self.views.tracks.fx_height(&t.id, e))
                .sum::<f32>();
            let color = Self::route_tint(s, t);
            let group = s
                .music
                .groups
                .iter()
                .find(|g| g.tracks.contains(&t.id) && g.rgb != 0)
                .map(|g| g.rgb);
            axis.push(h + fx, color, group);
        };
        if let Some(t) = master {
            add(&mut a, t);
        }
        for t in s
            .music
            .console
            .iter()
            .filter(|t| !t.master && !self.views.tracks.hidden(&t.id))
        {
            add(&mut a, t);
        }
        let expected = f32::from(self.scroll.viewport_bounds().size.height);
        let padding = a.padding(expected);
        let axis = Rc::new(a);
        let grab = axis.clone();
        let scroll = self.scroll.clone();
        let pixel = 1. / self.factor;
        let bar = div()
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(px(WIDTH))
            .bg(rgb(BLACK))
            .overflow_hidden()
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let bounds = v.scroll.viewport_bounds();
                    let h = f32::from(bounds.size.height);
                    if h <= 0. || grab.bands.is_empty() || v.gesture.is_some() {
                        return;
                    }
                    let original = v.scroll.logical_scroll_top();
                    let scale = h / grab.extent(h);
                    let top = grab.offset(original) * scale;
                    let local = f32::from(e.position.y - bounds.top()) - top;
                    let thumb = h * scale;
                    let grip = f32::from(bounds.top())
                        + if (0.0..=thumb).contains(&local) {
                            local
                        } else {
                            thumb * 0.5
                        };
                    let d = Drag {
                        axis: grab.clone(),
                        original,
                        height: h,
                        grip,
                    };
                    d.drag(v, e.position.y);
                    v.gesture = Some(Gesture::VerticalSummary(d));
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                if v.gesture.is_none() {
                    v.scroll.scroll_by(-e.delta.pixel_delta(px(28.)).y);
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let h = f32::from(b.size.height);
                        if h <= 0. {
                            return;
                        }
                        if (h - expected).abs() > pixel * 0.5 {
                            w.request_animation_frame();
                        }
                        let scale = h / axis.extent(h);
                        let paint =
                            |w: &mut Window, x: f32, y: f32, width: f32, height: f32, ink: u32| {
                                if height > 0. {
                                    w.paint_quad(fill(
                                        Bounds::new(
                                            b.origin + point(px(x), px(y)),
                                            size(px(width), px(height)),
                                        ),
                                        rgba(ink),
                                    ));
                                }
                            };
                        for (i, band) in axis.bands.iter().enumerate() {
                            let top = band.y * scale;
                            let bottom = axis.bands.get(i + 1).map_or(axis.total, |n| n.y) * scale;
                            let l = if let Some(c) = band.group {
                                paint(w, 0., top, 2., bottom - top, c << 8 | 0xff);
                                2.
                            } else {
                                0.
                            };
                            paint(
                                w,
                                l,
                                top,
                                WIDTH - l,
                                (bottom - top - pixel).max(pixel),
                                band.color << 8 | 0x9f,
                            );
                        }
                        let top = axis.offset(scroll.logical_scroll_top()) * scale;
                        let thumb = (h * scale).max(pixel * 2.);
                        paint(w, 0., top, WIDTH, thumb, 0xffffff22);
                        for edge in [0., WIDTH - pixel] {
                            paint(w, edge, top, pixel, thumb, 0xdddddd99);
                        }
                        for y in [top, top + thumb - pixel] {
                            paint(w, 0., y, WIDTH, pixel, 0xdddddd99);
                        }
                    },
                )
                .size_full(),
            );
        (bar, padding)
    }
}
#[cfg(test)]
mod tests {
    use super::{Axis, px};
    #[test]
    fn last_track_aligns_to_top_and_taller_tracks_can_scroll() {
        let mut a = Axis::default();
        a.push(100., 1, None);
        a.push(320., 2, None);
        a.push(40., 3, None);
        assert_eq!(a.padding(240.), 200.);
        let bottom = a.locate(1000., 240.);
        assert_eq!(bottom.item_ix, 2);
        assert_eq!(bottom.offset_in_item, px(0.));
        assert_eq!(a.offset(a.locate(212.25, 240.)), 212.25);
        a.push(500., 4, None);
        assert_eq!(a.padding(240.), 0.);
        assert_eq!(a.offset(a.locate(1000., 240.)), 720.);
    }
}
