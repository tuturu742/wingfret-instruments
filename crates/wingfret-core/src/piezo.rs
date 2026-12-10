//! Piezo pickup under the saddles: it reads the force the strings put on the bridge, not their
//! motion over a magnet. Brighter and more percussive than a magnetic pickup and blind to where
//! along the string a pickup would sit.
//!
//! The bank gives the bridge force as a per-sample difference; scaled by the sample rate it is
//! the same at any rate. The preamp is modelled as a highpass (piezo crystals and their buffers
//! have no deep bass), a presence peak (the "quack" of under-saddle pickups) and a gentle top cut.

use crate::filters::Biquad;

/// Scale from bridge force to the pickup signal units the output stage expects, so a piezo
/// plays about as loud (RMS) as the magnetic pickups; each instrument fine-tunes it with its
/// `piezo_trim_db`. Set by `piezo_matches_the_magnetic_level` in `wingfret-cli`.
///
/// Negative: the piezo is wired in phase with the magnetic pickups. The saddle force (string
/// slope) and a magnetic pickup's voltage (string velocity) are in quadrature, but the preamp's
/// highpass leads near the low fundamentals and the pickup's resonance lags near its peak, so
/// the other polarity summed them partly out of phase: a half-way Piezo Mix came out 3 to 5 dB
/// quieter than either end, its body thinned. A builder of a dual-source guitar wires it the
/// way that adds.
pub const PIEZO_GAIN: f32 = -1.0e-3;

const HIGHPASS_HZ: f64 = 70.0;
const PRESENCE_HZ: f64 = 2800.0;
const PRESENCE_DB: f64 = 4.0;
const TOP_CUT_HZ: f64 = 11_000.0;

#[derive(Debug, Clone)]
pub struct Piezo {
    fs: f32,
    hp: Biquad,
    presence: Biquad,
    top: Biquad,
    /// Per-instrument level (linear), from the instrument's `piezo_trim_db`.
    trim: f32,
}

impl Piezo {
    pub fn new(fs: f32) -> Self {
        let f = fs as f64;
        let mut p = Self {
            fs,
            hp: Biquad::default(),
            presence: Biquad::default(),
            top: Biquad::default(),
            trim: 1.0,
        };
        p.hp.set_highpass(HIGHPASS_HZ, 0.707, f);
        p.presence.set_peak(PRESENCE_HZ, PRESENCE_DB, 1.2, f);
        p.top.set_lowpass(TOP_CUT_HZ, 0.707, f);
        p
    }

    /// One sample of bridge force in, pickup signal out.
    #[inline]
    pub fn process(&mut self, force: f32) -> f32 {
        let x = force * self.fs * PIEZO_GAIN * self.trim;
        self.top.process(self.presence.process(self.hp.process(x)))
    }

    /// The instrument's piezo level, dB.
    pub fn set_trim_db(&mut self, db: f32) {
        self.trim = 10f32.powf(db.clamp(-24.0, 24.0) / 20.0);
    }

    pub fn reset(&mut self) {
        self.hp.reset();
        self.presence.reset();
        self.top.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piezo_preamp_shape() {
        let p = Piezo::new(48_000.0);
        let fs = 48_000.0;
        let db = |f: f64| {
            20.0 * (p.hp.magnitude(f, fs) * p.presence.magnitude(f, fs) * p.top.magnitude(f, fs))
                .log10()
        };
        assert!(db(30.0) < -10.0, "bass not rolled off: {}", db(30.0));
        assert!(db(1000.0).abs() < 1.5);
        assert!(db(2800.0) > 3.0);
        assert!(db(16_000.0) < -3.0);
    }
}
