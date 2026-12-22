//! Modal string bank: every string is a set of damped resonators, one per vibration mode.
//!
//! Mode `k` (1-based) has shape `sin(k pi u)` (`u` = fraction of the vibrating length from the
//! bridge), frequency `k f1 sqrt((1 + B k^2) / (1 + B))` (partial 1 exactly at the played pitch,
//! the upper partials stretched by stiffness), and its own decay. Each resonator is one complex
//! pole: the real part of its state is the mode's displacement amplitude, the imaginary part
//! carries its velocity. Plucks and strikes project their shapes onto the modes; pickups read
//! the sum of the modes weighted by their shapes at the tap points.
//!
//! The physics is shared with [`crate::WaveguideBank`]: the same pitch, stiffness, decay times
//! (the waveguide's loop loss evaluated at each mode's frequency), contact shapes, palm and
//! harmonic-touch dampers (point dashpots: a mode loses energy by its shape's square at the
//! damper), noise bursts and fret collisions. What differs is the representation: the decay and
//! tuning of every partial are exact (no loop filter approximations), and the string has a
//! rigid bridge (no bridge coupling or sympathetic ringing yet; the waveguide has them).
//!
//! Modes stop at [`MAX_MODES`] or 16 kHz (0.45 fs at low rates), whichever comes first. Strings
//! that are silent are skipped.

use crate::bank::{
    BankOutput, Damping, Excitation, Glide, HEAVY_CORNER_SCALE, HEAVY_GAUGE_SCALE,
    HEAVY_INHARMONICITY_SCALE, HEAVY_T60_LOW_SCALE, NoiseBurst, Plane, Stop, StringBank, Taps,
    Termination,
};
use crate::bridge::Preload;
use crate::filters::LossCoefs;
use crate::noise::{NoiseVoice, hash};
use crate::pitch::{midi_to_hz, stop_length_m};
use crate::waveguide::{
    BUZZ_CLEARANCE_MAX, CHUNK, DAMP_RAMP_MS, IDLE_MUTE_AMOUNT, NEXT_FRET_FRAC, RESET_LIMIT_MM,
    Ramp, SILENCE_MS, SLAP_CLEARANCE, SLAP_CONTACT_MS, TAIL_MIN_MS, contact, decay_times,
    fretted_loss, palm_resistance, pluck_rounding, strike_smoothing, strike_width,
    touch_resistance,
};
use crate::{Capacity, MAX_TAPS};
use std::f32::consts::PI;
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};

/// Most modes per string.
pub const MAX_MODES: usize = 160;

/// Bridge force per unit of [`Modes::bridge_slope`]: the slope times the wave travel per sample
/// (the waveguide's units).
#[inline]
fn bridge_scale(f1_hz: f32, fs: f32) -> f32 {
    -2.0 * PI * f1_hz / fs
}
/// Highest mode frequency.
const MAX_MODE_HZ: f32 = 16_000.0;
const NOISE_VOICES: usize = 2;
/// Pitch change (semitones) after which the poles are recomputed while gliding.
const REPOLE_SEMIS: f32 = 0.005;

#[derive(Debug, Clone, Copy, Default)]
struct StringParams {
    open_note: f32,
    scale_m: f32,
    b_open: f32,
    t60_low: f32,
    t60_high: f32,
    loss_corner_hz: f32,
    intonation_cents: f32,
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

/// Mode states and poles, structure of arrays.
#[derive(Debug, Clone)]
struct Modes {
    count: usize,
    re: [f32; MAX_MODES],
    im: [f32; MAX_MODES],
    zr: [f32; MAX_MODES],
    zi: [f32; MAX_MODES],
}

impl Modes {
    fn new() -> Self {
        Self {
            count: 0,
            re: [0.0; MAX_MODES],
            im: [0.0; MAX_MODES],
            zr: [0.0; MAX_MODES],
            zi: [0.0; MAX_MODES],
        }
    }

    fn clear(&mut self) {
        self.re.fill(0.0);
        self.im.fill(0.0);
    }

    /// The string's slope at the bridge (sum of the modes' displacements times their number).
    #[inline]
    fn bridge_slope(&self) -> f32 {
        let c = self.count;
        self.re[..c].iter().enumerate().map(|(k, a)| (k + 1) as f32 * a).sum()
    }

    /// One sample of every resonator.
    #[inline]
    fn tick(&mut self) {
        let n = self.count;
        let (re, im) = (&mut self.re[..n], &mut self.im[..n]);
        let (zr, zi) = (&self.zr[..n], &self.zi[..n]);
        for k in 0..n {
            let (a, b) = (re[k], im[k]);
            re[k] = a * zr[k] - b * zi[k];
            im[k] = a * zi[k] + b * zr[k];
        }
    }

