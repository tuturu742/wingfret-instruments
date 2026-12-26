//! Bidirectional digital waveguide string bank.
//!
//! Each string is one circular delay loop that holds both travelling waves, unfolded: the
//! right-going wave runs from the bridge (delay 1) to the nut (delay `M = n_line / 2`), then the
//! left-going wave runs back to the bridge (delay `n_line`). The nut inversion is folded away, so
//! cells in the second half store the *negated* left-going wave. Displacement at a point `x` is
//! therefore `cell(right) - cell(left)`, and excitation adds to the first half and subtracts from
//! the second.
//!
//! Vibrating length comes only from the stop (fretting); tension (bend, vibrato, whammy) changes
//! wave speed. Both set the loop delay; positions are converted to fractions of the current length,
//! so taps and the pick stay physically fixed through a bend.
//!
//! The loss filter and the bridge junction sit at the bridge end of the loop, inside the
//! per-sample loop over all strings. The stiffness dispersion sits at the other end, at the
//! fold (the nut or the fret): each sample, the cell that crosses the fold is run through the
//! allpass cascade in place. A stiff bass string needs a long dispersion delay (see
//! [`DISPERSION_BUDGET`](crate::filters::DISPERSION_BUDGET)), and points inside it are not
//! represented: at the bridge that swallowed the bridge pickup on low strings, while near the
//! stop only a hammer-on, the next-fret contact and a harmonic touch fall there (they move to
//! the edge of the represented string, or to the mirror node).

use crate::bank::{
    BankOutput, Damping, Excitation, ExcitationKind, Glide, HEAVY_CORNER_SCALE, HEAVY_GAUGE_SCALE,
    HEAVY_INHARMONICITY_SCALE, HEAVY_T60_LOW_SCALE, NoiseBurst, Plane, Stop, StringBank, Taps,
    Termination,
};
use crate::bridge::Bridge;
use crate::delay::DelayLine;
use crate::filters::{
    Dispersion, DispersionDesign, LossCoefs, LossFilter, MAX_ALLPASS, design_dispersion,
};
use crate::noise::{NoiseVoice, hash};
use crate::pitch::{midi_to_hz, stop_length_m};
use crate::{Capacity, MAX_TAPS};
use std::f64::consts::PI;
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};

/// Samples between loop-filter coefficient updates.
pub(crate) const CHUNK: usize = 32;
/// Time for damping changes (release mutes, idle mutes) to take full effect.
pub(crate) const DAMP_RAMP_MS: f32 = 15.0;
/// Peak pluck displacement at velocity 1, millimetres.
pub(crate) const PLUCK_MM: f32 = 2.5;
/// A string whose displacement exceeds this (mm) has gone unstable and is reset.
pub(crate) const RESET_LIMIT_MM: f32 = 50.0;
/// Mean-square displacement (mm^2) below which a string counts as silent.
pub(crate) const SILENCE_MS: f32 = 1.0e-14;
/// Damping amount applied to idle strings that are hand-muted.
pub(crate) const IDLE_MUTE_AMOUNT: f32 = 0.15;
/// Pitch change (semitones) after which the dispersion filter is redesigned.
const DISPERSION_REDESIGN_SEMIS: f32 = 0.15;
/// Smallest loop delay the reads support.
const MIN_LOOP: f32 = 6.0;
/// Most cells the fold may catch up in one sample when the loop shortens quickly.
const FOLD_CATCH_UP: usize = 64;
/// Noise bursts that can play on one string at once.
const NOISE_VOICES: usize = 2;
/// Mean-square displacement (mm^2) above which a retaken string's old note gets a tail voice.
pub(crate) const TAIL_MIN_MS: f32 = 1.0e-8;
/// Distance of the next fret from the stop, as a fraction of the vibrating length (one fret).
pub(crate) const NEXT_FRET_FRAC: f32 = 0.0561;
/// Clearance at the next fret relative to the static action there, with the buzz control at 0.
pub(crate) const BUZZ_CLEARANCE_MAX: f32 = 4.5;
/// Clearance under a slapped or popped string where it was struck, relative to the static
/// height of the string above the frets there: below 1 because the strike drives the string
/// into the frets.
pub(crate) const SLAP_CLEARANCE: f32 = 0.6;
/// How long after a slap or pop the string can hit the frets (the clank is in the attack; after
/// it the string rings clear of them).
pub(crate) const SLAP_CONTACT_MS: f32 = 40.0;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Ramp {
    pub(crate) cur: f32,
    pub(crate) target: f32,
    step: f32,
    pub(crate) left: u32,
}

impl Ramp {
    pub(crate) fn set(&mut self, target: f32, samples: u32) {
        self.target = target;
        if samples == 0 {
            self.cur = target;
            self.left = 0;
        } else {
            self.step = (target - self.cur) / samples as f32;
            self.left = samples;
        }
    }

