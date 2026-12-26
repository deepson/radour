// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-08. Test the actual Linux backend policy without opening a display.
#[path = "../../../vendor/gpui_platform_linux/src/linux/x11/cadence.rs"]
mod cadence;
use cadence::next_x11_tick;
use std::time::{Duration, Instant};

#[test]
fn keep_phase_under_budget() {
    let now = Instant::now();
    for period in [6944, 8333, 16000, 16667, 33333] {
        let interval = Duration::from_micros(period);
        let work = Duration::from_micros(period - 1);
        assert_eq!(next_x11_tick(now, interval, now + work), now + interval);
    }
}

#[test]
fn miss_one_deadline_without_adding_a_whole_interval() {
    let base = Instant::now();
    let period = Duration::from_millis(16);
    for elapsed in [16000, 16001, 20700, 40000, 36_000_000_000] {
        let finish = base + Duration::from_micros(elapsed);
        let tick = next_x11_tick(base, period, finish);
        assert!(tick > finish && tick <= finish + Duration::from_millis(1));
        assert_eq!(
            next_x11_tick(tick, period, tick + period / 2),
            tick + period
        );
    }
}
