//! Coupled acoustic waveguide string bank (`AcousticBank`) implementing [`AcousticVoiceBank`].
//!
//! Reuses `wingfret_core::delay::DelayLine` (with an internal 7th-order central-interval Lagrange
//! read) and `wingfret_core::filters::{Dispersion, LossCoefs, LossFilter, design_dispersion}`
//! read-only per D13 until A0d extracts shared DSP leaves.

use crate::bridge::{MAX_PORT_CHANNELS, PassiveBridge};
use crate::radiation::flush_denormal_f32;
use std::f64::consts::PI;
use wingfret_acoustic_def::{
    AcousticDef, AcousticExcitation, AcousticExcitationKind, AcousticTermination,
    AcousticVoiceBank, BodyKnock, BridgePortOutput, DefinitionError, Glide, MAX_ACOUSTIC_FRET,
    MAX_MEMBERS, MemberDef,
};
use wingfret_core::delay::DelayLine;
use wingfret_core::filters::{
    Dispersion, DispersionDesign, LossCoefs, LossFilter, MAX_ALLPASS, design_dispersion,
};

/// Minimum supported acoustic sample rate (Hz), matching `docs/platform/validation.md`.
pub const MIN_SAMPLE_RATE_HZ: f32 = 44_100.0;
/// Maximum supported acoustic sample rate (Hz).
pub const MAX_SAMPLE_RATE_HZ: f32 = 192_000.0;

const DEFAULT_REFERENCE_HZ: f32 = 440.0;
/// Worst-case downward pitch margin (semitones) reserved in delay-line capacity.
const MAX_DIVE_SEMITONES: f64 = 24.0;
const DELAY_MARGIN: usize = 32;
const MIN_LOOP_SAMPLES: f32 = 6.0;
const CHUNK_SAMPLES: usize = 32;
const DAMP_RAMP_MS: f32 = 12.0;
const DECLICK_MS: f32 = 1.0;
/// Time constant (ms) of the per-sample leaky RMS envelope reported by `member_level()`.
pub const LEVEL_ENVELOPE_MS: f32 = 5.0;
const SILENCE_MS_VEL: f32 = 1.0e-12;
/// Squared-velocity threshold (`-180 dBFS`, 60 dB below `SILENCE_MS_VEL` and 36 dB below 24-bit
/// noise floor) for deterministic per-sample idle sleep after one full delay-line round-trip.
const SLEEP_MS_VEL: f32 = 1.0e-18;
/// Guard threshold (`-220 dBFS`, 16 orders above `f32::MIN_POSITIVE^2`) below which per-voice
/// denormal flushing activates, keeping the busy playing path branch-light while preventing any
/// quiet damped string from entering `f32` subnormals while other strings keep ringing.
const MS_VEL_DENORMAL_GUARD: f32 = 1.0e-22;
/// Floor (`-300 dB`, well above `f32::MIN_POSITIVE ≈ 1.18e-38`) for the squared-velocity envelope
/// so decaying envelopes settle cleanly to exact zero without entering `f32` subnormals.
const MS_VEL_DENORMAL_FLOOR: f32 = 1.0e-30;
const RESET_VEL_LIMIT_MPS: f32 = 80.0;
const MAX_DISPERSION_STAGES: usize = 4;
/// Bass strings (< 160 Hz nominal open pitch at A4 = 440 Hz, e.g. E2/A2/D3) span 20-36 partials
/// below the 3 kHz dispersion fit ceiling and need 8 allpass stages to avoid ~2x low-partial
/// stiffness overshoot; treble and ukulele strings keep 4 stages to keep nut fold delay compact.
const BASS_DISPERSION_STAGES: usize = 8;
const BASS_DISPERSION_MAX_OPEN_HZ: f64 = 160.0;
const DISPERSION_REDESIGN_SEMIS: f32 = 0.25;
/// Peak transverse velocity (m/s) for a full-strength pluck.
const PLUCK_PEAK_MPS: f32 = 0.9;
/// Delay-read slew cap (cells per sample) on a sounding string to prevent slide chirps.
const READ_SLEW_PER_SAMPLE: f32 = 0.25;

#[derive(Debug, Clone, PartialEq)]
pub enum BankError {
    InvalidSampleRate(f32),
    InvalidMaxBlock(usize),
    Definition(DefinitionError),
}

/// Exact energy and power diagnostics for A1 passivity tests and independent review readers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EnergySnapshot {
    /// Observable kinetic + potential wave energy in all active string and tail delay loops (J).
    pub string_wave_j: f64,
    /// Exact mechanical energy `sum 0.5*(m v^2 + k x^2)` in active body modes (J).
    pub body_modes_j: f64,
    /// Exact port work delivered from strings to bridge on the last sample (J).
    pub last_port_work_j: f64,
    /// Exact modal viscous dissipation on the last sample (J).
    pub last_dissipation_j: f64,
    /// Safety reset counters (bridge and members) for display snapshots and tests.
    pub bridge_resets: u32,
    pub member_resets: u32,
}

