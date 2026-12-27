//! Passive velocity-wave bridge junction using exact implicit midpoint (trapezoidal) integration.
//!
//! Each body mode `k` is a damped harmonic oscillator driven by the common transverse saddle force
//! `F_b` (Newtons):
//!
//! ```text
//! x_k' = v_k
//! m_k v_k' = F_b - k_k x_k - r_k v_k
//! ```
//!
//! With prewarped modal stiffness `k_k = m_k * omega_k^2` and damping `r_k = m_k * omega_k / Q_k`
//! (`omega_k = 2 * fs * tan(pi * f_k / fs)`), implicit midpoint updates satisfy the exact discrete
//! energy identity at every sample `n` for arbitrary positive impedances `Z_p > 0`:
//!
//! ```text
//! E_body[n+1] - E_body[n] = (1 / fs) * sum_p Z_p (v_in_p^2 - v_out_p^2) - (1 / fs) * sum_k r_k v_bar_k^2
//! ```
//!
//! where `E_body = sum_k 0.5 * (m_k v_k^2 + k_k x_k^2)` (Joules). All modal state runs in `f64`
//! so low-frequency / high-Q acoustic modes remain numerically passive across 44.1–192 kHz.

use std::f64::consts::PI;
use wingfret_acoustic_def::{BodyKnock, BodyMode, BridgePortOutput, MAX_BODY_MODES, MAX_MEMBERS};

/// Up to `MAX_MEMBERS` primary strings plus `MAX_MEMBERS` active coupled retake tails.
pub const MAX_PORT_CHANNELS: usize = MAX_MEMBERS * 2;

/// Equivalent knock displacement impulse per unit total string wave impedance (m) at
/// `strength = 1.0`: `J_knock = KNOCK_IMPULSE_SCALE_M * z_total * strength` (N·s). Scaling by
/// total bridge string impedance keeps knock loudness matched across guitars and lighter ukuleles
/// (whose modal radiation gains scale inversely with string impedance) without clipping.
const KNOCK_IMPULSE_SCALE_M: f64 = 0.00035;
/// Fallback total string impedance (kg/s) when `inject_knock` is called directly without string
/// impedances (representative steel six-string total open impedance).
const DEFAULT_KNOCK_Z_TOTAL_KG_PER_S: f64 = 3.74;
/// Minimum spacing between successive `body_knock` impulses (ms) so a per-sample knock flood
/// cannot act as a DC push on the strings.
const KNOCK_COOLDOWN_MS: f64 = 2.0;

/// Runaway modal velocity ceiling (m/s) for safety reset.
const MODAL_VELOCITY_LIMIT_MPS: f64 = 100.0;
/// Maximum modal velocity magnitude (m/s) reachable via repeated `body_knock` injections.
const KNOCK_VELOCITY_CAP_MPS: f64 = 0.20;
/// Per-sample output denormal floor (`-480 dB`) so `BridgePortOutput` never emits `f32`
/// subnormals (`< 1.18e-38`).
const PORT_DENORMAL_FLOOR: f64 = 1.0e-24;
/// Body modal energy threshold (`-180 dB` equivalent, 60 dB below `is_silent()`'s `1e-18 J`)
/// required alongside string sleep before the bank clears residual state and sleeps.
const SLEEP_BODY_ENERGY_J: f64 = 1.0e-24;

#[inline]
fn flush_port_f32(x: f64) -> f32 {
    if x.abs() < PORT_DENORMAL_FLOOR { 0.0 } else { x as f32 }
}

#[derive(Debug, Clone, Copy, Default)]
struct ModeState {
    /// Effective modal mass (kg).
    mass_kg: f64,
    /// Prewarped modal stiffness (N/m).
    stiffness_n_per_m: f64,
    /// Modal damping resistance (N·s/m).
    damping_ns_per_m: f64,
    /// Cached `2 * mass / h` (kg/s).
    two_m_over_h: f64,
    /// Cached `1 / (2 * mass / h + r + 0.5 * h * k)` (m / (N·s)).
    alpha: f64,
    /// Modal displacement (m).
    x_m: f64,
    /// Modal velocity (m/s).
    v_mps: f64,
}

