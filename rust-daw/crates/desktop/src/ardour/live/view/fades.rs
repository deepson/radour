// SPDX-License-Identifier: GPL-3.0-or-later
use super::clips;
use std::sync::Arc;

use daw_lab_audio::region::fades::{Points, preset, resize};

pub(super) fn project(
    shape: &mut clips::Shape,
    input: bool,
    len: i64,
    kind: &str,
    clock: u64,
    rate: u32,
) {
    let enabled = if input {
        &mut shape.in_on
    } else {
        &mut shape.out_on
    };
    if len == 0 {
        *enabled = false;
        return;
    }
    let edge = usize::from(!input);
    let curve = if input {
        &mut shape.fade_in
    } else {
        &mut shape.fade_out
    };
    if kind == "keep" {
        // Keep the entire old pair on a malformed import. A native edit
        // is still confirmed by the next authoritative engine snapshot.
        let scaled = |c: &clips::Curve| {
            let mut scaled = c.clone();
            resize(&mut scaled, len, clock, rate)?;
            Ok::<_, &'static str>(scaled)
        };
        let Ok(next) = scaled(curve) else { return };
        if let Some(inv) = &mut shape.inverse[edge] {
            let Ok(other) = scaled(inv) else { return };
            *inv = Arc::new(other);
        }
        *curve = Arc::new(next);
        *enabled = true;
        return;
    }
    let Ok((main, inverse)) = preset(len, kind, input) else {
        return;
    };
    let make = |points: Points| clips::Curve {
        knots: vec![],
        points,
        mode: "spline".into(),
        upper: curve.upper,
    };
    let other = make(inverse);
    *curve = Arc::new(make(main));
    shape.inverse[edge] = Some(Arc::new(other));
    *enabled = true;
}

// Region::trim_to runs AudioRegion::recompute_at_start and
// recompute_at_end before an optional anchored fade edit. Only the
// primary curves are shortened here, even when bypassed.
pub(super) fn trim(shape: &mut clips::Shape, len: i64, clock: u64, rate: u32) {
    for curve in [&mut shape.fade_in, &mut shape.fade_out] {
        if curve.len() > len {
            let _ = resize(Arc::make_mut(curve), len, clock, rate);
        }
    }
}
