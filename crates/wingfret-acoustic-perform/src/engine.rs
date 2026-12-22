//! The acoustic engine (A4 and A4b): `AcousticEvent`s in, bank calls and audio out.
//!
//! Wires the solver, the pair scheduler and the ledger to a voice bank and transducers behind
//! `RenderHarness`. Everything is timed on the sample clock: a span never crosses an event, a
//! control change or a due partner, so output cannot depend on host block sizes.
//!
//! Implemented: note on/off, choke, CC64, CC120, CC123, panic, body knock, stepped and ramped
//! control changes, capo, reference pitch, transport jump, reset, triggered strum, channel
//! bend, note tuning, pressure. Not yet: gestures beyond the excitation kind. What is not
//! played is counted in [`Diagnostics::unsupported`], never silently dropped. An offset equal to the block length is carried and applied with the next block's
//! offset zero, ahead of that block's own events; larger offsets are counted as dropped.

use crate::display::{CourseStatus, CourseView, MemberView, Snapshot};
use crate::ledger::{Entry, LEDGER_CAPACITY, Ledger, Rejected, UNASSIGNED};
use crate::pairs::{Pairs, Strike};
use crate::solver::{Board, CourseUse, Occupancy, Placement, Request, Solver};
use crate::variation::Captured;
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, AcousticExcitation, AcousticExcitationKind, AcousticTermination,
    AcousticVoiceBank, BodyKnock, BridgePortOutput, CONTROL_GRID_SAMPLES, Control, ControlChange,
    Controls, CourseIndex, Gesture, Glide, MAX_COURSES, MAX_MEMBERS, Main, Note, NoteTarget,
    OutputBuses, RenderCounters, RenderHarness, Stroke, Timed, Transducers, Transport,
};

/// Largest pitch offset from bend, note tuning and pair detune together, in semitones: a wave
/// speed ratio of 0.25 to 4.
pub const MAX_PITCH_OFFSET_ST: f32 = 24.0;
/// A control on its way to a target.
#[derive(Clone, Copy, Debug)]
struct Ramp {
    from: f32,
    to: f32,
    start: u64,
    duration_samples: u32,
    /// Sample of the last value published, so a block boundary does not publish it twice.
    published: u64,
}

/// Fade of the outgoing vibration when a sounding member is struck again.
pub const RETAKE_FADE_MS: f32 = 8.0;
/// Contact time of a plucked strike at the anchor velocity.
pub const CONTACT_MS: f32 = AcousticExcitation::DEFAULT_CONTACT_MS;
/// The raw note velocity at which the model's brightness slopes change nothing.
pub const BRIGHTNESS_ANCHOR_VELOCITY: f32 = 0.60;
/// Where the edge of the palm rests, from the saddle. One place for every string until the
/// position becomes a control.
pub const PALM_POSITION_M: f32 = 0.015;
/// How firmly the finger rests on the node of a harmonic, and for how long after the strike.
/// The finger then lifts, as a player's does: the string rings on longer, and the partials the
/// touch removed do not come back.
pub const HARMONIC_TOUCH: f32 = 1.0;
pub const HARMONIC_HOLD_MS: f32 = 100.0;
/// How long the hand position is remembered after the last fretted note was struck, when no
/// fretted note is held. A step, not a fade; the value awaits a listening decision.
pub const HAND_MEMORY_MS: f32 = 2000.0;

#[derive(Debug)]
pub enum PrepareError<B, T> {
    Bank(B),
    Transducers(T),
    ZeroBlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderError {
    /// Output buses differ in length.
    Layout,
}

/// Counters beside `RenderCounters`, for tests and diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Diagnostics {
    /// Events or changes that are not implemented yet.
    pub unsupported: u64,
    /// Attacks refused by the ledger (full, draining or quarantined key).
    pub refused: u64,
}

/// What the latest attack on a course needs when its partner sounds.
#[derive(Clone, Copy, Debug)]
struct CourseState {
    /// Key and time of the latest attack; `struck` is false until the first one.
    key: u8,
    /// The note of the latest attack, kept after its release so a later choke or channel
    /// sound-off can still find a string that rings under the pedal.
    note: Note,
    struck_at: u64,
    struck: bool,
    /// Per-note tuning of the note on this course, in semitones. A new attack starts at zero.
    tuning_st: f32,
    /// Pressure damping of the note on this course, 0 to 1. A new attack starts at zero.
    pressure: f32,
    /// A choke may still silence this course: set by a strike, cleared by a full choke, so a
    /// second choke moves on to the next string. `struck` stays for the solver's level reading.
    chokeable: bool,
    stop_frets: u8,
    /// Zero for an ordinary note; the partial a harmonic sounds.
    partial: u8,
    velocity: f32,
    gesture: Gesture,
    stroke: Stroke,
    /// The owning note ended under this channel's pedal; damp when the pedal lifts.
    damp_at_pedal_up: Option<u8>,
    /// Strike variation as captured at the attack; a delayed partner reads it from here.
    variation: Captured,
}

pub struct Engine<B, T> {
    bank: B,
    transducers: T,
    solver: Solver,
    pairs: Pairs,
    ledger: Ledger,
    controls: Controls,
    members: [[u8; 2]; MAX_COURSES],
    count: [u8; MAX_COURSES],
    first_fret: [u8; MAX_COURSES],
    course: [CourseState; MAX_COURSES],
    pedal: [bool; 16],
    /// Fret under the index finger and when a fretted note last set it.
    hand: Option<(u8, u64)>,
    /// Channel pitch bend in semitones, as the last bend event on each channel set it.
    bend_st: [f32; 16],
    /// Courses of the running triggered stroke, in stroke order, and when it is complete
    /// (last course plus the pair spacing). Releases wait for that; see `damp_after_sweep`.
    sweep: [Option<Step>; MAX_COURSES],
    sweep_end: Option<u64>,
    damp_after_sweep: [Option<f32>; MAX_COURSES],
    port: Vec<BridgePortOutput>,
    discard: Vec<f32>,
    released: [Entry; LEDGER_CAPACITY],
    group: [Attack; MAX_COURSES],
    gathered: usize,
    /// Events and changes whose offset equalled the previous block's length.
    carried_events: [Option<AcousticEvent>; CARRY_EVENTS],
    carried_changes: [Option<ControlChange>; CARRY_CHANGES],
    /// Running control ramps, one per control.
    ramps: [Option<Ramp>; Control::ALL.len()],
    clock: u64,
    seed: u64,
    random: u64,
    samples_per_ms: f32,
    /// The model's strike response: strength is velocity to this power.
    velocity_exponent: f32,
    velocity_hardness: f32,
    velocity_contact_octaves: f32,
    /// Course attacks since the reset or the last transport jump, and what that jump set.
    attacks: u64,
    epoch: u64,
    /// For the display: each string's open pitch and latest strike, the latest knock and the
    /// latest triggered stroke.
    open_midi: [u8; MAX_MEMBERS],
    /// The definition's own detune of each string, in semitones.
    member_detune_st: [f32; MAX_MEMBERS],
    member_struck_at: [Option<u64>; MAX_MEMBERS],
    /// What each string was last told to sound: frets above its course's first fret and
    /// partial at its own latest strike, and the pitch offset last sent to the bank for it.
    member_frets: [u8; MAX_MEMBERS],
    member_partial: [u8; MAX_MEMBERS],
    member_offset_st: [f32; MAX_MEMBERS],
    last_knock_at: Option<u64>,
    last_strum: Option<(u64, Stroke)>,
    counters: RenderCounters,
    diagnostics: Diagnostics,
}