impl ModeState {
    fn design(mode: &BodyMode, fs_hz: f64) -> Self {
        let h = 1.0 / fs_hz;
        let f_clamped = mode.frequency_hz.clamp(10.0, 0.45 * fs_hz);
        // Frequency prewarping keeps discrete resonance peak exact while remaining strictly
        // positive-real (omega > 0, k > 0, r > 0).
        let omega = 2.0 * fs_hz * (PI * f_clamped / fs_hz).tan();
        let m = mode.effective_mass_kg.max(1.0e-6);
        let q = mode.q.max(0.5);
        let k = m * omega * omega;
        let r = m * omega / q;
        let two_m_over_h = 2.0 * m / h;
        let denom = two_m_over_h + r + 0.5 * h * k;
        Self {
            mass_kg: m,
            stiffness_n_per_m: k,
            damping_ns_per_m: r,
            two_m_over_h,
            alpha: 1.0 / denom,
            x_m: 0.0,
            v_mps: 0.0,
        }
    }

    #[inline]
    fn energy_j(&self) -> f64 {
        0.5 * (self.mass_kg * self.v_mps * self.v_mps
            + self.stiffness_n_per_m * self.x_m * self.x_m)
    }

    /// Complex admittance `Y_k(e^{jw})` (m / (N·s)) for the implicit-midpoint discretization.
    fn admittance_at(&self, omega_bilin: f64) -> (f64, f64) {
        let re = self.damping_ns_per_m;
        let im = self.mass_kg * omega_bilin - self.stiffness_n_per_m / omega_bilin;
        let mag2 = re * re + im * im;
        (re / mag2, -im / mag2)
    }
}

/// Passive multi-port velocity bridge junction.
#[derive(Debug, Clone)]
pub struct PassiveBridge {
    modes: [ModeState; MAX_BODY_MODES],
    mode_count: usize,
    y0: f64,
    fs_hz: f64,
    dt_s: f64,
    /// Last-sample exact port work `W_port = dt * sum_p Z_p (v_in^2 - v_out^2)` (Joules).
    last_port_work_j: f64,
    /// Last-sample exact modal dissipation `dt * sum_k r_k v_bar_k^2` (Joules).
    last_dissipation_j: f64,
    /// Number of times the bridge safety guard triggered a reset.
    safety_resets: u32,
    /// Samples remaining in the `body_knock` refractory window.
    knock_cooldown_left: u32,
    knock_cooldown_samples: u32,
}

impl PassiveBridge {
    /// Construct a bridge from validated body modes at sample rate `fs_hz`.
    pub fn new(modes: &[BodyMode], fs_hz: f64) -> Self {
        let count = modes.len().min(MAX_BODY_MODES);
        let mut state = [ModeState::default(); MAX_BODY_MODES];
        let mut y0 = 0.0;
        for (k, m) in modes.iter().take(count).enumerate() {
            state[k] = ModeState::design(m, fs_hz);
            y0 += state[k].alpha;
        }
        Self {
            modes: state,
            mode_count: count,
            y0,
            fs_hz,
            dt_s: 1.0 / fs_hz,
            last_port_work_j: 0.0,
            last_dissipation_j: 0.0,
            safety_resets: 0,
            knock_cooldown_left: 0,
            knock_cooldown_samples: ((KNOCK_COOLDOWN_MS * 0.001 * fs_hz).round() as u32).max(1),
        }
    }

    pub fn safety_resets(&self) -> u32 {
        self.safety_resets
    }

