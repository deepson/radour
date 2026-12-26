// SPDX-License-Identifier: Apache-2.0
use std::time::{Duration, Instant};

// DAW Lab modification to gpui_platform_linux 0.3.0, December 2026.
// Keep the original display phase while a frame fits its interval. Once
// late, schedule one fresh frame after yielding to other calloop sources.
// Never loop through elapsed ticks or present multiple catch-up frames.
pub(super) fn next_x11_tick(scheduled: Instant, interval: Duration, now: Instant) -> Instant {
    let next = scheduled + interval;
    if next > now {
        next
    } else {
        now + Duration::from_micros(500)
    }
}
