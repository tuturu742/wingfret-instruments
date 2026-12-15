//! Fingering solver: which string and fret plays each note.
//!
//! Two entry points: [`Fretboard::solve_note`] for notes played one after another (causal, tracks
//! the hand) and [`Fretboard::solve_chord`] for notes that start together (joint assignment). Costs
//! come from [`FingeringWeights`] in the instrument file. Real-time safe: no allocation, and the
//! chord search has a fixed node budget.

use wingfret_instrument::{FingeringWeights, InstrumentDef, MAX_STRINGS};

/// What a string is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Occupancy {
    #[default]
    Free,
    /// Still sounding after its key was released (let ring, sustain pedal).
    Ringing,
    /// Its key is held.
    Held,
}

/// The fretting hand and the strings, as the solver sees them.
#[derive(Debug, Clone, Copy)]
pub struct BoardState {
    pub occ: [Occupancy; MAX_STRINGS],
    pub fret: [f32; MAX_STRINGS],
    /// Fret under the index finger.
    pub hand: f32,
    /// User-chosen hand position that overrides tracking (manual override from the fretboard).
    pub hand_lock: Option<f32>,
}

impl Default for BoardState {
    fn default() -> Self {
        Self {
            occ: [Occupancy::Free; MAX_STRINGS],
            fret: [0.0; MAX_STRINGS],
            hand: 1.0,
            hand_lock: None,
        }
    }
}

/// A note placed on the neck.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub string: usize,
    pub fret: f32,
}

/// Static description of the neck.
#[derive(Debug, Clone)]
pub struct Fretboard {
    n: usize,
    open: [f32; MAX_STRINGS],
    scale_mm: [f32; MAX_STRINGS],
    frets: f32,
    capo: f32,
    w: FingeringWeights,
}

/// Frets covered by the hand without moving (index to little finger).
const HAND_WIDTH_FRETS: f32 = 3.0;
/// Cost added when a stretch exceeds the comfortable span, plus a cost per millimetre beyond it.
const OVER_SPAN: f32 = 100.0;
const OVER_SPAN_PER_MM: f32 = 2.0;
/// Stretches beyond this multiple of the comfortable span are rejected as unplayable.
const HARD_SPAN: f32 = 1.3;
/// Chord search node budget.
const MAX_NODES: u32 = 50_000;
/// Most notes a chord can have (one per string).
pub const MAX_CHORD: usize = MAX_STRINGS;

impl Fretboard {
    pub fn new(inst: &InstrumentDef) -> Self {
        let n = inst.strings.len().min(MAX_STRINGS);
        let mut open = [0.0; MAX_STRINGS];
        let mut scale_mm = [0.0; MAX_STRINGS];
        for (s, d) in inst.strings.iter().take(n).enumerate() {
            open[s] = d.note;
            scale_mm[s] = d.scale_length_m * 1000.0;
        }
        let frets = if inst.fret_count == 0 { 24.0 } else { inst.fret_count as f32 };
        Self { n, open, scale_mm, frets, capo: 0.0, w: inst.fingering }
    }

    pub fn set_capo(&mut self, capo: f32) {
        self.capo = capo.clamp(0.0, 12.0);
    }

    pub fn capo(&self) -> f32 {
        self.capo
    }

    pub fn string_count(&self) -> usize {
        self.n
    }

    pub fn fret_count(&self) -> f32 {
        (self.frets - self.capo).max(0.0)
    }

    /// Fret needed on string `s` for `pitch` (relative to the capo), if it is on the neck.
    pub fn fret_for(&self, s: usize, pitch: f32) -> Option<f32> {
        let f = pitch - (self.open[s] + self.capo);
        let max_fret = self.fret_count();
        (f > -0.01 && f < max_fret + 0.01).then_some(f.max(0.0))
    }

    /// Is `pitch` playable on any string?
    pub fn playable(&self, pitch: f32) -> bool {
        (0..self.n).any(|s| self.fret_for(s, pitch).is_some())
    }

    /// Distance of a fret wire (relative to the capo) from the nut, millimetres.
    fn wire_mm(&self, s: usize, f: f32) -> f32 {
        self.scale_mm[s] * (1.0 - (-(f + self.capo) / 12.0).exp2())
    }

