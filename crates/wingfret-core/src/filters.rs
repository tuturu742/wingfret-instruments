//! Loop filters: frequency-dependent loss and stiffness dispersion.
//!
//! Design functions run per control chunk (not per sample) and use f64.

use std::f64::consts::PI;

/// Default frequency around which a string's decay changes from its low to its high decay time.
pub const LOSS_CORNER_HZ: f64 = 1000.0;

/// First-order shelf with DC gain `g` falling to `g_hi` at high frequencies:
/// `H(z) = k (1 - q z^-1) / (1 - p z^-1)`, `-1 < q <= p < 1`, `p >= 0`.
///
/// A real string loses its low partials slowly, loses more as the frequency rises, and the
/// rate levels off above about 1 to 2 kHz: measured guitars keep partials at 3 to 6 kHz for
/// seconds. A one-pole lowpass keeps falling and would kill them within a fraction of a second.
/// The magnitude falls monotonically from `g` to `g_hi`, so the loop stays passive (`g <= 1`).
#[derive(Debug, Clone, Copy, Default)]
pub struct LossFilter {
    b0: f32,
    b1: f32,
    a1: f32,
    x1: f32,
    y1: f32,
    /// Per-sample coefficient steps while a ramp runs, and the samples left.
    step: [f32; 3],
    target: [f32; 3],
    left: u32,
}

/// Coefficients for a [`LossFilter`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LossCoefs {
    /// DC gain per loop pass.
    pub g: f64,
    pub k: f64,
    pub q: f64,
    pub p: f64,
}

/// Largest loss-filter pole (numerical safety).
pub const LOSS_POLE_MAX: f64 = 0.9999;

/// Largest delay of the loss filter at low frequencies, samples. The loop is shortened by it to
/// stay in tune, and a heavy mute (a deep shelf) would otherwise move the read point by hundreds
/// of samples within a few milliseconds (a click). A light shelf, as on a ringing string, has a
/// small delay even with its pole near 1, so the corner holds at any sample rate.
pub const LOSS_DELAY_MAX: f64 = 9.0;

