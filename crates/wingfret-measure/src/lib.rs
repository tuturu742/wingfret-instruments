//! Signal analysis for tests: partial tracking, stiff-string pitch fit, levels and decay.

use rustfft::{FftPlanner, num_complex::Complex};

/// Difference in cents between `f` and `reference`.
pub fn cents(f: f64, reference: f64) -> f64 {
    1200.0 * (f / reference).log2()
}

/// Window applied before zero padding. Both options normalize by the window sum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    BlackmanHarris,
    Hann,
}

/// A zero-padded magnitude spectrum for offline measurements.
pub struct Spectrum {
    pub fs: f64,
    pub bin_hz: f64,
    /// Magnitude per bin (linear), only the positive half.
    pub mag: Vec<f64>,
}

impl Spectrum {
    /// Blackman-Harris spectrum of `x[start..start+len]` zero-padded to at least `pad` times its length.
    pub fn new(x: &[f32], fs: f64, start: usize, len: usize, pad: usize) -> Self {
        Self::with_window(x, fs, start, len, pad, Window::BlackmanHarris)
    }

    /// Like [Self::new] with an explicit window. A symmetric Hann needs at least three samples.
    pub fn with_window(
        x: &[f32],
        fs: f64,
        start: usize,
        len: usize,
        pad: usize,
        window: Window,
    ) -> Self {
        let len = len.min(x.len().saturating_sub(start));
        if len < 2 || (window == Window::Hann && len == 2) {
            return Self { fs, bin_hz: fs.max(1.0), mag: Vec::new() };
        }
        let n = (len * pad.max(1)).next_power_of_two();
        let mut buf: Vec<Complex<f64>> = vec![Complex::new(0.0, 0.0); n];
        let (a0, a1, a2, a3) = (0.35875, 0.48829, 0.14128, 0.01168);
        let mut wsum = 0.0;
        for i in 0..len {
            let p = 2.0 * std::f64::consts::PI * i as f64 / (len - 1) as f64;
            let w = match window {
                Window::BlackmanHarris => {
                    a0 - a1 * p.cos() + a2 * (2.0 * p).cos() - a3 * (3.0 * p).cos()
                }
                Window::Hann => 0.5 - 0.5 * p.cos(),
            };
            wsum += w;
            buf[i].re = x[start + i] as f64 * w;
        }
        FftPlanner::new().plan_fft_forward(n).process(&mut buf);
        let scale = 2.0 / wsum;
        let mag = buf[..n / 2].iter().map(|c| c.norm() * scale).collect();
        Self { fs, bin_hz: fs / n as f64, mag }
    }

    /// Strongest local peak (frequency, amplitude) whose log-parabolic
    /// frequency estimate falls in the inclusive band. Returns `None` if
    /// no peak qualifies. The bounds apply to the estimate without padding.
    pub fn peak(&self, lo_hz: f64, hi_hz: f64) -> Option<(f64, f64)> {
        if self.mag.len() < 3 || self.bin_hz <= 0.0 {
            return None;
        }
        // Include adjacent bins for sub-bin estimates, but never accept a
        // rising or falling flank at a search boundary as a peak.
        let lo = ((lo_hz / self.bin_hz).floor() as usize).max(1);
        let hi = ((hi_hz / self.bin_hz).ceil() as usize).min(self.mag.len() - 2);
        let mut best = None;
        for k in lo..=hi {
            let m = self.mag[k];
            if m <= 0.0 || m <= self.mag[k - 1] || m < self.mag[k + 1] {
                continue;
            }
            let l = |i: usize| self.mag[i].max(1e-30).ln();
            let (a, b, c) = (l(k - 1), l(k), l(k + 1));
            let denom = a - 2.0 * b + c;
            let delta = if denom.abs() > 1e-12 { 0.5 * (a - c) / denom } else { 0.0 };
            let delta = delta.clamp(-0.5, 0.5);
            let hz = (k as f64 + delta) * self.bin_hz;
            if (lo_hz..=hi_hz).contains(&hz) {
                let amp = (b - 0.25 * (a - c) * delta).exp();
                if best.is_none_or(|(_, strongest)| amp > strongest) {
                    best = Some((hz, amp));
                }
            }
        }
        best
    }

    /// Amplitude at a given frequency (nearest bin).
    pub fn amp_at(&self, f: f64) -> f64 {
        let k = (f / self.bin_hz).round() as usize;
        self.mag.get(k).copied().unwrap_or(0.0)
    }
}

/// One measured partial.
#[derive(Debug, Clone, Copy)]
pub struct Partial {
    pub n: usize,
    pub hz: f64,
    pub amp: f64,
}