    /// Displacement at the point whose mode shapes are `phi`.
    #[inline]
    fn at(&self, phi: &[f32; MAX_MODES]) -> f32 {
        let n = self.count;
        self.re[..n].iter().zip(&phi[..n]).map(|(a, p)| a * p).sum()
    }

    /// Mean-square displacement along the string.
    fn level(&self) -> f32 {
        let n = self.count;
        0.5 * self.re[..n].iter().zip(&self.im[..n]).map(|(a, b)| a * a + b * b).sum::<f32>()
    }
}

/// Mode shapes `sin(k pi u)` at fraction `u`.
fn shapes(u: f32, count: usize, out: &mut [f32; MAX_MODES]) {
    // Recurrence sin((k+1)x) = 2 cos x sin(kx) - sin((k-1)x), in f64 to stay accurate.
    let x = (PI * u) as f64;
    let c2 = 2.0 * x.cos();
    let (mut prev, mut cur) = (0.0f64, x.sin());
    for o in out.iter_mut().take(count) {
        *o = cur as f32;
        let next = c2 * cur - prev;
        prev = cur;
        cur = next;
    }
    out[count..].fill(0.0);
}

#[derive(Debug, Clone)]
struct Tail {
    modes: Modes,
    phi: [[f32; MAX_MODES]; MAX_TAPS],
    f1: f32,
    left: u32,
    len: u32,
}

impl Tail {
    fn gain(&self) -> f32 {
        let x = self.left as f32 / self.len as f32;
        x * x * (3.0 - 2.0 * x)
    }
}

#[derive(Debug, Clone)]
struct Voice {
    modes: Modes,
    /// `k^2`-like stiffness weight of each mode (its frequency squared, relative), for passive
    /// collision corrections.
    weight: [f32; MAX_MODES],
    /// Shapes at the taps.
    tap_phi: Box<[[f32; MAX_MODES]; MAX_TAPS]>,
    stop: Ramp,
    bend: Ramp,
    stop_stepped: bool,
    termination: Termination,
    damping: f32,
    damping_cur: f32,
    base_damping: f32,
    idle_muted: bool,
    palm: f32,
    palm_pos_m: f32,
    touch_r: f32,
    touch_frac: f32,
    touch_left: u32,
    slap_frac: f32,
    slap_left: u32,
    dirty: bool,
    /// Samples since the last pole update (poles follow glides every [`CHUNK`] samples).
    ctr: u32,
    /// Separate counter for damping ramps so frequent pole updates do not stall them.
    ramp_ctr: u32,
    pole_semis: f32,
    /// Fundamental at the last pole update, Hz.
    f1: f32,
    noise: [NoiseVoice; NOISE_VOICES],
    noise_phi: Box<[[f32; MAX_MODES]; NOISE_VOICES]>,
    noise_seed: u32,
    level: f32,
    resets: u32,
    tail: Box<Tail>,
    /// A pluck's static load on the bridge, let in gradually (see [`Preload`]).
    preload: Preload,
}

impl Voice {
    fn new() -> Self {
        Self {
            modes: Modes::new(),
            weight: [1.0; MAX_MODES],
            tap_phi: Box::new([[0.0; MAX_MODES]; MAX_TAPS]),
            stop: Ramp::default(),
            bend: Ramp::default(),
            stop_stepped: false,
            termination: Termination::Open,
            damping: 0.0,
            damping_cur: 0.0,
            base_damping: 0.0,
            idle_muted: false,
            palm: 0.0,
            palm_pos_m: 0.015,
            touch_r: 0.0,
            touch_frac: 0.5,
            touch_left: 0,
            slap_frac: 0.0,
            slap_left: 0,
            dirty: true,
            ctr: 0,
            ramp_ctr: 0,
            pole_semis: 0.0,
            f1: 100.0,
            noise: [NoiseVoice::default(); NOISE_VOICES],
            noise_phi: Box::new([[0.0; MAX_MODES]; NOISE_VOICES]),
            noise_seed: 1,
            level: 0.0,
            resets: 0,
            tail: Box::new(Tail {
                modes: Modes::new(),
                phi: [[0.0; MAX_MODES]; MAX_TAPS],
                f1: 100.0,
                left: 0,
                len: 1,
            }),
            preload: Preload::default(),
        }
    }

    fn target_damping(&self) -> f32 {
        let idle = if self.idle_muted { IDLE_MUTE_AMOUNT } else { 0.0 };
        self.damping.max(idle).max(self.base_damping)
    }

    fn clear(&mut self) {
        self.modes.clear();
        self.preload.clear();
        self.tail.left = 0;
        self.tail.modes.clear();
        self.level = 0.0;
        self.touch_left = 0;
        self.slap_left = 0;
        for n in self.noise.iter_mut() {
            n.stop();
        }
        self.dirty = true;
    }

