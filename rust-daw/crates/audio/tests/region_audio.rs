// SPDX-License-Identifier: GPL-3.0-or-later
//! Native fixture driver: tools/lab/perf/region_audio.py.
use daw_lab_audio::automation::Curve;
use daw_lab_audio::wave::WaveLayout;

struct Disk {
    file: std::fs::File,
    layout: WaveLayout,
    scratch: Vec<u8>,
}
impl Disk {
    fn open(root: &std::path::Path) -> Self {
        let mut file =
            std::fs::File::open(root.join("test/Base/interchange/Base/audiofiles/Signal.wav"))
                .unwrap();
        let layout = WaveLayout::inspect(&mut file).unwrap();
        assert_eq!(
            (layout.rate(), layout.channels(), layout.frames()),
            (48000, 2, 96037)
        );
        Self {
            file,
            layout,
            scratch: vec![0; layout.scratch_bytes(4800).unwrap()],
        }
    }
    fn load(
        &mut self,
        channel: usize,
        at: u64,
        gain: f32,
        buf: &mut [f32],
    ) -> std::io::Result<usize> {
        self.layout.read_channel(
            &mut self.file,
            channel.try_into().unwrap(),
            at,
            buf,
            &mut self.scratch,
        )?;
        if gain != 1.0 {
            for y in &mut *buf {
                *y *= gain;
            }
        }
        Ok(buf.len())
    }
    fn check(&mut self, ch: usize, at: u64, gain: f32, reference: Vec<f32>) -> Vec<f32> {
        let mut buf = vec![f32::NAN; reference.len()];
        self.load(ch, at, gain, &mut buf).unwrap();
        for (i, (a, b)) in buf.iter().zip(reference).enumerate() {
            assert_eq!(
                a.to_bits(),
                b.to_bits(),
                "ch {ch} source gain {gain} at {at}+{i}"
            );
        }
        buf
    }
}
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

#[test]
#[ignore = "uses the Waf test prefix and a disposable libardour session"]
fn compare_native_fade_gestures() {
    use daw_lab_audio::region::fades::{preset, resize};
    let root = PathBuf::from(std::env::var_os("RADOUR_REGIONS").unwrap());
    let meta = std::fs::read_to_string(root.join("fades.txt")).unwrap();
    let mut tokens = meta.split_whitespace();
    let ticks: i64 = number(&mut tokens);
    let mut nodes = 0;
    let mut max_error = [0_f64; 5];
    let mut shifted = 0;
    for (shape, kind) in ["linear", "fast", "slow", "power", "symmetric"]
        .into_iter()
        .enumerate()
    {
        for initial in [64, 319, 2159, 4607] {
            let (left, li) = preset(initial, kind, true).unwrap();
            let (right, ri) = preset(initial, kind, false).unwrap();
            let mut projected = [left, li, right, ri].map(|points| Curve {
                points,
                knots: vec![],
                mode: "spline".into(),
                upper: 1.,
            });
            for (step, len) in [initial, 127, 4789, 319, 64].into_iter().enumerate() {
                assert_eq!(number::<usize>(&mut tokens), shape);
                assert_eq!(number::<i64>(&mut tokens), initial);
                assert_eq!(number::<i64>(&mut tokens), len);
                for (edge, c) in projected.iter_mut().enumerate() {
                    let actual = curve(&mut tokens, ticks).unwrap();
                    if step > 0 {
                        resize(c, len, ticks as u64 * 48000, 48000).unwrap();
                    }
                    assert_eq!(actual.points.len(), c.points.len(), "{kind} {edge}");
                    for i in 0..actual.points.len() {
                        nodes += 1;
                        let (expected, value) = actual.points[i];
                        let what = || {
                            format!("{kind} {initial} step {step} to {len} edge {edge} point {i}")
                        };
                        assert_eq!(c.points[i].0, expected, "{}", what());
                        assert_eq!(c.x(i), actual.x(i), "{}", what());
                        shifted += usize::from(actual.x(i).round() as i64 != expected);
                        max_error[shape] = max_error[shape].max((value - c.points[i].1).abs());
                    }
                }
            }
        }
    }
    assert!(tokens.next().is_none());
    println!(
        "fade preview {nodes} control points, {shifted} differ from nearest sample, max coefficient errors {max_error:?}"
    );
    assert!(shifted > 100 && max_error.into_iter().all(|err| err < 2e-6));
}

