// SPDX-License-Identifier: GPL-3.0-or-later
//! Display-only movement between engine reports. Compare Ardour 9.8
//! gtk2_ardour/editor.cc, Editor::super_rapid_screen_update. Our clock
//! receives asynchronous snapshots, sometimes several per paint.
use std::time::{Duration, Instant};

const HORIZON: Duration = Duration::from_millis(65);

fn frames(d: Duration, rate: u32, speed: f64) -> i64 {
    (d.as_secs_f64() * f64::from(rate) * speed).round() as i64
}

#[derive(Default)]
pub(super) struct PlayClock {
    anchor: Option<(Instant, i64)>,
    speed: f64,
    phase: Option<i64>,
    last_drawn: i64,
}

impl PlayClock {
    pub fn report(&mut self, time: Instant, sample: i64, rate: u32, block: u32, speed: f64) {
        let previous = self.anchor.replace((time, sample));
        let phase = self.phase.take();
        let prior = std::mem::replace(&mut self.speed, speed);
        if let Some((then, prev)) = previous
            && prior == speed
            && speed.is_finite()
            && speed != 0.
        {
            let dt = time.saturating_duration_since(then);
            let elapsed = frames(dt, rate, speed);
            let diff = sample.saturating_sub(prev);
            // Reject stale packets, loops, stalls, and discontinuous seeks.
            // Successive JACK blocks can land on either side of a poll.
            let tolerance = i64::from(block)
                .saturating_add(i64::from(rate) / 125)
                .min(i64::from(rate) / 20);
            if dt <= HORIZON * 2
                && diff.signum() == elapsed.signum()
                && diff != 0
                && diff.abs_diff(elapsed) <= tolerance as u64
            {
                let predicted = phase.unwrap_or(prev).saturating_add(elapsed);
                let error = predicted
                    .saturating_sub(sample)
                    .clamp(-tolerance, tolerance);
                self.phase = Some(sample.saturating_add(error * 3 / 4));
                return;
            }
        }
        self.last_drawn = sample;
    }

    pub fn position(&mut self, now: Instant, actual: i64, rate: u32, end: i64) -> (i64, bool) {
        let (Some((at, last)), Some(phase)) = (self.anchor, self.phase) else {
            return (actual, false);
        };
        let reverse = self.speed < 0.;
        if actual != last || if reverse { actual <= 0 } else { actual >= end } {
            return (actual, false);
        }
        let dt = now.saturating_duration_since(at);
        let edge = actual.saturating_add(frames(HORIZON, rate, self.speed));
        let projected = phase.saturating_add(frames(dt.min(HORIZON), rate, self.speed));
        let limit = if reverse { edge.max(0) } else { edge.min(end) };
        self.last_drawn = if reverse {
            projected.min(self.last_drawn).max(limit)
        } else {
            projected.max(self.last_drawn).min(limit)
        };
        (self.last_drawn, dt < HORIZON && self.last_drawn != limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advances_at_display_cadence_without_cruising_past_stale_reports() {
        let mut roll = PlayClock::default();
        let now = Instant::now();
        let t = |n| now + Duration::from_millis(n);
        roll.report(now, 0, 48000, 512, 1.);
        assert_eq!(roll.position(t(12), 0, 48000, 48000), (0, false));
        roll.report(t(32), 1536, 48000, 512, 1.);
        assert_eq!(roll.position(t(48), 1536, 48000, 48000), (2304, true));
        assert_eq!(roll.position(t(62), 1536, 48000, 2500), (2500, false));
        assert_eq!(roll.position(t(1000), 1536, 48000, 48000), (4656, false));
        assert_eq!(roll.position(t(1001), 400, 48000, 48000), (400, false));
    }
    #[test]
    fn reverse_half_speed_and_direction_changes_anchor_at_engine_positions() {
        let mut clock = PlayClock::default();
        let now = Instant::now();
        let t = |n| now + Duration::from_millis(n);
        clock.report(now, 4800, 48000, 512, -0.5);
        clock.report(t(32), 4032, 48000, 512, -0.5);
        assert_eq!(clock.position(t(48), 4032, 48000, 48000), (3648, true));
        assert_eq!(clock.position(t(200), 4032, 48000, 48000), (2472, false));
        clock.report(t(250), 1200, 48000, 512, 2.);
        assert_eq!(clock.position(t(259), 1200, 48000, 48000), (1200, false));
        clock.report(t(282), 4272, 48000, 512, 2.);
        assert_eq!(clock.position(t(298), 4272, 48000, 48000), (5808, true));
        clock.report(t(320), 2016, 48000, 512, -1.);
        clock.report(t(352), 480, 48000, 512, -1.);
        assert_eq!(clock.position(t(370), 480, 48000, 48000), (0, false));
    }
    #[test]
    fn block_jitter_is_monotone_and_loop_stall_and_seek_reanchor() {
        let mut roll = PlayClock::default();
        let now = Instant::now();
        let t = |n| now + Duration::from_millis(n);
        roll.report(now, 0, 48000, 1024, 1.);
        let mut last = 0;
        for (ms, sample) in [(33, 2048), (67, 3072), (100, 5120), (133, 6144)] {
            roll.report(t(ms), sample, 48000, 1024, 1.);
            for offset in [0, 16, 32] {
                let (frame, _) = roll.position(t(ms + offset), sample, 48000, 50000);
                assert!(frame >= last);
                assert!(frame.abs_diff(48 * (ms + offset) as i64) < 512);
                last = frame;
            }
        }
        for (ms, sample) in [(167, 128), (201, 128), (234, 42000), (701, 43024)] {
            roll.report(t(ms), sample, 48000, 1024, 1.);
            assert_eq!(
                roll.position(t(ms + 10), sample, 48000, 50000),
                (sample, false)
            );
        }
    }
}
