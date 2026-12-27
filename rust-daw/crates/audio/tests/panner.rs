// SPDX-License-Identifier: GPL-3.0-or-later
//! MIX-03. No engine needed for local tests. The Waf oracle runs via
//! python3 -B tools/lab/perf/panner_reference.py --tree WAF_TREE.
#[path = "../src/panner.rs"]
pub mod panner;

use panner::{PanError, PanMode, Panner, copy_to_outputs};

struct Frames<'a>(&'a [u8]);

impl Frames<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (part, rest) = self.0.split_at(N);
        self.0 = rest;
        part.try_into().unwrap()
    }

    fn plane(&mut self, n: usize) -> Vec<f32> {
        (0..n).map(|_| f32::from_ne_bytes(self.take())).collect()
    }
}

#[derive(Default, Debug)]
struct Comparison {
    blocks: usize,
    samples: usize,
    unequal: usize,
    peak: f32,
}

#[test]
#[ignore = "requires the Waf panner_reference.py runner"]
fn real_panners() {
    let path = std::env::var_os("RADOUR_PAN_REFERENCE").unwrap();
    let data = std::fs::read(path).unwrap();
    let mut r = Frames(&data);
    assert_eq!(&r.take::<8>(), b"RADPAN02");
    let mut counts: [[Comparison; 5]; 3] = Default::default();
    let mut live = None;
    let mut index = 0;
    let mut direct = Comparison::default();
    loop {
        let n = u32::from_ne_bytes(r.take()) as usize;
        if n == 0 {
            break;
        }
        assert!(n <= 4097);
        let [m, action, add] = r.take();
        if action == 5 {
            // A direct block carries source and destination counts in
            // place of mode and add. There are no pan controls.
            let (sources, outputs) = (m as usize, add as usize);
            assert!((1..=16).contains(&sources) && (1..=16).contains(&outputs));
            let src: Vec<_> = (0..sources).map(|_| r.plane(n)).collect();
            let input: Vec<_> = src.iter().map(Vec::as_slice).collect();
            let mut out = vec![vec![f32::NAN; n]; outputs];
            let mut dst: Vec<_> = out.iter_mut().map(Vec::as_mut_slice).collect();
            copy_to_outputs(&input, &mut dst).unwrap();
            for plane in out {
                assert_eq!(plane[0].to_bits(), (-0.0f32).to_bits());
                for (x, y) in plane.iter().zip(r.plane(n)) {
                    assert_eq!(x.to_bits(), y.to_bits(), "{sources}→{outputs}");
                }
            }
            direct.blocks += 1;
            direct.samples += outputs * n;
            index += 1;
            continue;
        }
        let kind = [PanMode::Mono, PanMode::Stereo, PanMode::Balance][m as usize];
        let position = f64::from_ne_bytes(r.take());
        let width = f64::from_ne_bytes(r.take());
        let gain = f32::from_ne_bytes(r.take());
        let src: Vec<_> = (0..kind.inputs()).map(|_| r.plane(n)).collect();
        let input: Vec<_> = src.iter().map(Vec::as_slice).collect();
        let mut left = r.plane(n);
        let mut right = r.plane(n);
        if add == 0 {
            assert!(left.iter().chain(&right).all(|x| *x == 0.));
            // Force replacement to clear a used buffer.
            left.fill(2.0);
            right.fill(-3.0);
        }
        let mut output = [left.as_mut_slice(), right.as_mut_slice()];
        if action == 0 {
            live = Some(Panner::new(kind, position, width).unwrap());
        }
        let panner = live.as_mut().unwrap();
        panner.set_bypassed(action == 4);
        if action == 1 {
            panner.set_target(position, width).unwrap();
        }
        if action == 3 {
            let p = r.plane(n);
            let w = if kind == PanMode::Stereo {
                r.plane(n)
            } else {
                vec![]
            };
            if add != 0 {
                panner
                    .process_automated_add(&input, &mut output, &p, &w)
                    .unwrap();
            } else {
                panner
                    .process_automated(&input, &mut output, &p, &w)
                    .unwrap();
            }
        } else if add != 0 {
            panner.process_add(&input, &mut output, gain).unwrap();
        } else {
            panner.process(&input, &mut output, gain).unwrap();
        }
        let c = &mut counts[m as usize][action as usize];
        c.blocks += 1;
        c.samples += 2 * n;
        for (ch, actual) in output.iter().enumerate() {
            for (i, (&a, b)) in actual.iter().zip(r.plane(n)).enumerate() {
                assert!(a.is_finite() && b.is_finite());
                if a.to_bits() != b.to_bits() {
                    if c.unequal == 0 {
                        eprintln!(
                            "{kind:?} block {index} action {action} add {add} n={n} p={position} w={width} g={gain} frame {i} ch {ch}: Rust {a:?} Waf {b:?}"
                        );
                    }
                    c.unequal += 1;
                    c.peak = c.peak.max((a - b).abs());
                }
            }
        }
        index += 1;
    }
    assert!(r.0.is_empty());
    assert_eq!(direct.blocks, 16);
    let mut total = direct.samples;
    for (mode, group) in counts.iter().enumerate() {
        for (action, c) in group.iter().enumerate() {
            assert!(c.blocks > 0);
            println!("{mode}/{action} {c:?}");
            total += c.samples;
        }
    }
    println!("Waf reference: {index} blocks, {total} output samples");
    assert!(counts.iter().flatten().all(|c| c.unequal == 0));
}