type Attack = (Note, f32, Option<CourseIndex>, Stroke, Gesture);
const NO_ATTACK: Attack = (BLANK.note, 0.0, None, Stroke::Down, Gesture::Pick);
/// Events and control changes that may sit exactly on a block boundary.
pub const CARRY_EVENTS: usize = 64;
pub const CARRY_CHANGES: usize = 16;

const IDLE: CourseState = CourseState {
    key: 0,
    note: BLANK.note,
    struck_at: 0,
    struck: false,
    tuning_st: 0.0,
    pressure: 0.0,
    chokeable: false,
    stop_frets: 0,
    partial: 0,
    velocity: 0.0,
    gesture: Gesture::Pick,
    stroke: Stroke::Down,
    damp_at_pedal_up: None,
    variation: Captured::NONE,
};

const BLANK: Entry = Entry {
    note: Note { channel: 0, key: 0, note_id: None },
    course: CourseIndex(0),
    stop_frets: 0,
    generation: 0,
    stolen: false,
    velocity: 0,
    requested: None,
    gesture: Gesture::Pick,
    serial: 0,
};

/// One course of a triggered stroke that has not sounded yet.
#[derive(Clone, Copy, Debug)]
struct Step {
    at: u64,
    course: CourseIndex,
    stop_frets: u8,
    partial: u8,
    note: Note,
    /// The ledger admission this step sounds.
    serial: u64,
    velocity: f32,
    gesture: Gesture,
    stroke: Stroke,
}

impl<B: AcousticVoiceBank, T: Transducers> Engine<B, T> {
    pub fn clock(&self) -> u64 {
        self.clock
    }

    /// Control values as they are now, part-way along any running ramp.
    pub fn controls(&self) -> Controls {
        self.controls
    }

    pub fn bank(&self) -> &B {
        &self.bank
    }

