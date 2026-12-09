//! Zero-latency partitioned convolution (cabinet impulse responses).
//!
//! Uniform partitions of [`BLOCK`] taps, overlap-save in the frequency domain. The first
//! partition is convolved directly per sample, so the output has no added latency; the later
//! partitions only need input from earlier blocks, so their sum for the next block is computed by
//! FFT when a block of input is complete. Everything is allocated in [`Convolver::new`].

use crate::fft::{C, Fft};

/// Partition length in samples.
pub const BLOCK: usize = 64;
const BINS: usize = BLOCK + 1;

#[derive(Debug, Clone)]
pub struct Convolver {
    /// First partition, convolved directly.
    head: [f32; BLOCK],
    /// Spectra of partitions 1.., `BINS` each.
    parts: Vec<C>,
    /// Spectra of past input blocks (newest at `fdl_pos`), one per later partition.
    fdl: Vec<C>,
    fdl_pos: usize,
    /// Previous and current input block.
    hist: [f32; 2 * BLOCK],
    pos: usize,
    /// Contribution of the later partitions to the current output block.
    tail: [f32; BLOCK],
    work: Vec<C>,
    acc: Vec<C>,
    fft: Fft,
}

impl Convolver {
    pub fn new(ir: &[f32]) -> Self {
        let mut head = [0.0; BLOCK];
        for (h, &v) in head.iter_mut().zip(ir) {
            *h = v;
        }
        let later = ir.len().saturating_sub(1) / BLOCK;
        let fft = Fft::new(2 * BLOCK);
        let mut parts = vec![C::ZERO; later * BINS];
        let mut work = vec![C::ZERO; 2 * BLOCK];
        for p in 0..later {
            work.fill(C::ZERO);
            let start = (p + 1) * BLOCK;
            for (w, &v) in work.iter_mut().zip(&ir[start..(start + BLOCK).min(ir.len())]) {
                w.re = v;
            }
            fft.forward(&mut work);
            parts[p * BINS..(p + 1) * BINS].copy_from_slice(&work[..BINS]);
        }
        Self {
            head,
            parts,
            fdl: vec![C::ZERO; later * BINS],
            fdl_pos: 0,
            hist: [0.0; 2 * BLOCK],
            pos: 0,
            tail: [0.0; BLOCK],
            work,
            acc: vec![C::ZERO; BINS],
            fft,
        }
    }

    /// Number of FFT partitions after the direct one.
    fn later(&self) -> usize {
        self.parts.len() / BINS
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let i = BLOCK + self.pos;
        self.hist[i] = x;
        let mut y = self.tail[self.pos];
        for (k, h) in self.head.iter().enumerate() {
            y += h * self.hist[i - k];
        }
        self.pos += 1;
        if self.pos == BLOCK {
            self.block_done();
            self.pos = 0;
        }
        y
    }

    fn block_done(&mut self) {
        let later = self.later();
        if later > 0 {
            for (w, &v) in self.work.iter_mut().zip(&self.hist) {
                *w = C::new(v, 0.0);
            }
            self.fft.forward(&mut self.work);
            let newest = self.fdl_pos;
            self.fdl[newest * BINS..(newest + 1) * BINS].copy_from_slice(&self.work[..BINS]);
            self.acc.fill(C::ZERO);
            for p in 0..later {
                // Partition p + 1 meets the input block from p blocks before the newest.
                let b = (newest + later - p) % later;
                let x = &self.fdl[b * BINS..(b + 1) * BINS];
                let h = &self.parts[p * BINS..(p + 1) * BINS];
                for ((a, xv), hv) in self.acc.iter_mut().zip(x).zip(h) {
                    a.re += xv.re * hv.re - xv.im * hv.im;
                    a.im += xv.re * hv.im + xv.im * hv.re;
                }
            }
            self.work[..BINS].copy_from_slice(&self.acc);
            for k in 1..BLOCK {
                self.work[2 * BLOCK - k] = self.acc[k].conj();
            }
            self.fft.inverse(&mut self.work);
            for (t, w) in self.tail.iter_mut().zip(&self.work[BLOCK..]) {
                *t = w.re;
            }
            self.fdl_pos = (self.fdl_pos + 1) % later;
        }
        self.hist.copy_within(BLOCK.., 0);
    }

    pub fn reset(&mut self) {
        self.fdl.fill(C::ZERO);
        self.hist = [0.0; 2 * BLOCK];
        self.tail = [0.0; BLOCK];
        self.pos = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::Rng;

    fn direct(ir: &[f32], x: &[f32]) -> Vec<f32> {
        (0..x.len())
            .map(|n| {
                (0..ir.len().min(n + 1)).map(|k| ir[k] as f64 * x[n - k] as f64).sum::<f64>() as f32
            })
            .collect()
    }

    #[test]
    fn equals_direct_convolution_with_no_latency() {
        let mut rng = Rng::new(7);
        for len in [1, 50, 64, 65, 200, 1000] {
            let ir: Vec<f32> = (0..len).map(|_| rng.bipolar() * 0.3).collect();
            let x: Vec<f32> = (0..1500).map(|_| rng.bipolar()).collect();
            let want = direct(&ir, &x);
            let mut c = Convolver::new(&ir);
            let got: Vec<f32> = x.iter().map(|&v| c.process(v)).collect();
            let err = want.iter().zip(&got).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(err < 2e-4, "ir length {len}: max error {err}");
        }
    }
}