// Count alloc, realloc and dealloc on this callback thread only. Parallel
// tests and the producer are free to allocate. No logging inside the guard.
mod realtime {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    struct Count;
    #[global_allocator]
    static ALLOCATOR: Count = Count;
    thread_local! {
        static OPS: Cell<Option<usize>> = const { Cell::new(None) };
    }

    fn count() {
        OPS.with(|ops| {
            if let Some(n) = ops.get() {
                ops.set(Some(n + 1));
            }
        });
    }

    // SAFETY: all allocator methods forward the exact pointer, size and
    // alignment to System. The counter uses constant TLS and no allocation.
    unsafe impl GlobalAlloc for Count {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
            count();
            unsafe { System.dealloc(p, layout) }
        }
        unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count();
            unsafe { System.realloc(p, layout, size) }
        }
    }

    pub fn measure(f: impl FnOnce()) -> usize {
        OPS.set(Some(0));
        f();
        OPS.replace(None).unwrap()
    }
}

// Impulse columns from the three actual Waf modules after XML restoration,
// including the last bit of the optimized quadratic law and narrowed width.
#[test]
fn saved_impulse_matrix() {
    fn columns(mode: PanMode, p: f64, w: f64) -> [[u32; 2]; 2] {
        let mut pan = Panner::new(mode, p, w).unwrap();
        let inputs: &[&[f32]] = &[&[1., 0.], &[0., 1.]];
        let (mut l, mut r) = ([9.; 2], [9.; 2]);
        pan.process(&inputs[..mode.inputs()], &mut [&mut l, &mut r], 1.)
            .unwrap();
        [l.map(f32::to_bits), r.map(f32::to_bits)]
    }
    use PanMode::*;
    let edge = 0x3f7fffff;
    let centre = 0x3f353bef;
    let unity = 1.0_f32.to_bits();
    assert_eq!(columns(Mono, 0., 1.), [[edge, 0], [0, 0]]);
    assert_eq!(columns(Mono, 0.5, 1.), [[centre, 0], [centre, 0]]);
    assert_eq!(columns(Mono, 1., 1.), [[0, 0], [edge, 0]]);
    assert_eq!(columns(Stereo, 0.5, 1.), [[edge, 0], [0, edge]]);
    assert_eq!(columns(Stereo, 0.5, -1.), [[0, edge], [edge, 0]]);
    assert_eq!(columns(Stereo, 0.5, 0.), [[centre; 2]; 2]);
    assert_eq!(
        columns(Stereo, 0.23, 0.2),
        [[0x3f76cd99, 0x3f5a99aa], [0x3e6573d4, 0x3f038f6d]]
    );
    assert_eq!(
        columns(Stereo, 0.125, -1.),
        [[0x3f67ecf2, edge], [0x3ecfd9e6, 0]]
    );
    assert_eq!(columns(Balance, 0.5, -1.), [[unity, 0], [0, unity]]);
    assert_eq!(columns(Balance, 0., 1.), [[unity, 0], [0, 0]]);
    assert_eq!(columns(Balance, 0.23, 1.), [[unity, 0], [0, 0x3eeb851f]]);
}

#[test]
fn left_voice_is_added_to_the_previous_mix_first() {
    let mut pan = Panner::new(PanMode::Stereo, 0.5, 0.).unwrap();
    // Exact cancellation in the first addition. Reversing the inputs
    // would lose the quiet right contribution in the large partial sum.
    let center = f32::from_bits(0x3f353bef);
    let loud = 16_777_216.;
    let (mut l, mut r) = ([center * loud; 2], [center * loud; 2]);
    let input: &[&[f32]] = &[&[-loud; 2], &[0.25, -0.5]];
    pan.process_add(input, &mut [&mut l, &mut r], 1.).unwrap();
    assert_eq!(l, [center * 0.25, center * (-0.5)]);
    assert_eq!(l, r);
    pan.process_add(input, &mut [&mut l, &mut r], 0.).unwrap();
    assert_eq!(l, [center * 0.25, center * (-0.5)]);
    pan.process(input, &mut [&mut l, &mut r], 0.).unwrap();
    assert_eq!([l, r], [[0.; 2]; 2]);
}