    pub fn transducers(&self) -> &T {
        &self.transducers
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub fn pairs(&self) -> &Pairs {
        &self.pairs
    }

    /// The engine as an editor would draw it. Reads state only: no allocation, no change, and
    /// the same value whenever nothing has been rendered in between.
    pub fn snapshot(&self) -> Snapshot {
        let held = self.ledger.held();
        let mut courses = [CourseView::default(); MAX_COURSES];
        let course_count = self.count.iter().take_while(|&&n| n > 0).count();
        for (c, view) in courses.iter_mut().enumerate().take(course_count) {
            let state = self.course[c];
            let status = if held[c].is_some() {
                CourseStatus::Held
            } else if !state.struck {
                CourseStatus::Idle
            } else if state.chokeable {
                CourseStatus::Ringing
            } else {
                CourseStatus::Damped
            };
            let mut members = [MemberView::default(); 2];
            let slots = usize::from(self.count[c]);
            for (slot, member_view) in members.iter_mut().enumerate().take(slots) {
                let member = self.members[c][slot];
                let m = usize::from(member).min(MAX_MEMBERS - 1);
                // Each string by what it was itself last told: a partner still to come keeps
                // its earlier fret and harmonic until its own strike.
                let partial = self.member_partial[m];
                let harmonic_st = if partial >= 2 { 12.0 * f32::from(partial).log2() } else { 0.0 };
                *member_view = MemberView {
                    member,
                    struck_at: self.member_struck_at[m],
                    sounding_midi: f32::from(self.open_midi[m])
                        + self.member_detune_st[m]
                        + f32::from(self.member_frets[m])
                        + harmonic_st
                        + self.member_offset_st[m],
                    level: self.bank.member_level(member),
                };
            }
            *view = CourseView {
                status,
                key: state.key,
                stop_frets: state.stop_frets,
                partial: state.partial,
                velocity: state.velocity,
                gesture: state.gesture,
                stroke: state.stroke,
                struck_at: state.struck_at,
                member_count: self.count[c],
                members,
                pending_partner: self.pairs.pending(CourseIndex(c as u8)).map(|p| (p.member, p.at)),
            };
        }
        Snapshot {
            clock: self.clock,
            course_count: course_count as u8,
            courses,
            held_notes: self.ledger.len().min(255) as u8,
            last_knock_at: self.last_knock_at,
            last_strum: self.last_strum,
            counters: self.counters,
            diagnostics: self.diagnostics,
            pairs: self.pairs.counters(),
        }
    }

    pub fn diagnostics(&self) -> Diagnostics {
        self.diagnostics
    }

    fn change(&mut self, change: ControlChange) {
        let spec = change.control.spec();
        let slot = change.control as usize;
        if !change.target.is_finite() {
            bump(&mut self.counters.invalid);
            return;
        }
        if change.duration_samples == 0 || spec.discrete {
            self.ramps[slot] = None;
            self.publish(change.control, change.target);
            return;
        }
        // Starts from the value at this sample, which may itself be part-way along a ramp.
        self.ramps[slot] = Some(Ramp {
            from: self.controls.get(change.control),
            to: change.target.clamp(spec.min, spec.max),
            start: self.clock,
            duration_samples: change.duration_samples,
            published: self.clock,
        });
    }

    fn publish(&mut self, control: Control, value: f32) {
        self.controls.set(control, value);
        if control == Control::ReferenceHz {
            self.bank.set_reference_hz(self.controls.get(Control::ReferenceHz));
        }
        if control == Control::PalmMute {
            self.send_palm_mute();
        }
    }

    /// Lays the palm on every string with the amount the control has now. The palm rests on
    /// all strings at once, so one control serves every member; the bank keeps the state until
    /// it is sent again.
    fn send_palm_mute(&mut self) {
        let amount = self.controls.get(Control::PalmMute);
        for c in 0..self.solver.courses() {
            for slot in 0..usize::from(self.count[c]) {
                self.bank.set_palm_mute(self.members[c][slot], amount, PALM_POSITION_M);
            }
        }
    }

    /// Moves every running ramp to its value at the current sample. Values change only on
    /// the control grid counted from the ramp's own start, and on its last sample, where the
    /// target is reached exactly.
    fn advance_ramps(&mut self) {
        for control in Control::ALL {
            let Some(ramp) = self.ramps[control as usize] else { continue };
            let elapsed = self.clock - ramp.start;
            if elapsed >= u64::from(ramp.duration_samples) {
                self.ramps[control as usize] = None;
                self.publish(control, ramp.to);
            } else if ramp.published != self.clock
                && elapsed.is_multiple_of(u64::from(CONTROL_GRID_SAMPLES))
            {
                let along = elapsed as f32 / ramp.duration_samples as f32;
                self.ramps[control as usize] = Some(Ramp { published: self.clock, ..ramp });
                self.publish(control, ramp.from + (ramp.to - ramp.from) * along);
            }
        }
    }

    /// The next sample at which a running ramp changes a value.
    fn next_ramp_step(&self) -> Option<u64> {
        let grid = u64::from(CONTROL_GRID_SAMPLES);
        self.ramps
            .iter()
            .flatten()
            .map(|ramp| {
                let elapsed = self.clock - ramp.start;
                ramp.start + ((elapsed / grid + 1) * grid).min(u64::from(ramp.duration_samples))
            })
            .min()
    }

    /// Solves the gathered same-sample attacks together and sounds them in stroke order.
    fn attack(&mut self, group: &[Attack]) {
        if group.is_empty() {
            return;
        }
        let mut requests = [Request { key: 0, course: None, harmonic: false }; MAX_COURSES];
        let mut admitted = [false; MAX_COURSES];
        // Room is reserved here, before anything is solved or scheduled, so a refused attack
        // cannot disturb a pending partner or a generation.
        let mut room = LEDGER_CAPACITY - self.ledger.len();
        for (i, &(note, _, course, _, _)) in group.iter().enumerate() {
            let verdict = match self.ledger.check(note) {
                Ok(()) if room == 0 => Err(Rejected::Full),
                other => other,
            };
            match verdict {
                Ok(()) => {
                    admitted[i] = true;
                    room -= 1;
                }
                Err(why) => {
                    self.ledger.reject(note, why);
                    bump(&mut self.diagnostics.refused);
                }
            }
            let harmonic = group[i].4 == Gesture::Harmonic;
            requests[i] = Request { key: note.key, course, harmonic };
        }
        // Refused notes keep their slot but ask for a course that does not exist.
        for (i, request) in requests.iter_mut().enumerate().take(group.len()) {
            if !admitted[i] {
                request.course = Some(CourseIndex(u8::MAX));
            }
        }
        let board = self.board();
        if board.hand.is_none() {
            // A lapsed position is forgotten, not carried into the next phrase.
            self.hand = None;
        }
        let mut placed: [Option<Placement>; MAX_COURSES] = [None; MAX_COURSES];
        self.solver.solve(&board, &requests[..group.len()], &mut placed);

        // Physical stroke order: bass side first going down, treble side first going up.
        let up = group[0].3 == Stroke::Up;
        for step in 0..self.solver.courses() {
            let c = if up { self.solver.courses() - 1 - step } else { step };
            let Some(i) =
                (0..group.len()).find(|&i| placed[i].is_some_and(|p| usize::from(p.course.0) == c))
            else {
                continue;
            };
            let (note, velocity, _, stroke, gesture) = group[i];
            let stop_frets = placed[i].map_or(0, |p| p.stop_frets);
            let partial = placed[i].map_or(0, |p| p.partial);
            let course = CourseIndex(c as u8);
            let pair_samples = self.pair_samples();
            let Some(attack) = self.pairs.attack(course, self.clock, pair_samples, stroke, false)
            else {
                continue;
            };
            let entry = Entry {
                note,
                course,
                stop_frets,
                generation: attack.generation,
                velocity: quantize(velocity),
                gesture,
                ..BLANK
            };
            if self.ledger.admit(entry).is_err() {
                bump(&mut self.diagnostics.refused);
                continue;
            }
            self.course[c] = CourseState {
                key: note.key,
                note,
                struck_at: self.clock,
                struck: true,
                tuning_st: 0.0,
                pressure: 0.0,
                chokeable: true,
                stop_frets,
                partial,
                velocity,
                gesture,
                stroke,
                damp_at_pedal_up: None,
                variation: self.capture_variation(),
            };
            if stop_frets > self.first_fret[c].max(board.capo) {
                // As the electric plugins track it: the hand moves only as far as it must.
                let hand = self.solver.hand_after(self.hand.map(|(hand, _)| hand), stop_frets);
                self.hand = Some((hand, self.clock));
            }
            self.strike(attack.first);
            if let Some(second) = attack.second {
                self.strike(second);
            }
        }
        for (i, slot) in placed.iter().enumerate().take(group.len()) {
            if admitted[i] && slot.is_none() {
                bump(&mut self.counters.unplaced);
            }
        }
    }

    /// The board as the solver sees it now: held notes from the ledger, ringing courses from the
    /// bank's levels, and the hand position while it is remembered.
    fn board(&self) -> Board {
        let held = self.ledger.held();
        let mut board = Board { capo: self.controls.get(Control::Capo) as u8, ..Board::default() };
        let mut fretted_held = false;
        for c in 0..self.solver.courses() {
            let state = self.course[c];
            let mut level = 0.0f32;
            for slot in 0..usize::from(self.count[c]) {
                level = level.max(self.bank.member_level(self.members[c][slot]));
            }
            let occupancy = match held[c] {
                Some(stop) => {
                    fretted_held |= stop > self.first_fret[c].max(board.capo);
                    Occupancy::Held
                }
                None if state.struck && level > 0.0 => Occupancy::Ringing,
                None => Occupancy::Free,
            };
            board.courses[c] = CourseUse {
                occupancy,
                stop_frets: held[c].unwrap_or(state.stop_frets),
                key: state.key,
                level,
                age_samples: u32::try_from(self.clock - state.struck_at).unwrap_or(u32::MAX),
            };
        }
        let memory = (HAND_MEMORY_MS * self.samples_per_ms) as u64;
        board.hand = self
            .hand
            .filter(|&(_, at)| fretted_held || self.clock - at <= memory)
            .map(|(fret, _)| fret);
        board
    }

    /// Retake, stop, wave speed, damping, excite: the order the bank contract asks for.
    fn strike(&mut self, strike: Strike) {
        let c = usize::from(strike.course.0);
        let state = self.course[c];
        let member = strike.member;
        let open = state.stop_frets == self.first_fret[c];
        let term = if open { AcousticTermination::Open } else { AcousticTermination::HardFret };
        let ratio = self.wave_speed_ratio(c, member);
        let m = usize::from(member);
        if m < MAX_MEMBERS {
            self.member_struck_at[m] = Some(self.clock);
            self.member_frets[m] = state.stop_frets.saturating_sub(self.first_fret[c]);
            self.member_partial[m] = state.partial;
        }
        self.bank.retake(member, RETAKE_FADE_MS);
        self.bank.set_stop(member, f32::from(state.stop_frets), term, Glide::default());
        self.bank.set_wave_speed_ratio(member, ratio, Glide::default());
        // A partner that strikes after pressure was applied to its course is damped like the
        // first member.
        self.bank.set_damping(member, state.pressure);
        // A harmonic: a finger rests on the node of the partial while the string is struck,
        // then lifts. Each member of a pair is touched at its own strike. The retake above
        // lifted any earlier touch, so an ordinary note never inherits one.
        if state.partial >= 2 {
            self.bank.touch_harmonic(
                member,
                1.0 / f32::from(state.partial),
                HARMONIC_TOUCH,
                HARMONIC_HOLD_MS,
            );
        }
        // Brightness follows the velocity as played, not the strength after the model's curve.
        // The pick stiffens and every plucked strike shortens as velocity rises above the
        // anchor; taps, hammers and dead notes keep their strike.
        let above_anchor = state.velocity.clamp(0.0, 1.0) - BRIGHTNESS_ANCHOR_VELOCITY;
        let kind = match state.gesture {
            Gesture::Pick | Gesture::Harmonic => {
                let hardness = self.controls.get(Control::Hardness);
                let offset = state.variation.stiffness_offset();
                let stiffness = if self.velocity_hardness == 0.0 && offset == 0.0 {
                    hardness
                } else {
                    (hardness + above_anchor * self.velocity_hardness + offset).clamp(0.0, 1.0)
                };
                AcousticExcitationKind::Pick { stiffness }
            }
            Gesture::Finger => AcousticExcitationKind::Finger,
            Gesture::Thumb => AcousticExcitationKind::Thumb,
            Gesture::Nail => AcousticExcitationKind::Nail,
            Gesture::StringTap => AcousticExcitationKind::StringTap,
            Gesture::Hammer => AcousticExcitationKind::Hammer,
            Gesture::Dead => AcousticExcitationKind::Dead,
        };
        let plucked = matches!(
            state.gesture,
            Gesture::Pick | Gesture::Harmonic | Gesture::Finger | Gesture::Thumb | Gesture::Nail
        );
        let contact_ms = if plucked && self.velocity_contact_octaves != 0.0 {
            AcousticExcitation::bounded_contact_ms(
                CONTACT_MS * (-above_anchor * self.velocity_contact_octaves).exp2(),
            )
        } else {
            CONTACT_MS
        };
        let mut position_m = self.controls.get(Control::PluckPosM);
        // Variation moves a plucked strike along the string, inside the control's own range
        // and before the harmonic's limit below, which therefore still holds.
        let moved_m = state.variation.position_offset_m(member);
        if plucked && moved_m != 0.0 {
            let spec = Control::PluckPosM.spec();
            position_m = (position_m + moved_m).clamp(spec.min, spec.max);
        }
        if state.partial >= 2 {
            // Strike no further from the saddle than the partial's first antinode, a quarter
            // of its wavelength. Beyond it the strike nears the partial's own node and the
            // harmonic all but vanishes: at the default position that happens to partial 5 on
            // a long scale and to partial 3 on a ukulele.
            let length_m = self.bank.vibrating_length_m(member);
            if length_m.is_finite() && length_m > 0.0 {
                position_m = position_m.min(length_m / (2.0 * f32::from(state.partial)));
            }
        }
        self.bank.excite(
            member,
            &AcousticExcitation {
                position_m,
                // Variation scales the strength of every gesture; it never passes full.
                strength: (self.strength(state.velocity) * state.variation.strength_gain())
                    .min(1.0),
                kind,
                contact_ms,
                upstroke: state.stroke == Stroke::Up,
            },
        );
    }

    /// Wave speed ratio of one member: channel bend, the note's own tuning and, on the second
    /// member of a pair, the pair detune, added in semitones and clamped once to the range the
    /// bank supports. A clamped result is counted.
    fn wave_speed_ratio(&mut self, course: usize, member: u8) -> f32 {
        let state = self.course[course];
        let partner = self.count[course] == 2 && member == self.members[course][1];
        let detune_st =
            if partner { self.controls.get(Control::PairDetuneCents) / 100.0 } else { 0.0 };
        let channel = usize::from(state.note.channel).min(15);
        let semitones = self.bend_st[channel] + state.tuning_st + detune_st;
        if semitones.abs() > MAX_PITCH_OFFSET_ST {
            bump(&mut self.counters.pitch_clamps);
        }
        let semitones = semitones.clamp(-MAX_PITCH_OFFSET_ST, MAX_PITCH_OFFSET_ST);
        // Every caller sends the ratio to the bank for this member; the display reads it back.
        if let Some(offset) = self.member_offset_st.get_mut(usize::from(member)) {
            *offset = semitones;
        }
        (semitones / 12.0).exp2()
    }

    /// Sends the current pitch offset of a sounding course to the bank, gliding over one
    /// control step so a stream of bend messages does not zip.
    fn repitch(&mut self, course: usize) {
        let glide = Glide { samples: CONTROL_GRID_SAMPLES, stepped: false };
        for slot in 0..usize::from(self.count[course]) {
            let member = self.members[course][slot];
            let ratio = self.wave_speed_ratio(course, member);
            self.bank.set_wave_speed_ratio(member, ratio, glide);
        }
    }

    /// Channel bend: a fraction of the bend range as it is now. Every course whose note is on
    /// the channel follows; notes struck later on the channel start bent.
    fn bend(&mut self, channel: u8, amount: f32) {
        let Some(slot) = self.bend_st.get_mut(usize::from(channel)) else { return };
        *slot = amount * self.controls.get(Control::BendRange);
        for c in 0..self.solver.courses() {
            if self.course[c].struck && self.course[c].note.channel == channel {
                self.repitch(c);
            }
        }
    }

    /// Courses of the held notes `target` selects: one note for a MIDI target, every match
    /// for a selector. A note that is no longer held, or was never placed, has none.
    fn held_courses(&self, target: NoteTarget) -> [bool; MAX_COURSES] {
        let one = matches!(target, NoteTarget::Oldest { .. });
        let mut hit = [false; MAX_COURSES];
        for entry in self.ledger.entries() {
            let c = usize::from(entry.course.0);
            if entry.stolen || c >= MAX_COURSES || !target.selects(entry.note) {
                continue;
            }
            hit[c] = true;
            if one {
                break;
            }
        }
        hit
    }

    /// Per-note tuning of the held notes `target` selects. A note that is no longer held is
    /// not retuned.
    fn tune(&mut self, target: NoteTarget, semitones: f32) {
        for (c, hit) in self.held_courses(target).into_iter().enumerate() {
            if hit {
                self.course[c].tuning_st = semitones;
                self.repitch(c);
            }
        }
    }

    /// Pressure on a held note damps both members of its course: one damps fully, zero takes
    /// the pressure away again. It never opens a string: palm mute is a separate state in the
    /// bank and is not touched. A new attack on the course clears it; the note's release
    /// applies the release damping as usual.
    fn pressure(&mut self, target: NoteTarget, amount: f32) {
        for (c, hit) in self.held_courses(target).into_iter().enumerate() {
            if hit {
                self.course[c].pressure = amount.clamp(0.0, 1.0);
                self.damp(c, self.course[c].pressure);
            }
        }
    }

    /// Strike strength for a note velocity: the model's power curve, applied once here. Full
    /// velocity is full strength for every exponent, and the bank stays linear in strength.
    /// Placement and the ledger keep the velocity as it was played.
    fn strength(&self, velocity: f32) -> f32 {
        if self.velocity_exponent == 1.0 {
            velocity
        } else {
            velocity.clamp(0.0, 1.0).powf(self.velocity_exponent)
        }
    }

    /// What the next course attack captures: the control's value now and the attack's index.
    /// The index advances at zero amount too, so turning the control up mid-song does not
    /// change which values the later attacks get.
    fn capture_variation(&mut self) -> Captured {
        let index = self.attacks;
        self.attacks = self.attacks.wrapping_add(1);
        Captured {
            amount: self.controls.get(Control::Variation).clamp(0.0, 1.0),
            seed: self.seed,
            epoch: self.epoch,
            index,
        }
    }

    fn pair_samples(&self) -> u32 {
        (self.controls.get(Control::PairMs) * self.samples_per_ms).round() as u32
    }

    fn damp(&mut self, course: usize, amount: f32) {
        for slot in 0..usize::from(self.count[course]) {
            self.bank.set_damping(self.members[course][slot], amount);
        }
    }

    /// Ends the notes `target` selects. A choke damps fully and ignores the pedal.
    fn release(&mut self, target: NoteTarget, choke: bool) {
        let mut released = self.released;
        let n = self.ledger.release(target, &mut released);
        let mute = self.controls.get(Control::ReleaseMute);
        let mut choked = [false; MAX_COURSES];
        for entry in &released[..n] {
            let c = usize::from(entry.course.0);
            if choke {
                // A choked key drops out of a running stroke, sounded or not.
                for slot in &mut self.sweep {
                    if slot.is_some_and(|step| step.serial == entry.serial) {
                        *slot = None;
                    }
                }
            }
            if entry.course == UNASSIGNED {
                continue;
            }
            if choke {
                if !entry.stolen {
                    choked[c] = true;
                    self.pairs.choke(entry.course);
                    self.course[c].chokeable = false;
                    self.course[c].damp_at_pedal_up = None;
                    self.damp(c, 1.0);
                }
                continue;
            }
            let pedal = self.pedal[usize::from(entry.note.channel)].then_some(entry.note.channel);
            self.pairs.release(entry.course, entry.generation, mute > 0.0, pedal);
            if entry.stolen {
                continue;
            }
            match pedal {
                Some(channel) => self.course[c].damp_at_pedal_up = Some(channel),
                // A triggered stroke completes every course before a normal release takes effect.
                None if mute > 0.0 && self.sweep_end.is_some() => {
                    self.damp_after_sweep[c] = Some(mute)
                }
                None if mute > 0.0 => self.damp(c, mute),
                None => {}
            }
        }
        // A MIDI choke has one target: the entry it consumed, or else one ringing string.
        // A selector reaches every matching string, held or ringing.
        let one = matches!(target, NoteTarget::Oldest { .. });
        if choke && !(one && n > 0) {
            // Steps of a running stroke whose key was released already are no longer in the
            // ledger; the choke still stops them before they sound.
            let mut cancelled = false;
            for slot in &mut self.sweep {
                if slot.is_some_and(|step| target.selects(step.note)) && !(one && cancelled) {
                    if let Some(step) = slot.take() {
                        self.damp_after_sweep[usize::from(step.course.0)] = None;
                    }
                    cancelled = true;
                }
            }
            if !(one && cancelled) {
                self.silence_ringing(target, &choked, one);
            }
        }
    }

    /// A choke also reaches notes that were already released and only ring on, under the pedal
    /// or with no release damping: their partner is cancelled and both members are damped.
    /// `done` marks courses this choke has already damped. With `oldest_only` just the string
    /// struck longest ago is silenced.
    fn silence_ringing(
        &mut self,
        target: NoteTarget,
        done: &[bool; MAX_COURSES],
        oldest_only: bool,
    ) {
        let held = self.ledger.held();
        let mut order = [0usize; MAX_COURSES];
        for (c, slot) in order.iter_mut().enumerate() {
            *slot = c;
        }
        let courses = self.solver.courses();
        order[..courses].sort_unstable_by_key(|&c| (self.course[c].struck_at, c));
        for &c in &order[..courses] {
            let state = self.course[c];
            if state.chokeable && !done[c] && held[c].is_none() && target.selects(state.note) {
                // A course that has died away, with no partner still to come, is not a
                // target: the choke goes to a string that can be heard.
                let mut level = 0.0f32;
                for slot in 0..usize::from(self.count[c]) {
                    level = level.max(self.bank.member_level(self.members[c][slot]));
                }
                if level <= 0.0 && !self.pairs.is_pending(CourseIndex(c as u8)) {
                    self.course[c].chokeable = false;
                    continue;
                }
                self.pairs.choke(CourseIndex(c as u8));
                self.course[c].chokeable = false;
                self.course[c].damp_at_pedal_up = None;
                self.damp_after_sweep[c] = None;
                self.damp(c, 1.0);
                if oldest_only {
                    return;
                }
            }
        }
    }

    fn pedal(&mut self, channel: u8, down: bool) {
        self.pedal[usize::from(channel)] = down;
        if down {
            return;
        }
        self.pairs.pedal_up(channel);
        let mute = self.controls.get(Control::ReleaseMute);
        for c in 0..self.solver.courses() {
            if self.course[c].damp_at_pedal_up == Some(channel) {
                self.course[c].damp_at_pedal_up = None;
                if mute > 0.0 {
                    self.damp(c, mute);
                }
            }
        }
    }

    fn triggered(&self) -> bool {
        self.controls.get(Control::StrumMode) >= 0.5
    }

    fn cancel_sweep(&mut self) {
        self.sweep = [None; MAX_COURSES];
        self.sweep_end = None;
        self.damp_after_sweep = [None; MAX_COURSES];
    }

    /// A triggered stroke: the held targets are placed together, then sounded across the strum
    /// time in physical stroke order. The first course sounds on this sample. A target that
    /// already has a course keeps it, so repeated strokes keep their fingering. A new stroke
    /// replaces what is left of the previous one.
    fn strum(&mut self, stroke: Stroke) {
        self.last_strum = Some((self.clock, stroke));
        self.sweep = [None; MAX_COURSES];
        let mut targets = [BLANK; MAX_COURSES];
        let mut count = 0;
        for entry in self.ledger.entries().filter(|e| !e.stolen) {
            if count == MAX_COURSES {
                bump(&mut self.counters.unplaced);
                continue;
            }
            targets[count] = *entry;
            count += 1;
        }
        let mut requests = [Request { key: 0, course: None, harmonic: false }; MAX_COURSES];
        for (request, target) in requests.iter_mut().zip(&targets[..count]) {
            // A target that owns a course keeps it; otherwise the course it asked for, if any.
            let course =
                if target.course == UNASSIGNED { target.requested } else { Some(target.course) };
            let harmonic = target.gesture == Gesture::Harmonic;
            *request = Request { key: target.note.key, course, harmonic };
        }
        let board = self.board();
        if board.hand.is_none() {
            self.hand = None;
        }
        let mut placed: [Option<Placement>; MAX_COURSES] = [None; MAX_COURSES];
        let sounding = self.solver.solve(&board, &requests[..count], &mut placed);
        self.counters.unplaced = self.counters.unplaced.saturating_add((count - sounding) as u64);

        let spread = self.controls.get(Control::StrumMs) * self.samples_per_ms;
        let courses = self.solver.courses();
        let mut index = 0;
        for step in 0..courses {
            let c = if stroke == Stroke::Up { courses - 1 - step } else { step };
            let Some(i) =
                (0..count).find(|&i| placed[i].is_some_and(|p| usize::from(p.course.0) == c))
            else {
                continue;
            };
            let target = targets[i];
            let stop_frets = placed[i].map_or(0, |p| p.stop_frets);
            let partial = placed[i].map_or(0, |p| p.partial);
            let course = CourseIndex(c as u8);
            // The ledger learns the placement now; another note's claim on the course ends.
            for entry in self.ledger.entries_mut() {
                if entry.serial == target.serial {
                    entry.course = course;
                    entry.stop_frets = stop_frets;
                } else if entry.course == course {
                    entry.stolen = true;
                }
            }
            let onset =
                if sounding > 1 { index as f32 * spread / (sounding - 1) as f32 } else { 0.0 };
            self.sweep[index] = Some(Step {
                at: self.clock + onset.round() as u64,
                course,
                stop_frets,
                partial,
                note: target.note,
                serial: target.serial,
                velocity: f32::from(target.velocity) / f32::from(u16::MAX),
                gesture: target.gesture,
                stroke,
            });
            index += 1;
        }
        self.sweep_end = (index > 0).then(|| {
            self.clock
                + spread.round() as u64 * u64::from(sounding > 1)
                + u64::from(self.pair_samples())
        });
        self.sweep_now();
    }

    /// Sounds the courses of the running stroke that are due, and ends the stroke when its last
    /// partner has had its turn: releases that arrived meanwhile take effect then.
    fn sweep_now(&mut self) {
        for i in 0..MAX_COURSES {
            let Some(step) = self.sweep[i].filter(|step| step.at <= self.clock) else { continue };
            self.sweep[i] = None;
            let c = usize::from(step.course.0);
            let pair_samples = self.pair_samples();
            let Some(attack) =
                self.pairs.attack(step.course, self.clock, pair_samples, step.stroke, true)
            else {
                continue;
            };
            for entry in self.ledger.entries_mut() {
                if entry.serial == step.serial {
                    entry.generation = attack.generation;
                }
            }
            self.course[c] = CourseState {
                key: step.note.key,
                note: step.note,
                struck_at: self.clock,
                struck: true,
                tuning_st: 0.0,
                pressure: 0.0,
                chokeable: true,
                stop_frets: step.stop_frets,
                partial: step.partial,
                velocity: step.velocity,
                gesture: step.gesture,
                stroke: step.stroke,
                damp_at_pedal_up: self.course[c].damp_at_pedal_up,
                variation: self.capture_variation(),
            };
            let capo = self.controls.get(Control::Capo) as u8;
            if step.stop_frets > self.first_fret[c].max(capo) {
                let hand = self.solver.hand_after(self.hand.map(|(hand, _)| hand), step.stop_frets);
                self.hand = Some((hand, self.clock));
            }
            self.strike(attack.first);
            if let Some(second) = attack.second {
                self.strike(second);
            }
        }
        if self.sweep_end.is_some_and(|end| end <= self.clock)
            && self.sweep.iter().all(Option::is_none)
        {
            self.sweep_end = None;
            for c in 0..MAX_COURSES {
                if let Some(amount) = self.damp_after_sweep[c].take() {
                    self.damp(c, amount);
                }
            }
        }
    }

    fn panic(&mut self) {
        self.release(NoteTarget::ALL, true);
        self.pairs.cancel_all();
        self.cancel_sweep();
        self.ledger.clear();
        self.pedal = [false; 16];
        for c in 0..self.solver.courses() {
            self.course[c].chokeable = false;
            self.course[c].damp_at_pedal_up = None;
            self.damp(c, 1.0);
        }
    }

    fn next_random(&mut self) -> u32 {
        // SplitMix64: one deterministic stream per prepare seed.
        self.random = self.random.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.random;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 32) as u32
    }

