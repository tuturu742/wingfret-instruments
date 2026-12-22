//! Course solver (A4): which course and fret plays each requested key.
//!
//! Pure and allocation-free: fixed arrays, at most [`MAX_COURSES`] requests searched jointly.
//! Event ownership, pair timing, the note ledger and overflow are separate parts.
//!
//! Requests that arrive on one sample are solved together, so the answer does not depend on
//! the order the keys arrived in. The best assignment is the smallest by, in order:
//! 1. requests left unplaced;
//! 2. held courses taken over (a key that is still down keeps its string when possible);
//! 3. missed retakes: a key whose own pitch still rings on a released course goes back to
//!    that course, as a player re-striking a note picks the same string;
//! 4. ringing courses of another pitch cut short (a silent course is preferred);
//! 5. stretch: the distance along the neck, beyond what a hand covers, between the lowest and
//!    highest fretted notes, new and still held (open strings are free);
//! 6. hand span in frets over the same notes;
//! 7. hand shift: frets outside the reach of the remembered hand position;
//! 8. sum of frets above the capo;
//! 9. level, then youth, of the ringing notes cut: the quieter and older one goes first;
//! 10. the assignment that gives lower keys to lower-numbered courses.
//!
//! Reach is a distance, [`HAND_REACH_M`], not a count of frets: frets narrow up the neck and
//! with a shorter scale, so the same hand covers three frets above the first on a long scale,
//! six from the twelfth, and five in first position on a concert ukulele.
//!
//! A chosen course is honoured or refused; it is never moved to satisfy a preference.
//! The solver keeps no state: the engine passes the board, including the hand position it
//! remembers and lets lapse. A course is playable at absolute frets
//! `max(first_fret, capo)..=last_fret`, and `open_midi` of its primary member is the pitch at
//! `first_fret`.

use wingfret_acoustic_def::{AcousticDef, CourseIndex, MAX_COURSES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub key: u8,
    /// A course the player chose; the solver then only checks the fret range.
    pub course: Option<CourseIndex>,
    /// A natural harmonic: `key` is the pitch that sounds, and the course stays unfretted.
    pub harmonic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub course: CourseIndex,
    /// Absolute fret from the nut, as `AcousticVoiceBank::set_stop` expects.
    pub stop_frets: u8,
    /// Zero for an ordinary note. For a harmonic, the partial that sounds: the string is
    /// touched at `1 / partial` of its vibrating length.
    pub partial: u8,
}

/// Natural harmonics a key can ask for, as `(semitones above the unfretted course, partial)`.
/// Partials 2 and 4 are exact octaves. Keys 19 and 28 semitones up are the nearest keys to
/// partials 3 and 5, which sound 1.96 cents above and 13.69 cents below those keys on an
/// ideal string: a harmonic is a whole multiple of the string's pitch, not a tempered note.
pub const HARMONIC_KEYS: [(u8, u8); 4] = [(12, 2), (19, 3), (24, 4), (28, 5)];

/// The distance along the neck a hand covers without moving, index to little finger, in
/// metres. Frets 1 to 4 on a 648 mm scale are 97 mm apart.
pub const HAND_REACH_M: f64 = 0.100;

/// Fret positions are tabulated up to this fret; a higher one counts as this one.
const FRET_TABLE: usize = 48;
const REACH_TENTH_MM: u16 = (HAND_REACH_M * 10_000.0) as u16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Occupancy {
    #[default]
    Free,
    /// Still sounding after its key was released (let ring, sustain pedal).
    Ringing,
    /// Its key is down.
    Held,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CourseUse {
    pub occupancy: Occupancy,
    /// Absolute fret of the held or ringing note.
    pub stop_frets: u8,
    /// Key of the held or ringing note.
    pub key: u8,
    /// Loudest member level of a ringing course, m/s. Tie-break only.
    pub level: f32,
    /// Samples since the course was last struck, saturating. Tie-break only.
    pub age_samples: u32,
}

/// What the solver may look at. The engine owns and updates it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Board {
    pub capo: u8,
    pub courses: [CourseUse; MAX_COURSES],
    /// Fret under the index finger, while the engine still remembers it.
    pub hand: Option<u8>,
}