    #[inline]
    pub(crate) fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.cur = if self.left == 0 { self.target } else { self.cur + self.step };
        }
        self.cur
    }

    pub(crate) fn snap(&mut self) {
        self.cur = self.target;
        self.left = 0;
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct StringParams {
    open_note: f32,
    scale_m: f32,
    b_open: f32,
    t60_low: f32,
    t60_high: f32,
    loss_corner_hz: f32,
    intonation_cents: f32,
    max_stages: usize,
    /// String diameter, metres.
    gauge_m: f32,
}

impl StringParams {
    /// These strings, or a heavier set of them.
    fn strings(self, heavy: bool) -> Self {
        if !heavy {
            return self;
        }
        Self {
            b_open: self.b_open * HEAVY_INHARMONICITY_SCALE,
            t60_low: self.t60_low * HEAVY_T60_LOW_SCALE,
            loss_corner_hz: self.loss_corner_hz * HEAVY_CORNER_SCALE,
            gauge_m: self.gauge_m * HEAVY_GAUGE_SCALE,
            ..self
        }
    }

    /// String `s` as it swings in `plane`.
    fn in_plane(self, plane: &Plane, s: usize) -> Self {
        Self {
            open_note: self.open_note + plane.detune_semis(s, midi_to_hz(self.open_note, 440.0)),
            b_open: self.b_open * plane.inharmonicity_scale,
            t60_low: self.t60_low * plane.t60_scale,
            t60_high: self.t60_high * plane.t60_scale,
            ..self
        }
    }
}

/// A voice is rebuilt when the sample rate changes. The remaining inputs
/// to the fit must match exactly, including detuning and string stiffness.
#[derive(Debug, Clone, Copy, PartialEq)]
struct DispersionInputs {
    b: f64,
    hz: f64,
    stages: usize,
}

impl DispersionInputs {
    fn fit(self, fs: f64) -> DispersionDesign {
        design_dispersion(self.b, self.hz, fs, self.stages, fs / self.hz)
    }
}

#[derive(Debug, Clone)]
struct Voice {
    line: DelayLine,
    disp: Dispersion,
    loss: LossFilter,
    /// Fret position relative to the capo.
    stop: Ramp,
    /// Tension pitch offset, semitones.
    bend: Ramp,
    termination: Termination,
    stop_stepped: bool,
    /// Slap or pop: the string hits the frets where it was struck (fraction of the vibrating
    /// length from the bridge) until the next pluck; 0 = off.
    slap_frac: f32,
    /// Samples left in which the slapped string can still hit the frets.
    slap_left: u32,
    damping: f32,
    /// Damping in effect: follows `target_damping()` over [`DAMP_RAMP_MS`] so the loss
    /// filter's phase (and with it the read point) never jumps on a loud string.
    damping_cur: f32,
    /// Samples since the damping ramp started; it steps every [`CHUNK`] samples from the change
    /// (not from the block start), so playback is the same however the host splits blocks.
    ramp_ctr: u32,
    base_damping: f32,
    palm: f32,
    palm_pos_m: f32,
    /// Junction transmission at the palm (1 = no palm), and the palm's fraction of the length.
    palm_alpha: f32,
    palm_frac: f32,
    idle_muted: bool,
    dirty: bool,
    coef_semis: f32,
    disp_semis: f32,
    open_fit: Option<(DispersionInputs, DispersionDesign)>,
    disp_design: DispersionDesign,
    disp_valid: bool,
    /// Loop filter delays at partial 1: all of them, the bridge end's (loss, junction) and the
    /// fold's (dispersion), samples.
    filt_delay: f32,
    /// The bridge-end delay the read point and the position map use: follows `bridge_delay` at
    /// [`DELAY_COMP_SPEED`] on a sounding string.
    bridge_comp: f32,
    bridge_delay: f32,
    /// The dispersion's delay the loop is tuned for now: it follows the filter's coefficient
    /// ramp to `fold_delay_target` over the same samples. Taken at once, a redesign (every fret
    /// of a hammer-on or slide) moved the bridge's read point by up to 16 cells in one sample,
    /// a click (the bass's piezo).
    fold_delay: f32,
    fold_delay_target: f32,
    fold_ramp_left: u32,
    /// Cell index (after a push) from which cells have passed the fold's dispersion; 0: not set.
    fold: usize,
    n_line: f32,
    resets: u32,
    /// Mean-square displacement over the last block.
    level: f32,
    /// Touch junction (harmonics): transmission, fraction from the bridge, samples left.
    touch_alpha: f32,
    touch_frac: f32,
    touch_left: u32,
    /// Dashpot states of the palm and the touching finger.
    palm_damper: Damper,
    touch_damper: Damper,
    noise: [NoiseVoice; NOISE_VOICES],
    noise_seed: u32,
    tail: Tail,
}

/// The previous note of a retaken string, fading out on its own loop.
#[derive(Debug, Clone)]
struct Tail {
    line: DelayLine,
    disp: Dispersion,
    loss: LossFilter,
    n_line: f32,
    map: LoopMap,
    fold: usize,
    tap_frac: [f32; MAX_TAPS],
    left: u32,
    len: u32,
}

impl Tail {
    fn new(len: usize) -> Self {
        Self {
            line: DelayLine::new(len),
            disp: Dispersion::default(),
            loss: LossFilter::default(),
            n_line: MIN_LOOP,
            map: LoopMap::new(MIN_LOOP, 0.0, 0.0, fold_index(MIN_LOOP)),
            fold: fold_index(MIN_LOOP),
            tap_frac: [0.0; MAX_TAPS],
            left: 0,
            len: 1,
        }
    }

    /// Smooth fade from 1 to 0.
    #[inline]
    fn gain(&self) -> f32 {
        let x = self.left as f32 / self.len as f32;
        x * x * (3.0 - 2.0 * x)
    }
}

impl Voice {
    fn new(len: usize) -> Self {
        Self {
            line: DelayLine::new(len),
            disp: Dispersion::default(),
            loss: LossFilter::default(),
            stop: Ramp::default(),
            bend: Ramp::default(),
            termination: Termination::Open,
            slap_frac: 0.0,
            slap_left: 0,
            stop_stepped: false,
            damping: 0.0,
            damping_cur: 0.0,
            ramp_ctr: 0,
            base_damping: 0.0,
            palm: 0.0,
            palm_pos_m: 0.015,
            palm_alpha: 1.0,
            palm_frac: 0.0,
            idle_muted: false,
            dirty: true,
            coef_semis: 0.0,
            disp_semis: 0.0,
            open_fit: None,
            disp_design: DispersionDesign::NONE,
            disp_valid: false,
            filt_delay: 0.0,
            bridge_comp: 0.0,
            bridge_delay: 0.0,
            fold_delay: 0.0,
            fold_delay_target: 0.0,
            fold_ramp_left: 0,
            fold: 0,
            n_line: MIN_LOOP,
            resets: 0,
            level: 0.0,
            touch_alpha: 1.0,
            touch_frac: 0.5,
            touch_left: 0,
            palm_damper: Damper::default(),
            touch_damper: Damper::default(),
            noise: [NoiseVoice::default(); NOISE_VOICES],
            noise_seed: 1,
            tail: Tail::new(len),
        }
    }

    fn clear(&mut self) {
        self.line.clear();
        self.fold = 0;
        self.disp.reset();
        self.loss.reset();
        self.dirty = true;
        self.disp_valid = false;
        self.level = 0.0;
        self.touch_left = 0;
        self.slap_left = 0;
        self.palm_damper = Damper::default();
        self.touch_damper = Damper::default();
        for n in self.noise.iter_mut() {
            n.stop();
        }
        self.tail.left = 0;
        self.tail.line.clear();
    }

    fn target_damping(&self) -> f32 {
        let idle = if self.idle_muted { IDLE_MUTE_AMOUNT } else { 0.0 };
        self.damping.max(idle).max(self.base_damping)
    }

    fn damping_amount(&self) -> f32 {
        self.damping_cur
    }
}

/// The waveguide implementation of [`StringBank`].
#[derive(Debug, Clone)]
pub struct WaveguideBank {
    #[cfg(test)]
    pub(crate) live_fits: [usize; MAX_STRINGS],
    fs: f32,
    a4_hz: f32,
    capo: f32,
    n: usize,
    delay_len: usize,
    params: [StringParams; MAX_STRINGS],
    /// The instrument's own strings; `params` are these or a heavier set.
    base: [StringParams; MAX_STRINGS],
    heavy: bool,
    plane: Plane,
    open_hz: [f32; MAX_STRINGS],
    voices: Vec<Voice>,
    bridge: Bridge,
    silent: bool,
    pending: bool,
    tap_frac: [[f32; MAX_TAPS]; MAX_STRINGS],
    action_mm: f32,
    fretted_decay_per_khz: f32,
    bridge_admittance: f32,
    bridge_modes: [wingfret_instrument::BridgeMode; wingfret_instrument::MAX_BRIDGE_MODES],
    bridge_mode_count: usize,
    impedance: [f32; MAX_STRINGS],
    /// Collision clearance at the next fret per mm of action; infinite = off.
    buzz_clearance: f32,
}

impl Default for WaveguideBank {
    fn default() -> Self {
        Self::new()
    }
}

impl WaveguideBank {
    pub fn new() -> Self {
        Self {
            #[cfg(test)]
            live_fits: [0; MAX_STRINGS],
            fs: 48_000.0,
            a4_hz: 440.0,
            capo: 0.0,
            n: 0,
            delay_len: 0,
            params: [StringParams::default(); MAX_STRINGS],
            base: [StringParams::default(); MAX_STRINGS],
            heavy: false,
            plane: Plane::default(),
            open_hz: [0.0; MAX_STRINGS],
            voices: Vec::new(),
            bridge: Bridge::default(),
            silent: true,
            pending: false,
            tap_frac: [[0.0; MAX_TAPS]; MAX_STRINGS],
            action_mm: 1.8,
            fretted_decay_per_khz: 0.0,
            bridge_admittance: 0.0,
            bridge_modes: [wingfret_instrument::BridgeMode { hz: 200.0, q: 10.0, weight: 0.0 };
                wingfret_instrument::MAX_BRIDGE_MODES],
            bridge_mode_count: 0,
            impedance: [1.0; MAX_STRINGS],
            buzz_clearance: BUZZ_CLEARANCE_MAX,
        }
    }

    /// Clear bridge resonator state (used when switching models or restarting a plane).
    pub(crate) fn reset_bridge(&mut self) {
        self.bridge.reset();
    }

    /// Disable fret buzz collisions (used for the second vibration plane, which swings along the frets).
    pub(crate) fn disable_fret_buzz(&mut self) {
        self.buzz_clearance = f32::INFINITY;
    }

    /// Which plane of the strings this bank plays (see [`Plane`]). Real-time safe.
    pub fn set_plane(&mut self, plane: Plane) {
        if plane == self.plane {
            return;
        }
        self.plane = plane;
        for s in 0..self.n {
            self.params[s] = self.base[s].strings(self.heavy).in_plane(&self.plane, s);
            let v = &mut self.voices[s];
            v.dirty = true;
            v.disp_semis = f32::INFINITY;
        }
        self.set_reference_pitch(self.a4_hz);
    }

    pub fn string_count(&self) -> usize {
        self.n
    }

    pub fn sample_rate(&self) -> f32 {
        self.fs
    }

    /// Number of safety resets string `s` has had.
    pub fn resets(&self, s: usize) -> u32 {
        self.voices[s].resets
    }

    /// Current vibrating length of string `s` (metres).
    pub fn vibrating_length_m(&self, s: usize) -> f32 {
        stop_length_m(self.params[s].scale_m, self.capo + self.voices[s].stop.cur)
    }

    /// Expected frequency of partial 1 of string `s` with the current (target) controls.
    pub fn target_hz(&self, s: usize) -> f32 {
        let v = &self.voices[s];
        self.open_hz[s] * (self.semis(s, v.stop.target, v.bend.target) / 12.0).exp2()
    }

    /// Test hook: overwrite one delay cell of string `s` (used to inject NaN).
    #[doc(hidden)]
    pub fn poke(&mut self, s: usize, v: f32) {
        self.voices[s].line.set(3, v);
        self.silent = false;
        self.pending = true;
    }

    #[inline]
    fn semis(&self, s: usize, stop: f32, bend: f32) -> f32 {
        let p = &self.params[s];
        self.capo + stop + bend + p.intonation_cents * 0.01 * stop.clamp(0.0, 1.0)
    }

    pub(crate) fn prepare_open_dispersion(&mut self, plane: &Plane) {
        for s in 0..self.n {
            let p = self.base[s].strings(self.heavy).in_plane(plane, s);
            let inputs = DispersionInputs {
                b: p.b_open as f64,
                hz: midi_to_hz(p.open_note, self.a4_hz) as f64,
                stages: p.max_stages,
            };
            self.voices[s].open_fit = Some((inputs, inputs.fit(self.fs as f64)));
        }
    }

    fn update_coefs(&mut self, s: usize) {
        let fs = self.fs as f64;
        let p = self.params[s];
        let v = &self.voices[s];
        let semis = self.semis(s, v.stop.cur, v.bend.cur);
        let f1 = self.open_hz[s] as f64 * (semis as f64 / 12.0).exp2();
        let stop_loss = fretted_loss(self.fretted_decay_per_khz, v.termination, f1 as f32);
        let (t60_lo, t60_hi) = decay_times(
            p.t60_low,
            p.t60_high,
            v.damping_amount(),
            v.termination,
            v.palm,
            stop_loss,
        );
        let loss = LossCoefs::design(t60_lo, t60_hi, p.loss_corner_hz as f64, f1, fs);
        let was_valid = v.disp_valid;
        let redesign = !v.disp_valid || (semis - v.disp_semis).abs() > DISPERSION_REDESIGN_SEMIS;
        let dd = if redesign {
            let frets = (self.capo + v.stop.cur) as f64;
            let ratio = (v.bend.cur as f64 / 12.0).exp2();
            let b = p.b_open as f64 * (frets / 6.0).exp2() / (ratio * ratio);
            let inputs = DispersionInputs { b, hz: f1, stages: p.max_stages };
            match v.open_fit {
                Some((key, fit)) if key == inputs => fit,
                _ => {
                    #[cfg(test)]
                    {
                        self.live_fits[s] += 1;
                    }
                    inputs.fit(fs)
                }
            }
        } else {
            v.disp_design
        };
        let w1 = 2.0 * PI * f1 / fs;
        let bridge_delay = self.bridge.phase_delay(s, w1);
        let v = &mut self.voices[s];
        if redesign {
            v.disp_design = dd;
            v.disp_semis = semis;
            v.disp_valid = true;
            // A quiet string takes the new filter at once (nothing to click).
            let ramp = if was_valid && v.level >= TAIL_MIN_MS { CHUNK as u32 } else { 0 };
            v.disp.set(dd.a, dd.stages, ramp);
            v.fold_ramp_left = ramp;
        }
        // A sounding string glides to the new loss (a damper, a fret); a quiet one takes it now.
        let loss_ramp = if was_valid && v.level >= TAIL_MIN_MS { CHUNK as u32 } else { 0 };
        v.loss.set_ramped(loss, loss_ramp);
        v.bridge_delay = (loss.phase_delay(w1) + bridge_delay) as f32;
        v.fold_delay_target = dd.phase_delay(w1) as f32;
        if v.fold_ramp_left == 0 {
            v.fold_delay = v.fold_delay_target;
        }
        v.filt_delay = v.bridge_delay + v.fold_delay;
        v.coef_semis = semis;
        v.dirty = false;
    }

    fn current_n_line(&mut self, s: usize) -> f32 {
        // As in `process`: a new fret or bend redesigns the filters, so a pluck lays its shape
        // over the loop (and warms the filters) the note will actually have.
        let v = &self.voices[s];
        let semis = self.semis(s, v.stop.cur, v.bend.cur);
        if v.dirty || (semis - v.coef_semis).abs() > 0.02 {
            self.update_coefs(s);
        }
        let v = &self.voices[s];
        let f1 = self.open_hz[s] * (self.semis(s, v.stop.cur, v.bend.cur) / 12.0).exp2();
        (self.fs / f1 - v.filt_delay).clamp(MIN_LOOP, self.max_loop())
    }

    fn max_loop(&self) -> f32 {
        (self.delay_len - 8) as f32
    }

    fn glide_samples(&self, g: Glide) -> u32 {
        (g.ms.max(0.0) * 0.001 * self.fs).round() as u32
    }

    fn update_tap_fracs(&mut self, taps: &Taps) {
        for s in 0..self.n {
            let len = self.vibrating_length_m(s);
            self.voices[s].palm_frac = (self.voices[s].palm_pos_m / len).clamp(0.0, 1.0);
            for t in 0..taps.count.min(MAX_TAPS) {
                self.tap_frac[s][t] = (taps.pos_m[t][s] / len).clamp(0.0, 1.0);
            }
        }
    }
}

/// What a fretted note loses at the finger behind the fret, as 1 / T60 (per second): a little at
/// every reflection, so it grows with the note's pitch (`per_khz` for each kHz of it). Open
/// strings and fretless fingertips (which have their own loss) get none.
pub(crate) fn fretted_loss(per_khz: f32, termination: Termination, f1_hz: f32) -> f32 {
    if termination == Termination::HardFret { per_khz * f1_hz * 0.001 } else { 0.0 }
}

/// Decay times (60 dB) of low partials and of the highest partials, seconds, for a string with
/// open-string decays `t60_low`/`t60_high` under extra damping `amount` (0..1), its stop (with
/// `stop_loss`, see [`fretted_loss`]) and a palm mute (the palm's local loss is separate: it
/// depends on where the palm rests).
pub(crate) fn decay_times(
    t60_low: f32,
    t60_high: f32,
    amount: f32,
    termination: Termination,
    palm: f32,
    stop_loss: f32,
) -> (f64, f64) {
    let amount = amount as f64;
    let mut rate_lo = 1.0 / t60_low as f64 + amount * amount * 20.0 + stop_loss as f64;
    let mut rate_hi = 1.0 / t60_high as f64 + amount * 60.0 + stop_loss as f64;
    if termination == Termination::Finger {
        // The fingertip is a soft, slightly lossy stop: highs fade sooner, the fundamental
        // still sustains (a fretless bass keeps most of its sustain).
        rate_lo += 0.04;
        rate_hi += 0.9;
    }
    let palm = palm as f64;
    rate_lo += palm * 1.5;
    rate_hi += palm * 1.5;
    (1.0 / rate_lo, 1.0 / rate_hi)
}

/// How a pluck or strike meets the string.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Contact {
    /// Width of the contact, metres.
    pub(crate) width_m: f32,
    /// Peak displacement (pluck) or step height (strike), millimetres; negative toward the board.
    pub(crate) amp_mm: f32,
    /// A strike gives the string velocity (slap thumb, pop snap); otherwise a displacement.
    pub(crate) strike: bool,
    /// Time the string takes to slip off the pick or fingertip, seconds.
    pub(crate) release_s: f32,
}