    /// Solves and sounds the note-ons gathered so far on this sample.
    fn flush(&mut self) {
        let group = self.group;
        let gathered = std::mem::take(&mut self.gathered);
        self.attack(&group[..gathered]);
    }

    /// Applies one event at the current sample, in host order. Consecutive note-ons are
    /// gathered and solved together; any other event first flushes the gathered attacks.
    /// Call [`Self::flush`] after the last event of the sample.
    fn event(&mut self, event: AcousticEvent) {
        {
            if !event.is_valid(self.solver.courses()) {
                bump(&mut self.counters.invalid);
                return;
            }
            if let AcousticEvent::NoteOn { note, velocity, course, gesture, .. } = event
                && self.triggered()
            {
                // A held target: no sound until a stroke.
                self.flush();
                let target = Entry {
                    note,
                    course: UNASSIGNED,
                    velocity: quantize(velocity),
                    requested: course,
                    gesture,
                    ..BLANK
                };
                if self.ledger.admit(target).is_err() {
                    bump(&mut self.diagnostics.refused);
                }
                return;
            }
            if let AcousticEvent::NoteOn { note, velocity, course, stroke, gesture } = event {
                if self.gathered == MAX_COURSES {
                    self.flush();
                }
                self.group[self.gathered] = (note, velocity, course, stroke, gesture);
                self.gathered += 1;
                return;
            }
            self.flush();
            match event {
                AcousticEvent::NoteOn { .. } => {}
                AcousticEvent::NoteOff { target, .. } => self.release(target, false),
                AcousticEvent::Choke { target } => self.release(target, true),
                AcousticEvent::Cc { channel, cc: 64, value } => self.pedal(channel, value >= 64),
                AcousticEvent::Cc { channel, cc: 123, .. } => {
                    self.release(
                        NoteTarget::Matching { channel: Some(channel), key: None, note_id: None },
                        false,
                    );
                    self.ledger.forgive(channel);
                }
                AcousticEvent::Cc { channel, cc: 120, .. } => {
                    self.release(
                        NoteTarget::Matching { channel: Some(channel), key: None, note_id: None },
                        true,
                    );
                }
                AcousticEvent::Panic => self.panic(),
                AcousticEvent::BodyKnock { strength, brightness } => {
                    let knock = BodyKnock { seed: self.next_random(), strength, brightness };
                    self.last_knock_at = Some(self.clock);
                    self.bank.body_knock(&knock);
                    self.transducers.knock_noise(&knock);
                }
                // In direct mode keys sound themselves; a stroke event has nothing to do there.
                AcousticEvent::Strum { stroke } if self.triggered() => self.strum(stroke),
                AcousticEvent::Bend { channel, amount } => self.bend(channel, amount),
                AcousticEvent::NoteTuning { target, semitones } => self.tune(target, semitones),
                AcousticEvent::Pressure { target, amount } => self.pressure(target, amount),
                AcousticEvent::Cc { .. } | AcousticEvent::Strum { .. } => {
                    bump(&mut self.diagnostics.unsupported);
                }
            }
        }
    }
}

