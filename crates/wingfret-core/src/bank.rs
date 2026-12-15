//! The bank-level string engine interface and its control types.

use crate::{Capacity, MAX_TAPS};
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};

/// How a string is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Termination {
    /// Open string (or capo): rigid reflection at the nut.
    #[default]
    Open,
    /// Pressed against a fret: rigid reflection.
    HardFret,
    /// Fingertip on a fretless board: soft, lossy reflection.
    Finger,
}

/// Fretting: sets the vibrating length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    /// Continuous fret position. 0 = open (or the capo fret); 5.3 = between frets (fretless).
    pub position_frets: f32,
    pub termination: Termination,
}

impl Stop {
    pub fn open() -> Self {
        Self { position_frets: 0.0, termination: Termination::Open }
    }
    pub fn fret(n: f32) -> Self {
        let termination = if n <= 0.0 { Termination::Open } else { Termination::HardFret };
        Self { position_frets: n.max(0.0), termination }
    }
}

/// Transition time for a control change. `ms == 0` is instant.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Glide {
    pub ms: f32,
    /// Move in whole-fret steps (a slide on a fretted neck); only meaningful for stops.
    pub stepped: bool,
}

impl Glide {
    pub const INSTANT: Glide = Glide { ms: 0.0, stepped: false };
    pub fn ms(ms: f32) -> Self {
        Self { ms, stepped: false }
    }
    pub fn stepped(ms: f32) -> Self {
        Self { ms, stepped: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExcitationKind {
    Pick { stiffness: f32 },
    Finger,
    Thumb,
    Pop,
    Tap,
    Hammer,
}

/// A pluck or strike.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Excitation {
    /// Metres from the bridge.
    pub position_m: f32,
    /// 0..1.
    pub velocity: f32,
    pub kind: ExcitationKind,
    pub contact_ms: f32,
}

impl Excitation {
    pub fn pick(position_m: f32, velocity: f32) -> Self {
        Self {
            position_m,
            velocity,
            kind: ExcitationKind::Pick { stiffness: 0.7 },
            contact_ms: 1.0,
        }
    }
}

/// A short burst of filtered noise driven into a string (pick scrape, finger squeak, release
/// thump). It travels on the string, so the string and the pickups shape it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseBurst {
    /// Where it enters, as a fraction of the vibrating length from the bridge.
    pub fraction: f32,
    /// Peak displacement driven per sample, millimetres.
    pub level_mm: f32,
    pub attack_ms: f32,
    /// Exponential decay time constant after the attack.
    pub decay_ms: f32,
    /// Hard end; the burst stops here even if it has not decayed.
    pub length_ms: f32,
    pub highpass_hz: f32,
    pub lowpass_hz: f32,
    /// Gate the noise into clicks at this rate (wound strings under a sliding finger); 0 = steady.
    pub pulse_hz: f32,
}

impl NoiseBurst {
    /// A steady band of noise, no pulses.
    pub fn band(
        fraction: f32,
        level_mm: f32,
        decay_ms: f32,
        highpass_hz: f32,
        lowpass_hz: f32,
    ) -> Self {
        Self {
            fraction,
            level_mm,
            attack_ms: 0.3,
            decay_ms,
            length_ms: decay_ms * 6.0,
            highpass_hz,
            lowpass_hz,
            pulse_hz: 0.0,
        }
    }
}

/// Extra damping on a string (note-off, finger mute, palm mute amount).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Damping {
    /// 0 = free, 1 = fully muted (note dies in about 50 ms).
    pub amount: f32,
}

/// Where each string is read, in metres from the bridge (per string, so angled pickups work).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Taps {
    pub count: usize,
    pub pos_m: [[f32; MAX_STRINGS]; MAX_TAPS],
}

impl Taps {
    /// One tap at the same position on every string.
    pub fn single(pos_m: f32) -> Self {
        let mut t = Self { count: 1, pos_m: [[0.0; MAX_STRINGS]; MAX_TAPS] };
        t.pos_m[0] = [pos_m; MAX_STRINGS];
        t
    }
}

/// Bank output buffers, allocated once.
#[derive(Debug, Clone)]
pub struct BankOutput {
    max_taps: usize,
    max_frames: usize,
    frames: usize,
    /// Displacement (mm) at each tap: `[string][tap][frame]`.
    taps: Vec<f32>,
    /// Sum of all strings' bridge forces (arbitrary units), per frame.
    bridge: Vec<f32>,
}

