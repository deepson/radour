// SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic stereo example. Read two live traces and a selection summary.
use daw_lab_audio::spectrum::{RTA_STEP, Rta, RtaSpeed, RtaWarp, SELECTION_SIZE, SelectionFft};
use serde_json::json;
use std::f64::consts::TAU;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rate = 48000;
    let mut all = SelectionFft::new(rate, 2)?;
    let mut right = SelectionFft::for_channel(rate, 2, 1)?;
    let mut rta = Rta::new(rate, 2, RtaSpeed::Rapid, RtaWarp::Medium)?;
    let mut live = Vec::new();
    let mut buffer = vec![0.0; RTA_STEP * 2];
    for start in (0..SELECTION_SIZE).step_by(RTA_STEP) {
        for (i, pair) in buffer.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let t = TAU * (start + i) as f64 / f64::from(rate);
            *pair = [
                (0.25 * (1500.0 * t).sin()) as f32,
                (0.125 * (3000.0 * t).sin()) as f32,
            ];
        }
        all.push_interleaved(&buffer)?;
        right.push_interleaved(&buffer)?;
        if rta.push_interleaved(&buffer)? > 0 {
            let row = rta.latest().unwrap();
            let (i, &level) = row
                .flat_tenths
                .iter()
                .enumerate()
                .max_by_key(|(_, p)| *p)
                .unwrap();
            live.push(
                json!({"end":row.end,"hz":row.hz[i],"flat_tenths":level,"tenths":row.tenths[i]}),
            );
        }
    }
    let report = all.finish()?;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "rate":rate,"size":report.size,"windows":report.windows,
            "both_channels":report.peak,"right_channel":right.finish()?.peak,
            "rta_strongest_flat_bin":live
        }))?
    );
    Ok(())
}