/// Half-width, as a fraction of the vibrating length, of the triangle kernel that rounds a
/// pluck's apex: the contact itself plus the distance the wave runs while the string slips off
/// (`speed * release`). A release of `t` seconds lowers the partials around `1 / (pi t)` Hz by
/// 3 dB on every string. Kept inside the bent stretch `[lo, hi]`.
/// Fastest the read point and the map of positions on the loop follow a change in the
/// bridge-end filters' delay, cells per sample. A damper coming on (a released note, a palm
/// mute) deepens the loss filter, whose delay at the low partials grows by up to
/// [`LOSS_DELAY_MAX`](crate::filters::LOSS_DELAY_MAX). Followed at once, the read point and the
/// pickups' cells jumped by that much within a few samples: a click that then ran round the loop
/// (14 to 23 dB over a released bass note above 4 kHz). Followed slowly, the note drifts by
/// under 35 cents for the few milliseconds it takes, while it dies.
const DELAY_COMP_SPEED: f32 = 0.02;

/// Fastest the loop's read point moves on a sounding string, cells per sample: a fret change
/// becomes a glide of a few milliseconds (4 frets on a bass string: about 7 ms) instead of a
/// Doppler chirp.
const READ_SPEED: f32 = 0.5;

/// Thumb (slap) contact time, ms at a medium hit.
const THUMB_CONTACT_MS: f32 = 0.60;
/// Pop contact time, ms at a medium hit.
const POP_CONTACT_MS: f32 = 0.45;

/// Width (fraction of the vibrating length) of a strike's velocity profile: the contact, and
/// the distance the wave runs while the contact lasts.
pub(crate) fn strike_width(c: &Contact, speed_mps: f32, len_m: f32) -> f32 {
    (c.width_m + speed_mps * c.release_s) / len_m.max(1e-3)
}

/// How much of mode `n` a strike of `width` (from [`strike_width`]) excites, relative to a
/// point strike: the Fourier transform of the waveguide's profile (`sech^2`, the derivative of
/// its `tanh` step).
pub(crate) fn strike_smoothing(n: f32, width: f32) -> f32 {
    let x = 0.5 * std::f32::consts::PI * std::f32::consts::PI * n * width;
    if x < 1e-4 {
        1.0
    } else if x > 80.0 {
        0.0
    } else {
        x / x.sinh()
    }
}

pub(crate) fn pluck_rounding(
    c: &Contact,
    speed_mps: f32,
    len_m: f32,
    u0: f32,
    lo: f32,
    hi: f32,
) -> f32 {
    let h = (0.5 * c.width_m + speed_mps * c.release_s) / len_m.max(1e-3);
    h.min(0.9 * (u0 - lo).min(hi - u0)).max(0.0)
}

/// A ramp `max(t, 0)` smoothed by a triangle kernel of half-width `h` (a cubic spline).
#[inline]
fn smooth_ramp(t: f32, h: f32) -> f32 {
    if h <= 0.0 || t >= h {
        t.max(0.0)
    } else if t <= -h {
        0.0
    } else if t < 0.0 {
        (t + h).powi(3) / (6.0 * h * h)
    } else {
        t + (h - t).powi(3) / (6.0 * h * h)
    }
}

/// A pick holds a string longer the thicker it is: the tip has to push it further before it slips
/// off. Measured against picked guitar and five-string bass DIs, one release time
/// for every gauge left the guitars 4 to 14 dB dark from 1.25 to 5 kHz while the picked bass was
/// already 3 to 6 dB bright: ms per mm of string diameter, and an offset (ms).
const PICK_RELEASE_PER_MM_MS: f32 = 0.30;
const PICK_RELEASE_OFFSET_MS: f32 = -0.08;

