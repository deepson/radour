// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-07. EditorVSummary in gtk2_ardour/editor_vsummary.cc. One rail for
//! the visible track list, including automation, independent of transport.
use super::*;
use daw_control::engine::RouteGroup;
use std::rc::Rc;

pub(super) const WIDTH: f32 = 20.;

// The timeline orders the master with the other visible routes and excludes
// foldbacks. Use its IDs verbatim. Only index the console if the order differs.
fn in_order<'a, T>(
    ids: &'a [String],
    rows: &'a [T],
    key: impl Fn(&T) -> &str,
) -> impl Iterator<Item = &'a T> {
    let mut index = None;
    ids.iter().enumerate().filter_map(move |(i, id)| {
        if let Some(row) = rows.get(i)
            && key(row) == id
        {
            return Some(row);
        }
        index
            .get_or_insert_with(|| rows.iter().map(|r| (key(r), r)).collect::<HashMap<_, _>>())
            .get(id.as_str())
            .copied()
    })
}

struct GroupColors {
    stripe: u32,
    tint: Option<u32>,
}

// Preserve the first colored group stripe and, independently, the first
// enabled route tint. Searching the membership lists per track is quadratic.
fn group_colors(groups: &[RouteGroup]) -> HashMap<&str, GroupColors> {
    let mut colors = HashMap::new();
    for g in groups.iter().filter(|g| g.rgb != 0) {
        for id in &g.tracks {
            let entry = colors.entry(id.as_str()).or_insert(GroupColors {
                stripe: g.rgb,
                tint: None,
            });
            if g.color {
                entry.tint.get_or_insert(g.rgb);
            }
        }
    }
    colors
}

struct Band {
    y: f64,
    color: u32,
    group: Option<u32>,
}
#[derive(Default)]
struct Axis {
    bands: Vec<Band>,
    total: f64,
}
impl Axis {
    fn push(&mut self, height: f32, color: u32, group: Option<u32>) {
        self.bands.push(Band {
            y: self.total,
            color,
            group,
        });
        self.total += f64::from(height);
    }
    fn offset(&self, p: ListOffset) -> f64 {
        self.bands
            .get(p.item_ix)
            .map_or(self.total, |b| b.y + f64::from(f32::from(p.offset_in_item)))
    }
    fn padding(&self, h: f32) -> f32 {
        self.bands
            .last()
            .map_or(0., |b| (f64::from(h) - (self.total - b.y)).max(0.) as f32)
    }
    fn limit(&self, h: f32) -> f64 {
        // A short final row can reach the top. A tall one can scroll to its end.
        self.bands
            .last()
            .map_or(0., |b| b.y.max(self.total - f64::from(h)))
    }
    fn locate(&self, y: f64, h: f32) -> ListOffset {
        let y = y.clamp(0., self.limit(h));
        let item_ix = self.bands.partition_point(|b| b.y <= y).saturating_sub(1);
        let offset_in_item = px(self.bands.get(item_ix).map_or(0., |b| (y - b.y) as f32));
        ListOffset {
            item_ix,
            offset_in_item,
        }
    }
    // A dense summary can have many tracks per pixel. Project their edges
    // onto the same device grid as GPUI. Only the band covering a pixel
    // center owns its color. Retain all logical rows for navigation.
    fn paint_bands(&self, rail: &Rail, factor: f32, mut paint: impl FnMut(&Band, f32, f32)) {
        let edge = |y: f64| {
            let device = (f64::from(rail.origin) + y * rail.scale) * f64::from(factor);
            (device - 0.5).ceil() as f32
        };
        let mut top = edge(0.);
        for (i, band) in self.bands.iter().enumerate() {
            let bottom = edge(self.bands.get(i + 1).map_or(self.total, |next| next.y));
            if bottom > top {
                paint(band, top / factor - rail.origin, (bottom - top) / factor);
                top = bottom;
            }
        }
    }
    fn rail(&self, origin: f32, height: f32, pixel: f32) -> Rail {
        let limit = self.limit(height);
        let h = f64::from(height);
        let scale = h / (limit + h);
        let thumb = ((h * scale) as f32).max(pixel * 2.).min(height);
        Rail {
            origin,
            height,
            limit,
            thumb,
            scale,
        }
    }
}

