//! Event boundary between host/CLI input and the acoustic performance engine.
//! No host IDs, serialization or ABI are frozen by these Rust types.

use super::{AcousticDef, CourseIndex, MicControls, OutputBuses, Timed};

pub const CONTROL_GRID_SAMPLES: u32 = 16;
pub const EVENT_CAPACITY: usize = 1024;
pub const CONTROLLER_LIMIT: usize = 768;
pub const NON_RELEASE_LIMIT: usize = 896;

/// MIDI and CLI input without an explicit stroke starts down. A direction
/// switch persists until changed. Do not infer alternation from event order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stroke {
    #[default]
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Pick,
    Finger,
    Thumb,
    Nail,
    StringTap,
    Hammer,
    Dead,
    Harmonic,
}

/// Zero-based channel, MIDI key and optional host-provided note identity.
/// With no ID, release the oldest matching key on the channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    pub channel: u8,
    pub key: u8,
    pub note_id: Option<i32>,
}

/// Keep MIDI release ownership distinct from explicit host wildcard matching.
/// A MIDI release consumes one FIFO entry, including stolen entries. A host
/// selector addresses all voices satisfying every supplied field. None is a
/// wildcard, so a selector with no fields intentionally addresses all voices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteTarget {
    Oldest { channel: u8, key: u8 },
    Matching { channel: Option<u8>, key: Option<u8>, note_id: Option<i32> },
}

impl From<Note> for NoteTarget {
    fn from(note: Note) -> Self {
        match note.note_id {
            None => Self::Oldest { channel: note.channel, key: note.key },
            Some(id) => Self::Matching {
                channel: Some(note.channel),
                key: Some(note.key),
                note_id: Some(id),
            },
        }
    }
}

impl NoteTarget {
    /// A NoteOff with this target releases all held keys like CC123 on every
    /// channel, respecting sustain. A Choke bypasses sustain on every match.
    pub const ALL: Self = Self::Matching { channel: None, key: None, note_id: None };

    pub fn is_valid(self) -> bool {
        match self {
            Self::Oldest { channel, key } => channel < 16 && key < 128,
            Self::Matching { channel, key, note_id } => {
                channel.is_none_or(|v| v < 16)
                    && key.is_none_or(|v| v < 128)
                    && note_id.is_none_or(|id| id >= 0)
            }
        }
    }

    /// The caller stops at the first eligible entry for Oldest. Never fall back
    /// to another note on the same key if an explicit ID is absent from the ledger.
    pub fn selects(self, note: Note) -> bool {
        if !self.is_valid() || !note.is_valid() {
            return false;
        }
        match self {
            Self::Oldest { channel, key } => channel == note.channel && key == note.key,
            Self::Matching { channel, key, note_id } => {
                channel.is_none_or(|v| v == note.channel)
                    && key.is_none_or(|v| v == note.key)
                    && note_id.is_none_or(|id| Some(id) == note.note_id)
            }
        }
    }
}