impl Board {
    /// A board with only held notes, as `held[c] = Some(fret)`.
    pub fn held(capo: u8, held: &[Option<u8>; MAX_COURSES]) -> Self {
        let mut board = Self { capo, ..Self::default() };
        for (course, stop) in board.courses.iter_mut().zip(held) {
            if let Some(stop_frets) = *stop {
                *course =
                    CourseUse { occupancy: Occupancy::Held, stop_frets, ..CourseUse::default() };
            }
        }
        board
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Cost {
    unplaced: u8,
    held_taken: u8,
    missed_retakes: u8,
    ringing_cut: u8,
    /// Sum of the partial numbers of the harmonics: the lowest partial that can sound a key
    /// is the strongest and the easiest to play.
    partials: u8,
    /// Tenths of a millimetre by which the fretted notes span more than a hand covers.
    stretch: u16,
    span: u8,
    shift: u16,
    frets: u16,
    loud: u32,
    young: u32,
}

#[derive(Clone, Debug)]
pub struct Solver {
    courses: usize,
    /// MIDI pitch of each course's primary member at `first[c]`.
    open: [u8; MAX_COURSES],
    first: [u8; MAX_COURSES],
    last: [u8; MAX_COURSES],
    /// Distance of each absolute fret from the nut, in tenths of a millimetre.
    fret_pos: [u16; FRET_TABLE],
}

struct Search<'a> {
    solver: &'a Solver,
    board: &'a Board,
    requests: [Request; MAX_COURSES],
    count: usize,
    used: [bool; MAX_COURSES],
    current: [Option<Placement>; MAX_COURSES],
    best: [Option<Placement>; MAX_COURSES],
    best_cost: Option<Cost>,
}

impl Solver {
    pub fn new(def: &AcousticDef) -> Self {
        let mut s = Self {
            courses: def.courses.len().min(MAX_COURSES),
            open: [0; MAX_COURSES],
            first: [0; MAX_COURSES],
            last: [0; MAX_COURSES],
            fret_pos: [0; FRET_TABLE],
        };
        // The neck's scale: a course's scale length is defined at its first fret, so the
        // whole neck is that length carried back to the nut. The longest course decides.
        let mut neck_m = 0.0f64;
        for (c, course) in def.courses.iter().take(MAX_COURSES).enumerate() {
            let slot =
                usize::from(course.primary_member.min(course.count.saturating_sub(1)).min(1));
            let member = usize::from(course.members[slot]);
            s.open[c] = def.members.get(member).map_or(0, |m| m.open_midi);
            s.first[c] = course.first_fret;
            s.last[c] = course.last_fret;
            let scale_m = def.members.get(member).map_or(0.0, |m| m.scale_length_m);
            if scale_m.is_finite() && scale_m > 0.0 {
                neck_m = neck_m.max(scale_m * (f64::from(course.first_fret) / 12.0).exp2());
            }
        }
        for (fret, pos) in s.fret_pos.iter_mut().enumerate() {
            let from_nut_m = neck_m * (1.0 - (-(fret as f64) / 12.0).exp2());
            *pos = (from_nut_m * 10_000.0).round().clamp(0.0, f64::from(u16::MAX)) as u16;
        }
        s
    }

    /// Distance of an absolute fret from the nut, in tenths of a millimetre.
    fn fret_pos(&self, fret: u8) -> u16 {
        self.fret_pos[usize::from(fret).min(FRET_TABLE - 1)]
    }

