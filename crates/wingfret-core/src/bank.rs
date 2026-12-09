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
        (s * MAX_TAPS + t) * self.max_frames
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
