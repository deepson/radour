// SPDX-License-Identifier: GPL-3.0-or-later
//! Coordinates refer to the program picture, excluding letterboxing. Render
//! only a verified reply for the exact tick, never the last monitor texture.
use super::*;
use daw_lab_core::review::picture::{Area, EDGE, FULL, FrameMark};
use std::cell::Cell;
use std::rc::Rc;

pub(super) struct Still {
    mark: FrameMark,
    readonly: bool,
    anchor: Option<[u32; 2]>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

fn point_in(bounds: Bounds<Pixels>, p: Point<Pixels>) -> [u32; 2] {
    let f = |v: Pixels, w: Pixels| {
        ((f32::from(v) / f32::from(w)).clamp(0., 1.) * EDGE as f32).round() as u32
    };
    [
        f(p.x - bounds.left(), bounds.size.width),
        f(p.y - bounds.top(), bounds.size.height),
    ]
}
fn rect([x, y]: [u32; 2], [u, v]: [u32; 2]) -> Option<Area> {
    (x != u && y != v).then_some([x.min(u), y.min(v), x.max(u), y.max(v)])
}
impl Still {
    pub(super) fn new(mark: FrameMark, readonly: bool) -> Self {
        Self {
            mark,
            readonly,
            anchor: None,
            bounds: Rc::new(Cell::new(None)),
        }
    }
    pub(super) fn status(&self) -> Value {
        let b = self
            .bounds
            .get()
            .map(|b| [b.left(), b.top(), b.size.width, b.size.height].map(f32::from));
        json!({"readonly":self.readonly,"bounds":b,"area":self.mark.area})
    }
    fn attached(&self, note: Option<&Note>, rate: u32) -> bool {
        !self.readonly
            || note.is_some_and(|n| {
                n.rate == rate && matches!(&n.target, Target::Frame { mark } if mark == &self.mark)
            })
    }
    fn target(&self, s: &State) -> Option<(u64, u64)> {
        if !s.snap.session.transport.stopped {
            return None;
        }
        let pos = s.mark_position(&self.mark)?;
        let here = u64::try_from(s.snap.session.transport.sample).ok()?;
        if !(pos.start..pos.end).contains(&here) {
            return None;
        }
        Some((pos.start, pos.frame.checked_mul(self.mark.frame_ticks)?))
    }
    fn image<'a>(&self, v: &'a Live, s: &State) -> Option<&'a Arc<RenderImage>> {
        v.video.as_ref()?.still(self.target(s)?.1)
    }
    fn draw_picture(&self, image: &Arc<RenderImage>, height: f32, cx: &Context<Live>) -> Div {
        let dim = image.size(0);
        let width = (dim.width.0 as f32).max(1.);
        let high = (dim.height.0 as f32).max(1.);
        let scale = (height / high).min(558. / width);
        let (w, h) = (scale * width, scale * high);
        let bounds = self.bounds.clone();
        let [l, t, r, b] = self.mark.area;
        let x = |n: u32| px(w * n as f32 / EDGE as f32);
        let y = |n: u32| px(h * n as f32 / EDGE as f32);
        div()
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .child(img(image.clone()).size_full())
            .when(self.mark.area != FULL, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(x(l))
                        .top(y(t))
                        .w(x(r - l))
                        .h(y(b - t))
                        .border_2()
                        .border_color(rgb(GOLD))
                        .bg(rgba(0xffbf2820)),
                )
            })
            .child(
                // Pin to the top left. An absolutely positioned canvas with
                // automatic insets would start after the image in this column.
                canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| ())
                    .absolute()
                    .inset_0(),
            )
            .when(!self.readonly, |d| {
                d.cursor_crosshair().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, e: &MouseDownEvent, _, cx| {
                        if let Some(editor) = v.still_mut()
                            && let Some(bounds) = editor.bounds.get()
                        {
                            editor.anchor = Some(point_in(bounds, e.position));
                            cx.stop_propagation();
                        }
                    }),
                )
            })
    }
    pub(super) fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let selected = v.active_note().map(|(_, n)| n);
        let attached = self.attached(selected, s.snap.session.rate);
        let image = if attached { self.image(v, s) } else { None };
        let height = (v.dimensions.1 - 224.).clamp(104., 312.);
        if image.is_none() {
            self.bounds.set(None)
        }
        let caption = caption(
            s,
            &Target::Frame {
                mark: self.mark.clone(),
            },
        );
        let note = selected
            .filter(|_| attached)
            .map_or_else(String::new, |n| n.text.clone());
        let enabled = !self.readonly && image.is_some() && v.review_ready(s);
        let panel = stack()
            .relative()
            .left(v.modal_shift.x)
            .top(v.modal_shift.y)
            .child(v.dialog_title(
                cx,
                if self.readonly {
                    crate::tr("Замечание к кадру")
                } else {
                    crate::tr("Область кадра")
                },
                Live::back_to_notes,
            ))
            .p_2()
            .gap_1()
            .w(px(586.))
            .max_w_full()
            .rounded(px(7.))
            .shadow_lg()
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .child(label(caption, INK).truncate())
            .child(
                div()
                    .h(px(height))
                    .w_full()
                    .flex()
                    .justify_center()
                    .items_center()
                    .overflow_hidden()
                    .bg(rgb(BLACK))
                    .when_some(image, |d, image| {
                        d.child(self.draw_picture(image, height, cx))
                    })
                    .when(image.is_none(), |d| {
                        d.child(label(
                            if !attached {
                                crate::tr("Замечание изменено или удалено. Вернитесь к списку.")
                            } else if self.target(s).is_some() {
                                crate::tr("Ожидание точного кадра")
                            } else {
                                crate::tr("Позиция изменилась. Вернитесь к списку.")
                            },
                            MUTED,
                        ))
                    }),
            )
            .when(self.readonly, |d| {
                d.child(
                    div()
                        .id("review-still-read")
                        .h(px(64.))
                        .overflow_y_scroll()
                        .child(label(note, INK).whitespace_normal()),
                )
            })
            .when(!self.readonly, |d| {
                d.child(label(
                    crate::tr("Выделите прямоугольник мышью. По умолчанию выбран весь кадр."),
                    MUTED,
                ))
            })
            .child(
                pack()
                    .child(tool(
                        cx,
                        "review-still-back",
                        crate::tr("К списку"),
                        true,
                        |v, _, _| v.back_to_notes(),
                    ))
                    .child(div().flex_1())
                    .when(!self.readonly, |row| {
                        row.child(tool(
                            cx,
                            "review-still-all",
                            crate::tr("Весь кадр"),
                            self.mark.area != FULL,
                            |v, _, _| v.clear_still(),
                        ))
                        .child(tool(
                            cx,
                            "review-still-add",
                            crate::tr("Написать…"),
                            enabled,
                            |v, _, _| v.describe_still(),
                        ))
                    }),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000040))
            .child(panel)
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left) && v.drag_still(e.position, false) {
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, e: &MouseUpEvent, _, cx| {
                    if v.drag_still(e.position, true) {
                        cx.notify()
                    }
                }),
            )
    }
}

