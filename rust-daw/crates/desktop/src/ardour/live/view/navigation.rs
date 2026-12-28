// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-07/08. All zoom anchors are sample positions. Changing magnification
//! or scrolling must not seek the engine.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Focus {
    Left,
    Right,
    Center,
    Playhead,
    #[default]
    Mouse,
    Edit,
}
pub(super) const FOCUS: [(Focus, &str); 6] = [
    (Focus::Left, "Влево"),
    (Focus::Right, "Вправо"),
    (Focus::Center, "По центру"),
    (Focus::Playhead, "Указатель воспр."),
    (Focus::Mouse, "Мышь"),
    (Focus::Edit, "Точка правки"),
];
// Camera::update rounds half a span up when applying a centered
// anchor. Use the same rule when capturing it, including a one-sample
// selection, or each round trip across an odd span loses one sample.
fn center(start: i64, span: i64) -> i64 {
    start + span / 2 + span % 2
}

impl Focus {
    pub(super) fn next(self) -> Self {
        FOCUS[(FOCUS
            .iter()
            .position(|(f, _)| *f == self)
            .unwrap_or_default()
            + 1)
            % FOCUS.len()]
        .0
    }
    fn anchor(self, s: Scale, head: i64, edit: i64, pointer: Option<Pixels>) -> (i64, f64) {
        let middle = (center(s.start, s.span), 0.5);
        let at = |pos: i64| {
            let frac = (pos - s.start) as f64 / s.span.max(1) as f64;
            (
                pos,
                if (0.0..=1.0).contains(&frac) {
                    frac
                } else {
                    0.5
                },
            )
        };
        match self {
            Self::Left => (s.start, 0.),
            Self::Right => (s.start + s.span, 1.),
            Self::Center => middle,
            Self::Playhead => at(head),
            Self::Edit => at(edit),
            Self::Mouse => {
                let Some(x) = pointer else { return middle };
                // The editor lays out its edges in whole physical pixels.
                // Recover those integers before subtracting: at fractional
                // DPI even the right edge can otherwise appear outside.
                let device = |x: f32| f64::from((x * s.dpi).round());
                let ratio = (device(f32::from(x)) - device(s.left)) / device(s.width).max(1.);
                if (0.0..=1.0).contains(&ratio) {
                    (s.start + (s.span as f64 * ratio).round() as i64, ratio)
                } else {
                    middle
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub(super) struct Snapshot {
    samples: u32,
    zoom: u32,
    quarters: u8,
    start: i64,
}
impl Snapshot {
    pub(super) fn new(p: Layout, start: i64) -> Self {
        Self {
            samples: p.timing.samples_per_pixel,
            zoom: p.zoom,
            quarters: p.zoom_quarters,
            start,
        }
    }
}
impl Live {
    pub(super) fn zoom_at(&mut self, scale: Scale, steps: i32, x: Option<Pixels>) {
        if steps == 0 || (steps > 0 && scale.span <= 1) {
            return;
        }
        let p = self.views.current;
        let old = p.zoom.ilog2() as i32 * 4 + i32::from(p.zoom_quarters);
        let next = (old + steps).clamp(0, 120);
        if next == old {
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let (frame, ratio) = p.zoom_focus.anchor(
            scale,
            self.visible_head(self.display_sample),
            self.edit_point(s),
            x,
        );
        self.change(|p| {
            p.zoom = 1 << (next / 4);
            p.zoom_quarters = (next % 4) as u8;
        });
        self.camera.anchor(frame, ratio);
    }
    pub(super) fn zoom_range(&mut self, a: i64, b: i64) {
        if a >= b {
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let ratio = s.snap.session.end as f64 / ((b - a) as f64 * 1.1);
        let level = (4. * ratio.log2()).floor().clamp(0., 120.) as u32;
        self.change(|p| {
            p.timing.samples_per_pixel = 0;
            p.zoom = 1 << (level / 4);
            p.zoom_quarters = (level % 4) as u8;
        });
        self.camera.anchor(center(a, b - a), 0.5);
    }
    pub(super) fn navigate(&mut self, cmd: &str) -> Result<(), String> {
        if self.gesture.is_some() || !matches!(self.views.current.page, Page::Editor | Page::Split)
        {
            return Err(crate::tr("Для перемещения завершите жест и откройте редактор").into());
        }
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        match cmd {
            "in" => self.zoom(1),
            "out" => self.zoom(-1),
            "all" => self.zoom(0),
            "selection" => {
                let (a, b) = self
                    .edit_extent(s)
                    .ok_or(crate::tr("Выберите область или диапазон"))?;
                self.zoom_range(a, b);
            }
            "toggle" => {
                let dest = self.last_zoom.ok_or(crate::tr("Нет прежнего масштаба"))?;
                let here = Snapshot::new(self.views.current, self.camera.start);
                self.change(|p| {
                    p.timing.samples_per_pixel = dest.samples;
                    p.zoom = dest.zoom;
                    p.zoom_quarters = dest.quarters;
                });
                self.camera.anchor(dest.start, 0.);
                self.last_zoom = Some(here);
            }
            "up" | "down" => {
                let h = self.scroll.viewport_bounds().size.height;
                self.scroll
                    .scroll_by(h * if cmd == "down" { 0.9 } else { -0.9 });
            }
            "forward" | "back" | "screen_forward" | "screen_back" => {
                let step = if cmd.starts_with("screen_") {
                    self.camera.span()
                } else {
                    (self.camera.span().saturating_mul(3) / 4).max(1)
                };
                self.camera.scroll(
                    self.camera
                        .start
                        .saturating_add(if cmd.ends_with("forward") {
                            step
                        } else {
                            -step
                        }),
                );
            }
            _ => return Err(crate::tr("Нет такой команды перемещения").into()),
        }
        Ok(())
    }
    pub(super) fn go_view(&mut self, cmd: &str) {
        if let Err(m) = self.navigate(cmd) {
            self.status = m;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Camera, Focus, Layout, Scale, center, px};
    use std::time::Instant;
    #[test]
    fn anchors_are_in_session_samples_not_screen_coordinates() {
        let s = Scale {
            left: 314.,
            width: 1000.,
            start: 24000,
            span: 48000,
            dpi: 2.,
        };
        let pos = |f: Focus| f.anchor(s, 36000, 120000, Some(px(1064.)));
        assert_eq!(pos(Focus::Mouse), (60000, 0.75));
        assert_eq!(pos(Focus::Playhead), (36000, 0.25));
        assert_eq!(pos(Focus::Edit), (120000, 0.5));
        assert_eq!(pos(Focus::Left), (24000, 0.));
        assert_eq!(pos(Focus::Right), (72000, 1.));
        assert_eq!(pos(Focus::Center), (48000, 0.5));
        assert_eq!(Focus::Edit.next(), Focus::Left);
    }

    #[test]
    fn center_survives_repeated_zoom_on_odd_spans() {
        let mut s = Scale {
            left: 0.,
            width: 1200.,
            start: 4_000_000_000,
            span: 101,
            dpi: 1.,
        };
        let original = s.start;
        let mut camera = Camera::default();
        camera.base_span = Some(101);
        let now = Instant::now();
        for _ in 0..100 {
            for zoom in [2, 1] {
                let (frame, ratio) = Focus::Center.anchor(s, 0, 0, None);
                camera.anchor(frame, ratio);
                let layout = Layout {
                    zoom,
                    ..Layout::default()
                };
                (s.start, s.span, _) = camera.update(layout, 0, 5_000_000_000, false, now);
            }
        }
        assert_eq!(s.start, original);
    }

    #[test]
    fn mouse_uses_physical_pixels_at_fractional_scale() {
        let dpi = 1.5;
        let s = Scale {
            left: 314. / dpi,
            width: 1202. / dpi,
            start: 4_000_000_000,
            span: 1202 * 1_000_000,
            dpi,
        };
        for x in [0, 1, 601, 1201, 1202] {
            let pointer = px((314 + x) as f32 / dpi);
            let (frame, ratio) = Focus::Mouse.anchor(s, 0, 0, Some(pointer));
            assert_eq!(frame, s.start + x * 1_000_000, "physical x={x}");
            assert_eq!(ratio, x as f64 / 1202.);
        }
    }

    #[test]
    fn centered_selection_keeps_both_sample_edges_visible() {
        let mut camera = Camera::default();
        let layout = Layout {
            zoom: 1,
            ..Layout::default()
        };
        for len in 1..=16 {
            for span in len..=len + 4 {
                camera.base_span = Some(span);
                camera.anchor(center(24000, len), 0.5);
                let (start, width, _) = camera.update(layout, 0, 48000, false, Instant::now());
                assert!(start <= 24000 && start + width >= 24000 + len);
            }
        }
    }

    #[test]
    fn repeated_block_does_not_send_follow_back_across_a_page() {
        use super::super::{Follow, play_clock::PlayClock};
        use std::time::Duration;

        let now = Instant::now();
        let t = |ms| now + Duration::from_millis(ms);
        for follow in [Follow::Page, Follow::Fixed] {
            let layout = Layout {
                zoom: 4,
                follow,
                ..Layout::default()
            };
            let mut camera = Camera::default();
            let mut clock = PlayClock::default();
            camera.update(layout, 0, 96000, true, now);
            clock.report(now, 21600, 48000, 2048, 1.);
            clock.report(t(33), 23648, 48000, 2048, 1.);
            let mut left = |clock: &mut PlayClock, time| {
                let (head, _) = clock.position(time, 23648, 48000, 96000);
                camera.update(layout, head, 96000, true, time).0
            };
            let before = left(&mut clock, t(65));
            if follow == Follow::Page {
                assert_eq!(before, 24000);
            }
            clock.report(t(66), 23648, 48000, 2048, 1.);
            assert!(left(&mut clock, t(67)) >= before);
            // A real locate in the opposite direction must take effect.
            clock.report(t(99), 800, 48000, 2048, 1.);
            let (head, advance) = clock.position(t(100), 800, 48000, 96000);
            assert_eq!((head, advance), (800, false));
            assert_eq!(camera.update(layout, head, 96000, true, t(100)).0, 0);
        }
    }
}
