// SPDX-License-Identifier: GPL-3.0-or-later
//! Timings of the editor's CPU work. This does not measure GPU presentation.
//! Observe existing frames only. Never invalidate the window or touch the RT thread.
use super::*;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

const SIZE: usize = 120;
const NAMES: [&str; 4] = ["clip", "scrub", "rolling", "zoom"];
const LABELS: [&str; 4] = ["Регион", "Головка", "Воспроизведение", "Масштаб"];

#[derive(Clone, Default)]
pub(super) struct Frames {
    history: Rc<RefCell<[Series; 4]>>,
    events: u32,
    wheel: bool,
    last: Option<(usize, Instant)>,
}
#[derive(Default)]
struct Series {
    frames: VecDeque<Frame>,
}
struct Frame {
    interval: Option<u32>,
    build: u32,
    events: u32,
}
fn us(duration: Duration) -> u32 {
    duration.as_micros().min(u128::from(u32::MAX)) as u32
}
fn quantiles(mut values: Vec<u32>) -> Option<[f64; 2]> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    Some([50, 95].map(|percentile| {
        let rank = (values.len() * percentile).div_ceil(100);
        f64::from(values[rank - 1]) / 1000.
    }))
}
impl Series {
    fn push(&mut self, frame: Frame) {
        if self.frames.len() == SIZE {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }
    fn build(&self) -> Option<[f64; 2]> {
        quantiles(self.frames.iter().map(|f| f.build).collect())
    }
    fn interval(&self) -> Option<[f64; 2]> {
        quantiles(self.frames.iter().filter_map(|f| f.interval).collect())
    }
}
impl Frames {
    pub(super) fn gesture(&mut self, wheel: bool) {
        self.events = self.events.saturating_add(1);
        self.wheel |= wheel;
    }
    pub(super) fn status(&self) -> Value {
        let mut result = json!({});
        for (i, s) in self.history.borrow().iter().enumerate() {
            if !s.frames.is_empty() {
                result[NAMES[i]] = json!({"frames":s.frames.len(),"events":s.frames.iter().map(|f|u64::from(f.events)).sum::<u64>(),"build_ms":s.build(),"interval_ms":s.interval()});
            }
        }
        result
    }
    pub(super) fn labels(&self) -> Vec<(&'static str, String)> {
        self.history
            .borrow()
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let [median, p95] = s.build()?;
                let period = s
                    .interval()
                    .map_or_else(|| "—".to_owned(), |[m, p]| format!("{m:.1} / {p:.1}"));
                Some((
                    crate::tr(LABELS[i]),
                    format!("{median:.1} / {p95:.1}    ·    {period}"),
                ))
            })
            .collect()
    }
    pub(super) fn sample(
        &mut self,
        now: Instant,
        gesture: Option<&Gesture>,
        rolling: bool,
    ) -> Option<impl IntoElement + use<>> {
        let events = std::mem::take(&mut self.events);
        let wheel = std::mem::take(&mut self.wheel);
        let last = self.last.take();
        let kind = match gesture {
            Some(Gesture::Clip(_) | Gesture::MidiClip(_)) => 0,
            Some(Gesture::Scrub(_)) => 1,
            None if wheel => 3,
            None if rolling => 2,
            _ => return None,
        };
        let interval = last
            .filter(|(k, _)| *k == kind)
            .map(|(_, t)| now.saturating_duration_since(t))
            .filter(|d| *d < Duration::from_millis(250))
            .map(us);
        self.last = Some((kind, now));
        let history = self.history.clone();
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, _, _| {
                    let build = us(now.elapsed());
                    history.borrow_mut()[kind].push(Frame {
                        build,
                        events,
                        interval,
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .w(px(1.))
            .h(px(1.)),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{Frame, SIZE, Series, quantiles};
    #[test]
    fn bounded_intervals_do_not_count_the_first_frame_as_zero() {
        let mut h = Series::default();
        for n in 0..=SIZE {
            h.push(Frame {
                build: n as u32 * 1000,
                events: 1,
                interval: (n > 1).then_some(16000),
            });
        }
        assert_eq!(h.frames.len(), SIZE);
        assert_eq!(h.build(), Some([60., 114.]));
        assert_eq!(h.interval(), Some([16., 16.]));
        assert_eq!(quantiles(vec![]), None);
    }
}
