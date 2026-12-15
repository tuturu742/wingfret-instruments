//! Circular delay line with Lagrange interpolation.
//!
//! Delay `k` means "written `k` samples ago": after `push`, the newest sample is at delay 1.

/// Power-of-two circular buffer.
#[derive(Debug, Clone)]
pub struct DelayLine {
    buf: Vec<f32>,
    mask: usize,
    w: usize,
}

impl DelayLine {
    /// `len` must be a power of two.
    pub fn new(len: usize) -> Self {
        assert!(len.is_power_of_two());
        Self { buf: vec![0.0; len], mask: len - 1, w: 0 }
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    #[inline]
    fn idx(&self, k: usize) -> usize {
        self.w.wrapping_sub(k) & self.mask
    }

    /// Sample at integer delay `k` (k >= 1).
    #[inline]
    pub fn get(&self, k: usize) -> f32 {
        self.buf[self.idx(k)]
    }

    #[inline]
    pub fn set(&mut self, k: usize, v: f32) {
        let i = self.idx(k);
        self.buf[i] = v;
    }

    #[inline]
    pub fn add(&mut self, k: usize, v: f32) {
        let i = self.idx(k);
        self.buf[i] += v;
    }

    #[inline]
    pub fn push(&mut self, x: f32) {
        self.buf[self.w] = x;
        self.w = (self.w + 1) & self.mask;
    }

    /// Third-order Lagrange interpolated read at fractional delay `d` (needs `d >= 2`).
    ///
    /// The interpolation point always sits in the central interval of the four taps, where
    /// third-order Lagrange interpolation has gain <= 1 at every frequency (passive in a loop).
    #[inline]
    pub fn read(&self, d: f32) -> f32 {
        if !d.is_finite() {
            return 0.0;
        }
        let d = d.max(1.0);
        let k = d as usize; // d >= 1 so truncation == floor and k - 1 >= 0
        let t = 1.0 + (d - k as f32);
        let x0 = self.get(k - 1);
        let x1 = self.get(k);
        let x2 = self.get(k + 1);
        let x3 = self.get(k + 2);
        let (h0, h1, h2, h3) = lagrange3(t);
        h0 * x0 + h1 * x1 + h2 * x2 + h3 * x3
    }

    pub fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    /// Zero the first `n` delays only (cheaper than a full clear for short strings).
    pub fn clear_recent(&mut self, n: usize) {
        for k in 1..=n.min(self.buf.len()) {
            self.set(k, 0.0);
        }
    }
}

/// Lagrange weights for a delay of `t` samples over four taps at delays 0..3.
#[inline]
pub fn lagrange3(t: f32) -> (f32, f32, f32, f32) {
    let a = t - 1.0;
    let b = t - 2.0;
    let c = t - 3.0;
    (-a * b * c / 6.0, t * b * c * 0.5, -t * a * c * 0.5, t * a * b / 6.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_delay_is_exact() {
        let mut d = DelayLine::new(64);
        for i in 0..40 {
            d.push(i as f32);
        }
        assert_eq!(d.get(1), 39.0);
        assert!((d.read(5.0) - 35.0).abs() < 1e-5);
    }

    #[test]
    fn interpolates_a_ramp_exactly() {
        let mut d = DelayLine::new(64);
        for i in 0..40 {
            d.push(i as f32);
        }
        assert!((d.read(5.25) - 34.75).abs() < 1e-4);
    }

    #[test]
    fn lagrange_central_interval_is_passive() {
        // |H(w)| <= 1 for all w when the fractional delay is within [1, 2].
        for ti in 0..=20 {
            let t = 1.0 + ti as f32 / 20.0;
            let (h0, h1, h2, h3) = lagrange3(t);
            for wi in 0..=200 {
                let w = std::f32::consts::PI * wi as f32 / 200.0;
                let re = h0 + h1 * w.cos() + h2 * (2.0 * w).cos() + h3 * (3.0 * w).cos();
                let im = -(h1 * w.sin() + h2 * (2.0 * w).sin() + h3 * (3.0 * w).sin());
                assert!((re * re + im * im).sqrt() <= 1.0 + 1e-5, "t={t} w={w}");
            }
        }
    }
}