impl BankOutput {
    pub fn new(caps: &Capacity) -> Self {
        Self {
            max_taps: caps.max_taps,
            max_frames: caps.max_block,
            frames: 0,
            taps: vec![0.0; caps.max_strings * caps.max_taps * caps.max_block],
            bridge: vec![0.0; caps.max_block],
        }
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn max_frames(&self) -> usize {
        self.max_frames
    }

    #[inline]
    fn offset(&self, s: usize, t: usize) -> usize {
        (s * self.max_taps + t) * self.max_frames
    }

    pub fn tap(&self, s: usize, t: usize) -> &[f32] {
        let o = self.offset(s, t);
        &self.taps[o..o + self.frames]
    }

    pub fn bridge(&self) -> &[f32] {
        &self.bridge[..self.frames]
    }

    pub(crate) fn begin(&mut self, frames: usize) {
        assert!(frames <= self.max_frames, "block larger than capacity");
        self.frames = frames;
    }

    #[inline]
    pub(crate) fn set_tap(&mut self, s: usize, t: usize, i: usize, v: f32) {
        let o = self.offset(s, t);
        self.taps[o + i] = v;
    }

    #[inline]
    pub(crate) fn set_bridge(&mut self, i: usize, v: f32) {
        self.bridge[i] = v;
    }

    #[inline]
    pub(crate) fn add_bridge(&mut self, i: usize, v: f32) {
        self.bridge[i] += v;
    }

    /// Add `other` (the same block, another plane of the same strings) and scale the sum.
    pub(crate) fn mix(&mut self, other: &BankOutput, strings: usize, taps: usize, gain: f32) {
        debug_assert_eq!(self.frames, other.frames);
        for s in 0..strings {
            for t in 0..taps {
                let o = self.offset(s, t);
                let (a, b) = (&mut self.taps[o..o + self.frames], &other.taps[o..o + self.frames]);
                for (x, y) in a.iter_mut().zip(b) {
                    *x = (*x + y) * gain;
                }
            }
        }
        for (x, y) in self.bridge[..self.frames].iter_mut().zip(&other.bridge[..self.frames]) {
            *x = (*x + y) * gain;
        }
    }

    pub(crate) fn clear(&mut self, strings: usize, taps: usize) {
        for s in 0..strings {
            for t in 0..taps {
                let o = self.offset(s, t);
                self.taps[o..o + self.frames].fill(0.0);
            }
        }
        self.bridge[..self.frames].fill(0.0);
    }
}

/// Heavier strings, as measured on metal instruments (Ample Metal Eclipse, Hellrazer and Metal R
/// against Guitar VC, SC, TC, LP and Bass P): the partials from about 150 Hz to 1.2 kHz die about
/// a quarter sooner, the lowest and the highest ones alike. The loss corner moves down by this
/// factor ...
pub const HEAVY_CORNER_SCALE: f32 = 0.6;
/// ... and the low partials' decay lengthens by this one, to keep the lowest partials as they were.
pub const HEAVY_T60_LOW_SCALE: f32 = 1.08;
/// A thicker string tuned to the same pitch is stiffer (inharmonicity grows with the square of
/// the gauge).
pub const HEAVY_INHARMONICITY_SCALE: f32 = 1.3;
/// Gauge of the heavier set (about two sizes up): a pick holds it a little longer.
pub const HEAVY_GAUGE_SCALE: f32 = 1.15;

/// One plane of a string's vibration. A real string swings in two planes: across the frets
/// (what a magnetic pickup hears most, and what the bridge gives way to most, so it dies sooner)
/// and along them (weaker in the pickup, slower to die, a touch off in pitch because the bridge
/// holds it differently). Their sum is what makes partials beat slowly and notes fade fast at
/// first and slowly later. A bank plays one plane; [`crate::Banks`] runs two.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    /// Scales both decay times.
    pub t60_scale: f32,
    /// Scales the stiffness (inharmonicity), which moves each partial's beat rate apart.
    pub inharmonicity_scale: f32,
    /// Detune of the open strings, hertz (so every string's partials beat at about the same
    /// rates): each string takes this times a factor of its own between 0.6 and 1.4,
    /// alternately sharp and flat.
    pub detune_hz: f32,
    /// Highest partial the modal bank computes in this plane, hertz (the waveguide ignores it).
    pub max_hz: f32,
}

impl Default for Plane {
    fn default() -> Self {
        Self { t60_scale: 1.0, inharmonicity_scale: 1.0, detune_hz: 0.0, max_hz: f32::INFINITY }
    }
}