// Paint and pointer handling must agree on the thumb's minimum device size.
// Map the full scroll range onto the remaining travel, including both ends.
struct Rail {
    origin: f32,
    height: f32,
    limit: f64,
    thumb: f32,
    scale: f64,
}
impl Rail {
    fn top(&self, offset: f64) -> f32 {
        if self.limit == 0. {
            return 0.;
        }
        let fraction = offset.clamp(0., self.limit) / self.limit;
        (fraction * f64::from(self.height - self.thumb)) as f32
    }
    fn shift(&self, start: f64, delta: f32) -> f64 {
        // The viewport may have grown while the pointer was down. Move
        // from the new end immediately instead of consuming the old excess.
        let start = start.clamp(0., self.limit);
        let travel = self.height - self.thumb;
        if travel <= 0. {
            return start;
        }
        (start + f64::from(delta) / f64::from(travel) * self.limit).clamp(0., self.limit)
    }
}
pub(super) struct Drag {
    axis: Rc<Axis>,
    original: ListOffset,
    press: f32,
    start: f64,
}
impl Drag {
    fn begin(axis: Rc<Axis>, original: ListOffset, rail: &Rail, press: f32) -> Self {
        let offset = axis.offset(original);
        // Compare in window coordinates, with the same rounding as paint.
        // Subtracting the origin first can move an edge click outside.
        let top = rail.origin + rail.top(offset);
        let start = if (top..=top + rail.thumb).contains(&press) {
            offset
        } else {
            // Anchor the drag at the clamped click position, even near the ends.
            rail.shift(0., press - rail.origin - rail.thumb * 0.5)
        };
        Self {
            axis,
            original,
            press,
            start,
        }
    }
    fn target(&self, rail: &Rail, y: f32) -> ListOffset {
        let at = if y == self.press {
            self.start
        } else if y <= rail.origin {
            0.
        } else if y >= rail.origin + rail.height {
            rail.limit
        } else {
            rail.shift(self.start, y - self.press)
        };
        self.axis.locate(at, rail.height)
    }
    pub(super) fn drag(&self, live: &Live, y: Pixels) {
        let bounds = live.scroll.viewport_bounds();
        let h = f32::from(bounds.size.height);
        if h <= 0. || live.scroll.item_count() != self.axis.bands.len() {
            return;
        }
        let rail = self.axis.rail(f32::from(bounds.top()), h, 1. / live.factor);
        let target = self.target(&rail, f32::from(y));
        if live.scroll.logical_scroll_top() != target {
            live.scroll.scroll_to(target);
        }
    }
    pub(super) fn cancel(&self, live: &Live) {
        if live.scroll.item_count() == self.axis.bands.len() {
            live.scroll.scroll_to(self.original);
        }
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
        let mut a = Axis {
            bands: Vec::with_capacity(ids.len()),
            total: 0.,
        };
        let colors = group_colors(&s.music.groups);
        for t in in_order(ids, &s.music.console, |t| &t.id) {
            let h = self.lane_size(s, &t.id, height);
            let fx = self
                .shown_lanes(&t.id)
                .iter()
                .filter(|e| e.find(t).is_some())
                .map(|e| self.views.tracks.fx_height(&t.id, e))
                .sum::<f32>();
            let group = colors.get(t.id.as_str());
            let color = group
                .and_then(|g| g.tint)
                .unwrap_or_else(|| mixer::color(t));
            a.push(h + fx, color, group.map(|g| g.stripe));
        }
        let expected = f32::from(self.scroll.viewport_bounds().size.height);
        let padding = a.padding(expected);
        let axis = Rc::new(a);
        let grab = axis.clone();
        let scroll = self.scroll.clone();
        let factor = self.factor;
        let pixel = 1. / factor;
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
                    let rail = grab.rail(f32::from(bounds.top()), h, pixel);
                    let d = Drag::begin(grab.clone(), original, &rail, f32::from(e.position.y));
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
                        let rail = axis.rail(f32::from(b.top()), h, pixel);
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
                        axis.paint_bands(&rail, factor, |band, top, height| {
                            let l = if let Some(c) = band.group {
                                paint(w, 0., top, 2., height, c << 8 | 0xff);
                                2.
                            } else {
                                0.
                            };
                            paint(
                                w,
                                l,
                                top,
                                WIDTH - l,
                                (height - pixel).max(pixel),
                                band.color << 8 | 0x9f,
                            );
                        });
                        let top = rail.top(axis.offset(scroll.logical_scroll_top()));
                        let thumb = rail.thumb;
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
mod tests;
