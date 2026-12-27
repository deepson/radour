// SPDX-License-Identifier: GPL-3.0-or-later
//! Consecutive sub-label regions share one piece of layout. The PCM grid,
//! hover values, hit order and edit target still belong to each region.
use super::*;

struct Column {
    left: f32,
    end: f32,
    ink: (u32, u32),
    wave: waves::MiniWave,
    target: Target,
}
#[derive(Default)]
pub(in super::super) struct Run(Vec<Column>);
impl Run {
    pub(in super::super) fn compatible(edit: &Editor, target: &Target, width: f32) -> bool {
        let px = width * target.scale.dpi;
        !edit.track
            && matches!(edit.mode, Mode::Object | Mode::Smart)
            && !edit.selected(&target.id)
            && target.shape.opaque
            && !target.shape.enabled
            && target.shape.sync.is_none()
            && target.xrun_count() == 0
            && !target.copy
            && !target.fader
            && px <= 4.01
            && (target.scale.x(target.end()) - target.scale.x(target.start)) * target.scale.dpi
                <= 4.01
    }
    pub(in super::super) fn accepts(
        &self,
        left: f32,
        next: &waves::MiniWave,
        ink: (u32, u32),
    ) -> bool {
        self.0
            .last()
            .is_none_or(|p| (p.end - left).abs() <= 0.001 && p.ink == ink && p.wave.joins(next))
    }
    pub(in super::super) fn push(
        &mut self,
        left: f32,
        width: f32,
        ink: (u32, u32),
        wave: waves::MiniWave,
        target: Target,
    ) {
        self.0.push(Column {
            left,
            end: left + width,
            ink,
            wave,
            target,
        });
    }
    fn pick(&self, b: Bounds<Pixels>, at: Point<Pixels>) -> Option<&Column> {
        let x = f32::from(at.x - b.left()) + self.0.first()?.left;
        self.0.get(self.0.partition_point(|p| p.end <= x))
    }
    pub(in super::super) fn append(&mut self, lane: Div, edges: &Edges, cx: &Context<Live>) -> Div {
        let Some(first) = self.0.first() else {
            return lane;
        };
        let start = first.left;
        let width = self.0.last().unwrap().end - start;
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let cols = Rc::new(std::mem::take(self));
        let paint = cols.clone();
        let geometry = bounds.clone();
        let edges = edges.clone();
        let mut d = div()
            .absolute()
            .left(px(start))
            .w(px(width))
            .top_0()
            .bottom_0()
            .cursor_crosshair()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let mut hit = edges.0.borrow_mut();
                        geometry.set(b);
                        let pixel = 1. / w.scale_factor();
                        let first = &paint.0[0];
                        w.paint_quad(fill(
                            b,
                            gpui::linear_gradient(
                                180.,
                                gpui::linear_color_stop(rgb(first.ink.0), 0.),
                                gpui::linear_color_stop(rgb(first.ink.1), 1.),
                            ),
                        ));
                        let combined = paint.0.len() >= 4
                            && first
                                .wave
                                .chain(paint.0.iter().skip(1).map(|p| &p.wave), b, w);
                        for col in &paint.0 {
                            let x = col.left - start;
                            let width = col.end - col.left;
                            let b = Bounds::new(
                                b.origin + point(px(x), px(0.)),
                                size(px(width), b.size.height),
                            );
                            hit.push((col.target.clone(), b));
                            if !combined {
                                col.wave.render(b, w);
                            }
                            if width > pixel * 2. + 0.001 && f32::from(b.size.height) >= HEADER + 6.
                            {
                                w.paint_quad(fill(
                                    Bounds::new(
                                        point(b.right() - px(pixel), b.top()),
                                        size(px(pixel), b.size.height),
                                    ),
                                    rgba(0x1010107a),
                                ));
                            }
                        }
                    },
                )
                .size_full(),
            );
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            let cols = cols.clone();
            let bounds = bounds.clone();
            d = d.on_mouse_down(
                button,
                cx.listener(move |v: &mut Live, e: &MouseDownEvent, _, cx| {
                    let b = bounds.get();
                    if let Some(col) = cols.pick(b, e.position) {
                        cx.stop_propagation();
                        v.start_clip_drag(
                            &col.target,
                            e,
                            (b.origin.y.into(), b.size.height.into()),
                        );
                        cx.notify();
                    }
                }),
            );
        }
        lane.child(
            d.on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                let b = bounds.get();
                if !e.dragging()
                    && let Some(col) = cols.pick(b, e.position)
                {
                    col.wave.hover(v, &col.target.id, b, e.position);
                    cx.notify();
                }
            })),
        )
    }
}