    /// The part of one port's drive, `2 z v_in`, that reaches the saddle
    /// force in the same sample: `1 / (1 + y0 z_total)`.
    pub(crate) fn force_share(&self, z_total: f64) -> f64 {
        if self.mode_count == 0 { 1.0 } else { 1.0 / (1.0 + self.y0 * z_total) }
    }

    pub fn mode_count(&self) -> usize {
        self.mode_count
    }

    pub fn is_rigid(&self) -> bool {
        self.mode_count == 0
    }

    /// Exact total mechanical energy of all active body modes, Joules.
    pub fn body_energy_j(&self) -> f64 {
        self.modes[..self.mode_count].iter().map(ModeState::energy_j).sum()
    }

    /// Exact port work delivered from strings into the bridge on the last sample, Joules.
    pub fn last_port_work_j(&self) -> f64 {
        self.last_port_work_j
    }

    /// Exact modal viscous dissipation on the last sample, Joules (always >= 0).
    pub fn last_dissipation_j(&self) -> f64 {
        self.last_dissipation_j
    }

    /// Inject a bounded percussive impulse directly into the body modes (zero direct string drive),
    /// using the default reference total string impedance.
    pub fn inject_knock(&mut self, knock: &BodyKnock) {
        self.inject_knock_scaled(knock, DEFAULT_KNOCK_Z_TOTAL_KG_PER_S);
    }

    /// Inject a bounded percussive impulse directly into the body modes (zero direct string drive),
    /// scaled by the bank's total open string wave impedance `z_total_kg_per_s` (kg/s) so knock
    /// headroom matches plucked levels across guitars and ukuleles.
    pub fn inject_knock_scaled(&mut self, knock: &BodyKnock, z_total_kg_per_s: f64) {
        if self.mode_count == 0 || self.knock_cooldown_left > 0 {
            return;
        }
        let strength = knock.strength.clamp(0.0, 1.0) as f64;
        if strength <= 0.0 {
            return;
        }
        let z_ref = if z_total_kg_per_s.is_finite() && z_total_kg_per_s > 0.0 {
            z_total_kg_per_s.clamp(0.1, 20.0)
        } else {
            DEFAULT_KNOCK_Z_TOTAL_KG_PER_S
        };
        self.knock_cooldown_left = self.knock_cooldown_samples;
        let brightness = knock.brightness.clamp(0.0, 1.0) as f64;
        let max_j = KNOCK_IMPULSE_SCALE_M * z_ref;
        let base_j = max_j * strength;
        for k in 0..self.mode_count {
            let m = &mut self.modes[k];
            // Shape higher modes smoothly by brightness without exceeding base impulse.
            let rank =
                if self.mode_count > 1 { k as f64 / (self.mode_count - 1) as f64 } else { 0.0 };
            let weight = (1.0 - rank) + brightness * rank;
            let single_v = (max_j * weight / m.mass_kg).min(KNOCK_VELOCITY_CAP_MPS);
            let max_e = 4.0 * 0.5 * m.mass_kg * single_v * single_v;
            let cur_e = m.energy_j();
            let headroom = (1.0 - (cur_e / max_e.max(1e-18)).sqrt()).clamp(0.0, 1.0);
            let dv = (base_j * weight / m.mass_kg) * headroom;
            m.v_mps += dv;
            let e = m.energy_j();
            if e > max_e && e > 0.0 {
                let scale = (max_e / e).sqrt();
                m.v_mps *= scale;
                m.x_m *= scale;
            }
        }
    }

    /// Scatter `active_ports` incoming velocity waves `v_in[0..active_ports]` (m/s) with positive
    /// wave impedances `z[0..active_ports]` (kg/s) into outgoing velocity waves `v_out`.
    ///
    /// Returns the pure read-only [`BridgePortOutput`] (raw saddle force in N and per-mode
    /// midpoint velocities in m/s).
    #[inline]
    pub fn scatter(
        &mut self,
        active_ports: usize,
        z: &[f64; MAX_PORT_CHANNELS],
        v_in: &[f64; MAX_PORT_CHANNELS],
        v_out: &mut [f64; MAX_PORT_CHANNELS],
    ) -> BridgePortOutput {
        self.scatter_with_status(active_ports, z, v_in, v_out).0
    }

