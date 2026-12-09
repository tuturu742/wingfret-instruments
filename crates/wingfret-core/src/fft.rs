//! Small radix-2 complex FFT for the cabinet convolver. Tables are built once; transforms do not
//! allocate.

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct C {
    pub re: f32,
    pub im: f32,
}

impl C {
    pub const ZERO: C = C { re: 0.0, im: 0.0 };

    #[inline]
    pub fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    #[inline]
    pub fn times(self, o: C) -> C {
        C::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }

    #[inline]
    pub fn conj(self) -> C {
        C::new(self.re, -self.im)
    }
}

#[derive(Debug, Clone)]
pub struct Fft {
    n: usize,
    /// `exp(-2 pi i k / n)` for `k < n / 2`.
    twiddle: Vec<C>,
    rev: Vec<u32>,
}

impl Fft {
    /// `n` must be a power of two.
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n >= 2);
        let bits = n.trailing_zeros();
        let twiddle = (0..n / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f64 / n as f64;
                C::new(a.cos() as f32, a.sin() as f32)
            })
            .collect();
        let rev = (0..n as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect();
        Self { n, twiddle, rev }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// In-place forward transform (no scaling).
    pub fn forward(&self, x: &mut [C]) {
        self.run(x, false);
    }

    /// In-place inverse transform, scaled by `1 / n`.
    pub fn inverse(&self, x: &mut [C]) {
        self.run(x, true);
        let s = 1.0 / self.n as f32;
        for v in x.iter_mut() {
            v.re *= s;
            v.im *= s;
        }
    }

    fn run(&self, x: &mut [C], inverse: bool) {
        let n = self.n;
        debug_assert_eq!(x.len(), n);
        for i in 0..n {
            let j = self.rev[i] as usize;
            if j > i {
                x.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..half {
                    let mut w = self.twiddle[k * step];
                    if inverse {
                        w = w.conj();
                    }
                    let u = x[start + k];
                    let v = x[start + k + half].times(w);
                    x[start + k] = C::new(u.re + v.re, u.im + v.im);
                    x[start + k + half] = C::new(u.re - v.re, u.im - v.im);
                }
            }
            len *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_direct_transform_and_inverts() {
        let n = 32;
        let f = Fft::new(n);
        let x: Vec<C> = (0..n).map(|i| C::new((i as f32 * 0.37).sin(), (i as f32).cos())).collect();
        let mut y = x.clone();
        f.forward(&mut y);
        for k in 0..n {
            let mut acc = (0.0f64, 0.0f64);
            for (i, v) in x.iter().enumerate() {
                let a = -2.0 * PI * (i * k) as f64 / n as f64;
                acc.0 += v.re as f64 * a.cos() - v.im as f64 * a.sin();
                acc.1 += v.re as f64 * a.sin() + v.im as f64 * a.cos();
            }
            assert!((y[k].re as f64 - acc.0).abs() < 1e-4 && (y[k].im as f64 - acc.1).abs() < 1e-4);
        }
        f.inverse(&mut y);
        for (a, b) in x.iter().zip(&y) {
            assert!((a.re - b.re).abs() < 1e-5 && (a.im - b.im).abs() < 1e-5);
        }
    }
}
