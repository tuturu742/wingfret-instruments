//! Cabinet: built-in responses and user impulse responses, convolved with no added latency.
//!
//! The built-in cabinets are synthesised (filters run on an impulse, plus a short reflection), so
//! no third-party recordings are shipped. User IRs are prepared off the audio thread
//! ([`prepare_ir`]): resampled to the session rate, cut to [`MAX_IR_S`], cleaned of non-finite
//! values and normalised. Every IR is scaled so its gain averaged over the guitar's main band
//! ([`NORM_BAND_HZ`]) is 0 dB: switching cabinets keeps about the same loudness, and a cabinet
//! is about as loud as the signal without it.

use crate::convolver::Convolver;
use crate::filters::Biquad;

/// Longest impulse response used (longer files are cut with a fade).
pub const MAX_IR_S: f32 = 0.5;
/// Band over which an IR's average power gain is set to 0 dB.
pub const NORM_BAND_HZ: (f64, f64) = (150.0, 3_000.0);
/// Built-in responses are this long.
const BUILTIN_S: f32 = 0.06;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CabModel {
    /// Open-back 1x12 combo: loose low end, airy.
    Open1x12,
    /// Closed-back 4x12: tight low thump, strong upper mids.
    #[default]
    Closed4x12,
    /// 4x10 bass cabinet: punchy, some top.
    Bass4x10,
    /// 1x15 bass cabinet: deep and dark.
    Bass1x15,
}

pub const CAB_MODELS: [CabModel; 4] =
    [CabModel::Open1x12, CabModel::Closed4x12, CabModel::Bass4x10, CabModel::Bass1x15];

/// Filter recipe for a built-in cabinet.
struct Recipe {
    hp: (f64, f64),
    peaks: &'static [(f64, f64, f64)],
    lp: (f64, f64),
    /// Reflection delay (ms) and gain.
    reflection: (f32, f32),
}

fn recipe(m: CabModel) -> Recipe {
    match m {
        CabModel::Open1x12 => Recipe {
            hp: (75.0, 0.8),
            peaks: &[(110.0, 3.0, 1.5), (2_200.0, 4.0, 1.5), (3_600.0, -4.0, 3.0)],
            lp: (5_000.0, 0.9),
            reflection: (0.6, 0.3),
        },
        CabModel::Closed4x12 => Recipe {
            hp: (85.0, 1.4),
            peaks: &[(1_600.0, 3.0, 1.0), (2_800.0, 5.0, 2.0), (4_200.0, -6.0, 3.0)],
            lp: (5_000.0, 0.8),
            reflection: (0.25, 0.2),
        },
        CabModel::Bass4x10 => Recipe {
            hp: (55.0, 1.2),
            peaks: &[(120.0, 3.0, 1.0), (2_500.0, 4.0, 2.0)],
            lp: (4_500.0, 0.8),
            reflection: (0.3, 0.15),
        },
        CabModel::Bass1x15 => Recipe {
            hp: (40.0, 1.1),
            peaks: &[(80.0, 2.0, 1.0), (500.0, -3.0, 1.0), (1_800.0, 2.0, 1.5)],
            lp: (3_200.0, 0.8),
            reflection: (0.5, 0.2),
        },
    }
}

/// Impulse response of a built-in cabinet at `fs`, unit energy.
pub fn builtin_ir(m: CabModel, fs: f32) -> Vec<f32> {
    let r = recipe(m);
    let f = fs as f64;
    let n = (BUILTIN_S * fs) as usize;
    let mut chain: Vec<Biquad> = Vec::new();
    let mut b = Biquad::default();
    b.set_highpass(r.hp.0, r.hp.1, f);
    chain.push(b);
    for &(hz, db, q) in r.peaks {
        let mut b = Biquad::default();
        b.set_peak(hz, db, q, f);
        chain.push(b);
    }
    for _ in 0..2 {
        let mut b = Biquad::default();
        b.set_lowpass(r.lp.0, r.lp.1, f);
        chain.push(b);
    }
    let mut h: Vec<f32> = (0..n)
        .map(|i| chain.iter_mut().fold(if i == 0 { 1.0 } else { 0.0 }, |x, b| b.process(x)))
        .collect();
    let d = (r.reflection.0 * 0.001 * fs).round() as usize;
    for i in (d..n).rev() {
        h[i] += r.reflection.1 * h[i - d];
    }
    fade_out(&mut h, 0.25);
    normalise(&mut [&mut h], fs);
    h
}

fn fade_out(h: &mut [f32], fraction: f32) {
    let n = h.len();
    let start = ((1.0 - fraction) * n as f32) as usize;
    for (i, v) in h.iter_mut().enumerate().skip(start) {
        let t = (i - start) as f32 / (n - start).max(1) as f32;
        *v *= 0.5 + 0.5 * (std::f32::consts::PI * t).cos();
    }
}