    fn active(&self) -> bool {
        self.level > SILENCE_MS
            || self.tail.left > 0
            || self.touch_left > 0
            || self.noise.iter().any(|n| n.active())
    }
}

/// The modal implementation of [`StringBank`].
#[derive(Debug, Clone)]
pub struct ModalBank {
    fs: f32,
    a4_hz: f32,
    capo: f32,
    n: usize,
    params: [StringParams; MAX_STRINGS],
    /// The instrument's own strings; `params` are these or a heavier set.
    base: [StringParams; MAX_STRINGS],
    heavy: bool,
    plane: Plane,
    open_hz: [f32; MAX_STRINGS],
    voices: Vec<Voice>,
    tap_frac: [[f32; MAX_TAPS]; MAX_STRINGS],
    action_mm: f32,
    fretted_decay_per_khz: f32,
    buzz_clearance: f32,
    silent: bool,
    pending: bool,
    /// Tap positions of the last processed block.
    taps: Taps,
    /// String impedance relative to the instrument's mean (weights each string's bridge force).
    z_rel: [f32; MAX_STRINGS],
}

impl Default for ModalBank {
    fn default() -> Self {
        Self::new()
    }
}

impl ModalBank {
    pub fn new() -> Self {
        Self {
            fs: 48_000.0,
            a4_hz: 440.0,
            capo: 0.0,
            n: 0,
            params: [StringParams::default(); MAX_STRINGS],
            base: [StringParams::default(); MAX_STRINGS],
            heavy: false,
            plane: Plane::default(),
            open_hz: [0.0; MAX_STRINGS],
            voices: Vec::new(),
            tap_frac: [[0.0; MAX_TAPS]; MAX_STRINGS],
            action_mm: 1.8,
            fretted_decay_per_khz: 0.0,
            buzz_clearance: BUZZ_CLEARANCE_MAX,
            silent: true,
            pending: false,
            taps: Taps::single(0.1),
            z_rel: [1.0; MAX_STRINGS],
        }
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
        }
        self.set_reference_pitch(self.a4_hz);
    }

    pub fn string_count(&self) -> usize {
        self.n
    }

    /// Number of safety resets string `s` has had.
    pub fn resets(&self, s: usize) -> u32 {
        self.voices[s].resets
    }

