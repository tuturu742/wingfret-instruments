//! The bridge junction where every string meets the body.
//!
//! Each sample, all strings' incoming waves meet here and the junction returns the outgoing waves.
//! The bridge moves: its velocity is the body's admittance (a few resonant modes) applied to the
//! total force of the strings. Every string sees that motion at its end, which couples the strings
//! (sympathetic ringing) and lets the body take energy from them (decay).
//!
//! Written for displacement waves, which are the time integral of velocity waves. Integration is
//! linear and time invariant, so the velocity relations hold unchanged: with string impedances
//! `Z_s`, the force on the bridge is `F = sum Z_s (2 y_in_s - y_b)`, `y_b = Y(F)`, and each
//! string leaves with `y_out_s = y_b - y_in_s`.
//!
//! Each mode is a resonator `Y_k(s) = g_k (s w_k / Q_k) / (s^2 + s w_k / Q_k + w_k^2)`, which is
//! positive real, so the bridge only absorbs energy. The bilinear transform keeps it positive real
//! and gives every mode a direct term, so the delay-free loop between the bridge and the strings
//! is solved in closed form.

use wingfret_instrument::{BridgeDef, BridgeMode, MAX_STRINGS};

/// Most body modes.
pub const MAX_MODES: usize = wingfret_instrument::MAX_BRIDGE_MODES;

/// One bridge mode as a transposed direct form II bandpass.
#[derive(Debug, Clone, Copy, Default)]
struct Mode {
    b0: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    s1: f32,
    s2: f32,
}

impl Mode {
    /// Bandpass with peak gain `g` at `hz` (RBJ constant 0 dB peak, scaled), the bilinear
    /// transform of the resonator above.
    fn design(hz: f32, q: f32, g: f32, fs: f32) -> Self {
        let w = std::f32::consts::TAU * (hz / fs).clamp(1.0e-4, 0.45);
        let alpha = w.sin() / (2.0 * q.max(0.5));
        let a0 = 1.0 + alpha;
        Self {
            b0: g * alpha / a0,
            b2: -g * alpha / a0,
            a1: -2.0 * w.cos() / a0,
            a2: (1.0 - alpha) / a0,
            s1: 0.0,
            s2: 0.0,
        }
    }

    /// Output for an input of zero (the part of this sample that comes from the past).
    #[inline]
    fn history(&self) -> f32 {
        self.s1
    }

    /// Advance with input `x`; returns the output.
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.s1;
        self.s1 = -self.a1 * y + self.s2;
        self.s2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// How long a pluck's static load on the saddle takes to come in, ms. A finger or pick bends the
/// string over a moment before letting go, so the saddle never feels that load as a jump.
pub const PRELOAD_MS: f32 = 20.0;

/// The static load a pluck puts on the saddle, let in over [`PRELOAD_MS`] instead of in one
/// sample. A pluck sets the string's bent shape at once; its slope at the bridge (the load) is
/// then there from the first sample, a step that the piezo turned into a click on every note.
/// The bank subtracts this offset from the string's bridge force; it fades from the whole load
/// to nothing (raised cosine), so the force rises smoothly, while everything the wave does at the
/// bridge passes unchanged.
#[derive(Debug, Clone, Copy, Default)]
pub struct Preload {
    offset: f32,
    left: u32,
    len: u32,
}

impl Preload {
    /// Start fading `load` in (on top of what is still fading in from an earlier pluck).
    pub fn start(&mut self, load: f32, fs: f32) {
        let rest = self.current();
        self.len = ((PRELOAD_MS * 0.001 * fs) as u32).max(1);
        self.left = self.len;
        self.offset = rest + load;
    }

    fn current(&self) -> f32 {
        if self.left == 0 {
            return 0.0;
        }
        let t = self.left as f32 / self.len as f32;
        self.offset * 0.5 * (1.0 - (std::f32::consts::PI * t).cos())
    }

    /// The part of the load still held back this sample.
    #[inline]
    pub fn take(&mut self) -> f32 {
        if self.left == 0 {
            return 0.0;
        }
        let v = self.current();
        self.left -= 1;
        v
    }

    pub fn clear(&mut self) {
        self.left = 0;
        self.offset = 0.0;
    }
}

/// Bridge junction state.
#[derive(Debug, Clone, Copy)]
pub struct Bridge {
    modes: [Mode; MAX_MODES],
    count: usize,
    /// Sum of the modes' direct terms.
    y0: f32,
    /// String impedances relative to the heaviest-loaded reference.
    z: [f32; MAX_STRINGS],
    z_total: f32,
    /// Previous `outgoing - incoming` per string, for the force derivative.
    prev_diff: [f32; MAX_STRINGS],
    /// String was just excited: 2 or 3 = its next difference is the new reference; then, after a
    /// pluck (2 -> 1), the change after it is the pluck's static load (see `string_excited`).
    fresh: [u8; MAX_STRINGS],
    preload: [Preload; MAX_STRINGS],
    fs: f32,
    /// Bridge displacement of the last sample (mm).
    y_b: f32,
}

impl Default for Bridge {
    fn default() -> Self {
        Self {
            modes: [Mode::default(); MAX_MODES],
            count: 0,
            y0: 0.0,
            z: [1.0; MAX_STRINGS],
            z_total: 0.0,
            prev_diff: [0.0; MAX_STRINGS],
            fresh: [0; MAX_STRINGS],
            preload: [Preload::default(); MAX_STRINGS],
            fs: 48_000.0,
            y_b: 0.0,
        }
    }
}

impl Bridge {
    /// Configure from the instrument. `impedance[s]` is each string's wave impedance relative to
    /// the others (`T / c`); the admittance is scaled so their mean is 1.
    pub fn configure(&mut self, def: &BridgeDef, impedance: &[f32], fs: f32) {
        self.configure_modes(def.admittance, &def.modes, impedance, fs);
    }