impl Plane {
    /// This plane's detune for string `s`, whose open pitch is `open_hz`, in semitones.
    pub(crate) fn detune_semis(&self, s: usize, open_hz: f32) -> f32 {
        // Fixed per string, spread without a pattern across the set.
        const SPREAD: [f32; 6] = [1.0, -0.7, 1.3, -1.1, 0.6, -1.4];
        let hz = self.detune_hz * SPREAD[s % SPREAD.len()];
        12.0 * (1.0 + hz / open_hz.max(10.0)).log2()
    }
}

/// The second plane at full "String Beating": its level against the first, how much longer it
/// rings, how far it is detuned (hertz, open string) and how much stiffer it behaves.
pub const SECOND_PLANE_LEVEL: f32 = 0.15;
pub const SECOND_PLANE_T60_SCALE: f32 = 1.3;
pub const SECOND_PLANE_DETUNE_HZ: f32 = 0.1;
pub const SECOND_PLANE_INHARMONICITY_SCALE: f32 = 1.06;
/// The modal bank's second plane stops here: above it the partials are faint and short-lived,
/// and their beating is not heard.
pub const SECOND_PLANE_MAX_HZ: f32 = 6000.0;
/// The first plane then dies this much sooner, so the note as a whole fades as before.
pub const FIRST_PLANE_T60_SCALE: f32 = 1.0;

/// A bank of strings sharing one bridge. Control calls take effect at the next processed sample;
/// callers split blocks at event times for sample accuracy.
pub trait StringBank {
    /// Allocate everything. Not real-time safe.
    fn prepare(&mut self, sample_rate: f32, caps: &Capacity);
    /// Load string data. Real-time safe (copies into fixed arrays); resets all strings.
    fn set_instrument(&mut self, inst: &InstrumentDef);
    /// Reference pitch (A4).
    fn set_reference_pitch(&mut self, a4_hz: f32);
    /// Capo fret; stop positions are measured from it.
    fn set_capo(&mut self, frets: f32);
    /// Fretting: vibrating length.
    fn set_stop(&mut self, s: usize, stop: Stop, glide: Glide);
    /// Bend, vibrato, whammy: pitch ratio from tension (wave speed). Length is unchanged.
    fn set_tension(&mut self, s: usize, ratio: f32, glide: Glide);
    fn excite(&mut self, s: usize, e: &Excitation);
    fn damp(&mut self, s: usize, d: &Damping);
    /// Unplayed string free to ring (false) or lightly hand-muted (true).
    fn set_idle_damping(&mut self, s: usize, muted: bool);
    /// Palm mute: the side of the picking hand resting on the string `position_m` from the
    /// bridge. `amount` 0 = off, 1 = heavily muted. A localized loss at that point plus a little
    /// extra high-frequency loss.
    fn set_palm_mute(&mut self, s: usize, amount: f32, position_m: f32);
    /// A light finger touch at `fraction` of the vibrating length from the bridge for `hold_ms`
    /// (harmonics: modes without a node there are damped). `amount` 0..1.
    fn touch(&mut self, s: usize, fraction: f32, amount: f32, hold_ms: f32);
    /// Move what string `s` is playing into its tail voice, which fades out over `fade_ms`, and
    /// leave the string at rest for a new note (no click when a string is played again).
    fn retake(&mut self, s: usize, fade_ms: f32);
    /// Put string `s` back at rest, leaving its tail voice (the fading old note) alone: a pluck
    /// replaced at the same instant never sounds.
    fn restart(&mut self, s: usize);
    /// Drive a noise burst into string `s`.
    fn inject(&mut self, s: usize, burst: &NoiseBurst);
    /// How easily strings hit the next fret (0 = only very hard playing, 1 = a lot of buzz).
    fn set_fret_buzz(&mut self, amount: f32);
    /// Heavier strings than the instrument's own (see [`HEAVY_CORNER_SCALE`]). Real-time safe;
    /// sounding notes glide to the new strings.
    fn set_heavy_strings(&mut self, heavy: bool);
    /// Constant damping on a string (user setting, 0..1), combined with the other damping.
    fn set_base_damping(&mut self, s: usize, amount: f32);
    /// Current transverse wave speed of string `s` (m/s): twice the vibrating length times the
    /// fundamental frequency. Pickups use it to turn their width into a time constant.
    fn wave_speed_mps(&self, s: usize) -> f32;
    /// Safety reset of one string.
    fn reset(&mut self, s: usize);
    /// Render `frames` samples. `taps` are metres from the bridge.
    fn process(&mut self, taps: &Taps, out: &mut BankOutput, frames: usize);
    /// True when the whole bank is silent (whole-instrument culling only).
    fn is_silent(&self) -> bool;
}