    /// The flag reports recovery on this frame even if the diagnostic counter saturated.
    #[inline]
    pub(crate) fn scatter_with_status(
        &mut self,
        active_ports: usize,
        z: &[f64; MAX_PORT_CHANNELS],
        v_in: &[f64; MAX_PORT_CHANNELS],
        v_out: &mut [f64; MAX_PORT_CHANNELS],
    ) -> (BridgePortOutput, bool) {
        self.knock_cooldown_left = self.knock_cooldown_left.saturating_sub(1);
        let count = active_ports.min(MAX_PORT_CHANNELS);
        let mut f_drive = 0.0;
        let mut z_total = 0.0;
        for p in 0..count {
            let zp = z[p];
            z_total += zp;
            f_drive += zp * v_in[p];
        }
        f_drive *= 2.0;

        let mut out = BridgePortOutput {
            saddle_force_n: 0.0,
            active_modes: self.mode_count as u8,
            mode_velocities_mps: [0.0; MAX_BODY_MODES],
        };

        if self.mode_count == 0 {
            for p in 0..count {
                v_out[p] = -v_in[p];
            }
            out.saddle_force_n = flush_port_f32(f_drive);
            self.last_port_work_j = 0.0;
            self.last_dissipation_j = 0.0;
            return (out, false);
        }

        let mut u = [0.0f64; MAX_BODY_MODES];
        let mut v_hist = 0.0;
        for k in 0..self.mode_count {
            let m = &self.modes[k];
            let s_k = m.two_m_over_h * m.v_mps - m.stiffness_n_per_m * m.x_m;
            let u_k = s_k * m.alpha;
            u[k] = u_k;
            v_hist += u_k;
        }

        let v_bar_b = (self.y0 * f_drive + v_hist) / (1.0 + self.y0 * z_total);
        let f_bar_b = f_drive - z_total * v_bar_b;

        let mut diss = 0.0;
        let mut broken = !v_bar_b.is_finite() || !f_bar_b.is_finite();
        for k in 0..self.mode_count {
            let m = &mut self.modes[k];
            let v_bar_k = m.alpha * f_bar_b + u[k];
            let v_next = 2.0 * v_bar_k - m.v_mps;
            let x_next = m.x_m + self.dt_s * v_bar_k;
            if !v_next.is_finite() || !x_next.is_finite() || v_next.abs() > MODAL_VELOCITY_LIMIT_MPS
            {
                broken = true;
            }
            m.v_mps = v_next;
            m.x_m = x_next;
            diss += m.damping_ns_per_m * v_bar_k * v_bar_k;
            out.mode_velocities_mps[k] = flush_port_f32(v_bar_k);
        }

        if broken {
            self.safety_resets = self.safety_resets.saturating_add(1);
            self.reset();
            for p in 0..count {
                v_out[p] = -v_in[p];
            }
            out.saddle_force_n = 0.0;
            out.mode_velocities_mps = [0.0; MAX_BODY_MODES];
            return (out, true);
        }

        let mut work = 0.0;
        for p in 0..count {
            let vo = v_bar_b - v_in[p];
            v_out[p] = vo;
            work += z[p] * (v_in[p] * v_in[p] - vo * vo);
        }

        self.last_port_work_j = self.dt_s * work;
        self.last_dissipation_j = self.dt_s * diss;
        out.saddle_force_n = flush_port_f32(f_bar_b);
        (out, false)
    }