    /// Configure from fixed-slice bridge parameters without touching heap-owned definitions.
    pub fn configure_modes(
        &mut self,
        admittance: f32,
        modes: &[BridgeMode],
        impedance: &[f32],
        fs: f32,
    ) {
        self.fs = fs;
        let n = impedance.len().min(MAX_STRINGS);
        let mean = impedance[..n].iter().sum::<f32>() / n.max(1) as f32;
        self.z = [0.0; MAX_STRINGS];
        for (s, &z) in impedance.iter().take(n).enumerate() {
            self.z[s] = if mean > 0.0 { z / mean } else { 1.0 };
        }
        self.z_total = self.z[..n].iter().sum();
        self.count = modes.len().min(MAX_MODES);
        self.y0 = 0.0;
        for (k, m) in modes.iter().take(self.count).enumerate() {
            self.modes[k] = Mode::design(m.hz, m.q, admittance * m.weight, fs);
            self.y0 += self.modes[k].b0;
        }
        self.reset();
    }

    /// True when the bridge does not move (no modes or zero admittance).
    pub fn is_rigid(&self) -> bool {
        self.count == 0 || self.y0 == 0.0
    }

    /// `incoming[s]` is the physical displacement wave arriving at the bridge on string `s`.
    /// Writes the reflected waves into `outgoing` and returns the total transverse force on the
    /// bridge (arbitrary units): each string's slope weighted by its impedance (tension over
    /// wave speed) relative to the instrument's mean, so heavy strings push harder. For displacement waves the string slope at the bridge is
    /// proportional to the time derivative of `outgoing - incoming`.
    #[inline]
    pub fn scatter(
        &mut self,
        n: usize,
        incoming: &[f32; MAX_STRINGS],
        outgoing: &mut [f32; MAX_STRINGS],
        tails: &[f32; MAX_STRINGS],
    ) -> f32 {
        let y_b = if self.is_rigid() {
            0.0
        } else {
            let mut drive = 0.0;
            for s in 0..n {
                drive += self.z[s] * incoming[s];
            }
            drive *= 2.0;
            let mut hist = 0.0;
            for m in &self.modes[..self.count] {
                hist += m.history();
            }
            // y_b = y0 (drive - Z y_b) + hist.
            let y_b = (self.y0 * drive + hist) / (1.0 + self.y0 * self.z_total);
            let f = drive - self.z_total * y_b;
            for m in self.modes[..self.count].iter_mut() {
                m.tick(f);
            }
            y_b
        };
        self.y_b = y_b;
        // Continuity at the bridge: the string's displacement there (the sum of its two waves)
        // equals the bridge displacement.
        for s in 0..n {
            outgoing[s] = y_b - incoming[s];
        }
        let mut force = 0.0;
        for s in 0..n {
            // A fading old note (held against a rigid bridge) still pushes on the saddle: without it
            // the force would jump when a sounding string is played again (a click in the piezo).
            let diff = outgoing[s] - incoming[s] + tails[s];
            let mut d = diff - self.prev_diff[s];
            match self.fresh[s] {
                2 | 3 => {
                    self.fresh[s] = if self.fresh[s] == 2 { 1 } else { 0 };
                    d = 0.0;
                }
                1 => {
                    self.fresh[s] = 0;
                    self.preload[s].start(d, self.fs);
                }
                _ => {}
            }
            force += self.z[s] * (d - self.preload[s].take());
            self.prev_diff[s] = diff;
        }
        force
    }

    /// Extra loop delay (samples) the moving bridge adds to string `s` at `w` rad/sample, from the
    /// phase of its reflection. Subtracted from the delay line so tuning stays exact.
    pub fn phase_delay(&self, s: usize, w: f64) -> f64 {
        if self.is_rigid() || w <= 0.0 {
            return 0.0;
        }
        // Y(e^jw) summed over modes, as (re, im).
        let (c1, s1) = (w.cos(), -w.sin());
        let (c2, s2) = ((2.0 * w).cos(), -(2.0 * w).sin());
        let mut y = (0.0f64, 0.0f64);
        for m in &self.modes[..self.count] {
            let num = (m.b0 as f64 + m.b2 as f64 * c2, m.b2 as f64 * s2);
            let den =
                (1.0 + m.a1 as f64 * c1 + m.a2 as f64 * c2, m.a1 as f64 * s1 + m.a2 as f64 * s2);
            let d2 = den.0 * den.0 + den.1 * den.1;
            y.0 += (num.0 * den.0 + num.1 * den.1) / d2;
            y.1 += (num.1 * den.0 - num.0 * den.1) / d2;
        }
        // Reflection is -H with H = 1 - 2 Z_s Y / (1 + Y Z_total).
        let zt = self.z_total as f64;
        let zs = self.z[s] as f64;
        let den = (1.0 + y.0 * zt, y.1 * zt);
        let d2 = den.0 * den.0 + den.1 * den.1;
        let q = ((y.0 * den.0 + y.1 * den.1) / d2, (y.1 * den.0 - y.0 * den.1) / d2);
        let h = (1.0 - 2.0 * zs * q.0, -2.0 * zs * q.1);
        -h.1.atan2(h.0) / w
    }

