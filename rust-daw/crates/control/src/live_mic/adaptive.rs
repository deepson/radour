// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in clock recovery for one remote monitor. The only observation is
//! available audio in source frames. There are no wall-clock or IPC calls.
use super::{Arrival, Error, Feedback, Monitor, Packet, Plan, Report};

const SCALE: u64 = 1 << 48;
const PPM: f64 = 1_000_000.0;
const FILTER_SECONDS: f64 = 0.5;
// PI gains (2w, w²) for the integral of the clock-rate error. A slow
// response rejects the fill ripple produced by discrete packet arrivals.
const OMEGA: f64 = 0.6;

/// Absolute deviation from the nominal rate ratio and its maximum rate of
/// change per second of listener time. Independent of callbacks per second.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_ppm: u32,
    pub slew_ppm_per_second: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_ppm: 2500,
            slew_ppm_per_second: 1500,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    /// Source frames at the midpoint of a local period, averaged over time.
    pub filtered_frames: f64,
    pub target_frames: f64,
    /// Rate requested by the controller and rate selected for the next block.
    pub requested_ppm: f64,
    pub correction_ppm: f64,
    pub input_per_output: f64,
}

pub struct AdaptiveMonitor {
    monitor: Monitor,
    state: State,
    nominal: f64,
    low: f64,
    high: f64,
    slew: f64,
    integral: f64,
    step: u64,
}

impl AdaptiveMonitor {
    /// Initial clock measurements seed the controller. Leave at least one
    /// packet on each side of the target for a usable control range.
    pub fn new(plan: Plan, limits: Limits) -> Result<Self, Error> {
        let b = plan.buffering;
        if b.delay == 0 || b.delay + 1 >= b.window {
            return Err(Error::Window);
        }
        if !(1..=5000).contains(&limits.max_ppm) || limits.slew_ppm_per_second == 0 {
            return Err(Error::RateMismatch);
        }
        let nominal = f64::from(plan.stream.rate.get()) / f64::from(plan.local_rate.get());
        let limit = f64::from(limits.max_ppm);
        // Keep the existing renderer's [1/2, 2] work bound even at the
        // extreme nominal ratios.
        let low = (-limit).max((0.5 / nominal - 1.0) * PPM);
        let high = limit.min((2.0 / nominal - 1.0) * PPM);
        if low > high {
            return Err(Error::RateMismatch);
        }
        let initial =
            ((plan.source as f64 / plan.local as f64 / nominal - 1.0) * PPM).clamp(low, high);
        let target = (b.delay as f64 + 0.5) * b.frames as f64;
        let mut result = Self {
            monitor: Monitor::new(plan)?,
            state: State {
                filtered_frames: target,
                target_frames: target,
                requested_ppm: initial,
                correction_ppm: initial,
                input_per_output: nominal,
            },
            nominal,
            low,
            high,
            slew: f64::from(limits.slew_ppm_per_second),
            integral: initial,
            step: 0,
        };
        result.select(initial);
        Ok(result)
    }

    pub fn push(&mut self, packet: Packet<'_>) -> Result<Arrival, Error> {
        self.monitor.push(packet)
    }

    pub fn report(&self) -> Report {
        self.monitor.report()
    }

    pub fn feedback(&self) -> Feedback {
        self.monitor.feedback()
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn revoke(&mut self) {
        self.monitor.revoke();
    }

    fn select(&mut self, ppm: f64) {
        let ratio = self.nominal * (1.0 + ppm / PPM);
        self.step = ((ratio * SCALE as f64).round() as u64).clamp(SCALE / 2, SCALE * 2);
        self.state.input_per_output = self.step as f64 / SCALE as f64;
        self.state.correction_ppm = ppm;
    }

    fn update(&mut self, active: u64, buffered: u32) {
        let m = &self.monitor;
        // Correct for the partially consumed block, interpolation lookahead
        // and fractional phase. A whole-packet counter alone is too coarse.
        let tail = if m.valid { m.block.len() - m.index } else { 0 };
        let available =
            (buffered as usize * m.block.len() + tail) as f64 + 1.0 + f64::from(m.right.is_some())
                - f64::from(m.advance)
                - m.phase as f64 / SCALE as f64;
        let midpoint = available + active as f64 * self.state.input_per_output * 0.5;
        let dt = active as f64 / f64::from(m.plan.local_rate.get());

        // Filter short delivery bursts. Express the remaining error in
        // seconds so the loop gains work across sample rates and packet sizes.
        let s = &mut self.state;
        s.filtered_frames += dt / (FILTER_SECONDS + dt) * (midpoint - s.filtered_frames);
        let error = (s.filtered_frames - s.target_frames) / f64::from(m.plan.stream.rate.get());
        let proportional = 2.0 * OMEGA * error * PPM;
        let delta = OMEGA * OMEGA * error * dt * PPM;
        let request = self.integral + proportional + delta;
        s.requested_ppm = request.clamp(self.low, self.high);
        let change = self.slew * dt;
        let next = s
            .requested_ppm
            .clamp(s.correction_ppm - change, s.correction_ppm + change);
        // Do not wind up the integrator against either the speed or slew limit.
        if (request - next) * delta <= 0.0 {
            self.integral = (self.integral + delta).clamp(self.low, self.high);
        }
        self.select(next);
    }

    /// The observed block controls only subsequent blocks. Startup, missing
    /// audio and terminal silence must not train the clock estimator.
    pub fn render(&mut self, out: &mut [f32]) -> Result<Feedback, Error> {
        let active = (out.len() as u64).saturating_sub(self.monitor.remaining_delay);
        let before = self.monitor.feedback();
        let after = self.monitor.render_at(out, self.step, SCALE)?;
        if active > 0
            && after.end.is_none()
            && before.lost == after.lost
            && before.silent_frames == after.silent_frames
        {
            self.update(active, after.buffered);
        }
        Ok(after)
    }
}
