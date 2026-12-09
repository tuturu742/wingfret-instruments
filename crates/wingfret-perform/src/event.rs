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

/// What happens to a string when its note ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseMode {
    /// Fretting hand lifts and mutes the string.
    Mute,
    /// Choke immediately (panic, choke events).
    Choke,
}

/// The contract between the performance layer and the sound layer. Strings are zero-based
/// (0 = highest string).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PerformanceEvent {
    /// Fret (continuous fret position, 0 = open/capo) and pick the string.
    Pluck { string: u8, position: f32, velocity: f32 },
    /// End the note on a string.
    Release { string: u8, mode: ReleaseMode },
    /// Pitch offset from tension, semitones, reached over `glide_ms`.
    Bend { string: u8, semitones: f32, glide_ms: f32 },
    /// Sustain pedal: let notes ring after note-off.
    Sustain(bool),
}

/// Fixed-capacity event buffer (no allocation).
#[derive(Debug, Clone)]
pub struct EventBuf {
    items: [PerformanceEvent; Self::CAPACITY],
    len: usize,
    /// Events dropped because the buffer was full.
    pub dropped: u32,
}

impl Default for EventBuf {
    fn default() -> Self {
        Self { items: [PerformanceEvent::Sustain(false); Self::CAPACITY], len: 0, dropped: 0 }
    }
}

impl EventBuf {
    pub const CAPACITY: usize = 64;

    pub fn push(&mut self, e: PerformanceEvent) {
        if self.len < Self::CAPACITY {
            self.items[self.len] = e;
            self.len += 1;
        } else {
            self.dropped += 1;
        }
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