impl LossCoefs {
    /// Loss per loop pass so that low partials decay in `t60_low_s`, the highest partials in
    /// `t60_high_s`, with the decay rate halfway between the two at `corner_hz`, for a loop at
    /// `f1_hz`.
    pub fn design(t60_low_s: f64, t60_high_s: f64, corner_hz: f64, f1_hz: f64, fs: f64) -> Self {
        let g = 10f64.powf(-3.0 / (t60_low_s * f1_hz)).min(1.0);
        let g_hi = 10f64.powf(-3.0 / (t60_high_s.min(t60_low_s) * f1_hz)).min(g);
        let rho = (g_hi / g.max(1e-30)).clamp(1e-6, 1.0);
        if rho >= 1.0 - 1e-9 {
            return Self { g, k: g, q: 0.0, p: 0.0 };
        }
        // Halfway in decay rate is the geometric mean in gain.
        let target = (g * g_hi).sqrt();
        let cw = (2.0 * PI * corner_hz.clamp(20.0, 0.45 * fs) / fs).cos();
        // A pole further up moves the transition down: |H| at the corner falls with p.
        let (mut lo, mut hi) = (0.0, LOSS_POLE_MAX);
        let mut c = Self::shelf(g, rho, hi);
        if c.power(cw) < target * target {
            for _ in 0..60 {
                let mid = 0.5 * (lo + hi);
                c = Self::shelf(g, rho, mid);
                if c.power(cw) > target * target {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
        }
        // The low-frequency delay grows with the pole: pull it back if it is too long (the
        // corner then moves up).
        if c.dc_delay() > LOSS_DELAY_MAX {
            let (mut lo, mut hi) = (0.0, c.p);
            for _ in 0..60 {
                let mid = 0.5 * (lo + hi);
                c = Self::shelf(g, rho, mid);
                if c.dc_delay() > LOSS_DELAY_MAX {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            c = Self::shelf(g, rho, lo);
        }
        c
    }

    /// Phase delay at DC, samples.
    pub fn dc_delay(&self) -> f64 {
        self.p / (1.0 - self.p) - self.q / (1.0 - self.q)
    }

    /// The shelf from `g` to `g * rho` with its pole at `p`.
    fn shelf(g: f64, rho: f64, p: f64) -> Self {
        // H(-1) / H(1) = rho: (1 + q) / (1 - q) = rho (1 + p) / (1 - p).
        let m = rho * (1.0 + p) / (1.0 - p);
        let q = (m - 1.0) / (m + 1.0);
        Self { g, k: g * (1.0 - p) / (1.0 - q), q, p }
    }

    /// Squared magnitude at a frequency with `cos(w) = cw`.
    pub fn power(&self, cw: f64) -> f64 {
        let (q, p) = (self.q, self.p);
        self.k * self.k * (1.0 - 2.0 * q * cw + q * q) / (1.0 - 2.0 * p * cw + p * p)
    }

    /// Phase delay in samples at normalised frequency `w` (radians/sample).
    pub fn phase_delay(&self, w: f64) -> f64 {
        let (s, c) = w.sin_cos();
        ((self.p * s).atan2(1.0 - self.p * c) - (self.q * s).atan2(1.0 - self.q * c)) / w
    }

    /// Magnitude at `w`.
    pub fn magnitude(&self, w: f64) -> f64 {
        self.power(w.cos()).sqrt()
    }
}

impl LossFilter {
    pub fn set(&mut self, c: LossCoefs) {
        self.b0 = c.k as f32;
        self.b1 = (-c.k * c.q) as f32;
        self.a1 = c.p as f32;
        self.left = 0;
    }

    /// Moves to new coefficients linearly over `samples` (0 = at once). A running filter whose
    /// coefficients jump steps its output: a damper fading in over many redesigns clicked at each
    /// one, a buzz on every released note. Every coefficient set on the way is a blend of two
    /// passive shelves, and the shelf's gain is largest at DC or Nyquist, where it is linear in
    /// the coefficients: the blend stays passive.
    pub fn set_ramped(&mut self, c: LossCoefs, samples: u32) {
        if samples == 0 {
            self.set(c);
            return;
        }
        self.target = [c.k as f32, (-c.k * c.q) as f32, c.p as f32];
        let n = samples as f32;
        self.step = [
            (self.target[0] - self.b0) / n,
            (self.target[1] - self.b1) / n,
            (self.target[2] - self.a1) / n,
        ];
        self.left = samples;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            if self.left == 0 {
                [self.b0, self.b1, self.a1] = self.target;
            } else {
                self.b0 += self.step[0];
                self.b1 += self.step[1];
                self.a1 += self.step[2];
            }
        }
        let y = self.b0 * x + self.b1 * self.x1 + self.a1 * self.y1;
        self.x1 = x;
        self.y1 = y;
        y
    }

    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.y1 = 0.0;
    }

    /// The same filter at rest.
    pub fn zeroed(&self) -> Self {
        Self { x1: 0.0, y1: 0.0, ..*self }
    }

    /// Adds another run's state (the filter is linear: the response to a sum of inputs).
    pub fn add_state(&mut self, other: &Self) {
        self.x1 += other.x1;
        self.y1 += other.y1;
    }
}

/// Maximum first-order allpass stages in a dispersion filter.
pub const MAX_ALLPASS: usize = 16;

/// Cascade of identical first-order allpass sections `A(z) = (a + z^-1) / (1 + a z^-1)`.
/// With `a < 0`, high frequencies are delayed less than low ones, which makes the upper partials
/// sharp, as in a stiff string.
#[derive(Debug, Clone, Copy, Default)]
pub struct Dispersion {
    a: f32,
    a_target: f32,
    a_step: f32,
    a_left: u32,
    stages: usize,
    x1: [f32; MAX_ALLPASS],
    y1: [f32; MAX_ALLPASS],
}

impl Dispersion {
    /// Change the coefficient, ramping linearly over `samples` (0 = instant). A sudden jump in
    /// the coefficient of a running allpass clicks.
    pub fn set(&mut self, a: f64, stages: usize, samples: u32) {
        let stages = stages.min(MAX_ALLPASS);
        if samples == 0 || stages != self.stages {
            self.a = a as f32;
            self.a_left = 0;
        } else {
            self.a_target = a as f32;
            self.a_step = (self.a_target - self.a) / samples as f32;
            self.a_left = samples;
        }
        if stages > self.stages {
            for i in self.stages..stages {
                self.x1[i] = 0.0;
                self.y1[i] = 0.0;
            }
        }
        self.stages = stages;
    }

    #[inline]
    pub fn process(&mut self, mut x: f32) -> f32 {
        if self.a_left > 0 {
            self.a_left -= 1;
            self.a = if self.a_left == 0 { self.a_target } else { self.a + self.a_step };
        }
        let a = self.a;
        for i in 0..self.stages {
            let y = a * x + self.x1[i] - a * self.y1[i];
            self.x1[i] = x;
            self.y1[i] = y;
            x = y;
        }
        x
    }

    pub fn reset(&mut self) {
        self.x1 = [0.0; MAX_ALLPASS];
        self.y1 = [0.0; MAX_ALLPASS];
    }

    /// The same filter at rest, with the coefficient it is heading for (no ramp).
    pub fn zeroed(&self) -> Self {
        let a = if self.a_left > 0 { self.a_target } else { self.a };
        Self { a, a_target: a, a_left: 0, x1: [0.0; MAX_ALLPASS], y1: [0.0; MAX_ALLPASS], ..*self }
    }

    /// Warm a fresh cascade at the ramp target without changing the ringing filter.
    /// Only the final state is needed when adding a pluck to the delay line.
    pub(crate) fn preroll(&self, samples: impl Iterator<Item = f32>) -> Self {
        let mut result = self.zeroed();
        // Short cascades cost less in the ordinary sample loop.
        if self.stages < 10 {
            for sample in samples {
                result.process(sample);
            }
            return result;
        }
        let a = result.a;
        let mut x = [0.0; MAX_ALLPASS];
        let mut y = [0.0; MAX_ALLPASS];
        // Stagger stage i by i samples so all stages can advance in parallel.
        // Each stage takes the previous output of its neighbour. The leading
        // zeros leave the initially silent stages at rest.
        for sample in samples {
            let mut next = [0.0; MAX_ALLPASS];
            next[0] = sample;
            next[1..].copy_from_slice(&y[..MAX_ALLPASS - 1]);
            for i in 0..MAX_ALLPASS {
                y[i] = a * next[i] + x[i] - a * y[i];
            }
            x = next;
        }
        // Drain the pending samples. Walk backwards to read each predecessor
        // before it advances. Stage i needs exactly i more steps.
        for start in 1..self.stages {
            for i in (start..self.stages).rev() {
                y[i] = a * y[i - 1] + x[i] - a * y[i];
                x[i] = y[i - 1];
            }
        }
        result.x1[..self.stages].copy_from_slice(&x[..self.stages]);
        result.y1[..self.stages].copy_from_slice(&y[..self.stages]);
        result
    }

    /// Jumps to the coefficient a ramp is heading for (safe on a silent string).
    pub fn finish_ramp(&mut self) {
        if self.a_left > 0 {
            self.a = self.a_target;
            self.a_left = 0;
        }
    }

    /// Adds another run's state (the filter is linear: the response to a sum of inputs).
    pub fn add_state(&mut self, other: &Self) {
        for i in 0..self.stages.min(other.stages) {
            self.x1[i] += other.x1[i];
            self.y1[i] += other.y1[i];
        }
    }
}

/// Phase delay (samples) of one first-order allpass section at `w`.
pub fn allpass_phase_delay(a: f64, w: f64) -> f64 {
    let phase = (-w.sin()).atan2(a + w.cos()) - (-a * w.sin()).atan2(1.0 + a * w.cos());
    -phase / w
}

/// Result of [`design_dispersion`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DispersionDesign {
    pub a: f64,
    pub stages: usize,
}

impl DispersionDesign {
    pub const NONE: Self = Self { a: 0.0, stages: 0 };

