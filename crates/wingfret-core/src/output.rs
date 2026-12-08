//! Output stage: DI calibration, tone shaping and the safety limiter.
//!
//! Calibration: a single note picked at medium-hard velocity on the bridge pickup peaks near
//! [`TARGET_NOTE_PEAK_DBFS`]; a hard full strum peaks about 12 dB higher (near -4 dBFS). That is a typical clean DI level
//! for amp captures (NAM, TONE3000) recorded with healthy headroom. Output trim adjusts it.

use crate::filters::Biquad;

/// Target peak of a single medium-hard note through the bridge pickup, dBFS.
pub const TARGET_NOTE_PEAK_DBFS: f32 = -16.0;

/// Scale from pickup signal (string velocity, m/s, weighted) to full-scale DI. Set by the
/// calibration test in `wingfret-cli` (`di_level_is_calibrated`).
pub const DI_GAIN: f32 = 0.0195;

/// Limiter threshold (linear). Below it the output is untouched.
const LIMIT_THRESHOLD: f32 = 0.9;
/// Tilt EQ pivot frequency.
const TILT_PIVOT_HZ: f64 = 800.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputSettings {
    pub trim_db: f32,
    /// Positive = brighter, negative = darker (dB at the extremes).
    pub tilt_db: f32,
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self { trim_db: 0.0, tilt_db: 0.0 }
    }
}

#[derive(Debug, Clone)]
pub struct OutputStage {
    fs: f32,
    low: Biquad,
    high: Biquad,
    tilt_db: f32,
    gain: f32,
    /// Number of non-finite samples replaced since creation.
    pub faults: u32,
}

impl OutputStage {
    pub fn new(fs: f32) -> Self {
        let mut s = Self {
            fs,
            low: Biquad::default(),
            high: Biquad::default(),
            tilt_db: f32::NAN,
            gain: DI_GAIN,
            faults: 0,
        };
        s.configure(&OutputSettings::default());
        s
    }

    pub fn configure(&mut self, set: &OutputSettings) {
        self.gain = DI_GAIN * 10f32.powf(set.trim_db / 20.0);
        if set.tilt_db != self.tilt_db {
            self.tilt_db = set.tilt_db;
            let half = set.tilt_db as f64 * 0.5;
            self.low.set_low_shelf(TILT_PIVOT_HZ, -half, self.fs as f64);
            self.high.set_high_shelf(TILT_PIVOT_HZ, half, self.fs as f64);
        }
    }

    pub fn reset(&mut self) {
        self.low.reset();
        self.high.reset();
    }

    /// Gain applied to pickup signals (also used for per-string outputs).
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Shape and limit one sample of the summed pickup signal.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.high.process(self.low.process(x * self.gain));
        if !y.is_finite() {
            self.faults += 1;
            self.reset();
            return 0.0;
        }
        limit(y)
    }
}

/// Soft safety limiter: identity below the threshold, smooth approach to +-1 above it.
#[inline]
pub fn limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= LIMIT_THRESHOLD {
        x
    } else {
        let room = 1.0 - LIMIT_THRESHOLD;
        x.signum() * (LIMIT_THRESHOLD + room * ((a - LIMIT_THRESHOLD) / room).tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_is_transparent_below_threshold_and_bounded() {
        assert_eq!(limit(0.5), 0.5);
        assert_eq!(limit(-0.89), -0.89);
        assert!(limit(10.0) <= 1.0 && limit(10.0) > 0.99);
        assert!(limit(-1e9) >= -1.0);
    }

    #[test]
    fn nan_is_replaced() {
        let mut o = OutputStage::new(48_000.0);
        assert_eq!(o.process(f32::NAN), 0.0);
        assert_eq!(o.faults, 1);
        assert!(o.process(0.1).is_finite());
    }
}