    /// Cost of the hand reaching fret `f` from `hand`.
    fn move_cost(&self, st: &BoardState, f: f32) -> f32 {
        let (hand, weight) = match st.hand_lock {
            Some(h) => (h, self.w.move_per_fret * 3.0),
            None => (st.hand, self.w.move_per_fret),
        };
        if f <= 0.0 {
            // Open strings need no fretting hand, unless the user locked a position: then an open
            // string counts as far away as the nut.
            return if st.hand_lock.is_some() { (hand - 1.0).max(0.0) * weight } else { 0.0 };
        }
        let d = if f < hand {
            hand - f
        } else if f > hand + HAND_WIDTH_FRETS {
            f - hand - HAND_WIDTH_FRETS
        } else {
            0.0
        };
        d * weight
    }

    fn occupancy_cost(&self, o: Occupancy) -> f32 {
        match o {
            Occupancy::Free => 0.0,
            Occupancy::Ringing => self.w.cut_ringing,
            Occupancy::Held => self.w.steal_held,
        }
    }

    fn base_cost(&self, f: f32) -> f32 {
        if f <= 0.0 { -self.w.open_string } else { self.w.height_per_fret * f }
    }

    fn stretch_cost(&self, span_mm: f32) -> f32 {
        let over = span_mm - self.w.max_span_mm;
        if over > 0.0 { OVER_SPAN + over * OVER_SPAN_PER_MM } else { 0.0 }
    }

    /// Widest stretch (mm) among fretted placements.
    fn span_mm(&self, fretted: &[(usize, f32)]) -> f32 {
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        for &(s, f) in fretted {
            if f > 0.0 {
                // The finger sits just behind the wire: measure from the previous wire for the
                // lowest note so a one-fret "span" is not zero.
                lo = lo.min(self.wire_mm(s, (f - 1.0).max(0.0)));
                hi = hi.max(self.wire_mm(s, f));
            }
        }
        if hi < lo { 0.0 } else { hi - lo }
    }

    /// Best place for one new note, given what the other strings are doing. `legato_from` is the
    /// string of the note this one continues (hammer-on, pull-off, slide), if any.
    pub fn solve_note(
        &self,
        st: &BoardState,
        pitch: f32,
        legato_from: Option<usize>,
    ) -> Option<Placement> {
        let mut held = [(0usize, 0.0f32); MAX_STRINGS];
        let mut best: Option<(Placement, f32)> = None;
        for s in 0..self.n {
            let Some(f) = self.fret_for(s, pitch) else { continue };
            let mut cost = self.base_cost(f) + self.move_cost(st, f);
            if legato_from == Some(s) {
                cost -= self.w.legato_same_string;
            } else {
                cost += self.occupancy_cost(st.occ[s]);
            }
            // Stretch against the other held notes.
            let mut k = 0;
            for o in 0..self.n {
                if o != s && st.occ[o] == Occupancy::Held && legato_from != Some(o) {
                    held[k] = (o, st.fret[o]);
                    k += 1;
                }
            }
            held[k] = (s, f);
            cost += self.stretch_cost(self.span_mm(&held[..=k]));
            if best.is_none_or(|b| cost < b.1) {
                best = Some((Placement { string: s, fret: f }, cost));
            }
        }
        best.map(|b| b.0)
    }

    /// Joint placement of notes that start together. Writes one placement per pitch (in the
    /// order given) into `out`; returns false if no assignment exists (more notes than strings,
    /// or a note off the neck), in which case `out` holds the best partial result with `None`
    /// for notes that could not be placed.
    pub fn solve_chord(
        &self,
        st: &BoardState,
        pitches: &[f32],
        out: &mut [Option<Placement>],
    ) -> bool {
        let k = pitches.len().min(MAX_CHORD).min(out.len());
        for o in out.iter_mut() {
            *o = None;
        }
        // Order notes from the lowest pitch: low notes have fewer choices.
        let mut order = [0usize; MAX_CHORD];
        for (i, o) in order.iter_mut().enumerate().take(k) {
            *o = i;
        }
        order[..k].sort_unstable_by(|&a, &b| pitches[a].total_cmp(&pitches[b]));

        let mut search = Search {
            board: self,
            st,
            pitches,
            order: &order[..k],
            cur: [None; MAX_CHORD],
            best: [None; MAX_CHORD],
            best_cost: f32::MAX,
            used: [false; MAX_STRINGS],
            nodes: 0,
        };
        search.dfs(0, 0.0);
        if search.best_cost == f32::MAX {
            // Place what can be placed, one by one.
            let mut tmp = *st;
            for &i in &order[..k] {
                if let Some(p) = self.solve_note(&tmp, pitches[i], None)
                    && tmp.occ[p.string] != Occupancy::Held
                {
                    tmp.occ[p.string] = Occupancy::Held;
                    tmp.fret[p.string] = p.fret;
                    out[i] = Some(p);
                }
            }
            return false;
        }
        out[..k].copy_from_slice(&search.best[..k]);
        true
    }

