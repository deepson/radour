// SPDX-License-Identifier: GPL-3.0-or-later
//! Mirror the native bus in tools/lab/test_routing_ref.cc without linking Rust to the host.
use super::*;

const FRAMES: usize = 8381;
const SPLIT: &[usize] = &[1, 37, 2, 64, 5, 113, 127];

// For a binary key, -24 dB threshold, hard knee and ratio 4:1,
// the gain reduction target is either 0 or 18 dB. This small analytic
// model is only for the fixture, not a port of the ACE compressor.
#[derive(Default)]
struct Detector(f32);

impl Processor for Detector {
    fn layout(&self) -> Layout {
        Layout {
            inputs: 2,
            outputs: 1,
            latency: 0,
        }
    }

    fn process(&mut self, n: usize, input: &[f32], output: &mut [f32]) {
        let attack = (-1.0_f32 / 48.).exp();
        let release = (-1.0_f32 / 480.).exp();
        for (i, dst) in output.iter_mut().enumerate() {
            if input[n + i] == 1. {
                self.0 = attack * self.0 + (1. - attack) * 18.;
            } else {
                self.0 *= release;
            }
            // Match the expf evaluation of the local -ffast-math ACE build.
            // Combining the constants first changes low bits.
            *dst = input[i] * (-0.05 * self.0 * std::f32::consts::LN_10).exp();
        }
    }
}

fn signal(channel: usize, time: usize) -> f32 {
    if time >= 8192 {
        return 0.;
    }
    let i = time % 1024;
    match channel {
        4 => u8::from((40..560).contains(&i) || i == 888) as f32,
        5 => u8::from((620..820).contains(&i)) as f32,
        _ if i == 3 * channel => (channel + 1) as f32 / 8.,
        _ if (16..900).contains(&i) => {
            (((i * (channel + 2) + channel) % 97) as i32 - 48) as f32 / 128.
        }
        _ => 0.,
    }
}

fn bus(keys: usize) -> Plan {
    let (mut g, ports) = patch(4 + keys, 4);
    let mut ace = Stage {
        main: 4,
        sidechains: keys as u32,
        outputs: 4,
        copies: vec![instance(10), instance(11)],
        ..Stage::default()
    };
    ace.reset_audio(&[Main, Sidechain], 1).unwrap();
    // Cross wet outputs. With two keys, also reverse the detector assignment.
    for (i, copy) in ace.copies.iter_mut().enumerate() {
        copy.outputs.unset(Audio, 0);
        copy.outputs.set(Audio, 0, 1 - i as u32);
    }
    if keys == 2 {
        ace.copies[0].inputs.unset(Audio, 1);
        ace.copies[0].inputs.set(Audio, 1, 5);
        ace.copies[1].inputs.unset(Audio, 1);
        ace.copies[1].inputs.set(Audio, 1, 4);
    }
    ace.thru.set(Audio, 2, 2);
    let mut delay = Stage {
        main: 4,
        outputs: 4,
        copies: vec![instance(20), instance(21)],
        ..Stage::default()
    };
    delay.reset_audio(&[Main], 1).unwrap();
    delay.thru.set(Audio, 2, 2);
    g.nodes
        .extend([node(1, Kind::Bus(ace)), node(2, Kind::Insert(delay))]);
    for c in 0..4 + keys as u32 {
        g.connections.push(wire(100 + Id::from(c), 0, 1, c, 1.));
    }
    for c in 0..4 {
        g.connections.push(wire(1, c, 2, c, 1.));
        g.connections.push(wire(2, c, 200 + Id::from(c), 0, 1.));
    }
    g.compile(&ports, 127, |copy, _| match copy.id {
        10 | 11 => Some(Box::<Detector>::default()),
        20 | 21 => Some(Box::new(Effect::new(37, false, 1.))),
        _ => None,
    })
    .unwrap()
}

fn run(active_keys: usize, sizes: &[usize]) -> [Vec<f32>; 4] {
    let keys = active_keys.max(1);
    let mut plan = bus(keys);
    assert_eq!(plan.latency(), 37);
    let input: [Vec<f32>; 6] = std::array::from_fn(|c| {
        (0..FRAMES)
            .map(|i| {
                if c == 4 && active_keys == 0 {
                    0.
                } else {
                    signal(c, i)
                }
            })
            .collect()
    });
    let mut out = std::array::from_fn(|_| vec![f32::NAN; FRAMES]);
    let mut at = 0;
    for &requested in sizes.iter().cycle() {
        let n = requested.min(FRAMES - at);
        let src = input.each_ref().map(|ch| &ch[at..at + n]);
        let mut dst = out.each_mut().map(|ch| &mut ch[at..]);
        plan.process(n, &src[..4 + keys], &mut dst).unwrap();
        at += n;
        if at == FRAMES {
            break;
        }
    }
    out
}

#[test]
fn latency_and_detector_isolation() {
    let silent = run(0, &[64]);
    let one = run(1, &[64]);
    let two = run(2, &[64]);
    for (keys, result) in [(0, &silent), (1, &one), (2, &two)] {
        assert_eq!(&run(keys, SPLIT), result);
        assert_eq!(&run(keys, &[127]), result);
        for (c, ch) in result.iter().enumerate() {
            let first = ch.iter().position(|&x| x != 0.);
            assert_eq!(first, [Some(40), Some(37), Some(43), None][c]);
        }
        for (i, &v) in result[2].iter().enumerate() {
            assert_eq!(v, i.checked_sub(37).map_or(0., |t| signal(2, t)));
        }
    }
    for (i, &v) in silent[0].iter().enumerate() {
        assert_eq!(v, i.checked_sub(37).map_or(0., |t| signal(1, t)));
        assert_eq!(silent[1][i], i.checked_sub(37).map_or(0., |t| signal(0, t)));
    }
    assert_eq!(one[0], two[0]);
    assert_eq!(two[1][337], signal(0, 300));
    assert!(one[1][337].abs() < 0.2 * two[1][337].abs());
}

#[test]
#[ignore = "run tools/lab/test_routing_ref.py with a configured Waf tree"]
fn ace_plugin_insert() {
    let dir = std::path::PathBuf::from(std::env::var_os("ROUTING_REF").unwrap());
    for keys in 0..=2 {
        let data = fs::read(dir.join(format!("{keys}.pcm"))).unwrap();
        assert_eq!(data.len(), 4 * FRAMES * 4);
        for sizes in [&[64][..], &[127], SPLIT] {
            let rust = run(keys, sizes);
            for (index, &bytes) in data.as_chunks::<4>().0.iter().enumerate() {
                let channel = index / FRAMES;
                let frame = index % FRAMES;
                let native = f32::from_ne_bytes(bytes);
                let actual = rust[channel][frame];
                assert!(
                    native.is_finite() && native.to_bits() == actual.to_bits(),
                    "{keys} keys, blocks {sizes:?}, channel {channel}, frame {frame}: native {native}, Rust {actual}, absolute error {}",
                    (native - actual).abs()
                );
            }
        }
        println!("active_keys={keys} exact_samples={}", FRAMES * 4 * 3);
    }
}