impl EnergySnapshot {
    pub fn total_observable_j(&self) -> f64 {
        self.string_wave_j + self.body_modes_j
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct SampleRamp {
    cur: f32,
    target: f32,
    step: f32,
    left: u32,
}

impl SampleRamp {
    fn new(v: f32) -> Self {
        Self { cur: v, target: v, step: 0.0, left: 0 }
    }

    fn set(&mut self, target: f32, samples: u32) {
        self.target = target;
        if samples == 0 {
            self.cur = target;
            self.step = 0.0;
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
        self.step = 0.0;
        self.left = 0;
    }
}

/// Coupled fading tail voice for a retaken member (max 1 per member).
#[derive(Debug, Clone)]
struct TailVoice {
    line: DelayLine,
    loss: LossFilter,
    n_line: f32,
    /// Snapshotted wave impedance (kg/s) of the retaken string so replacement bends/reference
    /// changes never alter the fading tail's impedance or energy.
    z_kg_per_s: f64,
    /// Total fade duration in samples (for smooth raised-cosine effective port coupling).
    fade_len: u32,
    /// Bounded declick ramp when an existing tail is replaced mid-fade.
    blend: f32,
    declick_left: u32,
    declick_len: u32,
    left: u32,
}

impl TailVoice {
    fn new(delay_len: usize) -> Self {
        Self {
            line: DelayLine::new(delay_len),
            loss: LossFilter::default(),
            n_line: MIN_LOOP_SAMPLES,
            z_kg_per_s: 0.0,
            fade_len: 1,
            blend: 0.0,
            declick_left: 0,
            declick_len: 1,
            left: 0,
        }
    }

    fn is_active(&self) -> bool {
        self.left > 0
    }

    /// Smooth raised-cosine port coupling envelope in `[0, 1]`, monotonically decreasing to `0`
    /// over `fade_len` samples so port removal and saddle force are continuous even when
    /// `fade_ms` is shorter than one round trip.
    #[inline]
    fn fade_gain(&self) -> f64 {
        if self.left == 0 {
            return 0.0;
        }
        let frac = f64::from(self.left) / f64::from(self.fade_len.max(1));
        0.5 * (1.0 - (PI * frac).cos())
    }

    #[inline]
    fn effective_z(&self) -> f64 {
        self.z_kg_per_s * self.fade_gain()
    }

    fn clear(&mut self) {
        self.line.clear();
        self.loss.reset();
        self.z_kg_per_s = 0.0;
        self.blend = 0.0;
        self.left = 0;
        self.declick_left = 0;
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct OnsetSlot {
    active: bool,
    f0: f64,
    n: u32,
}

#[derive(Debug, Clone)]
struct MemberVoice {
    def: MemberDef,
    line: DelayLine,
    loss: LossFilter,
    disp: Dispersion,
    disp_design: DispersionDesign,
    open_disp: (DispersionDesign, f32),
    /// Per-member dispersion stage cap fixed at `prepare()` from nominal A4 = 440 Hz open pitch
    /// so stage count never switches mid-note across capo, reference-pitch, fret, or bend moves.
    max_disp_stages: usize,
    disp_valid: bool,
    disp_semis: f32,
    coef_semis: f32,
    /// Course origin fret where `open_midi` and `scale_length_m` are defined.
    first_fret: f32,
    stop: SampleRamp,
    stop_stepped: bool,
    term: AcousticTermination,
    wave_speed_ratio: SampleRamp,
    damping_target: f32,
    damping_cur: f32,
    /// Per-voice sample countdown between chunked damping redesigns (`CHUNK_SAMPLES`), keeping
    /// damping ramps block-size invariant and letting `LossFilter::set_ramped` interpolate smoothly.
    damp_countdown: u32,
    palm_amount: f32,
    palm_pos_m: f32,
    palm_alpha: f32,
    touch_frac: f32,
    touch_alpha: f32,
    touch_left: u32,
    bridge_delay: f32,
    loss_delay: f32,
    fold_delay: f32,
    n_line: f32,
    fold: usize,
    loss_dirty: bool,
    bridge_dirty: bool,
    pitch_dirty: bool,
    /// Per-sample leaky mean-square transverse velocity (m/s)^2 (`LEVEL_ENVELOPE_MS` tau).
    ms_vel: f32,
    /// Single discarded-tail force correction slot, independent of `TailVoice`.
    retake_force: f32,
    retake_force_left: u32,
    retake_force_len: u32,
    /// Onset correction: armed by a pluck, then `f0` (N) is the new pluck's own
    /// first-sample saddle force and `n` counts samples since it (up to 2 independent slots).
    onset_arm: bool,
    onset_retake_eligible: bool,
    onset_slots: [OnsetSlot; 2],
    /// Counts only during active correction windows. Once the window ends the
    /// next onset has full weight regardless of any further elapsed time.
    onset_elapsed: u32,
    /// Open wave impedance `Z = mu * 2 * L * f` (kg/s) at current reference pitch.
    z_open_kg_per_s: f64,
    /// Optional unison course partner index (same course & identical `open_midi`) so bridge phase
    /// compensation uses summed in-phase course impedance `z_s + z_partner`.
    unison_partner: Option<usize>,
    tail: TailVoice,
}

impl MemberVoice {
    fn new(def: MemberDef, delay_len: usize, reference_hz: f32, fs_hz: f32) -> Self {
        let z_open = def.wave_impedance_kg_per_s(f64::from(reference_hz));
        let f_open = open_pitch_hz(&def, f64::from(reference_hz)) as f32;
        let f_open_nominal = open_pitch_hz(&def, f64::from(DEFAULT_REFERENCE_HZ));
        let max_disp_stages = if f_open_nominal < BASS_DISPERSION_MAX_OPEN_HZ {
            BASS_DISPERSION_STAGES
        } else {
            MAX_DISPERSION_STAGES
        }
        .min(MAX_ALLPASS);
        let n_init = (fs_hz / f_open.max(20.0)).max(MIN_LOOP_SAMPLES);
        Self {
            def,
            line: DelayLine::new(delay_len),
            loss: LossFilter::default(),
            disp: Dispersion::default(),
            disp_design: DispersionDesign::NONE,
            open_disp: (DispersionDesign::NONE, 0.0),
            max_disp_stages,
            disp_valid: false,
            disp_semis: 0.0,
            coef_semis: f32::NAN,
            first_fret: 0.0,
            stop: SampleRamp::new(0.0),
            stop_stepped: false,
            term: AcousticTermination::Open,
            wave_speed_ratio: SampleRamp::new(1.0),
            damping_target: 0.0,
            damping_cur: 0.0,
            damp_countdown: 0,
            palm_amount: 0.0,
            palm_pos_m: 0.015,
            palm_alpha: 1.0,
            touch_frac: 0.5,
            touch_alpha: 1.0,
            touch_left: 0,
            bridge_delay: 0.0,
            loss_delay: 0.0,
            fold_delay: 0.0,
            n_line: n_init,
            fold: fold_index(n_init),
            loss_dirty: true,
            bridge_dirty: true,
            pitch_dirty: true,
            ms_vel: 0.0,
            retake_force: 0.0,
            retake_force_left: 0,
            retake_force_len: 1,
            onset_arm: false,
            onset_retake_eligible: false,
            onset_slots: [OnsetSlot::default(); 2],
            onset_elapsed: u32::MAX,
            z_open_kg_per_s: z_open,
            unison_partner: None,
            tail: TailVoice::new(delay_len),
        }
    }

    #[inline]
    fn any_dirty(&self) -> bool {
        self.loss_dirty || self.bridge_dirty || self.pitch_dirty
    }

    #[inline]
    fn mark_all_dirty(&mut self) {
        self.loss_dirty = true;
        self.bridge_dirty = true;
        self.pitch_dirty = true;
    }

    /// Apply a passive point damper to the travelling velocity waves.
    fn damp_at(&mut self, fraction: f32, alpha: f32) {
        // The physical string includes both filters. Cell 1 is the last push.
        // Mirrored harmonic nodes select the same partials, so use the one
        // nearer the bridge to keep both taps outside the dispersion filter.
        let bridge = (self.loss_delay + self.bridge_delay).max(0.0);
        let half = 0.5 * (self.n_line + self.fold_delay + bridge);
        let d = fraction.min(1.0 - fraction) * half - 0.5 * bridge;
        let fold = self.fold as f32;
        let right = (1.0 + d).clamp(1.0, fold - 1.0);
        let left = (1.0 + self.n_line - d).clamp(fold, self.n_line.floor() - 1.0);
        let r = right as usize;
        let l = left as usize;
        let a = right - r as f32;
        let b = left - l as f32;

        // The return wave is stored negated. At a node the two stored
        // velocities are equal. Sample their difference and scatter it back
        // with the same weights. This is I - (1-alpha) w w^T, with ||w||²
        // at most 2, so the damper cannot increase the sum of squares.
        let outgoing = (1.0 - a) * self.line.get(r) + a * self.line.get(r + 1);
        let incoming = (1.0 - b) * self.line.get(l) + b * self.line.get(l + 1);
        let delta = (1.0 - alpha) * (outgoing - incoming);
        self.line.add(r, -(1.0 - a) * delta);
        self.line.add(r + 1, -a * delta);
        self.line.add(l, (1.0 - b) * delta);
        self.line.add(l + 1, b * delta);
        if self.ms_vel < MS_VEL_DENORMAL_GUARD {
            for idx in [r, r + 1, l, l + 1] {
                self.line.set(idx, flush_denormal_f32(self.line.get(idx)));
            }
        }
    }

    #[inline]
    fn vibrating_length_m(&self) -> f32 {
        let stop = self.stop_from_open();
        (self.def.scale_length_m as f32) * (-stop / 12.0).exp2()
    }

    #[inline]
    fn effective_stop(&self) -> f32 {
        if self.stop_stepped && self.stop.left > 0 { self.stop.cur.round() } else { self.stop.cur }
    }

    /// Semitones above this course's open origin (`first_fret`), subtracted once per `A0b`.
    #[inline]
    fn stop_from_open(&self) -> f32 {
        (self.effective_stop() - self.first_fret).max(0.0)
    }

    #[inline]
    fn current_z(&self) -> f64 {
        // Wave speed c scales by wave_speed_ratio; Z = mu * c scales linearly with wave speed.
        self.z_open_kg_per_s * f64::from(self.wave_speed_ratio.cur.clamp(0.125, 8.0))
    }

    #[inline]
    fn current_freq_hz(&self, reference_hz: f32) -> f64 {
        let f_open = open_pitch_hz(&self.def, f64::from(reference_hz));
        let stop = f64::from(self.stop_from_open());
        let inton = f64::from(self.def.intonation_cents) * 0.01 * stop.clamp(0.0, 1.0);
        let speed = f64::from(self.wave_speed_ratio.cur.clamp(0.125, 8.0));
        f_open * 2.0f64.powf((stop + inton) / 12.0) * speed
    }

    fn reset(&mut self) {
        self.line.clear();
        self.loss.reset();
        self.disp.reset();
        self.tail.clear();
        self.retake_force = 0.0;
        self.retake_force_left = 0;
        self.retake_force_len = 1;
        self.onset_arm = false;
        self.onset_retake_eligible = false;
        self.onset_slots = [OnsetSlot::default(); 2];
        self.onset_elapsed = u32::MAX;
        self.touch_left = 0;
        self.touch_alpha = 1.0;
        self.ms_vel = 0.0;
        self.stop.snap();
        self.wave_speed_ratio.snap();
        self.damping_cur = self.damping_target;
        self.damp_countdown = 0;
        self.mark_all_dirty();
    }

    fn wave_energy_j(&self, fs_hz: f64) -> f64 {
        let z = self.current_z();
        let active = (self.n_line.ceil() as usize).clamp(1, self.line.len());
        let mut sum = 0.0f64;
        for k in 1..=active {
            let v = f64::from(self.line.get(k));
            sum += v * v;
        }
        let mut e = z * sum / fs_hz;
        if self.tail.is_active() {
            let t_active = (self.tail.n_line.ceil() as usize).clamp(1, self.tail.line.len());
            let mut t_sum = 0.0f64;
            for k in 1..=t_active {
                let v = f64::from(self.tail.line.get(k));
                t_sum += v * v;
            }
            e += self.tail.effective_z() * t_sum / fs_hz;
        }
        e
    }
}

/// Coupled acoustic waveguide bank with a passive implicit-midpoint velocity bridge.
#[derive(Debug, Clone)]
pub struct AcousticBank {
    fs_hz: f32,
    max_block: usize,
    reference_hz: f32,
    env_alpha: f32,
    excitation_impedance_ref_kg_per_s: f64,
    excitation_length_exponent: f32,
    voices: Vec<MemberVoice>,
    bridge: PassiveBridge,
    max_loop: f32,
    member_resets: u32,
    /// Contract silence indicator (`-120 dBFS` / `1e-6 m/s` RMS); read-only for queries and never
    /// used to short-circuit `render_port`, preserving block-size invariance across decaying tails.
    silent: bool,
    /// Exact-zero idle fast-path latch; engaged per sample only after one full delay-line round
    /// trip of exact zeros across all voices and bridge modes.
    asleep: bool,
    quiet_samples: u32,
    sleep_threshold_samples: u32,
    pending: bool,
    /// Onset correction lengths in samples and the precomputed force envelope.
    onset_off: u32,
    onset_return: u32,
    onset_table: [f64; 241],
    onset_remaining: u32,
    retake_remaining: u32,
}

impl AcousticBank {
    /// Prepare a zero-sum force adjustment for a fresh pluck.
    fn prepare_onset(&mut self) {
        // 1.25 ms at the highest supported rate (192 kHz) spans 240 samples.
        let n = |ms: f32| ((ms * 0.001 * self.fs_hz).round() as u32).clamp(1, 240);
        self.onset_off = n(0.25);
        self.onset_return = n(1.25);
        let taken: f64 = (0..=self.onset_off).map(|k| onset_off_weight(k, self.onset_off)).sum();
        let weights = (0..=self.onset_return)
            .map(|k| onset_return_weight(k, self.onset_return))
            .sum::<f64>()
            .max(1e-12);
        let (off, ret) = (self.onset_off, self.onset_return);
        for n in 0..=off.max(ret) {
            let removed = if n <= off { onset_off_weight(n, off) } else { 0. };
            let returned =
                if n <= ret { onset_return_weight(n, ret) * taken / weights } else { 0. };
            self.onset_table[n as usize] = returned - removed;
        }
        self.onset_remaining = 0;
        for v in &mut self.voices {
            v.onset_arm = false;
            v.onset_slots = [OnsetSlot::default(); 2];
            v.onset_elapsed = u32::MAX;
        }
    }

    /// Inspect exact observable wave and modal energies (f64, Joules) for A1 passivity checks and
    /// independent review readers.
    pub fn energy_snapshot(&self) -> EnergySnapshot {
        let fs = f64::from(self.fs_hz);
        let string_wave_j = self.voices.iter().map(|v| v.wave_energy_j(fs)).sum();
        EnergySnapshot {
            string_wave_j,
            body_modes_j: self.bridge.body_energy_j(),
            last_port_work_j: self.bridge.last_port_work_j(),
            last_dissipation_j: self.bridge.last_dissipation_j(),
            bridge_resets: self.bridge.safety_resets(),
            member_resets: self.member_resets,
        }
    }

    /// Expose the largest isolated mode's peak relative admittance `max_k(|Y_k(f_k)| * Z_mean)`
    /// (distinct from the combined multi-mode response) for R1 sweep reporting.
    pub fn peak_relative_admittance(&self) -> f64 {
        if self.voices.is_empty() {
            return 0.0;
        }
        let z_mean =
            self.voices.iter().map(|v| v.z_open_kg_per_s).sum::<f64>() / self.voices.len() as f64;
        self.bridge.peak_relative_admittance(z_mean)
    }

    pub fn member_count(&self) -> usize {
        self.voices.len()
    }

    /// Refresh only the dirty coefficient groups for member `s` (`loss_dirty`, `bridge_dirty`,
    /// `pitch_dirty`). Damping-only changes on solo/octave strings skip bridge phase delay,
    /// dispersion redesign, and fold delay completely; unison partners still refresh their
    /// bridge phase delay via `bridge_dirty` whenever a partner's damping changes.
    fn sync_voice_coefs(&mut self, s: usize) {
        let (loss_dirty, bridge_dirty, pitch_dirty) = {
            let v = &self.voices[s];
            (v.loss_dirty, v.bridge_dirty, v.pitch_dirty)
        };
        if !(loss_dirty || bridge_dirty || pitch_dirty) {
            return;
        }

        let fs = f64::from(self.fs_hz);
        let f1 = self.voices[s].current_freq_hz(self.reference_hz).clamp(20.0, 0.42 * fs);
        let w1 = 2.0 * PI * f1 / fs;
        let ramp_samples =
            if self.voices[s].ms_vel >= SILENCE_MS_VEL { CHUNK_SAMPLES as u32 } else { 0 };

        if loss_dirty {
            let v = &mut self.voices[s];
            // Combine intrinsic decay with finger-termination loss and idempotent damping state.
            let mut t60_low = f64::from(v.def.t60_low_s);
            let mut t60_high = f64::from(v.def.t60_high_s);
            if v.term == AcousticTermination::Finger {
                t60_low *= 0.65;
                t60_high *= 0.35;
            }
            let d = f64::from(v.damping_cur.clamp(0.0, 1.0));
            if d > 0.0 {
                let damp_t60 = 0.045 + (1.0 - d) * 0.45;
                let inv_extra = d / damp_t60;
                t60_low = 1.0 / (1.0 / t60_low + inv_extra);
                t60_high = 1.0 / (1.0 / t60_high + inv_extra * 1.4);
            }
            // Pitch- and position-normalized passive palm mute: broadband/low-band loop loss
            // gives consistent fundamental decay across the neck without reflecting the wave or
            // pulling pitch sharp, while a light absorptive point damper adds HF warmth.
            let mut loss_corner_hz = f64::from(v.def.loss_corner_hz);
            let p = f64::from(v.palm_amount.clamp(0.0, 1.0));
            if p > 0.0 {
                let pos_scale = (f64::from(v.palm_pos_m) / 0.015).clamp(0.25, 3.0).sqrt();
                let inv_palm_low = (p * p * pos_scale) / 0.20;
                t60_low = 1.0 / (1.0 / t60_low + inv_palm_low);
                t60_high = 1.0 / (1.0 / t60_high + inv_palm_low * 3.5);
                // Keep the HF shelf above the fundamental on high frets so all notes share the
                // same fundamental palm-mute decay while upper partials roll off warmly.
                loss_corner_hz += p * (2.5 * f1 - loss_corner_hz).max(0.0);

                let u = (f64::from(v.palm_pos_m) / f64::from(v.vibrating_length_m().max(0.02)))
                    .clamp(0.01, 0.45);
                let sin2 = (PI * u).sin().powi(2);
                let ref_rate = 82.4 * (PI * (0.015 / 0.648)).sin().powi(2);
                let rate_ratio = (f1 * sin2 / ref_rate).max(0.25);
                let r_rel = (0.12 * p * p / rate_ratio).min(0.12);
                v.palm_alpha = (1.0 / (1.0 + 0.5 * r_rel)) as f32;
            } else {
                v.palm_alpha = 1.0;
            }
            let loss_coefs = LossCoefs::design(
                t60_low.max(0.02),
                t60_high.min(t60_low).max(0.01),
                loss_corner_hz.min(0.45 * fs),
                f1,
                fs,
            );
            v.loss.set_ramped(loss_coefs, ramp_samples);
            v.loss_delay = loss_coefs.phase_delay(w1) as f32;
            v.loss_dirty = false;
        }

        if bridge_dirty {
            // Bridge reflection phase delay at f1: single-string loading `z_s` for solo/octave
            // courses, or summed course impedance `z_s + z_partner * (1 - partner_damping)` for
            // unison pairs (e.g. steel12 B3/E4) that drive the bridge in phase when undamped.
            let partner_z = self.voices[s].unison_partner.map_or(0.0, |p| {
                let pv = &self.voices[p];
                pv.current_z() * f64::from(1.0 - pv.damping_cur.clamp(0.0, 1.0))
            });
            let v = &mut self.voices[s];
            let z_load = v.current_z() + partner_z;
            v.bridge_delay = self.bridge.phase_delay_samples(z_load, z_load, w1) as f32;
            v.bridge_dirty = false;
        }

        if pitch_dirty {
            let v = &mut self.voices[s];
            let semis = 12.0 * (f1 / open_pitch_hz(&v.def, f64::from(self.reference_hz))).log2();
            // Stiffness dispersion redesign only when pitch shifts meaningfully.
            let b_eff =
                f64::from(v.def.inharmonicity) * 2.0f64.powf(f64::from(v.stop_from_open()) / 6.0);
            if !v.disp_valid || (semis as f32 - v.disp_semis).abs() >= DISPERSION_REDESIGN_SEMIS {
                let n_total = fs / f1;
                let design = design_dispersion(b_eff, f1, fs, v.max_disp_stages, n_total);
                v.disp.set(design.a, design.stages, ramp_samples);
                v.disp_design = design;
                v.disp_semis = semis as f32;
                v.disp_valid = true;
            }
            v.fold_delay = v.disp_design.phase_delay(w1) as f32;
            v.coef_semis = semis as f32;
            v.pitch_dirty = false;
        }
    }

    #[inline]
    fn target_loop_samples(&self, s: usize) -> f32 {
        let v = &self.voices[s];
        let f1 = v.current_freq_hz(self.reference_hz) as f32;
        let total = self.fs_hz / f1.max(20.0);
        (total - v.loss_delay - v.bridge_delay - v.fold_delay)
            .clamp(MIN_LOOP_SAMPLES, self.max_loop)
    }
}

impl AcousticVoiceBank for AcousticBank {
    type Error = BankError;

    fn prepare(def: &AcousticDef, rate_hz: f32, max_block: usize) -> Result<Self, Self::Error> {
        if !rate_hz.is_finite() || !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate_hz) {
            return Err(BankError::InvalidSampleRate(rate_hz));
        }
        if max_block == 0 {
            return Err(BankError::InvalidMaxBlock(max_block));
        }
        def.validate(f64::from(DEFAULT_REFERENCE_HZ)).map_err(BankError::Definition)?;

        // Worst-case delay length across all members at lowest reference (415 Hz) and max dive.
        let min_f = def
            .members
            .iter()
            .map(|m| open_pitch_hz(m, 415.0) * 2.0f64.powf(-MAX_DIVE_SEMITONES / 12.0))
            .fold(f64::MAX, f64::min)
            .max(10.0);
        let longest = (f64::from(rate_hz) / min_f).ceil() as usize + DELAY_MARGIN;
        let delay_len = longest.next_power_of_two().max(64);
        // Reserve 6 cells so 7th-order Lagrange reads (up to `k + 4`) and initial pluck fills
        // (`last + 4`) stay strictly below `delay_len - 1` without wrapping to slot `0`.
        let max_loop = (delay_len - 6) as f32;

        let mut voices: Vec<MemberVoice> = def
            .members
            .iter()
            .copied()
            .map(|m| MemberVoice::new(m, delay_len, DEFAULT_REFERENCE_HZ, rate_hz))
            .collect();
        // Apply per-course `first_fret` origin and identify unison course pairs (same course and
        // same open MIDI pitch) for bridge phase compensation when both strings drive in phase.
        for c in &def.courses {
            let origin = f32::from(c.first_fret);
            for &m_idx in &c.members[..usize::from(c.count).min(c.members.len())] {
                let idx = usize::from(m_idx);
                if let Some(v) = voices.get_mut(idx) {
                    v.first_fret = origin;
                    v.stop = SampleRamp::new(origin);
                }
            }
            if c.count == 2 {
                let a = c.members[0] as usize;
                let b = c.members[1] as usize;
                if a < voices.len()
                    && b < voices.len()
                    && a != b
                    && voices[a].def.open_midi == voices[b].def.open_midi
                {
                    voices[a].unison_partner = Some(b);
                    voices[b].unison_partner = Some(a);
                }
            }
        }
        let bridge = PassiveBridge::new(&def.modes, f64::from(rate_hz));
        let env_alpha = (-1.0 / (LEVEL_ENVELOPE_MS * 0.001 * rate_hz)).exp();
        let sleep_threshold_samples =
            (max_loop.ceil() as u32).saturating_add(DELAY_MARGIN as u32 + 16);

        let mut bank = Self {
            fs_hz: rate_hz,
            max_block,
            reference_hz: DEFAULT_REFERENCE_HZ,
            env_alpha,
            excitation_impedance_ref_kg_per_s: def.excitation_impedance_ref_kg_per_s,
            excitation_length_exponent: def.excitation_length_exponent,
            voices,
            bridge,
            max_loop,
            member_resets: 0,
            silent: true,
            asleep: true,
            quiet_samples: sleep_threshold_samples,
            sleep_threshold_samples,
            pending: false,
            onset_off: 0,
            onset_return: 0,
            onset_table: [0.; 241],
            onset_remaining: 0,
            retake_remaining: 0,
        };
        bank.prepare_onset();
        for s in 0..bank.voices.len() {
            bank.sync_voice_coefs(s);
            let n = bank.target_loop_samples(s);
            let voice = &mut bank.voices[s];
            voice.open_disp = (voice.disp_design, voice.disp_semis);
            bank.voices[s].n_line = n;
            bank.voices[s].fold = fold_index(n);
        }
        Ok(bank)
    }

    fn set_reference_hz(&mut self, a4_hz: f32) {
        if !a4_hz.is_finite() {
            return;
        }
        let clamped = a4_hz.clamp(415.0, 466.0);
        if (clamped - self.reference_hz).abs() < 1e-6 {
            return;
        }
        self.reference_hz = clamped;
        for v in &mut self.voices {
            v.z_open_kg_per_s = v.def.wave_impedance_kg_per_s(f64::from(clamped));
            v.mark_all_dirty();
        }
    }

    fn set_stop(&mut self, member: u8, stop_frets: f32, term: AcousticTermination, glide: Glide) {
        let s = member as usize;
        let Some(v) = self.voices.get_mut(s) else { return };
        if !stop_frets.is_finite() {
            return;
        }
        let max_fret = f32::from(MAX_ACOUSTIC_FRET);
        v.stop.set(stop_frets.clamp(v.first_fret.min(max_fret), max_fret), glide.samples);
        v.stop_stepped = glide.stepped;
        v.term = term;
        v.mark_all_dirty();
    }

    fn member_level(&self, member: u8) -> f32 {
        let Some(v) = self.voices.get(member as usize) else { return 0.0 };
        if self.silent || v.ms_vel < SILENCE_MS_VEL { 0.0 } else { v.ms_vel.sqrt() }
    }

    fn vibrating_length_m(&self, member: u8) -> f32 {
        self.voices.get(member as usize).map_or(0.0, MemberVoice::vibrating_length_m)
    }

    fn set_wave_speed_ratio(&mut self, member: u8, ratio: f32, glide: Glide) {
        let Some(v) = self.voices.get_mut(member as usize) else { return };
        if !ratio.is_finite() {
            return;
        }
        v.wave_speed_ratio.set(ratio.clamp(0.25, 4.0), glide.samples);
        v.mark_all_dirty();
    }

    fn excite(&mut self, member: u8, e: &AcousticExcitation) {
        let s = member as usize;
        if s >= self.voices.len() {
            return;
        }
        let strength = if e.strength.is_finite() { e.strength.clamp(0.0, 1.0) } else { 0.0 };
        if strength <= 0.0 {
            return;
        }

        // Apply latest stop/ratio/coefs before shaping the wave on the string.
        self.sync_voice_coefs(s);
        let target_n = self.target_loop_samples(s);
        let fs = self.fs_hz;
        let v = &mut self.voices[s];
        if v.ms_vel < SILENCE_MS_VEL {
            v.n_line = target_n;
            v.fold = fold_index(target_n);
            v.disp.finish_ramp();
        }
        let vib_len_m = v.vibrating_length_m().max(0.02);
        let pos_m = if e.position_m.is_finite() {
            v.def.pluck_position_m(e.position_m, vib_len_m)
        } else {
            v.def.pluck_position_m(0.12, vib_len_m)
        };
        let u0 = (pos_m / vib_len_m).clamp(0.02, 0.90);
        let n_line = v.n_line.clamp(MIN_LOOP_SAMPLES, self.max_loop);
        let last = n_line.ceil() as usize;
        let fill_end = (last + 4).min(v.line.len().saturating_sub(1));

        // The delay line omits the time spent in the bridge and nut filters.
        // Centre each at its physical endpoint, as in the electric waveguide.
        // Otherwise stiff strings shorten the apparent bridge-to-pick distance.
        let offset = 0.5 * (v.loss_delay + v.bridge_delay).max(0.0);
        let period = n_line + 2.0 * offset + v.fold_delay;
        let length = 0.5 * period;
        let inv_len = 1.0 / length.max(1.0);

        let contact_ms = AcousticExcitation::bounded_contact_ms(e.contact_ms);
        let (tau_slow_ms, crisp, amp_scale, is_strike) = match e.kind {
            AcousticExcitationKind::Pick { stiffness } => {
                let st = if stiffness.is_finite() { stiffness.clamp(0.0, 1.0) } else { 0.5 };
                let tau_s = 0.08 + (1.0 - st) * 0.14 + 0.03 * contact_ms;
                let cr = (0.08 + 0.36 * st) / (1.0 + 0.25 * contact_ms);
                (tau_s, cr, 1.0, false)
            }
            AcousticExcitationKind::Nail => {
                (0.10 + 0.03 * contact_ms, 0.24 / (1.0 + 0.25 * contact_ms), 0.95, false)
            }
            AcousticExcitationKind::Finger => {
                (0.24 + 0.04 * contact_ms, 0.03 / (1.0 + 0.25 * contact_ms), 0.85, false)
            }
            AcousticExcitationKind::Thumb => (0.38 + 0.06 * contact_ms, 0.01, 0.90, false),
            AcousticExcitationKind::Hammer => (0.045, 0.0, 0.25, true),
            AcousticExcitationKind::StringTap => (0.035, 0.0, 0.35, true),
            AcousticExcitationKind::Dead => (0.24 + 0.04 * contact_ms, 0.05, 0.45, false),
        };
        // Convert physical release time constants (ms) to normalized string coordinates using the
        // full physical half-period (including bridge/nut filter delays) so excitation corner
        // frequencies stay pitch- and sample-rate-invariant and contact_ms remains active across
        // all strings and frets.
        let min_w = (0.5 * inv_len).min(0.25);
        let (w_slow, w_fast) = if is_strike {
            let slip = (0.035 * contact_ms * 0.001 * fs * inv_len).clamp(0.0, 0.35);
            ((tau_slow_ms + slip).clamp(0.01, 0.35), min_w)
        } else {
            let tau_fast_ms = 0.022 + 0.010 * contact_ms;
            let ws = (tau_slow_ms * 0.001 * fs * inv_len).clamp(min_w, 0.45);
            let wf = (tau_fast_ms * 0.001 * fs * inv_len).clamp(min_w, ws.max(min_w));
            (ws, wf)
        };
        let sign = if e.upstroke { -1.0 } else { 1.0 };
        let z_scale = if self.excitation_impedance_ref_kg_per_s > 0.0 {
            (self.excitation_impedance_ref_kg_per_s / v.z_open_kg_per_s.max(1e-4)).sqrt() as f32
        } else {
            1.0
        };
        let geom = if self.excitation_length_exponent > 0.0 {
            let ratio = (vib_len_m / (v.def.scale_length_m as f32).max(0.05)).clamp(0.1, 1.0);
            if self.excitation_length_exponent == 0.5 {
                ratio.sqrt()
            } else {
                ratio.powf(self.excitation_length_exponent)
            }
        } else {
            1.0
        };
        let peak = sign * PLUCK_PEAK_MPS * strength * amp_scale * z_scale * geom;

        let count = period.ceil() as usize;
        let preroll = |d: f32| ((4.0 * d + 64.0).min(period) as usize).min(4096);
        let mut disp = v.disp.zeroed();
        let mut loss = v.loss.zeroed();

        if is_strike {
            let profile = |z: f32| {
                let z = if z >= period { z.rem_euclid(period) } else { z };
                let right = z <= length;
                let u = if right { z } else { period - z };
                strike_profile(u * inv_len, u0, w_slow, right)
            };
            let mean = (0..count).map(|k| profile(k as f32 * (period / count as f32))).sum::<f32>()
                / count as f32;
            let wave = |z| peak * (profile(z) - mean);
            for cell in 1..=fill_end {
                let z =
                    (cell - 1) as f32 + offset + if cell >= v.fold { v.fold_delay } else { 0.0 };
                v.line.add(cell, wave(z));
            }
            for i in (1..=preroll(v.fold_delay)).rev() {
                disp.process(wave(v.fold as f32 - 2.0 + offset + i as f32));
            }
            for i in (1..=preroll(v.loss_delay)).rev() {
                loss.process(wave(period - offset - 1.0 + i as f32));
            }
        } else {
            let k_slow = PeriodicLaplaceKernel::new(u0, w_slow);
            let k_fast = PeriodicLaplaceKernel::new(u0, w_fast);
            let w_s = 1.0 - crisp;
            let w_f = crisp;

            // Remove DC over the whole period, including the stretches in the filters, in O(1).
            let dz = period / count as f32;
            let du = dz * inv_len;
            let n_r = ((length / dz).floor() as usize + 1).min(count);
            let n_l = count - n_r;
            let u_l_start = (period - n_r as f32 * dz) * inv_len;
            let sum_s = k_slow.sum_segment(0.0, du, n_r) + k_slow.sum_segment(u_l_start, -du, n_l);
            let sum_f = k_fast.sum_segment(0.0, du, n_r) + k_fast.sum_segment(u_l_start, -du, n_l);
            let mean = (w_s * sum_s + w_f * sum_f) / count as f32;
            let mean_shift = -peak * mean;

            let wave = |z: f32| {
                let z = if z >= period { z.rem_euclid(period) } else { z };
                let u = (if z <= length { z } else { period - z }) * inv_len;
                peak * (w_s * k_slow.eval(u) + w_f * k_fast.eval(u) - mean)
            };

            // Cell 1 is the last sample pushed. Include the extra 7th-order interpolation taps
            // (up to `k + 4`) so the first frames read a continuous periodic wave.
            // Split at v.fold into two uniform-z spans and fill with zero per-cell exp().
            let fold = v.fold.min(fill_end + 1);
            let pre_len = fold.saturating_sub(1);
            if pre_len > 0 {
                add_pluck_z_span(
                    &mut v.line,
                    1,
                    pre_len,
                    offset,
                    period,
                    length,
                    inv_len,
                    &k_slow,
                    &k_fast,
                    peak * w_s,
                    peak * w_f,
                    mean_shift,
                );
            }
            if fold <= fill_end {
                let post_len = fill_end + 1 - fold;
                let z_start = (fold - 1) as f32 + offset + v.fold_delay;
                add_pluck_z_span(
                    &mut v.line,
                    fold,
                    post_len,
                    z_start,
                    period,
                    length,
                    inv_len,
                    &k_slow,
                    &k_fast,
                    peak * w_s,
                    peak * w_f,
                    mean_shift,
                );
            }

            // Seed the two filters from the same travelling wave. Add only the
            // new excitation, preserving the existing state on a ringing string.
            // The fold reads after the next push, the loss filter before it.
            for i in (1..=preroll(v.fold_delay)).rev() {
                disp.process(wave(v.fold as f32 - 2.0 + offset + i as f32));
            }
            for i in (1..=preroll(v.loss_delay)).rev() {
                loss.process(wave(period - offset - 1.0 + i as f32));
            }
        }
        v.disp.add_state(&disp);
        v.loss.add_state(&loss);

        // If a harmonic touch was armed prior to excite, apply one immediate pass of its node
        // filter so non-harmonic modes start attenuated cleanly.
        if v.touch_left > 0 && v.touch_alpha < 1.0 {
            v.damp_at(v.touch_frac, v.touch_alpha);
        }

        if matches!(e.kind, AcousticExcitationKind::Dead) {
            v.damping_target = v.damping_target.max(0.95);
            v.damp_countdown = 0;
            v.loss_dirty = true;
        }

        let eligible = std::mem::take(&mut v.onset_retake_eligible);
        v.onset_arm = !is_strike && eligible;
        if v.onset_arm {
            // Even a pluck skipped for lack of a free slot restarts the elapsed clock.
            self.onset_remaining = self.onset_off.max(self.onset_return) + 1;
        }

        self.silent = false;
        self.asleep = false;
        self.quiet_samples = 0;
        self.pending = true;
    }

    fn retake(&mut self, member: u8, fade_ms: f32) {
        let Some(v) = self.voices.get_mut(member as usize) else { return };
        // a pluck that is retaken before it was rendered never reaches the saddle
        // from the main line, so its pending arm goes. A correction already running is left
        // to finish.
        v.onset_arm = false;
        v.onset_retake_eligible = true;
        v.touch_left = 0;
        v.touch_alpha = 1.0;
        let fade_samples = if fade_ms.is_finite() && fade_ms > 0.0 {
            ((fade_ms * 0.001 * self.fs_hz).round() as u32).max(1)
        } else {
            0
        };
        if v.ms_vel < SILENCE_MS_VEL || fade_samples == 0 {
            v.line.clear();
            v.loss.reset();
            v.disp.reset();
            v.ms_vel = 0.0;
            return;
        }

        let overwriting = v.tail.is_active();
        let d = ((DECLICK_MS * 0.001 * self.fs_hz).round() as u32).max(1);
        let mut blend = 0.0f32;
        let mut old_force = 0.0f32;
        if overwriting {
            let t = &mut v.tail;
            let gap = t.fade_len.saturating_sub(t.left);
            let x = (gap as f32 / d as f32 - 1.0).clamp(0.0, 1.0);
            blend = x * x * (3.0 - 2.0 * x);
            if blend > 0.0 {
                // Advance the discarded tail filter once before replacing its state.
                let tx = read_lagrange7(&t.line, t.n_line);
                old_force = blend * (-2.0 * t.effective_z() as f32 * t.loss.process(tx));
            }
        }
        let snap_z = v.current_z();
        std::mem::swap(&mut v.line, &mut v.tail.line);
        v.tail.loss = v.loss;
        v.tail.n_line = v.n_line.clamp(MIN_LOOP_SAMPLES, self.max_loop);
        v.tail.z_kg_per_s = snap_z;
        v.tail.fade_len = fade_samples;
        v.tail.left = fade_samples;
        if overwriting {
            v.tail.declick_len = d;
            v.tail.declick_left = d;
            v.tail.blend = blend;
            if blend > 0.0 {
                // A positive blend requires more than d rendered frames since the tail
                // was installed. Any previous correction lasts at most d frames, so this
                // slot is free even if an intervening replacement restarted the tail fade.
                v.retake_force = old_force;
                let force_len = d.min(fade_samples);
                v.retake_force_len = force_len;
                v.retake_force_left = force_len;
                self.retake_remaining = self.retake_remaining.max(force_len);
            }
        } else {
            v.tail.declick_left = 0;
            v.tail.blend = 0.0;
        }

        v.line.clear();
        v.loss.reset();
        v.disp.reset();
        v.ms_vel = 0.0;
        self.silent = false;
        self.asleep = false;
        self.quiet_samples = 0;
        self.pending = true;
    }

    fn set_damping(&mut self, member: u8, amount: f32) {
        let Some(v) = self.voices.get_mut(member as usize) else { return };
        if !amount.is_finite() {
            return;
        }
        let clamped = amount.clamp(0.0, 1.0);
        let target_changed = (clamped - v.damping_target).abs() > 1e-5;
        let silent_snap = v.ms_vel < SILENCE_MS_VEL && (clamped - v.damping_cur).abs() > 1e-5;
        let partner = if target_changed || silent_snap {
            let reversing = (v.damping_target - v.damping_cur) * (clamped - v.damping_cur) < 0.0;
            v.damping_target = clamped;
            if v.ms_vel < SILENCE_MS_VEL {
                v.damping_cur = clamped;
                v.damp_countdown = 0;
                v.loss_dirty = true;
                v.unison_partner
            } else {
                if reversing {
                    v.damp_countdown = 0;
                }
                None
            }
        } else {
            None
        };
        if let Some(p) = partner
            && let Some(pv) = self.voices.get_mut(p)
        {
            pv.bridge_dirty = true;
        }
    }

    fn set_palm_mute(&mut self, member: u8, amount: f32, position_m: f32) {
        let Some(v) = self.voices.get_mut(member as usize) else { return };
        if !amount.is_finite() || !position_m.is_finite() {
            return;
        }
        let amt = amount.clamp(0.0, 1.0);
        let pos = position_m.clamp(0.003, 0.12);
        if amt != v.palm_amount || pos != v.palm_pos_m {
            v.palm_amount = amt;
            v.palm_pos_m = pos;
            v.loss_dirty = true;
        }
    }

    fn touch_harmonic(&mut self, member: u8, node_frac: f32, amount: f32, hold_ms: f32) {
        let Some(v) = self.voices.get_mut(member as usize) else { return };
        if !node_frac.is_finite() || !amount.is_finite() || !hold_ms.is_finite() {
            return;
        }
        let amt = amount.clamp(0.0, 1.0);
        v.touch_frac = node_frac.clamp(0.04, 0.96);
        let r_rel = 16.0 * amt;
        v.touch_alpha = 1.0 / (1.0 + 0.5 * r_rel);
        v.touch_left = if amt > 0.0 && hold_ms > 0.0 {
            ((hold_ms * 0.001 * self.fs_hz).round() as u32).max(1)
        } else {
            0
        };
    }

    fn body_knock(&mut self, knock: &BodyKnock) {
        if !knock.strength.is_finite() || knock.strength <= 0.0 {
            return;
        }
        let z_total: f64 = self.voices.iter().map(|v| v.z_open_kg_per_s).sum();
        self.bridge.inject_knock_scaled(knock, z_total);
        self.silent = false;
        self.asleep = false;
        self.quiet_samples = 0;
        self.pending = true;
    }

    fn render_port(&mut self, out: &mut [BridgePortOutput]) {
        let frames = out.len();
        debug_assert!(frames > 0 && frames <= self.max_block);
        if frames == 0 {
            return;
        }
        for v in &mut self.voices {
            v.onset_retake_eligible = false;
        }

        let any_pending_state = self.voices.iter().any(|v| {
            v.stop.left > 0
                || v.wave_speed_ratio.left > 0
                || (v.damping_target - v.damping_cur).abs() > 1e-6
                || v.touch_left > 0
        });
        if self.asleep && !self.pending && !any_pending_state {
            for s in 0..self.voices.len() {
                if self.voices[s].any_dirty() {
                    self.sync_voice_coefs(s);
                }
                let target_n = self.target_loop_samples(s).clamp(MIN_LOOP_SAMPLES, self.max_loop);
                let v = &mut self.voices[s];
                v.n_line = target_n;
                v.fold = fold_index(target_n);
            }
            out.fill(BridgePortOutput {
                saddle_force_n: 0.0,
                active_modes: self.bridge.mode_count() as u8,
                mode_velocities_mps: [0.0; 6],
            });
            self.silent = true;
            return;
        }
        self.pending = false;

        let n_members = self.voices.len().min(MAX_MEMBERS);
        let damp_step = CHUNK_SAMPLES as f32 / (DAMP_RAMP_MS * 0.001 * self.fs_hz).max(1.0);
        let env_alpha = self.env_alpha;
        let env_one_minus = 1.0 - env_alpha;

        let mut z_ports = [0.0f64; MAX_PORT_CHANNELS];
        let mut v_in = [0.0f64; MAX_PORT_CHANNELS];
        let mut v_out = [0.0f64; MAX_PORT_CHANNELS];
        let mut tail_port = [None::<usize>; MAX_MEMBERS];

        for frame_idx in 0..frames {
            // Step damping on a per-voice CHUNK_SAMPLES cadence (block-size invariant) and
            // refresh only dirty coefficient groups so `LossFilter::set_ramped` interpolates
            // smoothly without redesigning every sample.
            let mut any_dirty = false;
            for s in 0..n_members {
                let partner = {
                    let v = &mut self.voices[s];
                    let diff = v.damping_target - v.damping_cur;
                    if diff.abs() > 1e-6 {
                        if v.damp_countdown == 0 {
                            if v.ms_vel < SILENCE_MS_VEL || diff.abs() <= damp_step {
                                v.damping_cur = v.damping_target;
                            } else {
                                v.damping_cur += damp_step.copysign(diff);
                                v.damp_countdown = (CHUNK_SAMPLES as u32).saturating_sub(1);
                            }
                            v.loss_dirty = true;
                            v.unison_partner
                        } else {
                            v.damp_countdown -= 1;
                            None
                        }
                    } else {
                        v.damp_countdown = 0;
                        None
                    }
                };
                if let Some(p) = partner
                    && let Some(pv) = self.voices.get_mut(p)
                {
                    pv.bridge_dirty = true;
                    any_dirty = true;
                }
                any_dirty |= self.voices[s].any_dirty();
            }
            if any_dirty {
                for s in 0..n_members {
                    if self.voices[s].any_dirty() {
                        self.sync_voice_coefs(s);
                    }
                }
            }

            let mut max_ms_vel = 0.0f32;
            let mut any_tail_or_touch = 0u32;
            let mut active_ports = n_members;
            for s in 0..n_members {
                let target_n = {
                    let v = &mut self.voices[s];
                    v.stop.next();
                    v.wave_speed_ratio.next();
                    self.target_loop_samples(s)
                };
                let v = &mut self.voices[s];
                let sounding = v.ms_vel >= SILENCE_MS_VEL;
                let n_line = if sounding {
                    v.n_line
                        + (target_n - v.n_line).clamp(-READ_SLEW_PER_SAMPLE, READ_SLEW_PER_SAMPLE)
                } else {
                    target_n
                };
                v.n_line = n_line.clamp(MIN_LOOP_SAMPLES, self.max_loop);

                let mut x = read_lagrange7(&v.line, v.n_line);
                if !x.is_finite() || x.abs() > RESET_VEL_LIMIT_MPS {
                    v.reset();
                    self.member_resets = self.member_resets.saturating_add(1);
                    x = 0.0;
                }
                v.ms_vel = env_alpha * v.ms_vel + env_one_minus * (x * x);
                let mut y = v.loss.process(x);
                if v.ms_vel < MS_VEL_DENORMAL_GUARD {
                    if v.ms_vel < MS_VEL_DENORMAL_FLOOR {
                        v.ms_vel = 0.0;
                    }
                    y = flush_denormal_f32(y);
                }
                max_ms_vel = max_ms_vel.max(v.ms_vel);
                any_tail_or_touch |= v.tail.left
                    | v.touch_left
                    | v.retake_force_left
                    | u32::from(v.onset_arm || v.onset_slots[0].active || v.onset_slots[1].active);

                let z_s = v.current_z();
                z_ports[s] = z_s;
                // Second half of the unfolded loop stores negated left-going wave -> incoming = -y.
                v_in[s] = if y.is_finite() { -f64::from(y) } else { 0.0 };

                if v.tail.is_active() {
                    let t = &mut v.tail;
                    let tx = read_lagrange7(&t.line, t.n_line);
                    let mut ty = flush_denormal_f32(t.loss.process(tx));
                    if t.declick_left > 0 {
                        let k = 1.0 - (t.declick_left as f32 / t.declick_len as f32);
                        let gain = k + (1.0 - k) * t.blend;
                        ty *= gain;
                        t.declick_left -= 1;
                    }
                    let port_idx = active_ports;
                    active_ports += 1;
                    z_ports[port_idx] = t.effective_z();
                    v_in[port_idx] = if ty.is_finite() { -f64::from(ty) } else { 0.0 };
                    tail_port[s] = Some(port_idx);
                } else {
                    tail_port[s] = None;
                }
            }

            let (port, recovered) =
                self.bridge.scatter_with_status(active_ports, &z_ports, &v_in, &mut v_out);
            out[frame_idx] = port;
            if recovered {
                self.retake_remaining = 0;
                self.onset_remaining = 0;
                // A failed bridge frame is silent. Discard pending feed-forward
                // corrections without altering the physical tails.
                for v in &mut self.voices {
                    v.onset_arm = false;
                    v.onset_retake_eligible = false;
                    v.onset_slots = [OnsetSlot::default(); 2];
                    v.onset_elapsed = u32::MAX;
                    v.retake_force_left = 0;
                    v.retake_force = 0.0;
                }
            } else {
                if self.onset_remaining > 0 {
                    self.onset_remaining -= 1;
                    // f0 comes from the retaken member's own port only: its main line holds nothing
                    // but the new pluck, the ringing note being on the tail port.
                    let z_total: f64 = z_ports[..active_ports].iter().sum();
                    let share = self.bridge.force_share(z_total);
                    let (off, ret) = (self.onset_off, self.onset_return);
                    let end = off.max(ret);
                    let mut add = 0.0f64;
                    for s in 0..n_members {
                        let v = &mut self.voices[s];
                        if v.onset_arm {
                            v.onset_arm = false;
                            let mut f0 = 2.0 * z_ports[s] * v_in[s] * share;
                            if v.onset_elapsed < end {
                                f0 *= f64::from(v.onset_elapsed) / f64::from(end);
                            }
                            if let Some(slot) =
                                v.onset_slots.iter_mut().find(|sl| !sl.active || sl.n >= end)
                            {
                                *slot = OnsetSlot { active: true, f0, n: 0 };
                            }
                            v.onset_elapsed = 0;
                        }
                        v.onset_elapsed = v.onset_elapsed.saturating_add(1);
                        for slot in &mut v.onset_slots {
                            if slot.active {
                                let n = slot.n;
                                add += slot.f0 * self.onset_table[n as usize];
                                slot.n += 1;
                                if slot.n > end {
                                    slot.active = false;
                                }
                            }
                        }
                    }
                    out[frame_idx].saddle_force_n += add as f32;
                }
                if self.retake_remaining > 0 {
                    self.retake_remaining -= 1;
                    for v in &mut self.voices {
                        if v.retake_force_left > 0 {
                            let kf = v.retake_force_left as f32 / v.retake_force_len as f32;
                            out[frame_idx].saddle_force_n +=
                                v.retake_force * 0.5 * (1.0 - (std::f32::consts::PI * kf).cos());
                            v.retake_force_left -= 1;
                        }
                    }
                }
            }
            for s in 0..n_members {
                let v = &mut self.voices[s];
                let out_s = v_out[s] as f32;
                let quiet_voice = v.ms_vel < MS_VEL_DENORMAL_GUARD;
                let pushed = if !out_s.is_finite() {
                    0.0
                } else if quiet_voice {
                    flush_denormal_f32(out_s)
                } else {
                    out_s
                };
                v.line.push(pushed);

                // Stiffness dispersion at the nut fold (each cell passes once).
                let target_fold = fold_index(v.n_line);
                if v.fold == 0 {
                    v.fold = target_fold;
                }
                if target_fold <= v.fold {
                    let catch_up = (v.fold - target_fold + 1).min(32);
                    for step in 0..catch_up {
                        let idx = v.fold - step;
                        let cell = v.line.get(idx);
                        let filtered = v.disp.process(cell);
                        v.line.set(
                            idx,
                            if quiet_voice { flush_denormal_f32(filtered) } else { filtered },
                        );
                    }
                    v.fold = target_fold;
                } else {
                    v.fold += 1;
                }

                if v.palm_alpha < 1.0 {
                    let u = (v.palm_pos_m / v.vibrating_length_m().max(0.02)).clamp(0.01, 0.45);
                    v.damp_at(u, v.palm_alpha);
                }
                if v.touch_left > 0 {
                    v.touch_left -= 1;
                    if v.touch_alpha < 1.0 {
                        v.damp_at(v.touch_frac, v.touch_alpha);
                    }
                }

                // Advance coupled tail voice if active.
                if let Some(pidx) = tail_port[s] {
                    let t = &mut v.tail;
                    let to = v_out[pidx] as f32;
                    let t_pushed = if to.is_finite() { flush_denormal_f32(to) } else { 0.0 };
                    t.line.push(t_pushed);
                    t.left = t.left.saturating_sub(1);
                    if t.left == 0 {
                        t.clear();
                    }
                }
            }

            if max_ms_vel < SLEEP_MS_VEL && any_tail_or_touch == 0 && self.bridge.is_below_sleep() {
                self.quiet_samples = self.quiet_samples.saturating_add(1);
                if self.quiet_samples >= self.sleep_threshold_samples {
                    for v in &mut self.voices {
                        v.line.clear();
                        v.loss.reset();
                        v.disp.reset();
                        v.ms_vel = 0.0;
                        v.onset_elapsed = u32::MAX;
                    }
                    self.bridge.reset();
                    self.asleep = true;
                    self.silent = true;
                    let any_ramp = self.voices.iter().any(|v| {
                        v.stop.left > 0
                            || v.wave_speed_ratio.left > 0
                            || (v.damping_target - v.damping_cur).abs() > 1e-6
                    });
                    if !any_ramp {
                        out[frame_idx + 1..frames].fill(BridgePortOutput {
                            saddle_force_n: 0.0,
                            active_modes: self.bridge.mode_count() as u8,
                            mode_velocities_mps: [0.0; 6],
                        });
                        return;
                    }
                }
            } else {
                self.quiet_samples = 0;
                self.asleep = false;
            }
        }

        let mut any_active = !self.bridge.is_silent();
        for s in 0..n_members {
            let v = &self.voices[s];
            if v.ms_vel >= SILENCE_MS_VEL
                || v.tail.is_active()
                || v.retake_force_left > 0
                || v.onset_arm
                || v.onset_slots[0].active
                || v.onset_slots[1].active
            {
                any_active = true;
            }
        }
        self.silent = !any_active;
    }

    fn is_silent(&self) -> bool {
        self.silent && !self.pending
    }

    fn reset(&mut self) {
        for v in &mut self.voices {
            // Unlike per-member fault recovery, a host reset also forgets the
            // last gesture. Idle strings respond to the very next bridge load.
            v.stop = SampleRamp::new(v.first_fret);
            v.stop_stepped = false;
            v.term = AcousticTermination::Open;
            v.wave_speed_ratio = SampleRamp::new(1.0);
            v.damping_target = 0.0;
            v.reset();
            // Reuse the prepared open fit without designing filters on reset.
            (v.disp_design, v.disp_semis) = v.open_disp;
            v.disp.set(v.disp_design.a, v.disp_design.stages, 0);
            v.fold = 0;
        }
        self.bridge.reset();
        self.onset_remaining = 0;
        self.retake_remaining = 0;
        self.silent = true;
        self.asleep = true;
        self.quiet_samples = self.sleep_threshold_samples;
        self.pending = false;
    }
}

/// Onset correction weights: what is taken off at sample `n` of `len`, and the
/// shape in which its sum is returned.
#[inline]
fn onset_off_weight(n: u32, len: u32) -> f64 {
    0.5 + 0.5 * (PI * f64::from(n) / f64::from(len.max(1))).cos()
}

#[inline]
fn onset_return_weight(n: u32, len: u32) -> f64 {
    if len == 0 { 0.0 } else { (PI * f64::from(n) / f64::from(len)).sin().powi(2) }
}

#[inline]
fn open_pitch_hz(def: &MemberDef, reference_hz: f64) -> f64 {
    reference_hz * 2.0f64.powf((f64::from(def.open_midi) - 69.0 + def.detune_cents / 100.0) / 12.0)
}

#[inline]
fn fold_index(n_line: f32) -> usize {
    (0.5 * n_line).round().max(2.0) as usize
}

/// Seventh-order Lagrange fractional-delay weights over 8 taps at delays `0..=7`.
///
/// On the central interval `t in [3.0, 4.0]`, the filter is passive (`|H(w)| <= 1` for all `w`)
/// and drops high-frequency loop magnitude droop from `O((pi*f/fs)^4)` (`lagrange3`) to
/// `O((pi*f/fs)^8)`, eliminating rate-dependent HF sustain loss on high-pitched acoustic strings.
#[inline]
fn lagrange7(t: f32) -> [f32; 8] {
    let d0 = t;
    let d1 = t - 1.0;
    let d2 = t - 2.0;
    let d3 = t - 3.0;
    let d4 = t - 4.0;
    let d5 = t - 5.0;
    let d6 = t - 6.0;
    let d7 = t - 7.0;

    let p1 = d0;
    let p2 = p1 * d1;
    let p3 = p2 * d2;
    let p4 = p3 * d3;
    let p5 = p4 * d4;
    let p6 = p5 * d5;
    let p7 = p6 * d6;

    let s6 = d7;
    let s5 = s6 * d6;
    let s4 = s5 * d5;
    let s3 = s4 * d4;
    let s2 = s3 * d3;
    let s1 = s2 * d2;
    let s0 = s1 * d1;

    [
        s0 * (-1.0 / 5040.0),
        p1 * s1 * (1.0 / 720.0),
        p2 * s2 * (-1.0 / 240.0),
        p3 * s3 * (1.0 / 144.0),
        p4 * s4 * (-1.0 / 144.0),
        p5 * s5 * (1.0 / 240.0),
        p6 * s6 * (-1.0 / 720.0),
        p7 * (1.0 / 5040.0),
    ]
}

/// Seventh-order central-interval Lagrange read from `DelayLine` (taps `k - 3..=k + 4`).
///
/// Clamps `d` into `4.0..=(len - 5)` so all 8 taps remain inside valid non-wrapping delays
/// `1..=(len - 1)` without ever reading slot `0` (the write pointer).
#[inline]
fn read_lagrange7(line: &DelayLine, d: f32) -> f32 {
    if !d.is_finite() {
        return 0.0;
    }
    let len = line.len();
    if len < 10 {
        return line.read(d);
    }
    let max_d = (len - 5) as f32;
    let d = d.clamp(4.0, max_d);
    let k = d as usize; // d >= 4.0 so truncation == floor, k >= 4 and k <= len - 5
    let t = 3.0 + (d - k as f32);
    let h = lagrange7(t);
    h[0] * line.get(k - 3)
        + h[1] * line.get(k - 2)
        + h[2] * line.get(k - 1)
        + h[3] * line.get(k)
        + h[4] * line.get(k + 1)
        + h[5] * line.get(k + 2)
        + h[6] * line.get(k + 3)
        + h[7] * line.get(k + 4)
}

/// Precomputed per-pluck constants for the exact periodic Laplace-smoothed velocity wave on
/// `u in [0, 1]` (solving `(1 - w^2 d^2/du^2) v = v_0` with Neumann boundary conditions
/// `v'(0) = v'(1) = 0`). Every Fourier mode `n` scales by the real factor `1 / (1 + (n*pi*w)^2)`,
/// keeping harmonic nodes at `u0 = 1/n` exact zeros for every `w > 0` with zero overflow.
///
/// Factoring the 4 boundary-reflection exponentials into `c_left` and `c_right` lets uniform
/// spatial segments run as downward multiplicative recurrences (`r = exp(-|du|/w) < 1`) with
/// zero per-cell `exp()` calls and O(1) exact discrete sums.
#[derive(Clone, Copy)]
struct PeriodicLaplaceKernel {
    u0: f32,
    inv_w: f32,
    left_val: f32,
    right_val: f32,
    c_left: f32,
    c_right: f32,
}

impl PeriodicLaplaceKernel {
    #[inline]
    fn new(u0: f32, width: f32) -> Self {
        let u0 = u0.clamp(0.02, 0.98);
        let inv_w = 1.0 / width.max(1e-4);
        let min_u = u0.min(1.0 - u0);
        let left_val = min_u / u0;
        let right_val = -min_u / (1.0 - u0);
        let scale = min_u / (u0 * (1.0 - u0));
        let denom = 2.0 * (1.0 - (-2.0 * inv_w).exp()).max(1e-6);
        let c_left = scale * (1.0 - (-(2.0 - 2.0 * u0) * inv_w).exp()) / denom;
        let c_right = scale * (1.0 - (-(2.0 * u0) * inv_w).exp()) / denom;
        Self { u0, inv_w, left_val, right_val, c_left, c_right }
    }

    #[inline]
    fn eval(&self, u: f32) -> f32 {
        if u <= self.u0 {
            let corr = (-(self.u0 - u) * self.inv_w).exp() + (-(self.u0 + u) * self.inv_w).exp();
            self.left_val - self.c_left * corr
        } else {
            let corr =
                (-(u - self.u0) * self.inv_w).exp() + (-(2.0 - u - self.u0) * self.inv_w).exp();
            self.right_val + self.c_right * corr
        }
    }

    /// Exact sum of `eval(u_start + i * du)` for `i in 0..len` in O(1) using geometric series.
    #[inline]
    fn sum_segment(&self, u_start: f32, du: f32, len: usize) -> f32 {
        if len == 0 {
            return 0.0;
        }
        let step = du.abs();
        let r = f64::from((-(step * self.inv_w)).exp());
        let geom = |a: f32, n: usize| -> f32 {
            if n == 0 {
                return 0.0;
            }
            let sum = if 1.0 - r < 1e-7 { n as f64 } else { (1.0 - r.powi(n as i32)) / (1.0 - r) };
            (f64::from(a) * sum) as f32
        };

        let (u_lo, u_hi) = if du >= 0.0 {
            (u_start, u_start + (len - 1) as f32 * step)
        } else {
            (u_start - (len - 1) as f32 * step, u_start)
        };
        let n_left = if u_lo > self.u0 {
            0
        } else if u_hi <= self.u0 {
            len
        } else {
            (((self.u0 - u_lo) / step).floor() as usize + 1).min(len)
        };
        let n_right = len - n_left;
        let mut total = 0.0f32;
        if n_left > 0 {
            let u_l_hi = u_lo + (n_left - 1) as f32 * step;
            let s1 = geom((-(self.u0 - u_l_hi) * self.inv_w).exp(), n_left);
            let s2 = geom((-(self.u0 + u_lo) * self.inv_w).exp(), n_left);
            total += n_left as f32 * self.left_val - self.c_left * (s1 + s2);
        }
        if n_right > 0 {
            let u_r_lo = u_lo + n_left as f32 * step;
            let u_r_hi = u_lo + (len - 1) as f32 * step;
            let s1 = geom((-(u_r_lo - self.u0) * self.inv_w).exp(), n_right);
            let s2 = geom((-(2.0 - u_r_hi - self.u0) * self.inv_w).exp(), n_right);
            total += n_right as f32 * self.right_val + self.c_right * (s1 + s2);
        }
        total
    }

    /// Add `scale * eval(u_start + i * du) + bias` into `line[cell_start + i]` for `i in 0..len`
    /// using strictly contracting (`r < 1`) recurrences (zero per-cell `exp()` calls).
    #[inline]
    fn add_segment(
        &self,
        line: &mut DelayLine,
        cell_start: usize,
        len: usize,
        u_start: f32,
        du: f32,
        scale: f32,
        bias: f32,
    ) {
        if len == 0 {
            return;
        }
        let step = du.abs();
        let r = (-(step * self.inv_w)).exp();
        let asc = du >= 0.0;
        let (u_lo, u_hi) = if asc {
            (u_start, u_start + (len - 1) as f32 * step)
        } else {
            (u_start - (len - 1) as f32 * step, u_start)
        };
        let n_left = if u_lo > self.u0 {
            0
        } else if u_hi <= self.u0 {
            len
        } else {
            (((self.u0 - u_lo) / step).floor() as usize + 1).min(len)
        };
        let n_right = len - n_left;

        let cell_at = |idx: usize| -> usize {
            if asc { cell_start + idx } else { cell_start + (len - 1 - idx) }
        };

        if n_left > 0 {
            let base = scale * self.left_val + bias;
            let sc = -scale * self.c_left;
            let u_l_hi = u_lo + (n_left - 1) as f32 * step;
            let mut e_mirror = sc * (-(self.u0 + u_lo) * self.inv_w).exp();
            for idx in 0..n_left {
                line.add(cell_at(idx), base + e_mirror);
                e_mirror *= r;
            }
            let mut e_near = sc * (-(self.u0 - u_l_hi) * self.inv_w).exp();
            for rev in 0..n_left {
                let idx = n_left - 1 - rev;
                line.add(cell_at(idx), e_near);
                e_near *= r;
            }
        }
        if n_right > 0 {
            let base = scale * self.right_val + bias;
            let sc = scale * self.c_right;
            let u_r_lo = u_lo + n_left as f32 * step;
            let u_r_hi = u_lo + (len - 1) as f32 * step;
            let mut e_near = sc * (-(u_r_lo - self.u0) * self.inv_w).exp();
            for off in 0..n_right {
                line.add(cell_at(n_left + off), base + e_near);
                e_near *= r;
            }
            let mut e_mirror = sc * (-(2.0 - u_r_hi - self.u0) * self.inv_w).exp();
            for rev in 0..n_right {
                let off = n_right - 1 - rev;
                line.add(cell_at(n_left + off), e_mirror);
                e_mirror *= r;
            }
        }
    }
}

/// Fill a uniform `z = z_start + i` (`i in 0..len`) span into `line[cell_start + i]` by splitting
/// at the half-period fold (`z <= length` right-going, `length < z <= period` left-going, and any
/// wrapped interpolation tap beyond `period`).
#[allow(clippy::too_many_arguments)]
#[inline]
fn add_pluck_z_span(
    line: &mut DelayLine,
    cell_start: usize,
    len: usize,
    z_start: f32,
    period: f32,
    length: f32,
    inv_len: f32,
    k_slow: &PeriodicLaplaceKernel,
    k_fast: &PeriodicLaplaceKernel,
    scale_slow: f32,
    scale_fast: f32,
    mean_shift: f32,
) {
    let mut off = 0usize;
    if off < len {
        let z0 = z_start + off as f32;
        if z0 <= length {
            let n_r = (((length - z0).floor() as usize) + 1).min(len - off);
            k_slow.add_segment(
                line,
                cell_start + off,
                n_r,
                z0 * inv_len,
                inv_len,
                scale_slow,
                mean_shift,
            );
            k_fast.add_segment(line, cell_start + off, n_r, z0 * inv_len, inv_len, scale_fast, 0.0);
            off += n_r;
        }
    }
    if off < len {
        let z0 = z_start + off as f32;
        if z0 <= period {
            let n_l = (((period - z0).floor() as usize) + 1).min(len - off);
            k_slow.add_segment(
                line,
                cell_start + off,
                n_l,
                (period - z0) * inv_len,
                -inv_len,
                scale_slow,
                mean_shift,
            );
            k_fast.add_segment(
                line,
                cell_start + off,
                n_l,
                (period - z0) * inv_len,
                -inv_len,
                scale_fast,
                0.0,
            );
            off += n_l;
        }
    }
    while off < len {
        let z = (z_start + off as f32).rem_euclid(period);
        let u = (if z <= length { z } else { period - z }) * inv_len;
        let val = scale_slow * k_slow.eval(u) + scale_fast * k_fast.eval(u) + mean_shift;
        line.add(cell_start + off, val);
        off += 1;
    }
}

#[inline]
fn strike_profile(u: f32, u0: f32, width: f32, right: bool) -> f32 {
    let d = (u - u0) / width.max(1e-4);
    let bump = (-0.5 * d * d).exp();
    if right { bump } else { -bump }
}

#[cfg(test)]
fn periodic_laplace_pluck(u: f32, u0: f32, width: f32) -> f32 {
    PeriodicLaplaceKernel::new(u0, width).eval(u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wingfret_acoustic_def::{BodyMode, CourseDef};
    use wingfret_core::delay::lagrange3;
    use wingfret_core::filters::allpass_phase_delay;

    fn steel6_def(peak_rel_admittance: f64) -> AcousticDef {
        // Light-gauge phosphor-bronze steel 6-string set (0.012–0.053").
        // Decay and stiffness are provisional estimates pending A8a fitting.
        let members = vec![
            MemberDef {
                open_midi: 40,
                scale_length_m: 0.648,
                linear_density_kg_per_m: 0.00975886,
                diameter_m: 0.0013462,
                wound: true,
                detune_cents: 0.0,
                t60_low_s: 13.4,
                t60_high_s: 0.55,
                loss_corner_hz: 5000.0,
                inharmonicity: 6.0e-5,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            },
            MemberDef {
                open_midi: 45,
                scale_length_m: 0.648,
                linear_density_kg_per_m: 0.00635213,
                diameter_m: 0.0010668,
                wound: true,
                detune_cents: 0.0,
                t60_low_s: 13.4,
                t60_high_s: 0.55,
                loss_corner_hz: 5000.0,
                inharmonicity: 6.0e-5,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            },
            MemberDef {
                open_midi: 50,
                scale_length_m: 0.648,
                linear_density_kg_per_m: 0.0036878,
                diameter_m: 0.0008128,
                wound: true,
                detune_cents: 0.0,
                t60_low_s: 28.8,
                t60_high_s: 0.55,
                loss_corner_hz: 5000.0,
                inharmonicity: 5.0e-5,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            },
            MemberDef {
                open_midi: 55,
                scale_length_m: 0.648,
                linear_density_kg_per_m: 0.00207808,
                diameter_m: 0.0006096,
                wound: true,
                detune_cents: 0.0,
                t60_low_s: 22.0,
                t60_high_s: 0.55,
                loss_corner_hz: 5000.0,
                inharmonicity: 4.0e-5,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            },
            MemberDef {
                open_midi: 59,
                scale_length_m: 0.648,
                linear_density_kg_per_m: 0.00101537,
                diameter_m: 0.0004064,
                wound: false,
                detune_cents: 0.0,
                t60_low_s: 22.4,
                t60_high_s: 3.0,
                loss_corner_hz: 1200.0,
                inharmonicity: 6.7e-5,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            },
            MemberDef {
                open_midi: 64,
                scale_length_m: 0.648,
                linear_density_kg_per_m: 0.000571149,
                diameter_m: 0.0003048,
                wound: false,
                detune_cents: 0.0,
                t60_low_s: 19.2,
                t60_high_s: 3.0,
                loss_corner_hz: 1200.0,
                inharmonicity: 2.84e-5,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            },
        ];
        let courses: Vec<CourseDef> = (0..6u8)
            .map(|i| CourseDef {
                members: [i, 0],
                count: 1,
                primary_member: 0,
                first_fret: 0,
                last_fret: 20,
            })
            .collect();
        let z_mean: f64 =
            members.iter().map(|m| m.wave_impedance_kg_per_s(440.0)).sum::<f64>() / 6.0;
        let modes = if peak_rel_admittance <= 0.0 {
            Vec::new()
        } else {
            let freqs = [
                (102.0, 14.0, 0.55),
                (195.0, 22.0, 1.00),
                (385.0, 18.0, 0.40),
                (540.0, 20.0, 0.30),
                (820.0, 25.0, 0.22),
                (1320.0, 24.0, 0.16),
            ];
            freqs
                .into_iter()
                .map(|(f, q, scale)| {
                    let y = (peak_rel_admittance * scale) / z_mean;
                    let m = q / (2.0 * PI * f * y);
                    BodyMode {
                        frequency_hz: f,
                        q,
                        effective_mass_kg: m,
                        radiation_monopole: 0.7,
                        radiation_dipole: 0.3,
                        radiation_axis_deg: 90.0,
                    }
                })
                .collect()
        };
        AcousticDef {
            tight_timing: false,
            velocity_exponent: 1.0,
            velocity_hardness: 0.0,
            velocity_contact_octaves: 0.0,
            excitation_impedance_ref_kg_per_s: 0.0,
            excitation_length_exponent: 0.0,
            piezo_trim_db: 0.0,
            hf_radiation_gain: 0.25,
            hf_radiation_corner_hz: 2000.0,
            courses,
            members,
            modes,
        }
    }

    fn pluck(pos_m: f32, strength: f32) -> AcousticExcitation {
        AcousticExcitation {
            position_m: pos_m,
            strength,
            kind: AcousticExcitationKind::Pick { stiffness: 0.6 },
            contact_ms: 1.0,
            upstroke: false,
        }
    }

    fn partial_amplitude(tail: &[f64], fs: f64, f1: f64, b: f64, partial: i32) -> f64 {
        let k = f64::from(partial);
        let hz = k * f1 * ((1.0 + b * k * k) / (1.0 + b)).sqrt();
        let step = 2.0 * PI * hz / fs;
        let (mut re, mut im) = (0.0, 0.0);

        for (i, &sample) in tail.iter().enumerate() {
            let t = i as f64;
            let x = sample * (1.0 - (2.0 * PI * t / (tail.len() - 1) as f64).cos());
            let (sin, cos) = (step * t).sin_cos();
            re += x * cos;
            im += x * sin;
        }
        re.hypot(im)
    }

    #[test]
    fn harmonic_touch_preserves_the_selected_partial_and_rejects_the_fundamental() {
        let def = steel6_def(0.0);
        let fs = 48_000.0;
        for (s, member) in def.members.iter().enumerate() {
            for fret in [0, 12] {
                let ratio = if fret == 0 { 1.0 } else { 2.0 };
                let f1 = open_pitch_hz(member, 440.0) * ratio;
                let b = f64::from(member.inharmonicity) * ratio * ratio;
                let render = |node: Option<f32>| {
                    let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
                    if fret != 0 {
                        bank.set_stop(
                            s as u8,
                            fret as f32,
                            AcousticTermination::HardFret,
                            Glide::default(),
                        );
                    }
                    if let Some(u) = node {
                        bank.touch_harmonic(s as u8, u, 1.0, 100.0);
                    }
                    bank.excite(s as u8, &pluck(0.075, 0.8));
                    let mut samples = Vec::new();
                    for _ in 0..120 {
                        let mut block = [BridgePortOutput::default(); 128];
                        bank.render_port(&mut block);
                        samples.extend(block.iter().map(|p| f64::from(p.saddle_force_n)));
                    }
                    samples
                };
                let dry = render(None);
                for n in [2, 3] {
                    let touched = render(Some(1.0 / n as f32));
                    let change_db = |k| {
                        let amp = |samples: &[f64]| {
                            partial_amplitude(&samples[7200..], f64::from(fs), f1, b, k)
                        };
                        20.0 * (amp(&touched) / amp(&dry)).log10()
                    };
                    assert!(change_db(1) < -18.0, "fundamental: member={s} fret={fret} n={n}");
                    assert!(change_db(n).abs() < 2.0, "selected: member={s} fret={fret} n={n}");
                }
            }
        }
    }

    #[test]
    fn fractional_damper_is_passive_and_leaves_equal_stored_waves_unchanged() {
        let mut bank = AcousticBank::prepare(&steel6_def(0.0), 48_000.0, 128).unwrap();
        let voice = &mut bank.voices[0];
        let last = voice.n_line.ceil() as usize;
        let energy =
            |v: &MemberVoice| (1..=last).map(|k| f64::from(v.line.get(k)).powi(2)).sum::<f64>();
        for k in 1..=last {
            voice.line.set(k, 0.5);
        }
        voice.damp_at(0.127, 0.1);
        assert!((1..=last).all(|k| voice.line.get(k) == 0.5));
        for k in 1..=last {
            voice.line.set(k, (k as f32 * 0.19).sin());
        }
        let initial = energy(voice);
        for i in 1..100 {
            let before = energy(voice);
            voice.damp_at(i as f32 / 100.0, 0.1);
            assert!(energy(voice) <= before + 1e-6);
        }
        assert!(energy(voice) < initial);
    }

    // At 1/n of the vibrating length the nth partial has a node. Compare its
    // saddle amplitude with the geometric mean of its two neighbours.
    #[test]
    fn pluck_position_tracks_physical_nodes_with_and_without_dispersion() {
        let fs = 48_000.0;
        for dispersive in [false, true] {
            let mut def = steel6_def(0.0);
            if !dispersive {
                for member in &mut def.members {
                    member.inharmonicity = 0.0;
                }
            }
            for (s, member) in def.members.iter().enumerate() {
                for fret in [0, 12] {
                    let ratio = if fret == 0 { 1.0 } else { 2.0 };
                    let f1 = open_pitch_hz(member, 440.0) * ratio;
                    let b = f64::from(member.inharmonicity) * ratio * ratio;
                    for n in if fret == 0 { [3, 4, 5] } else { [2, 3, 4] } {
                        let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
                        if fret != 0 {
                            bank.set_stop(
                                s as u8,
                                fret as f32,
                                AcousticTermination::HardFret,
                                Glide::default(),
                            );
                        }
                        let pos_m = member.scale_length_m / ratio / f64::from(n);
                        bank.excite(s as u8, &pluck(pos_m as f32, 0.8));
                        let mut samples = Vec::new();
                        for _ in 0..96 {
                            let mut block = [BridgePortOutput::default(); 128];
                            bank.render_port(&mut block);
                            samples.extend(block.iter().map(|p| f64::from(p.saddle_force_n)));
                        }
                        let amp = |k| partial_amplitude(&samples[2048..], f64::from(fs), f1, b, k);
                        let notch_db = 20.0 * (amp(n) / (amp(n - 1) * amp(n + 1)).sqrt()).log10();
                        assert!(
                            notch_db < -18.0,
                            "dispersion={dispersive} member={s} fret={fret} partial={n} notch={notch_db:.2} dB"
                        );
                    }
                }
            }
        }
    }

    // --- D13 contract pins for A0d extraction ---

    #[test]
    fn d13_contract_delay_line_and_lagrange3_are_passive() {
        let mut d = DelayLine::new(64);
        for i in 0..40 {
            d.push(i as f32);
        }
        assert!((d.read(5.0) - 35.0).abs() < 1e-5);
        for ti in 0..=20 {
            let t = 1.0 + ti as f32 / 20.0;
            let (h0, h1, h2, h3) = lagrange3(t);
            for wi in 0..=200 {
                let w = std::f32::consts::PI * wi as f32 / 200.0;
                let re = h0 + h1 * w.cos() + h2 * (2.0 * w).cos() + h3 * (3.0 * w).cos();
                let im = -(h1 * w.sin() + h2 * (2.0 * w).sin() + h3 * (3.0 * w).sin());
                assert!((re * re + im * im).sqrt() <= 1.0 + 1e-5);
            }
        }
    }

    #[test]
    fn d13_contract_loss_filter_and_dispersion_are_passive() {
        let c = LossCoefs::design(10.0, 1.5, 1400.0, 110.0, 48_000.0);
        assert!(c.magnitude(0.0) <= 1.0 + 1e-12);
        assert!(c.magnitude(PI) <= c.magnitude(0.0) + 1e-12);
        assert!(c.phase_delay(2.0 * PI * 110.0 / 48_000.0) >= 0.0);
        let mut lf = LossFilter::default();
        lf.set(c);
        assert!(lf.process(1.0).abs() <= 1.0);

        let disp = design_dispersion(5.0e-5, 82.41, 48_000.0, 4, 48_000.0 / 82.41);
        assert!(disp.a <= 0.0 && disp.a > -1.0);
        assert!(allpass_phase_delay(disp.a, 2.0 * PI * 82.41 / 48_000.0) >= 0.0);
        let mut d = Dispersion::default();
        d.set(disp.a, disp.stages, 0);
        let mut e = 0.0f64;
        for i in 0..2048 {
            let y = d.process(if i == 0 { 1.0 } else { 0.0 });
            e += f64::from(y) * f64::from(y);
        }
        assert!((e - 1.0).abs() < 1e-3, "allpass energy {e}");
    }

    // --- A1 core validation ---

    #[test]
    fn prepare_rejects_unsupported_rates_and_zero_block() {
        let def = steel6_def(0.10);
        assert!(matches!(
            AcousticBank::prepare(&def, 22_050.0, 128),
            Err(BankError::InvalidSampleRate(_))
        ));
        assert!(matches!(
            AcousticBank::prepare(&def, 384_000.0, 128),
            Err(BankError::InvalidSampleRate(_))
        ));
        assert!(matches!(
            AcousticBank::prepare(&def, f32::NAN, 128),
            Err(BankError::InvalidSampleRate(_))
        ));
        assert!(matches!(
            AcousticBank::prepare(&def, 48_000.0, 0),
            Err(BankError::InvalidMaxBlock(0))
        ));
        for &fs in &[44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0] {
            assert!(AcousticBank::prepare(&def, fs, 128).is_ok(), "rate {fs}");
        }
    }

    #[test]
    fn full_coupled_bank_obeys_port_passivity_and_windowed_decay() {
        let def = steel6_def(0.20);
        let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
        for s in 0..6u8 {
            bank.excite(s, &pluck(0.12, 0.9));
        }
        let e0 = bank.energy_snapshot().total_observable_j();
        assert!(e0 > 1e-6);

        let mut buf = [BridgePortOutput::default(); 1];
        let mut prev_body = bank.energy_snapshot().body_modes_j;
        let mut max_obs = e0;
        let window = 600usize; // > 1 fundamental period of E2 (582 samples)
        let mut win_prev = f64::MAX;
        let mut win_acc = 0.0;
        for i in 0..9600 {
            bank.render_port(&mut buf);
            let snap = bank.energy_snapshot();
            assert!(
                snap.body_modes_j - prev_body <= snap.last_port_work_j + 1e-5 * e0 + 1e-12,
                "port passivity violated at sample {i}"
            );
            prev_body = snap.body_modes_j;
            let obs = snap.total_observable_j();
            max_obs = max_obs.max(obs);
            assert!(obs <= 1.02 * e0 + 1e-12, "observable energy overshoot at {i}: {obs} > {e0}");
            win_acc += obs;
            if (i + 1) % window == 0 {
                let avg = win_acc / window as f64;
                if i >= window * 2 {
                    assert!(
                        avg <= win_prev + 1e-5 * e0 + 1e-12,
                        "windowed energy grew: {win_prev} -> {avg}"
                    );
                }
                win_prev = avg;
                win_acc = 0.0;
            }
        }
        assert!(bank.energy_snapshot().total_observable_j() < e0);
    }

    #[test]
    fn sixty_second_bend_sweep_stays_bounded_and_decays_after_stop() {
        let def = steel6_def(0.15);
        let fs = 48_000.0f32;
        let mut bank = AcousticBank::prepare(&def, fs, 64).unwrap();
        for s in 0..6u8 {
            bank.excite(s, &pluck(0.12, 0.85));
        }
        let e0 = bank.energy_snapshot().total_observable_j();
        let mut buf = [BridgePortOutput::default(); 64];
        let total_blocks = (60.0 * fs / 64.0) as usize;
        for b in 0..total_blocks {
            let t = (b * 64) as f32 / fs;
            let semis = 2.0 * (2.0 * std::f32::consts::PI * 8.0 * t).sin();
            let ratio = (semis / 12.0).exp2();
            for s in 0..6u8 {
                bank.set_wave_speed_ratio(s, ratio, Glide { samples: 64, stepped: false });
            }
            bank.render_port(&mut buf);
            let e = bank.energy_snapshot().total_observable_j();
            assert!(e.is_finite() && e <= 2.0 * e0 + 1e-12, "block {b}: e={e} e0={e0}");
            assert!(buf.iter().all(|p| p.saddle_force_n.is_finite()));
        }
        // Stop motion and verify monotone decay across subsequent windows.
        for s in 0..6u8 {
            bank.set_wave_speed_ratio(s, 1.0, Glide { samples: 0, stepped: false });
        }
        let mut prev_e = bank.energy_snapshot().total_observable_j();
        for _ in 0..15 {
            for _ in 0..10 {
                bank.render_port(&mut buf);
            }
            let e = bank.energy_snapshot().total_observable_j();
            assert!(e <= prev_e + 1e-5 * e0 + 1e-12, "post-sweep energy grew: {prev_e} -> {e}");
            prev_e = e;
        }
    }

    /// the onset correction changes only the feed-forward force, only in its
    /// window after a pluck, sums to zero, and cancels the first sample.
    /// Checked at three rates, on a fresh string and on restrikes.
    #[test]
    fn onset_fix_is_zero_sum_and_confined_to_its_window() {
        let def = steel6_def(0.12);
        for fs in [44_100.0f32, 48_000.0, 96_000.0] {
            {
                for member in 0..6u8 {
                    let render = |onset: bool| {
                        let mut bank = AcousticBank::prepare(&def, fs, 64).unwrap();
                        if !onset {
                            bank.onset_table.fill(0.);
                        }
                        let mut port = [BridgePortOutput::default(); 64];
                        let mut force = Vec::new();
                        let mut modes = Vec::new();
                        let mut plucks = Vec::new();
                        // Fresh pluck, ordinary restrike, overwriting restrike, neighbour.
                        for (block, m) in
                            [(0usize, member), (40, member), (43, member), (60, (member + 1) % 6)]
                        {
                            while force.len() < block * 64 {
                                bank.render_port(&mut port);
                                force.extend(port.iter().map(|p| f64::from(p.saddle_force_n)));
                                modes.extend(port.iter().map(|p| p.mode_velocities_mps[0]));
                            }
                            plucks.push(force.len());
                            bank.retake(m, 8.0);
                            bank.excite(m, &pluck(0.12, 0.8));
                        }
                        for _ in 0..40 {
                            bank.render_port(&mut port);
                            force.extend(port.iter().map(|p| f64::from(p.saddle_force_n)));
                            modes.extend(port.iter().map(|p| p.mode_velocities_mps[0]));
                        }
                        (force, modes, plucks)
                    };
                    let (stock, stock_modes, plucks) = render(false);
                    let (fixed, fixed_modes, _) = render(true);
                    assert_eq!(stock_modes, fixed_modes, "mode velocities must not change");
                    let window = (1.25e-3 * f64::from(fs)).round() as usize;
                    let (mut sum, mut abs) = (0.0f64, 0.0f64);
                    for (i, (a, b)) in stock.iter().zip(&fixed).enumerate() {
                        let inside = plucks.iter().any(|&t| i >= t && i <= t + window);
                        assert!(
                            inside || a == b,
                            "fs {fs} member {member}: force changed at {i} outside a window"
                        );
                        sum += b - a;
                        abs += (b - a).abs();
                    }
                    assert!(abs > 0.0);
                    assert!(
                        sum.abs() < 1e-5 * abs,
                        "fs {fs} member {member}: sum {sum:e} of {abs:e}"
                    );
                    // Fresh string: the first sample's whole force is the pluck's own.
                    assert!(
                        fixed[0].abs() < 1e-6 * stock[0].abs().max(1e-9),
                        "first sample {:e} of {:e}",
                        fixed[0],
                        stock[0]
                    );
                }
            }
        }
    }

    /// a pluck replaced before any frame was rendered leaves no pending arm,
    /// whether what follows is a hammer strike, nothing, or a strike straight onto its line.
    #[test]
    fn onset_arm_is_dropped_when_the_pluck_is_replaced_before_rendering() {
        let def = steel6_def(0.12);
        let hammer = AcousticExcitation {
            position_m: 0.12,
            strength: 0.8,
            kind: AcousticExcitationKind::Hammer,
            contact_ms: 1.0,
            upstroke: false,
        };
        for case in 0..3 {
            let render = |onset: bool| {
                let mut bank = AcousticBank::prepare(&def, 48_000.0, 64).unwrap();
                if !onset {
                    bank.onset_table.fill(0.);
                }
                bank.retake(2, 8.0);
                bank.excite(2, &pluck(0.12, 0.8));
                match case {
                    0 => {
                        bank.retake(2, 8.0);
                        bank.excite(2, &hammer);
                    }
                    1 => bank.retake(2, 8.0),
                    _ => bank.excite(2, &hammer),
                }
                let mut port = [BridgePortOutput::default(); 64];
                let mut force = Vec::new();
                for _ in 0..8 {
                    bank.render_port(&mut port);
                    force.extend(port.iter().map(|p| p.saddle_force_n));
                }
                force
            };
            assert_eq!(render(false), render(true), "case {case}");
        }
    }

    /// After 0, 12 or 24 rendered samples of an earlier
    /// pluck, `retake, hammer` and `pluck, retake, hammer` with no frame between must render
    /// the same saddle force and mode velocities, at three rates and on every string.
    #[test]
    fn onset_arm_does_not_survive_a_retake_onto_a_hammer() {
        let def = steel6_def(0.12);
        let hammer = AcousticExcitation {
            position_m: 0.12,
            strength: 0.8,
            kind: AcousticExcitationKind::Hammer,
            contact_ms: 1.0,
            upstroke: false,
        };
        for fs in [44_100.0f32, 48_000.0, 96_000.0] {
            for member in 0..6u8 {
                for before in [0usize, 12, 24] {
                    let render = |stale_pluck: bool| {
                        let mut bank = AcousticBank::prepare(&def, fs, 64).unwrap();
                        let mut port = [BridgePortOutput::default(); 64];
                        if before > 0 {
                            bank.retake(member, 8.0);
                            bank.excite(member, &pluck(0.12, 0.8));
                            bank.render_port(&mut port[..before]);
                        }
                        if stale_pluck {
                            bank.retake(member, 8.0);
                            bank.excite(member, &pluck(0.12, 0.8));
                        }
                        bank.retake(member, 8.0);
                        bank.excite(member, &hammer);
                        let mut out = Vec::new();
                        for _ in 0..8 {
                            bank.render_port(&mut port);
                            out.extend(
                                port.iter().map(|p| (p.saddle_force_n, p.mode_velocities_mps[0])),
                            );
                        }
                        out
                    };
                    assert_eq!(
                        render(false),
                        render(true),
                        "fs {fs} member {member} before {before}"
                    );
                }
            }
        }
    }

    #[test]
    fn reset_restores_idle_neighbours_before_the_next_pluck() {
        let def = steel6_def(0.12);
        let prepare = || {
            let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
            bank.set_reference_hz(442.0);
            bank.set_palm_mute(0, 0.1, 0.015);
            bank
        };
        let mut fresh = prepare();
        let mut used = prepare();
        let mut actual = [BridgePortOutput::default(); 128];
        used.set_stop(1, 7.0, AcousticTermination::Finger, Glide::default());
        used.set_wave_speed_ratio(1, 1.1, Glide::default());
        used.set_damping(1, 0.7);
        used.excite(1, &pluck(0.12, 1.0));
        used.render_port(&mut actual);
        used.set_stop(1, 9.0, AcousticTermination::Finger, Glide { samples: 256, stepped: true });
        used.render_port(&mut actual);
        used.reset();
        assert_eq!(used.vibrating_length_m(1), fresh.vibrating_length_m(1));
        // A2 on string zero drives the untouched open A2 through the bridge.
        for bank in [&mut fresh, &mut used] {
            bank.set_stop(0, 5.0, AcousticTermination::HardFret, Glide::default());
            bank.excite(0, &pluck(0.12, 1.0));
        }
        let mut expected = [BridgePortOutput::default(); 128];
        for _ in 0..80 {
            fresh.render_port(&mut expected);
            used.render_port(&mut actual);
            assert!(actual == expected, "prior note changed the coupled output after reset");
        }
        assert!(fresh.member_level(1) > 1e-4);
    }

    #[test]
    fn muted_neighbour_reduces_sympathetic_response() {
        let def = steel6_def(0.12);
        let run = |mute_neighbour: bool| -> f32 {
            let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
            if mute_neighbour {
                bank.set_damping(3, 1.0);
            }
            // Excite course 0 at fret 5 (A2) and measure sympathetic level on course 1 (open A2).
            bank.set_stop(0, 5.0, AcousticTermination::HardFret, Glide::default());
            if mute_neighbour {
                bank.set_damping(1, 1.0);
            }
            bank.excite(0, &pluck(0.12, 1.0));
            let mut buf = [BridgePortOutput::default(); 128];
            let mut peak_symp = 0.0f32;
            for _ in 0..80 {
                bank.render_port(&mut buf);
                peak_symp = peak_symp.max(bank.member_level(1));
            }
            peak_symp
        };
        let free = run(false);
        let muted = run(true);
        assert!(free > 1e-4, "expected audible sympathetic coupling, got {free}");
        assert!(muted < free * 0.4, "muted neighbour ({muted}) did not damp below free ({free})");
    }

    #[test]
    fn body_knock_excites_modes_without_direct_string_drive() {
        let def = steel6_def(0.12);
        let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
        for s in 0..6u8 {
            bank.set_damping(s, 1.0);
        }
        bank.body_knock(&BodyKnock { seed: 42, strength: 0.8, brightness: 0.5 });
        let mut buf = [BridgePortOutput::default(); 128];
        bank.render_port(&mut buf);
        let max_v = buf
            .iter()
            .flat_map(|p| p.mode_velocities_mps.iter().copied())
            .map(f32::abs)
            .fold(0.0f32, f32::max);
        assert!(max_v > 1e-3, "body knock produced no modal velocity");
        assert!(buf.iter().all(|p| p.saddle_force_n.is_finite()));
    }

    #[test]
    fn bridge_fault_discards_corrections_even_when_counter_saturated() {
        for saturated in [false, true] {
            for rate in [44100., 48000., 96000., 192000.] {
                {
                    for gap in [0, 5, 16] {
                        let mut b = AcousticBank::prepare(&steel6_def(0.12), rate, 1024).unwrap();
                        let mut buf = [BridgePortOutput::default(); 1024];
                        for _ in 0..2 {
                            b.retake(0, 8.);
                            b.excite(0, &pluck(0.12, 0.8));
                            b.render_port(&mut buf[..(rate * 0.004) as usize]);
                        }
                        b.retake(0, 8.);
                        b.excite(0, &pluck(0.12, 0.8));
                        if gap > 0 {
                            b.render_port(&mut buf[..gap]);
                        }
                        assert!(b.voices[0].retake_force_left > 0);
                        if gap == 16 {
                            b.retake(0, 8.);
                            b.excite(0, &pluck(0.12, 0.8));
                            b.render_port(&mut buf[..1]);
                            assert!(b.voices[0].onset_slots[1].active);
                        }
                        b.bridge.inject_fault(saturated);
                        b.render_port(&mut buf[..1]);
                        assert_eq!(b.bridge.safety_resets(), if saturated { u32::MAX } else { 1 });
                        assert!(buf[0].mode_velocities_mps.iter().all(|&x| x == 0.));
                        let leak = buf[0].saddle_force_n;
                        assert!(b.voices.iter().all(|v| !v.onset_arm
                            && !v.onset_retake_eligible
                            && v.onset_elapsed == u32::MAX
                            && v.onset_slots.iter().all(|s| !s.active)
                            && v.retake_force_left == 0));
                        let mut next = b.clone();
                        next.retake(0, 8.);
                        next.excite(0, &pluck(0.12, 0.8));
                        let mut uncorrected = next.clone();
                        uncorrected.onset_table.fill(0.);
                        let mut corrected = buf;
                        let mut baseline = buf;
                        next.render_port(&mut corrected[..1]);
                        uncorrected.render_port(&mut baseline[..1]);
                        assert!(next.voices[0].onset_slots[0].active);
                        assert!(
                            (corrected[0].saddle_force_n - baseline[0].saddle_force_n).abs() > 0.01
                        );
                        next.render_port(&mut corrected[1..512]);
                        uncorrected.render_port(&mut baseline[1..512]);
                        let sum = corrected[..512]
                            .iter()
                            .zip(&baseline)
                            .map(|(x, y)| f64::from(x.saddle_force_n - y.saddle_force_n))
                            .sum::<f64>();
                        assert!(sum.abs() < 1e-4);
                        let mut clean = b.clone();
                        clean.onset_table.fill(0.);
                        for v in &mut clean.voices {
                            v.retake_force_left = 0;
                        }
                        let mut other = buf;
                        clean.render_port(&mut other[..512]);
                        b.render_port(&mut buf[..512]);
                        let diff = buf[..512]
                            .iter()
                            .zip(&other)
                            .map(|(x, y)| (x.saddle_force_n - y.saddle_force_n).abs())
                            .fold(0f32, f32::max);
                        assert_eq!(leak, 0.0);
                        assert_eq!(diff, 0.0);
                    }
                }
            }
        }
    }
    #[test]
    fn member_fault_clears_only_the_failed_members_corrections() {
        let mut b = AcousticBank::prepare(&steel6_def(0.12), 48000., 256).unwrap();
        let mut buf = [BridgePortOutput::default(); 256];
        for n in [192, 192, 12, 1] {
            for s in 0..2 {
                b.retake(s, 8.);
                b.excite(s, &pluck(0.12, 0.8));
            }
            b.render_port(&mut buf[..n]);
        }
        for v in &b.voices[..2] {
            assert!(v.onset_slots.iter().all(|s| s.active) && v.retake_force_left > 0);
        }
        let left = b.voices[1].retake_force_left;
        let v = &mut b.voices[0];
        for i in 1..v.line.len() {
            v.line.set(i, f32::NAN);
        }
        b.render_port(&mut buf[..1]);
        assert_eq!(b.member_resets, 1);
        assert!(b.voices[0].onset_slots.iter().all(|s| !s.active));
        assert_eq!(b.voices[0].retake_force_left, 0);
        assert!(b.voices[1].onset_slots.iter().all(|s| s.active));
        assert_eq!(b.voices[1].retake_force_left, left - 1);
        assert!(buf[0].saddle_force_n.is_finite());
    }

    #[test]
    fn reset_restores_first_pluck_weight_and_forgets_retake_eligibility() {
        for rate in [44_100., 48_000., 96_000., 192_000.] {
            let fresh = AcousticBank::prepare(&steel6_def(0.12), rate, 256).unwrap();
            let mut used = fresh.clone();
            let mut actual = [BridgePortOutput::default(); 256];
            for frames in [12, 1] {
                used.retake(0, 8.0);
                used.excite(0, &pluck(0.12, 0.8));
                used.render_port(&mut actual[..frames]);
            }
            assert!(used.voices[0].onset_slots.iter().all(|slot| slot.active));
            used.retake(0, 8.0);
            used.reset();
            for with_retake in [false, true] {
                let mut expected = [BridgePortOutput::default(); 256];
                let mut candidate = used.clone();
                let mut reference = fresh.clone();
                if with_retake {
                    reference.retake(0, 8.0);
                    candidate.retake(0, 8.0);
                } else {
                    reference.onset_table.fill(0.);
                }
                reference.excite(0, &pluck(0.12, 0.8));
                candidate.excite(0, &pluck(0.12, 0.8));
                reference.render_port(&mut expected);
                candidate.render_port(&mut actual);
                assert!(expected == actual, "rate {rate} with retake {with_retake}");
            }
        }
    }

    #[test]
    fn additive_plucks_do_not_borrow_the_ringing_strings_force() {
        for rate in [44_100., 48_000., 96_000., 192_000.] {
            let def = steel6_def(0.12);
            let mut active = AcousticBank::prepare(&def, rate, 512).unwrap();
            let mut reference = AcousticBank::prepare(&def, rate, 512).unwrap();
            reference.onset_table.fill(0.);
            let mut actual = [BridgePortOutput::default(); 512];
            let mut expected = actual;
            for member in 0..6 {
                for b in [&mut active, &mut reference] {
                    b.retake(member, 8.);
                    b.excite(member, &pluck(0.12, 0.8));
                }
                active.render_port(&mut actual);
                reference.render_port(&mut expected);
                assert_ne!(actual[0].saddle_force_n, expected[0].saddle_force_n);
                assert!(actual[241..] == expected[241..]);
                for stacked in [false, true] {
                    for b in [&mut active, &mut reference] {
                        if stacked {
                            b.retake(member, 8.);
                            b.excite(member, &pluck(0.11, 0.35));
                        }
                        b.excite(member, &pluck(0.10, 0.55));
                    }
                    active.render_port(&mut actual);
                    reference.render_port(&mut expected);
                    assert!(actual == expected, "rate {rate} member {member} stacked {stacked}");
                }
                active.reset();
                reference.reset();
            }
        }
    }

    #[test]
    fn call_order_retake_tail_and_member_level_work() {
        let def = steel6_def(0.10);
        let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
        assert_eq!(bank.member_level(0), 0.0);
        assert!((bank.vibrating_length_m(0) - 0.648).abs() < 1e-5);
        bank.set_stop(0, 12.0, AcousticTermination::HardFret, Glide::default());
        assert!((bank.vibrating_length_m(0) - 0.324).abs() < 1e-4);
        bank.excite(0, &pluck(0.12, 0.9));
        let mut buf = [BridgePortOutput::default(); 128];
        bank.render_port(&mut buf);
        assert!(bank.member_level(0) > 1e-3);

        // Retake -> set_stop -> set_wave_speed_ratio -> set_damping -> touch_harmonic -> excite.
        bank.retake(0, 8.0);
        bank.set_stop(0, 0.0, AcousticTermination::Open, Glide::default());
        bank.set_wave_speed_ratio(0, 1.0, Glide { samples: 16, stepped: false });
        bank.set_damping(0, 0.0);
        bank.touch_harmonic(0, 0.5, 0.8, 50.0);
        bank.excite(0, &pluck(0.12, 0.8));
        // Double retake mid-fade exercises bounded declick ramp.
        bank.render_port(&mut buf);
        bank.retake(0, 8.0);
        bank.excite(0, &pluck(0.12, 0.8));
        for _ in 0..20 {
            bank.render_port(&mut buf);
            assert!(buf.iter().all(|p| p.saddle_force_n.is_finite()));
        }
    }

    #[test]
    fn admittance_sweep_stays_finite_and_measures_pitch_and_decay() {
        // Sweep relative peak admittance including 0.3 per GLM's nylon/lively-top note.
        for &rel_y in &[0.005, 0.02, 0.05, 0.10, 0.20, 0.30] {
            let def = steel6_def(rel_y);
            let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
            assert!((bank.peak_relative_admittance() - rel_y).abs() < 1e-2);
            // Excite G3 (196 Hz, right near T(1,1)=195 Hz) and E2 (82.4 Hz, away from T(1,1)).
            for &s in &[0u8, 3u8] {
                bank.reset();
                bank.excite(s, &pluck(0.12, 0.8));
                let mut buf = [BridgePortOutput::default(); 128];
                let mut early = 0.0f64;
                let mut late = 0.0f64;
                for blk in 0..375 {
                    bank.render_port(&mut buf);
                    for p in &buf {
                        assert!(p.saddle_force_n.is_finite());
                        let f2 = f64::from(p.saddle_force_n) * f64::from(p.saddle_force_n);
                        if (4..64).contains(&blk) {
                            early += f2;
                        } else if (300..360).contains(&blk) {
                            late += f2;
                        }
                    }
                }
                assert!(early > 0.0 && late < early, "rel_y={rel_y} s={s}: no decay");
            }
        }
    }

    /// Measure exact partial-1 peak frequency near `expected_hz` via Blackman-Harris windowed DFT
    /// with golden-section refinement (zero external FFT deps).
    fn measure_partial1_hz(samples: &[f32], fs: f64, expected_hz: f64) -> f64 {
        let start = samples.len() / 5;
        let slice = &samples[start..];
        let n = slice.len();
        let mag2 = |f_hz: f64| -> f64 {
            let w_step = 2.0 * PI * f_hz / fs;
            let (mut re, mut im) = (0.0f64, 0.0f64);
            let denom = (n - 1).max(1) as f64;
            for (i, &x) in slice.iter().enumerate() {
                let p = 2.0 * PI * i as f64 / denom;
                let win = 0.35875 - 0.48829 * p.cos() + 0.14128 * (2.0 * p).cos()
                    - 0.01168 * (3.0 * p).cos();
                let xw = f64::from(x) * win;
                let ph = w_step * i as f64;
                re += xw * ph.cos();
                im -= xw * ph.sin();
            }
            re * re + im * im
        };
        let lo_f = expected_hz * 2.0f64.powf(-50.0 / 1200.0);
        let hi_f = expected_hz * 2.0f64.powf(50.0 / 1200.0);
        let steps = 50;
        let mut best_f = expected_hz;
        let mut best_m = -1.0;
        for k in 0..=steps {
            let f = lo_f + (hi_f - lo_f) * (k as f64 / steps as f64);
            let m = mag2(f);
            if m > best_m {
                best_m = m;
                best_f = f;
            }
        }
        let half = (hi_f - lo_f) / steps as f64;
        let (mut a, mut b) = ((best_f - half).max(lo_f), (best_f + half).min(hi_f));
        let phi = 0.618_033_988_75;
        for _ in 0..24 {
            let x1 = b - phi * (b - a);
            let x2 = a + phi * (b - a);
            if mag2(x1) > mag2(x2) {
                b = x2;
            } else {
                a = x1;
            }
        }
        0.5 * (a + b)
    }

    #[test]
    fn rigid_and_coupled_open_and_octave_stops_hold_pitch_within_one_cent() {
        let fs = 48_000.0f32;
        // 1) Rigid bridge (zero stiffness B=0 so fundamental equals ideal f0): all 6 open + octave.
        let mut rigid_def = steel6_def(0.0);
        for m in &mut rigid_def.members {
            m.inharmonicity = 0.0;
        }
        let mut rigid_bank = AcousticBank::prepare(&rigid_def, fs, 128).unwrap();
        let mut port = [BridgePortOutput::default(); 128];
        for s in 0..6u8 {
            for &fret in &[0.0f32, 12.0] {
                rigid_bank.reset();
                rigid_bank.set_stop(
                    s,
                    fret,
                    if fret > 0.0 {
                        AcousticTermination::HardFret
                    } else {
                        AcousticTermination::Open
                    },
                    Glide::default(),
                );
                rigid_bank.excite(s, &pluck(0.12, 0.8));
                let mut sig = Vec::with_capacity(24_000);
                for _ in 0..(24_000 / 128) {
                    rigid_bank.render_port(&mut port);
                    sig.extend(port.iter().map(|p| p.saddle_force_n));
                }
                let expected = open_pitch_hz(&rigid_def.members[s as usize], 440.0)
                    * 2.0f64.powf(f64::from(fret) / 12.0);
                let measured = measure_partial1_hz(&sig, f64::from(fs), expected);
                let cents = 1200.0 * (measured / expected).log2();
                assert!(
                    cents.abs() <= 1.0,
                    "rigid s={s} fret={fret}: expected={expected:.3} Hz measured={measured:.3} Hz ({cents:+.3} cents)"
                );
            }
        }

        // 2) Coupled bridge (rel_y = 0.10): check strings away from T(1,1)=195 Hz (E2, A2, D3, B3, E4).
        let mut coupled_def = steel6_def(0.10);
        for m in &mut coupled_def.members {
            m.inharmonicity = 0.0;
        }
        let mut coupled_bank = AcousticBank::prepare(&coupled_def, fs, 128).unwrap();
        for &s in &[0u8, 1, 2, 4, 5] {
            coupled_bank.reset();
            coupled_bank.excite(s, &pluck(0.12, 0.8));
            let mut sig = Vec::with_capacity(24_000);
            for _ in 0..(24_000 / 128) {
                coupled_bank.render_port(&mut port);
                sig.extend(port.iter().map(|p| p.saddle_force_n));
            }
            let expected = open_pitch_hz(&coupled_def.members[s as usize], 440.0);
            let measured = measure_partial1_hz(&sig, f64::from(fs), expected);
            let cents = 1200.0 * (measured / expected).log2();
            assert!(
                cents.abs() <= 1.0,
                "coupled s={s}: expected={expected:.3} Hz measured={measured:.3} Hz ({cents:+.3} cents)"
            );
        }
    }

    #[test]
    fn bridge_port_readout_has_no_feedback_side_effects() {
        let def = steel6_def(0.15);
        let mut bank_a = AcousticBank::prepare(&def, 48_000.0, 64).unwrap();
        let mut bank_b = AcousticBank::prepare(&def, 48_000.0, 64).unwrap();
        bank_a.excite(0, &pluck(0.12, 0.9));
        bank_b.excite(0, &pluck(0.12, 0.9));
        let mut out_a = [BridgePortOutput::default(); 64];
        let mut out_b = [BridgePortOutput::default(); 64];
        for _ in 0..40 {
            bank_a.render_port(&mut out_a);
            bank_b.render_port(&mut out_b);
            assert_eq!(out_a, out_b);
        }
        assert_eq!(bank_a.energy_snapshot(), bank_b.energy_snapshot());
        assert_eq!(bank_a.member_level(0), bank_b.member_level(0));
    }

    #[test]
    fn codex_tail_is_independent_of_replacement_pitch_and_fades_smoothly() {
        for &with_body in &[false, true] {
            let mut def = steel6_def(if with_body { 0.20 } else { 0.0 });
            if !with_body {
                def.modes.clear();
            }
            let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
            bank.excite(0, &pluck(0.12, 0.9));
            let mut buf = [BridgePortOutput::default(); 128];
            for _ in 0..6 {
                bank.render_port(&mut buf);
            }
            // Low E2 round trip is ~582 samples > 8 ms (384 samples).
            bank.retake(0, 8.0);
            let before = bank.energy_snapshot().string_wave_j;
            assert!(before > 0.0);
            // Changing replacement wave-speed ratio must not alter the fading tail's impedance/energy.
            bank.set_wave_speed_ratio(0, 2.0, Glide::default());
            let after = bank.energy_snapshot().string_wave_j;
            assert_eq!(before, after, "with_body={with_body}: tail energy jumped on bend");
            bank.set_wave_speed_ratio(0, 1.0, Glide::default());

            let mut prev_body = bank.energy_snapshot().body_modes_j;
            let mut last_f = 0.0f32;
            for i in 0..384 {
                bank.render_port(&mut buf[..1]);
                let snap = bank.energy_snapshot();
                assert!(
                    snap.body_modes_j - prev_body <= snap.last_port_work_j + 1e-5 * before + 1e-12,
                    "with_body={with_body} sample {i}: tail broke bridge passivity"
                );
                prev_body = snap.body_modes_j;
                last_f = buf[0].saddle_force_n;
            }
            // At the final fade sample, tail is deactivated and saddle force transitions smoothly
            // with no discontinuity (other strings may still ring sympathetically when with_body).
            assert!(
                !bank.voices[0].tail.is_active(),
                "with_body={with_body}: tail still active after fade"
            );
            if !with_body {
                let end_e = bank.energy_snapshot().string_wave_j;
                assert!(end_e < 1e-4 * before, "rigid: tail did not fade ({end_e}/{before})");
            }
            bank.render_port(&mut buf[..1]);
            let after_f = buf[0].saddle_force_n;
            assert!(
                (after_f - last_f).abs() < 0.05,
                "with_body={with_body}: step at tail removal ({last_f} -> {after_f} N)"
            );
            assert_eq!(bank.energy_snapshot().bridge_resets, 0);
            assert_eq!(bank.energy_snapshot().member_resets, 0);
        }
    }

    #[test]
    fn unison_course_holds_pitch_within_one_cent() {
        let fs = 48_000.0f32;
        let mut b3_clean = steel6_def(0.0).members[4];
        b3_clean.inharmonicity = 0.0;
        let target = open_pitch_hz(&b3_clean, 440.0);
        for &rel in &[0.05, 0.10, 0.20] {
            let mut def = steel6_def(rel);
            def.members = vec![b3_clean, b3_clean];
            def.courses = vec![CourseDef {
                members: [0, 1],
                count: 2,
                primary_member: 0,
                first_fret: 0,
                last_fret: 20,
            }];
            let mut port = [BridgePortOutput::default(); 128];

            // 1) Simultaneous pluck.
            let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
            bank.excite(0, &pluck(0.12, 0.8));
            bank.excite(1, &pluck(0.12, 0.8));
            let mut sig = Vec::with_capacity(48_000);
            for _ in 0..(48_000 / 128) {
                bank.render_port(&mut port);
                sig.extend(port.iter().map(|p| p.saddle_force_n));
            }
            let c_sim = 1200.0 * (measure_partial1_hz(&sig, f64::from(fs), target) / target).log2();

            // 2) Staggered pluck (pair_ms = 2 ms = 96 samples at 48 kHz).
            bank.reset();
            bank.excite(0, &pluck(0.12, 0.8));
            bank.render_port(&mut port[..96]);
            bank.excite(1, &pluck(0.12, 0.8));
            sig.clear();
            for _ in 0..(48_000 / 128) {
                bank.render_port(&mut port);
                sig.extend(port.iter().map(|p| p.saddle_force_n));
            }
            let c_stag =
                1200.0 * (measure_partial1_hz(&sig, f64::from(fs), target) / target).log2();

            // 3) Partner muted (damping = 1.0).
            bank.reset();
            bank.set_damping(1, 1.0);
            bank.excite(0, &pluck(0.12, 0.8));
            sig.clear();
            for _ in 0..(48_000 / 128) {
                bank.render_port(&mut port);
                sig.extend(port.iter().map(|p| p.saddle_force_n));
            }
            let c_muted =
                1200.0 * (measure_partial1_hz(&sig, f64::from(fs), target) / target).log2();

            eprintln!(
                "B3 unison rel={rel:.2}: sim={c_sim:+.2}c  stagger(2ms)={c_stag:+.2}c  muted={c_muted:+.2}c"
            );
            assert!(c_sim.abs() <= 1.0, "unison sim rel={rel}: {c_sim:+.3} cents");
            assert!(c_stag.abs() <= 1.0, "unison stagger rel={rel}: {c_stag:+.3} cents");
            assert!(c_muted.abs() <= 1.0, "unison muted rel={rel}: {c_muted:+.3} cents");
        }
    }

    #[test]
    fn second_onset_scales_with_elapsed_samples_and_finishes_on_time() {
        for rate in [44_100., 48_000., 96_000., 192_000.] {
            let mut bank = AcousticBank::prepare(&steel6_def(0.12), rate, 256).unwrap();
            let end = bank.onset_return as usize;
            let gap = end / 3;
            let mut buf = [BridgePortOutput::default(); 256];
            bank.retake(0, 8.);
            bank.excite(0, &pluck(0.12, 0.8));
            bank.render_port(&mut buf[..gap]);
            bank.retake(0, 8.);
            bank.excite(0, &pluck(0.12, 0.8));
            let mut full = bank.clone();
            full.voices[0].onset_elapsed = u32::MAX;
            full.render_port(&mut buf[..1]);
            bank.render_port(&mut buf[..1]);
            let unscaled = full.voices[0].onset_slots[1].f0;
            assert!(unscaled.abs() > 1e-8);
            let expected = unscaled * (gap as f64 / end as f64);
            assert_eq!(bank.voices[0].onset_slots[1].f0, expected);
            bank.render_port(&mut buf[..end]);
            assert_eq!(bank.onset_remaining, 0);
            assert!(bank.voices[0].onset_slots.iter().all(|s| !s.active));
        }
    }

    #[test]
    fn retake_cancels_pending_arm_and_render_expires_eligibility() {
        let mut b = AcousticBank::prepare(&steel6_def(0.12), 48_000., 64).unwrap();
        b.retake(0, 8.);
        b.excite(0, &pluck(0.12, 0.8));
        assert!(b.voices[0].onset_arm);
        b.retake(0, 8.);
        assert!(!b.voices[0].onset_arm);
        assert!(b.voices[0].onset_retake_eligible);
        b.render_port(&mut [BridgePortOutput::default(); 1]);
        b.excite(0, &pluck(0.12, 0.8));
        assert!(!b.voices[0].onset_arm);
    }

    #[test]
    fn discarded_tail_waits_one_millisecond_and_never_outlasts_the_fade() {
        let def = steel6_def(0.12);
        let mut b = AcousticBank::prepare(&def, 48_000., 128).unwrap();
        let mut out = [BridgePortOutput::default(); 128];
        b.excite(0, &pluck(0.12, 0.8));
        b.render_port(&mut out);
        b.retake(0, 8.);
        b.excite(0, &pluck(0.12, 0.8));

        // At 48 kHz one millisecond is 48 frames. Only a strictly longer
        // gap can start a correction, and a shorter fade caps its duration.
        for (gap, fade_ms, expected) in [(48, 8., 0), (49, 8., 48), (96, 0.5, 24)] {
            let mut bank = b.clone();
            bank.render_port(&mut out[..gap]);
            bank.retake(0, fade_ms);
            assert_eq!(bank.voices[0].retake_force_left, expected);
            assert_eq!(bank.retake_remaining, expected);
            if expected > 0 {
                bank.render_port(&mut out[..expected as usize - 1]);
                assert_eq!(bank.voices[0].retake_force_left, 1);
                bank.render_port(&mut out[..1]);
                assert_eq!(bank.voices[0].retake_force_left, 0);
                assert_eq!(bank.retake_remaining, 0);
            }
        }
    }

    #[test]
    fn overlapping_retake_corrections_are_partition_invariant() {
        for rate in [44_100., 48_000., 88_200., 96_000., 176_400., 192_000.] {
            let def = steel6_def(0.12);
            let run = |sizes: &[usize]| {
                let mut bank = AcousticBank::prepare(&def, rate, 1024).unwrap();
                let mut sizes = sizes.iter().copied().cycle();
                let mut out = Vec::new();
                let mut overlap = false;
                let mut dropped_tail = false;
                let ms = (rate * 0.001).round() as usize;
                for frames in [3 * ms, 2 * ms, 1, 2, 1, ms, ms + 1, 1024] {
                    for s in 0..6 {
                        bank.retake(s, 8.);
                        bank.excite(s, &pluck(0.12, 0.8));
                    }
                    dropped_tail |= bank.retake_remaining > 0;
                    let start = out.len();
                    out.resize(start + frames, BridgePortOutput::default());
                    let mut rest = &mut out[start..];
                    while !rest.is_empty() {
                        let n = sizes.next().unwrap().min(rest.len());
                        bank.render_port(&mut rest[..n]);
                        rest = &mut rest[n..];
                        overlap |= bank.voices[0].onset_slots.iter().all(|slot| slot.active);
                    }
                }
                assert!(overlap && dropped_tail);
                assert_eq!((bank.onset_remaining, bank.retake_remaining), (0, 0));
                assert!(out.iter().all(|p| p.saddle_force_n.is_finite()));
                out
            };
            let reference = run(&[1]);
            for sizes in [&[32][..], &[128], &[7, 1, 127, 256, 3], &[1024]] {
                assert!(run(sizes) == reference, "rate {rate}, spans {sizes:?}");
            }
        }
    }

    #[test]
    fn member_level_and_audio_are_partition_invariant() {
        let def = steel6_def(0.10);
        let run = |sizes: &[usize]| -> (Vec<BridgePortOutput>, [f32; 6]) {
            let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
            for s in 0..6u8 {
                bank.excite(s, &pluck(0.12, 0.8));
            }
            let total = 4_801usize;
            let mut out = vec![BridgePortOutput::default(); total];
            let mut done = 0;
            let mut it = sizes.iter().cycle();
            while done < total {
                let n = (*it.next().unwrap()).min(total - done);
                bank.render_port(&mut out[done..done + n]);
                done += n;
            }
            let mut levels = [0.0f32; 6];
            for s in 0..6 {
                levels[s] = bank.member_level(s as u8);
            }
            (out, levels)
        };
        let (ref_out, ref_lvl) = run(&[1]);
        assert!(ref_lvl[0] > 1e-4);
        for sizes in [&[32usize][..], &[127], &[128], &[7, 1, 60, 128, 3]] {
            let (out, lvl) = run(sizes);
            assert_eq!(out, ref_out, "audio differed for spans {sizes:?}");
            assert_eq!(lvl, ref_lvl, "member_level differed for spans {sizes:?}");
        }
    }

    #[test]
    fn knock_flood_stays_bounded_with_zero_safety_resets() {
        let def = steel6_def(0.10);
        let mut bank = AcousticBank::prepare(&def, 48_000.0, 128).unwrap();
        let mut port = [BridgePortOutput::default(); 1];
        let mut peak_f = 0.0f32;
        let mut peak_v = 0.0f32;
        for i in 0..2000u32 {
            bank.body_knock(&BodyKnock { seed: i, strength: 1.0, brightness: 1.0 });
            bank.render_port(&mut port);
            peak_f = peak_f.max(port[0].saddle_force_n.abs());
            for v in port[0].mode_velocities_mps {
                peak_v = peak_v.max(v.abs());
            }
        }
        assert!(peak_f.is_finite() && peak_f < 25.0, "knock flood peak force {peak_f} N");
        assert!(peak_v.is_finite() && peak_v <= 1.6, "knock flood peak vel {peak_v} m/s");
        assert_eq!(bank.energy_snapshot().bridge_resets, 0);
        assert_eq!(bank.energy_snapshot().member_resets, 0);
    }

    #[test]
    fn report_near_mode_g3_deviation_separately() {
        // Explicit R1a evidence for open G3 (196 Hz) near T(1,1) at 193 Hz and 195 Hz (matched Q=24),
        // separating provisional engineering cases (0.05 steel, 0.08 nylon) from stress (0.20/0.30).
        let fs = 48_000.0f32;
        let target = open_pitch_hz(&steel6_def(0.0).members[3], 440.0);
        for &mode_hz in &[193.0f64, 195.0] {
            for &(rel, label) in
                &[(0.05, "steel-op"), (0.08, "nylon-op"), (0.20, "stress"), (0.30, "stress")]
            {
                let mut def = steel6_def(rel);
                def.members[3].inharmonicity = 0.0;
                // Set T(1,1) (mode index 1) to `mode_hz` at matched Q=24 keeping peak mobility.
                let z_mean =
                    def.members.iter().map(|m| m.wave_impedance_kg_per_s(440.0)).sum::<f64>() / 6.0;
                let y_peak = rel / z_mean;
                def.modes[1].frequency_hz = mode_hz;
                def.modes[1].q = 24.0;
                def.modes[1].effective_mass_kg = 24.0 / (2.0 * PI * mode_hz * y_peak);

                let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
                bank.excite(3, &pluck(0.12, 0.8));
                let mut port = [BridgePortOutput::default(); 128];
                let mut sig = Vec::with_capacity(48_000);
                for _ in 0..(48_000 / 128) {
                    bank.render_port(&mut port);
                    sig.extend(port.iter().map(|p| p.saddle_force_n));
                }
                let measured = measure_partial1_hz(&sig, f64::from(fs), target);
                let cents = 1200.0 * (measured / target).log2();
                eprintln!(
                    "G3 near T(1,1)={mode_hz:.0}Hz Q=24 rel={rel:.2} ({label}): {cents:+.2} cents"
                );
                assert!(measured.is_finite() && cents.is_finite());
            }
        }
    }

    #[test]
    fn short_course_subtracts_first_fret_once() {
        let fs = 48_000.0f32;
        let mut def = steel6_def(0.0);
        // Short 5th-fret course (e.g. banjo drone): open_midi=67 (G4), scale=0.49 m at fret 5.
        def.courses.truncate(1);
        def.members = vec![def.members[5]];
        def.courses[0].first_fret = 5;
        def.courses[0].last_fret = 22;
        def.members[0].open_midi = 67;
        def.members[0].scale_length_m = 0.49;
        def.members[0].inharmonicity = 0.0;

        let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
        assert!((bank.vibrating_length_m(0) - 0.49).abs() < 1e-6);

        // Stopping at first_fret (5.0) is open pitch and full short-course scale length.
        bank.set_stop(0, 5.0, AcousticTermination::Open, Glide::default());
        assert!((bank.vibrating_length_m(0) - 0.49).abs() < 1e-6);
        bank.excite(0, &pluck(0.10, 0.7));
        let mut port = [BridgePortOutput::default(); 128];
        let mut sig = Vec::with_capacity(48_000);
        for _ in 0..(48_000 / 128) {
            bank.render_port(&mut port);
            sig.extend(port.iter().map(|p| p.saddle_force_n));
        }
        let open_hz = open_pitch_hz(&def.members[0], 440.0);
        let open_cents =
            1200.0 * (measure_partial1_hz(&sig, f64::from(fs), open_hz) / open_hz).log2();
        assert!(open_cents.abs() < 1.0, "short course open pitch error: {open_cents:+.3} cents");

        // Stopping at absolute fret 7.0 is +2 semitones above open_midi, not +7.
        bank.reset();
        bank.set_stop(0, 7.0, AcousticTermination::HardFret, Glide::default());
        let expected_len = 0.49 * (-2.0f32 / 12.0).exp2();
        assert!(
            (bank.vibrating_length_m(0) - expected_len).abs() < 1e-5,
            "got {}, expected {expected_len}",
            bank.vibrating_length_m(0)
        );
        bank.excite(0, &pluck(0.10, 0.7));
        sig.clear();
        for _ in 0..(48_000 / 128) {
            bank.render_port(&mut port);
            sig.extend(port.iter().map(|p| p.saddle_force_n));
        }
        let fretted_hz = open_hz * 2.0f64.powf(2.0 / 12.0);
        let fret_cents =
            1200.0 * (measure_partial1_hz(&sig, f64::from(fs), fretted_hz) / fretted_hz).log2();
        assert!(fret_cents.abs() < 1.0, "short course +2st pitch error: {fret_cents:+.3} cents");

        // Stops beyond MAX_ACOUSTIC_FRET are rejected at prepare before rendering.
        let mut out_of_range = def.clone();
        out_of_range.courses[0].first_fret = MAX_ACOUSTIC_FRET + 1;
        out_of_range.courses[0].last_fret = MAX_ACOUSTIC_FRET + 1;
        assert_eq!(
            AcousticBank::prepare(&out_of_range, fs, 128).unwrap_err(),
            BankError::Definition(DefinitionError::Course(0))
        );
    }

    #[test]
    fn contact_time_remains_active_across_strings_and_frets() {
        let fs = 48_000.0f32;
        let def = steel6_def(0.0);
        for contact_ms in [0.25f32, 0.5, 0.75, 1.0] {
            for member in 0..6u8 {
                for fret in [0u8, 7, 12, 20] {
                    let render = |cm: f32| {
                        let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
                        for m in 0..6u8 {
                            bank.set_damping(m, if m == member { 0.0 } else { 1.0 });
                        }
                        if fret > 0 {
                            bank.set_stop(
                                member,
                                f32::from(fret),
                                AcousticTermination::HardFret,
                                Glide::default(),
                            );
                        }
                        bank.excite(
                            member,
                            &AcousticExcitation {
                                position_m: 0.12,
                                strength: 0.8,
                                kind: AcousticExcitationKind::Pick { stiffness: 0.45 },
                                contact_ms: cm,
                                upstroke: false,
                            },
                        );
                        let mut port = [BridgePortOutput::default(); 128];
                        let mut out = Vec::with_capacity(19 * 128);
                        for _ in 0..19 {
                            bank.render_port(&mut port);
                            out.extend(port.iter().map(|p| p.saddle_force_n));
                        }
                        out
                    };
                    let a = render(contact_ms);
                    let b = render(2.0);
                    let max_diff =
                        a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
                    assert!(
                        max_diff > 1e-4,
                        "contact_ms={contact_ms} saturated against 2.0 ms on member={member} fret={fret} (max_diff={max_diff:.2e})"
                    );
                }
            }
        }
    }

    #[test]
    fn stiffness_monotonically_raises_high_band_energy_at_fixed_contact() {
        let fs = 48_000.0f32;
        let mut def = steel6_def(0.0);
        // Plain treble string with realistic high-band decay and zero dispersion so the test
        // isolates excitation brightness cleanly from loop decay and filter startup transients.
        def.members[4].t60_high_s = 2.5;
        def.members[4].inharmonicity = 0.0;
        let measure_band_db = |stiffness: f32, lo_hz: f64, hi_hz: f64| -> f64 {
            let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
            for m in 0..6u8 {
                bank.set_damping(m, if m == 4 { 0.0 } else { 1.0 });
            }
            bank.excite(
                4,
                &AcousticExcitation {
                    position_m: 0.12,
                    strength: 0.85,
                    kind: AcousticExcitationKind::Pick { stiffness },
                    contact_ms: 1.0,
                    upstroke: false,
                },
            );
            let mut port = [BridgePortOutput::default(); 128];
            let mut sig = Vec::with_capacity(8192);
            for _ in 0..64 {
                bank.render_port(&mut port);
                sig.extend(port.iter().map(|p| f64::from(p.saddle_force_n)));
            }
            let seg = &sig[2048..6144];
            let n = seg.len();
            let mut band_p = 0.0f64;
            let mut tot_p = 0.0f64;
            let df = f64::from(fs) / n as f64;
            let k_min = (80.0 / df).ceil() as usize;
            let k_max = (10_000.0 / df).floor() as usize;
            for k in k_min..=k_max {
                let w = 2.0 * PI * k as f64 / n as f64;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, &x) in seg.iter().enumerate() {
                    let win = 0.5 * (1.0 - (2.0 * PI * i as f64 / (n - 1) as f64).cos());
                    let (sn, cs) = (w * i as f64).sin_cos();
                    re += x * win * cs;
                    im += x * win * sn;
                }
                let p = re * re + im * im;
                tot_p += p;
                let f = k as f64 * df;
                if f >= lo_hz && f < hi_hz {
                    band_p += p;
                }
            }
            10.0 * (band_p.max(1e-24) / tot_p.max(1e-24)).log10()
        };

        let mid_soft = measure_band_db(0.1, 3000.0, 6000.0);
        let mid_med = measure_band_db(0.5, 3000.0, 6000.0);
        let mid_hard = measure_band_db(0.9, 3000.0, 6000.0);
        assert!(
            mid_med > mid_soft + 2.0 && mid_hard > mid_med + 2.0,
            "3-6 kHz should rise monotonically with stiffness at 1 ms contact: {mid_soft:.2} / {mid_med:.2} / {mid_hard:.2} dB"
        );

        let hi_soft = measure_band_db(0.1, 6000.0, 10_000.0);
        let hi_med = measure_band_db(0.5, 6000.0, 10_000.0);
        let hi_hard = measure_band_db(0.9, 6000.0, 10_000.0);
        assert!(
            hi_med > hi_soft + 2.0 && hi_hard > hi_med + 2.0,
            "6-10 kHz should rise monotonically with stiffness at 1 ms contact: {hi_soft:.2} / {hi_med:.2} / {hi_hard:.2} dB"
        );
    }

    #[test]
    fn periodic_laplace_pluck_preserves_zero_mean_and_harmonic_nodes() {
        // Exact Fourier property: for any width w > 0, periodic_laplace_pluck has zero mean
        // and zero cosine projection at harmonic n when u0 = 1/n.
        let n_grid = 2048usize;
        for &w in &[0.005f32, 0.05, 0.25, 0.45] {
            for &node in &[2usize, 3, 4] {
                let u0 = 1.0 / node as f32;
                let mut sum = 0.0f64;
                let mut proj_n = 0.0f64;
                let mut proj_prev = 0.0f64;
                for i in 0..n_grid {
                    let u = (i as f32 + 0.5) / n_grid as f32;
                    let v = f64::from(periodic_laplace_pluck(u, u0, w));
                    sum += v;
                    proj_n += v * (PI * node as f64 * f64::from(u)).cos();
                    proj_prev += v * (PI * (node - 1) as f64 * f64::from(u)).cos();
                }
                let mean = sum / n_grid as f64;
                assert!(mean.abs() < 1e-4, "w={w} node={node} mean={mean:.2e}");
                let ratio_db =
                    20.0 * (proj_n.abs().max(1e-15) / proj_prev.abs().max(1e-15)).log10();
                assert!(
                    ratio_db < -60.0,
                    "w={w} node={node} expected exact harmonic node, got {ratio_db:.2} dB"
                );
            }
        }
    }

    #[test]
    fn excitation_spectrum_is_consistent_across_sample_rates() {
        let def = steel6_def(0.0);
        let measure_mid_ratio = |fs: f32| -> f64 {
            let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
            for m in 0..6u8 {
                bank.set_damping(m, if m == 2 { 0.0 } else { 1.0 });
            }
            bank.excite(
                2,
                &AcousticExcitation {
                    position_m: 0.12,
                    strength: 0.85,
                    kind: AcousticExcitationKind::Pick { stiffness: 0.45 },
                    contact_ms: 1.0,
                    upstroke: false,
                },
            );
            let n_tot = (0.18 * f64::from(fs)) as usize;
            let mut port = [BridgePortOutput::default(); 128];
            let mut sig = Vec::with_capacity(n_tot + 128);
            while sig.len() < n_tot {
                bank.render_port(&mut port);
                sig.extend(port.iter().map(|p| f64::from(p.saddle_force_n)));
            }
            let i0 = (0.04 * f64::from(fs)) as usize;
            let i1 = (0.16 * f64::from(fs)) as usize;
            let seg = &sig[i0..i1];
            let n = seg.len();
            let mut p_lo = 0.0f64;
            let mut p_hi = 0.0f64;
            let df = f64::from(fs) / n as f64;
            let k_min = (80.0 / df).ceil() as usize;
            let k_max = (6000.0 / df).floor() as usize;
            for k in k_min..=k_max {
                let f = k as f64 * df;
                if !(80.0..500.0).contains(&f) && !(1500.0..4000.0).contains(&f) {
                    continue;
                }
                let w = 2.0 * PI * k as f64 / n as f64;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, &x) in seg.iter().enumerate() {
                    let win = 0.5 * (1.0 - (2.0 * PI * i as f64 / (n - 1) as f64).cos());
                    let (sn, cs) = (w * i as f64).sin_cos();
                    re += x * win * cs;
                    im += x * win * sn;
                }
                let p = re * re + im * im;
                if f < 500.0 {
                    p_lo += p;
                } else {
                    p_hi += p;
                }
            }
            10.0 * (p_hi.max(1e-24) / p_lo.max(1e-24)).log10()
        };

        let r44 = measure_mid_ratio(44_100.0);
        let r48 = measure_mid_ratio(48_000.0);
        let r96 = measure_mid_ratio(96_000.0);
        let r192 = measure_mid_ratio(192_000.0);
        for (rate, val) in [(44_100, r44), (96_000, r96), (192_000, r192)] {
            assert!(
                (val - r48).abs() < 1.5,
                "1.5-4 kHz / 80-500 Hz ratio drifted at {rate} Hz: {val:.2} vs 48 kHz {r48:.2} dB"
            );
        }
    }

    #[test]
    fn periodic_laplace_recurrence_matches_point_eval() {
        let mut line = DelayLine::new(512);
        for &(u0, w) in &[(0.185f32, 0.08f32), (0.185, 0.008), (0.5, 0.25), (0.82, 0.04)] {
            let k = PeriodicLaplaceKernel::new(u0, w);
            for &(u_start, du, len) in &[
                (0.005f32, 0.005f32, 199usize),
                (0.992f32, -0.005f32, 198usize),
                (0.05f32, 0.004f32, 20usize),
                (0.70f32, 0.004f32, 30usize),
            ] {
                let mut ref_sum = 0.0f32;
                line.clear();
                k.add_segment(&mut line, 1, len, u_start, du, 1.35, -0.07);
                for i in 0..len {
                    let u = u_start + i as f32 * du;
                    let ev = k.eval(u);
                    ref_sum += ev;
                    let got = line.get(1 + i);
                    let expected = 1.35 * ev - 0.07;
                    assert!(
                        (got - expected).abs() < 1e-4,
                        "u0={u0} w={w} i={i} u={u}: got {got} vs expected {expected}"
                    );
                }
                let got_sum = k.sum_segment(u_start, du, len);
                assert!(
                    (got_sum - ref_sum).abs() < 1e-3,
                    "u0={u0} w={w} sum mismatch: got {got_sum} vs ref {ref_sum}"
                );
            }
        }
    }

    #[test]
    fn palm_mute_is_uniform_across_neck_monotonic_and_pitch_stable() {
        let def = steel6_def(0.0);
        let fs = 48_000.0f32;
        let render = |member: u8, fret: u8, palm: f32, pos_m: f32| -> Vec<f32> {
            let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
            if fret > 0 {
                bank.set_stop(
                    member,
                    f32::from(fret),
                    AcousticTermination::HardFret,
                    Glide::default(),
                );
            }
            if palm > 0.0 {
                bank.set_palm_mute(member, palm, pos_m);
            }
            bank.excite(member, &pluck(0.10, 0.8));
            let n_total = (0.30 * f64::from(fs)) as usize;
            let mut port = [BridgePortOutput::default(); 128];
            let mut out = Vec::with_capacity(n_total + 128);
            while out.len() < n_total {
                bank.render_port(&mut port);
                out.extend(port.iter().map(|p| p.saddle_force_n));
            }
            out.truncate(n_total);
            out
        };
        let rms_window = |sig: &[f32], t0_s: f64, t1_s: f64| -> f64 {
            let i0 = (t0_s * f64::from(fs)) as usize;
            let i1 = (t1_s * f64::from(fs)) as usize;
            let s = &sig[i0..i1];
            (s.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>() / s.len() as f64)
                .sqrt()
                .max(1e-18)
        };

        let cases = [(0u8, 0u8), (1, 0), (2, 5), (3, 0), (4, 12), (5, 12)];
        let mut att50_min = f64::INFINITY;
        let mut att50_max = f64::NEG_INFINITY;
        for (member, fret) in cases {
            let mdef = &def.members[member as usize];
            let f_exp = open_pitch_hz(mdef, 440.0) * 2.0f64.powf(f64::from(fret) / 12.0);
            let s0 = render(member, fret, 0.0, 0.015);
            let s5 = render(member, fret, 0.5, 0.015);
            let s1 = render(member, fret, 1.0, 0.015);

            let r0 = rms_window(&s0, 0.20, 0.25);
            let r5 = rms_window(&s5, 0.20, 0.25);
            let r1 = rms_window(&s1, 0.20, 0.25);
            let att50 = 20.0 * (r0 / r5).log10();
            let att100 = 20.0 * (r0 / r1).log10();
            att50_min = att50_min.min(att50);
            att50_max = att50_max.max(att50);
            assert!(
                (14.0..=28.0).contains(&att50),
                "member={member} fret={fret}: palm 0.5 attenuation {att50:.2} dB outside 14..28 dB"
            );
            assert!(
                att100 > att50 + 25.0,
                "member={member} fret={fret}: palm 1.0 ({att100:.2} dB) must strictly exceed palm 0.5 ({att50:.2} dB)"
            );

            let n_pitch = (0.15 * f64::from(fs)) as usize;
            let f0 = measure_partial1_hz(&s0[..n_pitch], f64::from(fs), f_exp);
            let f5 = measure_partial1_hz(&s5[..n_pitch], f64::from(fs), f_exp);
            let f1 = measure_partial1_hz(&s1[..n_pitch], f64::from(fs), f_exp);
            let c5 = 1200.0 * (f5 / f0).log2();
            let c1 = 1200.0 * (f1 / f0).log2();
            assert!(
                c5.abs() <= 1.0,
                "member={member} fret={fret}: palm 0.5 pitch shift {c5:+.2} c exceeds 1.0 c"
            );
            assert!(
                c1.abs() <= 3.0,
                "member={member} fret={fret}: palm 1.0 pitch shift {c1:+.2} c exceeds 3.0 c"
            );
        }
        assert!(
            att50_max - att50_min <= 8.0,
            "palm 0.5 spread across neck too wide: {att50_min:.2}..{att50_max:.2} dB"
        );

        // Moving the palm further from the saddle increases damping monotonically.
        let near = render(0, 0, 0.5, 0.008);
        let far = render(0, 0, 0.5, 0.040);
        let r_near = rms_window(&near, 0.20, 0.25);
        let r_far = rms_window(&far, 0.20, 0.25);
        assert!(
            20.0 * (r_near / r_far).log10() > 4.0,
            "palm further from saddle should damp more: near={r_near:.4} far={r_far:.4}"
        );
    }

    #[test]
    fn palm_mute_is_passive_sample_rate_consistent_and_reversible() {
        let def_coupled = steel6_def(0.10);
        for &palm in &[0.5f32, 1.0] {
            let mut bank = AcousticBank::prepare(&def_coupled, 48_000.0, 128).unwrap();
            for m in 0..6u8 {
                bank.set_palm_mute(m, palm, 0.015);
            }
            // Non-finite inputs must be ignored without corrupting state.
            bank.set_palm_mute(0, f32::NAN, 0.015);
            bank.set_palm_mute(0, palm, f32::INFINITY);
            bank.excite(0, &pluck(0.10, 0.9));
            bank.excite(4, &pluck(0.08, 0.8));
            let mut port = [BridgePortOutput::default(); 128];
            for _ in 0..120 {
                bank.render_port(&mut port);
                let e = bank.energy_snapshot();
                assert!(
                    e.last_port_work_j <= e.last_dissipation_j + 1e-6,
                    "palm={palm}: port work {} exceeded dissipation {}",
                    e.last_port_work_j,
                    e.last_dissipation_j
                );
                assert_eq!(e.bridge_resets, 0);
                assert_eq!(e.member_resets, 0);
            }
        }

        // Setting palm mute back to 0.0 restores exact unmuted decay.
        let def = steel6_def(0.0);
        let measure_att = |fs: f32, toggle_off: bool| -> f64 {
            let run = |palm: f32, clear: bool| -> f64 {
                let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
                if palm > 0.0 {
                    bank.set_palm_mute(2, palm, 0.015);
                }
                if clear {
                    bank.set_palm_mute(2, 0.0, 0.015);
                }
                bank.excite(2, &pluck(0.10, 0.8));
                let n_tot = (0.26 * f64::from(fs)) as usize;
                let mut port = [BridgePortOutput::default(); 128];
                let mut sig = Vec::with_capacity(n_tot + 128);
                while sig.len() < n_tot {
                    bank.render_port(&mut port);
                    sig.extend(port.iter().map(|p| f64::from(p.saddle_force_n)));
                }
                let i0 = (0.20 * f64::from(fs)) as usize;
                let i1 = (0.25 * f64::from(fs)) as usize;
                let seg = &sig[i0..i1];
                (seg.iter().map(|x| x * x).sum::<f64>() / seg.len() as f64).sqrt().max(1e-18)
            };
            let r0 = run(0.0, false);
            let r1 = run(0.5, toggle_off);
            20.0 * (r0 / r1).log10()
        };

        let cleared_diff = measure_att(48_000.0, true).abs();
        assert!(cleared_diff < 0.01, "clearing palm mute left {cleared_diff:.4} dB residual");

        let att48 = measure_att(48_000.0, false);
        for &fs in &[44_100.0f32, 96_000.0, 192_000.0] {
            let att = measure_att(fs, false);
            assert!(
                (att - att48).abs() < 1.5,
                "palm 0.5 attenuation drifted at {fs} Hz: {att:.2} vs 48 kHz {att48:.2} dB"
            );
        }
    }

    #[test]
    fn bass_dispersion_uses_eight_stages_and_holds_low_e_partial_stretch() {
        let def = steel6_def(0.0);
        let fs = 48_000.0f32;
        let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();

        // Bass strings (E2, A2, D3 < 160 Hz at A4=440) take 8 stages; treble strings keep 4.
        for s in 0..3 {
            assert_eq!(bank.voices[s].disp_design.stages, BASS_DISPERSION_STAGES);
        }
        for s in 3..6 {
            assert_eq!(bank.voices[s].disp_design.stages, MAX_DISPERSION_STAGES);
        }

        // Stage count stays fixed across reference-pitch, fret, and bend changes.
        bank.set_reference_hz(466.0);
        bank.set_stop(0, 12.0, AcousticTermination::HardFret, Glide::default());
        bank.set_wave_speed_ratio(0, 1.15, Glide::default());
        let mut block = [BridgePortOutput::default(); 128];
        bank.render_port(&mut block);
        assert_eq!(bank.voices[0].disp_design.stages, BASS_DISPERSION_STAGES);

        bank.set_reference_hz(415.0);
        bank.set_stop(3, 0.0, AcousticTermination::Open, Glide::default());
        bank.set_wave_speed_ratio(3, 0.85, Glide::default());
        bank.render_port(&mut block);
        assert_eq!(bank.voices[3].disp_design.stages, MAX_DISPERSION_STAGES);

        // Rendered open E2 partial 5 error stays well below the ~1.6 c overshoot of 4 stages.
        let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
        bank.excite(0, &pluck(0.03, 0.8));
        let n_tot = (0.45 * f64::from(fs)) as usize;
        let mut sig = Vec::with_capacity(n_tot + 128);
        while sig.len() < n_tot {
            bank.render_port(&mut block);
            sig.extend(block.iter().map(|p| p.saddle_force_n));
        }
        sig.truncate(n_tot);
        let m0 = &def.members[0];
        let b = f64::from(m0.inharmonicity);
        let f1_nom = open_pitch_hz(m0, 440.0);
        let f1 = measure_partial1_hz(&sig, f64::from(fs), f1_nom);
        let f5_ideal = 5.0 * f1 * ((1.0 + 25.0 * b) / (1.0 + b)).sqrt();
        let f5 = measure_partial1_hz(&sig, f64::from(fs), f5_ideal);
        let err_c = 1200.0 * (f5 / f5_ideal).log2();
        assert!(
            err_c.abs() <= 1.0,
            "open E2 partial-5 error {err_c:+.2} c exceeds 1.0 c (f5={f5:.2} vs ideal {f5_ideal:.2})"
        );
    }

    #[test]
    fn long_tail_silence_and_re_excitation_are_block_invariant_and_subnormal_free() {
        let def = steel6_def(0.05);
        let fs = 48_000.0f32;
        let damp_at = 24_000usize;
        let re_excite_at = 168_000usize;
        let total = 192_000usize;
        let checkpoints = [24_000usize, 48_000, 96_000, 144_000, 168_000, 192_000];

        let run_schedule = |blocks: &[usize]| {
            let max_blk = *blocks.iter().max().unwrap();
            let mut bank = AcousticBank::prepare(&def, fs, max_blk).unwrap();
            let mut port = Vec::with_capacity(total);
            let mut cp_silent = Vec::new();
            let mut cp_levels = Vec::new();
            let mut cp_energy = Vec::new();
            let mut t = 0usize;
            let mut bi = 0usize;
            let mut cpi = 0usize;
            let mut damped = false;
            let mut re_excited = false;
            let mut damp_e0 = 0.0f64;
            let mut win_sum = 0.0f64;
            let mut win_count = 0usize;
            let mut win_prev = f64::MAX;

            for s in 0..6u8 {
                bank.excite(s, &pluck(0.12, 0.8));
            }
            bank.body_knock(&BodyKnock { seed: 67, strength: 0.6, brightness: 0.5 });

            let mut buf = vec![BridgePortOutput::default(); max_blk];
            while t < total {
                if !damped && t == damp_at {
                    for s in 0..6u8 {
                        bank.set_damping(s, 1.0);
                    }
                    damped = true;
                    damp_e0 = bank.energy_snapshot().total_observable_j();
                }
                if !re_excited && t == re_excite_at {
                    for s in 0..6u8 {
                        bank.set_damping(s, 0.0);
                    }
                    bank.excite(0, &pluck(0.12, 0.8));
                    re_excited = true;
                }
                let next_event = if t < damp_at {
                    damp_at
                } else if t < re_excite_at {
                    re_excite_at
                } else {
                    total
                };
                let next_cp = if cpi < checkpoints.len() { checkpoints[cpi] } else { total };
                let step = blocks[bi % blocks.len()].min(next_event - t).min(next_cp - t).max(1);
                bi += 1;
                bank.render_port(&mut buf[..step]);
                port.extend_from_slice(&buf[..step]);
                t += step;

                if damped && !re_excited {
                    let e = bank.energy_snapshot().total_observable_j();
                    assert!(
                        e <= 1.25 * damp_e0 + 1e-12,
                        "observable energy overshot post-damp baseline at t={t}: {e:e} > {damp_e0:e}"
                    );
                    win_sum += e * step as f64;
                    win_count += step;
                    if win_count >= 4_800 {
                        let avg = win_sum / win_count as f64;
                        assert!(
                            avg <= win_prev + 1e-5 * damp_e0 + 1e-12,
                            "windowed passive energy grew at t={t}: {win_prev:e} -> {avg:e}"
                        );
                        win_prev = avg;
                        win_sum = 0.0;
                        win_count = 0;
                    }
                }

                if cpi < checkpoints.len() && t == checkpoints[cpi] {
                    cp_silent.push(bank.is_silent());
                    let lvls: [f32; 6] = std::array::from_fn(|s| bank.member_level(s as u8));
                    cp_levels.push(lvls);
                    cp_energy.push(bank.energy_snapshot().total_observable_j());
                    cpi += 1;
                }
            }
            (port, cp_silent, cp_levels, cp_energy, bank.asleep)
        };

        let (ref_port, ref_silent, ref_levels, ref_energy, _) = run_schedule(&[128]);
        assert!(!ref_silent[0], "must still sound at 0.5 s");
        assert!(ref_silent[3], "must reach -120 dBFS silence by 3.0 s damped");
        assert_eq!(
            ref_energy[4], 0.0,
            "damped tail must reach exact-zero sleep before re-excitation at 3.5 s"
        );
        assert!(!ref_silent[5], "re-excitation at 3.5 s must sound cleanly");

        for frame in &ref_port {
            assert!(
                !frame.saddle_force_n.is_subnormal(),
                "subnormal saddle_force_n: {:e}",
                frame.saddle_force_n
            );
            for &mv in &frame.mode_velocities_mps[..usize::from(frame.active_modes)] {
                assert!(!mv.is_subnormal(), "subnormal mode_velocity: {:e}", mv);
            }
        }

        for sched in [&[1usize][..], &[17], &[31], &[512], &[7, 128, 3, 64, 19, 256, 1, 95]] {
            let (port, silent, levels, energy, _) = run_schedule(sched);
            assert_eq!(port, ref_port, "BridgePortOutput differed for block schedule {sched:?}");
            assert_eq!(silent, ref_silent, "is_silent differed for block schedule {sched:?}");
            assert_eq!(levels, ref_levels, "member_level differed for block schedule {sched:?}");
            assert_eq!(energy, ref_energy, "energy differed for block schedule {sched:?}");
        }
    }

    #[test]
    fn re_excitation_across_silence_and_sleep_boundaries_has_no_cutoff() {
        for fs in [44_100., 48_000., 88_200., 96_000., 192_000.] {
            check_re_excitation(fs);
        }
    }

    fn check_re_excitation(fs: f32) {
        let def = steel6_def(0.05);
        let mut bank = AcousticBank::prepare(&def, fs, 64).unwrap();
        bank.excite(0, &pluck(0.12, 0.8));
        let mut one = [BridgePortOutput::default(); 1];
        for _ in 0..(fs * 0.1) as usize {
            bank.render_port(&mut one);
        }
        for s in 0..6u8 {
            bank.set_damping(s, 1.0);
        }

        let mut before_silent: Option<AcousticBank> = None;
        let mut after_silent: Option<AcousticBank> = None;
        let mut before_asleep: Option<AcousticBank> = None;
        let mut after_asleep: Option<AcousticBank> = None;

        for _ in 0..(fs * 5.) as usize {
            let prev_silent = bank.is_silent();
            let prev_asleep = bank.asleep;
            let prev_clone = if (!prev_silent && before_silent.is_none())
                || bank.quiet_samples + 1 == bank.sleep_threshold_samples
            {
                Some(bank.clone())
            } else {
                None
            };
            bank.render_port(&mut one);
            if !prev_silent && bank.is_silent() && before_silent.is_none() {
                before_silent = prev_clone.clone();
                after_silent = Some(bank.clone());
            }
            if !prev_asleep && bank.asleep && before_asleep.is_none() {
                before_asleep = prev_clone;
                after_asleep = Some(bank.clone());
                break;
            }
        }

        let mut b1 = before_silent.expect("bank should cross is_silent boundary");
        let mut b2 = after_silent.expect("bank should enter is_silent");
        let render_attack = |b: &mut AcousticBank| {
            b.set_damping(0, 0.0);
            b.excite(0, &pluck(0.12, 0.8));
            let mut out = vec![BridgePortOutput::default(); (fs * 0.5) as usize];
            for chunk in out.chunks_mut(64) {
                b.render_port(chunk);
            }
            out
        };
        let a1 = render_attack(&mut b1);
        let a2 = render_attack(&mut b2);
        let max_silent_diff = a1
            .iter()
            .zip(&a2)
            .map(|(x, y)| (x.saddle_force_n - y.saddle_force_n).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_silent_diff < 1e-5,
            "re-excitation across is_silent boundary differed by {max_silent_diff:e}"
        );

        let mut s1 = before_asleep.expect("bank should cross asleep boundary");
        let mut s2 = after_asleep.expect("bank should enter asleep");
        assert_eq!(s2.energy_snapshot().total_observable_j(), 0.0);
        // Once asleep, every subsequent sample before re-excitation leaves identical zero state.
        let mut s3 = s2.clone();
        s3.render_port(&mut one);
        assert_eq!(s3.energy_snapshot().total_observable_j(), 0.0);
        let sa1 = render_attack(&mut s1);
        let sa2 = render_attack(&mut s2);
        let sa3 = render_attack(&mut s3);
        let peak_force = sa2.iter().map(|x| x.saddle_force_n.abs()).fold(1.0e-6f32, f32::max);
        // A small residual can tip f32 rounding on later traversals. Check the
        // initial period separately and bound both spikes and sustained error.
        let first_period =
            (fs / s2.voices[0].current_freq_hz(s2.reference_hz) as f32).ceil() as usize;
        let mut attack_peak = 0.0f32;
        let mut max_error = 0.0f32;
        let mut squared_error = 0.0f64;
        for (i, (a, b)) in sa1.iter().zip(&sa2).enumerate() {
            let error = (a.saddle_force_n - b.saddle_force_n).abs() / peak_force;
            if i < first_period {
                attack_peak = attack_peak.max(error);
            }
            max_error = max_error.max(error);
            squared_error += f64::from(error).powi(2);
        }
        let rms = (squared_error / sa1.len() as f64).sqrt();
        assert!(
            attack_peak < 1e-6 && max_error < 32.0 * f32::EPSILON && rms < 1e-6,
            "{fs} Hz relative sleep error: first period {attack_peak:e}, peak {max_error:e}, RMS {rms:e}"
        );
        assert_eq!(sa2, sa3, "re-excitation after sleep must remain bit-identical");
    }

    #[test]
    fn chunked_damping_ramp_is_block_invariant_passive_and_snaps_silent_voices() {
        let fs = 48_000.0f32;
        let def = steel6_def(0.10);

        // 1) Silent voices snap damping immediately without entering a ramp (even while a
        //    retake tail is fading out independently).
        let mut snap_bank = AcousticBank::prepare(&def, fs, 128).unwrap();
        let mut block = [BridgePortOutput::default(); 128];
        snap_bank.render_port(&mut block);
        assert!(snap_bank.asleep);
        let bridge_before = snap_bank.voices[0].bridge_delay;
        let fold_before = snap_bank.voices[0].fold_delay;
        let loss_before = snap_bank.voices[0].loss_delay;
        snap_bank.set_damping(0, 0.85);
        assert!(
            (snap_bank.voices[0].damping_cur - 0.85).abs() < 1e-6,
            "silent voice should snap damping_cur immediately"
        );
        snap_bank.render_port(&mut block);
        assert!(snap_bank.asleep, "damping a silent voice must not wake the bank");
        assert_eq!(
            snap_bank.voices[0].bridge_delay, bridge_before,
            "solo damping must not recompute bridge_delay"
        );
        assert_eq!(
            snap_bank.voices[0].fold_delay, fold_before,
            "solo damping must not recompute fold_delay"
        );
        assert_ne!(
            snap_bank.voices[0].loss_delay, loss_before,
            "damping change must refresh loss_delay"
        );

        // Retake clears the main voice while leaving its tail active; un-damping must still snap.
        snap_bank.set_damping(0, 0.0);
        snap_bank.excite(0, &pluck(0.12, 0.8));
        snap_bank.render_port(&mut block);
        snap_bank.set_damping(0, 0.85);
        snap_bank.render_port(&mut block); // mid-ramp on sounding voice
        assert!(snap_bank.voices[0].damping_cur > 0.0 && snap_bank.voices[0].damping_cur < 0.85);
        snap_bank.retake(0, 12.0);
        assert!(snap_bank.voices[0].tail.is_active());
        snap_bank.set_damping(0, 0.0);
        assert!(
            snap_bank.voices[0].damping_cur.abs() < 1e-6,
            "main voice cleared by retake should snap damping_cur to 0.0 immediately"
        );

        // 2) Simultaneous chord release + mid-ramp reversal + re-mute: bit-identical across
        //    block partitions, zero subnormals, and passive windowed energy.
        let run_scenario = |blocks: &[usize]| -> (Vec<BridgePortOutput>, Vec<f64>) {
            let max_b = *blocks.iter().max().unwrap();
            let mut bank = AcousticBank::prepare(&def, fs, max_b).unwrap();
            for s in 0..6u8 {
                bank.excite(s, &pluck(0.12, 0.75));
            }
            // Total 14_400 samples (300 ms):
            //   0..2400: ring
            //   2400: damp all 6 -> 0.85
            //   2592 (4 ms into ramp): reverse all 6 -> 0.0
            //   3600: re-damp all 6 -> 0.90
            //   3600..14400: decay
            let events: &[(usize, f32)] = &[(2400, 0.85), (2592, 0.0), (3600, 0.90)];
            let total = 14_400usize;
            let mut out = vec![BridgePortOutput::default(); total];
            let mut energies = Vec::new();
            let mut next_e_pos = 3600usize;
            let mut pos = 0usize;
            let mut bi = 0usize;
            let mut ev_idx = 0usize;
            while pos < total {
                while ev_idx < events.len() && events[ev_idx].0 == pos {
                    for s in 0..6u8 {
                        bank.set_damping(s, events[ev_idx].1);
                    }
                    ev_idx += 1;
                }
                let next_ev = if ev_idx < events.len() { events[ev_idx].0 } else { total };
                let step = blocks[bi % blocks.len()].min(next_ev - pos);
                bi += 1;
                bank.render_port(&mut out[pos..pos + step]);
                pos += step;
                if pos >= next_e_pos {
                    energies.push(bank.energy_snapshot().total_observable_j());
                    next_e_pos += 1280;
                }
            }
            (out, energies)
        };

        let (ref_out, ref_e) = run_scenario(&[128]);
        for &(label, pat) in &[
            ("1", &[1usize][..]),
            ("17", &[17][..]),
            ("31", &[31][..]),
            ("512", &[512][..]),
            ("irregular", &[1, 7, 32, 31, 65, 19, 128][..]),
        ] {
            let (cand, _) = run_scenario(pat);
            assert_eq!(ref_out, cand, "chunked damping ramp diverged for block pattern {label}");
        }
        assert!(
            !ref_out.iter().any(|p| p.saddle_force_n.is_subnormal()),
            "damping ramp produced subnormal saddle forces"
        );
        // Passive decay after the final 0.90 damp onset at sample 3600 (windowed energy check).
        assert!(ref_e.len() >= 4);
        for w in ref_e.windows(2) {
            assert!(
                w[1] <= w[0] * (1.0 + 1e-4) + 1e-18,
                "energy grew during damped release: {:.6e} -> {:.6e}",
                w[0],
                w[1]
            );
        }
        assert!(
            *ref_e.last().unwrap() < ref_e[0] * 1e-2,
            "damped chord should decay strongly: start={:.3e}, end={:.3e}",
            ref_e[0],
            ref_e.last().unwrap()
        );
    }

    #[test]
    fn unison_damping_ramp_updates_partner_bridge_delay_and_holds_pitch() {
        let fs = 48_000.0f32;
        let mut b3_clean = steel6_def(0.0).members[4];
        b3_clean.inharmonicity = 0.0;
        let target = open_pitch_hz(&b3_clean, 440.0);

        let mut def = steel6_def(0.20);
        def.members = vec![b3_clean, b3_clean];
        def.courses = vec![CourseDef {
            members: [0, 1],
            count: 2,
            primary_member: 0,
            first_fret: 0,
            last_fret: 20,
        }];

        // Reference single-string bridge delay when partner is fully damped.
        let mut single_ref = AcousticBank::prepare(&def, fs, 128).unwrap();
        single_ref.set_damping(1, 1.0);
        single_ref.render_port(&mut [BridgePortOutput::default(); 16]);
        let expected_single_bd = single_ref.voices[0].bridge_delay;

        // Excite both unison members, let ring briefly, then damp partner (member 1) mid-note
        // while member 0 continues ringing.
        let run = |block_len: usize| -> (Vec<BridgePortOutput>, f32, f32) {
            let mut bank = AcousticBank::prepare(&def, fs, block_len).unwrap();
            let bd_both = bank.voices[0].bridge_delay;
            bank.excite(0, &pluck(0.12, 0.8));
            bank.excite(1, &pluck(0.12, 0.8));

            let pre = 2400usize;
            let post = 48_000usize;
            let mut out = vec![BridgePortOutput::default(); pre + post];
            let mut pos = 0usize;
            while pos < pre {
                let n = block_len.min(pre - pos);
                bank.render_port(&mut out[pos..pos + n]);
                pos += n;
            }
            bank.set_damping(1, 1.0);
            while pos < pre + post {
                let n = block_len.min(pre + post - pos);
                bank.render_port(&mut out[pos..pos + n]);
                pos += n;
            }
            (out, bd_both, bank.voices[0].bridge_delay)
        };

        let (out_128, bd_both, bd_after) = run(128);
        let (out_31, _, _) = run(31);
        assert_eq!(out_128, out_31, "unison damping ramp must be block-size invariant");
        assert!(
            (bd_both - expected_single_bd).abs() > 1e-4,
            "test requires nonzero unison bridge loading shift"
        );
        assert!(
            (bd_after - expected_single_bd).abs() < 1e-6,
            "partner bridge_delay must track damped unison partner: got {bd_after}, expected {expected_single_bd}"
        );

        // Measure pitch of undamped member 0 after member 1 has decayed away.
        let tail_sig: Vec<f32> = out_128[2400 + 9600..].iter().map(|p| p.saddle_force_n).collect();
        let cents =
            1200.0 * (measure_partial1_hz(&tail_sig, f64::from(fs), target) / target).log2();
        assert!(
            cents.abs() <= 1.0,
            "unison member 0 drifted out of tune after partner damped: {cents:+.2} cents"
        );
    }

    #[test]
    fn excitation_scaling_matches_impedance_and_length_for_plucks_and_strikes() {
        let fs = 48_000.0f32;
        let base_def = steel6_def(0.0);
        let mut scaled_def = base_def.clone();
        scaled_def.excitation_impedance_ref_kg_per_s = 0.55;
        scaled_def.excitation_length_exponent = 0.5;

        let render_rms_and_hz = |def: &AcousticDef,
                                 member: u8,
                                 fret: u8,
                                 kind: AcousticExcitationKind|
         -> (f64, f64) {
            let mut bank = AcousticBank::prepare(def, fs, 128).unwrap();
            let term =
                if fret == 0 { AcousticTermination::Open } else { AcousticTermination::HardFret };
            bank.set_stop(member, f32::from(fret), term, Glide::default());
            bank.excite(
                member,
                &AcousticExcitation {
                    position_m: 0.12,
                    strength: 0.75,
                    kind,
                    contact_ms: 1.0,
                    upstroke: false,
                },
            );
            let mut out = vec![BridgePortOutput::default(); 24_000];
            for chunk in out.chunks_mut(128) {
                bank.render_port(chunk);
            }
            let sig: Vec<f32> = out.iter().map(|p| p.saddle_force_n).collect();
            let rms = (sig.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>()
                / sig.len() as f64)
                .sqrt();
            let midi = def.members[usize::from(member)].open_midi + fret;
            let expected_hz = 440.0 * 2.0f64.powf((f64::from(midi) - 69.0) / 12.0);
            let hz = measure_partial1_hz(&sig[2400..], f64::from(fs), expected_hz);
            (rms, hz)
        };

        let pick = AcousticExcitationKind::Pick { stiffness: 0.45 };
        for member in [0u8, 2, 5] {
            let z_open = base_def.members[usize::from(member)].wave_impedance_kg_per_s(440.0);
            let expected_z = (0.55 / z_open).sqrt();
            for fret in [0u8, 5, 12] {
                let expected_len = 2.0f64.powf(-f64::from(fret) / 24.0);
                let expected_ratio = expected_z * expected_len;
                for kind in
                    [pick, AcousticExcitationKind::StringTap, AcousticExcitationKind::Hammer]
                {
                    let (rms_base, hz_base) = render_rms_and_hz(&base_def, member, fret, kind);
                    let (rms_scaled, hz_scaled) =
                        render_rms_and_hz(&scaled_def, member, fret, kind);
                    let ratio_db = 20.0 * (rms_scaled / rms_base).log10();
                    let expected_db = 20.0 * expected_ratio.log10();
                    assert!(
                        (ratio_db - expected_db).abs() < 0.02,
                        "member {member} fret {fret} {kind:?}: got {ratio_db:+.3} dB, expected {expected_db:+.3} dB"
                    );
                    let pitch_delta_c = 1200.0 * (hz_scaled / hz_base).log2();
                    assert!(
                        pitch_delta_c.abs() < 0.01,
                        "member {member} fret {fret} {kind:?}: pitch shifted by {pitch_delta_c:+.4} cents"
                    );
                }
            }
        }
    }

    #[test]
    fn lagrange7_central_interval_is_passive_accurate_and_bounds_safe() {
        // Passivity and unity DC gain across the entire central interval t in [3, 4].
        for ti in 0..=100 {
            let t = 3.0 + ti as f32 / 100.0;
            let h = lagrange7(t);
            let sum: f32 = h.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5, "t={t}: weight sum {sum}");
            for wi in 0..=400 {
                let w = std::f32::consts::PI * wi as f32 / 400.0;
                let mut re = 0.0f32;
                let mut im = 0.0f32;
                for (j, &hj) in h.iter().enumerate() {
                    let angle = j as f32 * w;
                    re += hj * angle.cos();
                    im -= hj * angle.sin();
                }
                let mag = (re * re + im * im).sqrt();
                assert!(mag <= 1.0 + 1e-5, "t={t} w={w}: |H|={mag}");
            }
        }

        // Exact integer delay and polynomial interpolation on a non-trivial ramp.
        let mut ramp = DelayLine::new(64);
        for i in 0..64 {
            ramp.push(i as f32);
        }
        assert_eq!(ramp.get(1), 63.0);
        for k in [4usize, 5, 12, 31, 58, 59] {
            let expected = (64 - k) as f32;
            assert!(
                (read_lagrange7(&ramp, k as f32) - expected).abs() < 1e-5,
                "integer delay k={k}"
            );
        }
        for d in [4.25f32, 5.5, 17.375, 58.75] {
            let expected = 64.0 - d;
            assert!((read_lagrange7(&ramp, d) - expected).abs() < 1e-4, "fractional delay d={d}");
        }

        // Non-finite delays return 0.0 safely.
        assert_eq!(read_lagrange7(&ramp, f32::NAN), 0.0);
        assert_eq!(read_lagrange7(&ramp, f32::INFINITY), 0.0);
        assert_eq!(read_lagrange7(&ramp, f32::NEG_INFINITY), 0.0);

        // Sentinel at slot 0 (write slot) proves clamped min/max reads never wrap into slot 0.
        let mut guarded = DelayLine::new(64);
        for _ in 0..64 {
            guarded.push(1.0);
        }
        guarded.set(0, 1.0e6);
        for d in [-5.0f32, 0.0, 3.5, 4.0, 4.5, 58.0, 58.5, 59.0, 59.5, 60.0, 100.0] {
            let y = read_lagrange7(&guarded, d);
            assert!((y - 1.0).abs() < 1e-4, "sentinel leaked at d={d}: got {y} (expected 1.0)");
        }
    }

    #[test]
    fn lagrange7_bank_handles_min_max_bounds_retake_swap_and_moving_stops() {
        let mut def = steel6_def(0.10);
        // Shorten and raise member 5 (mandolin-scale E5) so fret 24 + 4x speed hits
        // `MIN_LOOP_SAMPLES` inside `render_port` while keeping physical string tension valid.
        def.members[5].open_midi = 76;
        def.members[5].scale_length_m = 0.34;
        let fs = 44_100.0f32;
        let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
        let delay_len = bank.voices[0].line.len();
        assert_eq!(bank.max_loop, (delay_len - 6) as f32);
        const {
            assert!(MIN_LOOP_SAMPLES >= 4.0);
        }

        // Drive voice 0 to max_loop (415 Hz reference + 2-octave downward dive) and voice 5 to
        // MIN_LOOP_SAMPLES, then excite, retake twice (TailVoice swap + discarded tail lagrange7
        // read), glide stops/bends across integer crossings, and settle to sleep.
        bank.set_reference_hz(415.0);
        bank.set_wave_speed_ratio(0, 0.25, Glide::default());
        bank.set_stop(5, 24.0, AcousticTermination::HardFret, Glide::default());
        bank.set_wave_speed_ratio(5, 4.0, Glide::default());

        let pluck = AcousticExcitation {
            position_m: 0.12,
            strength: 0.85,
            kind: AcousticExcitationKind::Pick { stiffness: 0.5 },
            contact_ms: 1.0,
            upstroke: false,
        };
        bank.excite(0, &pluck);
        bank.excite(5, &pluck);

        let mut block = [BridgePortOutput::default(); 128];
        for _ in 0..8 {
            bank.render_port(&mut block);
            assert!(block.iter().all(|p| p.saddle_force_n.is_finite()));
        }
        assert!(
            (bank.voices[5].n_line - MIN_LOOP_SAMPLES).abs() < 1e-3,
            "expected voice 5 to hit MIN_LOOP_SAMPLES, got {}",
            bank.voices[5].n_line
        );
        // Also force voice 0 directly onto `max_loop` to verify wrap-safe reads and retake swap.
        bank.voices[0].n_line = bank.max_loop;
        bank.render_port(&mut block);
        assert!(block.iter().all(|p| p.saddle_force_n.is_finite()));

        // First retake swaps v.line <-> v.tail.line; second retake 4 ms later overwrites active
        // tail and exercises read_lagrange7 on the discarded tail.
        bank.retake(0, 12.0);
        bank.excite(0, &pluck);
        bank.retake(5, 12.0);
        bank.excite(5, &pluck);
        for _ in 0..2 {
            bank.render_port(&mut block);
            assert!(block.iter().all(|p| p.saddle_force_n.is_finite()));
        }
        bank.retake(0, 12.0);
        bank.excite(0, &pluck);
        bank.retake(5, 12.0);
        bank.excite(5, &pluck);

        // Moving stop slide + pitch bend across integer delay crossings while sounding.
        bank.set_stop(
            0,
            7.0,
            AcousticTermination::HardFret,
            Glide { samples: 2400, stepped: false },
        );
        bank.set_wave_speed_ratio(0, 1.15, Glide { samples: 2400, stepped: false });
        bank.set_stop(
            5,
            12.0,
            AcousticTermination::HardFret,
            Glide { samples: 2400, stepped: false },
        );
        bank.set_wave_speed_ratio(5, 1.0, Glide { samples: 2400, stepped: false });
        for _ in 0..40 {
            bank.render_port(&mut block);
            assert!(block.iter().all(|p| p.saddle_force_n.is_finite()));
        }

        // Damp all voices and verify clean passive decay into sleep with zero resets.
        let e_before_damp = bank.energy_snapshot().total_observable_j();
        for m in 0..6u8 {
            bank.set_damping(m, 1.0);
        }
        for _ in 0..1200 {
            bank.render_port(&mut block);
            assert!(block.iter().all(|p| p.saddle_force_n.is_finite()));
            if bank.asleep {
                break;
            }
        }
        let snap = bank.energy_snapshot();
        assert_eq!(snap.bridge_resets, 0);
        assert_eq!(snap.member_resets, 0);
        assert!(snap.total_observable_j() < e_before_damp);
        assert!(bank.asleep && bank.is_silent(), "bank did not settle to sleep after full damp");
    }

    #[test]
    fn high_frequency_sustain_is_consistent_across_five_sample_rates() {
        let def = steel6_def(0.10);
        let expected_e5_hz = 440.0 * 2.0f64.powf((76.0 - 69.0) / 12.0);
        let rates = [44_100.0f32, 48_000.0, 88_200.0, 96_000.0, 192_000.0];
        let mut ratios_db = Vec::with_capacity(rates.len());

        for &fs in &rates {
            let mut bank = AcousticBank::prepare(&def, fs, 128).unwrap();
            for m in 0..5u8 {
                bank.set_damping(m, 1.0);
            }
            bank.set_stop(5, 12.0, AcousticTermination::HardFret, Glide::default());
            bank.excite(
                5,
                &AcousticExcitation {
                    position_m: 0.12,
                    strength: 0.80,
                    kind: AcousticExcitationKind::Pick { stiffness: 0.48 },
                    contact_ms: 1.0,
                    upstroke: false,
                },
            );
            let n_tot = (1.02 * f64::from(fs)) as usize;
            let mut port = [BridgePortOutput::default(); 128];
            let mut sig = Vec::with_capacity(n_tot + 128);
            while sig.len() < n_tot {
                bank.render_port(&mut port);
                sig.extend(port.iter().map(|p| p.saddle_force_n));
            }

            // Pitch within 1 cent at every rate.
            let p_i0 = (0.05 * f64::from(fs)) as usize;
            let p_i1 = (0.30 * f64::from(fs)) as usize;
            let f_meas = measure_partial1_hz(&sig[p_i0..p_i1], f64::from(fs), expected_e5_hz);
            let cents = 1200.0 * (f_meas / expected_e5_hz).log2();
            assert!(
                cents.abs() <= 1.0,
                "E5 pitch error at {fs} Hz: {cents:+.3} cents (meas={f_meas:.3} Hz)"
            );

            // 5-10 kHz / 150-2500 Hz sustain ratio over 0.2-1.0 s via radix-2 FFT.
            let s_i0 = (0.20 * f64::from(fs)) as usize;
            let s_i1 = (1.00 * f64::from(fs)) as usize;
            let seg = &sig[s_i0..s_i1];
            let n_fft = seg.len().next_power_of_two();
            let mut re = vec![0.0f64; n_fft];
            let mut im = vec![0.0f64; n_fft];
            let inv_m1 = 1.0 / (seg.len() - 1) as f64;
            for (i, &x) in seg.iter().enumerate() {
                let w = 0.5 * (1.0 - (2.0 * PI * i as f64 * inv_m1).cos());
                re[i] = f64::from(x) * w;
            }
            // In-place Cooley-Tukey FFT.
            let mut j = 0usize;
            for i in 1..n_fft {
                let mut bit = n_fft >> 1;
                while j & bit != 0 {
                    j ^= bit;
                    bit >>= 1;
                }
                j ^= bit;
                if i < j {
                    re.swap(i, j);
                }
            }
            let mut len = 2usize;
            while len <= n_fft {
                let ang = -2.0 * PI / len as f64;
                let (wlen_im, wlen_re) = ang.sin_cos();
                for start in (0..n_fft).step_by(len) {
                    let (mut wr, mut wi) = (1.0f64, 0.0f64);
                    for k in 0..(len / 2) {
                        let u_re = re[start + k];
                        let u_im = im[start + k];
                        let v_re = re[start + k + len / 2] * wr - im[start + k + len / 2] * wi;
                        let v_im = re[start + k + len / 2] * wi + im[start + k + len / 2] * wr;
                        re[start + k] = u_re + v_re;
                        im[start + k] = u_im + v_im;
                        re[start + k + len / 2] = u_re - v_re;
                        im[start + k + len / 2] = u_im - v_im;
                        let nwr = wr * wlen_re - wi * wlen_im;
                        wi = wr * wlen_im + wi * wlen_re;
                        wr = nwr;
                    }
                }
                len <<= 1;
            }
            let df = f64::from(fs) / n_fft as f64;
            let mut e_ref = 0.0f64;
            let mut e_hi = 0.0f64;
            for k in 1..(n_fft / 2) {
                let f = k as f64 * df;
                let p = re[k] * re[k] + im[k] * im[k];
                if (150.0..=2500.0).contains(&f) {
                    e_ref += p;
                } else if (5000.0..=10_000.0).contains(&f) {
                    e_hi += p;
                }
            }
            let ratio_db = 10.0 * (e_hi.max(1e-30) / e_ref.max(1e-30)).log10();
            ratios_db.push(ratio_db);
        }

        let lo = ratios_db.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = ratios_db.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let span = hi - lo;
        assert!(
            span < 2.5,
            "E5 5-10 kHz / 150-2500 Hz sustain span across 5 rates too wide: {span:.2} dB ({ratios_db:?})"
        );
    }
}
