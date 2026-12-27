// SPDX-License-Identifier: GPL-3.0-or-later
//! Two independent offline passes over synthetic mono takes, without a device.
use daw_lab_audio::loudness::{LoudnessMeter, LoudnessReport, compare::plan};
use serde_json::{Value, json};
use std::error::Error;
use std::f64::consts::TAU;

const RATE: u32 = 48000;

fn tone(ms: usize, amplitude: f64) -> Vec<f32> {
    (0..ms * 48)
        .map(|i| (amplitude * (TAU * i as f64 / 48.0).sin()) as f32)
        .collect()
}

fn measure(pcm: &[f32], gain: f64) -> Result<LoudnessReport, Box<dyn Error>> {
    let mut meter = LoudnessMeter::new(RATE, 1)?;
    let mut buffer = [0.0; 257];
    for block in pcm.chunks(buffer.len()) {
        for (x, y) in block.iter().zip(&mut buffer) {
            *y = (f64::from(*x) * gain) as f32;
        }
        meter.push_interleaved(&buffer[..block.len()])?;
    }
    Ok(meter.finish())
}

fn compare(a: &[f32], b: &[f32], ceiling: Option<f64>) -> Result<Value, Box<dyn Error>> {
    let original = measure(a, 1.0)?;
    let alternative = measure(b, 1.0)?;
    let adjustment = plan(&original, &alternative, [60, 1], ceiling)?;
    let after_a = measure(a, adjustment.a.gain_linear)?;
    let after_b = measure(b, adjustment.b.gain_linear)?;
    let measured = adjustment.verify(&after_a, &after_b)?;
    Ok(json!({ "plan": adjustment, "verification": measured }))
}

fn main() -> Result<(), Box<dyn Error>> {
    // The second half of B in the last case drops below the absolute gate.
    let mut stepped = tone(2000, 0.5);
    stepped.extend(tone(2000, 0.2));
    let examples = json!({
        "longer": compare(&tone(1000, 0.95), &tone(1700, 0.8), Some(-3.0))?,
        "changed_gate": compare(&tone(4000, 0.0006), &stepped, None)?,
    });
    println!("{}", serde_json::to_string_pretty(&examples)?);
    Ok(())
}
