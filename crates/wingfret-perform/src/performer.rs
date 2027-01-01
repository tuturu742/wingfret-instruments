//! Turns input events into performance events: string choice (fingering solver), articulation
//! state, legato inference, palm mute, vibrato and bends.
//!
//! Notes that arrive at the same sample are solved together as a chord ([`Performer::handle_batch`]);
//! notes arriving one by one use the causal note solver, which tracks the hand.

use crate::chords::{self, REGIONS, VoicingLibrary};
use crate::event::{
    Articulation, EventBuf, InputEvent, InputMode, LegatoKind, NotePriority, OutOfRange,
    PerformanceEvent, PluckKind, ReleaseMode, WheelMode,
};
use crate::fingering::{BoardState, Fretboard, MAX_CHORD, Occupancy, Placement};
use crate::strum::{Step, StrumDirection, StrumMode, StrumSettings, VoicingMode};
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};

/// MIDI CC numbers used here.
const CC_SUSTAIN: u8 = 64;
const CC_ALL_SOUND_OFF: u8 = 120;
const CC_RESET_CONTROLLERS: u8 = 121;
const CC_ALL_NOTES_OFF: u8 = 123;
/// Smoothing for bends that arrive as MIDI steps.
const BEND_GLIDE_MS: f32 = 4.0;
/// Notes closer together than this are a (rolled) chord, not legato.
const LEGATO_MIN_GAP_MS: f64 = 40.0;
/// Widest fret span one hand position covers: one finger per fret, plus a stretch. A run of
/// hammer-ons and pull-offs on one string stays inside it.
const HAND_REACH_FRETS: f32 = 4.0;
/// Slide time per fret, and its limits.
const SLIDE_MS_PER_FRET: f32 = 18.0;
const SLIDE_MS_MIN: f32 = 30.0;
const SLIDE_MS_MAX: f32 = 250.0;
/// Most notes in one batch handled as a chord.
const MAX_BATCH: usize = 32;
/// Keys a strummed chord can hold.
const MAX_HELD: usize = 16;
/// Stroke keys after the articulation keyswitches: down, up, chuck, mute.
const STROKE_KEYS: u8 = 4;
/// Highest base that leaves space for every articulation and stroke key.
pub const MAX_KEYSWITCH_BASE: u8 = 128 - Articulation::KEYSWITCHES.len() as u8 - STROKE_KEYS;
/// Level of soft pattern strokes relative to accented ones.
const SOFT_STROKE: f32 = 0.6;
/// Natural harmonics tried, strongest first (harmonic number).
const HARMONICS: [f32; 7] = [2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];

/// How overlapping notes are interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LegatoMode {
    /// Every note is picked.
    Off,
    /// A note played while the previous one is still held continues it on the same string
    /// (hammer-on, pull-off; slide with the slide articulation).
    #[default]
    Overlap,
}

/// User settings (from plugin parameters).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PerformerSettings {
    pub mode: InputMode,
    /// Pitch wheel range in keyboard and guitar mode, semitones.
    pub bend_range: f32,
    /// Per-note pitch bend range in MPE mode, semitones.
    pub mpe_bend_range: f32,
    /// Channel of string 1 in guitar mode (zero-based).
    pub guitar_base_channel: u8,
    /// Let the pitch wheel bend open strings.
    pub bend_open_strings: bool,
    pub wheel_mode: WheelMode,
    pub out_of_range: OutOfRange,
    pub priority: NotePriority,
    pub legato: LegatoMode,
    /// Largest interval played as a hammer-on or pull-off, semitones.
    pub legato_max: f32,
    /// Keyswitches enabled, and the key of the first one (zero-based MIDI key).
    pub keyswitches: bool,
    pub keyswitch_base: u8,
    /// Articulation chosen in the UI; keyswitches override it until the UI value changes.
    pub articulation: Articulation,
    /// Palm mute amount used by the palm-mute articulation (0..1).
    pub palm_depth: f32,
    /// Distance of the palm from the bridge, metres.
    pub palm_position_m: f32,
    /// CC for continuous palm mute (0 = none).
    pub palm_cc: u8,
    /// CC for vibrato depth (0 = none; 1 = mod wheel).
    pub vibrato_cc: u8,
    /// Vibrato depth at full controller, semitones.
    pub vibrato_depth: f32,
    /// Continuous palm mute from the UI / automation (0..1); combined with the CC and keyswitch.
    pub palm: f32,
    /// Notes softer than this are ghost notes: picked and muted at once (0 = off).
    pub ghost_velocity: f32,
    pub strum: StrumSettings,
}