/// How an excitation meets a string of diameter `gauge_m`.
pub(crate) fn contact(e: &Excitation, gauge_m: f32) -> Contact {
    let vel = e.velocity.clamp(0.0, 1.0);
    let release_s = 1.0e-3
        * match e.kind {
            // A hard pick lets go at once, a soft one bends and drags; a thick string takes
            // longer to slip off the tip.
            ExcitationKind::Pick { stiffness } => (PICK_RELEASE_OFFSET_MS
                + PICK_RELEASE_PER_MM_MS * gauge_m * 1000.0
                + 0.40 * (1.0 - stiffness.clamp(0.0, 1.0)))
            .max(0.0),
            ExcitationKind::Finger => 0.90,
            // A fingertip hammering onto the string: flesh, softer than a pick.
            ExcitationKind::Tap | ExcitationKind::Hammer => 0.50,
            // A strike's contact time: the thumb rests on the string for a moment and the
            // popped string's snap is not instant either. Over that time the wave runs away
            // from the contact, which widens and softens the strike (see `strike_width`):
            // without it a slap was 30 dB brighter than the reference (presence over fundamental).
            ExcitationKind::Thumb => THUMB_CONTACT_MS,
            ExcitationKind::Pop => POP_CONTACT_MS,
        }
        * (1.3 - 0.6 * vel);
    let width_m = match e.kind {
        ExcitationKind::Pick { stiffness } => 0.003 + 0.004 * (1.0 - stiffness.clamp(0.0, 1.0)),
        ExcitationKind::Finger => 0.012,
        // A slap hits with the bony side of the thumb.
        ExcitationKind::Thumb => 0.006,
        ExcitationKind::Pop => 0.003,
        ExcitationKind::Tap | ExcitationKind::Hammer => 0.006,
    } * (1.3 - 0.6 * vel);
    // The thumb drives the string toward the board; a pop pulls it well away from it. Set so the
    // hardest slaps still leave 3 dB of headroom at the common DI level (tests/clips).
    let amp_mm = PLUCK_MM
        * vel
        * match e.kind {
            ExcitationKind::Thumb => -2.3,
            ExcitationKind::Pop => -2.3,
            _ => 1.0,
        };
    Contact {
        width_m,
        amp_mm,
        strike: matches!(e.kind, ExcitationKind::Thumb | ExcitationKind::Pop),
        release_s,
    }
}

/// Damper resistance relative to the string's wave impedance for a palm mute of `amount`.
/// The palm mostly absorbs: a stiff damper would reflect and shorten the string.
pub(crate) fn palm_resistance(amount: f32) -> f32 {
    0.3 * amount * amount
}

/// Damper resistance relative to the wave impedance for a light harmonic touch of `amount`.
pub(crate) fn touch_resistance(amount: f32) -> f32 {
    4.0 * amount
}

/// Longest pre-roll that warms the loop filters at a pluck, samples.
const PREROLL_MAX: usize = 4096;

/// Maps positions on the string to cells of the folded loop.
///
/// The loop is `n_line` buffer cells plus the filters' delay: `bridge_delay` at the bridge end
/// (loss, junction) and `fold_delay` at the fold (dispersion). Positions are mapped over the
/// whole loop, the bridge in the middle of the bridge-end filters and the nut (or fret) in the
/// middle of the fold's, so neither filter's delay shifts where positions fall for each
/// partial. Points inside a filter's stretch are not represented: they clamp to its edge.
#[derive(Debug, Clone, Copy)]
struct LoopMap {
    n_line: f32,
    half: f32,
    offset: f32,
    /// Cells at delays below this hold the right-going wave, from it on the left-going one.
    fold: f32,
}

/// Cell index (after a push) at which the dispersion processes a loop of `n_line` cells.
#[inline]
fn fold_index(n_line: f32) -> usize {
    ((0.5 * n_line.max(MIN_LOOP)) as usize + 1).max(3)
}

/// Where a finger touching node `frac` acts: a node inside the fold's filter stretch is not
/// represented, so the mirror node takes it (`k/n` and `1 - k/n` pass the same harmonics).
#[inline]
fn touch_point(frac: f32, map: &LoopMap) -> f32 {
    if frac > map.edge() - 0.01 { 1.0 - frac } else { frac }
}

impl LoopMap {
    #[inline]
    fn new(n_line: f32, bridge_delay: f32, fold_delay: f32, fold: usize) -> Self {
        let (fb, ff) = (bridge_delay.max(0.0), fold_delay.max(0.0));
        // Kept inside the loop (a map built from a stale loop length before the first sample).
        let fold = ((fold.max(3) - 1) as f32).min((n_line - 2.0).max(2.0));
        Self { n_line, half: 0.5 * (n_line + fb + ff), offset: 0.5 * fb, fold }
    }

    /// Cell delays (before the next push) of the right- and left-going waves at fraction `u`
    /// of the vibrating length from the bridge.
    #[inline]
    fn cells_of(&self, u: f32) -> (f32, f32) {
        let d = u * self.half - self.offset;
        (d.clamp(1.0, self.fold - 1.0), (self.n_line - d).clamp(self.fold, self.n_line - 1.0))
    }

    /// Inverse: for cell `k` (delay, between pushes), the fraction of length from the bridge and
    /// whether the cell holds the right-going wave.
    #[inline]
    fn position_of(&self, k: usize) -> (f32, bool) {
        let d = (k - 1) as f32;
        if d < self.fold {
            ((d + self.offset) / self.half, true)
        } else {
            ((self.n_line - d + self.offset) / self.half, false)
        }
    }

    /// Fraction of the length from the bridge where the fold's filter stretch begins.
    #[inline]
    fn edge(&self) -> f32 {
        ((self.fold - 1.0 + self.offset) / self.half).clamp(0.05, 1.0)
    }

    /// Loop coordinate (0 at the bridge, `half` at the nut, back to the bridge at `2 half`) of
    /// cell delay `d`.
    #[inline]
    fn loop_z(&self, d: f32) -> f32 {
        if d < self.fold {
            d + self.offset
        } else {
            2.0 * self.half - self.n_line - self.offset + d
        }
    }
}

/// How long the offset a damper leaves at its point takes to relax once it lets go, ms.
const DAMPER_RELEASE_MS: f32 = 30.0;

/// A point damper (palm, light finger touch) on the displacement waves.
///
/// A damper resists the string's velocity: touched while the string is bent (a pinch lands near
/// the pick's apex), it must not snap the point back. On displacement waves that means
/// integrating: the point moves by `alpha` times what the incoming waves move it. The bend the
/// point held when the damper came on then fades as the modal bank's modes do under the same
/// damper (time constant `1 / (2 r f1)`, under 2 ms). A harmonic's finger or a pinch's thumb is
/// on the string as the pick lets go: the pluck is shaped around it (see `excite`), and holds no
/// bend there. (Scattering the displacement
/// itself, `alpha` times the incoming sum, pulled a bent string's point down within one sample:
/// a spike up to 14 dB above a note's peak through a velocity pickup.)
#[derive(Debug, Clone, Copy, Default)]
struct Damper {
    /// Displacement of the point.
    y: f32,
    /// Incoming sum of the previous sample.
    prev: f32,
    active: bool,
    /// The next step passes undamped (a pluck was just written into the line).
    pass: bool,
}

impl Damper {
    /// A pluck adds its shape at once: the damper takes it as the new state, not as motion.
    fn excited(&mut self) {
        self.pass = self.active;
    }
}

/// Applies a damper at fraction `frac` of the length after a push (cells are one sample older).
/// `alpha` is the velocity transmission (1 = no damper: the offset it left relaxes with factor
/// `leak` per sample, then it goes idle). `period` is the loop length in samples. Stored left
/// cells are the negated left-going wave.
#[inline]
fn junction(
    line: &mut DelayLine,
    map: &LoopMap,
    frac: f32,
    alpha: f32,
    d: &mut Damper,
    leak: f32,
    period: f32,
) {
    let (right, left) = map.cells_of(frac);
    let kr = (1.0 + right).round() as usize;
    let kl = (1.0 + left).round() as usize;
    if kr == kl {
        return;
    }
    let a = line.get(kr);
    let b = -line.get(kl);
    let sum = a + b;
    if !d.active {
        d.active = true;
        d.y = sum;
        d.prev = sum;
    }
    d.y += if d.pass { sum - d.prev } else { alpha * (sum - d.prev) };
    d.pass = false;
    d.prev = sum;
    if alpha < 1.0 {
        // r = 2 (1 / alpha - 1); the held bend fades at 2 r f1, f1 = 1 / period.
        let rate = 4.0 * (1.0 / alpha.max(1e-3) - 1.0) / period.max(1.0);
        let settle = 1.0 - (-rate).exp();
        d.y += (alpha * sum - d.y) * settle;
    } else {
        let off = (d.y - sum) * leak;
        d.y = sum + off;
        if off.abs() < 1e-9 {
            d.active = false;
        }
    }
    line.set(kr, d.y - b);
    line.set(kl, -(d.y - a));
}

impl StringBank for WaveguideBank {
    fn prepare(&mut self, sample_rate: f32, caps: &Capacity) {
        assert!(sample_rate > 0.0 && sample_rate <= caps.max_sample_rate);
        self.fs = sample_rate;
        self.delay_len = caps.delay_len();
        self.voices = (0..caps.max_strings).map(|_| Voice::new(self.delay_len)).collect();
        self.bridge.configure_modes(
            self.bridge_admittance,
            &self.bridge_modes[..self.bridge_mode_count],
            &self.impedance[..self.n.max(1)],
            self.fs,
        );
        self.silent = true;
        self.pending = false;
    }