    /// Phase delay of the whole cascade at `w`, samples.
    pub fn phase_delay(&self, w: f64) -> f64 {
        if self.stages == 0 { 0.0 } else { self.stages as f64 * allpass_phase_delay(self.a, w) }
    }
}

/// Largest share of the loop the dispersion cascade may delay at low frequencies. An allpass
/// delays the lowest partials at least as much as the spread it puts between them and the
/// highest, so a stiff bass string needs a large share: with a tenth of the loop, a low E's
/// partials above 1 kHz were a semitone or more flat, the string nearly harmonic and its tone a
/// buzz. The cascade sits at the nut end of the loop, where positions inside its share of the
/// string (this fraction of it, from the stop) are not represented.
pub const DISPERSION_BUDGET: f64 = 0.25;

/// Partials the dispersion fit considers (those below [`FIT_MAX_HZ`]).
const FIT_PARTIALS: [usize; 14] = [2, 3, 5, 8, 12, 16, 20, 25, 30, 36, 43, 52, 64, 80];

/// Highest frequency the dispersion fit considers, Hz.
const FIT_MAX_HZ: f64 = 3000.0;

/// Choose the allpass coefficient so the partials of a loop tuned to `f1_hz` follow a stiff
/// string with inharmonicity `b` (`f_n = n f0 sqrt(1 + B n^2)`), by least squares over partials
/// below 3 kHz. `n_total` is the whole loop delay at `f1_hz`; the cascade may use at most
/// [`DISPERSION_BUDGET`] of it.
pub fn design_dispersion(
    b: f64,
    f1_hz: f64,
    fs: f64,
    max_stages: usize,
    n_total: f64,
) -> DispersionDesign {
    let n_max = (FIT_MAX_HZ.min(0.4 * fs) / f1_hz).floor() as usize;
    if b <= 0.0 || n_max < 2 || max_stages == 0 {
        return DispersionDesign::NONE;
    }
    let budget = DISPERSION_BUDGET * n_total;
    let stages = max_stages.min(budget.floor() as usize).min(MAX_ALLPASS);
    if stages == 0 {
        return DispersionDesign::NONE;
    }
    let k = stages as f64;
    let f0 = f1_hz / (1.0 + b).sqrt();
    let d_req = |n: f64| fs / (f0 * (1.0 + b * n * n).sqrt());
    let w1 = 2.0 * PI * f1_hz / fs;
    // Relative delay error at a spread of partials, squared and summed.
    let cost = |a: f64| {
        let p1 = allpass_phase_delay(a, w1);
        let mut e = 0.0;
        for &n in FIT_PARTIALS.iter().filter(|&&n| n <= n_max) {
            let nf = n as f64;
            let wn = 2.0 * PI * nf * f0 * (1.0 + b * nf * nf).sqrt() / fs;
            let spread = k * (p1 - allpass_phase_delay(a, wn));
            let required = d_req(1.0) - d_req(nf);
            let rel = (spread - required) / d_req(nf);
            e += rel * rel;
        }
        e
    };
    // Lowest a allowed by the delay budget: k (1-a)/(1+a) <= budget.
    let c = (budget / k).max(1.0 + 1e-9);
    let a_floor = ((1.0 - c) / (1.0 + c)).max(-0.95);
    // Coarse grid, then golden-section refinement around the best grid point.
    const GRID: usize = 12;
    let step = -a_floor / GRID as f64;
    let mut best = (0.0, cost(0.0));
    for i in 1..=GRID {
        let a = -(i as f64) * step;
        let c = cost(a);
        if c < best.1 {
            best = (a, c);
        }
    }
    let (mut lo, mut hi) = ((best.0 - step).max(a_floor), (best.0 + step).min(0.0));
    let g = 0.618_033_988_75;
    for _ in 0..16 {
        let m1 = hi - g * (hi - lo);
        let m2 = lo + g * (hi - lo);
        if cost(m1) < cost(m2) {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    DispersionDesign { a: 0.5 * (lo + hi), stages }
}

/// Second-order IIR section (transposed direct form II), RBJ cookbook designs.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, z1: 0.0, z2: 0.0 }
    }
}

impl Biquad {
    fn set_raw(&mut self, b: [f64; 3], a: [f64; 3]) {
        let inv = 1.0 / a[0];
        self.b0 = (b[0] * inv) as f32;
        self.b1 = (b[1] * inv) as f32;
        self.b2 = (b[2] * inv) as f32;
        self.a1 = (a[1] * inv) as f32;
        self.a2 = (a[2] * inv) as f32;
    }

