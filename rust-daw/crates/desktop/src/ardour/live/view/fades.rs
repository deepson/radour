// SPDX-License-Identifier: GPL-3.0-or-later
use super::clips;
use std::sync::Arc;

use daw_lab_audio::region::fades::{Points, preset, resize};

// AudioRegion::set_fade_{in,out}_length extends the inverse only if
// ControlList::extend_to changed the primary. A trim can leave their
// ends different, including when a short anchored edit rounds up to 64.
fn keep(
    curve: &mut Arc<clips::Curve>,
    inverse: &mut Option<Arc<clips::Curve>>,
    len: i64,
    clock: u64,
    rate: u32,
) -> Result<(), &'static str> {
    let scaled = |c: &clips::Curve| {
        let mut next = c.clone();
        resize(&mut next, len, clock, rate)?;
        // Compare native positions, not just the floored sample.
        let end = next.points.len() - 1;
        Ok::<_, &'static str>((c.x(end) != next.x(end)).then_some(next))
    };
    let Some(next) = scaled(curve)? else {
        return Ok(());
    };
    if let Some(inv) = inverse
        && let Some(other) = scaled(inv)?
    {
        *inv = Arc::new(other);
    }
    *curve = Arc::new(next);
    Ok(())
}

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
        if keep(curve, &mut shape.inverse[edge], len, clock, rate).is_ok() {
            *enabled = true;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_fade_end_keeps_the_inverse_left_by_trim() {
        let clock = 282_240_000;
        for rate in [44_100, 48_000, 96_000] {
            let mut main = clips::Curve {
                points: vec![(0, 0.), (48, 0.6), (96, 1.)],
                knots: vec![],
                mode: "spline".into(),
                upper: 1.,
            };
            let old = Arc::new(main.clone());
            let mut inverse = Some(old.clone());
            // Region 128 -> 64 samples, original fade 96 -> requested 32.
            resize(&mut main, 64, clock, rate).unwrap();
            let trimmed = Arc::new(main);
            let mut primary = trimmed.clone();
            keep(&mut primary, &mut inverse, 32, clock, rate).unwrap();
            assert!(Arc::ptr_eq(&primary, &trimmed));
            assert!(Arc::ptr_eq(inverse.as_ref().unwrap(), &old));
            // A fractional last knot still needs an edit at the same sample.
            Arc::make_mut(&mut primary).knots[2] = 64.5;
            keep(&mut primary, &mut inverse, 64, clock, rate).unwrap();
            assert_eq!(primary.x(2), 64.);
            assert_eq!(inverse.as_ref().unwrap().len(), 64);
        }
    }
}