    fn set_instrument(&mut self, inst: &InstrumentDef) {
        self.n = inst.strings.len().min(MAX_STRINGS).min(self.voices.len());
        for (s, d) in inst.strings.iter().take(self.n).enumerate() {
            let stages = ((d.inharmonicity * 8.0e4).round() as usize).clamp(1, MAX_ALLPASS);
            self.base[s] = StringParams {
                open_note: d.note,
                scale_m: d.scale_length_m,
                b_open: d.inharmonicity,
                t60_low: d.t60_low_s,
                t60_high: d.t60_high_s,
                loss_corner_hz: d.loss_corner_hz,
                intonation_cents: d.intonation_cents,
                max_stages: stages,
                gauge_m: d.gauge_in * 0.0254,
            };
            self.params[s] = self.base[s].strings(self.heavy).in_plane(&self.plane, s);
        }
        self.action_mm = inst.action_mm;
        self.fretted_decay_per_khz = inst.fretted_decay_per_khz;
        let mut imp = [1.0f32; MAX_STRINGS];
        for (s, d) in inst.strings.iter().take(self.n).enumerate() {
            // Wave impedance T / c with c = 2 L f.
            let f = midi_to_hz(d.note, 440.0);
            imp[s] = d.tension_n / (2.0 * d.scale_length_m * f);
        }
        self.bridge_admittance = inst.bridge.admittance;
        self.bridge_mode_count = inst.bridge.modes.len().min(wingfret_instrument::MAX_BRIDGE_MODES);
        for (dst, &src) in self.bridge_modes.iter_mut().zip(inst.bridge.modes.iter()) {
            *dst = src;
        }
        self.impedance = imp;
        self.bridge.configure_modes(
            self.bridge_admittance,
            &self.bridge_modes[..self.bridge_mode_count],
            &self.impedance[..self.n.max(1)],
            self.fs,
        );
        self.set_reference_pitch(self.a4_hz);
        for s in 0..self.voices.len() {
            self.reset(s);
            let v = &mut self.voices[s];
            v.stop.set(0.0, 0);
            v.bend.set(0.0, 0);
            v.termination = Termination::Open;
            v.damping = 0.0;
            v.damping_cur = 0.0;
            v.base_damping = 0.0;
            v.palm = 0.0;
            v.palm_alpha = 1.0;
            v.idle_muted = false;
            v.resets = 0;
        }
        self.silent = true;
    }

    fn set_reference_pitch(&mut self, a4_hz: f32) {
        self.a4_hz = a4_hz.clamp(400.0, 480.0);
        for s in 0..self.n {
            self.open_hz[s] = midi_to_hz(self.params[s].open_note, self.a4_hz);
            self.voices[s].dirty = true;
        }
    }

    fn set_capo(&mut self, frets: f32) {
        self.capo = frets.clamp(0.0, 12.0);
        for v in self.voices.iter_mut() {
            v.dirty = true;
        }
    }

    fn set_stop(&mut self, s: usize, stop: Stop, glide: Glide) {
        if s >= self.n {
            return;
        }
        let samples = self.glide_samples(glide);
        let v = &mut self.voices[s];
        v.stop.set(stop.position_frets.clamp(0.0, 36.0), samples);
        v.stop_stepped = glide.stepped && samples > 0;
        if v.termination != stop.termination {
            v.termination = stop.termination;
        }
        v.dirty = true;
    }

    fn set_tension(&mut self, s: usize, ratio: f32, glide: Glide) {
        if s >= self.n {
            return;
        }
        let samples = self.glide_samples(glide);
        let st = (12.0 * ratio.max(1e-3).log2()).clamp(-24.0, 12.0);
        let v = &mut self.voices[s];
        v.bend.set(st, samples);
        v.dirty = true;
    }

    fn excite(&mut self, s: usize, e: &Excitation) {
        if s >= self.n {
            return;
        }
        // Release damping is lifted when the string is played again, at once: a new note
        // starts from a retaken, quiet string.
        let v = &mut self.voices[s];
        let old_damping = v.damping;
        let old_cur = v.damping_cur;
        v.damping = 0.0;
        v.damping_cur = v.target_damping();
        if old_damping > 0.0 || v.damping_cur != old_cur {
            v.dirty = true;
        }
        let n_line = self.current_n_line(s);
        let len = self.vibrating_length_m(s);
        let c = contact(e, self.params[s].gauge_m);
        // A quiet string takes the fold and loop length of its new note at once so initial
        // attack noise and collision cells land at the right positions on sample 0.
        let v = &mut self.voices[s];
        if v.fold == 0 || v.level < TAIL_MIN_MS {
            v.fold = fold_index(n_line);
            v.n_line = n_line;
        }
        let map = LoopMap::new(n_line, v.bridge_delay, v.fold_delay, v.fold);
        // A hammer-on right behind the fret strikes at the edge of the represented string.
        let u0 = (e.position_m / len).clamp(0.02, 0.98).min(map.edge() - 0.02).max(0.02);
        let speed = self.wave_speed_mps(s);
        let k = strike_width(&c, speed, len);
        let amp = c.amp_mm;
        let slap = c.strike;
        self.voices[s].slap_frac = if slap { u0 } else { 0.0 };
        self.voices[s].slap_left =
            if slap { (SLAP_CONTACT_MS * 0.001 * self.fs) as u32 } else { 0 };
        // A finger already on the string (a natural harmonic, a pinch's thumb) holds its point
        // still: only the stretch between it and the end on the pick's side is bent.
        let v = &self.voices[s];
        let touch = touch_point(v.touch_frac, &map);
        let (lo, hi) = if v.touch_left > 0 && (touch - u0).abs() > 0.002 {
            if touch > u0 { (0.0, touch) } else { (touch, 1.0) }
        } else {
            (0.0, 1.0)
        };
        // The pick does the same work on the shorter, stiffer stretch: displacement scales with
        // 1 / sqrt(stiffness), the stiffness of a string bent at u0 between lo and hi being
        // proportional to 1 / (u0 - lo) + 1 / (hi - u0).
        let stiffness = |lo: f32, hi: f32| 1.0 / (u0 - lo).max(1e-4) + 1.0 / (hi - u0).max(1e-4);
        let amp_bent = amp * (stiffness(0.0, 1.0) / stiffness(lo, hi)).sqrt();
        // The apex rounded by the contact and the release (the modal bank applies the same
        // kernel to its modes).
        let h = pluck_rounding(&c, speed, len, u0, lo, hi);
        let bend = 1.0 / (u0 - lo).max(1e-4) + 1.0 / (hi - u0).max(1e-4);
        let shape = |u: f32| {
            if u < lo || u > hi {
                return 0.0;
            }
            let sharp = ((u - lo) / (u0 - lo)).min((hi - u) / (hi - u0));
            let t = u - u0;
            amp_bent * (sharp - bend * (smooth_ramp(t, h) - t.max(0.0))).max(0.0)
        };
        // A strike (the slapping thumb, a popped string snapping back) gives the string velocity, not displacement: the two
        // travelling waves are +-1/2 of the integral of the velocity profile, a smoothed step at
        // the strike point (made zero-mean; any constant cancels at the fixed ends). Its
        // harmonics fall at 6 dB/octave instead of a pluck's 12: the slap's brightness.
        // A pop is heard as its snap: the released string slamming into the frets, modelled as
        // the same kind of strike, narrower (the string, not the thumb).
        let strike = c.strike;
        let step = |u: f32| amp * (0.5 * (1.0 + ((u - u0) / k.max(1e-4)).tanh()) - (1.0 - u0));
        // Stored second-half cells are the negated left-going wave.
        let stored = |u: f32, right: bool| {
            if strike { 0.5 * step(u) } else { (if right { 0.5 } else { -0.5 }) * shape(u) }
        };
        let v = &mut self.voices[s];
        let last = n_line.ceil() as usize + 1;
        for cell in 1..=last {
            let (u, right) = map.position_of(cell);
            if u <= 1.0 {
                v.line.add(cell, stored(u, right));
            }
        }
        // The loop filters hold the stretches of the loop around the bridge and the fold. Left
        // at rest, the wave would step from zero as it enters them: a discontinuity excites
        // every partial at 1/n instead of a pluck's 1/n^2, and those partials then ring for
        // seconds (a bright, sustained fizz the modal bank does not have). Run each filter, from
        // rest, over the wave that would have entered it (the loop continued past the cell it
        // takes next), and add that state: the filters are linear, so a ringing string keeps
        // its own.
        let period = 2.0 * map.half;
        // Loop coordinate z: 0 at the bridge, `half` at the nut, back to the bridge at
        // `period`; right-going on the way out, left-going on the way back.
        let at = |z: f32| {
            let z = z.rem_euclid(period);
            if z <= map.half {
                stored(z / map.half, true)
            } else {
                stored((period - z) / map.half, false)
            }
        };
        // A quiet (or just retaken) string has nothing to click: its allpass takes the new
        // fret's coefficient at once, the one the warm-up is computed for.
        if v.level < TAIL_MIN_MS {
            v.disp.finish_ramp();
            v.fold_ramp_left = 0;
            v.fold_delay = v.fold_delay_target;
            v.filt_delay = v.bridge_delay + v.fold_delay;
        }
        let preroll =
            |delay: f32| ((4.0 * delay.max(0.0) + 64.0).min(period) as usize).min(PREROLL_MAX);
        // The bridge end reads cell `n_line` next; the fold takes the cell before it.
        let z_read = map.loop_z(n_line - 1.0);
        let mut loss = v.loss.zeroed();
        for i in (1..=preroll(v.bridge_delay)).rev() {
            loss.process(at(z_read + i as f32));
        }
        let z_fold = map.loop_z(v.fold as f32 - 2.0);
        let fold_input = (1..=preroll(v.fold_delay)).rev().map(|i| at(z_fold + i as f32));
        let disp = v.disp.preroll(fold_input);
        v.disp.add_state(&disp);
        v.loss.add_state(&loss);
        v.palm_damper.excited();
        v.touch_damper.excited();
        self.bridge.string_excited(s, !strike);
        self.silent = false;
        self.pending = true;
    }