impl Note {
    pub fn is_valid(self) -> bool {
        self.channel < 16 && self.key < 128 && self.note_id.is_none_or(|id| id >= 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AcousticEvent {
    /// Normalize MIDI velocity in the adapter. Convert zero-velocity MIDI attacks to releases.
    NoteOn {
        note: Note,
        velocity: f32,
        course: Option<CourseIndex>,
        stroke: Stroke,
        gesture: Gesture,
    },
    NoteOff {
        target: NoteTarget,
        velocity: f32,
    },
    Choke {
        target: NoteTarget,
    },
    /// Trigger a sweep of held targets. Direct note entry uses the stroke on NoteOn.
    Strum {
        stroke: Stroke,
    },
    BodyKnock {
        strength: f32,
        brightness: f32,
    },
    /// Raw seven-bit CC. CC64 values below 64 release hold.
    Cc {
        channel: u8,
        cc: u8,
        value: u8,
    },
    /// Bipolar fraction of the configured bend range.
    Bend {
        channel: u8,
        amount: f32,
    },
    Pressure {
        target: NoteTarget,
        amount: f32,
    },
    /// Host tuning expression in semitones, independent of channel bend range.
    /// Combine with channel bend and partner detune before clamping to ±24
    /// semitones (wave speed ratio 0.25–4). Count each clamped update.
    NoteTuning {
        target: NoteTarget,
        semitones: f32,
    },
    Panic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventClass {
    Controller,
    Attack,
    Release,
}

impl AcousticEvent {
    /// Validate external values before indexing the note ledger or scheduling.
    pub fn is_valid(self, courses: usize) -> bool {
        let unit = |v: f32| (0.0..=1.0).contains(&v);
        match self {
            Self::NoteOn { note, velocity, course, .. } => {
                note.is_valid()
                    && unit(velocity)
                    && velocity > 0.0
                    && course.is_none_or(|i| usize::from(i.0) < courses.min(super::MAX_COURSES))
            }
            Self::NoteOff { target, velocity } => target.is_valid() && unit(velocity),
            Self::Choke { target } => target.is_valid(),
            Self::Strum { .. } | Self::Panic => true,
            Self::BodyKnock { strength, brightness } => unit(strength) && unit(brightness),
            Self::Cc { channel, cc, value } => channel < 16 && cc < 128 && value < 128,
            Self::Bend { channel, amount } => channel < 16 && (-1.0..=1.0).contains(&amount),
            Self::Pressure { target, amount } => target.is_valid() && unit(amount),
            Self::NoteTuning { target, semitones } => {
                target.is_valid() && (-128.0..=128.0).contains(&semitones)
            }
        }
    }

    /// Reservation class only. Dispatch order always follows arrival order for ties.
    pub fn class(self) -> EventClass {
        match self {
            Self::NoteOff { .. }
            | Self::Choke { .. }
            | Self::Panic
            | Self::Cc { cc: 120 | 123, .. }
            | Self::Cc { cc: 64, value: 0..=63, .. } => EventClass::Release,
            Self::Cc { .. }
            | Self::Bend { .. }
            | Self::Pressure { .. }
            | Self::NoteTuning { .. } => EventClass::Controller,
            Self::NoteOn { .. } | Self::Strum { .. } | Self::BodyKnock { .. } => EventClass::Attack,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    PluckPosM,
    Hardness,
    PalmMute,
    StrumMs,
    PairMs,
    MicDistanceM,
    MicAngleDeg,
    Width,
    PiezoMix,
    GainDb,
    PairDetuneCents,
    StrumMode,
    Capo,
    ReferenceHz,
    BendRange,
    ReleaseMute,
    /// Seeded strike variation. Zero preserves the unvaried performance.
    Variation,
}

#[derive(Clone, Copy, Debug)]
pub struct ControlSpec {
    pub key: &'static str,
    pub min: f32,
    pub max: f32,
    pub initial: f32,
    pub discrete: bool,
}

impl Control {
    pub const ALL: [Self; 17] = [
        Self::PluckPosM,
        Self::Hardness,
        Self::PalmMute,
        Self::StrumMs,
        Self::PairMs,
        Self::MicDistanceM,
        Self::MicAngleDeg,
        Self::Width,
        Self::PiezoMix,
        Self::GainDb,
        Self::PairDetuneCents,
        Self::StrumMode,
        Self::Capo,
        Self::ReferenceHz,
        Self::BendRange,
        Self::ReleaseMute,
        Self::Variation,
    ];

    pub fn spec(self) -> ControlSpec {
        use Control::*;
        let (key, min, max, initial) = match self {
            PluckPosM => ("pluck_pos_m", 0.03, 0.30, 0.12),
            Hardness => ("hardness", 0., 1., 0.45),
            PalmMute => ("palm_mute", 0., 1., 0.),
            StrumMs => ("strum_ms", 0., 120., 24.),
            PairMs => ("pair_ms", 0., 8., 2.),
            MicDistanceM => ("mic_distance_m", 0.10, 2., 0.35),
            MicAngleDeg => ("mic_angle_deg", -90., 90., 20.),
            Width => ("width", 0., 1., 0.4),
            PiezoMix => ("piezo_mix", 0., 1., 0.),
            GainDb => ("gain_db", -60., 6., -6.),
            PairDetuneCents => ("pair_detune_cents", -8., 8., 0.),
            StrumMode => ("strum_mode", 0., 1., 0.),
            Capo => ("capo", 0., 12., 0.),
            ReferenceHz => ("reference_hz", 415., 466., 440.),
            BendRange => ("bend_range", 1., 12., 2.),
            ReleaseMute => ("release_mute", 0., 1., 0.5),
            Variation => ("variation", 0., 1., 0.),
        };
        ControlSpec {
            key,
            min,
            max,
            initial,
            discrete: matches!(self, StrumMode | Capo | BendRange),
        }
    }
}

/// Physical parameter units. StrumMode uses 0 for direct and 1 for triggered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls([f32; Control::ALL.len()]);

impl Default for Controls {
    fn default() -> Self {
        Self(Control::ALL.map(|c| c.spec().initial))
    }
}

impl Controls {
    pub fn get(&self, control: Control) -> f32 {
        self.0[control as usize]
    }

    /// Ignore nonfinite updates. Clamp finite values before publishing to DSP.
    pub fn set(&mut self, control: Control, value: f32) -> bool {
        if !value.is_finite() {
            return false;
        }
        let spec = control.spec();
        let bounded = value.clamp(spec.min, spec.max);
        self.0[control as usize] = if spec.discrete { bounded.round() } else { bounded };
        true
    }

    pub fn mic(&self) -> MicControls {
        use Control::*;
        MicControls {
            mic_distance_m: self.get(MicDistanceM),
            mic_angle_deg: self.get(MicAngleDeg),
            width: self.get(Width),
            piezo_mix: self.get(PiezoMix),
            gain_db: self.get(GainDb),
        }
    }
}

/// Start from the value at the event sample. Zero duration and discrete controls
/// step immediately. Otherwise reach target after duration_samples, across blocks.
/// Capo changes apply to new placements, leaving ringing stops alone. Bend range
/// applies on the next bend event. Reference pitch retunes ringing members.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlChange {
    pub control: Control,
    pub target: f32,
    pub duration_samples: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transport {
    pub playing: bool,
    pub pos_beats: Option<f64>,
    pub tempo_bpm: Option<f64>,
    pub jump: bool,
}

/// Cumulative, saturating diagnostics since reset. Read on the render thread
/// and copy into a bounded display snapshot. Late discarded events count as
/// both late and dropped. Unplaced counts requests with no playable course.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderCounters {
    pub invalid: u64,
    pub dropped: u64,
    pub late: u64,
    pub unplaced: u64,
    /// Wave speed requests that were clamped, one per member: a bend past the limit on a
    /// paired course adds two.
    pub pitch_clamps: u64,
    pub release_overflows: u64,
}

/// Prepare off the audio thread. The engine retains controls and ramps across calls.
/// The adapter supplies changes and notes in separate ordered streams. At a tie,
/// apply automation before host gestures, then due partners and strum strokes.
/// Retaking a course invalidates its old partner even if due on this sample.
/// Solve simultaneous direct attacks jointly, preserving host ordering for
/// ownership conflicts. Emit the resulting attacks in physical stroke order.
/// Never delay a direct note to gather a chord or relocate a sounding note
/// when later keys arrive. A triggered sweep solves held targets at trigger time.
/// Keep the control grid anchored to the sample clock, independent of host blocks.
/// A zero-frame call flushes controls and queues notes without advancing time.
/// Seek cancels pending attacks and preserves ringing state. Reset clears histories
/// and held notes while retaining current parameter values. Reset also clears
/// counters, restores the prepare seed and restarts the note index at zero.
/// Derive knock noise seeds from that same deterministic performance stream.
pub trait RenderHarness: Sized + Send {
    type PrepareError: core::fmt::Debug;
    type RenderError: core::fmt::Debug + Copy;
    fn prepare(
        def: &AcousticDef,
        rate_hz: f32,
        max_block: usize,
        initial: Controls,
        seed: u64,
    ) -> Result<Self, Self::PrepareError>;
    fn render(
        &mut self,
        transport: Transport,
        changes: &[Timed<ControlChange>],
        events: &[Timed<AcousticEvent>],
        out: OutputBuses<'_>,
    ) -> Result<(), Self::RenderError>;
    fn counters(&self) -> RenderCounters;
    fn latency_samples(&self) -> u32;
    fn is_silent(&self) -> bool;
    /// Clears note ownership and release history. Discard stale host events on reset.
    /// A delayed anonymous note-off can otherwise release a new note on the same channel and key.
    fn reset(&mut self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variation_is_continuous_and_off_by_default() {
        let mut controls = Controls::default();
        let amount = Control::Variation;
        assert_eq!(controls.get(amount), 0.0);
        for (requested, expected) in [(-0.1, 0.0), (0.25, 0.25), (1.1, 1.0)] {
            assert!(controls.set(amount, requested));
            assert_eq!(controls.get(amount), expected);
        }
    }

    #[test]
    fn controls_match_the_readme_and_ignore_nonfinite_updates() {
        let defaults = Controls::default();
        let brief = include_str!("../README.md");
        let brief = brief.split_once("| Persistent key |").unwrap().1.split_once("\n\n").unwrap().0;
        let keys: Vec<_> = brief
            .lines()
            .filter_map(|line| line.strip_prefix("| `")?.split_once('`').map(|(key, _)| key))
            .collect();
        assert_eq!(keys, Control::ALL.map(|c| c.spec().key));
        for (i, c) in Control::ALL.into_iter().enumerate() {
            let spec = c.spec();
            assert_eq!(i, c as usize);
            assert!(!keys[..i].contains(&spec.key));
            assert_eq!(defaults.get(c), spec.initial);
            assert!((spec.min..=spec.max).contains(&spec.initial));
            let mut controls = defaults;
            assert!(!controls.set(c, f32::NAN));
            assert!(!controls.set(c, f32::INFINITY));
            assert_eq!(controls, defaults);
            assert!(controls.set(c, f32::MAX));
            assert_eq!(controls.get(c), spec.max);
            assert!(controls.set(c, -f32::MAX));
            assert_eq!(controls.get(c), spec.min);
        }
        let mut controls = defaults;
        controls.set(Control::Capo, 2.7);
        assert_eq!(controls.get(Control::Capo), 3.0);
        assert_eq!(
            controls.mic(),
            MicControls {
                mic_distance_m: 0.35,
                mic_angle_deg: 20.,
                width: 0.4,
                piezo_mix: 0.,
                gain_db: -6.
            }
        );
    }

    #[test]
    fn wildcard_note_off_targets_every_channel_and_reserves_release_space() {
        let event = AcousticEvent::NoteOff { target: NoteTarget::ALL, velocity: 0.0 };
        assert_eq!(event.class(), EventClass::Release);
        assert!(event.is_valid(6));
        for channel in 0..16 {
            for note_id in [None, Some(0), Some(99)] {
                assert!(NoteTarget::ALL.selects(Note { channel, key: 64, note_id }));
            }
        }
        assert_eq!(Stroke::default(), Stroke::Down);
    }

    #[test]
    fn pedal_up_and_panic_use_the_release_reserve() {
        let cc = |cc, value| AcousticEvent::Cc { channel: 0, cc, value };
        for event in [cc(64, 63), cc(120, 0), cc(123, 0), AcousticEvent::Panic] {
            assert_eq!(event.class(), EventClass::Release);
        }
        assert_eq!(cc(64, 64).class(), EventClass::Controller);
        assert_eq!(cc(74, 0).class(), EventClass::Controller);
        assert_eq!(EVENT_CAPACITY - NON_RELEASE_LIMIT, 128);
    }

    #[test]
    fn invalid_events_cannot_address_an_absent_course_or_channel() {
        let on = |channel, course, velocity| AcousticEvent::NoteOn {
            note: Note { channel, key: 67, note_id: Some(0) },
            velocity,
            course: Some(CourseIndex(course)),
            stroke: Stroke::Down,
            gesture: Gesture::Pick,
        };
        assert!(on(15, 3, 1.).is_valid(4));
        for event in [
            on(16, 3, 1.),
            on(15, 4, 1.),
            on(0, 0, f32::NAN),
            on(0, 0, 0.),
            AcousticEvent::Bend { channel: 0, amount: 1.1 },
            AcousticEvent::Cc { channel: 0, cc: 128, value: 0 },
        ] {
            assert!(!event.is_valid(4));
        }
    }

    #[test]
    fn wildcard_voice_id_never_releases_a_replacement() {
        let target = NoteTarget::Matching { channel: None, key: None, note_id: Some(0) };
        let original = Note { channel: 15, key: 127, note_id: Some(0) };
        assert!(target.selects(original));
        for id in [Some(1), None] {
            assert!(!target.selects(Note { note_id: id, ..original }));
        }
        for e in [AcousticEvent::Choke { target }, AcousticEvent::NoteOff { target, velocity: 0.0 }]
        {
            assert!(e.is_valid(6));
            assert_eq!(e.class(), EventClass::Release);
        }
        assert!(
            !NoteTarget::Matching { channel: Some(0), key: None, note_id: Some(0) }
                .selects(original)
        );
    }

    #[test]
    fn concrete_midi_release_and_host_wildcards_have_distinct_ownership() {
        let note = Note { channel: 2, key: 40, note_id: None };
        assert_eq!(NoteTarget::from(note), NoteTarget::Oldest { channel: 2, key: 40 });
        let target = NoteTarget::Matching { channel: Some(2), key: None, note_id: None };
        assert!(target.selects(note));
        assert!(target.selects(Note { key: 60, ..note }));
        assert!(!target.selects(Note { channel: 1, ..note }));
        assert!(
            !NoteTarget::Matching { channel: None, key: Some(254), note_id: Some(1) }.is_valid()
        );
        assert!(!NoteTarget::Matching { channel: None, key: None, note_id: Some(-1) }.is_valid());
    }

    #[test]
    fn per_note_tuning_is_a_finite_controller() {
        let target = NoteTarget::Matching { channel: None, key: None, note_id: Some(7) };
        for semitones in [-128., 0.5, 128.] {
            let e = AcousticEvent::NoteTuning { target, semitones };
            assert!(e.is_valid(6));
            assert_eq!(e.class(), EventClass::Controller);
        }
        for semitones in [-129., 129., f32::NAN, f32::INFINITY] {
            assert!(!AcousticEvent::NoteTuning { target, semitones }.is_valid(6));
        }
    }
}
