//! Seeded variation between strikes: small, bounded, zero-mean changes of strength, pluck
//! position and pick stiffness, so that a repeated note is not the same sound twice.
//!
//! Every value is a pure function of the prepare seed, the epoch (zero after a reset, the song
//! position after a transport jump), the index of the course attack since then, and the member.
//! Nothing is drawn from a running generator, so a body knock, a refused note or the way the
//! host cuts its blocks cannot move a later strike's variation. Timing is never varied.

/// The largest change of strike strength at full amount, in dB either way.
pub const STRENGTH_DB: f32 = 1.5;
/// The largest move of the pluck position at full amount, in metres either way.
///
/// Small on purpose. The two strings of a pair take their own positions, and on the unison
/// B course of the twelve-string the default pair delay of 2 ms is 177.8 degrees of the
/// fundamental (246.94 Hz, 96 samples at 48 kHz), next to cancellation, so small differences
/// between the two strikes are heard as level: the fundamental of that course moved by 8.0 dB
/// at 8 mm and 4.1 dB at 4 mm, against 2.1 dB at 2 mm, where the strength range accounts for
/// nearly all of it. Wider ranges are a listening question; a pair could then share one draw.
///
/// The notches matter less than they look. The default pluck position lies within a
/// centimetre of a node of partial 5 on a guitar and of partial 3 on a concert ukulele, and at
/// 8 mm those partials jumped by 10 to 30 dB, but they lie 21 to 30 dB under the fundamental.
pub const POSITION_M: f32 = 0.002;
/// The largest change of pick stiffness at full amount, either way.
pub const STIFFNESS: f32 = 0.08;

/// What one course attack captured: enough to derive every member's variation later, when a
/// delayed partner strikes, without reading the control or a counter again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Captured {
    /// The control's value at the attack, 0 to 1.
    pub amount: f32,
    pub seed: u64,
    pub epoch: u64,
    /// Index of the course attack since the reset or jump.
    pub index: u64,
}

impl Captured {
    pub const NONE: Captured = Captured { amount: 0.0, seed: 0, epoch: 0, index: 0 };

    /// Strength multiplier, shared by the members of a pair: one hand strikes both strings.
    pub fn strength_gain(&self) -> f32 {
        if self.amount == 0.0 {
            return 1.0;
        }
        let db = self.amount * STRENGTH_DB * self.draw(Salt::Strength, 0);
        10f32.powf(db / 20.0)
    }

    /// Added to the pick stiffness, shared by the members of a pair.
    pub fn stiffness_offset(&self) -> f32 {
        if self.amount == 0.0 {
            return 0.0;
        }
        self.amount * STIFFNESS * self.draw(Salt::Stiffness, 0)
    }

    /// Added to the pluck position of one member, in metres. Each string of a pair is met at
    /// its own place.
    pub fn position_offset_m(&self, member: u8) -> f32 {
        if self.amount == 0.0 {
            return 0.0;
        }
        self.amount * POSITION_M * self.draw(Salt::Position, member)
    }

    /// Triangular on -1..1 with zero mean: the difference of two uniform halves of one hash.
    fn draw(&self, salt: Salt, member: u8) -> f32 {
        let mut z = self.seed
            ^ self.epoch.wrapping_mul(0xD6E8_FEB8_6659_FD93)
            ^ self.index.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ ((salt as u64) << 56)
            ^ (u64::from(member) << 48);
        // SplitMix64's finaliser, applied twice so that neighbouring indices do not correlate.
        for _ in 0..2 {
            z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
        }
        let unit = |bits: u64| (bits & 0xFF_FFFF) as f32 / 16_777_216.0;
        unit(z >> 40) - unit(z >> 8)
    }
}

#[derive(Clone, Copy)]
enum Salt {
    Strength = 1,
    Stiffness = 2,
    Position = 3,
}
