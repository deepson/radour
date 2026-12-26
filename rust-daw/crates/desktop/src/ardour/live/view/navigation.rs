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
        let middle = (s.start + s.span / 2, 0.5);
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
                let x = (f32::from(x) * s.dpi).round() / s.dpi;
                let ratio = f64::from(x - s.left) / f64::from(s.width);
                if (0.0..=1.0).contains(&ratio) {
                    (s.time(px(x)), ratio)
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
            self.visible_head(s.snap.session.transport.sample),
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
        self.camera.anchor(a + (b - a) / 2, 0.5);
    }
    pub(super) fn navigate(&mut self, cmd: &str) -> Result<(), String> {
        if self.gesture.is_some() || !matches!(self.views.current.page, Page::Editor | Page::Split)
        {
            return Err("Для перемещения завершите жест и откройте редактор".into());
        }
        let s = self.state.as_ref().ok_or("Нет сессии")?;
        match cmd {
            "in" => self.zoom(1),
            "out" => self.zoom(-1),
            "all" => self.zoom(0),
            "selection" => {
                let (a, b) = self.edit_extent(s).ok_or("Выберите область или диапазон")?;
                self.zoom_range(a, b);
            }
            "toggle" => {
                let dest = self.last_zoom.ok_or("Нет прежнего масштаба")?;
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
            _ => return Err("Нет такой команды перемещения".into()),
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
    use super::{Focus, Scale, px};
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
}
