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
//! The loop filters (stiffness dispersion, loss) and the bridge junction sit at the bridge end of
//! the loop, inside the per-sample loop over all strings.

use crate::bank::{
    BankOutput, Damping, Excitation, ExcitationKind, Glide, Stop, StringBank, Taps, Termination,
};
use crate::bridge::Bridge;
use crate::delay::DelayLine;
use crate::filters::{Dispersion, DispersionDesign, LossCoefs, LossFilter, design_dispersion};
use crate::pitch::{midi_to_hz, stop_length_m};
use crate::{Capacity, MAX_TAPS};
use std::f64::consts::PI;
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};

/// Samples between loop-filter coefficient updates.
const CHUNK: usize = 32;
/// Peak pluck displacement at velocity 1, millimetres.
const PLUCK_MM: f32 = 2.5;
/// A string whose displacement exceeds this (mm) has gone unstable and is reset.
const RESET_LIMIT_MM: f32 = 50.0;
/// Mean-square displacement (mm^2) below which a string counts as silent.
const SILENCE_MS: f32 = 1.0e-14;
/// Damping amount applied to idle strings that are hand-muted.
const IDLE_MUTE_AMOUNT: f32 = 0.15;
/// Pitch change (semitones) after which the dispersion filter is redesigned.
const DISPERSION_REDESIGN_SEMIS: f32 = 0.15;
/// Smallest loop delay the reads support.
const MIN_LOOP: f32 = 6.0;

#[derive(Debug, Clone, Copy, Default)]
struct Ramp {
    cur: f32,
    target: f32,
    step: f32,
    left: u32,
}

impl Ramp {
    fn set(&mut self, target: f32, samples: u32) {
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
    fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.cur = if self.left == 0 { self.target } else { self.cur + self.step };
        }
        self.cur
    }

    fn snap(&mut self) {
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
    intonation_cents: f32,
    max_stages: usize,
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
    damping: f32,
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
    disp_design: DispersionDesign,
    disp_valid: bool,
    filt_delay: f32,
    n_line: f32,
    resets: u32,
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
            stop_stepped: false,
            damping: 0.0,
            base_damping: 0.0,
            palm: 0.0,
            palm_pos_m: 0.015,
            palm_alpha: 1.0,
            palm_frac: 0.0,
            idle_muted: false,
            dirty: true,
            coef_semis: 0.0,
            disp_semis: 0.0,
            disp_design: DispersionDesign::NONE,
            disp_valid: false,
            filt_delay: 0.0,
            n_line: MIN_LOOP,
            resets: 0,
        }
    }

    fn clear(&mut self) {
        self.line.clear();
        self.disp.reset();
        self.loss.reset();
        self.dirty = true;
        self.disp_valid = false;
    }

    fn damping_amount(&self) -> f32 {
        let idle = if self.idle_muted { IDLE_MUTE_AMOUNT } else { 0.0 };
        self.damping.max(idle).max(self.base_damping)
    }
}

/// The waveguide implementation of [`StringBank`].
#[derive(Debug, Clone)]
pub struct WaveguideBank {
    fs: f32,
    a4_hz: f32,
    capo: f32,
    n: usize,
    delay_len: usize,
    params: [StringParams; MAX_STRINGS],
    open_hz: [f32; MAX_STRINGS],
    voices: Vec<Voice>,
    bridge: Bridge,
    silent: bool,
    pending: bool,
    tap_frac: [[f32; MAX_TAPS]; MAX_STRINGS],
}

impl Default for WaveguideBank {
    fn default() -> Self {
        Self::new()
    }
}

