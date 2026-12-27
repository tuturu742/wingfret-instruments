//! Read-only acoustic transducers (`AcousticTransducers`) implementing [`Transducers`]:
//! - Coincident stereo virtual microphones with angle-dependent modal radiation weights and fixed
//!   mid gain (`0 dB` mono sum loss across `width`).
//! - Feed-forward 1–4 kHz bridge-force radiation (`hf_radiation_gain`, `hf_radiation_corner_hz`).
//! - Deterministic woody `knock_noise` burst seeded strictly from [`BodyKnock::seed`].
//! - Under-saddle piezo preamp: immediate on the `Piezo` aux stem, time-aligned via the exact same
//!   20 ms dual-tap crossfade as the mics in `Main` (or zero-flight-time in `tight_timing` mode),
//!   blended into `Main` with an equal-power (`cos`/`sin`) crossfade so `piezo_mix` changes tone
//!   without a 3 dB midpoint loudness dip.
//! - Silence reporting ([`Transducers::is_silent`]) uses a `-120 dBFS` (`1e-6`) threshold matching
//!   [`crate::AcousticBank`] and requires delay lines, active distance crossfades, filter states,
//!   and percussive knock bursts to settle before reporting silent.

use crate::bank::{MAX_SAMPLE_RATE_HZ, MIN_SAMPLE_RATE_HZ};
use crate::radiation::{
    DualTapSchedule, TRANSDUCER_SILENCE_THRESHOLD, TapDelayChannel, decode_ms_fixed_mid,
    distance_gain, flight_time_samples, flush_denormal_f32, max_distance_delay_len,
};
use std::f32::consts::FRAC_PI_2;
use std::f64::consts::PI;
use wingfret_acoustic_def::{
    AcousticDef, BodyKnock, BodyMode, BridgePortOutput, DefinitionError, MAX_BODY_MODES, Main,
    MicControls, OutputBuses, Transducers,
};

/// Scale from bridge modal velocity (m/s) to nominal studio mic signal amplitude.
/// Calibrated on velocity-1 light-gauge `steel6` and `steel12` single-strum and sustain fixtures
/// so default `Main` peaks sit inside `-12 ± 3 dBFS` and all stems stay below `-1 dBFS`.
const BODY_MIC_SCALE: f32 = 18.0;
/// Scale from raw saddle force (N) to feed-forward HF radiation signal (1–4 kHz band).
const HF_FORCE_SCALE: f32 = 0.25;
/// Scale from raw saddle force (N) to under-saddle piezo signal, RMS-matched to the stereo mic
/// stem over the first second on steel-string strums. Modal velocity and saddle force are in phase
/// near a body resonance and up to 90° apart off-resonance.
const PIEZO_FORCE_SCALE: f32 = 0.13;
/// Smoothing time constant (ms) for continuous mic controls (`angle`, `width`, `mix`, `gain`).
const CONTROL_SMOOTH_MS: f32 = 5.0;
/// Peak-tracker decay time constant (ms) for sample-rate-invariant silence detection.
const OUT_PEAK_DECAY_MS: f32 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub enum TransducerError {
    InvalidSampleRate(f32),
    InvalidMaxBlock(usize),
    Definition(DefinitionError),
}

