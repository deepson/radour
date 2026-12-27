// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted under GPL-2.0-or-later from Ardour 9.8.
// Copyright (C) 2011-2012 Carl Hetherington
// Copyright (C) 2011-2017 Paul Davis
// Copyright (C) 2013 John Emmas
// Copyright (C) 2014-2017 Robin Gareus
//! MIX-03, planar audio from one mono or stereo strip into a stereo destination.
//!
//! The caller supplies already evaluated control values. There is no session,
//! plugin loader or automation reader in the audio path. The default pan law
//! follows the optimized Linux Waf build. Compare against the actual modules
//! with `tools/lab/perf/panner_reference.py`.
//!
//! * <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/panners/1in2out/panner_1in2out.cc>
//! * <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/panners/2in2out/panner_2in2out.cc>
//! * <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/panners/stereobalance/panner_balance.cc>
//! * <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/pbd/controllable.cc#L83-L99>
//! * <https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/io.cc#L1682-L1707>

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanMode {
    /// Mono to stereo, using the Ardour quadratic pan law.
    Mono,
    /// Stereo to stereo, two independently panned inputs.
    Stereo,
    /// Stereo Balance, only attenuates the side opposite the pan direction.
    Balance,
}

impl PanMode {
    pub fn inputs(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo | Self::Balance => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanError {
    Position,
    Width,
    Gain,
    Channels,
    Frames,
}

impl fmt::Display for PanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Position => "pan position must be in 0..=1",
            Self::Width => "invalid signed pan width",
            Self::Gain => "pan gain must be finite",
            Self::Channels => "wrong channel count for this panner",
            Self::Frames => "unequal plane or automation lengths",
        })
    }
}

impl std::error::Error for PanError {}

fn plane_length(input: &[&[f32]], output: &[&mut [f32]]) -> Result<usize, PanError> {
    if input.is_empty() || output.is_empty() {
        return Err(PanError::Channels);
    }
    let n = input[0].len();
    if input.iter().any(|x| x.len() != n) || output.iter().any(|x| x.len() != n) {
        return Err(PanError::Frames);
    }
    Ok(n)
}

/// The unpanned path in Delivery, including a direct 1→1 strip. There must
/// be at least one plane on each side. Extra outputs copy the last source.
/// Extra inputs are discarded, never summed into the last output.
pub fn copy_to_outputs(input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), PanError> {
    plane_length(input, output)?;
    copy_planes(input, output);
    Ok(())
}

fn copy_planes(input: &[&[f32]], output: &mut [&mut [f32]]) {
    for (ch, out) in output.iter_mut().enumerate() {
        out.copy_from_slice(input[ch.min(input.len() - 1)]);
    }
}

// The reference folds 1 - scale to f32 before adding the varying term.
// In particular an endpoint here is one representable step below unity.
fn law(x: f32) -> f32 {
    const SCALE: f32 = -0.831_783_1;
    x * (SCALE * x + (1.0 - SCALE))
}

fn mono(right: f32) -> [f32; 2] {
    [law(1.0 - right), law(right)]
}

fn balance(position: f32) -> [f32; 2] {
    if position > 0.5 {
        [2.0 - 2.0 * position, 1.0]
    } else {
        [1.0, 2.0 * position]
    }
}

// Input major, left input accumulated into both destinations first.
// The stored stereo centre is a double. Round only the final positions.
fn gains(
    mode: PanMode,
    position: f64,
    width: f64,
    stored: bool,
) -> Result<[[f32; 2]; 2], PanError> {
    if !(0.0..=1.0).contains(&position) {
        return Err(PanError::Position);
    }
    if !(-1.0..=1.0).contains(&width) {
        return Err(PanError::Width);
    }
    // Controllable::set_state reads XML through a float before passing
    // the values to double controls. Live edits keep double precision.
    let (position, width) = if stored {
        (f64::from(position as f32), f64::from(width as f32))
    } else {
        (position, width)
    };
    Ok(match mode {
        PanMode::Mono => [mono(position as f32), [0.0; 2]],
        PanMode::Stereo => {
            let limit = position.min(1.0 - position);
            let half = (width * 0.5).clamp(-limit, limit);
            [
                mono((position - half) as f32),
                mono((position + half) as f32),
            ]
        }
        PanMode::Balance => {
            let [l, r] = balance(position as f32);
            [[l, 0.0], [0.0, r]]
        }
    })
}

