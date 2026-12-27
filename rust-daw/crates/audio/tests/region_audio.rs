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

#[test]
#[ignore = "uses the Waf test prefix and a disposable libardour session"]
fn compare_playlist() {
    use daw_lab_audio::region::playlist::{Placement, PreparedPlaylist};
    let dir = PathBuf::from(std::env::var_os("RADOUR_REGIONS").unwrap());
    let mut pcm = BufReader::new(std::fs::File::open(dir.join("playlist.f32")).unwrap());
    let meta = std::fs::read_to_string(dir.join("playlist.txt")).unwrap();
    let mut tokens = meta.split_whitespace();
    let mut sources = Vec::<[Vec<f32>; 2]>::new();
    let mut plan = None;
    let (mut profiles, mut frames, mut reads, mut loads) = (0, 0usize, 0, 0usize);
    let mut diffs = std::collections::BTreeMap::new();
    let mut max_error = 0f32;
    while let Some(op) = tokens.next() {
        match op {
            "plan" => {
                let mode: usize = number(&mut tokens);
                assert_eq!(profiles, mode);
                profiles += 1;
                let count: usize = number(&mut tokens);
                let ticks = number(&mut tokens);
                sources.clear();
                let mut entries = Vec::new();
                for _ in 0..count {
                    let start = number(&mut tokens);
                    let length = number(&mut tokens);
                    let layer = number(&mut tokens);
                    let audible = number::<u8>(&mut tokens) == 0;
                    let opaque = number::<u8>(&mut tokens) != 0;
                    let scale = number(&mut tokens);
                    let fades = [number(&mut tokens), number(&mut tokens)];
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
                    entries.push(Placement {
                        start,
                        layer,
                        audible,
                        fades,
                        region,
                    });
                    sources.push(std::array::from_fn(|_| samples(&mut pcm, length as usize)));
                }
                plan = Some(PreparedPlaylist::new(entries, 1024).unwrap());
            }
            "read" => {
                let ch: usize = number(&mut tokens);
                let at = number(&mut tokens);
                let n = number(&mut tokens);
                let reference = samples(&mut pcm, n);
                let mut output = vec![f32::NAN; n];
                let mut source = vec![f32::NAN; n];
                let mut gain = vec![f32::NAN; n];
                plan.as_ref()
                    .unwrap()
                    .read(at, &mut output, &mut source, &mut gain, |i, start, buf| {
                        let first = start as usize;
                        buf.copy_from_slice(&sources[i][ch][first..first + buf.len()]);
                        loads += 1;
                        Ok::<_, ()>(buf.len())
                    })
                    .unwrap();
                for (i, (&y, &x)) in output.iter().zip(&reference).enumerate() {
                    assert!(x.is_finite() && y.is_finite());
                    if x.to_bits() != y.to_bits() {
                        diffs
                            .entry(profiles - 1)
                            .or_insert((0usize, ch, at, n, i, x, y))
                            .0 += 1;
                        max_error = max_error.max((x - y).abs());
                    }
                }
                frames += n;
                reads += 1;
            }
            unknown => panic!("invalid playlist data {unknown}"),
        }
    }
    assert_eq!(pcm.read(&mut [0]).unwrap(), 0);
    assert_eq!((profiles, reads), (16, 7360));
    println!(
        "{profiles} playlists, {reads} channel reads, {loads} source reads, {frames} samples. Nonidentical float bits by playlist {diffs:?}. Largest absolute difference {max_error:.9}"
    );
    assert!(diffs.is_empty());
}
