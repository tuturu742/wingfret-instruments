//! Both string banks behind one [`StringBank`], with the active one chosen at run time.
//!
//! Both are prepared up front, so switching never allocates. Control state (instrument, tuning,
//! stops, bends, damping, mutes) goes to both banks, so the other one is ready the moment it is
//! chosen; sound (plucks, noise, processing) only to the active one. Switching resets the new
//! bank's strings (what was ringing in the old one stops).

use crate::bank::{BankOutput, Damping, Excitation, Glide, NoiseBurst, Stop, StringBank, Taps};
use crate::{Capacity, ModalBank, WaveguideBank};
use wingfret_instrument::InstrumentDef;

/// Which string model plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BankKind {
    /// Digital waveguide (the default): cheap, with bridge coupling and sympathetic ringing.
    #[default]
    Waveguide,
    /// Modal resonators: exact tuning and decay of every partial; rigid bridge.
    Modal,
}

#[derive(Debug, Clone, Default)]
pub struct Banks {
    kind: BankKind,
    wave: WaveguideBank,
    modal: ModalBank,
}

macro_rules! both {
    ($self:ident . $f:ident ( $($a:expr),* )) => {{
        $self.wave.$f($($a),*);
        $self.modal.$f($($a),*);
    }};
}

macro_rules! active {
    ($self:ident . $f:ident ( $($a:expr),* )) => {
        match $self.kind {
            BankKind::Waveguide => $self.wave.$f($($a),*),
            BankKind::Modal => $self.modal.$f($($a),*),
        }
    };
}

impl Banks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn kind(&self) -> BankKind {
        self.kind
    }

    /// Choose the playing bank. Real-time safe.
    pub fn set_kind(&mut self, kind: BankKind) {
        if kind == self.kind {
            return;
        }
        self.kind = kind;
        let n = self.string_count();
        for s in 0..n {
            active!(self.reset(s));
        }
    }

    pub fn string_count(&self) -> usize {
        self.wave.string_count()
    }

    pub fn vibrating_length_m(&self, s: usize) -> f32 {
        active!(self.vibrating_length_m(s))
    }

    pub fn target_hz(&self, s: usize) -> f32 {
        active!(self.target_hz(s))
    }

    pub fn resets(&self, s: usize) -> u32 {
        active!(self.resets(s))
    }

    /// Test hook: overwrite part of string `s`'s state in the active bank (to inject NaN).
    #[doc(hidden)]
    pub fn poke(&mut self, s: usize, v: f32) {
        match self.kind {
            BankKind::Waveguide => self.wave.poke(s, v),
            BankKind::Modal => self.modal.poke(s, v),
        }
    }

    pub fn waveguide(&self) -> &WaveguideBank {
        &self.wave
    }

    pub fn modal(&self) -> &ModalBank {
        &self.modal
    }
}

impl StringBank for Banks {
    fn prepare(&mut self, sample_rate: f32, caps: &Capacity) {
        both!(self.prepare(sample_rate, caps));
    }
    fn set_instrument(&mut self, inst: &InstrumentDef) {
        both!(self.set_instrument(inst));
    }
    fn set_reference_pitch(&mut self, a4_hz: f32) {
        both!(self.set_reference_pitch(a4_hz));
    }
    fn set_capo(&mut self, frets: f32) {
        both!(self.set_capo(frets));
    }
    fn set_stop(&mut self, s: usize, stop: Stop, glide: Glide) {
        both!(self.set_stop(s, stop, glide));
    }
    fn set_tension(&mut self, s: usize, ratio: f32, glide: Glide) {
        both!(self.set_tension(s, ratio, glide));
    }
    fn excite(&mut self, s: usize, e: &Excitation) {
        active!(self.excite(s, e));
    }
    fn damp(&mut self, s: usize, d: &Damping) {
        both!(self.damp(s, d));
    }
    fn set_idle_damping(&mut self, s: usize, muted: bool) {
        both!(self.set_idle_damping(s, muted));
    }
    fn set_palm_mute(&mut self, s: usize, amount: f32, position_m: f32) {
        both!(self.set_palm_mute(s, amount, position_m));
    }
    fn touch(&mut self, s: usize, fraction: f32, amount: f32, hold_ms: f32) {
        active!(self.touch(s, fraction, amount, hold_ms));
    }
    fn retake(&mut self, s: usize, fade_ms: f32) {
        active!(self.retake(s, fade_ms));
    }
    fn restart(&mut self, s: usize) {
        active!(self.restart(s));
    }
    fn inject(&mut self, s: usize, burst: &NoiseBurst) {
        active!(self.inject(s, burst));
    }
    fn set_fret_buzz(&mut self, amount: f32) {
        both!(self.set_fret_buzz(amount));
    }
    fn set_heavy_strings(&mut self, heavy: bool) {
        both!(self.set_heavy_strings(heavy));
    }
    fn set_base_damping(&mut self, s: usize, amount: f32) {
        both!(self.set_base_damping(s, amount));
    }
    fn wave_speed_mps(&self, s: usize) -> f32 {
        active!(self.wave_speed_mps(s))
    }
    fn reset(&mut self, s: usize) {
        both!(self.reset(s));
    }
    fn process(&mut self, taps: &Taps, out: &mut BankOutput, frames: usize) {
        match self.kind {
            BankKind::Waveguide => self.wave.process(taps, out, frames),
            BankKind::Modal => self.modal.process(taps, out, frames),
        }
    }
    fn is_silent(&self) -> bool {
        active!(self.is_silent())
    }
}
