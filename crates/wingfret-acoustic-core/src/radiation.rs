//! String-independent directional stereo decoding and click-free dual-tap distance delay.
//!
//! Designed with zero acoustic-bridge or string-type dependencies so future families (e.g. F02
//! Drums overhead alignment) can reuse it directly once extracted under A0d.

use std::f32::consts::PI;
use wingfret_core::delay::DelayLine;

/// Speed of sound in dry air at ~20 °C (m/s), matching `docs/families/acoustic.md`.
pub const SPEED_OF_SOUND_MPS: f32 = 343.0;
/// Maximum virtual mic distance (m).
pub const MAX_MIC_DISTANCE_M: f32 = 2.0;
/// Minimum virtual mic distance (m).
pub const MIN_MIC_DISTANCE_M: f32 = 0.10;
/// Reference distance for unity distance gain (m).
pub const REF_MIC_DISTANCE_M: f32 = 0.35;
/// Crossfade duration (ms) between two fixed delay taps when mic distance moves.
pub const DELAY_CROSSFADE_MS: f32 = 20.0;
/// Silence amplitude threshold (`-120 dBFS`), matching `AcousticBank`'s `-120 dBFS` floor
/// (`SILENCE_MS_VEL = 1e-12`). F00 uses `-140 dBFS`; F01 uses `-120 dBFS` so damped tails and
/// transducer delay lines settle cleanly in finite time without holding silent voices active.
pub const TRANSDUCER_SILENCE_THRESHOLD: f32 = 1.0e-6;
/// Peak tracker decay time constant (ms) used for sample-rate-invariant silence detection.
const PEAK_DECAY_MS: f32 = 10.0;
/// Per-sample denormal flush floor (`-480 dBFS`, well above `f32::MIN_POSITIVE ≈ 1.18e-38`) so
/// decaying delay tails and peak trackers never emit or accumulate `f32` subnormals.
pub(crate) const DENORMAL_FLOOR_F32: f32 = 1.0e-24;

#[inline]
pub(crate) fn flush_denormal_f32(x: f32) -> f32 {
    if x.abs() < DENORMAL_FLOOR_F32 { 0.0 } else { x }
}

/// Compute acoustic flight-time delay in samples for `distance_m` at `fs_hz`.
#[inline]
pub fn flight_time_samples(distance_m: f32, fs_hz: f32) -> f32 {
    let d = if distance_m.is_finite() {
        distance_m.clamp(MIN_MIC_DISTANCE_M, MAX_MIC_DISTANCE_M)
    } else {
        REF_MIC_DISTANCE_M
    };
    (d / SPEED_OF_SOUND_MPS) * fs_hz
}

/// Compute worst-case power-of-two delay-line length for `MAX_MIC_DISTANCE_M` at `fs_hz` plus
/// Lagrange interpolation margin.
pub fn max_distance_delay_len(fs_hz: f32) -> usize {
    let max_samples = ((MAX_MIC_DISTANCE_M / SPEED_OF_SOUND_MPS) * fs_hz).ceil() as usize + 8;
    max_samples.next_power_of_two().max(64)
}

/// Smooth distance gain relative to [`REF_MIC_DISTANCE_M`], gently rolled off in the near field so
/// `0.10 m` stays musical while `2.0 m` attenuates naturally.
///
/// Provisional estimate (`(0.35 / d)^0.55`, clamped to `0.25..=2.0`); A8a fits this curve against
/// measured close/room microphone data.
#[inline]
pub fn distance_gain(distance_m: f32) -> f32 {
    let d = if distance_m.is_finite() {
        distance_m.clamp(MIN_MIC_DISTANCE_M, MAX_MIC_DISTANCE_M)
    } else {
        REF_MIC_DISTANCE_M
    };
    (REF_MIC_DISTANCE_M / d).powf(0.55).clamp(0.25, 2.0)
}

/// Coincident Mid/Side decoder with fixed mid gain (`L = M + w*S`, `R = M - w*S`).
///
/// The mono sum `(L + R) * 0.5 == M` has exact `0.0 dB` loss at every `width` in `[0, 1]`.
#[inline]
pub fn decode_ms_fixed_mid(mid: f32, side: f32, width: f32) -> (f32, f32) {
    let w = width.clamp(0.0, 1.0);
    (mid + w * side, mid - w * side)
}

/// Shared dual-tap raised-cosine crossfade schedule so multiple channels (e.g. stereo mic L/R and
/// Main's aligned piezo path) stay sample-locked during distance movement with zero Doppler chirp.
#[derive(Debug, Clone, Copy)]
pub struct DualTapSchedule {
    active_samples: f32,
    target_samples: f32,
    pending_samples: Option<f32>,
    fade_left: u32,
    fade_len: u32,
    max_delay: f32,
}