// Ardour chooses a hardware-optimized mixer at engine startup. Only its
// mix_buffers_with_gain calls use FMA on this target. The ramp and the
// per-frame automation loops inside the Waf panners use separate operations.
fn fused_mixer() -> bool {
    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    {
        std::arch::is_x86_feature_detected!("fma")
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
    {
        false
    }
}

fn mix(src: &[f32], dst: &mut [f32], gain: f32, fused: bool) {
    if gain == 0.0 {
        return;
    }
    if gain == 1.0 {
        for (out, x) in dst.iter_mut().zip(src) {
            *out += x;
        }
    } else if fused {
        for (out, x) in dst.iter_mut().zip(src) {
            *out = x.mul_add(gain, *out);
        }
    } else {
        for (out, x) in dst.iter_mut().zip(src) {
            *out += x * gain;
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PathGain {
    current: f32,
    interpolation: f32,
    target: f32,
}

impl PathGain {
    fn new(gain: f32) -> Self {
        Self {
            current: gain,
            interpolation: gain,
            target: gain,
        }
    }

    fn distribute(&mut self, src: &[f32], dst: &mut [f32], gain: f32, fused: bool) {
        let difference = self.target - self.current;
        let mut start = 0;
        if f64::from(difference.abs()) > 0.002 {
            start = src.len().min(64);
            let delta = difference / start as f32;
            for i in 0..start {
                self.interpolation += delta;
                // The original uses a double 0.9 and a float subtraction.
                self.current = (f64::from(self.interpolation)
                    + 0.9 * f64::from(self.current - self.interpolation))
                    as f32;
                dst[i] += src[i] * gain * self.current;
            }
        } else {
            *self = Self::new(self.target);
        }
        mix(&src[start..], &mut dst[start..], self.current * gain, fused);
    }
}

/// One independent state per strip or send. All sample processing uses only
/// the caller's planes and this fixed-size state. Validation precedes writes.
#[derive(Clone, Debug)]
pub struct Panner {
    mode: PanMode,
    paths: [[PathGain; 2]; 2],
    bypassed: bool,
    fused: bool,
}

impl Panner {
    /// Load a saved XML position (0 left, 0.5 centre, 1 right) immediately.
    /// Width is signed, in −1..=1. Only Stereo uses it. At a saved centre
    /// close to an edge the width is reduced symmetrically to fit both inputs.
    pub fn new(mode: PanMode, position: f64, width: f64) -> Result<Self, PanError> {
        Ok(Self {
            mode,
            paths: gains(mode, position, width, true)?.map(|row| row.map(PathGain::new)),
            bypassed: false,
            fused: fused_mixer(),
        })
    }

    /// Set a new legal manual target. Unlike loading a saved state, moving
    /// the controls cannot push one of the stereo inputs past either edge.
    /// Changes are smoothed over successive process calls.
    pub fn set_target(&mut self, position: f64, width: f64) -> Result<(), PanError> {
        let next = gains(self.mode, position, width, false)?;
        if self.mode == PanMode::Stereo
            && (position - width.abs() * 0.5 < 0.0 || position + width.abs() * 0.5 > 1.0)
        {
            return Err(PanError::Width);
        }
        for (paths, row) in self.paths.iter_mut().zip(next) {
            for (path, target) in paths.iter_mut().zip(row) {
                path.target = target;
            }
        }
        Ok(())
    }

    /// Bypass duplicates mono or passes stereo directly. An outstanding
    /// manual ramp stays suspended while the pan stage is bypassed.
    pub fn set_bypassed(&mut self, yes: bool) {
        self.bypassed = yes;
    }

    /// Replace two output planes. Gain is a linear multiplier, applied after
    /// the pan law. Input and output planes must all have the same length.
    pub fn process(
        &mut self,
        input: &[&[f32]],
        output: &mut [&mut [f32]],
        gain: f32,
    ) -> Result<(), PanError> {
        self.block(input, output, gain, false)
    }

    /// Add to a previous mix without clearing either output plane.
    pub fn process_add(
        &mut self,
        input: &[&[f32]],
        output: &mut [&mut [f32]],
        gain: f32,
    ) -> Result<(), PanError> {
        self.block(input, output, gain, true)
    }

    fn frames(&self, input: &[&[f32]], output: &[&mut [f32]]) -> Result<usize, PanError> {
        if input.len() != self.mode.inputs() || output.len() != 2 {
            return Err(PanError::Channels);
        }
        plane_length(input, output)
    }

    fn direct(&self, input: &[&[f32]], output: &mut [&mut [f32]], gain: f32, add: bool) {
        if !add && gain == 1.0 {
            copy_planes(input, output);
            return;
        }
        for (ch, out) in output.iter_mut().enumerate() {
            let src = input[ch.min(input.len() - 1)];
            if add {
                mix(src, out, gain, self.fused);
            } else if gain == 0.0 {
                out.fill(0.0);
            } else {
                for (dst, x) in out.iter_mut().zip(src) {
                    *dst = x * gain;
                }
            }
        }
    }

    fn block(
        &mut self,
        input: &[&[f32]],
        output: &mut [&mut [f32]],
        gain: f32,
        add: bool,
    ) -> Result<(), PanError> {
        let n = self.frames(input, output)?;
        if !gain.is_finite() {
            return Err(PanError::Gain);
        }
        if n == 0 {
            return Ok(());
        }
        if self.bypassed {
            self.direct(input, output, gain, add);
            return Ok(());
        }
        if !add {
            for out in output.iter_mut() {
                out.fill(0.0);
            }
        }
        for (i, src) in input.iter().enumerate() {
            for (j, out) in output.iter_mut().enumerate() {
                if self.mode != PanMode::Balance || i == j {
                    self.paths[i][j].distribute(src, out, gain, self.fused);
                }
            }
        }
        Ok(())
    }

    /// Render already evaluated Evoral positions, one per frame. Supply a
    /// signed width plane for Stereo, an empty slice otherwise. As in native
    /// distribute_automated, upstream faders are separate and manual pan
    /// interpolation is untouched. Each automated voice clips independently.
    pub fn process_automated(
        &self,
        input: &[&[f32]],
        output: &mut [&mut [f32]],
        positions: &[f32],
        widths: &[f32],
    ) -> Result<(), PanError> {
        self.automated(input, output, positions, widths, false)
    }

    /// Same automation, accumulating into existing planes.
    pub fn process_automated_add(
        &self,
        input: &[&[f32]],
        output: &mut [&mut [f32]],
        positions: &[f32],
        widths: &[f32],
    ) -> Result<(), PanError> {
        self.automated(input, output, positions, widths, true)
    }

    fn automated(
        &self,
        input: &[&[f32]],
        output: &mut [&mut [f32]],
        positions: &[f32],
        widths: &[f32],
        add: bool,
    ) -> Result<(), PanError> {
        let n = self.frames(input, output)?;
        if positions.len() != n || widths.len() != if self.mode == PanMode::Stereo { n } else { 0 }
        {
            return Err(PanError::Frames);
        }
        if positions.iter().any(|p| !(0.0..=1.0).contains(p)) {
            return Err(PanError::Position);
        }
        if widths.iter().any(|w| !(-1.0..=1.0).contains(w)) {
            return Err(PanError::Width);
        }
        if self.bypassed {
            self.direct(input, output, 1.0, add);
            return Ok(());
        }
        if !add {
            for out in output.iter_mut() {
                out.fill(0.0);
            }
        }
        for (i, src) in input.iter().enumerate() {
            for (t, &p) in positions.iter().enumerate() {
                if self.mode == PanMode::Balance {
                    output[i][t] += src[t] * balance(p)[i];
                } else {
                    let right = match self.mode {
                        PanMode::Stereo if i == 0 => p - widths[t] * 0.5,
                        PanMode::Stereo => p + widths[t] * 0.5,
                        _ => p,
                    };
                    let [l, r] = mono(right.clamp(0.0, 1.0));
                    output[0][t] += src[t] * l;
                    output[1][t] += src[t] * r;
                }
            }
        }
        Ok(())
    }
}