    fn w0(f_hz: f64, fs: f64) -> f64 {
        2.0 * PI * f_hz.clamp(1.0, 0.45 * fs) / fs
    }

    /// Resonant lowpass (unity gain at DC).
    pub fn set_lowpass(&mut self, f_hz: f64, q: f64, fs: f64) {
        let w = Self::w0(f_hz, fs);
        let (c, alpha) = (w.cos(), w.sin() / (2.0 * q.max(0.1)));
        self.set_raw(
            [(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0],
            [1.0 + alpha, -2.0 * c, 1.0 - alpha],
        );
    }

    /// Resonant highpass (unity gain at high frequencies).
    pub fn set_highpass(&mut self, f_hz: f64, q: f64, fs: f64) {
        let w = Self::w0(f_hz, fs);
        let (c, alpha) = (w.cos(), w.sin() / (2.0 * q.max(0.1)));
        self.set_raw(
            [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0],
            [1.0 + alpha, -2.0 * c, 1.0 - alpha],
        );
    }

    /// Peaking EQ: `db` at `f_hz`, bandwidth set by `q`.
    pub fn set_peak(&mut self, f_hz: f64, db: f64, q: f64, fs: f64) {
        let a = 10f64.powf(db / 40.0);
        let w = Self::w0(f_hz, fs);
        let (c, alpha) = (w.cos(), w.sin() / (2.0 * q.max(0.1)));
        self.set_raw(
            [1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a],
        );
    }

    /// Low shelf with gain `db` below `f_hz` (shelf slope 1).
    pub fn set_low_shelf(&mut self, f_hz: f64, db: f64, fs: f64) {
        let a = 10f64.powf(db / 40.0);
        let w = Self::w0(f_hz, fs);
        let (c, s) = (w.cos(), w.sin());
        let alpha = s / 2.0 * 2f64.sqrt();
        let k = 2.0 * a.sqrt() * alpha;
        self.set_raw(
            [
                a * ((a + 1.0) - (a - 1.0) * c + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * c),
                a * ((a + 1.0) - (a - 1.0) * c - k),
            ],
            [
                (a + 1.0) + (a - 1.0) * c + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * c),
                (a + 1.0) + (a - 1.0) * c - k,
            ],
        );
    }