    /// Final cost terms that need the whole chord: stretch, hand move, muted inner strings.
    fn chord_cost(&self, st: &BoardState, places: &[Option<Placement>]) -> f32 {
        let mut fretted = [(0usize, 0.0f32); MAX_STRINGS * 2];
        let mut k = 0;
        let mut lo_s = usize::MAX;
        let mut hi_s = 0;
        let mut used = [false; MAX_STRINGS];
        let mut min_fret = f32::MAX;
        for p in places.iter().flatten() {
            fretted[k] = (p.string, p.fret);
            k += 1;
            used[p.string] = true;
            lo_s = lo_s.min(p.string);
            hi_s = hi_s.max(p.string);
            if p.fret > 0.0 {
                min_fret = min_fret.min(p.fret);
            }
        }
        for s in 0..self.n {
            if !used[s] && st.occ[s] == Occupancy::Held {
                fretted[k] = (s, st.fret[s]);
                k += 1;
            }
        }
        let span = self.span_mm(&fretted[..k]);
        if span > self.w.max_span_mm * HARD_SPAN {
            return f32::INFINITY;
        }
        let mut cost = self.stretch_cost(span);
        if min_fret < f32::MAX {
            cost += self.move_cost(st, min_fret);
        } else if st.hand_lock.is_some() {
            cost += self.move_cost(st, 0.0);
        }
        if lo_s < hi_s {
            for s in lo_s + 1..hi_s {
                if !used[s] {
                    cost += self.w.inner_gap;
                }
            }
        }
        cost
    }
}

struct Search<'a> {
    board: &'a Fretboard,
    st: &'a BoardState,
    pitches: &'a [f32],
    order: &'a [usize],
    cur: [Option<Placement>; MAX_CHORD],
    best: [Option<Placement>; MAX_CHORD],
    best_cost: f32,
    used: [bool; MAX_STRINGS],
    nodes: u32,
}

