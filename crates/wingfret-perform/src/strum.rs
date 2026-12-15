//! Strummer settings, stroke timing and the pattern library.
//!
//! The performer turns a held chord into a stroke: strings ordered by pitch (down = low to high),
//! each plucked a little later than the previous one. The pattern player (in the engine) fires
//! strokes on a beat grid taken from the host's song position.

/// What held notes do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StrumMode {
    /// Notes are played as notes.
    #[default]
    Off,
    /// Notes played together are strummed at once.
    Strum,
    /// Held notes set the chord; the pattern strums it in time with the host.
    Pattern,
}

/// Which strings and frets a strummed chord uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VoicingMode {
    /// The notes played, fingered by the chord solver.
    #[default]
    AsPlayed,
    /// The chord is recognised and played with a guitar voicing (muted strings included).
    Guitar,
}

/// Direction of strokes started by notes (patterns and stroke keys set their own).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StrumDirection {
    #[default]
    Down,
    Up,
    Alternate,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrumSettings {
    pub mode: StrumMode,
    pub voicing: VoicingMode,
    pub direction: StrumDirection,
    /// Time from the first to the last string of a full stroke.
    pub time_ms: f32,
    /// -1 = fast start, slowing down; 0 = even; 1 = slow start, speeding up.
    pub curve: f32,
    /// Level change from the first to the last string of a stroke, dB.
    pub falloff_db: f32,
    /// Strings an up stroke reaches (from the highest).
    pub up_strings: u8,
    /// Notes this close after a stroke starts join it instead of starting a new one.
    pub window_ms: f32,
    /// Pattern index into [`PATTERNS`].
    pub pattern: u8,
    /// Swing of every second step (0 = straight, 1 = triplet feel at 2/3).
    pub swing: f32,
}

impl Default for StrumSettings {
    fn default() -> Self {
        Self {
            mode: StrumMode::Off,
            voicing: VoicingMode::AsPlayed,
            direction: StrumDirection::Alternate,
            time_ms: 28.0,
            curve: 0.0,
            falloff_db: -3.0,
            up_strings: 4,
            window_ms: 30.0,
            pattern: 1,
            swing: 0.0,
        }
    }
}

impl StrumSettings {
    /// Delay of the `k`-th of `m` strings in a stroke, ms.
    pub fn offset_ms(&self, k: usize, m: usize) -> f32 {
        if m <= 1 {
            return 0.0;
        }
        let x = k as f32 / (m - 1) as f32;
        // Exponent > 1 starts slowly; < 1 starts fast.
        let e = (2.0f32).powf(self.curve.clamp(-1.0, 1.0) * 1.5);
        self.time_ms.max(0.0) * x.powf(e)
    }

    /// Level of the `k`-th of `m` strings relative to the first.
    pub fn gain(&self, k: usize, m: usize) -> f32 {
        if m <= 1 {
            return 1.0;
        }
        10f32.powf(self.falloff_db * k as f32 / (m - 1) as f32 / 20.0)
    }
}

/// One step of a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Strum (down or up), accented or soft.
    Stroke { down: bool, accent: bool },
    /// Muted stroke: the fretting hand rests on the strings.
    Chuck { down: bool },
    /// Let the chord ring.
    Rest,
    /// Stop the strings.
    Mute,
}

/// A strumming pattern: steps on a grid of `step_beats`.
#[derive(Debug, Clone, Copy)]
pub struct Pattern {
    pub name: &'static str,
    pub step_beats: f64,
    /// `D`/`U` stroke, `d`/`u` soft stroke, `X`/`x` chuck down/up, `-` ring, `.` mute.
    pub steps: &'static str,
}

impl Pattern {
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn step(&self, i: usize) -> Step {
        match self.steps.as_bytes()[i % self.steps.len()] {
            b'D' => Step::Stroke { down: true, accent: true },
            b'd' => Step::Stroke { down: true, accent: false },
            b'U' => Step::Stroke { down: false, accent: true },
            b'u' => Step::Stroke { down: false, accent: false },
            b'X' => Step::Chuck { down: true },
            b'x' => Step::Chuck { down: false },
            b'.' => Step::Mute,
            _ => Step::Rest,
        }
    }

    /// Step for a signed beat index (handles pre-roll / negative beats cleanly).
    pub fn step_signed(&self, k: i64) -> Step {
        self.step(k.rem_euclid(self.steps.len() as i64) as usize)
    }

    /// Beat of step `k` (steps counted from beat 0) with swing on every second step.
    pub fn step_beat(&self, k: i64, swing: f32) -> f64 {
        let base = k as f64 * self.step_beats;
        if k.rem_euclid(2) == 1 {
            // Full swing moves the off step from 1/2 to 2/3 of the pair.
            base + swing.clamp(0.0, 1.0) as f64 * self.step_beats / 3.0
        } else {
            base
        }
    }
}

/// Built-in patterns. Indices are stored in projects: only append.
pub const PATTERNS: [Pattern; 9] = [
    Pattern { name: "Down Eighths", step_beats: 0.5, steps: "DdDdDdDd" },
    Pattern { name: "Folk (D DU UDU)", step_beats: 0.5, steps: "D-Du-uDu" },
    Pattern { name: "Pop Sixteenths", step_beats: 0.25, steps: "D-d-D-du-uDu-uDu" },
    Pattern { name: "Funk Sixteenths", step_beats: 0.25, steps: "DxuxDXuxdxUXDxux" },
    Pattern { name: "Chuck Groove", step_beats: 0.5, steps: "D-Xu-uXu" },
    Pattern { name: "Reggae Offbeat", step_beats: 0.5, steps: ".D.D.D.D" },
    Pattern { name: "Gallop", step_beats: 0.25, steps: "D-ddD-ddD-ddD-dd" },
    Pattern { name: "Waltz (3/4)", step_beats: 0.5, steps: "D-DuDu" },
    Pattern { name: "Whole Notes", step_beats: 4.0, steps: "D" },
];