impl DualTapSchedule {
    pub fn new(initial_samples: f32, fs_hz: f32, delay_len: usize) -> Self {
        let max_delay = (delay_len.saturating_sub(4)) as f32;
        let init = initial_samples.clamp(0.0, max_delay);
        let fade_len = ((DELAY_CROSSFADE_MS * 0.001 * fs_hz).round() as u32).max(1);
        Self {
            active_samples: init,
            target_samples: init,
            pending_samples: None,
            fade_left: 0,
            fade_len,
            max_delay,
        }
    }

    /// Request a new delay in samples. If a 20 ms crossfade is already running, coalesce the
    /// latest target until it completes.
    #[inline]
    pub fn set_target(&mut self, samples: f32) {
        if !samples.is_finite() {
            return;
        }
        let clamped = samples.clamp(0.0, self.max_delay);
        if self.fade_left == 0 {
            if (clamped - self.active_samples).abs() > 1e-4 {
                self.target_samples = clamped;
                self.fade_left = self.fade_len;
                self.pending_samples = None;
            }
        } else if (clamped - self.target_samples).abs() > 1e-4 {
            self.pending_samples = Some(clamped);
        } else {
            self.pending_samples = None;
        }
    }

    /// Return `(active_delay, target_delay, blend)` for the current sample (`blend` in `0..=1`,
    /// where `0` = 100% active tap and `1` = 100% target tap) and advance the schedule by 1 sample.
    #[inline]
    pub fn step(&mut self) -> (f32, f32, f32) {
        if self.fade_left == 0 {
            return (self.active_samples, self.active_samples, 0.0);
        }
        let done = self.fade_len - self.fade_left;
        let t = (done as f32 + 1.0) / self.fade_len as f32;
        let blend = 0.5 * (1.0 - (PI * t).cos());
        let a = self.active_samples;
        let b = self.target_samples;
        self.fade_left -= 1;
        if self.fade_left == 0 {
            self.active_samples = self.target_samples;
            if let Some(next) = self.pending_samples.take()
                && (next - self.active_samples).abs() > 1e-4
            {
                self.target_samples = next;
                self.fade_left = self.fade_len;
            }
        }
        (a, b, blend)
    }

    pub fn is_fading(&self) -> bool {
        self.fade_left > 0
    }

    pub fn active_delay(&self) -> f32 {
        self.active_samples
    }

    pub fn snap(&mut self, samples: f32) {
        let clamped = samples.clamp(0.0, self.max_delay);
        self.active_samples = clamped;
        self.target_samples = clamped;
        self.pending_samples = None;
        self.fade_left = 0;
    }
}

/// One delayed channel driven by a shared [`DualTapSchedule`].
#[derive(Debug, Clone)]
pub struct TapDelayChannel {
    line: DelayLine,
    peak_track: f32,
    peak_decay: f32,
    max_delay_samples: usize,
    tail_left: usize,
    zero_run: usize,
}

impl TapDelayChannel {
    pub fn new(delay_len: usize, fs_hz: f32) -> Self {
        let max_delay_samples =
            ((MAX_MIC_DISTANCE_M / SPEED_OF_SOUND_MPS) * fs_hz).ceil() as usize + 4;
        let max_delay_samples = max_delay_samples.min(delay_len);
        Self {
            line: DelayLine::new(delay_len),
            peak_track: 0.0,
            peak_decay: (-1.0 / (PEAK_DECAY_MS * 0.001 * fs_hz.max(1.0))).exp(),
            max_delay_samples,
            tail_left: 0,
            zero_run: max_delay_samples + 1,
        }
    }

    /// Push `x` and read at `(delay_a, delay_b, blend)` from [`DualTapSchedule::step`].
    ///
    /// Exact delay convention: delay `0.0` returns `x` immediately; delay `d >= 2.0` reads via
    /// passive 3rd-order Lagrange interpolation; delay in `(0, 2)` linearly interpolates between
    /// `x`, `get(1)` and `get(2)`.
    #[inline]
    pub fn process(&mut self, x: f32, delay_a: f32, delay_b: f32, blend: f32) -> f32 {
        let quiet = self.peak_track < 1.0e-18;
        let x = if !x.is_finite() {
            0.0
        } else if quiet {
            flush_denormal_f32(x)
        } else {
            x
        };
        let y_a = self.read_with_current(x, delay_a);
        let mut y = if blend > 0.0 {
            let y_b = self.read_with_current(x, delay_b);
            y_a * (1.0 - blend) + y_b * blend
        } else {
            y_a
        };
        self.line.push(x);
        if quiet {
            y = flush_denormal_f32(y);
            let level = x.abs().max(y.abs());
            self.peak_track = flush_denormal_f32((self.peak_track * self.peak_decay).max(level));
            self.tail_left = if level >= TRANSDUCER_SILENCE_THRESHOLD {
                self.max_delay_samples
            } else {
                self.tail_left.saturating_sub(1)
            };
            if x == 0.0 && y == 0.0 {
                self.zero_run = self.zero_run.saturating_add(1);
            } else {
                self.zero_run = 0;
            }
        } else {
            let level = x.abs().max(y.abs());
            self.peak_track = (self.peak_track * self.peak_decay).max(level);
            if level >= TRANSDUCER_SILENCE_THRESHOLD {
                self.tail_left = self.max_delay_samples;
            } else {
                self.tail_left = self.tail_left.saturating_sub(1);
            }
            self.zero_run = 0;
        }
        y
    }

