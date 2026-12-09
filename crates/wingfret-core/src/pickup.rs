//! Magnetic pickups.
//!
//! A magnetic pickup's voltage follows string *velocity* over its magnetic window. Each coil reads
//! one tap of the string bank (position in metres from the bridge, per string so angled pickups
//! work); a humbucker is two coils side by side, summed. The window width (aperture) averages the
//! string over a few millimetres, which for travelling waves is a short time average: a lowpass at
//! about `0.44 * wave_speed / width`. The coil's inductance and the cable load make a resonant
//! lowpass. No body filter is applied: the body reaches the sound only through the strings.

use crate::MAX_TAPS;
use crate::bank::{BankOutput, Taps};
use crate::filters::{Biquad, OnePole};
use wingfret_instrument::{InstrumentDef, MAX_PICKUPS, MAX_STRINGS, PickupKind};

/// Selector positions, named from the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Selector {
    #[default]
    Bridge,
    BridgeMiddle,
    Middle,
    MiddleNeck,
    Neck,
}

impl Selector {
    pub const ALL: [Selector; 5] =
        [Self::Bridge, Self::BridgeMiddle, Self::Middle, Self::MiddleNeck, Self::Neck];

    /// Mix weight of each pickup (ordered from the bridge) for an instrument with `count`
    /// magnetic pickups. Combinations are wired in parallel, so active pickups are averaged.
    pub fn weights(self, count: usize) -> [f32; MAX_PICKUPS] {
        let mut w = [0.0; MAX_PICKUPS];
        let on: &[usize] = match (count, self) {
            (0, _) => &[],
            (1, _) => &[0],
            (2, Self::Bridge) => &[0],
            (2, Self::Neck) => &[1],
            (2, _) => &[0, 1],
            (_, Self::Bridge) => &[0],
            (_, Self::BridgeMiddle) => &[0, 1],
            (_, Self::Middle) => &[1],
            (_, Self::MiddleNeck) => &[1, 2],
            (_, Self::Neck) => &[2],
        };
        for &i in on {
            w[i] = 1.0 / on.len() as f32;
        }
        w
    }
}

/// User settings for the pickup section (from plugin parameters).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickupSettings {
    pub selector: Selector,
    /// Level of each pickup, ordered from the bridge (linear gain).
    pub levels: [f32; MAX_PICKUPS],
    /// Move each pickup toward the neck (positive) or bridge, metres.
    pub shifts_m: [f32; MAX_PICKUPS],
    /// Humbuckers use only their neck-side coil.
    pub coil_split: bool,
    /// Multiplies every coil's resonance Q.
    pub resonance_scale: f32,
}

