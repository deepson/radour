// SPDX-License-Identifier: GPL-3.0-or-later
//! Native fixture driver: tools/lab/perf/region_audio.py.
use daw_lab_audio::automation::Curve;
use daw_lab_audio::region::{Fade, PreparedRegion, RegionControls};
use std::io::{BufReader, Read};
use std::path::PathBuf;
use std::str::{FromStr, SplitWhitespace};

fn number<T: FromStr>(input: &mut SplitWhitespace<'_>) -> T
where
    T::Err: std::fmt::Debug,
{
    input.next().unwrap().parse().unwrap()
}

fn curve(input: &mut SplitWhitespace<'_>, ticks: i64) -> Option<Curve> {
    let mode = input.next().unwrap();
    if mode == "-" {
        return None;
    }
    let upper = number(input);
    let len: usize = number(input);
    let mut c = Curve {
        points: vec![],
        knots: vec![],
        mode: mode.into(),
        upper,
    };
    for _ in 0..len {
        let sample = number(input);
        let tick: i64 = number(input);
        let value = number(input);
        c.points.push((sample, value));
        c.knots.push(tick as f64 / ticks as f64);
    }
    Some(c)
}

fn samples(r: &mut impl Read, n: usize) -> Vec<f32> {
    let mut buf = vec![0; 4 * n];
    r.read_exact(&mut buf).unwrap();
    buf.as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_ne_bytes(*b))
        .collect()
}

#[test]
#[ignore = "uses the Waf test prefix and a disposable libardour session"]
fn compare_native_read_at() {
    let dir = PathBuf::from(std::env::var_os("RADOUR_REGIONS").unwrap());
    let mut pcm = BufReader::new(std::fs::File::open(dir.join("blocks.f32")).unwrap());
    let meta = std::fs::read_to_string(dir.join("regions.txt")).unwrap();
    let mut tokens = meta.split_whitespace();
    let mut current = None;
    let (mut profiles, mut reads, mut frames) = (0, 0, 0);
    let mut diffs = std::collections::BTreeMap::new();
    let mut max_error = 0f32;
    while let Some(op) = tokens.next() {
        match op {
            "region" => {
                let shape: u8 = number(&mut tokens);
                let state: u8 = number(&mut tokens);
                let length = number(&mut tokens);
                let ticks = number(&mut tokens);
                let scale = number(&mut tokens);
                let opaque = number::<u8>(&mut tokens) != 0;
                let [env, left, left_inv, right, right_inv] =
                    std::array::from_fn(|_| curve(&mut tokens, ticks));
                let region = PreparedRegion::new(RegionControls {
                    length,
                    ticks_per_sample: ticks,
                    scale,
                    opaque,
                    envelope: env.as_ref(),
                    fade_in: left.as_ref().map(|forward| Fade {
                        forward,
                        inverse: left_inv.as_ref(),
                    }),
                    fade_out: right.as_ref().map(|forward| Fade {
                        forward,
                        inverse: right_inv.as_ref(),
                    }),
                })
                .unwrap();
                current = Some((shape, state, region));
                profiles += 1;
            }
            "read" => {
                let (shape, state, r) = current.as_ref().unwrap();
                let ch: u8 = number(&mut tokens);
                let at = number(&mut tokens);
                let n = number(&mut tokens);
                let mut src = samples(&mut pcm, n);
                let mut dst = samples(&mut pcm, n);
                let reference = samples(&mut pcm, n);
                let mut gain = vec![f32::NAN; n];
                r.mix(at, &mut src, &mut dst, &mut gain).unwrap();
                for (i, (&y, &x)) in dst.iter().zip(&reference).enumerate() {
                    assert!(x.is_finite() && y.is_finite());
                    if x.to_bits() != y.to_bits() {
                        diffs
                            .entry((*shape, *state))
                            .or_insert((0usize, ch, at, n, i, x, y))
                            .0 += 1;
                        max_error = max_error.max((x - y).abs());
                    }
                }
                frames += n;
                reads += 1;
            }
            unknown => panic!("invalid fixture {unknown}"),
        }
    }
    assert_eq!(pcm.read(&mut [0]).unwrap(), 0);
    assert_eq!((profiles, reads), (40, 11200));
    println!(
        "{profiles} snapshots, {reads} channel reads, {frames} samples. Nonidentical float bits by shape/state {diffs:?}. Largest absolute difference {max_error:.9}"
    );
    assert!(diffs.is_empty());
}
