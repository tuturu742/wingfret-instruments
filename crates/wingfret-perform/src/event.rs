//! Input events (from MIDI / note expressions) and performance events (to the sound layer).

/// How incoming notes are mapped to strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMode {
    /// Plain notes; the plugin chooses strings.
    #[default]
    Keyboard,
    /// MPE (lower zone): channel 1 is the master channel, 2..16 carry one note each with its own
    /// pitch bend. The plugin still chooses strings.
    Mpe,
    /// MIDI guitar: one channel per string (base channel = string 1), fret from the pitch.
    Guitar,
}

/// Normalised input. Channels and keys are zero-based.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputEvent {
    NoteOn {
        channel: u8,
        key: u8,
        velocity: f32,
        voice_id: Option<i32>,
    },
    NoteOff {
        channel: u8,
        key: u8,
        voice_id: Option<i32>,
    },
    /// Stop this note immediately.
    Choke {
        channel: u8,
        key: u8,
        voice_id: Option<i32>,
    },
    /// -1..1, 0 = centre.
    PitchBend {
        channel: u8,
        value: f32,
    },
    ChannelPressure {
        channel: u8,
        value: f32,
    },
    /// Value 0..1.
    Cc {
        channel: u8,
        cc: u8,
        value: f32,
    },
    /// Per-note tuning offset in semitones (CLAP note expression).
    NoteTuning {
        channel: u8,
        key: u8,
        voice_id: Option<i32>,
        semitones: f32,
    },
    /// Panic: release everything at once.
    AllNotesOff,
}

impl InputEvent {
    pub(crate) fn is_panic(&self) -> bool {
        matches!(self, Self::AllNotesOff | Self::Cc { cc: 120 | 123, .. })
    }
}

/// How a string is set in motion.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum PluckKind {
    #[default]
    Pick,
    /// Picked with a finger lightly touching at `node` (fraction of the vibrating length from
    /// the bridge), lifted right after.
    Harmonic { node: f32 },
    /// Picked with the thumb grazing the string just after the pick.
    Pinch,
    /// Hammered onto the fret by the picking hand.
    Tap,
    /// Picked and muted at once by the fretting hand: a short, quiet note (low velocities).
    Ghost,
    /// Struck while fully muted (muted strings in a voicing, chucks): a percussive click.
    Muted,
    /// Struck by the thumb over the end of the neck; the string hits the frets.
    Slap,
    /// Pulled away from the board and released; it snaps against the frets.
    Pop,
}

/// What happens to a string when its note ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseMode {
    /// Fretting hand lifts and mutes the string.
    Mute,
    /// Choke immediately (panic, choke events).
    Choke,
}

/// How a legato note continues the previous one on the same string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegatoKind {
    /// Finger hammers onto a higher fret: small excitation, no pick.
    Hammer,
    /// Finger lifts to a lower fret (or open): no new excitation.
    Pull,
    /// Finger slides along the neck: stepped on a fretted neck.
    Slide,
}

/// Latched playing technique, chosen by keyswitch or UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Articulation {
    #[default]
    Normal,
    /// Palm mute on every note.
    PalmMute,
    /// Every new note continues the last sounding note on its string when it can (hammer/pull).
    Legato,
    /// Like legato, but transitions are slides.
    Slide,
    /// Fully muted ("dead") notes.
    Dead,
    /// Harmonics: natural where the pitch has one, otherwise fretted 12 frets below with the
    /// finger touching over the 12th fret above the stop.
    Harmonic,
    /// Pinch harmonics: the thumb grazes the string right after the pick.
    Pinch,
    /// Tapping: the picking hand hammers the note onto the fret, no pick.
    Tap,
    /// Slap bass: the thumb strikes the lower strings, the fingers pop the upper ones.
    Slap,
    /// Pop: the finger pulls the string away from the board and lets it snap back.
    Pop,
}

impl Articulation {
    /// Keyswitch order, from the keyswitch base key upward.
    pub const KEYSWITCHES: [Articulation; 10] = [
        Articulation::Normal,
        Articulation::PalmMute,
        Articulation::Legato,
        Articulation::Slide,
        Articulation::Dead,
        Articulation::Harmonic,
        Articulation::Pinch,
        Articulation::Tap,
        Articulation::Slap,
        Articulation::Pop,
    ];

    pub fn index(self) -> u8 {
        Self::KEYSWITCHES.iter().position(|&a| a == self).unwrap_or(0) as u8
    }

    pub fn from_index(i: u8) -> Self {
        Self::KEYSWITCHES.get(i as usize).copied().unwrap_or_default()
    }
}

/// What the pitch wheel bends in keyboard mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WheelMode {
    /// The string of the most recent note.
    #[default]
    LastNote,
    /// Every sounding string.
    AllNotes,
    /// Nothing.
    Off,
}

/// Notes that no string can play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutOfRange {
    #[default]
    Ignore,
    /// Move by octaves into the playable range.
    Fold,
}

/// When every string that could play a new note is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotePriority {
    /// The new note takes the string (the old note stops).
    #[default]
    Newest,
    /// The new note is dropped.
    Oldest,
}

/// The contract between the performance layer and the sound layer. Strings are zero-based
/// (0 = highest string).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PerformanceEvent {
    /// Fret (continuous fret position, 0 = open/capo) and pick the string.
    Pluck { string: u8, position: f32, velocity: f32, kind: PluckKind },
    /// Change the fretted position without picking.
    Legato { string: u8, position: f32, kind: LegatoKind, velocity: f32 },
    /// Palm mute amount (0..1) on one string or all.
    Damp { string: Option<u8>, amount: f32 },
    /// Fretting-hand vibrato depth (peak semitones) on fretted sounding strings.
    Vibrato { depth: f32 },
    /// End the note on a string.
    Release { string: u8, mode: ReleaseMode },
    /// Pitch offset from tension, semitones, reached over `glide_ms`.
    Bend { string: u8, semitones: f32, glide_ms: f32 },
    /// Sustain pedal: let notes ring after note-off.
    Sustain(bool),
}

/// Fixed-capacity event buffer (no allocation). Each event can be delayed (strums).
#[derive(Debug, Clone)]
pub struct EventBuf {
    items: [PerformanceEvent; Self::CAPACITY],
    delays_ms: [f32; Self::CAPACITY],
    len: usize,
    /// Events dropped because the buffer was full.
    pub dropped: u32,
}

impl Default for EventBuf {
    fn default() -> Self {
        Self {
            items: [PerformanceEvent::Sustain(false); Self::CAPACITY],
            delays_ms: [0.0; Self::CAPACITY],
            len: 0,
            dropped: 0,
        }
    }
}

impl EventBuf {
    /// Room for a full batch of input events (64) that each make several performance events
    /// (a chord's notes, strings struck, stops, damping).
    pub const CAPACITY: usize = 512;

    pub fn push(&mut self, e: PerformanceEvent) {
        self.push_at(0.0, e);
    }

    /// Queue `e` to happen `delay_ms` from now.
    pub fn push_at(&mut self, delay_ms: f32, e: PerformanceEvent) {
        if self.len < Self::CAPACITY {
            self.items[self.len] = e;
            self.delays_ms[self.len] = delay_ms.max(0.0);
            self.len += 1;
        } else {
            self.dropped += 1;
        }
    }

    /// Delay of event `i`, milliseconds.
    pub fn delay_ms(&self, i: usize) -> f32 {
        self.delays_ms[i]
    }

    pub fn as_slice(&self) -> &[PerformanceEvent] {
        &self.items[..self.len]
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}