    /// High shelf with gain `db` above `f_hz` (shelf slope 1).
    pub fn set_high_shelf(&mut self, f_hz: f64, db: f64, fs: f64) {
        let a = 10f64.powf(db / 40.0);
        let w = Self::w0(f_hz, fs);
        let (c, s) = (w.cos(), w.sin());
        let alpha = s / 2.0 * 2f64.sqrt();
        let k = 2.0 * a.sqrt() * alpha;
        self.set_raw(
            [
                a * ((a + 1.0) + (a - 1.0) * c + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
                a * ((a + 1.0) + (a - 1.0) * c - k),
            ],
            [
                (a + 1.0) - (a - 1.0) * c + k,
                2.0 * ((a - 1.0) - (a + 1.0) * c),
                (a + 1.0) - (a - 1.0) * c - k,
            ],
        );
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    /// Magnitude at `f_hz`.
    pub fn magnitude(&self, f_hz: f64, fs: f64) -> f64 {
        let w = 2.0 * PI * f_hz / fs;
        let z1 = num(w);
        let z2 = num(2.0 * w);
        let nr = self.b0 as f64 + self.b1 as f64 * z1.0 + self.b2 as f64 * z2.0;
        let ni = self.b1 as f64 * z1.1 + self.b2 as f64 * z2.1;
        let dr = 1.0 + self.a1 as f64 * z1.0 + self.a2 as f64 * z2.0;
        let di = self.a1 as f64 * z1.1 + self.a2 as f64 * z2.1;
        ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
    }
}

fn num(w: f64) -> (f64, f64) {
    (w.cos(), -w.sin())
}

/// One-pole lowpass `y += k (x - y)`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OnePole {
    k: f32,
    y: f32,
}

impl OnePole {
    /// Set the -3 dB frequency.
    pub fn set_cutoff(&mut self, f_hz: f32, fs: f32) {
        let f = f_hz.clamp(1.0, 0.49 * fs);
        self.k = 1.0 - (-2.0 * std::f32::consts::PI * f / fs).exp();
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.y += self.k * (x - self.y);
        self.y
    }

