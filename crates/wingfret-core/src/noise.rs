//! Noise sources driven into the strings: a small seeded generator and a filtered,
//! enveloped burst voice. Real-time safe and deterministic.

use crate::bank::NoiseBurst;

/// Xorshift32 generator: cheap, deterministic, good enough for audio noise.
#[derive(Debug, Clone, Copy)]
pub struct Rng(u32);

impl Default for Rng {
    fn default() -> Self {
        Self(0x9E37_79B9)
    }
}

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// Uniform in [-1, 1).
    #[inline]
    pub fn bipolar(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (2.0 / 16_777_216.0) - 1.0
    }
}

/// One noise burst being played into a string.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoiseVoice {
    pub fraction: f32,
    level: f32,
    attack_step: f32,
    decay: f32,
    env: f32,
    attacking: bool,
    left: u32,
    hp_a: f32,
    hp_x: f32,
    hp_y: f32,
    lp_a: f32,
    lp_y: f32,
    pulse_step: f32,
    pulse_phase: f32,
    rng: Rng,
}

impl NoiseVoice {
    pub fn start(&mut self, b: &NoiseBurst, fs: f32, seed: u32) {
        let ms = fs * 0.001;
        self.fraction = b.fraction.clamp(0.01, 0.99);
        self.level = b.level_mm.clamp(0.0, 1.0);
        let attack = (b.attack_ms.max(0.0) * ms).max(1.0);
        self.attack_step = 1.0 / attack;
        self.decay = (-1.0 / (b.decay_ms.max(0.05) * ms)).exp();
        self.env = 0.0;
        self.attacking = true;
        self.left = (b.length_ms.max(0.0) * ms) as u32;
        let w = |hz: f32| (-std::f32::consts::TAU * (hz / fs).clamp(0.0, 0.49)).exp();
        self.hp_a = w(b.highpass_hz.max(1.0));
        self.lp_a = w(b.lowpass_hz.max(20.0));
        self.hp_x = 0.0;
        self.hp_y = 0.0;
        self.lp_y = 0.0;
        self.pulse_step = b.pulse_hz.max(0.0) / fs;
        self.pulse_phase = 0.0;
        self.rng = Rng::new(seed);
    }

    #[inline]
    pub fn active(&self) -> bool {
        self.left > 0
    }

    /// Next sample (mm).
    #[inline]
    pub fn tick(&mut self) -> f32 {
        if self.left == 0 {
            return 0.0;
        }
        self.left -= 1;
        if self.attacking {
            self.env += self.attack_step;
            if self.env >= 1.0 {
                self.env = 1.0;
                self.attacking = false;
            }
        } else {
            self.env *= self.decay;
        }
        let x = self.rng.bipolar();
        // One-pole highpass then one-pole lowpass.
        let hp = self.hp_a * (self.hp_y + x - self.hp_x);
        self.hp_x = x;
        self.hp_y = hp;
        self.lp_y = hp + self.lp_a * (self.lp_y - hp);
        let mut gate = 1.0;
        if self.pulse_step > 0.0 {
            self.pulse_phase += self.pulse_step;
            if self.pulse_phase >= 1.0 {
                self.pulse_phase -= 1.0;
            }
            // Short click at the start of each period.
            gate = if self.pulse_phase < 0.2 { 1.0 - self.pulse_phase * 5.0 } else { 0.05 };
        }
        if self.left == 0 {
            self.env = 0.0;
        }
        self.lp_y * self.env * self.level * gate
    }

    pub fn stop(&mut self) {
        self.left = 0;
        self.env = 0.0;
    }
}

/// 32-bit mix of several values (for seeding from note data).
pub fn hash(parts: &[u32]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for &p in parts {
        h ^= p;
        h = h.wrapping_mul(0x0100_0193);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_ends_and_is_bounded() {
        let mut v = NoiseVoice::default();
        v.start(&NoiseBurst::band(0.5, 0.1, 2.0, 500.0, 6000.0), 48_000.0, 7);
        let mut peak = 0.0f32;
        let mut n = 0;
        while v.active() {
            peak = peak.max(v.tick().abs());
            n += 1;
        }
        assert!(n > 0 && n <= 48 * 12 + 1, "{n}");
        assert!(peak > 0.0 && peak <= 0.1, "{peak}");
        assert_eq!(v.tick(), 0.0);
    }

    #[test]
    fn same_seed_same_noise() {
        let b = NoiseBurst::band(0.5, 0.1, 2.0, 500.0, 6000.0);
        let (mut a, mut c) = (NoiseVoice::default(), NoiseVoice::default());
        a.start(&b, 48_000.0, 3);
        c.start(&b, 48_000.0, 3);
        for _ in 0..100 {
            assert_eq!(a.tick(), c.tick());
        }
    }
}