impl<B: AcousticVoiceBank, T: Transducers> RenderHarness for Engine<B, T> {
    type PrepareError = PrepareError<B::Error, T::Error>;
    type RenderError = RenderError;

    fn prepare(
        def: &AcousticDef,
        rate_hz: f32,
        max_block: usize,
        initial: Controls,
        seed: u64,
    ) -> Result<Self, Self::PrepareError> {
        if max_block == 0 {
            return Err(PrepareError::ZeroBlock);
        }
        let mut bank = B::prepare(def, rate_hz, max_block).map_err(PrepareError::Bank)?;
        let transducers = T::prepare(def, rate_hz, max_block).map_err(PrepareError::Transducers)?;
        bank.set_reference_hz(initial.get(Control::ReferenceHz));
        let mut engine = Self {
            bank,
            transducers,
            solver: Solver::new(def),
            pairs: Pairs::new(def),
            ledger: Ledger::new(),
            controls: initial,
            members: [[0; 2]; MAX_COURSES],
            count: [0; MAX_COURSES],
            first_fret: [0; MAX_COURSES],
            course: [IDLE; MAX_COURSES],
            pedal: [false; 16],
            hand: None,
            bend_st: [0.0; 16],
            sweep: [None; MAX_COURSES],
            sweep_end: None,
            damp_after_sweep: [None; MAX_COURSES],
            port: vec![BridgePortOutput::default(); max_block],
            discard: vec![0.0; max_block],
            released: [BLANK; LEDGER_CAPACITY],
            group: [NO_ATTACK; MAX_COURSES],
            gathered: 0,
            carried_events: [None; CARRY_EVENTS],
            carried_changes: [None; CARRY_CHANGES],
            ramps: [None; Control::ALL.len()],
            clock: 0,
            seed,
            random: seed,
            samples_per_ms: rate_hz * 0.001,
            // Validated definitions hold 0.5 to 3; clamped again so a stray value cannot
            // reach the audio path.
            velocity_exponent: if def.velocity_exponent.is_finite() {
                def.velocity_exponent.clamp(0.5, 3.0)
            } else {
                1.0
            },
            velocity_hardness: if def.velocity_hardness.is_finite() {
                def.velocity_hardness.clamp(0.0, 1.0)
            } else {
                0.0
            },
            velocity_contact_octaves: if def.velocity_contact_octaves.is_finite() {
                def.velocity_contact_octaves.clamp(0.0, 5.5)
            } else {
                0.0
            },
            attacks: 0,
            epoch: 0,
            open_midi: [0; MAX_MEMBERS],
            member_detune_st: [0.0; MAX_MEMBERS],
            member_struck_at: [None; MAX_MEMBERS],
            member_frets: [0; MAX_MEMBERS],
            member_partial: [0; MAX_MEMBERS],
            member_offset_st: [0.0; MAX_MEMBERS],
            last_knock_at: None,
            last_strum: None,
            counters: RenderCounters::default(),
            diagnostics: Diagnostics::default(),
        };
        for (c, course) in def.courses.iter().take(MAX_COURSES).enumerate() {
            engine.members[c] = course.members;
            engine.count[c] = course.count.clamp(1, 2);
            engine.first_fret[c] = course.first_fret;
        }
        for (m, member) in def.members.iter().take(MAX_MEMBERS).enumerate() {
            engine.open_midi[m] = member.open_midi;
            if member.detune_cents.is_finite() {
                engine.member_detune_st[m] = (member.detune_cents / 100.0) as f32;
            }
        }
        // A fresh bank has no palm on it, so there is nothing to send for zero.
        if engine.controls.get(Control::PalmMute) > 0.0 {
            engine.send_palm_mute();
        }
        Ok(engine)
    }