#[test]
#[ignore = "uses the Waf test prefix and a disposable libardour session"]
fn compare_native_layer_assignments() {
    use daw_lab_audio::region::layers::{Order, Span, assign};
    let root = PathBuf::from(std::env::var_os("RADOUR_REGIONS").unwrap());
    let meta = std::fs::read_to_string(root.join("layers.txt")).unwrap();
    let mut tokens = meta.split_whitespace();
    for order in [Order::Manual, Order::LaterHigher] {
        let mut combinations = std::collections::BTreeSet::new();
        for step in 0..32 {
            assert_eq!(
                number::<i64>(&mut tokens),
                i64::from(order == Order::Manual)
            );
            let count = number::<usize>(&mut tokens);
            assert_eq!(count, 8);
            let mut rows = vec![];
            let mut layers = vec![];
            for _ in 0..count {
                rows.push(Span {
                    start: number(&mut tokens),
                    length: number(&mut tokens),
                    index: number(&mut tokens),
                });
                layers.push(number::<u32>(&mut tokens));
            }
            assert_eq!(assign(&rows, order).unwrap(), layers, "{order:?} {step}");
            combinations.insert(layers);
        }
        if order == Order::Manual {
            assert!(combinations.len() >= 8);
        }
        println!(
            "{order:?} 256 native layer positions, {} different arrangements",
            combinations.len()
        );
    }
    assert!(tokens.next().is_none());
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
    let mut disk = Disk::open(&dir);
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
                let mut src = disk.check(usize::from(ch), at as u64, 1., samples(&mut pcm, n));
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
    compare_plan(Timing::Ardour);
    compare_plan(Timing::SampleClock);
}
use daw_lab_audio::region::Timing;
fn compare_plan(timing: Timing) {
    use daw_lab_audio::region::playlist::{Placement, PreparedPlaylist};
    let dir = PathBuf::from(std::env::var_os("RADOUR_REGIONS").unwrap());
    let mut pcm = BufReader::new(std::fs::File::open(dir.join("playlist.f32")).unwrap());
    let meta = std::fs::read_to_string(dir.join("playlist.txt")).unwrap();
    let mut tokens = meta.split_whitespace();
    let mut disk = Disk::open(&dir);
    use daw_lab_audio::{
        read_ahead,
        region::disk::{Channel, DiskPlaylist},
    };
    let (mut worker, mut stream) = read_ahead::prepare(2, 509, 3).unwrap();
    let mut rendered: [Vec<f32>; 2] = [vec![], vec![]];
    let mut fixed: [Vec<f32>; 2] = [vec![], vec![]];
    let mut fixed_at = -1;
    let (mut changed, mut maximum, mut transfer) = (0usize, 0f32, 0usize);
    let mut plan = None;
    let (mut profiles, mut frames, mut reads, mut pages) = (0, 0usize, 0, 0usize);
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
                let gains = [number(&mut tokens), number(&mut tokens)];
                let mut channels = Vec::new();
                let mut entries = Vec::new();
                for _ in 0..count {
                    let start = number(&mut tokens);
                    let length = number(&mut tokens);
                    let offset = number(&mut tokens);
                    let layer = number(&mut tokens);
                    let audible = number::<u8>(&mut tokens) == 0;
                    let opaque = number::<u8>(&mut tokens) != 0;
                    let scale = number(&mut tokens);
                    let fades = [number(&mut tokens), number(&mut tokens)];
                    let [env, left, left_inv, right, right_inv] =
                        std::array::from_fn(|_| curve(&mut tokens, ticks));
                    let region = PreparedRegion::with_timing(
                        RegionControls {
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
                        },
                        timing,
                    )
                    .unwrap();
                    entries.push(Placement {
                        start,
                        layer,
                        audible,
                        fades,
                        region,
                    });
                    channels.push(
                        gains
                            .iter()
                            .enumerate()
                            .map(|(ch, &gain)| Channel {
                                file: 0,
                                channel: ch as u16,
                                offset,
                                gain,
                            })
                            .collect(),
                    );
                    for (ch, &gain) in gains.iter().enumerate() {
                        disk.check(ch, offset, gain, samples(&mut pcm, length as usize));
                    }
                }
                plan = Some(
                    DiskPlaylist::new(
                        PreparedPlaylist::new(entries, 1024).unwrap(),
                        vec![Disk::open(&dir).file],
                        channels,
                        48000,
                        2,
                        13312,
                    )
                    .unwrap(),
                );
            }
            "pages" => {
                fixed_at = number(&mut tokens);
                let width: usize = number(&mut tokens);
                let count: usize = number(&mut tokens);
                assert_eq!(width, worker.page_frames());
                fixed = std::array::from_fn(|_| samples(&mut pcm, count * width));
            }
            "read" => {
                let ch: usize = number(&mut tokens);
                let at = number(&mut tokens);
                let n = number(&mut tokens);
                let reference = samples(&mut pcm, n);
                let mut output = vec![f32::NAN; n];
                let plan = plan.as_mut().unwrap();
                plan.read(ch, at, &mut output).unwrap();
                if ch == 0 {
                    let pass = worker.locate(at).unwrap();
                    assert_eq!(stream.prime(pass, at), Err(read_ahead::Error::Starved));
                    let [left, right] = &mut rendered;
                    left.resize(n, f32::NAN);
                    right.resize(n, f32::NAN);
                    let mut done = 0;
                    for period in [64, 128, 251, 1, 509].into_iter().cycle() {
                        while plan.fill(&mut worker).unwrap() {
                            pages += 1;
                        }
                        let end = (done + period).min(n);
                        stream
                            .render(
                                pass,
                                at + done as i64,
                                &mut [&mut left[done..end], &mut right[done..end]],
                            )
                            .unwrap();
                        done = end;
                        if done == n {
                            break;
                        }
                    }
                }
                if timing == Timing::SampleClock {
                    assert_eq!(output.len(), rendered[ch].len());
                    for (i, (x, y)) in output.iter().zip(&rendered[ch]).enumerate() {
                        assert!(x.is_finite() && y.is_finite());
                        assert_eq!(
                            x.to_bits(),
                            y.to_bits(),
                            "clock vs buffered, pass {profiles} ch {ch} at {at}+{i} n={n}"
                        );
                    }
                    frames += n;
                    reads += 1;
                    continue;
                }
                assert_eq!(at, fixed_at);
                assert_eq!(rendered[ch].len(), n);
                assert!(fixed[ch].len() >= n);
                for (i, (&y, &x)) in rendered[ch].iter().zip(&fixed[ch]).enumerate() {
                    assert!(x.is_finite() && y.is_finite());
                    assert_eq!(
                        y.to_bits(),
                        x.to_bits(),
                        "queued vs native pages pass {profiles} ch {ch} at {at}+{i} n={n}"
                    );
                    if reference[i].to_bits() != x.to_bits() {
                        changed += 1;
                        maximum = maximum.max((reference[i] - x).abs());
                    }
                    transfer += 1;
                }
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
    if timing == Timing::SampleClock {
        assert_eq!((profiles, reads, frames), (16, 7360, 15_029_856));
        println!(
            "Sample clock direct vs buffered: {frames} bit-identical samples, {pages} stereo pages"
        );
        return;
    }
    assert_eq!(frames, transfer);
    println!(
        "Queue vs native pages: {transfer} bit-identical samples. Native single read vs native pages: {changed} differences, maximum {maximum:.9}"
    );
    assert_eq!((profiles, reads), (16, 7360));
    println!(
        "{profiles} playlists, {reads} channel reads, {pages} stereo pages, {frames} samples. Nonidentical float bits by playlist {diffs:?}. Largest absolute difference {max_error:.9}"
    );
    assert!(diffs.is_empty());
}