impl Default for PickupSettings {
    fn default() -> Self {
        Self {
            selector: Selector::Bridge,
            levels: [1.0; MAX_PICKUPS],
            shifts_m: [0.0; MAX_PICKUPS],
            coil_split: false,
            resonance_scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    weight: f32,
    aperture_m: f32,
    resonance_hz: f32,
    q: f32,
    /// Tap indices of the coils (second is `usize::MAX` for one coil).
    taps: [usize; 2],
}

/// Pickup section: turns bank taps into one signal per string.
#[derive(Debug, Clone)]
pub struct PickupStage {
    fs: f32,
    n_strings: usize,
    slots: [Slot; MAX_PICKUPS],
    n_slots: usize,
    prev: [[f32; MAX_TAPS]; MAX_STRINGS],
    /// Tap moved or was reassigned: take its next sample as the new reference (no jump).
    fresh: [bool; MAX_TAPS],
    /// String was just excited: same, for every tap of that string.
    fresh_string: [bool; MAX_STRINGS],
    aperture: [[OnePole; MAX_PICKUPS]; MAX_STRINGS],
    coil: [[Biquad; MAX_PICKUPS]; MAX_STRINGS],
    /// Magnetic sensitivity of each string: thicker strings carry more steel through the field.
    sensitivity: [f32; MAX_STRINGS],
    /// Pickup indices of the instrument, ordered from the bridge.
    order: [usize; MAX_PICKUPS],
    n_magnetic: usize,
}

impl Default for PickupStage {
    fn default() -> Self {
        Self::new(48_000.0)
    }
}

impl PickupStage {
    pub fn new(fs: f32) -> Self {
        Self {
            fs,
            n_strings: 0,
            slots: [Slot::default(); MAX_PICKUPS],
            n_slots: 0,
            prev: [[0.0; MAX_TAPS]; MAX_STRINGS],
            fresh: [true; MAX_TAPS],
            fresh_string: [false; MAX_STRINGS],
            aperture: [[OnePole::default(); MAX_PICKUPS]; MAX_STRINGS],
            coil: [[Biquad::default(); MAX_PICKUPS]; MAX_STRINGS],
            sensitivity: [1.0; MAX_STRINGS],
            order: [0; MAX_PICKUPS],
            n_magnetic: 0,
        }
    }

    /// The string was just plucked or struck. An excitation sets the displaced shape at once, but
    /// a real pick or finger pulls the string slowly before letting go: the pickup must not see
    /// that step as a velocity impulse. The next sample becomes the reference instead.
    pub fn string_excited(&mut self, s: usize) {
        if s < MAX_STRINGS {
            self.fresh_string[s] = true;
        }
    }

    pub fn set_sample_rate(&mut self, fs: f32) {
        self.fs = fs;
        self.reset();
    }

    pub fn reset(&mut self) {
        for s in 0..MAX_STRINGS {
            self.reset_string(s);
        }
    }

    /// Clear one string's filters (after the string was reset).
    pub fn reset_string(&mut self, s: usize) {
        if s >= MAX_STRINGS {
            return;
        }
        self.prev[s] = [0.0; MAX_TAPS];
        for p in 0..MAX_PICKUPS {
            self.aperture[s][p].reset();
            self.coil[s][p].reset();
        }
    }

    /// Recompute taps and filters from the instrument and settings. Real-time safe; call when
    /// either changes (cheap enough to call every block).
    pub fn configure(&mut self, inst: &InstrumentDef, set: &PickupSettings, taps: &mut Taps) {
        self.n_strings = inst.strings.len().min(MAX_STRINGS);
        for (s, d) in inst.strings.iter().take(self.n_strings).enumerate() {
            self.sensitivity[s] = (d.gauge_in / REFERENCE_GAUGE_IN).sqrt();
        }
        // Magnetic pickups ordered by distance from the bridge (treble end).
        let mut order = [0usize; MAX_PICKUPS];
        let mut n = 0;
        for (i, p) in inst.pickups.iter().enumerate().take(MAX_PICKUPS) {
            if p.kind != PickupKind::Piezo {
                order[n] = i;
                n += 1;
            }
        }
        order[..n].sort_by(|&a, &b| inst.pickups[a].treble_m.total_cmp(&inst.pickups[b].treble_m));
        self.order = order;
        self.n_magnetic = n;
        let old = *taps;
        let weights = set.selector.weights(n);

        let mut t = 0;
        self.n_slots = 0;
        for (rank, &pi) in order[..n].iter().enumerate() {
            let weight = weights[rank] * set.levels[rank].max(0.0) * inst.pickups[pi].output;
            if weight <= 0.0 {
                continue;
            }
            let pu = &inst.pickups[pi];
            let two = pu.kind == PickupKind::Humbucker && !set.coil_split;
            let mut slot = Slot {
                weight,
                aperture_m: pu.aperture_m,
                resonance_hz: pu.resonance_hz,
                q: (pu.resonance_q * set.resonance_scale).clamp(0.2, 8.0),
                taps: [t, usize::MAX],
            };
            for s in 0..self.n_strings {
                let len = inst.strings[s].scale_length_m;
                let centre =
                    (inst.pickup_position_m(pi, s) + set.shifts_m[rank]).clamp(0.01, 0.45 * len);
                let half = 0.5 * pu.coil_spacing_m;
                if pu.kind == PickupKind::Humbucker {
                    // Split keeps the neck-side coil.
                    taps.pos_m[t][s] = if two { (centre - half).max(0.005) } else { centre + half };
                    if two {
                        taps.pos_m[t + 1][s] = centre + half;
                    }
                } else {
                    taps.pos_m[t][s] = centre;
                }
            }
            if two {
                slot.taps[1] = t + 1;
                t += 2;
            } else {
                t += 1;
            }
            let k = self.n_slots;
            self.slots[k] = slot;
            self.n_slots += 1;
            for s in 0..self.n_strings {
                self.coil[s][k].set_lowpass(
                    slot.resonance_hz as f64,
                    slot.q as f64,
                    self.fs as f64,
                );
            }
        }
        taps.count = t;
        for i in 0..t {
            let moved = i >= old.count
                || (0..self.n_strings).any(|s| (old.pos_m[i][s] - taps.pos_m[i][s]).abs() > 0.002);
            if moved {
                self.fresh[i] = true;
            }
        }
    }

    /// Update the aperture filters from the strings' current wave speeds (once per block).
    pub fn update_strings(&mut self, wave_speed_mps: &[f32]) {
        for s in 0..self.n_strings {
            let c = wave_speed_mps[s].max(1.0);
            for k in 0..self.n_slots {
                let fc = 0.443 * c / self.slots[k].aperture_m;
                self.aperture[s][k].set_cutoff(fc, self.fs);
            }
        }
    }

    /// Process one block: `out[s][i]` receives string `s`'s pickup signal (velocity, m/s scale).
    pub fn process(&mut self, bank: &BankOutput, out: &mut [[f32; PICKUP_BLOCK]; MAX_STRINGS]) {
        let frames = bank.frames();
        assert!(frames <= PICKUP_BLOCK);
        if frames > 0 {
            for t in 0..MAX_TAPS {
                if self.fresh[t] {
                    for s in 0..self.n_strings {
                        self.prev[s][t] = bank.tap(s, t).first().copied().unwrap_or(0.0);
                    }
                    self.fresh[t] = false;
                }
            }
            for s in 0..self.n_strings {
                if self.fresh_string[s] {
                    for t in 0..MAX_TAPS {
                        self.prev[s][t] = bank.tap(s, t).first().copied().unwrap_or(0.0);
                    }
                    self.fresh_string[s] = false;
                }
            }
        }
        for s in 0..self.n_strings {
            let to_mps = self.fs * 1e-3 * self.sensitivity[s];
            let o = &mut out[s];
            o[..frames].fill(0.0);
            for k in 0..self.n_slots {
                let slot = self.slots[k];
                let ta = bank.tap(s, slot.taps[0]);
                let tb =
                    if slot.taps[1] != usize::MAX { Some(bank.tap(s, slot.taps[1])) } else { None };
                let mut pa = self.prev[s][slot.taps[0]];
                let mut pb =
                    if slot.taps[1] != usize::MAX { self.prev[s][slot.taps[1]] } else { 0.0 };
                let ap = &mut self.aperture[s][k];
                let coil = &mut self.coil[s][k];
                for i in 0..frames {
                    let mut v = ta[i] - pa;
                    pa = ta[i];
                    if let Some(tb) = tb {
                        v += tb[i] - pb;
                        pb = tb[i];
                    }
                    o[i] += slot.weight * coil.process(ap.process(v * to_mps));
                }
                self.prev[s][slot.taps[0]] = pa;
                if slot.taps[1] != usize::MAX {
                    self.prev[s][slot.taps[1]] = pb;
                }
            }
        }
    }

    pub fn magnetic_count(&self) -> usize {
        self.n_magnetic
    }
}

/// String gauge with unit magnetic sensitivity. Sensitivity scales with the square root of gauge.
pub const REFERENCE_GAUGE_IN: f32 = 0.024;

/// Largest block the pickup stage processes at once.
pub const PICKUP_BLOCK: usize = 128;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_weights() {
        assert_eq!(Selector::Middle.weights(2)[..2], [0.5, 0.5]);
        assert_eq!(Selector::Neck.weights(3)[..3], [0.0, 0.0, 1.0]);
        assert_eq!(Selector::BridgeMiddle.weights(3)[..3], [0.5, 0.5, 0.0]);
        assert_eq!(Selector::Neck.weights(1)[0], 1.0);
    }
}