impl Search<'_> {
    fn dfs(&mut self, depth: usize, partial: f32) {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return;
        }
        let b = self.board;
        if depth == self.order.len() {
            let total =
                partial + b.chord_cost(self.st, &self.cur[..self.pitches.len().min(MAX_CHORD)]);
            if total < self.best_cost {
                self.best_cost = total;
                self.best = self.cur;
            }
            return;
        }
        // The best possible remaining per-note cost is bounded below by -open_string each.
        let remaining = (self.order.len() - depth) as f32;
        if partial - remaining * b.w.open_string >= self.best_cost {
            return;
        }
        let i = self.order[depth];
        for s in 0..b.n {
            if self.used[s] {
                continue;
            }
            let Some(f) = b.fret_for(s, self.pitches[i]) else { continue };
            let c = b.base_cost(f) + b.occupancy_cost(self.st.occ[s]);
            self.used[s] = true;
            self.cur[i] = Some(Placement { string: s, fret: f });
            self.dfs(depth + 1, partial + c);
            self.cur[i] = None;
            self.used[s] = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Fretboard {
        Fretboard::new(
            &wingfret_instrument::parse(include_str!("../../../instruments/wren.toml"))
                .unwrap()
                .def,
        )
    }

    /// Chord as frets from string 6 to string 1 ("x" = unused), like a chord chart.
    fn chart(b: &Fretboard, pitches: &[f32]) -> String {
        let mut out = [None; MAX_CHORD];
        assert!(b.solve_chord(&BoardState::default(), pitches, &mut out));
        let mut frets =
            ["x".to_string(), "x".into(), "x".into(), "x".into(), "x".into(), "x".into()];
        for p in out.iter().take(pitches.len()).flatten() {
            frets[5 - p.string] = format!("{}", p.fret as i32);
        }
        frets.join("")
    }

    #[test]
    fn open_chords_come_out_as_players_play_them() {
        let b = board();
        assert_eq!(chart(&b, &[40.0, 47.0, 52.0, 56.0, 59.0, 64.0]), "022100"); // E
        assert_eq!(chart(&b, &[48.0, 52.0, 55.0, 60.0, 64.0]), "x32010"); // C
        assert_eq!(chart(&b, &[45.0, 52.0, 57.0, 61.0, 64.0]), "x02220"); // A
        assert_eq!(chart(&b, &[50.0, 57.0, 62.0, 66.0]), "xx0232"); // D
    }

    #[test]
    fn barre_and_power_chords_stay_within_reach() {
        let b = board();
        // F major barre (133211) has no open alternative.
        assert_eq!(chart(&b, &[41.0, 48.0, 53.0, 57.0, 60.0, 65.0]), "133211");
        // A5 power chord.
        let c = chart(&b, &[45.0, 52.0, 57.0]);
        assert!(c == "577xxx" || c == "x022xx", "{c}");
    }

    #[test]
    fn chord_results_never_exceed_the_span_or_reuse_a_string() {
        let b = board();
        let st = BoardState::default();
        // Triads, sevenths and open voicings with roots from A2 to A3.
        let mut solved = 0;
        for root in 45..=57 {
            for shape in [[0, 4, 7, 12], [0, 3, 7, 12], [0, 4, 7, 10], [0, 7, 12, 16]] {
                let pitches: Vec<f32> = shape.iter().map(|&i| (root + i) as f32).collect();
                let mut out = [None; MAX_CHORD];
                if !b.solve_chord(&st, &pitches, &mut out) {
                    continue;
                }
                solved += 1;
                let mut used = [false; MAX_STRINGS];
                let mut fretted = Vec::new();
                for p in out.iter().take(pitches.len()).flatten() {
                    assert!(!used[p.string]);
                    used[p.string] = true;
                    fretted.push((p.string, p.fret));
                }
                // Awkward voicings may need a stretch, but never a big one.
                assert!(
                    b.span_mm(&fretted) <= b.w.max_span_mm * HARD_SPAN,
                    "root {root} {shape:?}: {fretted:?}"
                );
                // Deterministic.
                let mut again = [None; MAX_CHORD];
                b.solve_chord(&st, &pitches, &mut again);
                assert_eq!(out, again);
            }
        }
        assert!(solved >= 40, "only {solved} of 52 chords solved");
    }

    #[test]
    fn more_notes_than_strings_fails_cleanly() {
        let b = board();
        let pitches = [40.0, 45.0, 50.0, 55.0, 59.0, 64.0, 69.0];
        let mut out = [None; MAX_CHORD];
        assert!(!b.solve_chord(&BoardState::default(), &pitches, &mut out));
        assert!(out.iter().take(7).filter(|p| p.is_some()).count() <= 6);
    }

    #[test]
    fn scale_run_stays_in_position() {
        let b = board();
        // A minor pentatonic from the 5th fret: the hand should stay around fret 5.
        let mut st = BoardState { hand: 5.0, ..Default::default() };
        for p in [45.0, 48.0, 50.0, 52.0, 55.0, 57.0, 60.0, 62.0, 64.0, 67.0, 69.0, 72.0] {
            let pl = b.solve_note(&st, p, None).unwrap();
            assert!(pl.fret == 0.0 || (4.0..=8.0).contains(&pl.fret), "pitch {p}: {pl:?}");
            if pl.fret > 0.0 {
                st.hand = st.hand.min(pl.fret).max(pl.fret - HAND_WIDTH_FRETS);
            }
        }
    }

    #[test]
    fn hand_lock_moves_notes_up_the_neck() {
        let b = board();
        let st = BoardState { hand_lock: Some(12.0), ..Default::default() };
        let pl = b.solve_note(&st, 64.0, None).unwrap();
        assert!(pl.fret >= 9.0, "{pl:?}");
    }

    #[test]
    fn legato_prefers_the_same_string() {
        let b = board();
        let mut st = BoardState::default();
        st.occ[2] = Occupancy::Held;
        st.fret[2] = 5.0; // C4 on the G string
        let pl = b.solve_note(&st, 62.0, Some(2)).unwrap(); // D4: hammer to fret 7 on G
        assert_eq!(pl, Placement { string: 2, fret: 7.0 });
    }
}