    /// Bridge displacement of the last sample (mm).
    pub fn displacement(&self) -> f32 {
        self.y_b
    }

    /// Energy-like measure of the bridge state (for stability checks).
    pub fn state_energy(&self) -> f32 {
        self.modes[..self.count].iter().map(|m| m.s1 * m.s1 + m.s2 * m.s2).sum()
    }

    /// True if the bridge state went non-finite.
    pub fn is_broken(&self) -> bool {
        !self.y_b.is_finite() || self.modes[..self.count].iter().any(|m| !m.s1.is_finite())
    }

    /// A pluck sets the string's shape at once, and with it the bent string's static load on the
    /// saddle. A real pick bends the string over a moment before letting go, so the saddle
    /// never sees that load as a jump: the next sample becomes the reference (the magnetic
    /// pickups do the same, `PickupStage::string_excited`), and the load that shows in the
    /// sample after it is let in over [`PRELOAD_MS`]. A strike (`pluck` false: a tap, a
    /// hammer-on, a slap) starts from the string's rest shape and puts no static load on the
    /// saddle: the sample after the reference is already the moving wave.
    pub fn string_excited(&mut self, s: usize, pluck: bool) {
        if s < MAX_STRINGS {
            self.fresh[s] = if pluck { 2 } else { 3 };
        }
    }

    /// Clear per-string bridge state (when a single string is reset).
    pub fn reset_string(&mut self, s: usize) {
        if s < MAX_STRINGS {
            self.prev_diff[s] = 0.0;
            self.fresh[s] = 0;
            self.preload[s].clear();
        }
    }

    pub fn reset(&mut self) {
        self.prev_diff = [0.0; MAX_STRINGS];
        self.fresh = [0; MAX_STRINGS];
        for p in self.preload.iter_mut() {
            p.clear();
        }
        self.y_b = 0.0;
        for m in self.modes.iter_mut() {
            m.s1 = 0.0;
            m.s2 = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wingfret_instrument::BridgeMode;

    fn def(admittance: f32) -> BridgeDef {
        BridgeDef {
            admittance,
            modes: vec![
                BridgeMode { hz: 150.0, q: 20.0, weight: 1.0 },
                BridgeMode { hz: 420.0, q: 30.0, weight: 0.6 },
            ],
            piezo_trim_db: 0.0,
        }
    }

    #[test]
    fn mode_is_passive() {
        // Real part of the frequency response is never negative.
        let m = Mode::design(300.0, 10.0, 1.0, 48_000.0);
        for k in 1..400 {
            let w = std::f32::consts::PI * k as f32 / 400.0;
            let (c1, s1, c2, s2) = (w.cos(), -w.sin(), (2.0 * w).cos(), -(2.0 * w).sin());
            let num = (m.b0 + m.b2 * c2, m.b2 * s2);
            let den = (1.0 + m.a1 * c1 + m.a2 * c2, m.a1 * s1 + m.a2 * s2);
            let re = num.0 * den.0 + num.1 * den.1;
            assert!(re >= -1e-7, "w {w}: re {re}");
        }
    }

    #[test]
    fn rigid_bridge_inverts() {
        let mut b = Bridge::default();
        b.configure(&def(0.0), &[1.0; 6], 48_000.0);
        let mut inc = [0.0; MAX_STRINGS];
        let mut out = [0.0; MAX_STRINGS];
        inc[0] = 0.5;
        b.scatter(6, &inc, &mut out, &[0.0; MAX_STRINGS]);
        assert_eq!(out[0], -0.5);
        assert_eq!(out[1], 0.0);
    }

    #[test]
    fn moving_bridge_passes_energy_to_other_strings() {
        let mut b = Bridge::default();
        b.configure(&def(0.05), &[1.0; 6], 48_000.0);
        let mut inc = [0.0; MAX_STRINGS];
        let mut out = [0.0; MAX_STRINGS];
        let mut other = 0.0f32;
        for i in 0..4800 {
            inc[0] = (std::f32::consts::TAU * 150.0 * i as f32 / 48_000.0).sin();
            b.scatter(6, &inc, &mut out, &[0.0; MAX_STRINGS]);
            other = other.max(out[3].abs());
        }
        assert!(other > 1e-3, "{other}");
    }
}
