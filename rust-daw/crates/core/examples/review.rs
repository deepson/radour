// SPDX-License-Identifier: GPL-3.0-or-later
//! Inspect a review anchor on stdin without touching the edited project.
use daw_lab_core::review::Review;
use std::io::{self, Read};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut buf = vec![];
    io::stdin().lock().take(LIMIT + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > LIMIT {
        return Err("review manifest exceeds 8 MiB".into());
    }
    let review: Review = serde_json::from_slice(&buf)?;
    println!("{}", serde_json::to_string_pretty(&review.resolve()?)?);
    Ok(())
}
