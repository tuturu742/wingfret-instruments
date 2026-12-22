//! What an editor needs to draw the instrument: a fixed-size value the engine fills in on
//! request.
//!
//! [`Snapshot`] is `Copy` and holds no references, so a plugin adapter can take one after a
//! block and publish it to its editor by whatever means it has. The engine does no
//! synchronisation and keeps no snapshot of its own: taking one reads state and allocates
//! nothing.

use crate::engine::Diagnostics;
use crate::pairs;
use wingfret_acoustic_def::{Gesture, MAX_COURSES, RenderCounters, Stroke};

/// What a course is doing, as far as the performance layer knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CourseStatus {
    /// Not struck since the reset.
    #[default]
    Idle,
    /// A note that has not been released owns the course.
    Held,
    /// Released and left to ring, under the pedal or by the release setting. Whether it can
    /// still be heard is in the members' levels.
    Ringing,
    /// Struck and since damped or choked.
    Damped,
}

/// One string of a course.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MemberView {
    /// Index of the string in the model's member list.
    pub member: u8,
    /// Sample-clock time of its latest strike since the reset.
    pub struck_at: Option<u64>,
    /// The pitch this string was itself last told to sound, as a MIDI note number with
    /// fractions: its open pitch and the definition's detune, and from its own latest strike
    /// the frets above the course's first fret and the harmonic, and the offset last sent to
    /// the bank for it (channel bend, note tuning and, on the second string, pair detune). A
    /// partner still to come keeps its earlier pitch until its own strike.
    pub sounding_midi: f32,
    /// The bank's level reading for the string, zero when it has died away.
    pub level: f32,
}

/// One course.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CourseView {
    pub status: CourseStatus,
    /// Key, fret, partial (zero for an ordinary note), velocity, gesture and stroke of the
    /// latest attack. Meaningless while the status is idle.
    pub key: u8,
    pub stop_frets: u8,
    pub partial: u8,
    pub velocity: f32,
    pub gesture: Gesture,
    pub stroke: Stroke,
    /// Sample-clock time of the latest attack.
    pub struck_at: u64,
    /// One or two strings; only the first `member_count` of `members` are meaningful.
    pub member_count: u8,
    pub members: [MemberView; 2],
    /// The second string of a pair that has not sounded yet: its member index and when it is
    /// due.
    pub pending_partner: Option<(u8, u64)>,
}

impl Default for CourseView {
    fn default() -> Self {
        Self {
            status: CourseStatus::Idle,
            key: 0,
            stop_frets: 0,
            partial: 0,
            velocity: 0.0,
            gesture: Gesture::Pick,
            stroke: Stroke::Down,
            struck_at: 0,
            member_count: 0,
            members: [MemberView::default(); 2],
            pending_partner: None,
        }
    }
}

/// The engine at one moment. See the module text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Sample clock: frames rendered since the reset.
    pub clock: u64,
    /// Only the first `course_count` of `courses` are meaningful.
    pub course_count: u8,
    pub courses: [CourseView; MAX_COURSES],
    /// Notes the ledger holds, released under a pedal or not.
    pub held_notes: u8,
    /// Time of the latest body knock and of the latest triggered stroke, with its direction.
    pub last_knock_at: Option<u64>,
    pub last_strum: Option<(u64, Stroke)>,
    /// What could not be played: `counters.unplaced` and `diagnostics.refused` among them.
    pub counters: RenderCounters,
    pub diagnostics: Diagnostics,
    pub pairs: pairs::Counters,
}