impl Panel {
    pub(in super::super) fn still(&self, s: &State) -> Option<(u64, u64)> {
        let editor = self.picture.as_ref()?;
        let note = self.index(s).map(|i| &notes(s)[i]);
        if !editor.attached(note, s.snap.session.rate) {
            return None;
        }
        editor.target(s)
    }
}
impl Live {
    fn still_mut(&mut self) -> Option<&mut Still> {
        self.review_panel
            .as_mut()?
            .picture
            .as_mut()
            .filter(|p| !p.readonly)
    }
    fn drag_still(&mut self, p: Point<Pixels>, release: bool) -> bool {
        let Some(editor) = self.still_mut() else {
            return false;
        };
        let Some(start) = editor.anchor else {
            return false;
        };
        if release {
            editor.anchor = None
        }
        let Some(bounds) = editor.bounds.get() else {
            return false;
        };
        if let Some(area) = rect(start, point_in(bounds, p))
            && area != editor.mark.area
        {
            editor.mark.area = area;
            return true;
        }
        false
    }
    pub(super) fn back_to_notes(&mut self) {
        if let Some(panel) = self.review_panel.as_mut() {
            panel.picture = None
        }
        self.reset_modal();
    }
    pub(super) fn clear_still(&mut self) {
        if let Some(p) = self.still_mut() {
            p.mark.area = FULL;
            p.anchor = None
        }
    }
    pub(super) fn open_still(&mut self) {
        if let Some(s) = self.state.as_deref()
            && self.review_ready(s)
            && let Some(mark) = s.frame_mark(FULL)
            && let Some(panel) = self.review_panel.as_mut()
        {
            panel.picture = Some(Still::new(mark, false));
            self.reset_modal();
        }
    }
    pub(super) fn describe_still(&mut self) {
        if let Some(d) = self.review_panel.as_ref().and_then(|p| p.picture.as_ref()) {
            if d.readonly {
                self.back_to_notes();
                return;
            }
            if let Some(s) = self.state.as_deref()
                && self.review_ready(s)
                && d.image(self, s).is_some()
                && s.frame_mark(d.mark.area).as_ref() == Some(&d.mark)
            {
                self.write_target(Target::Frame {
                    mark: d.mark.clone(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, point, point_in, px, rect, size};
    #[test]
    fn a_readonly_frame_must_still_belong_to_the_selected_note() {
        use super::{FULL, FrameMark, Still, Target};
        use daw_lab_core::review::notes::Book;
        let mark = FrameMark {
            source: 3,
            media_revision: "b".repeat(64),
            source_ticks: 1000,
            ticks_per_second: 60000,
            frame_ticks: 1000,
            original_insert: 4,
            original_frame: 1,
            area: FULL,
        };
        let viewer = Still::new(mark.clone(), true);
        let mut note = Book::default()
            .add("i", 1, 48000, "Кадр", Target::Frame { mark })
            .unwrap();
        assert!(viewer.attached(Some(&note), 48000));
        note.resolved = true;
        assert!(viewer.attached(Some(&note), 48000));
        assert!(!viewer.attached(None, 48000));
        assert!(!viewer.attached(Some(&note), 44100));
        note.target = Target::Text {};
        assert!(!viewer.attached(Some(&note), 48000));
    }
    #[test]
    fn reverse_drag_normalizes_inside_content_only() {
        let b = Bounds::new(point(px(10.), px(30.)), size(px(200.), px(100.)));
        let a = point_in(b, point(px(160.), px(80.)));
        let z = point_in(b, point(px(-5.), px(40.)));
        assert_eq!(rect(a, z), Some([0, 100000, 750000, 500000]));
        assert_eq!(rect(z, a), rect(a, z));
        assert_eq!(rect(a, a), None);
    }
}