    /// Number of modes string `s` runs at its current pitch.
    pub fn mode_count(&self, s: usize) -> usize {
        self.voices[s].modes.count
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

    /// Test hook: overwrite one mode amplitude of string `s` (used to inject NaN).
    #[doc(hidden)]
    pub fn poke(&mut self, s: usize, v: f32) {
        self.voices[s].modes.re[0] = v;
        self.voices[s].level = 1.0;
        self.silent = false;
        self.pending = true;
    }

    /// Total vibration energy (sum of `w_k |mode|^2`), for tests.
    #[doc(hidden)]
    pub fn energy(&self) -> f64 {
        (0..self.n)
            .map(|s| {
                let v = &self.voices[s];
                (0..v.modes.count)
                    .map(|k| {
                        let (a, b) = (v.modes.re[k] as f64, v.modes.im[k] as f64);
                        v.weight[k] as f64 * (a * a + b * b)
                    })
                    .sum::<f64>()
            })
            .sum()
    }

    #[inline]
    /// Disable fret buzz collisions (used for the second vibration plane, which swings along the frets).
    pub(crate) fn disable_fret_buzz(&mut self) {
        self.buzz_clearance = f32::INFINITY;
    }

    fn semis(&self, s: usize, stop: f32, bend: f32) -> f32 {
        let p = &self.params[s];
        self.capo + stop + bend + p.intonation_cents * 0.01 * stop.clamp(0.0, 1.0)
    }

    fn glide_samples(&self, g: Glide) -> u32 {
        (g.ms.max(0.0) * 0.001 * self.fs).round() as u32
    }

    /// Recompute string `s`'s poles, mode count, weights and point shapes.
    fn update(&mut self, s: usize) {
        let taps = self.taps;
        let fs = self.fs;
        let p = self.params[s];
        let len = self.vibrating_length_m(s);
        let ntaps = taps.count.min(MAX_TAPS);
        for t in 0..ntaps {
            self.tap_frac[s][t] = (taps.pos_m[t][s] / len).clamp(0.0, 1.0);
        }
        let open_hz = self.open_hz[s];
        let capo = self.capo;
        let per_khz = self.fretted_decay_per_khz;
        let v = &mut self.voices[s];
        let stop = if v.stop_stepped && v.stop.left > 0 { v.stop.cur.round() } else { v.stop.cur };
        let semis = capo + stop + v.bend.cur + p.intonation_cents * 0.01 * stop.clamp(0.0, 1.0);
        let f1 = open_hz * (semis / 12.0).exp2();
        let ratio = (v.bend.cur / 12.0).exp2();
        let b = p.b_open * ((capo + stop) / 6.0).exp2() / (ratio * ratio);
        let stop_loss = fretted_loss(per_khz, v.termination, f1);
        let (t60_lo, t60_hi) =
            decay_times(p.t60_low, p.t60_high, v.damping_cur, v.termination, v.palm, stop_loss);
        let loss = LossCoefs::design(t60_lo, t60_hi, p.loss_corner_hz as f64, f1 as f64, fs as f64);
        // Point dashpots: a mode decays at 2 r f1 sin^2 (r = resistance / wave impedance).
        let palm_frac = (v.palm_pos_m / len).clamp(0.0, 1.0);
        let palm_rate = 2.0 * palm_resistance(v.palm) * f1;
        // A firm touch (a harmonic's fingertip, r = 4) is nearly a clamp: it reflects most of
        // the wave and absorbs only part of it, r / (1 + r)^2 of what the small-r dashpot
        // formula gives. Taken at face value the partials with a node off the finger died
        // 100 dB in the touch, a harmonic purer than any string (reference about 40 dB; the
        // waveguide's junction does this by itself).
        let touch_abs = v.touch_r / ((1.0 + v.touch_r) * (1.0 + v.touch_r));
        let touch_rate = if v.touch_left > 0 { 2.0 * touch_abs * f1 } else { 0.0 };
        let f_max = MAX_MODE_HZ.min(0.45 * fs).min(self.plane.max_hz);
        let mut count = 0;
        let mut palm_phi = [0.0f32; MAX_MODES];
        shapes(palm_frac, MAX_MODES, &mut palm_phi);
        let mut touch_phi = [0.0f32; MAX_MODES];
        if touch_rate > 0.0 {
            shapes(v.touch_frac, MAX_MODES, &mut touch_phi);
        }
        let inv = 1.0 / (1.0 + b);
        for k in 0..MAX_MODES {
            let kk = (k + 1) as f32;
            let f = f1 * kk * ((1.0 + b * kk * kk) * inv).sqrt();
            if f > f_max {
                break;
            }
            let w = 2.0 * PI * f / fs;
            let (sw, cw) = w.sin_cos();
            // The waveguide's loss per loop pass at this frequency, f1 passes per second.
            let h2 = loss.power(cw as f64) as f32;
            let mut rate = -0.5 * h2.max(1e-30).ln() * f1;
            rate += palm_rate * palm_phi[k] * palm_phi[k];
            rate += touch_rate * touch_phi[k] * touch_phi[k];
            let r = (-rate / fs).exp().min(1.0 - 1e-7);
            v.modes.zr[k] = r * cw;
            v.modes.zi[k] = r * sw;
            v.weight[k] = (f / f1) * (f / f1);
            count = k + 1;
        }
        // Modes that no longer fit fall silent.
        for k in count..v.modes.count {
            v.modes.re[k] = 0.0;
            v.modes.im[k] = 0.0;
        }
        v.modes.count = count;
        for t in 0..ntaps {
            shapes(self.tap_frac[s][t], count, &mut v.tap_phi[t]);
        }
        for (k, nv) in v.noise.iter().enumerate() {
            if nv.active() {
                shapes(nv.fraction, count, &mut v.noise_phi[k]);
            }
        }
        v.f1 = f1;
        v.pole_semis = semis;
        v.dirty = false;
        v.ctr = 0;
    }
}

impl StringBank for ModalBank {
    fn prepare(&mut self, sample_rate: f32, caps: &Capacity) {
        assert!(sample_rate > 0.0 && sample_rate <= caps.max_sample_rate);
        self.fs = sample_rate;
        self.voices = (0..caps.max_strings).map(|_| Voice::new()).collect();
        self.silent = true;
        self.pending = false;
    }