    /// The highest fret a hand whose index finger is at `hand` covers without moving.
    pub fn reach_top(&self, hand: u8) -> u8 {
        let limit = self.fret_pos(hand).saturating_add(REACH_TENTH_MM);
        let mut top = hand;
        while usize::from(top) + 1 < FRET_TABLE && self.fret_pos(top + 1) <= limit {
            top += 1;
        }
        top
    }

    /// The lowest index-finger fret from which a hand still covers `fret`.
    pub fn reach_bottom(&self, fret: u8) -> u8 {
        let fret = fret.min(FRET_TABLE as u8 - 1);
        let mut bottom = fret;
        while bottom > 0 && self.fret_pos(fret) - self.fret_pos(bottom - 1) <= REACH_TENTH_MM {
            bottom -= 1;
        }
        bottom
    }

    /// Where the hand is after fretting `fret`: it moves only as far as it must.
    pub fn hand_after(&self, hand: Option<u8>, fret: u8) -> u8 {
        hand.map_or(fret, |hand| hand.min(fret).max(self.reach_bottom(fret)))
    }

    pub fn courses(&self) -> usize {
        self.courses
    }

    /// The absolute fret at which `course` sounds `key` under `capo`, if it can.
    pub fn stop_for(&self, course: usize, key: u8, capo: u8) -> Option<u8> {
        if course >= self.courses {
            return None;
        }
        let lowest = self.first[course].max(capo);
        let stop = i16::from(key) - i16::from(self.open[course]) + i16::from(self.first[course]);
        (stop >= i16::from(lowest) && stop <= i16::from(self.last[course])).then_some(stop as u8)
    }

    /// The partial of `course` that sounds `key` as a natural harmonic under `capo`, with the
    /// stop the course is left at: unfretted, which under a capo is the capo's fret.
    pub fn harmonic_for(&self, course: usize, key: u8, capo: u8) -> Option<(u8, u8)> {
        if course >= self.courses {
            return None;
        }
        let stop = self.first[course].max(capo);
        if stop > self.last[course] {
            return None;
        }
        let unfretted = i16::from(self.open[course]) + i16::from(stop - self.first[course]);
        let above = i16::from(key) - unfretted;
        HARMONIC_KEYS
            .iter()
            .find(|&&(semitones, _)| i16::from(semitones) == above)
            .map(|&(_, partial)| (stop, partial))
    }

    /// Places `requests` (same sample) on `board` and writes one entry per request into `out`.
    /// Requests beyond [`MAX_COURSES`], and `out` entries beyond the requests, are `None`.
    /// Returns how many requests were placed.
    pub fn solve(
        &self,
        board: &Board,
        requests: &[Request],
        out: &mut [Option<Placement>],
    ) -> usize {
        out.fill(None);
        let count = requests.len().min(MAX_COURSES).min(out.len());
        // Search in key order so the result does not depend on arrival order.
        let mut order = [0usize; MAX_COURSES];
        for (i, slot) in order.iter_mut().enumerate().take(count) {
            *slot = i;
        }
        for i in 1..count {
            let mut j = i;
            while j > 0 && requests[order[j - 1]].key > requests[order[j]].key {
                order.swap(j - 1, j);
                j -= 1;
            }
        }
        let mut search = Search {
            solver: self,
            board,
            requests: [Request { key: 0, course: None, harmonic: false }; MAX_COURSES],
            count,
            used: [false; MAX_COURSES],
            current: [None; MAX_COURSES],
            best: [None; MAX_COURSES],
            best_cost: None,
        };
        for i in 0..count {
            search.requests[i] = requests[order[i]];
        }
        search.place(0);
        let mut placed = 0;
        for i in 0..count {
            out[order[i]] = search.best[i];
            placed += usize::from(search.best[i].is_some());
        }
        placed
    }
}

impl Search<'_> {
    fn place(&mut self, i: usize) {
        if i == self.count {
            let cost = self.cost();
            if self.best_cost.is_none_or(|best| cost < best) {
                self.best_cost = Some(cost);
                self.best = self.current;
            }
            return;
        }
        let request = self.requests[i];
        for c in 0..self.solver.courses {
            if self.used[c] || request.course.is_some_and(|forced| usize::from(forced.0) != c) {
                continue;
            }
            let found = if request.harmonic {
                self.solver.harmonic_for(c, request.key, self.board.capo)
            } else {
                self.solver.stop_for(c, request.key, self.board.capo).map(|stop| (stop, 0))
            };
            let Some((stop_frets, partial)) = found else {
                continue;
            };
            self.used[c] = true;
            self.current[i] = Some(Placement { course: CourseIndex(c as u8), stop_frets, partial });
            self.place(i + 1);
            self.used[c] = false;
        }
        // Leaving the request unplaced comes last, so any equal-cost placement wins.
        self.current[i] = None;
        self.place(i + 1);
    }