/// Result of a stiff-string pitch fit.
#[derive(Debug, Clone)]
pub struct PitchFit {
    /// Frequency of partial 1 from the fit, `f0 * sqrt(1 + B)`.
    pub f1_fit: f64,
    /// Measured frequency of partial 1, if it was found.
    pub f1_measured: Option<f64>,
    pub f0: f64,
    pub b: f64,
    pub partials: Vec<Partial>,
}

/// Find partials of a note near `f1_guess` with inharmonicity guess `b_guess`, then fit
/// `f_n = n f0 sqrt(1 + B n^2)` by least squares on `(f_n/n)^2 = f0^2 + f0^2 B n^2`.
///
/// Uses partials up to `max_hz`; partials quieter than `floor_db` relative to the strongest are
/// ignored (they sit at pick or pickup nodes).
pub fn fit_pitch(
    spec: &Spectrum,
    f1_guess: f64,
    b_guess: f64,
    max_hz: f64,
    floor_db: f64,
) -> Option<PitchFit> {
    let mut f0 = f1_guess / (1.0 + b_guess).sqrt();
    let mut b = b_guess;
    let mut partials = Vec::new();
    for _pass in 0..3 {
        partials.clear();
        let mut n = 1;
        loop {
            let pred = n as f64 * f0 * (1.0 + b * (n * n) as f64).sqrt();
            if pred > max_hz.min(0.45 * spec.fs) {
                break;
            }
            let half = 0.25 * f0;
            if let Some((hz, amp)) = spec.peak(pred - half, pred + half) {
                partials.push(Partial { n, hz, amp });
            }
            n += 1;
        }
        let max_amp = partials.iter().map(|p| p.amp).fold(0.0, f64::max);
        let thresh = max_amp * 10f64.powf(floor_db / 20.0);
        partials.retain(|p| p.amp >= thresh);
        if partials.is_empty() {
            return None;
        }
        if partials.len() == 1 {
            let p = partials[0];
            f0 = p.hz / p.n as f64 / (1.0 + b * (p.n * p.n) as f64).sqrt();
            continue;
        }
        // Weighted linear regression of y = (f/n)^2 on x = n^2, weights from amplitude.
        let (mut sw, mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for p in &partials {
            let w = (p.amp / max_amp).sqrt();
            let x = (p.n * p.n) as f64;
            let y = (p.hz / p.n as f64).powi(2);
            sw += w;
            sx += w * x;
            sy += w * y;
            sxx += w * x * x;
            sxy += w * x * y;
        }
        let det = sw * sxx - sx * sx;
        if det.abs() < 1e-12 {
            break;
        }
        let slope = (sw * sxy - sx * sy) / det;
        let icpt = (sy - slope * sx) / sw;
        if icpt <= 0.0 {
            return None;
        }
        f0 = icpt.sqrt();
        b = (slope / icpt).max(0.0);
    }
    let f1_measured = partials.iter().find(|p| p.n == 1).map(|p| p.hz);
    Some(PitchFit { f1_fit: f0 * (1.0 + b).sqrt(), f1_measured, f0, b, partials })
}

/// Peak absolute value.
pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |a, &v| a.max(v.abs()))
}

/// RMS of `x`.
pub fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

/// RMS level in consecutive windows of `win` samples.
pub fn rms_envelope(x: &[f32], win: usize) -> Vec<f64> {
    x.chunks(win).filter(|c| c.len() == win).map(rms).collect()
}

/// Decay time (60 dB) estimated by a line fit of the dB envelope between `from` and `to` seconds.
pub fn t60(x: &[f32], fs: f64, from_s: f64, to_s: f64) -> Option<f64> {
    let win = (0.02 * fs) as usize;
    let env = rms_envelope(x, win);
    let i0 = (from_s * fs / win as f64) as usize;
    let i1 = ((to_s * fs / win as f64) as usize).min(env.len());
    if i1 <= i0 + 2 {
        return None;
    }
    let pts: Vec<(f64, f64)> = (i0..i1)
        .filter(|&i| env[i] > 0.0)
        .map(|i| (i as f64 * win as f64 / fs, 20.0 * env[i].log10()))
        .collect();
    if pts.len() < 2 {
        return None;
    }
    let n = pts.len() as f64;
    let (sx, sy) = pts.iter().fold((0.0, 0.0), |(a, b), p| (a + p.0, b + p.1));
    let (sxx, sxy) = pts.iter().fold((0.0, 0.0), |(a, b), p| (a + p.0 * p.0, b + p.0 * p.1));
    let denom = n * sxx - sx * sx;
    if denom.abs() < 1e-12 {
        return None;
    }
    let slope = (n * sxy - sx * sy) / denom;
    if !slope.is_finite() || slope >= 0.0 { None } else { Some(-60.0 / slope) }
}