    /// Extra loop phase delay (samples) introduced by the moving bridge on a string of impedance
    /// `z_s` when the total connected string impedance is `z_total`, at normalized frequency
    /// `w = 2 * pi * f / fs` (rad/sample).
    pub fn phase_delay_samples(&self, z_s: f64, z_total: f64, w: f64) -> f64 {
        if self.mode_count == 0 || w <= 0.0 || w >= PI {
            return 0.0;
        }
        let omega_bilin = 2.0 * self.fs_hz * (0.5 * w).tan();
        let mut y = (0.0f64, 0.0f64);
        for k in 0..self.mode_count {
            let (re, im) = self.modes[k].admittance_at(omega_bilin);
            y.0 += re;
            y.1 += im;
        }
        // Relative to a rigid bridge (R = -1), H = -R = 1 - 2 Z_s Y / (1 + Z_total Y).
        let den = (1.0 + z_total * y.0, z_total * y.1);
        let d2 = den.0 * den.0 + den.1 * den.1;
        if d2 <= 0.0 {
            return 0.0;
        }
        let q = ((y.0 * den.0 + y.1 * den.1) / d2, (y.1 * den.0 - y.0 * den.1) / d2);
        let h = (1.0 - 2.0 * z_s * q.0, -2.0 * z_s * q.1);
        -h.1.atan2(h.0) / w
    }

    /// Dimensionless peak relative admittance `max_k (|Y_k(f_k)| * z_mean)` across active modes.
    pub fn peak_relative_admittance(&self, z_mean: f64) -> f64 {
        self.modes[..self.mode_count]
            .iter()
            .map(|m| (1.0 / m.damping_ns_per_m) * z_mean)
            .fold(0.0, f64::max)
    }

    pub fn is_silent(&self) -> bool {
        self.body_energy_j() < 1.0e-18
    }

    /// True once knock cooldown has expired and modal energy is below the `-180 dB` sleep floor.
    pub fn is_below_sleep(&self) -> bool {
        self.knock_cooldown_left == 0 && self.body_energy_j() < SLEEP_BODY_ENERGY_J
    }

    pub fn reset(&mut self) {
        for m in &mut self.modes[..self.mode_count] {
            m.x_m = 0.0;
            m.v_mps = 0.0;
        }
        self.last_port_work_j = 0.0;
        self.last_dissipation_j = 0.0;
        self.knock_cooldown_left = 0;
    }
}