impl Default for PerformerSettings {
    fn default() -> Self {
        Self {
            mode: InputMode::Keyboard,
            bend_range: 2.0,
            mpe_bend_range: 48.0,
            guitar_base_channel: 0,
            bend_open_strings: false,
            wheel_mode: WheelMode::LastNote,
            out_of_range: OutOfRange::Ignore,
            priority: NotePriority::Newest,
            legato: LegatoMode::Overlap,
            legato_max: 5.0,
            keyswitches: true,
            keyswitch_base: 24,
            articulation: Articulation::Normal,
            palm_depth: 0.6,
            palm_position_m: 0.012,
            palm_cc: 4,
            vibrato_cc: 1,
            vibrato_depth: 0.4,
            palm: 0.0,
            ghost_velocity: 0.08,
            strum: StrumSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Note {
    channel: u8,
    key: u8,
    voice_id: Option<i32>,
}

impl Note {
    fn matches(&self, channel: u8, key: u8, voice_id: Option<i32>) -> bool {
        match (voice_id, self.voice_id) {
            (Some(a), Some(b)) => a == b,
            _ => self.channel == channel && self.key == key,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct StringState {
    /// The note this string is playing, if any.
    note: Option<Note>,
    /// Key still held down.
    held: bool,
    /// Sounding (held, or ringing on sustain).
    ringing: bool,
    fret: f32,
    /// Monotonic counter value when the note started.
    age: u64,
    /// Bend from the pitch wheel / per-note bend, semitones.
    wheel: f32,
    /// Bend from per-note tuning expressions, semitones.
    tuning: f32,
    /// A still-held note this string's legato note replaced: releasing the legato note pulls off
    /// back to it.
    prev: Option<(Note, f32)>,
    /// Lowest and highest fret of the current run of hammers and pull-offs on this string (open
    /// strings left out): the run must fit under one hand.
    span: Option<(f32, f32)>,
}

/// What the fretboard view shows. Plain data, copied out once per block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FingeringView {
    /// Fret of each sounding string (`None` when silent).
    pub frets: [Option<f32>; MAX_STRINGS],
    pub held: [bool; MAX_STRINGS],
    pub hand: f32,
    pub hand_lock: Option<f32>,
    pub articulation: Articulation,
    pub palm: f32,
}

/// Input handling state for one plugin instance.
#[derive(Debug, Clone)]
pub struct Performer {
    set: PerformerSettings,
    board: Fretboard,
    n: usize,
    open: [f32; MAX_STRINGS],
    capo: f32,
    octave_offset: i32,
    strings: [StringState; MAX_STRINGS],
    sustain: bool,
    last_string: Option<usize>,
    last_note_ms: f64,
    channel_bend: [f32; 16],
    clock: u64,
    now_ms: f64,
    hand: f32,
    hand_lock: Option<f32>,
    artic: Articulation,
    palm_cc: f32,
    palm_sent: f32,
    vibrato_cc: f32,
    vibrato_sent: f32,
    /// Notes ignored because no string can play them.
    pub out_of_range: u32,
    /// Notes dropped because no string was free (priority, or more notes than strings).
    pub dropped: u32,
    voicings: VoicingLibrary,
    /// Keys held for the strummed chord, with velocity.
    strum_keys: [(u8, f32); MAX_HELD],
    strum_n: usize,
    /// The chord's fret per string (`None` = not struck) and strings struck muted.
    shape: [Option<f32>; MAX_STRINGS],
    shape_muted: [bool; MAX_STRINGS],
    /// When the last stroke started, its direction and how many strings it crossed.
    stroke_ms: f64,
    stroke_down: bool,
    next_down: bool,
}

/// A stroke requested by a key or a pattern step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StrokeKey {
    Down,
    Up,
    Chuck,
    Mute,
}

impl Performer {
    pub fn new(inst: &InstrumentDef, set: PerformerSettings) -> Self {
        let mut p = Self {
            set,
            board: Fretboard::new(inst),
            n: 0,
            open: [0.0; MAX_STRINGS],
            capo: 0.0,
            octave_offset: 0,
            strings: [StringState::default(); MAX_STRINGS],
            sustain: false,
            last_string: None,
            last_note_ms: f64::NEG_INFINITY,
            channel_bend: [0.0; 16],
            clock: 0,
            now_ms: 0.0,
            hand: 1.0,
            hand_lock: None,
            artic: set.articulation,
            palm_cc: 0.0,
            palm_sent: 0.0,
            vibrato_cc: 0.0,
            vibrato_sent: 0.0,
            out_of_range: 0,
            dropped: 0,
            voicings: VoicingLibrary::new(&[], 0),
            strum_keys: [(0, 0.0); MAX_HELD],
            strum_n: 0,
            shape: [None; MAX_STRINGS],
            shape_muted: [false; MAX_STRINGS],
            stroke_ms: f64::NEG_INFINITY,
            stroke_down: true,
            next_down: true,
        };
        p.set_instrument(inst);
        p
    }

    /// Load string data (clears all notes).
    pub fn set_instrument(&mut self, inst: &InstrumentDef) {
        self.board = Fretboard::new(inst);
        self.n = self.board.string_count();
        for (s, d) in inst.strings.iter().take(self.n).enumerate() {
            self.open[s] = d.note;
        }
        self.octave_offset = inst.midi.octave_offset;
        self.board.set_capo(self.capo);
        self.voicings = VoicingLibrary::new(&self.open[..self.n], inst.fret_count.min(36) as u8);
        self.voicings.set_capo(self.capo.round() as u8);
        self.strum_n = 0;
        self.shape = [None; MAX_STRINGS];
        self.strings = [StringState::default(); MAX_STRINGS];
        self.sustain = false;
        self.last_string = None;
        self.hand = 1.0;
    }

    /// Set the capo fret (0..=12). Real-time safe.
    pub fn set_capo(&mut self, capo: f32) {
        let capo = capo.clamp(0.0, 12.0);
        if (capo - self.capo).abs() > 1e-4 {
            self.capo = capo;
            self.board.set_capo(capo);
            self.voicings.set_capo(capo.round() as u8);
            if self.strum_n > 0 {
                self.update_shape();
            }
        }
    }

    /// Reset cached vibrato output after an engine reset so subsequent CC updates are not dropped.
    pub fn reset_vibrato(&mut self) {
        self.vibrato_cc = 0.0;
        self.vibrato_sent = 0.0;
    }

    /// Apply new settings; emits the palm mute and vibrato changes they cause.
    pub fn set_settings(&mut self, set: PerformerSettings, out: &mut EventBuf) {
        if set.articulation != self.set.articulation {
            self.artic = set.articulation;
        }
        let voicing_changed = set.strum.voicing != self.set.strum.voicing;
        if set.mode != self.set.mode {
            self.all_off(out);
        } else if set.mode == InputMode::Keyboard && set.strum.mode != self.set.strum.mode {
            // Held keys and strummed chords have different release paths. Finish
            // the old voices before switching, keeping the physical pedal state.
            let sustain = self.sustain;
            self.all_off(out);
            self.sustain = sustain;
        }
        self.set = set;
        if voicing_changed && self.strum_n > 0 {
            self.update_shape();
        }
        self.update_palm(out);
        self.update_vibrato(out);
    }

    pub fn settings(&self) -> &PerformerSettings {
        &self.set
    }

    /// Advance the performer's clock (used to tell chords from legato).
    pub fn tick(&mut self, ms: f64) {
        self.now_ms += ms;
    }

    /// Lock the fretting hand at a fret (manual override), or release it.
    pub fn set_hand_lock(&mut self, fret: Option<f32>) {
        self.hand_lock = fret.map(|f| f.clamp(0.0, self.board.fret_count()));
        if let Some(f) = self.hand_lock {
            self.hand = f.max(1.0);
        }
        if self.strum_n > 0 {
            self.update_shape();
        }
    }

    pub fn articulation(&self) -> Articulation {
        self.artic
    }

    /// Fret currently held on each string (`None` if the string is silent).
    pub fn sounding(&self, s: usize) -> Option<f32> {
        let st = &self.strings[s];
        st.ringing.then_some(st.fret)
    }

    pub fn view(&self) -> FingeringView {
        let mut v = FingeringView {
            frets: [None; MAX_STRINGS],
            held: [false; MAX_STRINGS],
            hand: self.hand,
            hand_lock: self.hand_lock,
            articulation: self.artic,
            palm: self.palm_sent,
        };
        for s in 0..self.n {
            v.frets[s] = self.sounding(s);
            v.held[s] = self.strings[s].held;
        }
        v
    }

    /// Current palm mute amount (what was last sent to the strings).
    pub fn palm(&self) -> f32 {
        self.palm_sent
    }

    /// Handle events that happen at the same instant. Keyswitches and controllers are applied
    /// first, so they affect notes in the same batch whatever order the host sent them in; then
    /// simultaneous note-ons are fingered together as a chord; finally stroke keys trigger on the
    /// newly updated chord shape.
    pub fn handle_batch(&mut self, evs: &[InputEvent], out: &mut EventBuf) {
        // Keyboard and guitar bends run in the note pass. Do not replay a
        // bend superseded by a reset in the earlier controller pass.
        let mut reset_before = [0; 16];
        for (i, &ev) in evs.iter().enumerate() {
            if let InputEvent::Cc { channel, cc: CC_RESET_CONTROLLERS, .. } = ev {
                if self.set.mode == InputMode::Keyboard {
                    reset_before.fill(i);
                } else {
                    reset_before[channel as usize & 15] = i;
                }
            }
            if self.is_pre_control(&ev) {
                self.handle(ev, out);
            }
        }
        let mut chord = [(0u8, 0u8, 0.0f32, None::<i32>); MAX_BATCH];
        let mut k = 0;
        for (i, &ev) in evs.iter().enumerate() {
            if let InputEvent::PitchBend { channel, .. } = ev
                && i < reset_before[channel as usize & 15]
            {
                continue;
            }
            if self.is_pre_control(&ev) || self.is_stroke_event(&ev) {
                continue;
            }
            match ev {
                InputEvent::NoteOn { key, velocity, .. } if velocity > 0.0 && self.strumming() => {
                    self.strum_add(key, velocity);
                    k += 1;
                }
                InputEvent::NoteOn { channel, key, velocity, voice_id }
                    if velocity > 0.0 && self.set.mode != InputMode::Guitar && k < MAX_BATCH =>
                {
                    chord[k] = (channel, key, velocity, voice_id);
                    k += 1;
                }
                _ => {
                    if self.strumming() {
                        if k > 0 {
                            self.strum_notes_played(out);
                        }
                    } else {
                        self.flush_chord(&chord[..k], out);
                    }
                    k = 0;
                    self.handle(ev, out);
                }
            }
        }
        if self.strumming() {
            if k > 0 {
                self.strum_notes_played(out);
            }
        } else {
            self.flush_chord(&chord[..k], out);
        }
        for &ev in evs {
            if self.is_stroke_event(&ev) {
                self.handle(ev, out);
            }
        }
    }

    fn is_pre_control(&self, ev: &InputEvent) -> bool {
        match *ev {
            InputEvent::Cc { .. } => true,
            // In MPE, per-channel pitch bends arrive interleaved with chord notes; apply them
            // first so the notes stay batched as one chord and start with their bend.
            InputEvent::PitchBend { .. } | InputEvent::ChannelPressure { .. }
                if self.set.mode == InputMode::Mpe =>
            {
                true
            }
            InputEvent::NoteOn { key, .. } | InputEvent::NoteOff { key, .. } => {
                self.keyswitch(key).is_some()
            }
            _ => false,
        }
    }

    fn is_stroke_event(&self, ev: &InputEvent) -> bool {
        match *ev {
            InputEvent::NoteOn { key, .. } | InputEvent::NoteOff { key, .. } => {
                self.stroke_key(key).is_some()
            }
            _ => false,
        }
    }

    /// Notes are strummed (keyboard input with the strummer on).
    fn strumming(&self) -> bool {
        self.set.strum.mode != StrumMode::Off && self.set.mode == InputMode::Keyboard
    }

    fn stroke_key(&self, key: u8) -> Option<StrokeKey> {
        if !self.strumming() || !self.set.keyswitches {
            return None;
        }
        let i = key
            .checked_sub(self.set.keyswitch_base)?
            .checked_sub(Articulation::KEYSWITCHES.len() as u8)?;
        (i < STROKE_KEYS).then(|| {
            [StrokeKey::Down, StrokeKey::Up, StrokeKey::Chuck, StrokeKey::Mute][i as usize]
        })
    }

    /// True if `key` is an articulation keyswitch or stroke key with the current settings.
    pub fn is_keyswitch(&self, key: u8) -> bool {
        self.keyswitch(key).is_some() || self.stroke_key(key).is_some()
    }

    fn keyswitch(&self, key: u8) -> Option<Articulation> {
        if !self.set.keyswitches || self.set.mode == InputMode::Guitar {
            return None;
        }
        let i = key.checked_sub(self.set.keyswitch_base)?;
        ((i as usize) < Articulation::KEYSWITCHES.len()).then(|| Articulation::from_index(i))
    }

    pub fn handle(&mut self, ev: InputEvent, out: &mut EventBuf) {
        match ev {
            InputEvent::NoteOn { channel, key, velocity, voice_id } => {
                if let Some(a) = self.keyswitch(key) {
                    if velocity > 0.0 {
                        self.set_articulation(a, out);
                    }
                } else if let Some(k) = self.stroke_key(key) {
                    if velocity > 0.0 {
                        self.stroke_key_pressed(k, velocity, out);
                    }
                } else if self.strumming() {
                    if velocity > 0.0 {
                        self.strum_add(key, velocity);
                        self.strum_notes_played(out);
                    } else {
                        self.strum_remove(key, out);
                    }
                } else if velocity <= 0.0 {
                    self.note_off(channel, key, voice_id, out);
                } else {
                    self.note_on(channel, key, velocity, voice_id, out);
                }
            }
            InputEvent::NoteOff { channel, key, voice_id } => {
                if self.keyswitch(key).is_some() || self.stroke_key(key).is_some() {
                } else if self.strumming() {
                    self.strum_remove(key, out);
                } else {
                    self.note_off(channel, key, voice_id, out)
                }
            }
            InputEvent::Choke { channel, key, voice_id } => {
                if let Some(s) = self.find(channel, key, voice_id) {
                    self.release(s, ReleaseMode::Choke, out);
                }
            }
            InputEvent::PitchBend { channel, value } => self.pitch_bend(channel, value, out),
            InputEvent::Cc { channel, cc, value } => match cc {
                CC_RESET_CONTROLLERS => {
                    // Pedal, palm and vibrato are shared across the instrument.
                    self.set_sustain(false, out);
                    self.palm_cc = 0.;
                    self.vibrato_cc = 0.;
                    self.update_palm(out);
                    self.update_vibrato(out);
                    if self.set.mode == InputMode::Keyboard {
                        // LastNote may have moved on since the previous bend.
                        self.channel_bend.fill(0.);
                        for s in 0..self.n {
                            if self.strings[s].wheel != 0. {
                                self.strings[s].wheel = 0.;
                                if self.strings[s].ringing {
                                    self.emit_bend(s, out);
                                }
                            }
                        }
                    } else {
                        self.pitch_bend(channel, 0., out);
                    }
                }
                CC_SUSTAIN => self.set_sustain(value >= 0.5, out),
                CC_ALL_SOUND_OFF | CC_ALL_NOTES_OFF => self.all_off(out),
                _ => {
                    if cc != 0 && cc == self.set.palm_cc {
                        self.palm_cc = value.clamp(0.0, 1.0);
                        self.update_palm(out);
                    }
                    if cc != 0 && cc == self.set.vibrato_cc {
                        self.vibrato_cc = value.clamp(0.0, 1.0);
                        self.update_vibrato(out);
                    }
                }
            },
            InputEvent::ChannelPressure { .. } => {}
            InputEvent::NoteTuning { channel, key, voice_id, semitones } => {
                if let Some(s) = self.find(channel, key, voice_id) {
                    self.strings[s].tuning = semitones;
                    self.emit_bend(s, out);
                }
            }
            InputEvent::AllNotesOff => self.all_off(out),
        }
    }

    fn set_articulation(&mut self, a: Articulation, out: &mut EventBuf) {
        self.artic = a;
        self.update_palm(out);
    }

    fn update_palm(&mut self, out: &mut EventBuf) {
        let ks = if self.artic == Articulation::PalmMute { self.set.palm_depth } else { 0.0 };
        let amount = ks.max(self.palm_cc).max(self.set.palm.clamp(0.0, 1.0));
        if amount != self.palm_sent {
            self.palm_sent = amount;
            out.push(PerformanceEvent::Damp { string: None, amount });
        }
    }

    fn update_vibrato(&mut self, out: &mut EventBuf) {
        let depth = self.vibrato_cc * self.set.vibrato_depth;
        if depth != self.vibrato_sent {
            self.vibrato_sent = depth;
            out.push(PerformanceEvent::Vibrato { depth });
        }
    }

    fn pitch(&self, key: u8) -> f32 {
        key as f32 + self.octave_offset as f32
    }

    /// Pitch after the out-of-range rule, or `None` if it is dropped.
    fn playable_pitch(&self, key: u8) -> Option<f32> {
        let mut p = self.pitch(key);
        if self.board.playable(p) {
            return Some(p);
        }
        if self.set.out_of_range == OutOfRange::Fold {
            let lowest = (0..self.n).map(|s| self.open[s] + self.capo).fold(f32::MAX, f32::min);
            for _ in 0..10 {
                p += if p < lowest { 12.0 } else { -12.0 };
                if self.board.playable(p) {
                    return Some(p);
                }
            }
        }
        None
    }

    fn board_state(&self) -> BoardState {
        let mut st =
            BoardState { hand: self.hand, hand_lock: self.hand_lock, ..Default::default() };
        for s in 0..self.n {
            let x = &self.strings[s];
            st.occ[s] = if x.held {
                Occupancy::Held
            } else if x.ringing {
                Occupancy::Ringing
            } else {
                Occupancy::Free
            };
            st.fret[s] = x.fret;
        }
        st
    }

    fn track_hand(&mut self, fret: f32) {
        if self.hand_lock.is_some() || fret <= 0.0 {
            return;
        }
        if fret < self.hand {
            self.hand = fret;
        } else if fret > self.hand + 3.0 {
            self.hand = fret - 3.0;
        }
    }

    fn held_count(&self) -> usize {
        (0..self.n).filter(|&s| self.strings[s].held).count()
    }

    /// The string a new note should continue legato, and how.
    fn legato_target(&self, channel: u8, pitch: f32) -> Option<(usize, f32, LegatoKind)> {
        let forced = matches!(self.artic, Articulation::Legato | Articulation::Slide);
        let slide = self.artic == Articulation::Slide;
        if self.set.legato == LegatoMode::Off && !forced {
            return None;
        }
        let from = match self.set.mode {
            InputMode::Guitar => {
                let s = channel.wrapping_sub(self.set.guitar_base_channel) as usize;
                (s < self.n && self.strings[s].held).then_some(s)?
            }
            InputMode::Mpe if !forced => return None,
            _ => {
                let s = self.last_string?;
                let st = &self.strings[s];
                let auto = self.set.legato == LegatoMode::Overlap
                    && st.held
                    && self.held_count() == 1
                    && self.now_ms - self.last_note_ms >= LEGATO_MIN_GAP_MS;
                let keyed = forced && st.ringing;
                if !(auto || keyed) {
                    return None;
                }
                s
            }
        };
        let st = &self.strings[from];
        let to = self.board.fret_for(from, pitch)?;
        let dist = (to - st.fret).abs();
        if dist < 0.01 {
            return None;
        }
        // Hammers and pull-offs stay under the hand (or go to the open string); a note out of reach
        // is placed again around the hand instead of dragging it along one string.
        let fits_run =
            to <= 0.0 || st.span.is_none_or(|(lo, hi)| hi.max(to) - lo.min(to) <= HAND_REACH_FRETS);
        let fits_lock =
            to <= 0.0 || self.hand_lock.is_none_or(|h| to >= h - 1.0 && to <= h + HAND_REACH_FRETS);
        if !slide && !(fits_run && fits_lock) {
            return None;
        }
        let kind = if slide || dist > self.set.legato_max {
            LegatoKind::Slide
        } else if to > st.fret {
            LegatoKind::Hammer
        } else {
            LegatoKind::Pull
        };
        // Wide intervals are re-picked, except slides up to an octave.
        (dist <= self.set.legato_max || (dist <= 12.0 && slide)).then_some((from, to, kind))
    }

    fn note_on(
        &mut self,
        channel: u8,
        key: u8,
        velocity: f32,
        voice_id: Option<i32>,
        out: &mut EventBuf,
    ) {
        if self.artic == Articulation::Harmonic && self.set.mode != InputMode::Guitar {
            let note = Note { channel, key, voice_id };
            match self.harmonic_place(self.pitch(key)) {
                Some((p, node)) => {
                    self.pluck_kind(p, note, velocity, PluckKind::Harmonic { node }, out)
                }
                None => self.out_of_range += 1,
            }
            return;
        }
        let Some(pitch) = self.playable_pitch(key) else {
            self.out_of_range += 1;
            return;
        };
        let note = Note { channel, key, voice_id };
        if !matches!(
            self.artic,
            Articulation::Dead
                | Articulation::Slap
                | Articulation::Pop
                | Articulation::Pinch
                | Articulation::Tap
        ) && let Some((s, fret, kind)) = self.legato_target(channel, pitch)
        {
            self.legato(s, fret, kind, note, velocity, out);
            return;
        }
        let place = match self.set.mode {
            InputMode::Guitar => {
                let s = channel.wrapping_sub(self.set.guitar_base_channel) as usize;
                (s < self.n)
                    .then(|| self.board.fret_for(s, pitch))
                    .flatten()
                    .map(|fret| Placement { string: s, fret })
            }
            InputMode::Keyboard | InputMode::Mpe => {
                let st = self.board_state();
                self.board.solve_note(&st, pitch, None).filter(|p| {
                    self.set.priority == NotePriority::Newest || st.occ[p.string] != Occupancy::Held
                })
            }
        };
        let Some(p) = place else {
            if self.set.mode == InputMode::Guitar {
                self.out_of_range += 1;
            } else {
                self.dropped += 1;
            }
            return;
        };
        self.pluck(p, note, velocity, out);
    }

    /// Simultaneous note-ons: one chord placement.
    fn flush_chord(&mut self, notes: &[(u8, u8, f32, Option<i32>)], out: &mut EventBuf) {
        if self.artic == Articulation::Harmonic {
            // Each harmonic finds its own string and node.
            for &(c, k, v, id) in notes {
                self.note_on(c, k, v, id, out);
            }
            return;
        }
        match notes.len() {
            0 => {}
            1 => {
                let (c, k, v, id) = notes[0];
                self.note_on(c, k, v, id, out);
            }
            _ => {
                let mut pitches = [0.0f32; MAX_CHORD];
                let mut idx = [0usize; MAX_CHORD];
                let mut m = 0;
                for (i, &(_, key, _, _)) in notes.iter().enumerate() {
                    match self.playable_pitch(key) {
                        Some(p) if m < MAX_CHORD => {
                            pitches[m] = p;
                            idx[m] = i;
                            m += 1;
                        }
                        Some(_) => self.dropped += 1,
                        None => self.out_of_range += 1,
                    }
                }
                let st = self.board_state();
                let mut places = [None; MAX_CHORD];
                self.board.solve_chord(&st, &pitches[..m], &mut places);
                let mut lowest_fret = f32::MAX;
                for j in 0..m {
                    let (c, key, vel, id) = notes[idx[j]];
                    match places[j] {
                        Some(p)
                            if self.set.priority == NotePriority::Newest
                                || st.occ[p.string] != Occupancy::Held =>
                        {
                            if p.fret > 0.0 {
                                lowest_fret = lowest_fret.min(p.fret);
                            }
                            self.pluck(p, Note { channel: c, key, voice_id: id }, vel, out);
                        }
                        _ => self.dropped += 1,
                    }
                }
                if lowest_fret < f32::MAX && self.hand_lock.is_none() {
                    self.hand = lowest_fret;
                }
            }
        }
    }

    /// Where to play `pitch` as a harmonic: a natural harmonic on an open string (strongest
    /// first), otherwise fretted an octave below with the touch over the 12th fret above it.
    fn harmonic_place(&self, pitch: f32) -> Option<(Placement, f32)> {
        let st = self.board_state();
        let free = |s: usize| st.occ[s] != Occupancy::Held;
        for &h in HARMONICS.iter() {
            let interval = 12.0 * h.log2();
            let mut best: Option<usize> = None;
            for s in 0..self.n {
                if (pitch - (self.open[s] + self.capo) - interval).abs() < 0.5
                    && best.is_none_or(|b| free(s) && !free(b))
                {
                    best = Some(s);
                }
            }
            if let Some(s) = best {
                // The touch over the fret nearest the nut for this harmonic.
                return Some((Placement { string: s, fret: 0.0 }, 1.0 - 1.0 / h));
            }
        }
        let p = self.board.solve_note(&st, pitch - 12.0, None)?;
        Some((p, 0.5))
    }

    fn pluck(&mut self, p: Placement, note: Note, velocity: f32, out: &mut EventBuf) {
        let ghost = velocity < self.set.ghost_velocity
            && matches!(self.artic, Articulation::Normal | Articulation::PalmMute);
        let kind = match self.artic {
            _ if ghost => PluckKind::Ghost,
            Articulation::Harmonic => PluckKind::Harmonic { node: 0.5 },
            Articulation::Pinch => PluckKind::Pinch,
            Articulation::Tap => PluckKind::Tap,
            Articulation::Pop => PluckKind::Pop,
            // Thumb on the lower half of the strings, popped fingers on the upper half.
            Articulation::Slap if p.string >= self.n / 2 => PluckKind::Slap,
            Articulation::Slap => PluckKind::Pop,
            _ => PluckKind::Pick,
        };
        self.pluck_kind(p, note, velocity, kind, out);
    }

    fn pluck_kind(
        &mut self,
        p: Placement,
        note: Note,
        velocity: f32,
        kind: PluckKind,
        out: &mut EventBuf,
    ) {
        let s = p.string;
        self.clock += 1;
        let dead = self.artic == Articulation::Dead;
        let ghost = kind == PluckKind::Ghost;
        self.strings[s] = StringState {
            note: if dead || ghost { None } else { Some(note) },
            held: !dead && !ghost,
            ringing: !dead && !ghost,
            fret: p.fret,
            age: self.clock,
            span: (p.fret > 0.0).then_some((p.fret, p.fret)),
            ..Default::default()
        };
        self.track_hand(p.fret);
        self.last_string = Some(s);
        self.last_note_ms = self.now_ms;
        out.push(PerformanceEvent::Pluck { string: s as u8, position: p.fret, velocity, kind });
        if dead {
            out.push(PerformanceEvent::Release { string: s as u8, mode: ReleaseMode::Choke });
            return;
        }
        if ghost {
            out.push(PerformanceEvent::Release { string: s as u8, mode: ReleaseMode::Mute });
            return;
        }
        // Per-channel bend that arrived before the note (MPE, guitar mode). An MPE note also
        // takes the master channel's bend, as it would once sounding.
        let initial = match self.set.mode {
            InputMode::Mpe => {
                let own = self.channel_bend[note.channel as usize & 15];
                let master = if note.channel == 0 { 0.0 } else { self.channel_bend[0] };
                (own + master) * self.set.mpe_bend_range
            }
            InputMode::Guitar => {
                self.channel_bend[note.channel as usize & 15] * self.set.bend_range
            }
            _ => 0.0,
        };
        if initial != 0.0 {
            self.strings[s].wheel = initial;
            self.emit_bend_glide(s, 0.0, out);
        }
    }

    fn legato(
        &mut self,
        s: usize,
        fret: f32,
        kind: LegatoKind,
        note: Note,
        velocity: f32,
        out: &mut EventBuf,
    ) {
        let st = &mut self.strings[s];
        st.prev = match st.note {
            Some(n) if st.held => Some((n, st.fret)),
            _ => None,
        };
        st.note = Some(note);
        st.held = true;
        st.ringing = true;
        st.fret = fret;
        st.span = if fret <= 0.0 {
            st.span
        } else if kind == LegatoKind::Slide {
            // The hand moved with the slide.
            Some((fret, fret))
        } else {
            st.span.map_or(Some((fret, fret)), |(lo, hi)| Some((lo.min(fret), hi.max(fret))))
        };
        self.track_hand(fret);
        self.last_string = Some(s);
        self.last_note_ms = self.now_ms;
        out.push(PerformanceEvent::Legato { string: s as u8, position: fret, kind, velocity });
    }

    fn find(&self, channel: u8, key: u8, voice_id: Option<i32>) -> Option<usize> {
        (0..self.n)
            .find(|&s| self.strings[s].note.is_some_and(|n| n.matches(channel, key, voice_id)))
    }

    fn note_off(&mut self, channel: u8, key: u8, voice_id: Option<i32>, out: &mut EventBuf) {
        // A held note underneath a legato note was released: forget it.
        for s in 0..self.n {
            if self.strings[s].prev.is_some_and(|(n, _)| n.matches(channel, key, voice_id)) {
                self.strings[s].prev = None;
                return;
            }
        }
        let Some(s) = self.find(channel, key, voice_id) else { return };
        if let Some((n, fret)) = self.strings[s].prev.take() {
            // Pull off (or slide) back to the note still held underneath.
            let slide = self.artic == Articulation::Slide;
            let st = &mut self.strings[s];
            let kind = if slide || (st.fret - fret).abs() > self.set.legato_max {
                LegatoKind::Slide
            } else if fret < st.fret {
                LegatoKind::Pull
            } else {
                LegatoKind::Hammer
            };
            st.note = Some(n);
            st.fret = fret;
            self.track_hand(fret);
            out.push(PerformanceEvent::Legato {
                string: s as u8,
                position: fret,
                kind,
                velocity: 0.5,
            });
            return;
        }
        self.strings[s].held = false;
        if !self.sustain {
            self.release(s, ReleaseMode::Mute, out);
        } else {
            // Disassociate the released key so re-playing the same pitch on another string
            // or reusing this MPE channel does not target the sustained string.
            self.strings[s].note = None;
        }
    }

    fn release(&mut self, s: usize, mode: ReleaseMode, out: &mut EventBuf) {
        let st = &mut self.strings[s];
        let had_bend = st.wheel != 0.0 || st.tuning != 0.0;
        *st = StringState { age: st.age, fret: st.fret, ..StringState::default() };
        out.push(PerformanceEvent::Release { string: s as u8, mode });
        if had_bend {
            out.push(PerformanceEvent::Bend { string: s as u8, semitones: 0.0, glide_ms: 60.0 });
        }
        if self.last_string == Some(s) {
            self.last_string = None;
        }
    }

    fn set_sustain(&mut self, on: bool, out: &mut EventBuf) {
        if on == self.sustain {
            return;
        }
        self.sustain = on;
        out.push(PerformanceEvent::Sustain(on));
        if !on {
            for s in 0..self.n {
                let st = &self.strings[s];
                if st.ringing && !st.held {
                    self.release(s, ReleaseMode::Mute, out);
                }
            }
        }
    }

    fn all_off(&mut self, out: &mut EventBuf) {
        self.sustain = false;
        self.stroke_ms = f64::NEG_INFINITY;
        self.strum_n = 0;
        self.shape = [None; MAX_STRINGS];
        for s in 0..self.n {
            if self.strings[s].ringing || self.strings[s].held {
                self.release(s, ReleaseMode::Choke, out);
            }
        }
        self.channel_bend = [0.0; 16];
    }

    fn wheel_bends(&self, s: usize) -> bool {
        let st = &self.strings[s];
        st.ringing && (st.fret > 0.0 || self.set.bend_open_strings)
    }

    fn pitch_bend(&mut self, channel: u8, value: f32, out: &mut EventBuf) {
        let ch = channel as usize & 15;
        self.channel_bend[ch] = value.clamp(-1.0, 1.0);
        match self.set.mode {
            InputMode::Keyboard => {
                let bend = self.channel_bend[ch] * self.set.bend_range;
                match self.set.wheel_mode {
                    WheelMode::Off => {}
                    WheelMode::LastNote => {
                        if let Some(s) = self.last_string
                            && self.wheel_bends(s)
                        {
                            self.strings[s].wheel = bend;
                            self.emit_bend(s, out);
                        }
                    }
                    WheelMode::AllNotes => {
                        for s in 0..self.n {
                            if self.wheel_bends(s) {
                                self.strings[s].wheel = bend;
                                self.emit_bend(s, out);
                            }
                        }
                    }
                }
            }
            InputMode::Mpe => {
                // Channel 1 is the MPE master channel: bends every note on top of its own bend.
                for s in 0..self.n {
                    let Some(n) = self.strings[s].note else { continue };
                    if channel == 0 || n.channel == channel {
                        let own = self.channel_bend[n.channel as usize & 15];
                        let master = if n.channel == 0 { 0.0 } else { self.channel_bend[0] };
                        self.strings[s].wheel = (own + master) * self.set.mpe_bend_range;
                        self.emit_bend(s, out);
                    }
                }
            }
            InputMode::Guitar => {
                let s = channel.wrapping_sub(self.set.guitar_base_channel) as usize;
                if s < self.n {
                    self.strings[s].wheel = self.channel_bend[ch] * self.set.bend_range;
                    if self.strings[s].ringing {
                        self.emit_bend(s, out);
                    }
                }
            }
        }
    }

    fn emit_bend(&self, s: usize, out: &mut EventBuf) {
        self.emit_bend_glide(s, BEND_GLIDE_MS, out);
    }

    fn emit_bend_glide(&self, s: usize, glide_ms: f32, out: &mut EventBuf) {
        let st = &self.strings[s];
        out.push(PerformanceEvent::Bend {
            string: s as u8,
            semitones: st.wheel + st.tuning,
            glide_ms,
        });
    }
}

/// The note an audition (a click in the instrument window) plays: key 255 is no MIDI key, so no
/// note-off from the host can end it.
const AUDITION: Note = Note { channel: 0, key: 255, voice_id: None };

impl Performer {
    /// Play `string` at `fret` directly, as clicked in the instrument window: no fingering, the
    /// current articulation. The note sounds until [`Performer::audition_off`].
    pub fn audition(&mut self, string: usize, fret: f32, velocity: f32, out: &mut EventBuf) {
        if string >= self.n {
            return;
        }
        let fret = fret.clamp(0.0, self.board.fret_count());
        self.pluck(Placement { string, fret }, AUDITION, velocity.clamp(0.01, 1.0), out);
    }

    /// Release an audition on `string` (nothing if the string has since played something else).
    pub fn audition_off(&mut self, string: usize, out: &mut EventBuf) {
        if string >= self.n || self.strings[string].note != Some(AUDITION) {
            return;
        }
        self.strings[string].held = false;
        if !self.sustain {
            self.release(string, ReleaseMode::Mute, out);
        } else {
            self.strings[string].note = None;
        }
    }

    /// Keys are held for a strummed chord (the pattern player strums while this is true).
    pub fn strum_held(&self) -> bool {
        self.strum_n > 0
    }

    fn strum_add(&mut self, key: u8, velocity: f32) {
        if let Some(e) = self.strum_keys[..self.strum_n].iter_mut().find(|e| e.0 == key) {
            e.1 = velocity;
        } else if self.strum_n < MAX_HELD {
            self.strum_keys[self.strum_n] = (key, velocity);
            self.strum_n += 1;
        } else {
            self.dropped += 1;
        }
    }

    fn strum_remove(&mut self, key: u8, out: &mut EventBuf) {
        let Some(i) = self.strum_keys[..self.strum_n].iter().position(|e| e.0 == key) else {
            return;
        };
        self.strum_keys[i] = self.strum_keys[self.strum_n - 1];
        self.strum_n -= 1;
        for st in self.strings[..self.n].iter_mut() {
            st.held = self.strum_n > 0 && st.ringing;
        }
        if self.strum_n == 0 {
            if !self.sustain {
                self.mute_strum(out);
            }
            self.shape = [None; MAX_STRINGS];
        } else {
            self.update_shape();
        }
    }

    fn strum_velocity(&self) -> f32 {
        self.strum_keys[..self.strum_n].iter().fold(0.0f32, |m, e| m.max(e.1))
    }

    /// New chord notes arrived (Strum mode strokes now; Pattern mode waits for the next step).
    fn strum_notes_played(&mut self, out: &mut EventBuf) {
        self.update_shape();
        if self.set.strum.mode != StrumMode::Strum {
            return;
        }
        let elapsed = (self.now_ms - self.stroke_ms) as f32;
        if elapsed >= 0.0 && elapsed < self.set.strum.window_ms {
            // Late notes of the same chord join the stroke in progress.
            self.stroke(self.stroke_down, self.strum_velocity(), false, -elapsed, true, out);
            return;
        }
        let down = match self.set.strum.direction {
            StrumDirection::Down => true,
            StrumDirection::Up => false,
            StrumDirection::Alternate => {
                let d = self.next_down;
                self.next_down = !d;
                d
            }
        };
        self.stroke(down, self.strum_velocity(), false, 0.0, false, out);
    }

    fn stroke_key_pressed(&mut self, k: StrokeKey, velocity: f32, out: &mut EventBuf) {
        match k {
            StrokeKey::Down => self.stroke(true, velocity, false, 0.0, false, out),
            StrokeKey::Up => self.stroke(false, velocity, false, 0.0, false, out),
            StrokeKey::Chuck => self.stroke(true, velocity, true, 0.0, false, out),
            StrokeKey::Mute => self.mute_strum(out),
        }
    }

    /// Play one pattern step `delay_ms` from now (called by the pattern player).
    pub fn pattern_step(&mut self, step: Step, delay_ms: f32, out: &mut EventBuf) {
        if self.strum_n == 0 {
            return;
        }
        let vel = self.strum_velocity();
        match step {
            Step::Stroke { down, accent } => {
                let v = if accent { vel } else { vel * SOFT_STROKE };
                self.stroke(down, v, false, delay_ms, false, out);
            }
            Step::Chuck { down } => {
                self.stroke(down, vel * SOFT_STROKE, true, delay_ms, false, out)
            }
            Step::Mute => {
                for s in 0..self.n {
                    if self.strings[s].ringing || self.strings[s].held {
                        self.strings[s].ringing = false;
                        self.strings[s].held = false;
                        out.push_at(
                            delay_ms,
                            PerformanceEvent::Release { string: s as u8, mode: ReleaseMode::Mute },
                        );
                    }
                }
            }
            Step::Rest => {}
        }
    }

    /// The chord's shape from the held keys.
    fn update_shape(&mut self) {
        let mut pitches = [0.0f32; MAX_HELD];
        let mut m = 0;
        for i in 0..self.strum_n {
            if let Some(p) = self.playable_pitch(self.strum_keys[i].0) {
                pitches[m] = p;
                m += 1;
            }
        }
        self.shape = [None; MAX_STRINGS];
        self.shape_muted = [false; MAX_STRINGS];
        if m == 0 {
            return;
        }
        if self.set.strum.voicing == VoicingMode::Guitar {
            let bass = pitches[..m].iter().fold(f32::MAX, |a, &b| a.min(b));
            let pcs = chords::pitch_classes(&pitches[..m]);
            if let Some(chord) = chords::detect(pcs, (bass.round() as i32).rem_euclid(12) as u8) {
                let hand = self.hand_lock.unwrap_or(self.hand);
                let region = if hand <= 4.0 {
                    0
                } else if hand <= 9.0 {
                    1
                } else {
                    REGIONS - 1
                };
                if let Some(v) = self.voicings.voicing(chord, region) {
                    let (mut lo, mut hi) = (usize::MAX, 0);
                    for s in 0..self.n {
                        if let Some(f) = v[s] {
                            self.shape[s] = Some(f as f32);
                            lo = lo.min(s);
                            hi = hi.max(s);
                        }
                    }
                    // Strings inside the chord, and one below its bass, are struck muted.
                    for s in lo..=(hi + 1).min(self.n.saturating_sub(1)) {
                        if self.shape[s].is_none() {
                            self.shape[s] = Some(0.0);
                            self.shape_muted[s] = true;
                        }
                    }
                    return;
                }
            }
        }
        // As played: the chord solver places every note (all strings count as free).
        let st = BoardState { hand: self.hand, hand_lock: self.hand_lock, ..Default::default() };
        let mut places = [None; MAX_CHORD];
        let m = m.min(MAX_CHORD);
        self.board.solve_chord(&st, &pitches[..m], &mut places);
        for p in places[..m].iter().flatten() {
            self.shape[p.string] = Some(p.fret);
        }
    }

    /// Strum the current shape. `delay_ms` shifts the whole stroke (negative = it started that
    /// long ago); `join` only adds strings that are not yet sounding the right fret.
    fn stroke(
        &mut self,
        down: bool,
        velocity: f32,
        chuck: bool,
        delay_ms: f32,
        join: bool,
        out: &mut EventBuf,
    ) {
        let n = self.n;
        // Strings in stroke order: down = lowest pitch (highest index) first.
        let mut order = [0usize; MAX_STRINGS];
        let mut m = 0;
        for i in 0..n {
            let s = if down { n - 1 - i } else { i };
            let part = self.shape[s].is_some() || (chuck && self.strum_n == 0);
            if part {
                order[m] = s;
                m += 1;
            }
        }
        if chuck && m == 0 {
            // No chord held: the fretting hand mutes every string.
            for i in 0..n {
                order[i] = if down { n - 1 - i } else { i };
            }
            m = n;
        }
        if !down {
            m = m.min(self.set.strum.up_strings.max(1) as usize);
        }
        if m == 0 {
            return;
        }
        let set = self.set.strum;
        if !join {
            // Strings left over from the previous chord stop as the stroke begins.
            for s in 0..n {
                if self.strings[s].ringing && self.shape[s].is_none() {
                    self.strings[s].ringing = false;
                    self.strings[s].held = false;
                    out.push_at(
                        delay_ms.max(0.0),
                        PerformanceEvent::Release { string: s as u8, mode: ReleaseMode::Mute },
                    );
                }
            }
            self.stroke_ms = self.now_ms + delay_ms as f64;
            self.stroke_down = down;
        }
        self.clock += 1;
        for (k, &s) in order[..m].iter().enumerate() {
            let fret = self.shape[s].unwrap_or(0.0);
            let muted = chuck || self.shape_muted[s] || self.shape[s].is_none();
            let st = &self.strings[s];
            if join && st.ringing && st.fret == fret && !muted {
                continue;
            }
            let t = delay_ms + set.offset_ms(k, m);
            let v = (velocity * set.gain(k, m)).clamp(0.01, 1.0);
            let kind = if muted { PluckKind::Muted } else { PluckKind::Pick };
            self.strings[s] = StringState {
                note: None,
                held: !muted && self.strum_n > 0,
                ringing: !muted,
                fret,
                age: self.clock,
                ..Default::default()
            };
            out.push_at(
                t.max(0.0),
                PerformanceEvent::Pluck { string: s as u8, position: fret, velocity: v, kind },
            );
        }
        self.last_note_ms = self.now_ms;
    }

    /// Stop every strummed string.
    fn mute_strum(&mut self, out: &mut EventBuf) {
        for s in 0..self.n {
            let st = &mut self.strings[s];
            if st.ringing && st.note.is_none() {
                st.ringing = false;
                st.held = false;
                out.push(PerformanceEvent::Release { string: s as u8, mode: ReleaseMode::Mute });
            }
        }
    }
}

/// Slide duration for a distance in frets.
pub fn slide_ms(frets: f32) -> f32 {
    (frets.abs() * SLIDE_MS_PER_FRET).clamp(SLIDE_MS_MIN, SLIDE_MS_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst() -> InstrumentDef {
        wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap().def
    }

    fn plucks(out: &EventBuf) -> Vec<(u8, f32)> {
        out.as_slice()
            .iter()
            .filter_map(|e| match *e {
                PerformanceEvent::Pluck { string, position, .. } => Some((string, position)),
                _ => None,
            })
            .collect()
    }

    fn legatos(out: &EventBuf) -> Vec<(u8, f32, LegatoKind)> {
        out.as_slice()
            .iter()
            .filter_map(|e| match *e {
                PerformanceEvent::Legato { string, position, kind, .. } => {
                    Some((string, position, kind))
                }
                _ => None,
            })
            .collect()
    }

    fn on_ev(ch: u8, key: u8) -> InputEvent {
        InputEvent::NoteOn { channel: ch, key, velocity: 0.8, voice_id: None }
    }

    fn off_ev(ch: u8, key: u8) -> InputEvent {
        InputEvent::NoteOff { channel: ch, key, voice_id: None }
    }

    fn on(p: &mut Performer, ch: u8, key: u8, out: &mut EventBuf) {
        p.handle(on_ev(ch, key), out);
        p.tick(100.0);
    }

    fn off(p: &mut Performer, ch: u8, key: u8, out: &mut EventBuf) {
        p.handle(off_ev(ch, key), out);
    }

    #[test]
    fn separate_notes_are_picked_on_sensible_strings() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 40, &mut out); // E2: only the low E string
        off(&mut p, 0, 40, &mut out);
        on(&mut p, 0, 45, &mut out); // A2: open A string
        off(&mut p, 0, 45, &mut out);
        assert_eq!(plucks(&out), vec![(5, 0.0), (4, 0.0)]);
    }

    #[test]
    fn simultaneous_notes_are_fingered_as_a_chord() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        // C major, sent in a scrambled order at the same instant.
        let evs = [on_ev(0, 64), on_ev(0, 48), on_ev(0, 55), on_ev(0, 60), on_ev(0, 52)];
        p.handle_batch(&evs, &mut out);
        let mut got = plucks(&out);
        got.sort_by_key(|x| x.0);
        assert_eq!(got, vec![(0, 0.0), (1, 1.0), (2, 0.0), (3, 2.0), (4, 3.0)]);
    }

    #[test]
    fn keyswitch_in_the_same_batch_applies_to_its_notes() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        // Host sends the note before the keyswitch at the same sample.
        p.handle_batch(&[on_ev(0, 52), on_ev(0, 25)], &mut out);
        assert_eq!(p.articulation(), Articulation::PalmMute);
        let ev = out.as_slice();
        let damp = ev.iter().position(|e| matches!(e, PerformanceEvent::Damp { .. }));
        let pluck = ev.iter().position(|e| matches!(e, PerformanceEvent::Pluck { .. }));
        assert!(damp.unwrap() < pluck.unwrap());
        // Keyswitch keys never sound.
        assert_eq!(plucks(&out).len(), 1);
    }

    #[test]
    fn overlapping_notes_become_hammer_and_pull_back() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 57, &mut out); // A3
        on(&mut p, 0, 59, &mut out); // B3 while A3 held: hammer
        off(&mut p, 0, 59, &mut out); // release B3: pull back to A3
        off(&mut p, 0, 57, &mut out);
        assert_eq!(plucks(&out).len(), 1);
        let l = legatos(&out);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].2, LegatoKind::Hammer);
        assert_eq!(l[1].2, LegatoKind::Pull);
        assert_eq!(l[0].0, l[1].0);
        assert!(matches!(out.as_slice().last(), Some(PerformanceEvent::Release { .. })));
    }

    #[test]
    fn fast_rolled_chord_is_not_legato() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        p.handle(on_ev(0, 48), &mut out);
        p.tick(10.0);
        p.handle(on_ev(0, 52), &mut out);
        assert!(legatos(&out).is_empty());
        assert_eq!(plucks(&out).len(), 2);
    }

    #[test]
    fn slide_keyswitch_turns_legato_into_slides() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 27, &mut out); // slide keyswitch (base 24 + 3)
        on(&mut p, 0, 57, &mut out);
        off(&mut p, 0, 57, &mut out); // released and muted: the next note is picked
        on(&mut p, 0, 62, &mut out);
        assert_eq!(legatos(&out).len(), 0);
        on(&mut p, 0, 64, &mut out); // held 62 -> 64: slide
        let kinds: Vec<_> = legatos(&out).iter().map(|l| l.2).collect();
        assert_eq!(kinds, vec![LegatoKind::Slide]);
    }

    #[test]
    fn dead_notes_choke_at_once() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 28, &mut out); // dead keyswitch
        on(&mut p, 0, 52, &mut out);
        assert!(matches!(
            out.as_slice().last(),
            Some(PerformanceEvent::Release { mode: ReleaseMode::Choke, .. })
        ));
        assert!((0..6).all(|s| p.sounding(s).is_none()));
    }

    #[test]
    fn palm_mute_from_keyswitch_and_cc() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        p.handle(InputEvent::Cc { channel: 0, cc: 4, value: 0.3 }, &mut out);
        assert!((p.palm() - 0.3).abs() < 1e-6);
        on(&mut p, 0, 25, &mut out);
        assert!((p.palm() - 0.6).abs() < 1e-6);
        on(&mut p, 0, 24, &mut out);
        assert!((p.palm() - 0.3).abs() < 1e-6);
    }

    #[test]
    fn out_of_range_is_ignored_or_folded() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 35, &mut out);
        on(&mut p, 0, 100, &mut out);
        assert!(plucks(&out).is_empty());
        assert_eq!(p.out_of_range, 2);
        let set = PerformerSettings {
            out_of_range: OutOfRange::Fold,
            legato: LegatoMode::Off,
            ..Default::default()
        };
        let mut p = Performer::new(&inst(), set);
        on(&mut p, 0, 35, &mut out); // B1 -> B2
        on(&mut p, 0, 100, &mut out); // E7 -> folded down onto the neck
        assert_eq!(plucks(&out).len(), 2);
    }

    #[test]
    fn priority_oldest_drops_new_notes_when_strings_are_held() {
        let set = PerformerSettings {
            priority: NotePriority::Oldest,
            legato: LegatoMode::Off,
            ..Default::default()
        };
        let mut p = Performer::new(&inst(), set);
        let mut out = EventBuf::default();
        on(&mut p, 0, 40, &mut out); // low E open; E2 has no other string
        on(&mut p, 0, 41, &mut out); // F2: only the low E string -> dropped
        assert_eq!(plucks(&out).len(), 1);
        assert_eq!(p.dropped, 1);
    }

    #[test]
    fn note_off_releases_unless_sustained() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 52, &mut out);
        off(&mut p, 0, 52, &mut out);
        assert!(matches!(out.as_slice().last(), Some(PerformanceEvent::Release { .. })));
        out.clear();
        p.handle(InputEvent::Cc { channel: 0, cc: 64, value: 1.0 }, &mut out);
        on(&mut p, 0, 52, &mut out);
        off(&mut p, 0, 52, &mut out);
        assert!(!out.as_slice().iter().any(|e| matches!(e, PerformanceEvent::Release { .. })));
        p.handle(InputEvent::Cc { channel: 0, cc: 64, value: 0.0 }, &mut out);
        assert!(matches!(out.as_slice().last(), Some(PerformanceEvent::Release { .. })));
    }

    #[test]
    fn reset_controllers_lifts_pedal_but_keeps_held_notes_and_panel_palm() {
        let set = PerformerSettings { palm: 0.2, palm_cc: 4, vibrato_cc: 1, ..Default::default() };
        let mut p = Performer::new(&inst(), set);
        let mut out = EventBuf::default();
        for cc in [1, 4, 64] {
            p.handle(InputEvent::Cc { channel: 0, cc, value: 1. }, &mut out);
        }
        on(&mut p, 0, 52, &mut out);
        off(&mut p, 0, 52, &mut out);
        on(&mut p, 0, 69, &mut out);
        out.clear();
        p.handle(InputEvent::Cc { channel: 0, cc: 121, value: 0. }, &mut out);
        assert!(!p.sustain);
        assert_eq!(p.palm_sent, 0.2);
        assert_eq!(p.vibrato_sent, 0.);
        assert!(p.find(0, 69, None).is_some());
        assert!(out.as_slice().iter().any(|e| matches!(e, PerformanceEvent::Release { .. })));
    }

    #[test]
    fn simultaneous_wheel_and_reset_respect_order_and_channel() {
        for mode in [InputMode::Keyboard, InputMode::Guitar, InputMode::Mpe] {
            let mut p = Performer::new(&inst(), PerformerSettings { mode, ..Default::default() });
            let mut out = EventBuf::default();
            let bend = InputEvent::PitchBend { channel: 3, value: 0.5 };
            let other = InputEvent::PitchBend { channel: 4, value: 0.25 };
            let reset = InputEvent::Cc { channel: 3, cc: 121, value: 0. };
            p.handle_batch(&[bend, other, reset], &mut out);
            assert_eq!(p.channel_bend[3], 0.);
            assert_eq!(p.channel_bend[4], if mode == InputMode::Keyboard { 0. } else { 0.25 });
            p.handle_batch(&[reset, bend], &mut out);
            assert_eq!(p.channel_bend[3], 0.5);
        }
    }

    #[test]
    fn reset_member_bend_keeps_mpe_master_and_note_tuning() {
        let set = PerformerSettings { mode: InputMode::Mpe, ..Default::default() };
        let mut p = Performer::new(&inst(), set);
        let mut out = EventBuf::default();
        on(&mut p, 3, 57, &mut out);
        for channel in [0, 3] {
            p.handle(InputEvent::PitchBend { channel, value: 0.125 }, &mut out);
        }
        p.handle(
            InputEvent::NoteTuning { channel: 3, key: 57, voice_id: None, semitones: 0.5 },
            &mut out,
        );
        out.clear();
        p.handle(InputEvent::Cc { channel: 3, cc: 121, value: 0. }, &mut out);
        assert!(
            out.as_slice()
                .iter()
                .any(|e| matches!(e, PerformanceEvent::Bend { semitones: 6.5, .. }))
        );
    }

    #[test]
    fn guitar_mode_uses_channel_as_string() {
        let set = PerformerSettings { mode: InputMode::Guitar, ..Default::default() };
        let mut p = Performer::new(&inst(), set);
        let mut out = EventBuf::default();
        on(&mut p, 5, 45, &mut out); // channel 6 = low E string, A2 = fret 5
        on(&mut p, 0, 64, &mut out); // channel 1 = high E open
        on(&mut p, 0, 60, &mut out); // below the open string: ignored
        assert_eq!(plucks(&out), vec![(5, 5.0), (0, 0.0)]);
        // A new note on a held string is a hammer-on (string-based legato).
        on(&mut p, 5, 47, &mut out);
        assert_eq!(legatos(&out), vec![(5, 7.0, LegatoKind::Hammer)]);
    }

    #[test]
    fn mpe_note_starts_with_its_channel_and_the_master_bend() {
        let set = PerformerSettings { mode: InputMode::Mpe, ..Default::default() };
        let mut p = Performer::new(&inst(), set);
        let mut out = EventBuf::default();
        p.handle(InputEvent::PitchBend { channel: 0, value: 0.25 }, &mut out);
        p.handle(InputEvent::PitchBend { channel: 3, value: 0.25 }, &mut out);
        out.clear();
        on(&mut p, 3, 57, &mut out);
        let bend = out.as_slice().iter().find_map(|e| match *e {
            PerformanceEvent::Bend { semitones, .. } => Some(semitones),
            _ => None,
        });
        // (0.25 + 0.25) of the 48-semitone MPE range.
        assert!(bend.is_some_and(|b| (b - 24.0).abs() < 1e-4), "{bend:?}");
    }

    #[test]
    fn mpe_bend_follows_its_channel() {
        let set = PerformerSettings { mode: InputMode::Mpe, ..Default::default() };
        let mut p = Performer::new(&inst(), set);
        let mut out = EventBuf::default();
        on(&mut p, 1, 57, &mut out);
        on(&mut p, 2, 64, &mut out);
        out.clear();
        p.handle(InputEvent::PitchBend { channel: 2, value: 0.5 }, &mut out);
        assert_eq!(out.len(), 1);
        match out.as_slice()[0] {
            PerformanceEvent::Bend { semitones, .. } => assert!((semitones - 24.0).abs() < 1e-4),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn wheel_modes() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 40, &mut out);
        out.clear();
        p.handle(InputEvent::PitchBend { channel: 0, value: 1.0 }, &mut out);
        assert!(out.is_empty(), "open strings are not bent by default");
        let set = PerformerSettings {
            wheel_mode: WheelMode::AllNotes,
            legato: LegatoMode::Off,
            ..Default::default()
        };
        let mut p = Performer::new(&inst(), set);
        p.handle_batch(&[on_ev(0, 45), on_ev(0, 52), on_ev(0, 57)], &mut out);
        out.clear();
        p.handle(InputEvent::PitchBend { channel: 0, value: 0.5 }, &mut out);
        let fretted = (0..6).filter(|&s| p.sounding(s).is_some_and(|f| f > 0.0)).count();
        assert!(fretted > 0);
        assert_eq!(out.len(), fretted);
    }

    /// A Bm(add9) arpeggio as written in a DAW: each note overlaps the next a little, so auto
    /// legato joins them. Returns every placed note: (string, fret, legato?).
    fn overlapping_arpeggio(p: &mut Performer) -> Vec<(u8, f32, bool)> {
        let mut out = EventBuf::default();
        let mut evs: Vec<(f64, bool, u8)> = vec![];
        for (k, &n) in [59u8, 66, 71, 73, 74, 73, 71, 66, 59, 66, 71, 73].iter().enumerate() {
            let t = k as f64 * 180.0;
            evs.push((t, true, n));
            evs.push((t + 195.0, false, n));
        }
        evs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let (mut now, mut placed) = (0.0, vec![]);
        for (t, is_on, n) in evs {
            p.tick(t - now);
            now = t;
            out.clear();
            if is_on {
                p.handle(on_ev(0, n), &mut out);
            } else {
                p.handle(off_ev(0, n), &mut out);
            }
            for e in out.as_slice() {
                match *e {
                    PerformanceEvent::Pluck { string, position, .. } => {
                        placed.push((string, position, false))
                    }
                    PerformanceEvent::Legato { string, position, .. } => {
                        placed.push((string, position, true))
                    }
                    _ => {}
                }
            }
        }
        placed
    }

    #[test]
    fn legato_never_drags_the_hand_along_one_string() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let placed = overlapping_arpeggio(&mut p);
        // Each run of hammers and pull-offs on one string stays within one hand position.
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for &(_, fret, legato) in &placed {
            if !legato {
                (lo, hi) = (fret, fret);
                continue;
            }
            if fret > 0.0 {
                lo = lo.min(fret);
                hi = hi.max(fret);
            }
            assert!(hi - lo <= 4.0, "{placed:?}");
        }
    }

    #[test]
    fn a_held_hand_position_keeps_legato_lines_in_it() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        p.set_hand_lock(Some(7.0));
        let placed = overlapping_arpeggio(&mut p);
        for &(s, fret, _) in &placed {
            assert!(
                fret == 0.0 || (6.0..=11.0).contains(&fret),
                "string {s} fret {fret}: {placed:?}"
            );
        }
    }

    #[test]
    fn hand_lock_moves_notes_up_the_neck() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        p.set_hand_lock(Some(12.0));
        on(&mut p, 0, 64, &mut out);
        assert!(plucks(&out)[0].1 >= 9.0, "{:?}", plucks(&out));
    }

    #[test]
    fn sustain_replay_never_hangs_and_capo_shifts_frets() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        // Sustain ON, press+release C4, replay C4 (lands on a different string), release C4, sustain OFF.
        p.handle(InputEvent::Cc { channel: 0, cc: 64, value: 1.0 }, &mut out);
        on(&mut p, 0, 60, &mut out);
        off(&mut p, 0, 60, &mut out);
        on(&mut p, 0, 60, &mut out);
        off(&mut p, 0, 60, &mut out);
        p.handle(InputEvent::Cc { channel: 0, cc: 64, value: 0.0 }, &mut out);
        assert!((0..6).all(|s| p.sounding(s).is_none()), "note hung after sustain release");

        // Capo 2: playing F#2 (MIDI 42) is open string 5 (E2 = 40 + capo 2 -> fret 0).
        p.set_capo(2.0);
        out.clear();
        on(&mut p, 0, 42, &mut out);
        assert_eq!(plucks(&out), vec![(5, 0.0)]);
    }

    #[test]
    fn stroke_key_with_chord_in_same_batch_strums_new_chord() {
        let mut set = PerformerSettings::default();
        set.strum.mode = crate::strum::StrumMode::Pattern;
        let mut p = Performer::new(&inst(), set);
        let mut out = EventBuf::default();
        // Send E minor chord + Down stroke key (base 24 + 10 = 34) in the same batch.
        p.handle_batch(
            &[
                InputEvent::NoteOn { channel: 0, key: 34, velocity: 0.8, voice_id: None },
                InputEvent::NoteOn { channel: 0, key: 52, velocity: 0.8, voice_id: None },
                InputEvent::NoteOn { channel: 0, key: 55, velocity: 0.8, voice_id: None },
                InputEvent::NoteOn { channel: 0, key: 59, velocity: 0.8, voice_id: None },
            ],
            &mut out,
        );
        assert!(!plucks(&out).is_empty(), "stroke key should strum the chord in the same batch");
    }
}
