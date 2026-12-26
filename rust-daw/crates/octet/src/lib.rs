// SPDX-License-Identifier: GPL-3.0-or-later
//! Octet. The LV2 adapter owns the host buffers and serializes state outside run().
use std::slice;

const KEYS: [u8; 8] = [36, 38, 42, 46, 41, 43, 45, 49];
const RATE: usize = 48000;

#[derive(Clone, Copy, Default)]
struct Voice {
    pad: usize,
    pos: f64,
    level: f32,
}

pub struct Kit {
    pcm: [Vec<[f32; 2]>; 8],
    voices: [Voice; 32],
    head: usize,
    step: f64,
}

impl Kit {
    fn decode(mut bytes: &[u8], rate: f64) -> Option<Self> {
        if !(8000.0..=768000.0).contains(&rate) {
            return None;
        }
        bytes = bytes.strip_prefix(b"OCT1")?;
        let mut pcm = std::array::from_fn(|_| Vec::new());
        for pad in &mut pcm {
            let count = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
            if !(1..=RATE * 5).contains(&count) {
                return None;
            }
            let end = 4 + count * 4;
            *pad = bytes
                .get(4..end)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| {
                    let sample = |i: usize| i16::from_le_bytes([p[i], p[i + 1]]) as f32 / 32768.;
                    [sample(0), sample(2)]
                })
                .collect();
            bytes = &bytes[end..];
        }
        bytes.is_empty().then_some(Self {
            pcm,
            voices: [Voice::default(); 32],
            head: 0,
            step: RATE as f64 / rate,
        })
    }

    fn send(&mut self, status: u8, key: u8, velocity: u8) {
        match (status & 0xf0, key, velocity) {
            (0xb0, 120 | 123, _) => self.voices.fill(Voice::default()),
            (0x90, _, 1..=127) => {
                let Some(pad) = KEYS.iter().position(|&k| k == key) else {
                    return;
                };
                if pad == 2 || pad == 3 {
                    for v in &mut self.voices {
                        if v.pad == 2 || v.pad == 3 {
                            v.level = 0.;
                        }
                    }
                }
                let index = (0..32)
                    .map(|n| (self.head + n) % 32)
                    .find(|&i| self.voices[i].level == 0.)
                    .unwrap_or(self.head);
                self.voices[index] = Voice {
                    pad,
                    pos: 0.,
                    level: velocity as f32 / 127.,
                };
                self.head = (index + 1) % 32;
            }
            _ => {}
        }
    }

    fn render(&mut self, out: &[*mut f32; 16], start: usize, end: usize) {
        for v in &mut self.voices {
            if v.level == 0. {
                continue;
            }
            let pad = &self.pcm[v.pad];
            for i in start..end {
                let j = v.pos as usize;
                if j >= pad.len() {
                    v.level = 0.;
                    break;
                }
                let a = pad[j];
                let b = pad.get(j + 1).copied().unwrap_or([0.; 2]);
                let f = (v.pos - j as f64) as f32;
                for ch in 0..2 {
                    let p = out[2 * v.pad + ch];
                    if !p.is_null() {
                        // SAFETY: the LV2 adapter clamps each span to the host's nframes.
                        unsafe {
                            *p.add(i) += v.level * (a[ch] + (b[ch] - a[ch]) * f);
                        }
                    }
                }
                v.pos += self.step;
            }
        }
    }
}

/// # Safety
/// data must reference len bytes for this call. Free one successful result once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn octet_decode(data: *const u8, len: usize, rate: f64) -> *mut Kit {
    if data.is_null() || len > 8_000_000 {
        return std::ptr::null_mut();
    }
    Kit::decode(unsafe { slice::from_raw_parts(data, len) }, rate)
        .map_or(std::ptr::null_mut(), |k| Box::into_raw(Box::new(k)))
}

/// # Safety
/// kit is an exclusively owned, live pointer from octet_decode or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn octet_free(kit: *mut Kit) {
    if !kit.is_null() {
        drop(unsafe { Box::from_raw(kit) });
    }
}

/// # Safety
/// kit is exclusively borrowed from the adapter for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn octet_send(kit: *mut Kit, status: u8, key: u8, velocity: u8) {
    if let Some(k) = unsafe { kit.as_mut() } {
        k.send(status, key, velocity);
    }
}

/// # Safety
/// kit is exclusively borrowed. out points to 16 initialized channel pointers,
/// each null or writable through end frames, with no aliases into the kit.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn octet_render(
    kit: *mut Kit,
    out: *const [*mut f32; 16],
    start: u32,
    end: u32,
) {
    if let Some(k) = unsafe { kit.as_mut() } {
        k.render(unsafe { &*out }, start as usize, end as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes() -> Vec<u8> {
        let mut b = b"OCT1".to_vec();
        for j in 1..=8 {
            b.extend([2, 0, 0, 0, 0, j, 0, 128, 0, 0, 0, 0]);
        }
        b
    }
    #[test]
    fn timing_outputs_choke_and_panic() {
        let mut k = Kit::decode(&bytes(), 96000.).unwrap();
        let mut out = [[0.; 16]; 16];
        let pointers = out.each_mut().map(|p| p.as_mut_ptr());
        for key in KEYS {
            k.send(0x99, key, 127);
        }
        k.render(&pointers, 4, 5);
        k.render(&pointers, 5, 6);
        k.send(0xb9, 123, 0);
        k.render(&pointers, 6, 16);
        for p in 0..8 {
            let mut l = [0.; 16];
            if p != 2 {
                l[4] = (p + 1) as f32 / 128.;
                l[5] = l[4] / 2.;
            }
            assert_eq!(out[2 * p], l);
            assert_eq!(out[2 * p + 1][4], if p == 2 { 0. } else { -1. });
        }
    }
    #[test]
    fn state_is_exact() {
        let mut b = bytes();
        for n in 0..b.len() {
            assert!(Kit::decode(&b[..n], 48000.).is_none());
        }
        b.push(0);
        assert!(Kit::decode(&b, 48000.).is_none());
        b[4..8].fill(255);
        assert!(Kit::decode(&b, 48000.).is_none());
    }
}