/// Average power gain of `h` over [`NORM_BAND_HZ`] (32 log-spaced points).
pub fn band_gain(h: &[f32], fs: f32) -> f64 {
    let (lo, hi) = NORM_BAND_HZ;
    let n = 32;
    (0..n)
        .map(|k| {
            let f = lo * (hi / lo).powf(k as f64 / (n - 1) as f64);
            let w = std::f64::consts::TAU * f / fs as f64;
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (i, &v) in h.iter().enumerate() {
                let a = w * i as f64;
                re += v as f64 * a.cos();
                im -= v as f64 * a.sin();
            }
            re * re + im * im
        })
        .sum::<f64>()
        / n as f64
}

/// Scales all channels together so the loudest has 0 dB average gain over the main band.
fn normalise(chans: &mut [&mut Vec<f32>], fs: f32) {
    let e = chans.iter().map(|c| band_gain(c, fs)).fold(0.0, f64::max);
    if e > 1e-20 {
        let g = (1.0 / e.sqrt()) as f32;
        for c in chans.iter_mut() {
            for v in c.iter_mut() {
                *v *= g;
            }
        }
    }
}

/// Prepares impulse response channels (from a file) for `fs`: non-finite samples become zero,
/// values are clamped, the response is resampled (windowed sinc), cut to [`MAX_IR_S`] with a
/// fade, trailing silence is dropped, and the result is normalised. Returns `None` when nothing
/// usable is left. Allocates: call off the audio thread.
pub fn prepare_ir(chans: &[Vec<f32>], ir_fs: f32, fs: f32) -> Option<Vec<Vec<f32>>> {
    if chans.is_empty() || !(ir_fs > 1000.0 && ir_fs < 1_000_000.0) {
        return None;
    }
    let max_in = (MAX_IR_S * ir_fs) as usize;
    let mut out: Vec<Vec<f32>> = chans
        .iter()
        .take(2)
        .map(|c| {
            let clean: Vec<f32> = c
                .iter()
                .take(max_in)
                .map(|&v| if v.is_finite() { v.clamp(-16.0, 16.0) } else { 0.0 })
                .collect();
            resample(&clean, ir_fs, fs)
        })
        .collect();
    // Drop trailing samples below -90 dB of the peak (in every channel).
    let peak = out.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
    if peak <= 0.0 {
        return None;
    }
    let last = out
        .iter()
        .map(|c| c.iter().rposition(|v| v.abs() > peak * 3e-5).map_or(0, |i| i + 1))
        .max()
        .unwrap_or(0);
    let max_out = (MAX_IR_S * fs) as usize;
    let len = last.clamp(1, max_out);
    for c in out.iter_mut() {
        c.truncate(len);
        c.resize(len, 0.0);
    }
    if len == max_out {
        for c in out.iter_mut() {
            fade_out(c, 0.05);
        }
    }
    let mut refs: Vec<&mut Vec<f32>> = out.iter_mut().collect();
    normalise(&mut refs, fs);
    Some(out)
}