#[test]
fn bypass_keeps_the_last_source_and_suspends_a_ramp() {
    let input: &[&[f32]] = &[&[0.125, -0.5, 0.75], &[0.25, 0.5, -0.125]];
    for mode in [PanMode::Mono, PanMode::Stereo, PanMode::Balance] {
        let src = &input[..mode.inputs()];
        let mut p = Panner::new(mode, 0.5, 1.).unwrap();
        p.set_target(0.25, -0.5).unwrap();
        let mut untouched = p.clone();
        let (mut l, mut r) = ([0.; 3], [0.; 3]);
        p.set_bypassed(true);
        p.process(src, &mut [&mut l, &mut r], 1.).unwrap();
        assert_eq!(l, src[0]);
        assert_eq!(r, src[src.len() - 1]);
        p.process_add(src, &mut [&mut l, &mut r], -1.).unwrap();
        assert_eq!([l, r], [[0.; 3]; 2]);
        p.process(src, &mut [&mut l, &mut r], 0.5).unwrap();
        assert_eq!(l, [0.0625, -0.25, 0.375]);
        let widths: &[f32] = if mode == PanMode::Stereo {
            &[-1., 0., 1.]
        } else {
            &[]
        };
        p.process_automated(src, &mut [&mut l, &mut r], &[1., 0., 1.], widths)
            .unwrap();
        assert_eq!(r, src[src.len() - 1]);
        p.set_bypassed(false);
        p.process(src, &mut [&mut l, &mut r], 1.).unwrap();
        let (mut a, mut b) = ([0.; 3], [0.; 3]);
        untouched.process(src, &mut [&mut a, &mut b], 1.).unwrap();
        assert_eq!([l, r], [a, b]);
    }
}

#[test]
fn ramps_survive_short_blocks_and_apply_the_small_change_threshold() {
    let mut p = Panner::new(PanMode::Balance, 0.5, 1.).unwrap();
    let (mut l, mut r) = ([0.; 65], [0.; 65]);
    let input: &[&[f32]] = &[&[1.; 65], &[1.; 65]];
    p.set_target(0.5005, 1.).unwrap();
    p.process(input, &mut [&mut l, &mut r], 1.).unwrap();
    assert_eq!(l, [2. - 2. * 0.5005f32; 65]);
    assert_eq!(r, [1.; 65]);
    p.set_target(1., 1.).unwrap();
    p.process(&[&[1.], &[1.]], &mut [&mut l[..1], &mut r[..1]], 1.)
        .unwrap();
    let first = l[0];
    assert!(first > 0.89 && first < 0.91);
    p.process(input, &mut [&mut l, &mut r], 1.).unwrap();
    assert!(l[0] < first);
    assert_eq!(l[63], l[64]);
    assert_eq!(r, [1.; 65]);
}

#[test]
fn automation_clips_each_voice_without_changing_manual_state() {
    let mut p = Panner::new(PanMode::Stereo, 0.125, 1.).unwrap();
    let src: &[&[f32]] = &[&[0., 1., 1., 1.], &[1., 0., 0., 0.]];
    let (mut l, mut r) = ([0.; 4], [0.; 4]);
    p.process(src, &mut [&mut l, &mut r], 1.).unwrap();
    let manual = l[0];
    p.set_target(0.25, 0.5).unwrap();
    let mut original = p.clone();
    p.process_automated(
        src,
        &mut [&mut l, &mut r],
        &[0.125, 0.5, 0.5, 0.5],
        &[1., 1., -1., 0.],
    )
    .unwrap();
    assert_ne!(l[0], manual);
    let mut single = Panner::new(PanMode::Mono, 0.625, 0.).unwrap();
    let (mut a, mut b) = ([0.; 4], [0.; 4]);
    single
        .process(&[&[1.; 4]], &mut [&mut a, &mut b], 1.)
        .unwrap();
    assert_eq!((l[0], r[0]), (a[0], b[0]));
    assert_eq!([l[1], r[1]], [r[2], l[2]]);
    assert_eq!(l[3], r[3]);
    original.process(src, &mut [&mut a, &mut b], 1.).unwrap();
    p.process(src, &mut [&mut l, &mut r], 1.).unwrap();
    assert_eq!([l, r], [a, b]);
}