    fn render(
        &mut self,
        transport: Transport,
        changes: &[Timed<ControlChange>],
        events: &[Timed<AcousticEvent>],
        out: OutputBuses<'_>,
    ) -> Result<(), RenderError> {
        let frames = out.checked_len().ok_or(RenderError::Layout)?;
        self.render_block(transport, changes, events, frames, Some(out))
    }

    fn counters(&self) -> RenderCounters {
        self.counters
    }

    fn latency_samples(&self) -> u32 {
        0
    }

    fn is_silent(&self) -> bool {
        self.carried_events.iter().all(Option::is_none)
            && self.pairs.next_due().is_none()
            && self.sweep_end.is_none()
            && self.bank.is_silent()
            && self.transducers.is_silent()
    }

    fn reset(&mut self) {
        // Controls keep the values they have now; unfinished ramps stop where they are.
        self.ramps.fill(None);
        self.bank.reset();
        self.transducers.reset();
        self.bank.set_reference_hz(self.controls.get(Control::ReferenceHz));
        // The control keeps its value over a reset, so the palm goes back on. Whether the bank
        // cleared it or kept it, it then agrees with the control.
        if self.controls.get(Control::PalmMute) > 0.0 {
            self.send_palm_mute();
        }
        self.pairs.reset();
        self.ledger.reset();
        self.course = [IDLE; MAX_COURSES];
        self.pedal = [false; 16];
        self.hand = None;
        self.bend_st = [0.0; 16];
        self.cancel_sweep();
        self.gathered = 0;
        self.carried_events = [None; CARRY_EVENTS];
        self.carried_changes = [None; CARRY_CHANGES];
        self.clock = 0;
        self.random = self.seed;
        self.attacks = 0;
        self.epoch = 0;
        self.member_struck_at = [None; MAX_MEMBERS];
        self.member_frets = [0; MAX_MEMBERS];
        self.member_partial = [0; MAX_MEMBERS];
        self.member_offset_st = [0.0; MAX_MEMBERS];
        self.last_knock_at = None;
        self.last_strum = None;
        self.counters = RenderCounters::default();
        self.diagnostics = Diagnostics::default();
    }
}