    fn set_instrument(&mut self, inst: &InstrumentDef) {
        self.n = inst.strings.len().min(MAX_STRINGS).min(self.voices.len());
        for (s, d) in inst.strings.iter().take(self.n).enumerate() {
            self.base[s] = StringParams {
                open_note: d.note,
                scale_m: d.scale_length_m,
                b_open: d.inharmonicity,
                t60_low: d.t60_low_s,
                t60_high: d.t60_high_s,
                loss_corner_hz: d.loss_corner_hz,
                intonation_cents: d.intonation_cents,
                gauge_m: d.gauge_in * 0.0254,
            };
            self.params[s] = self.base[s].strings(self.heavy).in_plane(&self.plane, s);
        }
        self.action_mm = inst.action_mm;
        self.fretted_decay_per_khz = inst.fretted_decay_per_khz;
        // Wave impedance T / c with c = 2 L f, relative to the mean (as the waveguide's bridge).
        let mut z = [0.0f32; MAX_STRINGS];
        for (s, d) in inst.strings.iter().take(self.n).enumerate() {
            z[s] = d.tension_n / (2.0 * d.scale_length_m * midi_to_hz(d.note, 440.0));
        }
        let mean = z[..self.n].iter().sum::<f32>() / self.n.max(1) as f32;
        for s in 0..MAX_STRINGS {
            self.z_rel[s] = if mean > 0.0 && s < self.n { z[s] / mean } else { 1.0 };
        }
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
        v.termination = stop.termination;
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
        let v = &mut self.voices[s];
        // Release damping is lifted at once when the string is played again.
        v.damping = 0.0;
        v.damping_cur = v.target_damping();
        // Poles (and the mode count) for the pitch the note starts at.
        self.update(s);
        let len = self.vibrating_length_m(s);
        let c = contact(e, self.params[s].gauge_m);
        let u0 = (e.position_m / len).clamp(0.02, 0.98);
        let w = strike_width(&c, self.wave_speed_mps(s), len);
        let h = pluck_rounding(&c, self.wave_speed_mps(s), len, u0, 0.0, 1.0);
        let v = &mut self.voices[s];
        v.slap_frac = if c.strike { u0 } else { 0.0 };
        v.slap_left = if c.strike { (SLAP_CONTACT_MS * 0.001 * self.fs) as u32 } else { 0 };
        let count = v.modes.count;
        let mut phi = [0.0f32; MAX_MODES];
        shapes(u0, count, &mut phi);
        let denom = PI * PI * u0 * (1.0 - u0);
        let slope_before = v.modes.bridge_slope();
        for k in 0..count {
            let kk = (k + 1) as f32;
            // A strike's contact: a box average over its width. A pluck's apex: the triangle
            // kernel of the contact and the release (sinc squared), as in the waveguide.
            let sinc = |x: f32| if x > 1e-4 { x.sin() / x } else { 1.0 };
            let smooth =
                if c.strike { strike_smoothing(kk, w) } else { sinc(0.5 * PI * kk * h).powi(2) };
            if c.strike {
                // A velocity impulse at u0: displacement amplitude 2 A sin(k pi u0) / (k pi),
                // starting from zero (sin phase).
                v.modes.im[k] -= 2.0 * c.amp_mm * phi[k] / (PI * kk) * smooth;
            } else {
                // Triangle with its apex at u0.
                v.modes.re[k] += 2.0 * c.amp_mm * phi[k] / (kk * kk * denom) * smooth;
            }
        }
        // The bent string's load on the bridge comes in over a moment, not in one sample.
        let load = (v.modes.bridge_slope() - slope_before) * bridge_scale(v.f1, self.fs);
        v.preload.start(load * self.z_rel[s], self.fs);
        v.level = v.level.max(SILENCE_MS * 2.0);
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
        self.voices[s].idle_muted = muted;
        self.voices[s].dirty = true;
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
            v.dirty = true;
        }
    }

    fn touch(&mut self, s: usize, fraction: f32, amount: f32, hold_ms: f32) {
        if s >= self.n {
            return;
        }
        let v = &mut self.voices[s];
        let amount = amount.clamp(0.0, 1.0);
        v.touch_r = touch_resistance(amount);
        v.touch_frac = fraction.clamp(0.02, 0.98);
        v.touch_left = if amount > 0.0 { (hold_ms.max(0.0) * 0.001 * self.fs) as u32 } else { 0 };
        v.dirty = true;
        if v.touch_left > 0 {
            self.silent = false;
            self.pending = true;
        }
    }

    fn retake(&mut self, s: usize, fade_ms: f32) {
        if s >= self.n {
            return;
        }
        let fs = self.fs;
        let v = &mut self.voices[s];
        if v.touch_left > 0 {
            v.touch_left = 0;
            v.dirty = true;
        }
        v.preload.clear();
        if v.level < TAIL_MIN_MS || fade_ms <= 0.0 {
            return;
        }
        let t = &mut *v.tail;
        t.modes.clone_from(&v.modes);
        t.phi = *v.tap_phi;
        t.f1 = v.f1;
        t.len = ((fade_ms * 0.001 * fs) as u32).max(1);
        t.left = t.len;
        v.modes.clear();
        v.level = 0.0;
        self.pending = true;
        self.silent = false;
    }