    pub fn reset(&mut self) {
        self.y = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staggered_preroll_matches_scalar_state() {
        for stages in 0..=MAX_ALLPASS {
            for a in [-0.95, -0.5, 0.0, 0.3, 0.95] {
                let mut filter = Dispersion::default();
                filter.set(-0.2, stages, 0);
                filter.process(0.8);
                filter.set(a, stages, 32);
                filter.process(0.25);
                for len in [0, 1, 2, 7, 15, 16, 17, 64, 127, 2048, 4096] {
                    let samples = (0..len).map(|i| ((i * 13 % 47) as f32 - 23.0) / 23.0);
                    let mut expected = filter.zeroed();
                    for v in samples.clone() {
                        expected.process(v);
                    }
                    let actual = filter.preroll(samples);
                    assert_eq!(expected.a.to_bits(), actual.a.to_bits());
                    assert_eq!(actual.a_left, 0);
                    assert_eq!(actual.stages, stages);
                    assert_eq!(expected.x1.map(f32::to_bits), actual.x1.map(f32::to_bits));
                    assert_eq!(expected.y1.map(f32::to_bits), actual.y1.map(f32::to_bits));
                }
            }
        }
    }

    #[test]
    fn loss_filter_is_passive_and_hits_targets() {
        let fs = 48000.0;
        for (lo, hi, corner, f1) in
            [(8.0, 1.0, 1000.0, 110.0), (12.0, 3.0, 800.0, 82.4), (6.0, 2.0, 1500.0, 660.0)]
        {
            let c = LossCoefs::design(lo, hi, corner, f1, fs);
            let mut last = f64::MAX;
            for i in 1..500 {
                let w = PI * i as f64 / 500.0;
                let m = c.magnitude(w);
                assert!(
                    m <= c.g + 1e-12 && m <= last + 1e-12,
                    "not passive or not monotonic at {w}"
                );
                last = m;
            }
            let gain = |t60: f64| 10f64.powf(-3.0 / (t60 * f1));
            assert!((c.magnitude(1e-6) - gain(lo)).abs() < 1e-9);
            assert!((c.magnitude(PI) - gain(hi)).abs() < 1e-9);
            let wc = 2.0 * PI * corner / fs;
            let mid = (gain(lo) * gain(hi)).sqrt();
            assert!((c.magnitude(wc) / mid - 1.0).abs() < 1e-6, "{} vs {mid}", c.magnitude(wc));
            assert!(c.phase_delay(2.0 * PI * f1 / fs) >= 0.0);
        }
    }

    #[test]
    fn loss_corner_holds_at_any_rate_and_mutes_keep_a_short_delay() {
        for fs in [44_100.0, 96_000.0, 192_000.0] {
            let c = LossCoefs::design(8.0, 3.0, 800.0, 82.4, fs);
            let gain = |t60: f64| 10f64.powf(-3.0 / (t60 * 82.4));
            let mid = (gain(8.0) * gain(3.0)).sqrt();
            let m = c.magnitude(2.0 * PI * 800.0 / fs);
            assert!((m / mid - 1.0).abs() < 1e-6, "{fs}: {m} vs {mid}");
        }
        // A full mute: low partials in 8 s, the rest in 20 ms.
        let c = LossCoefs::design(8.0, 0.02, 1000.0, 82.4, 192_000.0);
        assert!(c.dc_delay() <= LOSS_DELAY_MAX + 1e-9, "{}", c.dc_delay());
        assert!(c.magnitude(PI) <= c.g);
    }

    #[test]
    fn biquad_designs() {
        let fs = 48000.0;
        let mut b = Biquad::default();
        b.set_lowpass(4000.0, 2.0, fs);
        assert!((b.magnitude(20.0, fs) - 1.0).abs() < 1e-3);
        assert!((b.magnitude(4000.0, fs) - 2.0).abs() < 0.05);
        b.set_high_shelf(1000.0, 6.0, fs);
        assert!((20.0 * b.magnitude(15000.0, fs).log10() - 6.0).abs() < 0.3);
        assert!((20.0 * b.magnitude(20.0, fs).log10()).abs() < 0.1);
        b.set_low_shelf(1000.0, -6.0, fs);
        assert!((20.0 * b.magnitude(20.0, fs).log10() + 6.0).abs() < 0.3);
    }

    #[test]
    fn allpass_delay_at_dc() {
        let a = -0.5;
        let d = allpass_phase_delay(a, 1e-4);
        assert!((d - (1.0 - a) / (1.0 + a)).abs() < 1e-3);
    }

    #[test]
    fn dispersion_reaches_required_spread() {
        let fs = 48000.0;
        let f1 = 82.4;
        let b = 6e-5;
        let n_total = fs / f1;
        let d = design_dispersion(b, f1, fs, 4, n_total);
        assert!(d.a < 0.0 && d.stages == 4);
        let w1 = 2.0 * PI * f1 / fs;
        assert!(d.phase_delay(w1) < n_total * 0.25);
    }
}