/// Windowed-sinc resampling (Blackman window, 32 zero crossings each side).
fn resample(x: &[f32], from: f32, to: f32) -> Vec<f32> {
    if (from - to).abs() < 1e-3 {
        return x.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let cutoff = ratio.min(1.0);
    let half = 32.0 / cutoff;
    let n_out = ((x.len() as f64) * ratio).ceil() as usize;
    (0..n_out)
        .map(|j| {
            let t = j as f64 / ratio;
            let lo = (t - half).ceil().max(0.0) as usize;
            let hi = ((t + half).floor() as usize).min(x.len().saturating_sub(1));
            let mut acc = 0.0f64;
            for (i, &v) in x.iter().enumerate().take(hi + 1).skip(lo) {
                let d = i as f64 - t;
                let s = if d.abs() < 1e-9 {
                    1.0
                } else {
                    let a = std::f64::consts::PI * d * cutoff;
                    a.sin() / a
                };
                let w = {
                    let u = (d / half + 1.0) * 0.5; // 0..1 across the window
                    let tau = std::f64::consts::TAU;
                    0.42 - 0.5 * (tau * u).cos() + 0.08 * (2.0 * tau * u).cos()
                };
                acc += v as f64 * s * w * cutoff;
            }
            acc as f32
        })
        .collect()
}

/// A cabinet ready to run: one convolver per output channel (one for a mono IR).
#[derive(Debug, Clone)]
pub struct Cab {
    conv: [Convolver; 2],
    stereo: bool,
    fs: f32,
}

impl Cab {
    /// `chans`: one (mono) or two (stereo) impulse responses prepared for `fs`.
    pub fn new(chans: &[Vec<f32>], fs: f32) -> Self {
        let l = Convolver::new(chans.first().map_or(&[1.0][..], |c| c));
        let stereo = chans.len() > 1;
        let r = if stereo { Convolver::new(&chans[1]) } else { Convolver::new(&[]) };
        Self { conv: [l, r], stereo, fs }
    }

    pub fn builtin(m: CabModel, fs: f32) -> Self {
        Self::new(&[builtin_ir(m, fs)], fs)
    }

    /// Sample rate the responses were prepared for.
    pub fn sample_rate(&self) -> f32 {
        self.fs
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> (f32, f32) {
        let l = self.conv[0].process(x);
        let r = if self.stereo { self.conv[1].process(x) } else { l };
        (l, r)
    }

    pub fn reset(&mut self) {
        self.conv[0].reset();
        self.conv[1].reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response_db(h: &[f32], f: f64, fs: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in h.iter().enumerate() {
            let a = -std::f64::consts::TAU * f * i as f64 / fs;
            re += v as f64 * a.cos();
            im += v as f64 * a.sin();
        }
        10.0 * (re * re + im * im).log10()
    }

    /// Cabinets pass the guitar range and cut the fizz above it; bass cabinets reach lower.
    #[test]
    fn builtin_cabinets_have_speaker_shapes() {
        let fs = 48_000.0;
        for m in CAB_MODELS {
            let h = builtin_ir(m, fs as f32);
            let g = 10.0 * band_gain(&h, fs as f32).log10();
            assert!(g.abs() < 0.01, "{m:?} band gain {g} dB");
            let mid = response_db(&h, 1_000.0, fs);
            let fizz = response_db(&h, 10_000.0, fs) - mid;
            let sub = response_db(&h, 25.0, fs) - response_db(&h, 200.0, fs);
            eprintln!("{m:?}: 10 kHz {fizz:.1} dB re 1 kHz, 25 Hz {sub:.1} dB re 200 Hz");
            assert!(fizz < -20.0, "{m:?}: 10 kHz only {fizz:.1} dB down");
            assert!(sub < -6.0, "{m:?}: 25 Hz only {sub:.1} dB down");
        }
        let low = |m| response_db(&builtin_ir(m, 48_000.0), 60.0, fs);
        assert!(low(CabModel::Bass1x15) > low(CabModel::Closed4x12) + 6.0);
    }

    #[test]
    fn user_ir_is_cleaned_resampled_and_normalised() {
        // A 44.1 kHz stereo IR with junk in it.
        let mut l: Vec<f32> = (0..4410).map(|i| (-(i as f32) / 300.0).exp()).collect();
        l[10] = f32::NAN;
        l[20] = f32::INFINITY;
        let r: Vec<f32> = l.iter().map(|v| 0.5 * v).collect();
        let out = prepare_ir(&[l, r], 44_100.0, 48_000.0).unwrap();
        assert_eq!(out.len(), 2);
        assert!(out.iter().flatten().all(|v| v.is_finite()));
        let g: Vec<f64> = out.iter().map(|c| band_gain(c, 48_000.0)).collect();
        assert!((g[0] - 1.0).abs() < 1e-3 && (g[1] - 0.25).abs() < 0.01, "{g:?}");
        // Length follows the rate change (about 0.1 s minus the dropped silent tail).
        assert!(out[0].len() <= 4800 && out[0].len() > 3000, "{}", out[0].len());
        assert!(prepare_ir(&[vec![0.0; 100]], 48_000.0, 48_000.0).is_none());
        assert!(prepare_ir(&[vec![1.0; 10]], 0.0, 48_000.0).is_none());
    }

    #[test]
    fn long_irs_are_cut() {
        let long: Vec<f32> = (0..96_000).map(|i| ((i * 7919) % 13) as f32 / 13.0 - 0.5).collect();
        let out = prepare_ir(&[long], 48_000.0, 48_000.0).unwrap();
        assert_eq!(out[0].len(), (MAX_IR_S * 48_000.0) as usize);
    }

    #[test]
    fn resampling_keeps_a_tone() {
        let x: Vec<f32> = (0..4410)
            .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / 44_100.0).sin())
            .collect();
        let y = resample(&x, 44_100.0, 48_000.0);
        for (j, v) in y.iter().enumerate().skip(400).take(3000) {
            let want = (std::f32::consts::TAU * 1000.0 * j as f32 / 48_000.0).sin();
            assert!((v - want).abs() < 2e-3, "sample {j}: {v} vs {want}");
        }
    }
}