    fn restart(&mut self, s: usize) {
        if s >= self.n {
            return;
        }
        let v = &mut self.voices[s];
        v.modes.clear();
        v.preload.clear();
        v.level = 0.0;
        v.slap_left = 0;
        if v.touch_left > 0 {
            v.touch_left = 0;
            v.dirty = true;
        }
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
        let slot = v.noise.iter().position(|n| !n.active()).unwrap_or(0);
        v.noise[slot].start(burst, fs, v.noise_seed);
        let count = v.modes.count.max(1);
        shapes(v.noise[slot].fraction, count, &mut v.noise_phi[slot]);
        v.dirty = true;
        self.pending = true;
        self.silent = false;
    }

    fn set_heavy_strings(&mut self, heavy: bool) {
        if heavy == self.heavy {
            return;
        }
        self.heavy = heavy;
        for s in 0..self.n {
            self.params[s] = self.base[s].strings(heavy).in_plane(&self.plane, s);
            self.voices[s].dirty = true;
        }
    }

    fn set_fret_buzz(&mut self, amount: f32) {
        let a = amount.clamp(0.0, 1.0);
        self.buzz_clearance = BUZZ_CLEARANCE_MAX - (BUZZ_CLEARANCE_MAX - 1.5) * a;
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
        out.clear(n, ntaps);
        if self.silent && !self.pending {
            for v in self.voices.iter_mut().take(n) {
                v.stop.snap();
                v.bend.snap();
                v.damping_cur = v.target_damping();
                v.dirty = true;
            }
            return;
        }
        self.pending = false;
        if *taps != self.taps {
            self.taps = *taps;
            for v in self.voices.iter_mut() {
                v.dirty = true;
            }
        }
        let fs = self.fs;
        let ramp_step = CHUNK as f32 / (DAMP_RAMP_MS * 0.001 * fs);
        let mut all_silent = true;
        for s in 0..n {
            if !self.voices[s].active() && !self.voices[s].dirty {
                // Keep the controls moving so a later pluck starts in the right place.
                let v = &mut self.voices[s];
                for _ in 0..frames {
                    v.stop.next();
                    v.bend.next();
                }
                v.damping_cur = v.target_damping();
                continue;
            }
            let mut energy_peak = 0.0f32;
            for i in 0..frames {
                {
                    self.voices[s].stop.next();
                    self.voices[s].bend.next();
                    let semis = {
                        let v = &self.voices[s];
                        let stop = if v.stop_stepped && v.stop.left > 0 {
                            v.stop.cur.round()
                        } else {
                            v.stop.cur
                        };
                        self.semis(s, stop, v.bend.cur)
                    };
                    let v = &mut self.voices[s];
                    let target = v.target_damping();
                    if v.damping_cur != target {
                        if v.ramp_ctr.is_multiple_of(CHUNK as u32) {
                            v.damping_cur = if (target - v.damping_cur).abs() <= ramp_step {
                                target
                            } else {
                                v.damping_cur + ramp_step.copysign(target - v.damping_cur)
                            };
                            v.dirty = true;
                        }
                        v.ramp_ctr += 1;
                    } else {
                        v.ramp_ctr = 0;
                    }
                    if !v.dirty && v.ctr >= CHUNK as u32 {
                        if (semis - v.pole_semis).abs() > REPOLE_SEMIS
                            || v.stop.left > 0
                            || v.bend.left > 0
                        {
                            v.dirty = true;
                        } else {
                            v.ctr = 0;
                        }
                    }
                }
                if self.voices[s].dirty {
                    self.update(s);
                }
                let action_mm = self.action_mm;
                let z_rel = self.z_rel[s];
                let buzz_clearance = self.buzz_clearance;
                let v = &mut self.voices[s];
                v.ctr += 1;
                if v.touch_left > 0 {
                    v.touch_left -= 1;
                    if v.touch_left == 0 {
                        v.dirty = true;
                    }
                }
                v.modes.tick();
                // Noise bursts: a displacement of x over one sample's travel (2 f1 / fs of
                // the length) at the burst's point.
                let du = 2.0 * v.f1 / fs;
                for k in 0..NOISE_VOICES {
                    if v.noise[k].active() {
                        let x = v.noise[k].tick() * 2.0 * du;
                        let c = v.modes.count;
                        for (a, p) in v.modes.re[..c].iter_mut().zip(&v.noise_phi[k][..c]) {
                            *a += x * p;
                        }
                    }
                }
                // Fret collisions: where the string would pass the fret, move it back with the
                // least change of potential energy (never adds energy).
                let collide = if v.slap_left > 0 && v.palm <= 0.0 {
                    Some((v.slap_frac, SLAP_CLEARANCE * action_mm * 2.0 * (1.0 - v.slap_frac), 1.0))
                } else if v.termination == Termination::HardFret
                    && v.palm <= 0.0
                    && buzz_clearance.is_finite()
                {
                    Some((
                        1.0 - NEXT_FRET_FRAC,
                        buzz_clearance * action_mm * 2.0 * NEXT_FRET_FRAC,
                        0.5,
                    ))
                } else {
                    None
                };
                v.slap_left = v.slap_left.saturating_sub(1);
                if let Some((u, clear, bounce)) = collide {
                    collide_at(&mut v.modes, &v.weight, u, clear, bounce);
                }
                let mut tail_y = [0.0f32; MAX_TAPS];
                let mut tail_force = 0.0f32;
                if v.tail.left > 0 {
                    let t = &mut *v.tail;
                    let g = t.gain();
                    t.left -= 1;
                    t.modes.tick();
                    for (k, ty) in tail_y.iter_mut().enumerate().take(ntaps) {
                        *ty = g * t.modes.at(&t.phi[k]);
                    }
                    tail_force = g * t.modes.bridge_slope() * bridge_scale(t.f1, fs) * z_rel;
                }
                for (t, ty) in tail_y.iter().enumerate().take(ntaps) {
                    let y = v.modes.at(&v.tap_phi[t]);
                    out.set_tap(s, t, i, y + ty);
                }
                // Bridge force: string slope at the bridge times the wave travel per sample
                // (the waveguide's units). Guard against non-finite values so a blown-up string
                // cannot poison the shared bridge output for the other strings.
                let force = v.modes.bridge_slope() * bridge_scale(v.f1, fs) * z_rel + tail_force;
                let bf = force - v.preload.take();
                if bf.is_finite() {
                    out.add_bridge(i, bf);
                }
                energy_peak = energy_peak.max(v.modes.re[0].abs());
            }
            let v = &mut self.voices[s];
            v.level = v.modes.level();
            if !v.level.is_finite() || v.level.sqrt() > RESET_LIMIT_MM || !energy_peak.is_finite() {
                v.clear();
                v.resets += 1;
                for t in 0..ntaps {
                    for i in 0..frames {
                        out.set_tap(s, t, i, 0.0);
                    }
                }
                continue;
            }
            if v.active() {
                all_silent = false;
            }
        }
        if all_silent && frames > 0 {
            self.silent = true;
            for v in self.voices.iter_mut().take(n) {
                v.modes.clear();
            }
        }
    }

