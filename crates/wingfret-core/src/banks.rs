//! Both string banks behind one [`StringBank`], with the active one chosen at run time.
//!
//! Both are prepared up front, so switching never allocates. Control state (instrument, tuning,
//! stops, bends, damping, mutes) goes to both banks, so the other one is ready the moment it is
//! chosen; sound (plucks, noise, processing) only to the active one. Switching resets the new
//! bank's strings (what was ringing in the old one stops).
//!
//! Each model is there twice: the second copy plays the strings' other plane of vibration (see
//! [`Plane`]), a little detuned and longer-lived, and is added to the first. It only runs while
//! "string beating" is above 0.

use crate::bank::{
    BankOutput, Damping, Excitation, ExcitationKind, FIRST_PLANE_T60_SCALE, Glide, NoiseBurst,
    Plane, SECOND_PLANE_DETUNE_HZ, SECOND_PLANE_INHARMONICITY_SCALE, SECOND_PLANE_LEVEL,
    SECOND_PLANE_MAX_HZ, SECOND_PLANE_T60_SCALE, Stop, StringBank, Taps,
};
use crate::{Capacity, ModalBank, WaveguideBank};
use wingfret_instrument::InstrumentDef;

const SECOND_PLANE: Plane = Plane {
    t60_scale: SECOND_PLANE_T60_SCALE,
    inharmonicity_scale: SECOND_PLANE_INHARMONICITY_SCALE,
    detune_hz: SECOND_PLANE_DETUNE_HZ,
    max_hz: SECOND_PLANE_MAX_HZ,
};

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
    /// The strings' second plane, per model, and its block.
    wave2: WaveguideBank,
    modal2: ModalBank,
    out2: Option<BankOutput>,
    /// 0 = one plane only.
    beating: f32,
}

macro_rules! both {
    ($self:ident . $f:ident ( $($a:expr),* )) => {{
        $self.wave.$f($($a),*);
        $self.modal.$f($($a),*);
        $self.wave2.$f($($a),*);
        $self.modal2.$f($($a),*);
    }};
}

/// The active model's second plane, while it plays.
macro_rules! second {
    ($self:ident . $f:ident ( $($a:expr),* )) => {
        if $self.beating > 0.0 {
            match $self.kind {
                BankKind::Waveguide => $self.wave2.$f($($a),*),
                BankKind::Modal => $self.modal2.$f($($a),*),
            }
        }
    };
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

    /// Fit both open-string planes during engine construction, even if beating
    /// starts disabled. Never run this from a control change or audio callback.
    pub fn prepare_open_dispersion(&mut self) {
        self.wave.prepare_open_dispersion(&Plane::default());
        self.wave2.prepare_open_dispersion(&SECOND_PLANE);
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
            second!(self.reset(s));
        }
        self.wave.reset_bridge();
        self.wave2.reset_bridge();
    }

    /// How much of the strings' second plane plays (0..1): slow beating of the partials and a
    /// fade that is fast at first and slow later. 0 plays one plane, as before, at half the
    /// cost. Real-time safe.
    pub fn set_beating(&mut self, amount: f32) {
        let amount = amount.clamp(0.0, 1.0);
        if amount == self.beating {
            return;
        }
        let was_off = self.beating == 0.0;
        self.beating = amount;
        // The first plane dies sooner as the second, longer one comes in.
        let first =
            Plane { t60_scale: 1.0 + (FIRST_PLANE_T60_SCALE - 1.0) * amount, ..Plane::default() };
        self.wave.set_plane(first);
        self.modal.set_plane(first);
        let second = SECOND_PLANE;
        self.wave2.set_plane(second);
        self.modal2.set_plane(second);
        if was_off {
            // It sat out while off: start it silent.
            for s in 0..self.string_count() {
                self.wave2.reset(s);
                self.modal2.reset(s);
            }
            self.wave2.reset_bridge();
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
        self.wave2.disable_fret_buzz();
        self.modal2.disable_fret_buzz();
        self.out2 = Some(BankOutput::new(caps));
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
        // A pick or a finger sets the string swinging in both planes; a hammer, a tap, a
        // thumb or a pop drives it straight at the frets.
        if matches!(e.kind, ExcitationKind::Pick { .. } | ExcitationKind::Finger) {
            let e2 = Excitation { velocity: e.velocity * SECOND_PLANE_LEVEL * self.beating, ..*e };
            second!(self.excite(s, &e2));
        }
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
        second!(self.touch(s, fraction, amount, hold_ms));
    }
    fn retake(&mut self, s: usize, fade_ms: f32) {
        active!(self.retake(s, fade_ms));
        second!(self.retake(s, fade_ms));
    }
    fn restart(&mut self, s: usize) {
        active!(self.restart(s));
        second!(self.restart(s));
    }
    fn inject(&mut self, s: usize, burst: &NoiseBurst) {
        active!(self.inject(s, burst));
    }
    fn set_fret_buzz(&mut self, amount: f32) {
        // The second plane swings along the frets, not into them.
        self.wave.set_fret_buzz(amount);
        self.modal.set_fret_buzz(amount);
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
        if self.beating > 0.0
            && let Some(out2) = self.out2.as_mut()
        {
            match self.kind {
                BankKind::Waveguide => self.wave2.process(taps, out2, frames),
                BankKind::Modal => self.modal2.process(taps, out2, frames),
            }
            // Both planes start in step, so their sum is scaled back to one plane's level.
            let gain = 1.0 / (1.0 + SECOND_PLANE_LEVEL * self.beating);
            let n = self.wave.string_count();
            out.mix(out2, n, taps.count.min(crate::MAX_TAPS), gain);
        }
    }
    fn is_silent(&self) -> bool {
        active!(self.is_silent())
            && (self.beating == 0.0
                || match self.kind {
                    BankKind::Waveguide => self.wave2.is_silent(),
                    BankKind::Modal => self.modal2.is_silent(),
                })
    }
}

#[test]
fn first_pluck_reuses_matching_open_fits_on_both_planes() {
    for text in [
        include_str!("../../../instruments/wren.toml"),
        include_str!("../../../instruments/noctule.toml"),
        include_str!("../../../instruments/vesper.toml"),
    ] {
        let inst = wingfret_instrument::parse(text).unwrap().def;
        for rate in [48_000.0, 96_000.0] {
            let caps = Capacity::for_rate(128, rate);
            let mut out = BankOutput::new(&caps);
            for (prepare, capo, expected) in [(false, 0.0, 1), (true, 0.0, 0), (true, 3.0, 1)] {
                let mut bank = Banks::new();
                bank.prepare(rate, &caps);
                bank.set_instrument(&inst);
                if prepare {
                    bank.prepare_open_dispersion();
                }
                // Beating may be enabled after preparation. Every open string
                // participates in bridge coupling, even on a single pluck.
                bank.set_beating(1.0);
                bank.set_capo(capo);
                bank.excite(0, &Excitation::pick(0.09, 1.0));
                bank.process(&Taps::single(0.1), &mut out, 32);
                for plane in [&bank.wave, &bank.wave2] {
                    for &count in &plane.live_fits[..inst.strings.len()] {
                        assert_eq!(count, expected, "rate {rate}, prepared {prepare}, capo {capo}");
                    }
                }
            }
        }
    }
}