    #[inline]
    fn read_with_current(&self, current: f32, delay: f32) -> f32 {
        if delay <= 1e-5 {
            return current;
        }
        if delay < 1.0 {
            return current * (1.0 - delay) + self.line.get(1) * delay;
        }
        if delay < 2.0 {
            let frac = delay - 1.0;
            return self.line.get(1) * (1.0 - frac) + self.line.get(2) * frac;
        }
        self.line.read(delay)
    }

    /// True only once no non-silent sample remains in flight inside the delay line and tracked
    /// amplitude has decayed below [`TRANSDUCER_SILENCE_THRESHOLD`] (`-120 dBFS`).
    pub fn is_silent(&self) -> bool {
        self.tail_left == 0 && self.peak_track < TRANSDUCER_SILENCE_THRESHOLD
    }

    /// True only once every cell in flight and tracked peak are exact zero.
    #[inline]
    pub fn is_at_rest(&self) -> bool {
        self.tail_left == 0 && self.peak_track == 0.0 && self.zero_run > self.max_delay_samples
    }

    pub fn reset(&mut self) {
        self.line.clear();
        self.peak_track = 0.0;
        self.tail_left = 0;
        self.zero_run = self.max_delay_samples + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ms_decoder_preserves_exact_mono_sum_across_width() {
        for &w in &[0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let (l, r) = decode_ms_fixed_mid(0.6, -0.35, w);
            assert!(((l + r) * 0.5 - 0.6).abs() < 1e-7);
        }
    }

    #[test]
    fn dual_tap_delay_hits_exact_arrival_within_one_sample() {
        assert_eq!(max_distance_delay_len(192_000.0), 2048);
        for &fs in &[44_100.0f32, 48_000.0, 192_000.0] {
            let len = max_distance_delay_len(fs);
            for &dist_m in &[0.10f32, 0.35, 1.0, 2.0] {
                let expected = flight_time_samples(dist_m, fs);
                let mut sched = DualTapSchedule::new(expected, fs, len);
                let mut ch = TapDelayChannel::new(len, fs);
                let mut peak_idx = 0usize;
                let mut peak_val = 0.0f32;
                let n = expected.ceil() as usize + 64;
                for i in 0..n {
                    let (a, b, k) = sched.step();
                    let y = ch.process(if i == 0 { 1.0 } else { 0.0 }, a, b, k);
                    if y.abs() > peak_val {
                        peak_val = y.abs();
                        peak_idx = i;
                    }
                }
                assert!(
                    (peak_idx as f32 - expected).abs() <= 1.0,
                    "fs={fs} dist={dist_m}: expected={expected:.2} got={peak_idx}"
                );
            }
        }
    }

    #[test]
    fn coalesced_crossfade_handles_rapid_distance_sweep_without_clicks() {
        let fs = 48_000.0f32;
        let len = max_distance_delay_len(fs);
        let mut sched = DualTapSchedule::new(flight_time_samples(0.10, fs), fs, len);
        let mut ch = TapDelayChannel::new(len, fs);
        let ramp_samples = (0.050 * fs) as usize;
        let mut prev = 0.0f32;
        let mut max_step = 0.0f32;
        for i in 0..(ramp_samples + 2000) {
            if i < ramp_samples {
                let d = 0.10 + (2.0 - 0.10) * (i as f32 / ramp_samples as f32);
                sched.set_target(flight_time_samples(d, fs));
            } else {
                sched.set_target(flight_time_samples(2.0, fs));
            }
            let x = (2.0 * PI * 220.0 * i as f32 / fs).sin() * 0.5;
            let (a, b, k) = sched.step();
            let y = ch.process(x, a, b, k);
            assert!(y.is_finite());
            if i > 20 {
                max_step = max_step.max((y - prev).abs());
            }
            prev = y;
        }
        assert!(!sched.is_fading(), "schedule did not settle after sweep");
        assert!((sched.active_delay() - flight_time_samples(2.0, fs)).abs() < 1e-3);
        // Smooth 220 Hz sine at 48 kHz has natural max step ~0.015; click would spike > 0.25.
        assert!(max_step < 0.10, "click detected during distance sweep: max_step={max_step}");
    }
}