    fn is_silent(&self) -> bool {
        self.silent && !self.pending
    }
}

/// Where the string at `u` is more than `clear` below the fret, change its displacement there
/// by `2 bounce` times the overshoot (0.5: placed at the fret; 1: mirrored), with the
/// correction spread over the modes in inverse proportion to their stiffness. The potential
/// energy change is `(d / S)(2 y + d) <= 0` for `bounce` in 0..=1, so it never adds energy.
#[inline]
fn collide_at(m: &mut Modes, weight: &[f32; MAX_MODES], u: f32, clear: f32, bounce: f32) {
    let c = m.count;
    if c == 0 {
        return;
    }
    let mut phi = [0.0f32; MAX_MODES];
    shapes(u, c, &mut phi);
    let y = m.at(&phi);
    if y >= -clear {
        return;
    }
    let d = 2.0 * bounce.clamp(0.0, 1.0) * (-clear - y);
    let s: f32 = (0..c).map(|k| phi[k] * phi[k] / weight[k]).sum();
    if s <= 1e-12 {
        return;
    }
    let g = d / s;
    for k in 0..c {
        m.re[k] += g * phi[k] / weight[k];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank(file: &str) -> ModalBank {
        let inst = wingfret_instrument::parse(file).unwrap().def;
        let mut b = ModalBank::new();
        b.prepare(48_000.0, &Capacity::standard(256));
        b.set_instrument(&inst);
        b
    }

    fn test6() -> ModalBank {
        bank(include_str!("../../../instruments/test6.toml"))
    }

    #[test]
    fn shapes_match_sine() {
        let mut phi = [0.0; MAX_MODES];
        shapes(0.137, MAX_MODES, &mut phi);
        for (k, p) in phi.iter().enumerate() {
            let want = (PI as f64 * (k + 1) as f64 * 0.137).sin() as f32;
            assert!((p - want).abs() < 1e-4, "mode {k}: {p} vs {want}");
        }
    }

    #[test]
    fn pluck_shape_is_rebuilt_by_the_modes() {
        // At rest after a pluck, the mode sum is the triangle (apex at u0, 2.5 mm at velocity 1).
        let mut b = test6();
        let taps = Taps::single(0.1);
        let mut out = BankOutput::new(&Capacity::standard(256));
        b.process(&taps, &mut out, 1);
        let len = b.vibrating_length_m(5);
        b.excite(5, &Excitation::pick(0.25 * len, 1.0));
        let m = &b.voices[5].modes;
        let mut phi = [0.0; MAX_MODES];
        shapes(0.25, MAX_MODES, &mut phi);
        let apex = m.at(&phi);
        shapes(0.625, MAX_MODES, &mut phi);
        let mid = m.at(&phi);
        // The pick's release rounds the apex a little (more on this thick string).
        assert!((apex - 2.5).abs() < 0.15, "apex {apex}");
        assert!((mid - 2.5 * 0.5).abs() < 0.05, "half way to the nut {mid}");
    }

    #[test]
    fn silent_until_plucked_then_decays_to_silence() {
        let mut b = test6();
        let mut out = BankOutput::new(&Capacity::standard(256));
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
        let mut b = test6();
        let mut out = BankOutput::new(&Capacity::standard(256));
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

    #[test]
    fn energy_never_grows_with_collisions() {
        let mut b = bank(include_str!("../../../instruments/tawny.toml"));
        let mut out = BankOutput::new(&Capacity::standard(64));
        let taps = Taps::single(0.1);
        b.set_fret_buzz(1.0);
        b.set_stop(0, Stop::fret(3.0), Glide::INSTANT);
        b.excite(
            0,
            &Excitation { kind: crate::ExcitationKind::Thumb, ..Excitation::pick(0.09, 1.0) },
        );
        b.set_stop(1, Stop::fret(5.0), Glide::INSTANT);
        b.excite(1, &Excitation::pick(0.1, 1.0));
        b.process(&taps, &mut out, 64);
        let mut last = b.energy();
        assert!(last > 0.0);
        for _ in 0..400 {
            b.process(&taps, &mut out, 64);
            let e = b.energy();
            assert!(e <= last * (1.0 + 1e-4) + 1e-12, "energy grew: {last} -> {e}");
            last = e;
        }
    }

    #[test]
    fn touch_at_half_leaves_even_partials() {
        let mut b = test6();
        let mut out = BankOutput::new(&Capacity::standard(256));
        let taps = Taps::single(0.1);
        b.excite(0, &Excitation::pick(0.1, 0.8));
        b.touch(0, 0.5, 1.0, 60.0);
        for _ in 0..20 {
            b.process(&taps, &mut out, 256);
        }
        let m = &b.voices[0].modes;
        let amp = |k: usize| (m.re[k] * m.re[k] + m.im[k] * m.im[k]).sqrt();
        // At least 40 dB down: a real string keeps some (reference harmonics 41 to 55 dB), and a
        // firm touch reflects more than it absorbs.
        assert!(amp(0) < 1e-2 * amp(1), "partial 1 {} vs partial 2 {}", amp(0), amp(1));
        assert!(amp(2) < 1e-2 * amp(3));
    }

    #[test]
    fn inactive_modes_stay_zero_and_damping_ramp_advances_under_frequent_updates() {
        let mut b = test6();
        let mut out = BankOutput::new(&Capacity::standard(64));
        let taps = Taps::single(0.1);
        // Fret high so active mode count < MAX_MODES.
        b.set_stop(0, Stop::fret(15.0), Glide::INSTANT);
        b.excite(0, &Excitation::pick(0.1, 0.9));
        let c = b.mode_count(0);
        assert!(c < MAX_MODES);
        assert!(b.voices[0].modes.re[c..].iter().all(|&x| x == 0.0));
        assert!(b.voices[0].modes.im[c..].iter().all(|&x| x == 0.0));
        // Release while calling set_tension every 16 samples (< CHUNK): damping must still ramp.
        b.damp(0, &Damping { amount: 1.0 });
        for _ in 0..80 {
            b.set_tension(0, 1.001, Glide::INSTANT);
            b.process(&taps, &mut out, 16);
        }
        assert!(b.voices[0].damping_cur > 0.9, "damping stalled: {}", b.voices[0].damping_cur);
    }

    #[test]
    fn modes_stay_below_the_limit() {
        let mut b = bank(include_str!("../../../instruments/vesper.toml"));
        let mut out = BankOutput::new(&Capacity::standard(64));
        b.excite(0, &Excitation::pick(0.1, 0.5));
        b.process(&Taps::single(0.1), &mut out, 64);
        // Low B: stiffness spreads the upper modes, so 16 kHz comes before the mode limit.
        assert!(b.mode_count(0) > 100 && b.mode_count(0) <= MAX_MODES, "{}", b.mode_count(0));
        let mut b = test6();
        b.set_stop(5, Stop::fret(12.0), Glide::INSTANT);
        b.excite(5, &Excitation::pick(0.1, 0.5));
        b.process(&Taps::single(0.1), &mut out, 64);
        let f1 = b.target_hz(5);
        assert!(b.mode_count(5) as f32 * f1 <= MAX_MODE_HZ * 1.01, "{}", b.mode_count(5));
    }
}