/// Fires pattern steps exactly once each as the song position moves, across blocks, tempo
/// changes, loops and jumps. Pure: tested on its own.
#[derive(Debug, Clone, Copy, Default)]
pub struct StepClock {
    /// Last step fired.
    last: Option<i64>,
    /// Song position where the previous range ended.
    end: Option<f64>,
}

impl StepClock {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Steps of `p` whose beat lies in `[from, to)`; a range that does not start where the
    /// previous one ended (jump, loop) restarts the count. Calls `f(step, beat)` for each.
    pub fn steps(
        &mut self,
        p: &Pattern,
        swing: f32,
        from: f64,
        to: f64,
        mut f: impl FnMut(i64, f64),
    ) {
        if !from.is_finite() || !to.is_finite() || to <= from || p.step_beats <= 0.0 {
            return;
        }
        if self.end.is_none_or(|e| (e - from).abs() > 1e-6 * (1.0 + from.abs())) {
            self.last = None;
        }
        self.end = Some(to);
        // First candidate step (swing moves steps later by less than one step).
        let start = (from / p.step_beats).floor();
        if !start.is_finite() || start.abs() > 1.0e12 {
            return;
        }
        let mut k = start as i64 - 1;
        loop {
            let b = p.step_beat(k, swing);
            if b >= to {
                break;
            }
            if b >= from && self.last.is_none_or(|l| k > l) {
                self.last = Some(k);
                f(k, b);
            }
            k += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_span_the_stroke_and_curve_shapes_them() {
        let mut s = StrumSettings { time_ms: 30.0, ..Default::default() };
        assert_eq!(s.offset_ms(0, 6), 0.0);
        assert!((s.offset_ms(5, 6) - 30.0).abs() < 1e-4);
        assert!((s.offset_ms(2, 5) - 15.0).abs() < 1e-4);
        s.curve = 1.0;
        assert!(s.offset_ms(2, 5) < 15.0, "slow start");
        s.curve = -1.0;
        assert!(s.offset_ms(2, 5) > 15.0, "fast start");
        assert!((s.gain(5, 6) - 10f32.powf(-3.0 / 20.0)).abs() < 1e-5);
    }

    #[test]
    fn patterns_parse() {
        for p in PATTERNS {
            assert!(!p.is_empty() && p.step_beats > 0.0, "{}", p.name);
            for i in 0..p.len() {
                let _ = p.step(i);
            }
        }
        assert_eq!(PATTERNS[3].step(1), Step::Chuck { down: false });
    }

    /// A host playing in blocks: steps fire once each, at their beats, through a tempo change
    /// and a loop.
    #[test]
    fn step_clock_survives_blocks_tempo_changes_and_loops() {
        let p = &PATTERNS[2]; // sixteenths
        let mut clock = StepClock::default();
        let mut fired = Vec::new();
        let fs = 48_000.0;
        let block = 480usize;
        let mut beat = 0.0f64;
        // 4 beats at 120 bpm, 4 beats at 90 bpm, then loop back to beat 2 and play 2 beats.
        let mut play = |beat: &mut f64, until: f64, bpm: f64, fired: &mut Vec<(i64, f64)>| {
            while *beat < until - 1e-9 {
                let span = (block as f64 / fs * bpm / 60.0).min(until - *beat);
                clock.steps(p, 0.0, *beat, *beat + span, |k, b| fired.push((k, b)));
                *beat += span;
            }
        };
        play(&mut beat, 4.0, 120.0, &mut fired);
        play(&mut beat, 8.0, 90.0, &mut fired);
        beat = 2.0;
        play(&mut beat, 4.0, 120.0, &mut fired);
        let ks: Vec<i64> = fired.iter().map(|f| f.0).collect();
        let mut expect: Vec<i64> = (0..32).collect();
        expect.extend(8..16);
        assert_eq!(ks, expect);
        for (k, b) in fired {
            assert!((b - k as f64 * 0.25).abs() < 1e-9);
        }
    }

    #[test]
    fn swing_delays_off_steps() {
        let p = &PATTERNS[0];
        assert_eq!(p.step_beat(2, 1.0), 1.0);
        assert!((p.step_beat(1, 1.0) - (0.5 + 0.5 / 3.0)).abs() < 1e-9);
    }

    #[test]
    fn step_clock_ignores_non_finite_and_wraps_negative_steps() {
        let mut clock = StepClock::default();
        let waltz = &PATTERNS[7]; // len 6
        let mut fired = Vec::new();
        clock.steps(waltz, 0.0, f64::NAN, 1.0, |k, _| fired.push(k));
        clock.steps(waltz, 0.0, 0.0, f64::INFINITY, |k, _| fired.push(k));
        assert!(fired.is_empty());
        assert_eq!(waltz.step_signed(-1), waltz.step(5));
        assert_eq!(waltz.step_signed(-6), waltz.step(0));
    }
}