#[cfg(test)]
impl PassiveBridge {
    pub(crate) fn inject_fault(&mut self, saturated: bool) {
        if saturated {
            self.safety_resets = u32::MAX;
        }
        self.modes[0].v_mps = f64::NAN;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_modes(peak_rel_admittance: f64, z_mean: f64) -> Vec<BodyMode> {
        // Choose effective masses so the strongest mode T(1,1) hits `peak_rel_admittance`.
        let freqs_q = [
            (102.0, 14.0, 0.55),
            (195.0, 22.0, 1.00),
            (385.0, 18.0, 0.40),
            (540.0, 20.0, 0.30),
            (820.0, 25.0, 0.22),
            (1320.0, 24.0, 0.16),
        ];
        freqs_q
            .into_iter()
            .map(|(f, q, scale)| {
                let y_peak = (peak_rel_admittance * scale) / z_mean;
                let mass = q / (2.0 * PI * f * y_peak.max(1e-6));
                BodyMode {
                    frequency_hz: f,
                    q,
                    effective_mass_kg: mass,
                    radiation_monopole: 0.7,
                    radiation_dipole: 0.3,
                    radiation_axis_deg: 90.0,
                }
            })
            .collect()
    }

    #[test]
    fn bridge_port_energy_identity_holds_to_machine_precision() {
        let z_mean = 0.6;
        for &fs in &[44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for &rel_y in &[0.005, 0.05, 0.2, 0.3, 5.0] {
                let modes = test_modes(rel_y, z_mean);
                let mut bridge = PassiveBridge::new(&modes, fs);
                let mut z = [0.0; MAX_PORT_CHANNELS];
                let mut v_in = [0.0; MAX_PORT_CHANNELS];
                let mut v_out = [0.0; MAX_PORT_CHANNELS];
                for s in 0..6 {
                    z[s] = 0.25 + 0.15 * s as f64;
                }
                for n in 0..2000 {
                    for s in 0..6 {
                        v_in[s] = if n < 128 {
                            ((n as f64 * (s as f64 + 1.0) * 0.17).sin()) * 0.8
                        } else {
                            0.0
                        };
                    }
                    let e_before = bridge.body_energy_j();
                    let out = bridge.scatter(6, &z, &v_in, &mut v_out);
                    let e_after = bridge.body_energy_j();
                    let residual = (e_after - e_before)
                        - (bridge.last_port_work_j() - bridge.last_dissipation_j());
                    assert!(
                        residual.abs() < 1e-12,
                        "fs={fs} rel_y={rel_y} n={n}: residual={residual:e}"
                    );
                    assert!(bridge.last_dissipation_j() >= -1e-18);
                    assert!(out.saddle_force_n.is_finite());
                    assert_eq!(out.active_modes, 6);
                    assert!(out.mode_velocities_mps.iter().all(|v| v.is_finite()));
                }
            }
        }
    }

    #[test]
    fn integer_delay_lossless_bench_is_monotone_for_one_and_six_strings() {
        let z_mean = 0.6;
        let modes = test_modes(0.30, z_mean);
        for &fs in &[44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for &n_strings in &[1usize, 6usize] {
                let mut bridge = PassiveBridge::new(&modes, fs);
                let mut z = [0.0; MAX_PORT_CHANNELS];
                let base_freqs = [82.41, 110.0, 146.83, 196.0, 246.94, 329.63];
                let mut loops: Vec<Vec<f64>> = Vec::with_capacity(n_strings);
                let mut heads = vec![0usize; n_strings];
                for s in 0..n_strings {
                    z[s] = 0.95 - 0.13 * s as f64;
                    let len = (fs / base_freqs[s]).round() as usize;
                    let mut buf = vec![0.0f64; len];
                    // Smooth zero-mean initial velocity wave on string s.
                    for (i, cell) in buf.iter_mut().enumerate() {
                        let phase = 2.0 * PI * i as f64 / len as f64;
                        *cell = 0.6 * phase.sin() + 0.25 * (3.0 * phase).sin();
                    }
                    loops.push(buf);
                }

                let total_energy = |loops: &[Vec<f64>], bridge: &PassiveBridge| -> f64 {
                    let wave_e: f64 = loops
                        .iter()
                        .enumerate()
                        .map(|(s, buf)| z[s] * buf.iter().map(|&v| v * v).sum::<f64>() / fs)
                        .sum();
                    wave_e + bridge.body_energy_j()
                };

                let e0 = total_energy(&loops, &bridge);
                assert!(e0 > 1e-6);
                let eps = 1e-5 * e0 + 1e-12;
                let mut prev = e0;
                let mut v_in = [0.0; MAX_PORT_CHANNELS];
                let mut v_out = [0.0; MAX_PORT_CHANNELS];
                for step in 0..4000 {
                    for s in 0..n_strings {
                        // Unfolded loop stores -v^- in second half -> incoming wave is -cell.
                        v_in[s] = -loops[s][heads[s]];
                    }
                    bridge.scatter(n_strings, &z, &v_in, &mut v_out);
                    for s in 0..n_strings {
                        loops[s][heads[s]] = v_out[s];
                        heads[s] = (heads[s] + 1) % loops[s].len();
                    }
                    let e = total_energy(&loops, &bridge);
                    assert!(
                        e <= prev + eps,
                        "fs={fs} n={n_strings} step={step}: E grew {prev:e} -> {e:e}"
                    );
                    assert!(
                        e <= e0 + eps,
                        "fs={fs} n={n_strings} step={step}: E exceeded E0 {e:e} > {e0:e}"
                    );
                    prev = e;
                }
                assert!(prev < e0, "damped bridge must dissipate energy");
            }
        }
    }
}