impl WaveguideBank {
    pub fn new() -> Self {
        Self {
            fs: 48_000.0,
            a4_hz: 440.0,
            capo: 0.0,
            n: 0,
            delay_len: 0,
            params: [StringParams::default(); MAX_STRINGS],
            open_hz: [0.0; MAX_STRINGS],
            voices: Vec::new(),
            bridge: Bridge::default(),
            silent: true,
            pending: false,
            tap_frac: [[0.0; MAX_TAPS]; MAX_STRINGS],
        }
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

    fn update_coefs(&mut self, s: usize) {
        let fs = self.fs as f64;
        let p = self.params[s];
        let v = &self.voices[s];
        let semis = self.semis(s, v.stop.cur, v.bend.cur);
        let f1 = self.open_hz[s] as f64 * (semis as f64 / 12.0).exp2();
        let n_total = fs / f1;
        let amount = v.damping_amount() as f64;
        let mut rate_lo = 1.0 / p.t60_low as f64 + amount * amount * 20.0;
        let mut rate_hi = 1.0 / p.t60_high as f64 + amount * 60.0;
        if v.termination == Termination::Finger {
            rate_lo += 0.5;
            rate_hi += 6.0;
        }
        let palm = v.palm as f64;
        rate_lo += palm * 1.5;
        rate_hi += palm * 1.5;
        let loss = LossCoefs::design(1.0 / rate_lo, 1.0 / rate_hi, f1, fs);
        let was_valid = v.disp_valid;
        let redesign = !v.disp_valid || (semis - v.disp_semis).abs() > DISPERSION_REDESIGN_SEMIS;
        let dd = if redesign {
            let frets = (self.capo + v.stop.cur) as f64;
            let ratio = (v.bend.cur as f64 / 12.0).exp2();
            let b = p.b_open as f64 * (frets / 6.0).exp2() / (ratio * ratio);
            design_dispersion(b, f1, fs, p.max_stages, n_total)
        } else {
            v.disp_design
        };
        let w1 = 2.0 * PI * f1 / fs;
        let v = &mut self.voices[s];
        if redesign {
            v.disp_design = dd;
            v.disp_semis = semis;
            v.disp_valid = true;
            let ramp = if was_valid { CHUNK as u32 } else { 0 };
            v.disp.set(dd.a, dd.stages, ramp);
        }
        v.loss.set(loss);
        v.filt_delay = (loss.phase_delay(w1) + dd.phase_delay(w1)) as f32;
        v.coef_semis = semis;
        v.dirty = false;
    }

    fn current_n_line(&mut self, s: usize) -> f32 {
        if self.voices[s].dirty {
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

/// Maps positions on the string to cells of the folded loop.
///
/// The loop is `n_line` buffer cells plus `filt_delay` samples inside the loop filters at the
/// bridge end. Positions are mapped over the whole loop (`n_line + filt_delay`), with the bridge
/// in the middle of the filter section, so the filters' delay does not shift where positions fall
/// for each partial. Only the frequency-dependent part of the filter delay remains as error.
#[derive(Debug, Clone, Copy)]
struct LoopMap {
    n_line: f32,
    half: f32,
    offset: f32,
}

impl LoopMap {
    #[inline]
    fn new(n_line: f32, filt_delay: f32) -> Self {
        let fd = filt_delay.max(0.0);
        Self { n_line, half: 0.5 * (n_line + fd), offset: 0.5 * fd }
    }

    /// Cell delays (before the next push) of the right- and left-going waves at fraction `u`
    /// of the vibrating length from the bridge.
    #[inline]
    fn cells_of(&self, u: f32) -> (f32, f32) {
        let d = (u * self.half - self.offset).clamp(1.0, self.n_line - 1.0);
        (d, self.n_line - d)
    }

    /// Inverse: for cell `k` (delay, between pushes), the fraction of length from the bridge and
    /// whether the cell holds the right-going wave.
    #[inline]
    fn position_of(&self, k: usize) -> (f32, bool) {
        let d = (k - 1) as f32;
        let mid = 0.5 * self.n_line;
        if d <= mid {
            ((d + self.offset) / self.half, true)
        } else {
            ((self.n_line - d + self.offset) / self.half, false)
        }
    }
}

/// Smooth minimum (polynomial), used to round the apex of the pluck shape.
#[inline]
fn smin(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.0 {
        return a.min(b);
    }
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

impl StringBank for WaveguideBank {
    fn prepare(&mut self, sample_rate: f32, caps: &Capacity) {
        assert!(sample_rate > 0.0 && sample_rate <= caps.max_sample_rate);
        self.fs = sample_rate;
        self.delay_len = caps.delay_len();
        self.voices = (0..caps.max_strings).map(|_| Voice::new(self.delay_len)).collect();
        self.silent = true;
        self.pending = false;
    }

    fn set_instrument(&mut self, inst: &InstrumentDef) {
        self.n = inst.strings.len().min(MAX_STRINGS).min(self.voices.len());
        for (s, d) in inst.strings.iter().take(self.n).enumerate() {
            let stages = ((d.inharmonicity * 4.0e4).round() as usize).clamp(1, 8);
            self.params[s] = StringParams {
                open_note: d.note,
                scale_m: d.scale_length_m,
                b_open: d.inharmonicity,
                t60_low: d.t60_low_s,
                t60_high: d.t60_high_s,
                intonation_cents: d.intonation_cents,
                max_stages: stages,
            };
        }
        self.set_reference_pitch(self.a4_hz);
        for s in 0..self.voices.len() {
            self.reset(s);
            let v = &mut self.voices[s];
            v.stop.set(0.0, 0);
            v.bend.set(0.0, 0);
            v.termination = Termination::Open;
            v.damping = 0.0;
            v.palm = 0.0;
            v.palm_alpha = 1.0;
            v.idle_muted = false;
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
        let vel = e.velocity.clamp(0.0, 1.0);
        // Release damping is lifted when the string is played again.
        if self.voices[s].damping > 0.0 {
            self.voices[s].damping = 0.0;
            self.voices[s].dirty = true;
        }
        let n_line = self.current_n_line(s);
        let len = self.vibrating_length_m(s);
        let width_m = match e.kind {
            ExcitationKind::Pick { stiffness } => 0.003 + 0.004 * (1.0 - stiffness.clamp(0.0, 1.0)),
            ExcitationKind::Finger => 0.012,
            ExcitationKind::Thumb => 0.02,
            ExcitationKind::Pop => 0.004,
            ExcitationKind::Tap | ExcitationKind::Hammer => 0.006,
        } * (1.3 - 0.6 * vel);
        let u0 = (e.position_m / len).clamp(0.02, 0.98);
        let k = width_m / len;
        let amp = PLUCK_MM * vel;
        let shape = |u: f32| amp * smin(u / u0, (1.0 - u) / (1.0 - u0), k).max(0.0);
        let v = &mut self.voices[s];
        let map = LoopMap::new(n_line, v.filt_delay);
        let last = n_line.ceil() as usize + 1;
        for cell in 1..=last {
            let (u, right) = map.position_of(cell);
            if u <= 1.0 {
                v.line.add(cell, if right { 0.5 } else { -0.5 } * shape(u));
            }
        }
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
            let r = 0.3 * amount * amount;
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
    }

    fn process(&mut self, taps: &Taps, out: &mut BankOutput, frames: usize) {
        out.begin(frames);
        let n = self.n;
        let ntaps = taps.count.min(MAX_TAPS);
        if self.silent && !self.pending {
            for v in self.voices.iter_mut().take(n) {
                v.stop.snap();
                v.bend.snap();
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
        let max_loop = self.max_loop();
        let fs = self.fs;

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
                let n_line = (fs / f1 - v.filt_delay).clamp(MIN_LOOP, max_loop);
                v.n_line = n_line;
                let x = v.line.read(n_line);
                energy[s] += x * x;
                peak[s] = peak[s].max(x.abs());
                let y = v.loss.process(v.disp.process(x));
                // Stored second-half cells are the negated left-going wave.
                incoming[s] = -y;
            }

            let force = self.bridge.scatter(n, &incoming, &mut outgoing);
            out.set_bridge(i, force);

            for s in 0..n {
                let v = &mut self.voices[s];
                v.line.push(outgoing[s]);
                let map = LoopMap::new(v.n_line, v.filt_delay);
                if v.palm_alpha < 1.0 {
                    // Scattering junction of a damper at the palm (after the push, cells are one
                    // sample older). Stored left cells are the negated left-going wave.
                    let (right, left) = map.cells_of(v.palm_frac);
                    let kr = (1.0 + right).round() as usize;
                    let kl = (1.0 + left).round() as usize;
                    if kr != kl {
                        let a = v.line.get(kr);
                        let b = -v.line.get(kl);
                        let yj = v.palm_alpha * (a + b);
                        v.line.set(kr, yj - b);
                        v.line.set(kl, -(yj - a));
                    }
                }
                for t in 0..ntaps {
                    let (right, left) = map.cells_of(self.tap_frac[s][t]);
                    // After the push every cell is one sample older.
                    let y = v.line.read(1.0 + right) - v.line.read(1.0 + left);
                    out.set_tap(s, t, i, y);
                }
            }
        }

        // Safety and silence detection, once per block.
        let mut all_silent = true;
        for s in 0..n {
            if !energy[s].is_finite() || peak[s] > RESET_LIMIT_MM {
                self.reset(s);
                self.voices[s].resets += 1;
                continue;
            }
            if energy[s] / frames.max(1) as f32 > SILENCE_MS {
                all_silent = false;
            }
        }
        if all_silent && frames > 0 {
            self.silent = true;
            for s in 0..n {
                let len = self.voices[s].n_line.ceil() as usize + 8;
                self.voices[s].line.clear_recent(len);
                self.voices[s].disp.reset();
                self.voices[s].loss.reset();
            }
        }
    }

    fn is_silent(&self) -> bool {
        self.silent && !self.pending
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
}