    fn cost(&self) -> Cost {
        let board = self.board;
        let mut cost = Cost {
            unplaced: 0,
            held_taken: 0,
            missed_retakes: 0,
            ringing_cut: 0,
            partials: 0,
            stretch: 0,
            span: 0,
            shift: 0,
            frets: 0,
            loud: 0,
            young: 0,
        };
        let (mut low, mut high) = (u8::MAX, 0u8);
        let lowest = |course: usize| self.solver.first[course].max(board.capo);
        for (i, placement) in self.current[..self.count].iter().enumerate() {
            let Some(p) = placement else {
                cost.unplaced += 1;
                continue;
            };
            let request = self.requests[i];
            let c = usize::from(p.course.0);
            let used = board.courses[c];
            let retake = used.occupancy == Occupancy::Ringing && used.key == request.key;
            match used.occupancy {
                Occupancy::Held => cost.held_taken += 1,
                Occupancy::Ringing if !retake => {
                    cost.ringing_cut += 1;
                    cost.loud =
                        cost.loud.saturating_add((used.level.clamp(0.0, 1000.0) * 1000.0) as u32);
                    cost.young = cost
                        .young
                        .saturating_add(u32::MAX / 8 - used.age_samples.min(u32::MAX / 8));
                }
                _ => {}
            }
            // A free choice that leaves its own ringing pitch on another course missed a retake.
            if !retake && request.course.is_none() && self.rings_elsewhere(request.key) {
                cost.missed_retakes += 1;
            }
            cost.partials = cost.partials.saturating_add(p.partial);
            cost.frets += u16::from(p.stop_frets - lowest(c));
            if p.stop_frets > lowest(c) {
                low = low.min(p.stop_frets);
                high = high.max(p.stop_frets);
                if let Some(hand) = board.hand {
                    let reach = self.solver.reach_top(hand);
                    cost.shift += u16::from(hand.saturating_sub(p.stop_frets))
                        + u16::from(p.stop_frets.saturating_sub(reach));
                }
            }
        }
        for c in 0..self.solver.courses {
            let used = board.courses[c];
            if used.occupancy == Occupancy::Held
                && used.stop_frets > lowest(c)
                && !self.used_by_current(c)
            {
                low = low.min(used.stop_frets);
                high = high.max(used.stop_frets);
            }
        }
        cost.span = high.saturating_sub(low);
        if high > low {
            let apart = self.solver.fret_pos(high) - self.solver.fret_pos(low);
            cost.stretch = apart.saturating_sub(REACH_TENTH_MM);
        }
        cost
    }

    /// Whether `key` still rings on a released course that could be struck again.
    fn rings_elsewhere(&self, key: u8) -> bool {
        (0..self.solver.courses).any(|c| {
            let used = self.board.courses[c];
            used.occupancy == Occupancy::Ringing
                && used.key == key
                && self.solver.stop_for(c, key, self.board.capo).is_some()
        })
    }

    fn used_by_current(&self, course: usize) -> bool {
        self.current[..self.count].iter().flatten().any(|p| usize::from(p.course.0) == course)
    }
}