#[test]
fn invalid_inputs_leave_samples_and_interpolators_untouched() {
    use PanError::*;
    let stereo = PanMode::Stereo;
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.1, 1.1] {
        assert_eq!(Panner::new(stereo, x, 1.).unwrap_err(), Position);
        assert_eq!(Panner::new(stereo, 0.5, x).unwrap_err(), Width);
    }
    let mut p = Panner::new(stereo, 0.5, -1.).unwrap();
    p.set_target(0.75, 0.5).unwrap();
    let mut prior = p.clone();
    assert_eq!(p.set_target(0.8, 0.5), Err(Width));
    assert_eq!(p.set_target(-0.2, 0.), Err(Position));
    let input: &[&[f32]] = &[&[1.; 2], &[-0.5; 2]];
    let (mut l, mut r) = ([42.; 2], [74.; 2]);
    assert_eq!(p.process(input, &mut [&mut l], 1.), Err(Channels));
    assert_eq!(
        p.process(input, &mut [&mut l, &mut r[..1]], 1.),
        Err(Frames)
    );
    let mut dst: [&mut [f32]; 2] = [&mut l, &mut r];
    assert_eq!(p.process(&[], &mut dst, 1.), Err(Channels));
    assert_eq!(p.process(&[&[1.], &[1.; 2]], &mut dst, 1.), Err(Frames));
    assert_eq!(p.process(input, &mut dst, f32::NAN), Err(Gain));
    assert_eq!(p.process_add(input, &mut dst, f32::INFINITY), Err(Gain));
    assert_eq!(
        p.process_automated(input, &mut dst, &[0., f32::NAN], &[1.; 2]),
        Err(Position)
    );
    assert_eq!(
        p.process_automated_add(input, &mut dst, &[0.; 2], &[0., 2.]),
        Err(Width)
    );
    assert_eq!(
        p.process_automated(input, &mut dst, &[0.; 2], &[]),
        Err(Frames)
    );
    assert_eq!([l, r], [[42.; 2], [74.; 2]]);
    p.process(&[&[], &[]], &mut [&mut [], &mut []], 1.).unwrap();
    p.process(input, &mut [&mut l, &mut r], 1.).unwrap();
    let (mut a, mut b) = ([0.; 2], [0.; 2]);
    prior.process(input, &mut [&mut a, &mut b], 1.).unwrap();
    assert_eq!([l, r], [a, b]);
}

#[test]
fn no_allocator_traffic_on_the_processing_thread() {
    use std::hint::black_box;
    assert!(realtime::measure(|| drop(black_box(Box::new(1)))) >= 2);
    let input: &[&[f32]] = &[&[0.125; 129], &[-0.75; 129]];
    for mode in [PanMode::Mono, PanMode::Stereo, PanMode::Balance] {
        let mut p = Panner::new(mode, 0.5, 1.).unwrap();
        let widths: &[f32] = if mode == PanMode::Stereo {
            &[-0.125; 129]
        } else {
            &[]
        };
        let src = &input[..mode.inputs()];
        let (mut l, mut r) = ([0.; 129], [0.; 129]);
        let mut dst: [&mut [f32]; 2] = [&mut l, &mut r];
        assert_eq!(
            realtime::measure(|| {
                for i in 0..128 {
                    p.set_bypassed(i % 5 == 1);
                    p.set_target(if i % 2 == 0 { 0.25 } else { 0.75 }, -0.5)
                        .unwrap();
                    p.process(src, &mut dst, 0.77).unwrap();
                    p.process_add(src, &mut dst, 1.).unwrap();
                    p.process_automated(src, &mut dst, &[0.2; 129], widths)
                        .unwrap();
                    p.process_automated_add(src, &mut dst, &[0.7; 129], widths)
                        .unwrap();
                    black_box(&dst);
                }
            }),
            0
        );
    }
}

#[test]
fn direct_ports_repeat_only_the_final_source() {
    let source: &[&[f32]] = &[&[0.125, -0.0], &[-0.5, 0.]];
    let (mut l, mut r, mut third) = ([9.; 2], [9.; 2], [9.; 2]);
    assert_eq!(copy_to_outputs(&[], &mut [&mut l]), Err(PanError::Channels));
    assert_eq!(copy_to_outputs(source, &mut []), Err(PanError::Channels));
    assert_eq!(
        copy_to_outputs(source, &mut [&mut l, &mut r[..1]]),
        Err(PanError::Frames)
    );
    assert_eq!([l, r], [[9.; 2]; 2]);
    assert_eq!(
        realtime::measure(|| copy_to_outputs(source, &mut [&mut l, &mut r, &mut third]).unwrap()),
        0
    );
    assert_eq!(
        l.map(f32::to_bits),
        [0.125f32.to_bits(), (-0.0f32).to_bits()]
    );
    assert_eq!(r, source[1]);
    assert_eq!(third, r);
    copy_to_outputs(source, &mut [&mut third]).unwrap();
    assert_eq!(third, l);
}