    fn damp(&mut self, s: usize, d: &Damping) {
        if s >= self.n {
            return;
        }
        let v = &mut self.voices[s];
        v.damping = d.amount.clamp(0.0, 1.0);
        v.dirty = true;
    }

    fn set_idle_damping(&mut self, s: usize, muted: bool) {
        if s >= self.n {
            return;
        }
        let v = &mut self.voices[s];
        v.idle_muted = muted;
        v.dirty = true;
    }

    fn set_palm_mute(&mut self, s: usize, amount: f32, position_m: f32) {
        if s >= self.n {
            return;
        }
        let v = &mut self.voices[s];
        let amount = amount.clamp(0.0, 1.0);
        if (v.palm - amount).abs() > 1e-4 || (v.palm_pos_m - position_m).abs() > 1e-5 {
            v.palm = amount;
            v.palm_pos_m = position_m.clamp(0.002, 0.1);
            // Damper resistance relative to the string impedance grows with the amount. The palm
            // mostly absorbs: a stiff damper would reflect and shorten the string (sharp, bright).
            let r = palm_resistance(amount);
            v.palm_alpha = 1.0 / (1.0 + 0.5 * r);
            v.dirty = true;
        }
    }

    fn set_base_damping(&mut self, s: usize, amount: f32) {
        if s >= self.n {
            return;
        }
        let v = &mut self.voices[s];
        let amount = amount.clamp(0.0, 1.0);
        if (v.base_damping - amount).abs() > 1e-4 {
            v.base_damping = amount;
            v.dirty = true;
        }
    }

    fn touch(&mut self, s: usize, fraction: f32, amount: f32, hold_ms: f32) {
        if s >= self.n {
            return;
        }
        let v = &mut self.voices[s];
        let amount = amount.clamp(0.0, 1.0);
        // A light touch absorbs: modes with a node under the finger pass, the rest are damped.
        let r = touch_resistance(amount);
        v.touch_alpha = 1.0 / (1.0 + 0.5 * r);
        v.touch_frac = fraction.clamp(0.02, 0.98);
        v.touch_damper = Damper::default();
        v.touch_left = if amount > 0.0 { (hold_ms.max(0.0) * 0.001 * self.fs) as u32 } else { 0 };
    }

    fn retake(&mut self, s: usize, fade_ms: f32) {
        if s >= self.n {
            return;
        }
        let max_loop = self.max_loop();
        let v = &mut self.voices[s];
        v.touch_left = 0;
        v.touch_damper = Damper::default();
        if v.level < TAIL_MIN_MS || fade_ms <= 0.0 {
            return;
        }
        let n_line = v.n_line.clamp(MIN_LOOP, max_loop);
        // The old note keeps its loop, filters and tap positions; the string starts at rest.
        std::mem::swap(&mut v.line, &mut v.tail.line);
        v.tail.disp = v.disp;
        v.tail.loss = v.loss;
        v.tail.n_line = n_line;
        let fold = if v.fold == 0 { fold_index(n_line) } else { v.fold };
        v.tail.map = LoopMap::new(n_line, v.bridge_comp, v.fold_delay, fold);
        v.tail.fold = fold;
        v.fold = 0;
        v.tail.tap_frac = self.tap_frac[s];
        v.tail.len = ((fade_ms * 0.001 * self.fs) as u32).max(1);
        v.tail.left = v.tail.len;
        v.line.clear();
        v.disp.reset();
        v.loss.reset();
        v.palm_damper = Damper::default();
        v.touch_damper = Damper::default();
        v.level = 0.0;
        self.pending = true;
        self.silent = false;
    }

    fn restart(&mut self, s: usize) {
        if s >= self.n {
            return;
        }
        let v = &mut self.voices[s];
        v.line.clear();
        v.disp.reset();
        v.loss.reset();
        v.level = 0.0;
        v.slap_left = 0;
        v.touch_left = 0;
        v.palm_damper = Damper::default();
        v.touch_damper = Damper::default();
        for n in v.noise.iter_mut() {
            n.stop();
        }
    }

    fn inject(&mut self, s: usize, burst: &NoiseBurst) {
        if s >= self.n || burst.level_mm <= 0.0 {
            return;
        }
        let fs = self.fs;
        let v = &mut self.voices[s];
        v.noise_seed = hash(&[v.noise_seed, s as u32, burst.level_mm.to_bits()]);
        // Use a free slot, or replace the one closest to its end.
        let slot = v.noise.iter().position(|n| !n.active()).unwrap_or(0);
        v.noise[slot].start(burst, fs, v.noise_seed);
        self.pending = true;
        self.silent = false;
    }

    fn set_heavy_strings(&mut self, heavy: bool) {
        if heavy == self.heavy {
            return;
        }
        self.heavy = heavy;
        for s in 0..self.n {
            // The dispersion keeps its stage count (a change would jump on a sounding string).
            self.params[s] = self.base[s].strings(heavy).in_plane(&self.plane, s);
            let v = &mut self.voices[s];
            v.dirty = true;
            // Redesign the dispersion for the new stiffness, ramped like a fret change.
            v.disp_semis = f32::INFINITY;
        }
    }

    fn set_fret_buzz(&mut self, amount: f32) {
        let a = amount.clamp(0.0, 1.0);
        // A released pluck reaches about 0.8 mm at the next fret at full velocity (1.8 mm
        // action). At 0 even that clears the fret; at 1 medium notes buzz.
        self.buzz_clearance = BUZZ_CLEARANCE_MAX - (BUZZ_CLEARANCE_MAX - 1.5) * a;
    }

    fn wave_speed_mps(&self, s: usize) -> f32 {
        if s >= self.n {
            return 0.0;
        }
        let v = &self.voices[s];
        let f1 = self.open_hz[s] * (self.semis(s, v.stop.cur, v.bend.cur) / 12.0).exp2();
        2.0 * self.vibrating_length_m(s) * f1
    }

    fn reset(&mut self, s: usize) {
        if let Some(v) = self.voices.get_mut(s) {
            v.clear();
        }
        self.bridge.reset_string(s);
    }