impl<B: AcousticVoiceBank, T: Transducers> Engine<B, T> {
    /// Advance the same timeline and transducer history when a host cannot accept audio.
    /// Use the normal span boundaries even for blocks larger than the prepared capacity.
    pub fn render_discard(
        &mut self,
        transport: Transport,
        changes: &[Timed<ControlChange>],
        events: &[Timed<AcousticEvent>],
        frames: usize,
    ) -> Result<(), RenderError> {
        self.render_block(transport, changes, events, frames, None)
    }

    fn render_block(
        &mut self,
        transport: Transport,
        changes: &[Timed<ControlChange>],
        events: &[Timed<AcousticEvent>],
        frames: usize,
        mut out: Option<OutputBuses<'_>>,
    ) -> Result<(), RenderError> {
        if transport.jump {
            // Seek: nothing pending may sound, ringing strings keep ringing. Attacks the
            // previous timeline left on a block boundary or in a call with no frames are
            // dropped; its releases, chokes and controllers still apply, so nothing sticks.
            self.pairs.cancel_all();
            self.cancel_sweep();
            // Variation restarts from the song position, so a passage sounds the same each
            // time it is reached by a jump. No position, a non-finite one and either zero
            // all count as the start.
            self.attacks = 0;
            self.epoch = match transport.pos_beats {
                Some(beats) if beats.is_finite() && beats != 0.0 => beats.to_bits(),
                _ => 0,
            };
            // What is kept is closed up in order, so events queued after the jump follow it.
            let mut kept = 0;
            for i in 0..CARRY_EVENTS {
                match self.carried_events[i].take() {
                    None
                    | Some(
                        AcousticEvent::NoteOn { .. }
                        | AcousticEvent::Strum { .. }
                        | AcousticEvent::BodyKnock { .. },
                    ) => {}
                    event => {
                        self.carried_events[kept] = event;
                        kept += 1;
                    }
                }
            }
        }
        let (mut next_change, mut next_event, mut done) = (0, 0, 0);
        let mut carried = true;
        loop {
            // Automation first, then host gestures, then partners that are due. What the
            // previous block left on its boundary comes before this block's own offset zero.
            // Running ramps reach this sample before anything replaces them, so a change on a
            // grid step or on a ramp's last sample starts from the same value however the
            // host cut its blocks.
            self.advance_ramps();
            if std::mem::take(&mut carried) {
                for i in 0..CARRY_CHANGES {
                    if let Some(change) = self.carried_changes[i].take() {
                        self.change(change);
                    }
                }
            }
            while let Some(change) = changes.get(next_change) {
                let offset = change.offset_samples as usize;
                if offset > done || offset == frames && frames > 0 {
                    break;
                }
                if offset < done {
                    bump(&mut self.counters.late);
                }
                self.change(change.event);
                next_change += 1;
            }
            if frames == 0 {
                // A call with no frames flushes controls and queues its notes: nothing may
                // sound, and no partner may fire ahead of an event the next call brings for
                // this same sample.
                break;
            }
            if done == 0 {
                for i in 0..CARRY_EVENTS {
                    if let Some(event) = self.carried_events[i].take() {
                        self.event(event);
                    }
                }
            }
            while let Some(event) = events.get(next_event) {
                let offset = event.offset_samples as usize;
                if offset > done || offset == frames && frames > 0 {
                    break;
                }
                if offset < done {
                    bump(&mut self.counters.late);
                }
                self.event(event.event);
                next_event += 1;
            }
            if done == frames {
                // The block's last sample is rendered. Events on the boundary wait for the next
                // block, so they meet that block's offset-zero events and its due partners.
                break;
            }
            self.flush();
            let mut due =
                [Strike { course: CourseIndex(0), member: 0, generation: 0, at: 0 }; MAX_COURSES];
            let n = self.pairs.take_due(self.clock, &mut due);
            for strike in &due[..n] {
                self.strike(*strike);
            }
            self.sweep_now();
            let mut n = (frames - done).min(self.port.len());
            let next_offsets = [
                changes.get(next_change).map(|c| c.offset_samples as usize),
                events.get(next_event).map(|e| e.offset_samples as usize),
            ];
            for offset in next_offsets.into_iter().flatten() {
                n = n.min(offset.min(frames) - done);
            }
            let sweep = self.sweep.iter().flatten().map(|step| step.at).min();
            let ramp = self.next_ramp_step();
            for at in [self.pairs.next_due(), sweep, self.sweep_end, ramp].into_iter().flatten() {
                n = n.min(usize::try_from(at - self.clock).unwrap_or(usize::MAX));
            }
            let port = &mut self.port[..n];
            self.bank.render_port(port);
            let span = match &mut out {
                Some(out) => out.span(done, n).ok_or(RenderError::Layout)?,
                None => {
                    OutputBuses { main: Main::Mono(&mut self.discard[..n]), mic: None, piezo: None }
                }
            };
            self.transducers.process(port, &self.controls.mic(), span);
            self.clock += n as u64;
            done += n;
        }
        // On the boundary: carried. Past it, or beyond the carry space: counted, not played.
        for change in &changes[next_change..] {
            let free = self.carried_changes.iter_mut().find(|slot| slot.is_none());
            match free {
                Some(slot) if change.offset_samples as usize == frames => {
                    *slot = Some(change.event)
                }
                _ => bump(&mut self.counters.dropped),
            }
        }
        for event in &events[next_event..] {
            let free = self.carried_events.iter_mut().find(|slot| slot.is_none());
            match free {
                Some(slot) if event.offset_samples as usize == frames => *slot = Some(event.event),
                _ => bump(&mut self.counters.dropped),
            }
        }
        Ok(())
    }
}

fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

fn quantize(velocity: f32) -> u16 {
    (velocity.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16
}