/// Self-contained feed-forward biquad (TDF-II) with zero F00 dependency.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn highpass(hz: f64, q: f64, fs: f64) -> Self {
        let w = 2.0 * PI * (hz / fs).clamp(1e-4, 0.45);
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + c) * 0.5 / a0) as f32,
            b1: (-(1.0 + c) / a0) as f32,
            b2: ((1.0 + c) * 0.5 / a0) as f32,
            a1: (-2.0 * c / a0) as f32,
            a2: ((1.0 - alpha) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Band-pass with unit gain at `hz`.
    fn bandpass(hz: f64, q: f64, fs: f64) -> Self {
        let w = 2.0 * PI * (hz.abs() / fs).clamp(1e-4, 0.45);
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        Self {
            b0: (alpha / a0) as f32,
            b1: 0.0,
            b2: (-alpha / a0) as f32,
            a1: (-2.0 * c / a0) as f32,
            a2: ((1.0 - alpha) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn lowpass(hz: f64, q: f64, fs: f64) -> Self {
        let w = 2.0 * PI * (hz / fs).clamp(1e-4, 0.45);
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - c) * 0.5 / a0) as f32,
            b1: ((1.0 - c) / a0) as f32,
            b2: ((1.0 - c) * 0.5 / a0) as f32,
            a1: (-2.0 * c / a0) as f32,
            a2: ((1.0 - alpha) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn peak(hz: f64, gain_db: f64, q: f64, fs: f64) -> Self {
        let a = 10.0f64.powf(gain_db / 40.0);
        let w = 2.0 * PI * (hz / fs).clamp(1e-4, 0.45);
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha / a;
        Self {
            b0: ((1.0 + alpha * a) / a0) as f32,
            b1: (-2.0 * c / a0) as f32,
            b2: ((1.0 - alpha * a) / a0) as f32,
            a1: (-2.0 * c / a0) as f32,
            a2: ((1.0 - alpha / a) / a0) as f32,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        if y.abs() < crate::radiation::DENORMAL_FLOOR_F32
            && self.z1.abs() < crate::radiation::DENORMAL_FLOOR_F32
            && self.z2.abs() < crate::radiation::DENORMAL_FLOOR_F32
        {
            self.z1 = 0.0;
            self.z2 = 0.0;
            0.0
        } else {
            y
        }
    }

    #[inline]
    fn is_at_rest(&self) -> bool {
        self.z1 == 0.0 && self.z2 == 0.0
    }

    fn is_silent(&self) -> bool {
        self.z1.abs().max(self.z2.abs()) < TRANSDUCER_SILENCE_THRESHOLD
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// Deterministic woody percussive noise burst for `body_knock` (outside bridge feedback).
#[derive(Debug, Clone, Copy, Default)]
struct KnockNoiseBurst {
    rng: u32,
    amp: f32,
    env: f32,
    decay: f32,
    attack_left: u32,
    attack_len: u32,
    left: u32,
    hp: Biquad,
    lp: Biquad,
}

impl KnockNoiseBurst {
    fn trigger(&mut self, knock: &BodyKnock, fs_hz: f32) {
        let strength =
            if knock.strength.is_finite() { knock.strength.clamp(0.0, 1.0) } else { 0.0 };
        if strength <= 0.0 {
            return;
        }
        let bright =
            if knock.brightness.is_finite() { knock.brightness.clamp(0.0, 1.0) } else { 0.5 };
        // Mix seed deterministically so zero seed still produces non-zero xorshift state.
        let mut s = knock.seed.wrapping_mul(0x9E37_79B9) ^ 0xA5A5_5A5A;
        if s == 0 {
            s = 0x6D2B_79F5;
        }
        self.rng = s;
        // White noise power per Hz falls as 1 / fs. Keep the energy in the
        // fixed-Hz passband consistent with the original 48 kHz burst.
        self.amp = 0.28 * strength * (fs_hz / 48_000.0).sqrt();
        self.env = 1.0;
        let decay_ms = 14.0 + (1.0 - bright) * 14.0;
        self.decay = (-1.0 / (decay_ms * 0.001 * fs_hz)).exp();
        self.attack_len = ((0.4 * 0.001 * fs_hz).round() as u32).max(1);
        self.attack_left = self.attack_len;
        self.left = ((decay_ms * 6.0 * 0.001 * fs_hz).round() as u32).max(1);
        let lp_hz = 1600.0 + f64::from(bright) * 2800.0;
        self.hp = Biquad::highpass(320.0, 0.707, f64::from(fs_hz));
        self.lp = Biquad::lowpass(lp_hz, 0.9, f64::from(fs_hz));
    }

    #[inline]
    fn tick(&mut self) -> f32 {
        if self.left == 0 {
            return 0.0;
        }
        self.left -= 1;
        // Xorshift32 -> uniform [-1, 1].
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        let white = (x as i32) as f32 / (i32::MAX as f32);
        let att = if self.attack_left > 0 {
            self.attack_left -= 1;
            1.0 - (self.attack_left as f32 / self.attack_len as f32)
        } else {
            1.0
        };
        let shaped = self.lp.process(self.hp.process(white));
        let out = flush_denormal_f32(shaped * self.amp * att * self.env);
        self.env = flush_denormal_f32(self.env * self.decay);
        out
    }

    fn is_active(&self) -> bool {
        self.left > 0
    }

    fn reset(&mut self) {
        self.left = 0;
        self.env = 0.0;
        self.hp.reset();
        self.lp.reset();
    }
}

/// Read-only acoustic microphone radiation and piezo transducer stage.
#[derive(Debug, Clone)]
pub struct AcousticTransducers {
    fs_hz: f32,
    tight_timing: bool,
    modes: [BodyMode; MAX_BODY_MODES],
    mode_count: usize,
    hf_gain: f32,
    hf_hp: Biquad,
    hf_lp: Biquad,
    /// Radiation between neighbouring body modes. A sum of a few modes leaves deep valleys
    /// between like-signed neighbours, where a real plate has many more modes; one band-pass
    /// at each midpoint stands in for them. They radiate only: nothing feeds back to the
    /// bridge, so the strings and the passive body are unchanged.
    radiation: [Biquad; MAX_BODY_MODES],
    radiation_gain: [f32; MAX_BODY_MODES],
    radiation_count: usize,
    radiation_pair: [[usize; 2]; MAX_BODY_MODES],
    piezo_hp: Biquad,
    piezo_presence: Biquad,
    piezo_top: Biquad,
    piezo_trim: f32,
    delay_sched: DualTapSchedule,
    mic_l_delay: TapDelayChannel,
    mic_r_delay: TapDelayChannel,
    piezo_align_delay: TapDelayChannel,
    knock: KnockNoiseBurst,
    smooth_alpha: f32,
    peak_decay: f32,
    angle_cur: f32,
    width_cur: f32,
    piezo_mix_cur: f32,
    gain_cur: f32,
    dist_gain_cur: f32,
    initialized_controls: bool,
    out_peak: f32,
}

impl Transducers for AcousticTransducers {
    type Error = TransducerError;

    fn prepare(def: &AcousticDef, rate_hz: f32, max_block: usize) -> Result<Self, Self::Error> {
        if !rate_hz.is_finite() || !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate_hz) {
            return Err(TransducerError::InvalidSampleRate(rate_hz));
        }
        if max_block == 0 {
            return Err(TransducerError::InvalidMaxBlock(max_block));
        }
        def.validate(440.0).map_err(TransducerError::Definition)?;

        let mut modes = [BodyMode {
            frequency_hz: 200.0,
            q: 20.0,
            effective_mass_kg: 0.1,
            radiation_monopole: 0.0,
            radiation_dipole: 0.0,
            radiation_axis_deg: 0.0,
        }; MAX_BODY_MODES];
        let mode_count = def.modes.len().min(MAX_BODY_MODES);
        modes[..mode_count].copy_from_slice(&def.modes[..mode_count]);

        let fs = f64::from(rate_hz);
        let delay_len = max_distance_delay_len(rate_hz);
        let init_delay = if def.tight_timing { 0.0 } else { flight_time_samples(0.35, rate_hz) };

        // One radiation filter at the midpoint of each pair of neighbouring modes, 200 Hz to
        // 1.5 kHz. Its gain is the peak mobility of a mode there with the heavier neighbour's
        // mass; `process` scales it by the neighbours' own radiation weights.
        let mut radiation = [Biquad::lowpass(1000., 0.707, fs); MAX_BODY_MODES];
        let mut radiation_gain = [0.; MAX_BODY_MODES];
        let mut radiation_count = 0;
        let mut radiation_pair = [[0; 2]; MAX_BODY_MODES];
        let mut order: [usize; MAX_BODY_MODES] = std::array::from_fn(|i| i);
        order[..mode_count]
            .sort_unstable_by(|&a, &b| modes[a].frequency_hz.total_cmp(&modes[b].frequency_hz));
        for indices in order[..mode_count].windows(2) {
            let pair = [indices[0], indices[1]].map(|i| modes[i].frequency_hz);
            let hz = (pair[0] + pair[1]) * 0.5;
            if !(200.0..=1500.0).contains(&hz) {
                continue;
            }
            let q = 5.0;
            // Reduce the extra radiation if the gap is narrower than one filter bandwidth.
            let fraction = ((pair[1] - pair[0]) * q / hz).clamp(0., 1.);
            if fraction == 0.0 {
                continue;
            }
            radiation[radiation_count] = Biquad::bandpass(hz, q, fs);
            // Bound the extra force-to-velocity response by the less mobile neighbour.
            let mass_kg = modes[indices[0]]
                .effective_mass_kg
                .max(modes[indices[1]].effective_mass_kg)
                .max(1.0e-6);
            radiation_gain[radiation_count] =
                (f64::from(BODY_MIC_SCALE) * q * fraction / (mass_kg * 2. * PI * hz)) as f32;
            radiation_pair[radiation_count] = [indices[0], indices[1]];
            radiation_count += 1;
        }
        Ok(Self {
            fs_hz: rate_hz,
            tight_timing: def.tight_timing,
            modes,
            mode_count,
            hf_gain: def.hf_radiation_gain,
            hf_hp: Biquad::highpass(f64::from(def.hf_radiation_corner_hz), 0.707, fs),
            hf_lp: Biquad::lowpass(11_000.0, 0.707, fs),
            radiation,
            radiation_gain,
            radiation_count,
            radiation_pair,
            piezo_hp: Biquad::highpass(70.0, 0.707, fs),
            piezo_presence: Biquad::peak(2_800.0, 3.0, 1.2, fs),
            piezo_top: Biquad::lowpass(11_000.0, 0.707, fs),
            piezo_trim: 10.0f32.powf(def.piezo_trim_db.clamp(-24.0, 24.0) / 20.0),
            delay_sched: DualTapSchedule::new(init_delay, rate_hz, delay_len),
            mic_l_delay: TapDelayChannel::new(delay_len, rate_hz),
            mic_r_delay: TapDelayChannel::new(delay_len, rate_hz),
            piezo_align_delay: TapDelayChannel::new(delay_len, rate_hz),
            knock: KnockNoiseBurst::default(),
            smooth_alpha: (-1.0 / (CONTROL_SMOOTH_MS * 0.001 * rate_hz)).exp(),
            peak_decay: (-1.0 / (OUT_PEAK_DECAY_MS * 0.001 * rate_hz)).exp(),
            angle_cur: 20.0,
            width_cur: 0.4,
            piezo_mix_cur: 0.0,
            gain_cur: 10.0f32.powf(-6.0 / 20.0),
            dist_gain_cur: 1.0,
            initialized_controls: false,
            out_peak: 0.0,
        })
    }

    fn process(
        &mut self,
        port: &[BridgePortOutput],
        controls: &MicControls,
        mut out: OutputBuses<'_>,
    ) {
        let Some(frames) = out.checked_len() else {
            return;
        };
        let n = frames.min(port.len());
        if n == 0 {
            return;
        }

        let target_angle = if controls.mic_angle_deg.is_finite() {
            controls.mic_angle_deg.clamp(-90.0, 90.0)
        } else {
            self.angle_cur
        };
        let target_width = if controls.width.is_finite() {
            controls.width.clamp(0.0, 1.0)
        } else {
            self.width_cur
        };
        let target_mix = if controls.piezo_mix.is_finite() {
            controls.piezo_mix.clamp(0.0, 1.0)
        } else {
            self.piezo_mix_cur
        };
        let target_gain = if controls.gain_db.is_finite() {
            10.0f32.powf(controls.gain_db.clamp(-60.0, 6.0) / 20.0)
        } else {
            self.gain_cur
        };
        let target_dist_gain = distance_gain(controls.mic_distance_m);
        let target_delay = if self.tight_timing {
            0.0
        } else {
            flight_time_samples(controls.mic_distance_m, self.fs_hz)
        };

        if !self.initialized_controls {
            self.angle_cur = target_angle;
            self.width_cur = target_width;
            self.piezo_mix_cur = target_mix;
            self.gain_cur = target_gain;
            self.dist_gain_cur = target_dist_gain;
            self.delay_sched.snap(target_delay);
            self.initialized_controls = true;
        } else {
            self.delay_sched.set_target(target_delay);
        }

        // Exact-zero idle fast path: when all internal states are exact zero, controls have
        // converged, and the entire input block is exact zero, zero the outputs directly.
        if self.out_peak == 0.0
            && !self.knock.is_active()
            && !self.delay_sched.is_fading()
            && self.angle_cur == target_angle
            && self.width_cur == target_width
            && self.piezo_mix_cur == target_mix
            && self.gain_cur == target_gain
            && self.dist_gain_cur == target_dist_gain
            && self.hf_hp.is_at_rest()
            && self.hf_lp.is_at_rest()
            && self.radiation[..self.radiation_count].iter().all(|q| q.is_at_rest())
            && self.piezo_hp.is_at_rest()
            && self.piezo_presence.is_at_rest()
            && self.piezo_top.is_at_rest()
            && self.mic_l_delay.is_at_rest()
            && self.mic_r_delay.is_at_rest()
            && self.piezo_align_delay.is_at_rest()
            && port.iter().take(n).all(|s| {
                let active = usize::from(s.active_modes).min(self.mode_count);
                s.saddle_force_n == 0.0 && s.mode_velocities_mps[..active].iter().all(|&v| v == 0.0)
            })
        {
            match &mut out.main {
                Main::Mono(m) => m[..n].fill(0.0),
                Main::Stereo(l, r) => {
                    l[..n].fill(0.0);
                    r[..n].fill(0.0);
                }
            }
            if let Some((ml, mr)) = &mut out.mic {
                ml[..n].fill(0.0);
                mr[..n].fill(0.0);
            }
            if let Some(p) = &mut out.piezo {
                p[..n].fill(0.0);
            }
            return;
        }

        let a = self.smooth_alpha;
        let b = 1.0 - a;

        for (i, sample) in port.iter().take(n).enumerate() {
            self.angle_cur = a * self.angle_cur + b * target_angle;
            self.width_cur = a * self.width_cur + b * target_width;
            self.piezo_mix_cur = a * self.piezo_mix_cur + b * target_mix;
            self.gain_cur = a * self.gain_cur + b * target_gain;
            self.dist_gain_cur = a * self.dist_gain_cur + b * target_dist_gain;

            let force = if sample.saddle_force_n.is_finite() { sample.saddle_force_n } else { 0.0 };
            let active = usize::from(sample.active_modes).min(self.mode_count);
            let mut mid = 0.0f32;
            let mut side = 0.0f32;
            let mut weights = [(0., 0.); MAX_BODY_MODES];
            for (k, weight) in weights.iter_mut().enumerate().take(active) {
                *weight = self.modes[k].radiation_weights(self.angle_cur);
                let v = sample.mode_velocities_mps[k];
                if v.is_finite() {
                    let (wm, ws) = *weight;
                    mid += wm * v * BODY_MIC_SCALE;
                    side += ws * v * BODY_MIC_SCALE;
                }
            }

            if self.hf_gain > 0.0 {
                let hf = self.hf_lp.process(self.hf_hp.process(force * HF_FORCE_SCALE));
                mid += hf * self.hf_gain;
            }
            for k in 0..self.radiation_count {
                let [i, j] = self.radiation_pair[k];
                if i < active && j < active {
                    // Only like-signed neighbours can cancel between their resonances.
                    // Follow the weaker projection independently for mid and side.
                    let shared = |a: f32, b: f32| a.min(b).max(0.) + a.max(b).min(0.);
                    let v = self.radiation_gain[k] * self.radiation[k].process(force);
                    mid += shared(weights[i].0, weights[j].0) * v;
                    side += shared(weights[i].1, weights[j].1) * v;
                } else {
                    self.radiation[k].reset();
                }
            }
            mid += self.knock.tick();

            let (raw_l, raw_r) = decode_ms_fixed_mid(mid, side, self.width_cur);
            let dry_mic_l = raw_l * self.dist_gain_cur;
            let dry_mic_r = raw_r * self.dist_gain_cur;

            // Raw piezo signal (immediate on the Piezo aux stem).
            let p_raw = force * PIEZO_FORCE_SCALE * self.piezo_trim;
            let piezo_immediate =
                self.piezo_top.process(self.piezo_presence.process(self.piezo_hp.process(p_raw)));

            // Shared 20 ms dual-tap delay schedule keeps stereo mics and Main's aligned piezo
            // sample-locked during distance movement (or zero-delay in tight_timing mode).
            let (d_a, d_b, blend) = self.delay_sched.step();
            let mic_l = self.mic_l_delay.process(dry_mic_l, d_a, d_b, blend);
            let mic_r = self.mic_r_delay.process(dry_mic_r, d_a, d_b, blend);
            let piezo_aligned = self.piezo_align_delay.process(piezo_immediate, d_a, d_b, blend);

            let mix = self.piezo_mix_cur;
            let (w_piezo, w_mic) = (mix * FRAC_PI_2).sin_cos();
            let g = self.gain_cur;
            let mut main_l = (w_mic * mic_l + w_piezo * piezo_aligned) * g;
            let mut main_r = (w_mic * mic_r + w_piezo * piezo_aligned) * g;
            let quiet_out = self.out_peak < 1.0e-18;
            if quiet_out {
                main_l = flush_denormal_f32(main_l);
                main_r = flush_denormal_f32(main_r);
            }

            match &mut out.main {
                Main::Mono(m) => {
                    let mono = 0.5 * (main_l + main_r);
                    m[i] = if quiet_out { flush_denormal_f32(mono) } else { mono };
                }
                Main::Stereo(l, r) => {
                    l[i] = main_l;
                    r[i] = main_r;
                }
            }
            if let Some((ml, mr)) = &mut out.mic {
                ml[i] = mic_l;
                mr[i] = mic_r;
            }
            if let Some(p) = &mut out.piezo {
                p[i] = piezo_immediate;
            }

            let next_peak = (self.out_peak * self.peak_decay)
                .max(main_l.abs())
                .max(main_r.abs())
                .max(mic_l.abs())
                .max(mic_r.abs())
                .max(piezo_immediate.abs());
            self.out_peak = if quiet_out { flush_denormal_f32(next_peak) } else { next_peak };
        }
    }

    fn knock_noise(&mut self, knock: &BodyKnock) {
        self.knock.trigger(knock, self.fs_hz);
    }

    /// True once knock noise, active distance crossfades, delay lines, filter states, and all
    /// output buses have settled below [`TRANSDUCER_SILENCE_THRESHOLD`] (`1e-6`, `-120 dBFS`).
    fn is_silent(&self) -> bool {
        !self.knock.is_active()
            && !self.delay_sched.is_fading()
            && self.out_peak < TRANSDUCER_SILENCE_THRESHOLD
            && self.mic_l_delay.is_silent()
            && self.mic_r_delay.is_silent()
            && self.piezo_align_delay.is_silent()
            && self.hf_hp.is_silent()
            && self.hf_lp.is_silent()
            && self.radiation[..self.radiation_count].iter().all(|q| q.is_silent())
            && self.piezo_hp.is_silent()
            && self.piezo_presence.is_silent()
            && self.piezo_top.is_silent()
    }

    fn reset(&mut self) {
        self.hf_hp.reset();
        self.hf_lp.reset();
        for q in &mut self.radiation {
            q.reset();
        }
        self.piezo_hp.reset();
        self.piezo_presence.reset();
        self.piezo_top.reset();
        self.mic_l_delay.reset();
        self.mic_r_delay.reset();
        self.piezo_align_delay.reset();
        self.knock.reset();
        self.out_peak = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wingfret_acoustic_def::{CourseDef, MemberDef};

    fn test_def(tight_timing: bool) -> AcousticDef {
        let m = MemberDef {
            open_midi: 40,
            scale_length_m: 0.648,
            linear_density_kg_per_m: 0.00975886,
            diameter_m: 0.0013462,
            wound: true,
            detune_cents: 0.0,
            t60_low_s: 13.4,
            t60_high_s: 0.55,
            loss_corner_hz: 5000.0,
            inharmonicity: 6.0e-5,
            intonation_cents: 0.0,
            pluck_offset_m: 0.0,
        };
        let modes = vec![
            BodyMode {
                frequency_hz: 102.0,
                q: 14.0,
                effective_mass_kg: 0.25,
                radiation_monopole: 0.85,
                radiation_dipole: 0.05,
                radiation_axis_deg: 0.0,
            },
            BodyMode {
                frequency_hz: 193.0,
                q: 24.0,
                effective_mass_kg: 0.14,
                radiation_monopole: 0.70,
                radiation_dipole: 0.35,
                radiation_axis_deg: 90.0,
            },
        ];
        AcousticDef {
            tight_timing,
            velocity_exponent: 1.0,
            velocity_hardness: 0.0,
            velocity_contact_octaves: 0.0,
            excitation_impedance_ref_kg_per_s: 0.0,
            excitation_length_exponent: 0.0,
            piezo_trim_db: 0.0,
            hf_radiation_gain: 0.3,
            hf_radiation_corner_hz: 2000.0,
            courses: vec![CourseDef {
                members: [0, 0],
                count: 1,
                primary_member: 0,
                first_fret: 0,
                last_fret: 20,
            }],
            members: vec![m],
            modes,
        }
    }

    fn default_controls() -> MicControls {
        MicControls {
            mic_distance_m: 0.35,
            mic_angle_deg: 20.0,
            width: 0.4,
            piezo_mix: 0.0,
            gain_db: 0.0,
        }
    }

    #[test]
    fn radiation_requires_active_body_and_clears_on_reset() {
        let mut def = test_def(true);
        def.hf_radiation_gain = 0.;
        def.modes[1].frequency_hz = 420.;
        let mut tr = AcousticTransducers::prepare(&def, 48000., 128).unwrap();
        let probe = |t: &mut AcousticTransducers, active, force| {
            let mut input = [BridgePortOutput::default(); 128];
            for v in &mut input {
                v.active_modes = active;
            }
            input[0].saddle_force_n = force;
            let mut out = [0.; 128];
            t.process(
                &input,
                &default_controls(),
                OutputBuses { main: Main::Mono(&mut out), mic: None, piezo: None },
            );
            out
        };
        assert_eq!(probe(&mut tr, 0, 1.), [0.; 128]);
        assert_eq!(probe(&mut tr, 2, 0.), [0.; 128]);
        assert!(probe(&mut tr, 2, 1.).iter().any(|s| s.abs() > 1e-6));
        // A neighbour dropping out clears its filter: nothing rings on when it returns.
        // The first block only lets the microphone delay run out.
        let _ = probe(&mut tr, 1, 0.);
        assert_eq!(probe(&mut tr, 2, 0.), [0.; 128]);
        // Ring the filters again so the reset below has something to clear.
        assert!(probe(&mut tr, 2, 1.).iter().any(|s| s.abs() > 1e-6));
        tr.reset();
        assert_eq!(probe(&mut tr, 2, 0.), [0.; 128]);
        tr.reset();
        let partial = probe(&mut tr, 1, 1.);
        let response = |scale: [f32; 2]| {
            let mut scaled = def.clone();
            for (mode, gain) in scaled.modes.iter_mut().zip(scale) {
                mode.radiation_monopole *= gain;
                mode.radiation_dipole *= gain;
            }
            probe(&mut AcousticTransducers::prepare(&scaled, 48000., 128).unwrap(), 2, 1.)
        };
        let reference = response([1.; 2]);
        let mut heavy = def.clone();
        for mode in &mut heavy.modes {
            mode.effective_mass_kg *= 10.;
        }
        let mut heavy_tr = AcousticTransducers::prepare(&heavy, 48000., 128).unwrap();
        for (x, y) in reference.into_iter().zip(probe(&mut heavy_tr, 2, 1.)) {
            assert!((x * 0.1 - y).abs() < 1e-8);
        }

        assert_eq!(response([-1.; 2]), reference.map(|x| -x));
        assert_eq!(response([-1., 1.]), [0.; 128]);
        assert_eq!(response([1., 0.]), [0.; 128]);
        for (x, y) in reference.into_iter().zip(response([0.1; 2])) {
            assert!((x * 0.1 - y).abs() < 1e-8);
        }
        for mode in &mut def.modes {
            mode.radiation_monopole = 0.;
            mode.radiation_dipole = 0.;
        }
        let mut muted = AcousticTransducers::prepare(&def, 48000., 128).unwrap();
        let zero = probe(&mut muted, 2, 1.);
        assert!(partial.into_iter().chain(zero).all(|x| x == 0.));
        def.modes.clear();
        let mut empty = AcousticTransducers::prepare(&def, 48000., 128).unwrap();
        assert_eq!(probe(&mut empty, 2, 1.), [0.; 128]);
    }

    #[test]
    fn natural_vs_tight_arrival_and_immediate_piezo_stem() {
        let peak_idx = |xs: &[f32]| -> usize {
            xs.iter()
                .enumerate()
                .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                .map_or(0, |(i, _)| i)
        };
        assert_eq!(max_distance_delay_len(192_000.0), 2048);

        for &fs in &[44_100.0f32, 48_000.0, 192_000.0] {
            for &dist_m in &[0.35f32, 2.0] {
                let expected_natural = flight_time_samples(dist_m, fs);
                let len = (expected_natural.ceil() as usize + 128).max(256);
                let mut port = vec![BridgePortOutput::default(); len];
                port[0] = BridgePortOutput {
                    saddle_force_n: 1.0,
                    active_modes: 2,
                    mode_velocities_mps: [0.05, 0.05, 0.0, 0.0, 0.0, 0.0],
                };

                // Natural mode: Main & Mic delayed by dist / 343 s; Piezo aux immediate (~0).
                let mut tr = AcousticTransducers::prepare(&test_def(false), fs, len).unwrap();
                let (mut l, mut r, mut ml, mut mr, mut p) = (
                    vec![0.0; len],
                    vec![0.0; len],
                    vec![0.0; len],
                    vec![0.0; len],
                    vec![0.0; len],
                );
                let mut ctl = default_controls();
                ctl.mic_distance_m = dist_m;
                ctl.piezo_mix = 0.5;
                tr.process(
                    &port,
                    &ctl,
                    OutputBuses {
                        main: Main::Stereo(&mut l, &mut r),
                        mic: Some((&mut ml, &mut mr)),
                        piezo: Some(&mut p),
                    },
                );
                let mic_i = peak_idx(&ml);
                let main_i = peak_idx(&l);
                let piezo_i = peak_idx(&p);
                assert!(
                    (mic_i as f32 - expected_natural).abs() <= 1.0,
                    "fs={fs} dist={dist_m}: mic_i={mic_i} expected={expected_natural:.2}"
                );
                assert!(
                    (main_i as f32 - expected_natural).abs() <= 1.0,
                    "fs={fs} dist={dist_m}: main_i={main_i} expected={expected_natural:.2}"
                );
                let piezo_max_delay = ((0.000_05 * fs).ceil() as usize).max(2);
                assert!(
                    piezo_i <= piezo_max_delay,
                    "fs={fs} dist={dist_m}: raw piezo aux must stay immediate (<= 0.05 ms), got {piezo_i}"
                );

                // Tight mode: removes common flight time from both mic and Main.
                let mut tight = AcousticTransducers::prepare(&test_def(true), fs, len).unwrap();
                let (mut tl, mut tr_r, mut tml, mut tmr) =
                    (vec![0.0; len], vec![0.0; len], vec![0.0; len], vec![0.0; len]);
                tight.process(
                    &port,
                    &ctl,
                    OutputBuses {
                        main: Main::Stereo(&mut tl, &mut tr_r),
                        mic: Some((&mut tml, &mut tmr)),
                        piezo: None,
                    },
                );
                assert!(
                    peak_idx(&tml) <= piezo_max_delay,
                    "fs={fs} dist={dist_m}: tight mic should have no flight-time delay"
                );
                assert!(
                    peak_idx(&tl) <= piezo_max_delay,
                    "fs={fs} dist={dist_m}: tight main should have no flight-time delay"
                );
            }
        }
    }

    #[test]
    fn mono_sum_rms_is_invariant_across_width_0_0p5_1() {
        let fs = 48_000.0f32;
        let def = test_def(false);
        let mut port = vec![BridgePortOutput::default(); 2048];
        for (i, p) in port.iter_mut().enumerate() {
            let t = i as f32 / fs;
            p.active_modes = 2;
            p.saddle_force_n = 0.5 * (2.0 * std::f32::consts::PI * 193.0 * t).sin();
            p.mode_velocities_mps[0] = 0.04 * (2.0 * std::f32::consts::PI * 102.0 * t).sin();
            p.mode_velocities_mps[1] = 0.06 * (2.0 * std::f32::consts::PI * 193.0 * t).sin();
        }
        let rms_at = |width: f32| -> f64 {
            let mut tr = AcousticTransducers::prepare(&def, fs, 256).unwrap();
            let mut ctl = default_controls();
            ctl.width = width;
            let (mut l, mut r) = (vec![0.0; 2048], vec![0.0; 2048]);
            for off in (0..2048).step_by(256) {
                tr.process(
                    &port[off..off + 256],
                    &ctl,
                    OutputBuses {
                        main: Main::Stereo(&mut l[off..off + 256], &mut r[off..off + 256]),
                        mic: None,
                        piezo: None,
                    },
                );
            }
            let sum2: f64 = l
                .iter()
                .zip(&r)
                .skip(256)
                .map(|(&a, &b)| {
                    let m = 0.5 * f64::from(a + b);
                    m * m
                })
                .sum();
            (sum2 / (2048 - 256) as f64).sqrt()
        };
        let r0 = rms_at(0.0);
        assert!(r0 > 1e-4);
        for &w in &[0.0f32, 0.5, 1.0] {
            let rw = rms_at(w);
            let loss_db = -20.0 * (rw / r0).log10();
            assert!(loss_db.abs() < 0.01, "width={w}: mono loss {loss_db:+.4} dB");
        }
    }

    #[test]
    fn blend_at_0p35m_has_matched_polarity_without_cancellation_below_1khz() {
        let fs = 48_000.0f32;
        let def = test_def(false);
        // Synthetic in-phase low-frequency (< 1 kHz) body velocity and saddle force at 193 Hz & 440 Hz.
        let mut port = vec![BridgePortOutput::default(); 4096];
        for (i, p) in port.iter_mut().enumerate() {
            let t = i as f32 / fs;
            let s1 = (2.0 * std::f32::consts::PI * 193.0 * t).sin();
            let s2 = 0.6 * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
            let sig = s1 + s2;
            p.active_modes = 2;
            p.saddle_force_n = 0.8 * sig;
            p.mode_velocities_mps[0] = 0.02 * sig;
            p.mode_velocities_mps[1] = 0.03 * sig;
        }
        let run = |mix: f32| -> f64 {
            let mut tr = AcousticTransducers::prepare(&def, fs, 256).unwrap();
            let mut ctl = default_controls();
            ctl.piezo_mix = mix;
            ctl.width = 0.0;
            let mut mono = vec![0.0; 4096];
            for off in (0..4096).step_by(256) {
                tr.process(
                    &port[off..off + 256],
                    &ctl,
                    OutputBuses {
                        main: Main::Mono(&mut mono[off..off + 256]),
                        mic: None,
                        piezo: None,
                    },
                );
            }
            let sum2: f64 = mono.iter().skip(512).map(|&x| f64::from(x) * f64::from(x)).sum();
            (sum2 / (4096 - 512) as f64).sqrt()
        };
        let rms_mic = run(0.0);
        let rms_piezo = run(1.0);
        let rms_blend = run(0.5);
        let mean_end = 0.5 * (rms_mic + rms_piezo);
        let ratio_db = 20.0 * (rms_blend / mean_end).log10();
        assert!(
            ratio_db > -6.0,
            "50% blend cancelled vs endpoints: mic={rms_mic:.4} piezo={rms_piezo:.4} blend={rms_blend:.4} ({ratio_db:+.2} dB)"
        );
    }

    #[test]
    fn distance_sweep_0p10_to_2m_over_50ms_is_finite_and_click_free() {
        let fs = 48_000.0f32;
        let def = test_def(false);
        let mut tr = AcousticTransducers::prepare(&def, fs, 64).unwrap();
        let ramp_samples = (0.050 * fs) as usize;
        let total = ramp_samples + 2048;
        let mut prev = 0.0f32;
        let mut max_step = 0.0f32;
        let mut port = [BridgePortOutput::default(); 16];
        let (mut l, mut r) = ([0.0f32; 16], [0.0f32; 16]);
        for start in (0..total).step_by(16) {
            for k in 0..16 {
                let t = (start + k) as f32 / fs;
                let s = (2.0 * std::f32::consts::PI * 220.0 * t).sin();
                port[k] = BridgePortOutput {
                    saddle_force_n: 0.6 * s,
                    active_modes: 2,
                    mode_velocities_mps: [0.02 * s, 0.03 * s, 0.0, 0.0, 0.0, 0.0],
                };
            }
            let frac = (start as f32 / ramp_samples as f32).min(1.0);
            let mut ctl = default_controls();
            ctl.mic_distance_m = 0.10 + (2.0 - 0.10) * frac;
            ctl.piezo_mix = 0.5;
            tr.process(
                &port,
                &ctl,
                OutputBuses { main: Main::Stereo(&mut l, &mut r), mic: None, piezo: None },
            );
            for &x in l.iter().chain(&r) {
                assert!(x.is_finite());
            }
            for &x in &l {
                if start > 64 {
                    max_step = max_step.max((x - prev).abs());
                }
                prev = x;
            }
        }
        assert!(max_step < 0.08, "click during 0.10..2m sweep: max_step={max_step}");
    }

    #[test]
    fn knock_noise_energy_is_consistent_across_sample_rates() {
        // Integrate over seconds, not samples. Average independent bursts so the
        // comparison measures the filter passband rather than one random hit.
        fn energy(fs_hz: f32, brightness: f32) -> f64 {
            let mut sum = 0.0;
            for seed in 1..=32 {
                let mut burst = KnockNoiseBurst::default();
                burst.trigger(&BodyKnock { seed, strength: 1.0, brightness }, fs_hz);
                while burst.is_active() {
                    let sample = burst.tick();
                    assert!(sample.abs() < 1.0, "knock peak {sample} at {fs_hz} Hz");
                    sum += f64::from(sample).powi(2);
                }
            }
            sum / (32.0 * f64::from(fs_hz))
        }

        for brightness in [0.0, 0.5, 1.0] {
            let reference = energy(48_000.0, brightness);
            for fs_hz in [44_100.0, 96_000.0, 192_000.0] {
                let delta_db = 10.0 * (energy(fs_hz, brightness) / reference).log10();
                assert!(delta_db.abs() < 0.5, "{fs_hz} Hz, brightness {brightness}: {delta_db} dB");
            }
        }
    }

    #[test]
    fn knock_noise_and_processing_are_deterministic_and_partition_invariant() {
        let fs = 48_000.0f32;
        let def = test_def(false);
        let mut port = vec![BridgePortOutput::default(); 2048];
        for (i, p) in port.iter_mut().enumerate() {
            let t = i as f32 / fs;
            p.active_modes = 2;
            p.saddle_force_n = 0.4 * (2.0 * std::f32::consts::PI * 193.0 * t).sin();
            p.mode_velocities_mps[0] = 0.03 * (2.0 * std::f32::consts::PI * 102.0 * t).sin();
            p.mode_velocities_mps[1] = 0.04 * (2.0 * std::f32::consts::PI * 193.0 * t).sin();
        }
        let run = |spans: &[usize]| -> (Vec<f32>, Vec<f32>) {
            let mut tr = AcousticTransducers::prepare(&def, fs, 256).unwrap();
            tr.knock_noise(&BodyKnock { seed: 67, strength: 0.9, brightness: 0.6 });
            let (mut l, mut r) = (vec![0.0; 2048], vec![0.0; 2048]);
            let mut done = 0;
            let mut it = spans.iter().cycle();
            while done < 2048 {
                let n = (*it.next().unwrap()).min(2048 - done);
                let mut ctl = default_controls();
                ctl.piezo_mix = 0.35;
                tr.process(
                    &port[done..done + n],
                    &ctl,
                    OutputBuses {
                        main: Main::Stereo(&mut l[done..done + n], &mut r[done..done + n]),
                        mic: None,
                        piezo: None,
                    },
                );
                done += n;
            }
            (l, r)
        };
        let ref_out = run(&[1]);
        assert!(ref_out.0.iter().any(|&x| x.abs() > 1e-3));
        for spans in [&[32usize][..], &[128], &[7, 1, 60, 128, 3]] {
            assert_eq!(run(spans), ref_out, "partition mismatch on {spans:?}");
        }
    }

    #[test]
    fn real_bank_blend_at_0p35m_has_no_deep_cancellation_below_1khz() {
        use crate::AcousticBank;
        use wingfret_acoustic_def::{
            AcousticExcitation, AcousticExcitationKind, AcousticVoiceBank,
        };
        let fs = 48_000.0f32;
        let def = test_def(false);
        let mut bank = AcousticBank::prepare(&def, fs, 256).unwrap();
        bank.excite(
            0,
            &AcousticExcitation {
                position_m: 0.12,
                strength: 0.85,
                kind: AcousticExcitationKind::Pick { stiffness: 0.6 },
                contact_ms: 1.0,
                upstroke: false,
            },
        );
        let mut port = vec![BridgePortOutput::default(); 8192];
        for off in (0..8192).step_by(256) {
            bank.render_port(&mut port[off..off + 256]);
        }
        let rms_low = |mix: f32| -> f64 {
            let mut tr = AcousticTransducers::prepare(&def, fs, 256).unwrap();
            let mut ctl = default_controls();
            ctl.piezo_mix = mix;
            ctl.width = 0.0;
            let mut mono = vec![0.0; 8192];
            for off in (0..8192).step_by(256) {
                tr.process(
                    &port[off..off + 256],
                    &ctl,
                    OutputBuses {
                        main: Main::Mono(&mut mono[off..off + 256]),
                        mic: None,
                        piezo: None,
                    },
                );
            }
            // Lowpass below 1 kHz to measure occupied low-band energy.
            let mut lp = Biquad::lowpass(1000.0, 0.707, f64::from(fs));
            let sum2: f64 = mono
                .iter()
                .map(|&x| lp.process(x))
                .skip(256)
                .map(|y| f64::from(y) * f64::from(y))
                .sum();
            (sum2 / (8192 - 256) as f64).sqrt()
        };
        let r_mic = rms_low(0.0);
        let r_piezo = rms_low(1.0);
        let r_blend = rms_low(0.5);
        let mean_end = 0.5 * (r_mic + r_piezo);
        let ratio_db = 20.0 * (r_blend / mean_end).log10();
        eprintln!(
            "real bank 0.35m <1kHz: mic={r_mic:.4} piezo={r_piezo:.4} blend50={r_blend:.4} ({ratio_db:+.2} dB)"
        );
        assert!(
            ratio_db > -6.0,
            "real bank 50% blend cancelled > 6 dB below 1 kHz: {ratio_db:+.2} dB"
        );
    }

    #[test]
    fn automated_distance_and_angle_grid_is_partition_invariant() {
        for &fs in &[44_100.0f32, 48_000.0] {
            let def = test_def(false);
            let total = 3072usize;
            let mut port = vec![BridgePortOutput::default(); total];
            for (i, p) in port.iter_mut().enumerate() {
                let t = i as f32 / fs;
                p.active_modes = 2;
                p.saddle_force_n = 0.4 * (2.0 * std::f32::consts::PI * 193.0 * t).sin();
                p.mode_velocities_mps[0] = 0.02 * (2.0 * std::f32::consts::PI * 102.0 * t).sin();
                p.mode_velocities_mps[1] = 0.03 * (2.0 * std::f32::consts::PI * 193.0 * t).sin();
            }
            // Control snapshots quantized to the A0b 16-sample control grid: ramp distance up then
            // reverse mid-fade to also exercise pending-target coalescing and cancellation.
            let control_at_grid = |grid_idx: usize| -> MicControls {
                let ramp = (grid_idx as f32 / 120.0).clamp(0.0, 1.0);
                let dist = if grid_idx < 90 {
                    0.10 + (2.0 - 0.10) * ramp
                } else {
                    2.0 - 1.5 * ((grid_idx - 90) as f32 / 80.0).clamp(0.0, 1.0)
                };
                let angle = -60.0 + 120.0 * ramp;
                MicControls {
                    mic_distance_m: dist,
                    mic_angle_deg: angle,
                    width: 0.4,
                    piezo_mix: 0.5,
                    gain_db: -6.0,
                }
            };
            let run = |spans: &[usize]| -> [Vec<f32>; 5] {
                let mut tr = AcousticTransducers::prepare(&def, fs, 256).unwrap();
                let (mut l, mut r, mut ml, mut mr, mut p) = (
                    vec![0.0; total],
                    vec![0.0; total],
                    vec![0.0; total],
                    vec![0.0; total],
                    vec![0.0; total],
                );
                let mut done = 0usize;
                let mut it = spans.iter().cycle();
                while done < total {
                    let host_end = (done + *it.next().unwrap()).min(total);
                    while done < host_end {
                        let grid_idx = done / 16;
                        let next_grid = (grid_idx + 1) * 16;
                        let seg_end = host_end.min(next_grid);
                        let ctl = control_at_grid(grid_idx);
                        tr.process(
                            &port[done..seg_end],
                            &ctl,
                            OutputBuses {
                                main: Main::Stereo(&mut l[done..seg_end], &mut r[done..seg_end]),
                                mic: Some((&mut ml[done..seg_end], &mut mr[done..seg_end])),
                                piezo: Some(&mut p[done..seg_end]),
                            },
                        );
                        done = seg_end;
                    }
                }
                [l, r, ml, mr, p]
            };
            let ref_out = run(&[1]);
            for spans in [&[32usize][..], &[128], &[7, 1, 60, 128, 3]] {
                assert_eq!(
                    run(spans),
                    ref_out,
                    "fs={fs}: automated partition mismatch on {spans:?}"
                );
            }
        }
    }

    #[test]
    fn silence_accounts_for_delay_crossfade_and_settles_after_damp() {
        use crate::AcousticBank;
        use wingfret_acoustic_def::{
            AcousticExcitation, AcousticExcitationKind, AcousticVoiceBank,
        };
        // 1. Delay-line in-flight impulse at 192 kHz / 2.0 m (~1120 samples) keeps is_silent false.
        let fs_hi = 192_000.0f32;
        let mut tr_hi = AcousticTransducers::prepare(&test_def(false), fs_hi, 256).unwrap();
        let mut ctl_hi = default_controls();
        ctl_hi.mic_distance_m = 2.0;
        let mut port_hi = vec![BridgePortOutput::default(); 256];
        port_hi[0].saddle_force_n = 1.0e-4; // > 1e-6 piezo peak after 11 kHz LP at 192 kHz
        let (mut l, mut r) = (vec![0.0; 256], vec![0.0; 256]);
        tr_hi.process(
            &port_hi,
            &ctl_hi,
            OutputBuses { main: Main::Stereo(&mut l, &mut r), mic: None, piezo: None },
        );
        // After 512 samples (still inside the ~1120-sample delay line), must NOT report silent.
        let zero_hi = vec![BridgePortOutput::default(); 256];
        tr_hi.process(
            &zero_hi,
            &ctl_hi,
            OutputBuses { main: Main::Stereo(&mut l, &mut r), mic: None, piezo: None },
        );
        assert!(!tr_hi.is_silent(), "reported silent while impulse still in 2.0 m delay line");
        // After the 2.0 m delay line and peak tracker settle, is_silent returns true.
        for _ in 0..40 {
            tr_hi.process(
                &zero_hi,
                &ctl_hi,
                OutputBuses { main: Main::Stereo(&mut l, &mut r), mic: None, piezo: None },
            );
        }
        assert!(tr_hi.is_silent(), "did not settle back to silent after 2.0 m delay line flushed");

        // Trigger a distance crossfade on silence and verify is_silent stays false during the 20 ms fade.
        let mut tr_fade = AcousticTransducers::prepare(&test_def(false), 48_000.0, 128).unwrap();
        let zero = vec![BridgePortOutput::default(); 128];
        let (mut fl, mut fr) = (vec![0.0; 128], vec![0.0; 128]);
        let mut ctl_a = default_controls();
        tr_fade.process(
            &zero,
            &ctl_a,
            OutputBuses { main: Main::Stereo(&mut fl, &mut fr), mic: None, piezo: None },
        );
        assert!(tr_fade.is_silent());
        ctl_a.mic_distance_m = 1.5;
        tr_fade.process(
            &zero,
            &ctl_a,
            OutputBuses { main: Main::Stereo(&mut fl, &mut fr), mic: None, piezo: None },
        );
        assert!(!tr_fade.is_silent(), "reported silent while distance crossfade is active");
        for _ in 0..10 {
            tr_fade.process(
                &zero,
                &ctl_a,
                OutputBuses { main: Main::Stereo(&mut fl, &mut fr), mic: None, piezo: None },
            );
        }
        assert!(tr_fade.is_silent(), "did not return to silent after 20 ms crossfade completed");

        // 2. Real bank + transducers settle cleanly within 1 s after full damp.
        let fs = 48_000.0f32;
        let def = test_def(false);
        let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
        let mut tr = AcousticTransducers::prepare(&def, fs, 128).unwrap();
        let ctl = default_controls();
        bank.excite(
            0,
            &AcousticExcitation {
                position_m: 0.12,
                strength: 1.0,
                kind: AcousticExcitationKind::Pick { stiffness: 0.5 },
                contact_ms: 1.0,
                upstroke: false,
            },
        );
        let mut port = [BridgePortOutput::default(); 128];
        for _ in 0..40 {
            bank.render_port(&mut port);
            tr.process(
                &port,
                &ctl,
                OutputBuses { main: Main::Stereo(&mut fl, &mut fr), mic: None, piezo: None },
            );
        }
        assert!(!bank.is_silent() && !tr.is_silent());
        bank.set_damping(0, 1.0);
        // 1.0 s = 375 blocks of 128 samples at 48 kHz.
        for _ in 0..375 {
            bank.render_port(&mut port);
            tr.process(
                &port,
                &ctl,
                OutputBuses { main: Main::Stereo(&mut fl, &mut fr), mic: None, piezo: None },
            );
        }
        assert!(bank.is_silent(), "bank did not reach silence within 1 s after full damp");
        assert!(tr.is_silent(), "transducers did not reach silence within 1 s after full damp");
    }

    #[test]
    fn hf_radiation_path_modifies_output_without_affecting_bank_decay() {
        use crate::AcousticBank;
        use wingfret_acoustic_def::{
            AcousticExcitation, AcousticExcitationKind, AcousticVoiceBank,
        };
        let fs = 48_000.0f32;
        let mut def_off = test_def(false);
        def_off.hf_radiation_gain = 0.0;
        let mut def_on = test_def(false);
        def_on.hf_radiation_gain = 0.25;

        let run = |def: &AcousticDef| -> (Vec<BridgePortOutput>, Vec<f32>) {
            let mut bank = AcousticBank::prepare(def, fs, 128).unwrap();
            let mut tr = AcousticTransducers::prepare(def, fs, 128).unwrap();
            bank.excite(
                0,
                &AcousticExcitation {
                    position_m: 0.12,
                    strength: 0.9,
                    kind: AcousticExcitationKind::Pick { stiffness: 0.7 },
                    contact_ms: 1.0,
                    upstroke: false,
                },
            );
            let mut ctl = default_controls();
            ctl.piezo_mix = 0.0;
            let mut port = vec![BridgePortOutput::default(); 4096];
            let mut out = vec![0.0f32; 4096];
            for off in (0..4096).step_by(128) {
                bank.render_port(&mut port[off..off + 128]);
                tr.process(
                    &port[off..off + 128],
                    &ctl,
                    OutputBuses {
                        main: Main::Mono(&mut out[off..off + 128]),
                        mic: None,
                        piezo: None,
                    },
                );
            }
            (port, out)
        };
        let (port_off, out_off) = run(&def_off);
        let (port_on, out_on) = run(&def_on);
        // Feed-forward HF path must never alter bank state or string decay.
        assert_eq!(port_off, port_on, "HF radiation path altered bridge port output");
        let diff_rms =
            (out_on.iter().zip(&out_off).map(|(&a, &b)| f64::from(a - b).powi(2)).sum::<f64>()
                / out_on.len() as f64)
                .sqrt();
        assert!(
            diff_rms > 1e-4,
            "hf_radiation_gain=0.25 had negligible effect: diff_rms={diff_rms}"
        );
    }

    #[test]
    fn calibration_headroom_and_stem_match_on_steel6_and_steel12() {
        use crate::AcousticBank;
        use wingfret_acoustic_def::{
            AcousticExcitation, AcousticExcitationKind, AcousticVoiceBank,
        };
        let fs = 48_000.0f32;
        let dreadnought_modes = || -> Vec<BodyMode> {
            // Synthetic 6-mode dreadnought body (~0.05 peak relative admittance on steel6)
            // with realistic high-mode mobility rolloff.
            [
                (100.0, 0.045, 30.0),
                (195.0, 0.080, 24.0),
                (380.0, 0.022, 35.0),
                (520.0, 0.009, 36.0),
                (600.0, 0.010, 40.0),
                (750.0, 0.007, 38.0),
            ]
            .map(|(f, y, q): (f64, f64, f64)| BodyMode {
                frequency_hz: f,
                q,
                effective_mass_kg: q / (2.0 * PI * f * y),
                radiation_monopole: 0.7,
                radiation_dipole: 0.3,
                radiation_axis_deg: 90.0,
            })
            .to_vec()
        };
        // Mirrors `wingfret_acoustic_models::steel6()` excitation scaling; `steel12`
        // and the unscaled headroom check below cover `(0.0, 0.0)` inputs.
        let steel6 = AcousticDef {
            velocity_exponent: 1.0,
            velocity_hardness: 0.0,
            velocity_contact_octaves: 0.0,
            excitation_impedance_ref_kg_per_s: 0.55,
            excitation_length_exponent: 0.5,
            // Stem-RMS-matched piezo trim on this synthetic fixture (`mic_rms - piezo_rms`).
            piezo_trim_db: -0.68,
            tight_timing: false,
            hf_radiation_gain: 0.25,
            hf_radiation_corner_hz: 2000.0,
            courses: (0..6)
                .map(|i| CourseDef {
                    members: [i, 0],
                    count: 1,
                    primary_member: 0,
                    first_fret: 0,
                    last_fret: 20,
                })
                .collect(),
            members: [
                (40, 0.00975886, 0.0013462, true, 13.4, 0.55, 5000.0, 6.0e-5),
                (45, 0.00635213, 0.0010668, true, 13.4, 0.55, 5000.0, 6.0e-5),
                (50, 0.0036878, 0.0008128, true, 28.8, 0.55, 5000.0, 5.0e-5),
                (55, 0.00207808, 0.0006096, true, 22.0, 0.55, 5000.0, 4.0e-5),
                (59, 0.00101537, 0.0004064, false, 22.4, 3.0, 1200.0, 6.7e-5),
                (64, 0.000571149, 0.0003048, false, 19.2, 3.0, 1200.0, 2.84e-5),
            ]
            .map(|(midi, mu, dia, wound, t_lo, t_hi, corner, b)| MemberDef {
                open_midi: midi,
                scale_length_m: 0.648,
                linear_density_kg_per_m: mu,
                diameter_m: dia,
                wound,
                detune_cents: 0.0,
                t60_low_s: t_lo,
                t60_high_s: t_hi,
                loss_corner_hz: corner,
                inharmonicity: b,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            })
            .to_vec(),
            modes: dreadnought_modes(),
        };
        let steel12 = AcousticDef {
            velocity_exponent: 1.0,
            velocity_hardness: 0.0,
            velocity_contact_octaves: 0.0,
            excitation_impedance_ref_kg_per_s: 0.0,
            excitation_length_exponent: 0.0,
            piezo_trim_db: 0.0,
            tight_timing: false,
            hf_radiation_gain: 0.25,
            hf_radiation_corner_hz: 2000.0,
            courses: vec![
                CourseDef {
                    members: [0, 1],
                    count: 2,
                    primary_member: 1,
                    first_fret: 0,
                    last_fret: 20,
                },
                CourseDef {
                    members: [2, 3],
                    count: 2,
                    primary_member: 1,
                    first_fret: 0,
                    last_fret: 20,
                },
                CourseDef {
                    members: [4, 5],
                    count: 2,
                    primary_member: 1,
                    first_fret: 0,
                    last_fret: 20,
                },
                CourseDef {
                    members: [6, 7],
                    count: 2,
                    primary_member: 1,
                    first_fret: 0,
                    last_fret: 20,
                },
                CourseDef {
                    members: [8, 9],
                    count: 2,
                    primary_member: 0,
                    first_fret: 0,
                    last_fret: 20,
                },
                CourseDef {
                    members: [10, 11],
                    count: 2,
                    primary_member: 0,
                    first_fret: 0,
                    last_fret: 20,
                },
            ],
            members: [
                (52, 0.00263205, 0.0006858, true, 22.0, 0.55, 5000.0, 4.0e-5),
                (40, 0.00778643, 0.0011938, true, 13.4, 0.55, 5000.0, 6.0e-5),
                (57, 0.00128508, 0.0004572, false, 22.4, 3.0, 1200.0, 1.11e-4),
                (45, 0.00541322, 0.0009906, true, 28.8, 0.55, 5000.0, 5.0e-5),
                (62, 0.000571128, 0.0003048, false, 19.2, 3.0, 1200.0, 3.73e-5),
                (50, 0.00329043, 0.000762, true, 22.0, 0.55, 5000.0, 4.0e-5),
                (67, 0.000253865, 0.0002032, false, 15.6, 3.0, 1200.0, 1.87e-5),
                (55, 0.00192914, 0.0005842, true, 22.0, 0.55, 5000.0, 4.0e-5),
                (59, 0.000777414, 0.0003556, false, 19.2, 3.0, 1200.0, 7.18e-5),
                (59, 0.000777414, 0.0003556, false, 19.2, 3.0, 1200.0, 7.18e-5),
                (64, 0.000396669, 0.000254, false, 15.6, 3.0, 1200.0, 4.14e-5),
                (64, 0.000396669, 0.000254, false, 15.6, 3.0, 1200.0, 4.14e-5),
            ]
            .map(|(midi, mu, dia, wound, t_lo, t_hi, corner, b)| MemberDef {
                open_midi: midi,
                scale_length_m: 0.635,
                linear_density_kg_per_m: mu,
                diameter_m: dia,
                wound,
                detune_cents: 0.0,
                t60_low_s: t_lo,
                t60_high_s: t_hi,
                loss_corner_hz: corner,
                inharmonicity: b,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            })
            .to_vec(),
            modes: dreadnought_modes(),
        };

        let render_port =
            |def: &AcousticDef, strokes: usize, dur: usize| -> Vec<BridgePortOutput> {
                let mut bank = AcousticBank::prepare(def, fs, 128).unwrap();
                let offsets = [0usize, 230, 461, 691, 922, 1152];
                let mut events: Vec<(usize, u8, bool)> = Vec::new();
                for s in 0..strokes {
                    let base = s * 12_000;
                    for (ci, c) in def.courses.iter().enumerate() {
                        let ct = base + offsets[ci];
                        for k in 0..usize::from(c.count) {
                            let t = ct + k * 96;
                            if t < dur {
                                events.push((t, c.members[k], s > 0));
                            }
                        }
                    }
                }
                events.sort_by_key(|&(t, m, _)| (t, m));
                let exc = AcousticExcitation {
                    position_m: 0.12,
                    strength: 1.0,
                    kind: AcousticExcitationKind::Pick { stiffness: 0.45 },
                    contact_ms: 1.0,
                    upstroke: false,
                };
                let mut out = vec![BridgePortOutput::default(); dur];
                let mut ev_i = 0usize;
                let mut t = 0usize;
                while t < dur {
                    while ev_i < events.len() && events[ev_i].0 == t {
                        let (_, m, is_retake) = events[ev_i];
                        if is_retake {
                            bank.retake(m, 8.0);
                        }
                        bank.excite(m, &exc);
                        ev_i += 1;
                    }
                    let next = if ev_i < events.len() {
                        events[ev_i].0.min(t + 128).min(dur)
                    } else {
                        (t + 128).min(dur)
                    };
                    if next > t {
                        bank.render_port(&mut out[t..next]);
                        t = next;
                    }
                }
                out
            };
        let db = |x: f64| 20.0 * x.max(1e-12).log10();

        for (name, def) in [("steel6", &steel6), ("steel12", &steel12)] {
            // Single full-velocity strum (1.5 s window, RMS over first 1.0 s).
            let single_port = render_port(def, 1, 72_000);
            let mut mix_rms = [0.0f64; 3];
            let mut mono_rms = [0.0f64; 3];
            for (mi, &mix) in [0.0f32, 0.5, 1.0].iter().enumerate() {
                let mut tr = AcousticTransducers::prepare(def, fs, 128).unwrap();
                let ctl = MicControls {
                    mic_distance_m: 0.35,
                    mic_angle_deg: 20.0,
                    width: 0.4,
                    piezo_mix: mix,
                    gain_db: -6.0,
                };
                let dur = single_port.len();
                let (mut l, mut r, mut ml, mut mr, mut p) = (
                    vec![0.0; dur],
                    vec![0.0; dur],
                    vec![0.0; dur],
                    vec![0.0; dur],
                    vec![0.0; dur],
                );
                for off in (0..dur).step_by(128) {
                    let end = (off + 128).min(dur);
                    tr.process(
                        &single_port[off..end],
                        &ctl,
                        OutputBuses {
                            main: Main::Stereo(&mut l[off..end], &mut r[off..end]),
                            mic: Some((&mut ml[off..end], &mut mr[off..end])),
                            piezo: Some(&mut p[off..end]),
                        },
                    );
                }
                let main_pk = l.iter().chain(&r).fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
                let mic_pk = ml.iter().chain(&mr).fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
                let piezo_pk = p.iter().fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
                let n1 = 48_000usize;
                let stereo_rms = (l[..n1]
                    .iter()
                    .zip(&r[..n1])
                    .map(|(&a, &b)| 0.5 * (f64::from(a).powi(2) + f64::from(b).powi(2)))
                    .sum::<f64>()
                    / n1 as f64)
                    .sqrt();
                let m_rms = (l[..n1]
                    .iter()
                    .zip(&r[..n1])
                    .map(|(&a, &b)| (0.5 * f64::from(a + b)).powi(2))
                    .sum::<f64>()
                    / n1 as f64)
                    .sqrt();
                mix_rms[mi] = stereo_rms;
                mono_rms[mi] = m_rms;

                assert!(db(main_pk) < -1.0, "{name} mix={mix}: main peak {:.2} dBFS", db(main_pk));
                assert!(db(mic_pk) < -1.0, "{name} mix={mix}: mic peak {:.2} dBFS", db(mic_pk));
                assert!(
                    db(piezo_pk) < -1.0,
                    "{name} mix={mix}: piezo peak {:.2} dBFS",
                    db(piezo_pk)
                );

                if (mix - 0.5).abs() < 1e-6 {
                    let mic_1s_rms = (ml[..n1]
                        .iter()
                        .zip(&mr[..n1])
                        .map(|(&a, &b)| 0.5 * (f64::from(a).powi(2) + f64::from(b).powi(2)))
                        .sum::<f64>()
                        / n1 as f64)
                        .sqrt();
                    let piezo_1s_rms = (p[..n1].iter().map(|&x| f64::from(x).powi(2)).sum::<f64>()
                        / n1 as f64)
                        .sqrt();
                    let stem_diff_db = (db(mic_1s_rms) - db(piezo_1s_rms)).abs();
                    assert!(
                        (-15.0..=-9.0).contains(&db(main_pk)),
                        "{name} single strum main peak {:.2} dBFS outside -12 +/- 3 dBFS",
                        db(main_pk)
                    );
                    assert!(
                        stem_diff_db <= 1.5,
                        "{name} 1s stem RMS diff {stem_diff_db:.2} dB > 1.5 dB"
                    );
                }
            }
            // Equal-power mix must hold midpoint RMS within +/-1.5 dB of endpoints in stereo & mono.
            let end_mean_db = 0.5 * (db(mix_rms[0]) + db(mix_rms[2]));
            assert!(
                (db(mix_rms[1]) - end_mean_db).abs() <= 1.5,
                "{name} stereo mix=0.5 shifted {:.2} dB vs endpoints",
                db(mix_rms[1]) - end_mean_db
            );
            let mono_end_mean_db = 0.5 * (db(mono_rms[0]) + db(mono_rms[2]));
            assert!(
                (db(mono_rms[1]) - mono_end_mean_db).abs() <= 1.5,
                "{name} mono mix=0.5 shifted {:.2} dB vs endpoints",
                db(mono_rms[1]) - mono_end_mean_db
            );

            // Sustained strums (16 strokes = 4 s at 250 ms cadence): main <= -6 dBFS, all < -1 dBFS.
            let sus_port = render_port(def, 16, 192_000);
            let mut tr = AcousticTransducers::prepare(def, fs, 128).unwrap();
            let ctl = MicControls {
                mic_distance_m: 0.35,
                mic_angle_deg: 20.0,
                width: 0.4,
                piezo_mix: 0.5,
                gain_db: -6.0,
            };
            let dur = sus_port.len();
            let (mut l, mut r, mut ml, mut mr, mut p) =
                (vec![0.0; dur], vec![0.0; dur], vec![0.0; dur], vec![0.0; dur], vec![0.0; dur]);
            for off in (0..dur).step_by(128) {
                let end = (off + 128).min(dur);
                tr.process(
                    &sus_port[off..end],
                    &ctl,
                    OutputBuses {
                        main: Main::Stereo(&mut l[off..end], &mut r[off..end]),
                        mic: Some((&mut ml[off..end], &mut mr[off..end])),
                        piezo: Some(&mut p[off..end]),
                    },
                );
            }
            let main_pk = l.iter().chain(&r).fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
            let mic_pk = ml.iter().chain(&mr).fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
            let piezo_pk = p.iter().fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
            assert!(
                db(main_pk) <= -6.0,
                "{name} sustain main peak {:.2} dBFS > -6 dBFS",
                db(main_pk)
            );
            assert!(db(mic_pk) < -1.0, "{name} sustain mic peak {:.2} dBFS", db(mic_pk));
            assert!(db(piezo_pk) < -1.0, "{name} sustain piezo peak {:.2} dBFS", db(piezo_pk));
        }

        // Explicit unscaled `(0.0, 0.0)` six-string headroom check (distinct from the
        // `steel6` model calibration window above).
        let mut steel6_unscaled = steel6.clone();
        steel6_unscaled.excitation_impedance_ref_kg_per_s = 0.0;
        steel6_unscaled.excitation_length_exponent = 0.0;
        let unscaled_port = render_port(&steel6_unscaled, 1, 72_000);
        let mut tr = AcousticTransducers::prepare(&steel6_unscaled, fs, 128).unwrap();
        let ctl = MicControls {
            mic_distance_m: 0.35,
            mic_angle_deg: 20.0,
            width: 0.4,
            piezo_mix: 0.5,
            gain_db: -6.0,
        };
        let dur = unscaled_port.len();
        let (mut l, mut r, mut ml, mut mr, mut p) =
            (vec![0.0; dur], vec![0.0; dur], vec![0.0; dur], vec![0.0; dur], vec![0.0; dur]);
        for off in (0..dur).step_by(128) {
            let end = (off + 128).min(dur);
            tr.process(
                &unscaled_port[off..end],
                &ctl,
                OutputBuses {
                    main: Main::Stereo(&mut l[off..end], &mut r[off..end]),
                    mic: Some((&mut ml[off..end], &mut mr[off..end])),
                    piezo: Some(&mut p[off..end]),
                },
            );
        }
        let main_pk = l.iter().chain(&r).fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
        let mic_pk = ml.iter().chain(&mr).fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
        let piezo_pk = p.iter().fold(0.0f64, |m, &x| m.max(f64::from(x).abs()));
        assert!(db(main_pk) < -1.0, "steel6 unscaled main peak {:.2} dBFS", db(main_pk));
        assert!(db(mic_pk) < -1.0, "steel6 unscaled mic peak {:.2} dBFS", db(mic_pk));
        assert!(db(piezo_pk) < -1.0, "steel6 unscaled piezo peak {:.2} dBFS", db(piezo_pk));
    }

    #[test]
    fn body_knock_stays_bounded_linear_and_brightens_across_body_scales() {
        use crate::bank::AcousticBank;
        use wingfret_acoustic_def::AcousticVoiceBank;

        let fs = 48_000.0f32;
        let db = |x: f64| 20.0 * x.max(1e-12).log10();
        let make_mode = |f: f64, y: f64, q: f64, rm: f32, rd: f32, ax: f32| BodyMode {
            frequency_hz: f,
            q,
            effective_mass_kg: q / (2.0 * PI * f * y),
            radiation_monopole: rm,
            radiation_dipole: rd,
            radiation_axis_deg: ax,
        };
        let guitar = AcousticDef {
            velocity_exponent: 1.0,
            velocity_hardness: 0.0,
            velocity_contact_octaves: 0.0,
            excitation_impedance_ref_kg_per_s: 0.0,
            excitation_length_exponent: 0.0,
            piezo_trim_db: -0.68,
            tight_timing: false,
            hf_radiation_gain: 0.25,
            hf_radiation_corner_hz: 2000.0,
            courses: (0..6)
                .map(|i| CourseDef {
                    members: [i, 0],
                    count: 1,
                    primary_member: 0,
                    first_fret: 0,
                    last_fret: 20,
                })
                .collect(),
            members: [
                (40, 0.00975886, 0.0013462, true),
                (45, 0.00635213, 0.0010668, true),
                (50, 0.0036878, 0.0008128, true),
                (55, 0.00207808, 0.0006096, true),
                (59, 0.00101537, 0.0004064, false),
                (64, 0.000571149, 0.0003048, false),
            ]
            .into_iter()
            .map(|(midi, mu, dia, wound)| MemberDef {
                open_midi: midi,
                scale_length_m: 0.648,
                linear_density_kg_per_m: mu,
                diameter_m: dia,
                wound,
                detune_cents: 0.0,
                t60_low_s: 14.0,
                t60_high_s: 1.5,
                loss_corner_hz: 2000.0,
                inharmonicity: 5.0e-5,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            })
            .collect(),
            modes: [
                (104.0, 0.045, 16.0),
                (196.0, 0.080, 22.0),
                (395.0, 0.040, 18.0),
                (540.0, 0.030, 20.0),
                (820.0, 0.022, 24.0),
                (1320.0, 0.016, 22.0),
            ]
            .into_iter()
            .map(|(f, y, q)| make_mode(f, y, q, 0.7, 0.3, 90.0))
            .collect(),
        };

        // Lightweight ukulele-scale body (low string impedance, high modal radiation gain).
        let uke = AcousticDef {
            velocity_exponent: 1.0,
            velocity_hardness: 0.0,
            velocity_contact_octaves: 0.0,
            excitation_impedance_ref_kg_per_s: 0.0,
            excitation_length_exponent: 0.0,
            piezo_trim_db: 10.0,
            tight_timing: false,
            hf_radiation_gain: 0.22,
            hf_radiation_corner_hz: 1800.0,
            courses: (0..4)
                .map(|i| CourseDef {
                    members: [i, 0],
                    count: 1,
                    primary_member: 0,
                    first_fret: 0,
                    last_fret: 15,
                })
                .collect(),
            members: [
                (67, 4.979e-4, 0.00070),
                (60, 9.549e-4, 0.00097),
                (64, 6.824e-4, 0.00082),
                (69, 4.292e-4, 0.00065),
            ]
            .into_iter()
            .map(|(midi, mu, dia)| MemberDef {
                open_midi: midi,
                scale_length_m: 0.380,
                linear_density_kg_per_m: mu,
                diameter_m: dia,
                wound: false,
                detune_cents: 0.0,
                t60_low_s: 5.0,
                t60_high_s: 1.2,
                loss_corner_hz: 1600.0,
                inharmonicity: 1.5e-4,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            })
            .collect(),
            modes: [
                (285.3, 0.007, 32.0, 14.0, 2.95, 0.0),
                (479.8, 0.012, 32.0, 12.0, 4.80, 90.0),
                (678.6, 0.009, 26.0, 10.3, 4.65, 25.0),
                (905.8, 0.0075, 26.0, 9.2, 4.30, 130.0),
                (1141.0, 0.006, 26.0, 8.25, 3.90, 60.0),
                (1437.0, 0.005, 28.0, 7.5, 3.60, 155.0),
            ]
            .into_iter()
            .map(|(f, y, q, rm, rd, ax)| make_mode(f, y, q, rm, rd, ax))
            .collect(),
        };

        let centroid_hz = |sig: &[f64]| -> f64 {
            let n = 4096usize.min(sig.len());
            let df = f64::from(fs) / n as f64;
            let kmax = ((10_000.0 / df) as usize).min(n / 2);
            let (mut num, mut den) = (0.0, 0.0);
            for k in 1..=kmax {
                let w = 2.0 * PI * k as f64 / n as f64;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, &x) in sig[..n].iter().enumerate() {
                    let win = 0.5 * (1.0 - (2.0 * PI * i as f64 / (n - 1) as f64).cos());
                    let (s, c) = (w * i as f64).sin_cos();
                    re += x * win * c;
                    im -= x * win * s;
                }
                let m = re.hypot(im);
                num += (k as f64 * df) * m;
                den += m;
            }
            if den > 0.0 { num / den } else { 0.0 }
        };

        for (name, def) in [("guitar", &guitar), ("ukulele", &uke)] {
            let render = |strength: f32, brightness: f32, damped: bool, gain_db: f32| -> Vec<f64> {
                let mut bank = AcousticBank::prepare(def, fs, 128).unwrap();
                let mut tr = AcousticTransducers::prepare(def, fs, 128).unwrap();
                if damped {
                    for m in 0..def.members.len() as u8 {
                        bank.set_damping(m, 1.0);
                    }
                }
                let k = BodyKnock { seed: 42, strength, brightness };
                bank.body_knock(&k);
                tr.knock_noise(&k);
                let ctl = MicControls {
                    mic_distance_m: 0.35,
                    mic_angle_deg: 20.0,
                    width: 0.4,
                    piezo_mix: 0.0,
                    gain_db,
                };
                let (mut port, mut l, mut r) =
                    ([BridgePortOutput::default(); 128], [0.0f32; 128], [0.0f32; 128]);
                let mut mono = Vec::with_capacity(24_064);
                while mono.len() < 24_000 {
                    bank.render_port(&mut port);
                    tr.process(
                        &port,
                        &ctl,
                        OutputBuses { main: Main::Stereo(&mut l, &mut r), mic: None, piezo: None },
                    );
                    for i in 0..128 {
                        mono.push(0.5 * f64::from(l[i] + r[i]));
                    }
                }
                mono.truncate(24_000);
                mono
            };

            let s0 = render(1.0, 0.0, false, -6.0);
            let s5 = render(1.0, 0.5, false, -6.0);
            let s1 = render(1.0, 1.0, false, -6.0);
            let s1_0db = render(1.0, 1.0, false, 0.0);
            let s04 = render(0.4, 0.5, false, -6.0);
            let s5_d = render(1.0, 0.5, true, -6.0);

            let pk = |s: &[f64]| s.iter().fold(0.0f64, |a, &x| a.max(x.abs()));
            assert!(
                db(pk(&s1)) < -9.0 && db(pk(&s1_0db)) < -3.0,
                "{name}: knock peak too hot: -6dB={:.2} dBFS, 0dB={:.2} dBFS",
                db(pk(&s1)),
                db(pk(&s1_0db))
            );
            let lin_err = (pk(&s04) / pk(&s5) - 0.4).abs();
            assert!(lin_err < 1e-3, "{name}: knock linearity error {lin_err:.5}");

            let (c0, c5, c1) = (centroid_hz(&s0), centroid_hz(&s5), centroid_hz(&s1));
            assert!(
                c5 > c0 + 200.0 && c1 > c5 + 100.0,
                "{name}: knock brightness centroids did not rise strongly: {c0:.0}/{c5:.0}/{c1:.0} Hz"
            );

            // With strings damped, body modal tail decays rapidly (> 45 dB down by 300-500 ms).
            let rms_seg = |s: &[f64]| {
                (s.iter().map(|x| x * x).sum::<f64>() / s.len() as f64).sqrt().max(1e-12)
            };
            let drop_db = db(pk(&s5_d)) - db(rms_seg(&s5_d[14_400..24_000]));
            assert!(drop_db > 45.0, "{name}: damped body knock decay only {drop_db:.1} dB");

            // Check mix=0.0, 0.5, 1.0 peaks on both a single strike and a rapid 2 ms knock flood.
            for &mix in &[0.0f32, 0.5, 1.0] {
                for &strikes in &[1usize, 40usize] {
                    let mut bank = AcousticBank::prepare(def, fs, 128).unwrap();
                    let mut tr = AcousticTransducers::prepare(def, fs, 128).unwrap();
                    let ctl = MicControls {
                        mic_distance_m: 0.35,
                        mic_angle_deg: 20.0,
                        width: 0.4,
                        piezo_mix: mix,
                        gain_db: -6.0,
                    };
                    let (mut port, mut l, mut r) =
                        ([BridgePortOutput::default(); 128], [0.0f32; 128], [0.0f32; 128]);
                    let mut max_pk = 0.0f64;
                    for s_idx in 0..strikes.max(20) {
                        if s_idx < strikes {
                            let k = BodyKnock {
                                seed: 42 + s_idx as u32,
                                strength: 1.0,
                                brightness: 1.0,
                            };
                            bank.body_knock(&k);
                            tr.knock_noise(&k);
                        }
                        bank.render_port(&mut port);
                        tr.process(
                            &port,
                            &ctl,
                            OutputBuses {
                                main: Main::Stereo(&mut l, &mut r),
                                mic: None,
                                piezo: None,
                            },
                        );
                        for i in 0..128 {
                            max_pk = max_pk.max(f64::from(l[i].abs().max(r[i].abs())));
                        }
                    }
                    let limit = if strikes == 1 { -9.0 } else { -3.0 };
                    assert!(
                        db(max_pk) < limit,
                        "{name} mix={mix} strikes={strikes}: peak {:.2} dBFS >= {limit} dBFS",
                        db(max_pk)
                    );
                    let snap = bank.energy_snapshot();
                    assert_eq!(snap.bridge_resets, 0);
                    assert_eq!(snap.member_resets, 0);
                }
            }
        }
    }

    #[test]
    fn decaying_tails_emit_zero_subnormals_across_all_buses_and_settle_cleanly() {
        use crate::AcousticBank;
        use wingfret_acoustic_def::{
            AcousticExcitation, AcousticExcitationKind, AcousticVoiceBank,
        };
        let fs = 48_000.0f32;
        let def = test_def(false);
        let damp_at = 12_000usize;
        let total = 144_000usize;

        for &mix in &[0.0f32, 0.5, 1.0] {
            let ctl = MicControls {
                mic_distance_m: 0.35,
                mic_angle_deg: 20.0,
                width: 0.4,
                piezo_mix: mix,
                gain_db: -6.0,
            };

            let render = |block: usize| {
                let mut bank = AcousticBank::prepare(&def, fs, block).unwrap();
                let mut tr = AcousticTransducers::prepare(&def, fs, block).unwrap();
                bank.excite(
                    0,
                    &AcousticExcitation {
                        position_m: 0.12,
                        strength: 0.8,
                        kind: AcousticExcitationKind::Pick { stiffness: 0.45 },
                        contact_ms: 1.0,
                        upstroke: false,
                    },
                );
                let knock = BodyKnock { seed: 67, strength: 0.5, brightness: 0.5 };
                bank.body_knock(&knock);
                tr.knock_noise(&knock);

                let mut port = vec![BridgePortOutput::default(); block];
                let (mut l, mut r) = (vec![0.0f32; total], vec![0.0f32; total]);
                let (mut ml, mut mr) = (vec![0.0f32; total], vec![0.0f32; total]);
                let mut p = vec![0.0f32; total];
                let mut t = 0usize;
                let mut damped = false;
                while t < total {
                    if !damped && t == damp_at {
                        bank.set_damping(0, 1.0);
                        damped = true;
                    }
                    let end =
                        if t < damp_at { (t + block).min(damp_at) } else { (t + block).min(total) };
                    let n = end - t;
                    bank.render_port(&mut port[..n]);
                    tr.process(
                        &port[..n],
                        &ctl,
                        OutputBuses {
                            main: Main::Stereo(&mut l[t..end], &mut r[t..end]),
                            mic: Some((&mut ml[t..end], &mut mr[t..end])),
                            piezo: Some(&mut p[t..end]),
                        },
                    );
                    t = end;
                }
                (l, r, ml, mr, p, bank.is_silent(), tr.is_silent(), tr.out_peak)
            };

            let (l128, r128, ml128, mr128, p128, bs128, ts128, pk128) = render(128);
            let (l31, r31, ml31, mr31, p31, bs31, ts31, pk31) = render(31);
            assert!(
                bs128 && ts128,
                "mix={mix}: bank ({bs128}) and transducers ({ts128}) must settle"
            );
            assert_eq!(
                (bs128, ts128, pk128),
                (bs31, ts31, pk31),
                "mix={mix}: silence state mismatch"
            );
            assert_eq!(l128, l31, "mix={mix}: main L differed between block 128 and 31");
            assert_eq!(r128, r31, "mix={mix}: main R differed between block 128 and 31");
            assert_eq!(ml128, ml31, "mix={mix}: mic L differed between block 128 and 31");
            assert_eq!(mr128, mr31, "mix={mix}: mic R differed between block 128 and 31");
            assert_eq!(p128, p31, "mix={mix}: piezo differed between block 128 and 31");
            assert!(!pk128.is_subnormal(), "mix={mix}: subnormal out_peak {pk128:e}");
            for (bus, buf) in [
                ("main L", &l128),
                ("main R", &r128),
                ("mic L", &ml128),
                ("mic R", &mr128),
                ("piezo", &p128),
            ] {
                let sub = buf.iter().filter(|x| x.is_subnormal()).count();
                assert_eq!(sub, 0, "mix={mix} {bus}: found {sub} subnormal f32 samples");
            }
        }
    }

    #[test]
    fn transducer_idle_fast_path_preserves_bit_identity_and_wakes_cleanly() {
        let fs = 48_000.0f32;
        let def = test_def(false);
        let ctl = MicControls {
            mic_distance_m: 0.35,
            mic_angle_deg: 20.0,
            width: 0.4,
            piezo_mix: 0.5,
            gain_db: -6.0,
        };
        let idle_len = 24_000usize;
        let wake_len = 12_000usize;
        let total = idle_len + wake_len;

        let render = |block: usize| {
            let mut tr = AcousticTransducers::prepare(&def, fs, block).unwrap();
            let mut port = vec![BridgePortOutput::default(); total];
            // Wake from idle at `idle_len` with a finite saddle & modal impulse.
            port[idle_len] = BridgePortOutput {
                saddle_force_n: 2.5,
                active_modes: 1,
                mode_velocities_mps: [0.02, 0.0, 0.0, 0.0, 0.0, 0.0],
            };
            let (mut l, mut r) = (vec![1.0f32; total], vec![1.0f32; total]);
            let (mut ml, mut mr) = (vec![1.0f32; total], vec![1.0f32; total]);
            let mut p = vec![1.0f32; total];
            for off in (0..total).step_by(block) {
                let end = (off + block).min(total);
                tr.process(
                    &port[off..end],
                    &ctl,
                    OutputBuses {
                        main: Main::Stereo(&mut l[off..end], &mut r[off..end]),
                        mic: Some((&mut ml[off..end], &mut mr[off..end])),
                        piezo: Some(&mut p[off..end]),
                    },
                );
            }
            (l, r, ml, mr, p)
        };

        let (l128, r128, ml128, mr128, p128) = render(128);
        let (l31, r31, ml31, mr31, p31) = render(31);
        assert!(l128[..idle_len].iter().all(|&x| x == 0.0));
        assert!(ml128[..idle_len].iter().all(|&x| x == 0.0));
        assert!(p128[..idle_len].iter().all(|&x| x == 0.0));
        assert!(l128[idle_len..].iter().any(|&x| x.abs() > 1e-3), "must wake cleanly from idle");
        assert_eq!((l128, r128, ml128, mr128, p128), (l31, r31, ml31, mr31, p31));
    }
}