    fn process(&mut self, taps: &Taps, out: &mut BankOutput, frames: usize) {
        out.begin(frames);
        let n = self.n;
        let ntaps = taps.count.min(MAX_TAPS);
        if self.silent && !self.pending {
            for v in self.voices.iter_mut().take(n) {
                v.stop.snap();
                v.bend.snap();
                v.damping_cur = v.target_damping();
                v.dirty = true;
            }
            out.clear(n, ntaps);
            return;
        }
        self.pending = false;

        let mut energy = [0.0f32; MAX_STRINGS];
        let mut peak = [0.0f32; MAX_STRINGS];
        let mut incoming = [0.0f32; MAX_STRINGS];
        let mut outgoing = [0.0f32; MAX_STRINGS];
        let mut tail_in = [0.0f32; MAX_STRINGS];
        let mut tail_diff = [0.0f32; MAX_STRINGS];
        let mut noise_cells = [[(0usize, 0usize); NOISE_VOICES]; MAX_STRINGS];
        // Collision point per string: cells, clearance (mm) and how hard the fret pushes back
        // (0.5 = the string stops at the fret, 1 = it bounces off).
        let mut buzz_cells = [(0usize, 0usize, f32::INFINITY, 0.5f32); MAX_STRINGS];
        let max_loop = self.max_loop();
        let fs = self.fs;
        let mut any_tail = false;
        let leak = (-1.0 / (DAMPER_RELEASE_MS * 0.001 * fs)).exp();

        for i in 0..frames {
            if i % CHUNK == 0 {
                for s in 0..n {
                    let v = &self.voices[s];
                    let semis = self.semis(s, v.stop.cur, v.bend.cur);
                    if v.dirty || (semis - v.coef_semis).abs() > 0.02 {
                        self.update_coefs(s);
                    }
                }
                self.update_tap_fracs(taps);
                any_tail = false;
                for s in 0..n {
                    let v = &self.voices[s];
                    any_tail |= v.tail.left > 0;
                    let n_line = v.n_line.max(MIN_LOOP);
                    let fold = if v.fold == 0 { fold_index(n_line) } else { v.fold };
                    let map = LoopMap::new(n_line, v.bridge_comp, v.fold_delay, fold);
                    for (k, nv) in v.noise.iter().enumerate() {
                        let (r, l) = map.cells_of(nv.fraction);
                        noise_cells[s][k] =
                            ((1.0 + r).round() as usize, (1.0 + l).round() as usize);
                    }
                    // Collision with the next fret toward the bridge (fretted strings only).
                    buzz_cells[s].2 = f32::INFINITY;
                    if v.slap_left > 0 && v.palm_alpha >= 1.0 {
                        let (r, l) = map.cells_of(v.slap_frac);
                        let (kr, kl) = ((1.0 + r).round() as usize, (1.0 + l).round() as usize);
                        if kr != kl {
                            // The string rises from the stop toward the bridge saddle.
                            let clear = SLAP_CLEARANCE * self.action_mm * 2.0 * (1.0 - v.slap_frac);
                            buzz_cells[s] = (kr, kl, clear, 1.0);
                        }
                    } else if v.termination == Termination::HardFret && v.palm_alpha >= 1.0 {
                        // On a stiff low string the next fret can lie inside the fold's filter
                        // stretch: the contact moves to its edge, where the string stands higher.
                        let u = (1.0 - NEXT_FRET_FRAC).min(map.edge() - 0.005);
                        let (r, l) = map.cells_of(u);
                        let (kr, kl) = ((1.0 + r).round() as usize, (1.0 + l).round() as usize);
                        if kr != kl {
                            // Height above the next fret grows with the action; the string also
                            // moves mostly along the board, so only part of it reaches the fret.
                            let clear = self.buzz_clearance * self.action_mm * 2.0 * (1.0 - u);
                            buzz_cells[s] = (kr, kl, clear, 0.5);
                        }
                    }
                }
            }

            for s in 0..n {
                let v = &mut self.voices[s];
                let target = v.target_damping();
                if v.damping_cur != target {
                    if v.ramp_ctr.is_multiple_of(CHUNK as u32) {
                        let step = CHUNK as f32 / (DAMP_RAMP_MS * 0.001 * fs);
                        v.damping_cur = if (target - v.damping_cur).abs() <= step {
                            target
                        } else {
                            v.damping_cur + step.copysign(target - v.damping_cur)
                        };
                        self.update_coefs(s);
                    }
                    self.voices[s].ramp_ctr += 1;
                } else {
                    v.ramp_ctr = 0;
                }
            }

            for s in 0..n {
                let open_hz = self.open_hz[s];
                let intonation = self.params[s].intonation_cents * 0.01;
                let capo = self.capo;
                let v = &mut self.voices[s];
                let stop_raw = v.stop.next();
                let stop =
                    if v.stop_stepped && v.stop.left > 0 { stop_raw.round() } else { stop_raw };
                let bend = v.bend.next();
                let semis = capo + stop + bend + intonation * stop.clamp(0.0, 1.0);
                let f1 = open_hz * (semis / 12.0).exp2();
                if v.fold_ramp_left > 0 {
                    let left = v.fold_ramp_left as f32;
                    v.fold_delay += (v.fold_delay_target - v.fold_delay) / left;
                    v.fold_ramp_left -= 1;
                    v.filt_delay = v.bridge_delay + v.fold_delay;
                }
                let sounding = v.level >= TAIL_MIN_MS && v.n_line > 0.0;
                v.bridge_comp = if sounding {
                    let d = v.bridge_delay - v.bridge_comp;
                    v.bridge_comp + d.clamp(-DELAY_COMP_SPEED, DELAY_COMP_SPEED)
                } else {
                    v.bridge_delay
                };
                let target = (fs / f1 - v.bridge_comp - v.fold_delay).clamp(MIN_LOOP, max_loop);
                // The read point moves at most READ_SPEED cells per sample on a sounding string.
                // A fret change (a hammer-on, a tap, each fret of a slide) used to move it by
                // tens to hundreds of cells within a millisecond or two, in one sample on a
                // fretted slide: the wave reaching the bridge was squeezed like a Doppler shift,
                // a bright chirp on every new note (the modal bank only retunes its modes).
                let n_line = if !sounding {
                    target
                } else {
                    v.n_line + (target - v.n_line).clamp(-READ_SPEED, READ_SPEED)
                };
                v.n_line = n_line;
                let x = v.line.read(n_line);
                energy[s] += x * x;
                peak[s] = peak[s].max(x.abs());
                let y = v.loss.process(x);
                // Stored second-half cells are the negated left-going wave. A string that blew
                // up is reset at the end of the block; until then it must not reach the bridge,
                // which would carry it to every other string.
                incoming[s] = if y.is_finite() { -y } else { 0.0 };
                // The fading old note after a retake: its wave reaches the rigid bridge too.
                if any_tail && v.tail.left > 0 {
                    let t = &mut v.tail;
                    let x = t.line.read(t.n_line);
                    let y = t.loss.process(x);
                    tail_in[s] = y;
                    // Rigid bridge: the wave returns as it came, a difference of 2y at the saddle.
                    tail_diff[s] = if y.is_finite() { t.gain() * 2.0 * y } else { 0.0 };
                } else {
                    tail_diff[s] = 0.0;
                }
            }

            let force = self.bridge.scatter(n, &incoming, &mut outgoing, &tail_diff);
            out.set_bridge(i, force);

            for s in 0..n {
                let v = &mut self.voices[s];
                v.line.push(outgoing[s]);
                // The cells that crossed the fold pass the dispersion, oldest first. When the
                // loop shortens the fold moves in and takes several; when it lengthens it moves
                // out by one cell per sample and takes none: every value passes exactly once.
                let target = fold_index(v.n_line);
                if v.fold == 0 {
                    v.fold = target;
                }
                let end =
                    target.clamp((v.fold + 1).saturating_sub(FOLD_CATCH_UP).max(3), v.fold + 1);
                let mut k = v.fold;
                while k >= end {
                    let y = v.disp.process(v.line.get(k));
                    v.line.set(k, y);
                    k -= 1;
                }
                v.fold = end;
                let map = LoopMap::new(v.n_line, v.bridge_comp, v.fold_delay, v.fold);
                let period = v.n_line + v.bridge_comp + v.fold_delay;
                if v.palm_alpha < 1.0 || v.palm_damper.active {
                    let d = &mut v.palm_damper;
                    junction(&mut v.line, &map, v.palm_frac, v.palm_alpha, d, leak, period);
                }
                let touch = touch_point(v.touch_frac, &map);
                if v.touch_left > 0 {
                    v.touch_left -= 1;
                    let d = &mut v.touch_damper;
                    junction(&mut v.line, &map, touch, v.touch_alpha, d, leak, period);
                } else if v.touch_damper.active {
                    let d = &mut v.touch_damper;
                    junction(&mut v.line, &map, touch, 1.0, d, leak, period);
                }
                for (k, nv) in v.noise.iter_mut().enumerate() {
                    if nv.active() {
                        let x = nv.tick();
                        let (kr, kl) = noise_cells[s][k];
                        v.line.add(kr, 0.5 * x);
                        v.line.add(kl, -0.5 * x);
                    }
                }
                v.slap_left = v.slap_left.saturating_sub(1);
                let (kr, kl, clear, bounce) = buzz_cells[s];
                if clear.is_finite() {
                    fret_contact(&mut v.line, kr, kl, clear, bounce);
                }
                let mut tail_y = [0.0f32; MAX_TAPS];
                if any_tail && v.tail.left > 0 {
                    let t = &mut v.tail;
                    let g = t.gain();
                    t.left -= 1;
                    // Read and filtered before the bridge; rigid bridge for the fading note.
                    t.line.push(tail_in[s]);
                    let y = t.disp.process(t.line.get(t.fold));
                    t.line.set(t.fold, y);
                    for (k, ty) in tail_y.iter_mut().enumerate().take(ntaps) {
                        let (right, left) = t.map.cells_of(t.tap_frac[k]);
                        *ty = g * (t.line.read(1.0 + right) - t.line.read(1.0 + left));
                    }
                    if t.left == 0 {
                        t.line.clear();
                    }
                }
                for (t, ty) in tail_y.iter().enumerate().take(ntaps) {
                    let (right, left) = map.cells_of(self.tap_frac[s][t]);
                    // After the push every cell is one sample older.
                    let y = v.line.read(1.0 + right) - v.line.read(1.0 + left);
                    let sum = y + ty;
                    if !sum.is_finite() {
                        energy[s] = f32::NAN;
                    }
                    out.set_tap(s, t, i, sum);
                }
            }
        }

        // Safety and silence detection, once per block.
        let mut all_silent = true;
        if self.bridge.is_broken() {
            self.bridge.reset();
        }
        for s in 0..n {
            if !energy[s].is_finite() || peak[s] > RESET_LIMIT_MM {
                self.reset(s);
                self.voices[s].resets += 1;
                for t in 0..ntaps {
                    for i in 0..frames {
                        out.set_tap(s, t, i, 0.0);
                    }
                }
                continue;
            }
            let v = &mut self.voices[s];
            v.level = energy[s] / frames.max(1) as f32;
            if v.level > SILENCE_MS
                || v.tail.left > 0
                || v.touch_left > 0
                || v.noise.iter().any(|x| x.active())
            {
                all_silent = false;
            }
        }
        if all_silent && frames > 0 {
            self.silent = true;
            self.bridge.reset();
            for s in 0..n {
                let len = self.voices[s].n_line.ceil() as usize + 8;
                self.voices[s].line.clear_recent(len);
                self.voices[s].fold = 0;
                self.voices[s].disp.reset();
                self.voices[s].loss.reset();
            }
        }
    }

    fn is_silent(&self) -> bool {
        self.silent && !self.pending
    }
}

