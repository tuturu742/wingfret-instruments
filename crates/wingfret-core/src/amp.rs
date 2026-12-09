//! Built-in amplifier (architecture section 8.9): a few voicings, gain, a three-band tone stack
//! and level. Kept small on purpose: the main path is the clean DI into an external amp.
//!
//! The drive stages run at four times the sample rate. Up- and down-sampling use 8th-order
//! Butterworth lowpass filters (IIR), so the amp adds no latency and the plugin's reported latency
//! does not depend on whether the amp is on.

use crate::filters::Biquad;

/// Oversampling factor of the drive stages.
pub const OVERSAMPLE: usize = 4;
/// Butterworth 8th order as four biquads.
const BUTTER8_Q: [f64; 4] = [0.5098, 0.6013, 0.9000, 2.5629];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Voicing {
    /// Clean with a little warmth when pushed.
    Clean,
    /// Moderate, asymmetric overdrive.
    #[default]
    Crunch,
    /// Tight two-stage distortion for rhythm and lead.
    HighGain,
    /// Lows stay clean; only the upper range is driven.
    Bass,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmpSettings {
    pub voicing: Voicing,
    /// 0..1.
    pub gain: f32,
    pub bass_db: f32,
    pub mid_db: f32,
    pub treble_db: f32,
    pub level_db: f32,
}

impl Default for AmpSettings {
    fn default() -> Self {
        Self {
            voicing: Voicing::Crunch,
            gain: 0.5,
            bass_db: 0.0,
            mid_db: 0.0,
            treble_db: 0.0,
            level_db: 0.0,
        }
    }
}

/// Per-voicing constants.
struct Voice {
    pre_hp_hz: f64,
    mid_boost_hz: f64,
    mid_boost_db: f64,
    /// Drive range (linear gain into the first stage) for gain 0..1.
    drive: (f32, f32),
    bias: f32,
    /// Second stage (high gain only): drive and bias.
    stage2: Option<(f32, f32)>,
    post_lp_hz: f64,
    /// Bass: crossover below which the signal stays clean.
    split_hz: Option<f64>,
    /// Output trim: distortion raises the average level a lot (peaks are squashed), so driven
    /// voicings come out lower to land near the DI's loudness through a cabinet.
    out_db: f32,
}

fn voice(v: Voicing) -> Voice {
    match v {
        Voicing::Clean => Voice {
            pre_hp_hz: 60.0,
            mid_boost_hz: 800.0,
            mid_boost_db: 0.0,
            drive: (1.0, 8.0),
            bias: 0.0,
            stage2: None,
            post_lp_hz: 9_000.0,
            split_hz: None,
            out_db: 0.0,
        },
        Voicing::Crunch => Voice {
            pre_hp_hz: 90.0,
            mid_boost_hz: 900.0,
            mid_boost_db: 4.0,
            drive: (2.0, 60.0),
            bias: 0.25,
            stage2: None,
            post_lp_hz: 7_000.0,
            split_hz: None,
            out_db: -9.0,
        },
        Voicing::HighGain => Voice {
            pre_hp_hz: 150.0,
            mid_boost_hz: 1_200.0,
            mid_boost_db: 6.0,
            drive: (4.0, 120.0),
            bias: 0.2,
            stage2: Some((6.0, -0.15)),
            post_lp_hz: 6_000.0,
            split_hz: None,
            out_db: -8.0,
        },
        Voicing::Bass => Voice {
            pre_hp_hz: 30.0,
            mid_boost_hz: 700.0,
            mid_boost_db: 0.0,
            drive: (1.5, 40.0),
            bias: 0.1,
            stage2: None,
            post_lp_hz: 5_000.0,
            split_hz: Some(150.0),
            out_db: -4.0,
        },
    }
}

/// Input level where gain staging is referenced: about a note's peak at the calibrated DI level.
const REF_LEVEL: f32 = 0.25;

#[derive(Debug, Clone)]
pub struct Amp {
    fs: f32,
    set: AmpSettings,
    pre_hp: Biquad,
    mid_boost: Biquad,
    split_lp: Biquad,
    split_hp: [Biquad; 2],
    up: [Biquad; 4],
    down: [Biquad; 4],
    inter_hp: Biquad,
    inter_lp: Biquad,
    dc: Biquad,
    post_lp: Biquad,
    tone: [Biquad; 3],
    drive: f32,
    bias: f32,
    stage2: Option<(f32, f32)>,
    split_on: bool,
    makeup: f32,
    level: f32,
}

impl Amp {
    pub fn new(fs: f32) -> Self {
        let mut a = Self {
            fs,
            set: AmpSettings::default(),
            pre_hp: Biquad::default(),
            mid_boost: Biquad::default(),
            split_lp: Biquad::default(),
            split_hp: [Biquad::default(); 2],
            up: [Biquad::default(); 4],
            down: [Biquad::default(); 4],
            inter_hp: Biquad::default(),
            inter_lp: Biquad::default(),
            dc: Biquad::default(),
            post_lp: Biquad::default(),
            tone: [Biquad::default(); 3],
            drive: 1.0,
            bias: 0.0,
            stage2: None,
            split_on: false,
            makeup: 1.0,
            level: 1.0,
        };
        let os = (fs as f64) * OVERSAMPLE as f64;
        let cut = 0.45 * fs as f64;
        for (k, q) in BUTTER8_Q.iter().enumerate() {
            a.up[k].set_lowpass(cut, *q, os);
            a.down[k].set_lowpass(cut, *q, os);
        }
        a.dc.set_highpass(10.0, 0.707, fs as f64);
        a.configure_all();
        a
    }

    pub fn settings(&self) -> &AmpSettings {
        &self.set
    }

    /// Applies settings. Only coefficients change: no allocation.
    pub fn configure(&mut self, set: &AmpSettings) {
        if *set != self.set {
            let voicing_changed = set.voicing != self.set.voicing;
            self.set = *set;
            self.configure_all();
            if voicing_changed {
                self.reset();
            }
        }
    }

    fn configure_all(&mut self) {
        let fs = self.fs as f64;
        let os = fs * OVERSAMPLE as f64;
        let v = voice(self.set.voicing);
        self.pre_hp.set_highpass(v.pre_hp_hz, 0.707, fs);
        self.mid_boost.set_peak(v.mid_boost_hz, v.mid_boost_db, 0.8, fs);
        self.split_on = v.split_hz.is_some();
        // Not complementary on purpose: the low band stays out of the drive stage entirely.
        let split = v.split_hz.unwrap_or(150.0);
        self.split_lp.set_lowpass(split, 0.707, fs);
        for b in self.split_hp.iter_mut() {
            b.set_highpass(split * 1.6, 0.707, fs);
        }
        let g = self.set.gain.clamp(0.0, 1.0);
        self.drive = v.drive.0 * (v.drive.1 / v.drive.0).powf(g);
        self.bias = v.bias;
        self.stage2 = v.stage2;
        self.inter_hp.set_highpass(200.0, 0.707, os);
        self.inter_lp.set_lowpass(7_000.0, 0.707, os);
        self.post_lp.set_lowpass(v.post_lp_hz, 0.707, fs);
        let t = &mut self.tone;
        t[0].set_low_shelf(120.0, self.set.bass_db.clamp(-15.0, 15.0) as f64, fs);
        t[1].set_peak(650.0, self.set.mid_db.clamp(-15.0, 15.0) as f64, 0.7, fs);
        t[2].set_high_shelf(2_800.0, self.set.treble_db.clamp(-15.0, 15.0) as f64, fs);
        // Make-up gain: a note at the reference level comes out at about the same level whatever
        // the gain (more gain means more distortion, not more volume).
        let s1 = shape(REF_LEVEL * self.drive, self.bias);
        let out = match self.stage2 {
            Some((d2, b2)) => shape(s1 * d2, b2),
            None => s1,
        };
        self.makeup = REF_LEVEL / out.abs().max(1e-6) * 10f32.powf(v.out_db / 20.0);
        self.level = 10f32.powf(self.set.level_db.clamp(-40.0, 20.0) / 20.0);
    }

    pub fn reset(&mut self) {
        for b in self
            .up
            .iter_mut()
            .chain(self.down.iter_mut())
            .chain(self.tone.iter_mut())
            .chain(self.split_hp.iter_mut())
        {
            b.reset();
        }
        for b in [
            &mut self.pre_hp,
            &mut self.mid_boost,
            &mut self.split_lp,
            &mut self.inter_hp,
            &mut self.inter_lp,
            &mut self.dc,
            &mut self.post_lp,
        ] {
            b.reset();
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let mut v = self.mid_boost.process(self.pre_hp.process(x));
        let low = if self.split_on {
            let l = self.split_lp.process(v);
            for b in self.split_hp.iter_mut() {
                v = b.process(v);
            }
            l
        } else {
            0.0
        };
        // Drive stages at the oversampled rate: zero-stuff, filter, shape, filter, keep one.
        let mut out = 0.0;
        for k in 0..OVERSAMPLE {
            let mut u = if k == 0 { v * OVERSAMPLE as f32 } else { 0.0 };
            for b in self.up.iter_mut() {
                u = b.process(u);
            }
            let mut s = shape(u * self.drive, self.bias);
            if let Some((d2, b2)) = self.stage2 {
                s = self.inter_lp.process(self.inter_hp.process(s));
                s = shape(s * d2, b2);
            }
            for b in self.down.iter_mut() {
                s = b.process(s);
            }
            out = s;
        }
        let mut y = self.post_lp.process(self.dc.process(out * self.makeup)) + low;
        for t in self.tone.iter_mut() {
            y = t.process(y);
        }
        y * self.level
    }
}

/// Soft clipper with a bias (asymmetry adds even harmonics); zero in, zero out.
#[inline]
fn shape(x: f32, bias: f32) -> f32 {
    (x + bias).tanh() - bias.tanh()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::{C, Fft};

    const FS: f32 = 48_000.0;

    fn sine(f: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| amp * (std::f32::consts::TAU * f * i as f32 / FS).sin()).collect()
    }

    /// Magnitude spectrum (Hann window) of the last 8192 samples.
    fn spectrum(x: &[f32]) -> Vec<f32> {
        let n = 8192;
        let f = Fft::new(n);
        let tail = &x[x.len() - n..];
        let mut b: Vec<C> = tail
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
                C::new(v * w, 0.0)
            })
            .collect();
        f.forward(&mut b);
        b[..n / 2].iter().map(|c| (c.re * c.re + c.im * c.im).sqrt()).collect()
    }

    fn run(set: &AmpSettings, x: &[f32]) -> Vec<f32> {
        let mut a = Amp::new(FS);
        a.configure(set);
        x.iter().map(|&v| a.process(v)).collect()
    }

    /// Distortion makes harmonics, and oversampling keeps the aliases (energy away from the
    /// harmonics of the input) far below them.
    #[test]
    fn high_gain_aliasing_stays_low() {
        // The top of a guitar's range, not a divisor of the sample rate: aliases land between the
        // harmonics.
        let f0 = 1_317.0;
        let set = AmpSettings { voicing: Voicing::HighGain, gain: 1.0, ..Default::default() };
        let y = run(&set, &sine(f0, 0.25, 30_000));
        let s = spectrum(&y);
        let bin_hz = FS / 8192.0;
        let mut harm = 0.0f32;
        let mut alias = 0.0f32;
        for (k, &m) in s.iter().enumerate().skip(4) {
            let f = k as f32 * bin_hz;
            let h = (f / f0).round();
            if h >= 1.0 && (f - h * f0).abs() < 4.0 * bin_hz {
                harm = harm.max(m);
            } else if f < 18_000.0 {
                alias = alias.max(m);
            }
        }
        let db = 20.0 * (alias / harm).log10();
        eprintln!("worst alias {db:.1} dB below the strongest harmonic");
        assert!(db < -48.0, "aliases at {db:.1} dB");
    }

    /// Gain changes distortion, not volume; every voicing stays bounded.
    #[test]
    fn levels_are_steady_and_bounded() {
        for v in [Voicing::Clean, Voicing::Crunch, Voicing::HighGain, Voicing::Bass] {
            let mut levels = Vec::new();
            for g in [0.0, 0.5, 1.0] {
                let set = AmpSettings { voicing: v, gain: g, ..Default::default() };
                // Above the bass voicing's clean low band.
                let y = run(&set, &sine(440.0, 0.25, 24_000));
                let rms = (y[12_000..].iter().map(|v| v * v).sum::<f32>() / 12_000.0).sqrt();
                let peak = y.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(peak < 1.0, "{v:?} gain {g}: peak {peak}");
                levels.push(20.0 * rms.log10());
            }
            let spread = levels.iter().cloned().fold(f32::MIN, f32::max)
                - levels.iter().cloned().fold(f32::MAX, f32::min);
            eprintln!("{v:?}: rms {levels:.1?} dB");
            assert!(spread < 6.0, "{v:?}: level moves {spread:.1} dB with gain");
        }
    }

    /// The bass voicing keeps the fundamental of a low note clean while driving the rest.
    #[test]
    fn bass_voicing_keeps_lows_clean() {
        let set = AmpSettings { voicing: Voicing::Bass, gain: 1.0, ..Default::default() };
        let y = run(&set, &sine(55.0, 0.25, 30_000));
        let s = spectrum(&y);
        let bin = |f: f32| (f / (FS / 8192.0)).round() as usize;
        let at = |f: f32| s[bin(f) - 2..=bin(f) + 2].iter().cloned().fold(0.0f32, f32::max);
        let thd = (at(110.0).powi(2) + at(165.0).powi(2)).sqrt() / at(55.0);
        eprintln!("bass voicing 55 Hz: 2nd+3rd harmonics {:.1} dB", 20.0 * thd.log10());
        assert!(thd < 0.1, "lows distorted: {thd}");
    }

    #[test]
    fn tone_controls_shape_the_spectrum() {
        let set = AmpSettings { voicing: Voicing::Clean, gain: 0.0, ..Default::default() };
        let base = run(&set, &sine(3_000.0, 0.05, 20_000));
        let bright = run(&AmpSettings { treble_db: 12.0, ..set }, &sine(3_000.0, 0.05, 20_000));
        let r = |y: &[f32]| y[10_000..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let db = 20.0 * (r(&bright) / r(&base)).log10();
        assert!((6.0..13.0).contains(&db), "treble +12 dB gave {db:.1} dB at 3 kHz");
    }
}
