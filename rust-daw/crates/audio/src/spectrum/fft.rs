// SPDX-License-Identifier: GPL-3.0-or-later
//! Iterative radix-2 DIT transform. Negative complex exponent, no scaling.
//! Both analyzer sizes are fixed powers of two. Tables and scratch memory
//! are constructed per instance and reused for all channels.
use std::f64::consts::TAU;

#[derive(Clone, Copy, Default)]
pub(super) struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub fn power(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
}

pub(super) struct Fft {
    order: Vec<usize>,
    roots: Vec<Complex>,
    work: Vec<Complex>,
}

impl Fft {
    pub fn new(size: usize) -> Self {
        assert!(size.is_power_of_two() && size >= 2);
        let shift = usize::BITS - size.trailing_zeros();
        Self {
            order: (0..size).map(|i| i.reverse_bits() >> shift).collect(),
            roots: (0..size / 2)
                .map(|i| {
                    let (im, re) = (-TAU * i as f64 / size as f64).sin_cos();
                    Complex { re, im }
                })
                .collect(),
            work: vec![Complex::default(); size],
        }
    }

    pub fn execute(&mut self, sample: impl Fn(usize) -> f32) -> &[Complex] {
        for (&index, value) in self.order.iter().zip(&mut self.work) {
            *value = Complex {
                re: f64::from(sample(index)),
                im: 0.0,
            };
        }
        let mut width = 2;
        while width <= self.work.len() {
            let step = self.work.len() / width;
            for group in self.work.chunks_exact_mut(width) {
                let (left, right) = group.split_at_mut(width / 2);
                for ((a, b), w) in left
                    .iter_mut()
                    .zip(right)
                    .zip(self.roots.iter().step_by(step))
                {
                    let x = w.re * b.re - w.im * b.im;
                    let y = w.re * b.im + w.im * b.re;
                    *b = Complex {
                        re: a.re - x,
                        im: a.im - y,
                    };
                    a.re += x;
                    a.im += y;
                }
            }
            width *= 2;
        }
        &self.work
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_components_match_the_direct_transform() {
        let data: Vec<f32> = (0..128)
            .map(|i| ((i * 13 + 19) % 29) as f32 - 13.25)
            .collect();
        let mut fft = Fft::new(data.len());
        let bins = fft.execute(|i| data[i]);
        for (bin, actual) in bins.iter().enumerate() {
            let mut reference = Complex::default();
            for (i, &v) in data.iter().enumerate() {
                let t = -TAU * (bin * i) as f64 / data.len() as f64;
                reference.re += f64::from(v) * t.cos();
                reference.im += f64::from(v) * t.sin();
            }
            assert!((actual.re - reference.re).abs() < 1e-10);
            assert!((actual.im - reference.im).abs() < 1e-10);
        }
    }
}