/// The string meets a fret under cells `kr` (right-going wave) and `kl` (stored negated
/// left-going wave): it stops there (`bounce` 0.5: the displacement is put at the fret) or is
/// thrown back (1: mirrored). Passive for `bounce` in 0..=1: the two cells' energy changes by
/// `2 b p (-clear - (1 - b) p) <= 0`, p being how far the string went past the fret.
#[inline]
fn fret_contact(line: &mut DelayLine, kr: usize, kl: usize, clear: f32, bounce: f32) {
    let y = line.get(kr) - line.get(kl);
    if y < -clear {
        let d = bounce.clamp(0.0, 1.0) * (-clear - y);
        line.add(kr, d);
        line.add(kl, -d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank() -> WaveguideBank {
        let text = include_str!("../../../instruments/test6.toml");
        let inst = wingfret_instrument::parse(text).unwrap().def;
        let mut b = WaveguideBank::new();
        b.prepare(48_000.0, &Capacity::standard(256));
        b.set_instrument(&inst);
        b
    }

    #[test]
    fn prepared_dispersion_matches_live_fits_after_control_changes() {
        let baseline = bank();
        let mut prepared = baseline.clone();
        prepared.prepare_open_dispersion(&Plane::default());
        let caps = Capacity::standard(256);
        let taps = Taps::single(0.1);
        for case in 0..6 {
            let render = |mut b: WaveguideBank| {
                b.reset(0);
                match case {
                    0 => (),
                    1 => b.set_reference_pitch(432.0),
                    2 => b.set_capo(3.0),
                    3 => b.set_stop(0, Stop::fret(7.0), Glide::INSTANT),
                    4 => b.set_tension(0, 1.01, Glide::INSTANT),
                    _ => b.set_heavy_strings(true),
                }
                b.excite(0, &Excitation::pick(0.12, 0.8));
                let mut out = BankOutput::new(&caps);
                for _ in 0..4 {
                    b.process(&taps, &mut out, 256);
                }
                (b.voices[0].disp_design, out)
            };
            let (design, expected) = render(baseline.clone());
            let (actual, output) = render(prepared.clone());
            assert_eq!(design, actual);
            assert_eq!(output.tap(0, 0), expected.tap(0, 0));
            assert_eq!(output.bridge(), expected.bridge());
        }
    }

    #[test]
    fn silent_until_plucked_then_decays_to_silence() {
        let mut b = bank();
        let caps = Capacity::standard(256);
        let mut out = BankOutput::new(&caps);
        let taps = Taps::single(0.1);
        b.process(&taps, &mut out, 256);
        assert!(b.is_silent());
        b.set_stop(0, Stop::fret(5.0), Glide::INSTANT);
        b.excite(0, &Excitation::pick(0.12, 0.8));
        b.process(&taps, &mut out, 256);
        assert!(!b.is_silent());
        assert!(out.tap(0, 0).iter().any(|x| x.abs() > 1e-3));
        b.damp(0, &Damping { amount: 1.0 });
        for _ in 0..(48_000 * 3 / 256) {
            b.process(&taps, &mut out, 256);
        }
        assert!(b.is_silent());
    }

    #[test]
    fn nan_resets_only_that_string() {
        let mut b = bank();
        let caps = Capacity::standard(256);
        let mut out = BankOutput::new(&caps);
        let taps = Taps::single(0.1);
        b.excite(1, &Excitation::pick(0.12, 0.8));
        b.excite(2, &Excitation::pick(0.12, 0.8));
        b.process(&taps, &mut out, 256);
        b.poke(1, f32::NAN);
        for _ in 0..4 {
            b.process(&taps, &mut out, 256);
        }
        assert_eq!(b.resets(1), 1);
        assert_eq!(b.resets(2), 0);
        assert!(out.tap(1, 0).iter().all(|x| x.is_finite()));
        assert!(out.tap(2, 0).iter().any(|x| x.abs() > 1e-4));
    }

    /// Total string energy proxy: impedance-weighted mean square of every string's loop.
    fn total_energy(b: &WaveguideBank) -> f64 {
        (0..b.n)
            .map(|s| {
                let v = &b.voices[s];
                let len = v.n_line.ceil() as usize;
                let e: f64 = (1..=len).map(|k| (v.line.get(k) as f64).powi(2)).sum();
                b.impedance[s] as f64 * e / len as f64
            })
            .sum()
    }

    #[test]
    fn coupling_energy_never_grows() {
        let text = include_str!("../../../instruments/wren.toml");
        let mut inst = wingfret_instrument::parse(text).unwrap().def;
        // The strongest bridge a file may set.
        inst.bridge.admittance = 0.2;
        let mut b = WaveguideBank::new();
        let caps = Capacity::standard(256);
        b.prepare(48_000.0, &caps);
        b.set_instrument(&inst);
        let mut out = BankOutput::new(&caps);
        let taps = Taps::single(0.1);
        for s in 0..6 {
            b.set_stop(s, Stop::fret(s as f32), Glide::INSTANT);
            b.excite(s, &Excitation::pick(0.11, 1.0));
        }
        // Energy per 0.25 s window, after the pluck settles.
        b.process(&taps, &mut out, 256);
        let mut last = f64::MAX;
        for _ in 0..24 {
            let mut e = 0.0;
            for _ in 0..47 {
                b.process(&taps, &mut out, 256);
                e += total_energy(&b);
            }
            assert!(e.is_finite());
            assert!(e <= last * 1.0001, "energy grew: {e} after {last}");
            last = e;
        }
        assert_eq!((0..6).map(|s| b.resets(s)).sum::<u32>(), 0);
    }

    /// Slaps and pops bounce off the frets: the contact only ever takes energy away.
    #[test]
    fn fret_contact_never_adds_energy() {
        let mut rng = crate::noise::Rng::new(7);
        let mut line = DelayLine::new(16);
        for _ in 0..100_000 {
            let (r, l) = (3.0 * rng.bipolar(), 3.0 * rng.bipolar());
            line.set(2, r);
            line.set(9, l);
            let clear = 0.01 + rng.bipolar().abs();
            let bounce = if rng.bipolar() > 0.0 { 1.0 } else { 0.5 };
            let before = r * r + l * l;
            fret_contact(&mut line, 2, 9, clear, bounce);
            let after = line.get(2).powi(2) + line.get(9).powi(2);
            assert!(after <= before + 1e-5, "{before} -> {after}");
            assert!(line.get(2) - line.get(9) >= -clear - 1e-5 || bounce < 1.0);
        }
    }

    /// Hard slaps and pops on every string of a bass with a moving bridge stay stable.
    #[test]
    fn slaps_and_pops_stay_stable() {
        let text = include_str!("../../../instruments/tawny.toml");
        let mut inst = wingfret_instrument::parse(text).unwrap().def;
        inst.bridge.admittance = 0.2;
        let mut b = WaveguideBank::new();
        let caps = Capacity::standard(256);
        b.prepare(48_000.0, &caps);
        b.set_instrument(&inst);
        let mut out = BankOutput::new(&caps);
        let taps = Taps::single(0.1);
        for round in 0..4 {
            for s in 0..4 {
                b.set_stop(s, Stop::fret((s + round) as f32), Glide::INSTANT);
                let kind = if s < 2 { ExcitationKind::Pop } else { ExcitationKind::Thumb };
                b.excite(s, &Excitation { position_m: 0.25, velocity: 1.0, kind, contact_ms: 0.5 });
            }
            // Past the contact window, energy per 0.25 s only falls.
            b.process(&taps, &mut out, 256);
            for _ in 0..8 {
                b.process(&taps, &mut out, 256);
            }
            let mut last = f64::MAX;
            for _ in 0..6 {
                let mut e = 0.0;
                for _ in 0..47 {
                    b.process(&taps, &mut out, 256);
                    e += total_energy(&b);
                }
                assert!(e.is_finite());
                assert!(e <= last * 1.0001, "energy grew: {e} after {last}");
                last = e;
            }
        }
        assert_eq!((0..4).map(|s| b.resets(s)).sum::<u32>(), 0);
    }

    #[test]
    fn retake_moves_the_old_note_to_a_fading_tail() {
        let mut b = bank();
        let caps = Capacity::standard(256);
        let mut out = BankOutput::new(&caps);
        let taps = Taps::single(0.1);
        b.set_stop(0, Stop::fret(5.0), Glide::INSTANT);
        b.excite(0, &Excitation::pick(0.12, 0.8));
        for _ in 0..40 {
            b.process(&taps, &mut out, 256);
        }
        b.retake(0, 8.0);
        b.set_stop(0, Stop::fret(7.0), Glide::INSTANT);
        assert!(b.voices[0].tail.left > 0);
        // The old note continues under the taps while the string itself is at rest.
        b.process(&taps, &mut out, 64);
        assert!(out.tap(0, 0)[0].abs() > 1e-4);
        for _ in 0..4 {
            b.process(&taps, &mut out, 256);
        }
        assert_eq!(b.voices[0].tail.left, 0);
        assert!(out.tap(0, 0).iter().all(|x| x.abs() < 1e-9));
    }

    #[test]
    fn nan_block_is_zeroed_immediately_and_touch_clears_on_retake() {
        let mut b = bank();
        let caps = Capacity::standard(128);
        let mut out = BankOutput::new(&caps);
        let taps = Taps::single(0.1);
        b.excite(0, &Excitation::pick(0.12, 0.8));
        b.touch(0, 0.5, 1.0, 80.0);
        b.process(&taps, &mut out, 128);
        assert!(b.voices[0].touch_left > 0);
        b.retake(0, 8.0);
        assert_eq!(b.voices[0].touch_left, 0);
        b.excite(0, &Excitation::pick(0.12, 0.8));
        b.poke(0, f32::NAN);
        b.process(&taps, &mut out, 128);
        assert_eq!(b.resets(0), 1);
        assert!(out.tap(0, 0).iter().all(|x| x.is_finite() && *x == 0.0));
    }

    #[test]
    fn touch_at_half_leaves_even_partials() {
        let caps = Capacity::standard(256);
        let taps = Taps::single(0.1);
        let level = |touch: bool| {
            let mut b = bank();
            let mut out = BankOutput::new(&caps);
            b.excite(2, &Excitation::pick(0.12, 0.8));
            if touch {
                b.touch(2, 0.5, 1.0, 80.0);
            }
            let mut e = 0.0f64;
            for k in 0..60 {
                b.process(&taps, &mut out, 256);
                if k > 30 {
                    e += out.tap(2, 0).iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
                }
            }
            e
        };
        let (free, touched) = (level(false), level(true));
        // Odd partials (most of the energy) are gone; the even ones ring on.
        assert!(touched < free * 0.5 && touched > free * 1e-3, "{touched} vs {free}");
    }
}
