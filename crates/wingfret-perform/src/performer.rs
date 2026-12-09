//! Turns input events into performance events.
//!
//! M1 uses a simple string choice for keyboard and MPE input: the free string that can play the
//! note closest to the nut, stealing the oldest note when all candidates are busy. The fingering
//! solver replaces this in M2.

use crate::event::{EventBuf, InputEvent, InputMode, PerformanceEvent, ReleaseMode};
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};

/// MIDI CC numbers used here.
const CC_SUSTAIN: u8 = 64;
const CC_ALL_SOUND_OFF: u8 = 120;
const CC_ALL_NOTES_OFF: u8 = 123;
/// Smoothing for bends that arrive as MIDI steps.
const BEND_GLIDE_MS: f32 = 4.0;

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
    /// Let the pitch wheel bend open strings (keyboard mode).
    pub bend_open_strings: bool,
}

impl Default for PerformerSettings {
    fn default() -> Self {
        Self {
            mode: InputMode::Keyboard,
            bend_range: 2.0,
            mpe_bend_range: 48.0,
            guitar_base_channel: 0,
            bend_open_strings: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Note {
    channel: u8,
    key: u8,
    voice_id: Option<i32>,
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
}

/// Input handling state for one plugin instance.
#[derive(Debug, Clone)]
pub struct Performer {
    set: PerformerSettings,
    n: usize,
    open: [f32; MAX_STRINGS],
    fret_count: f32,
    octave_offset: i32,
    strings: [StringState; MAX_STRINGS],
    sustain: bool,
    last_string: Option<usize>,
    channel_bend: [f32; 16],
    clock: u64,
    /// Notes ignored because no string can play them.
    pub out_of_range: u32,
}

impl Performer {
    pub fn new(inst: &InstrumentDef, set: PerformerSettings) -> Self {
        let mut p = Self {
            set,
            n: 0,
            open: [0.0; MAX_STRINGS],
            fret_count: 24.0,
            octave_offset: 0,
            strings: [StringState::default(); MAX_STRINGS],
            sustain: false,
            last_string: None,
            channel_bend: [0.0; 16],
            clock: 0,
            out_of_range: 0,
        };
        p.set_instrument(inst);
        p
    }

    /// Load string data (real-time safe; clears all notes).
    pub fn set_instrument(&mut self, inst: &InstrumentDef) {
        self.n = inst.strings.len().min(MAX_STRINGS);
        for (s, d) in inst.strings.iter().take(self.n).enumerate() {
            self.open[s] = d.note;
        }
        // A fretless board still has a usable range, roughly 24 positions.
        self.fret_count = if inst.fret_count == 0 { 24.0 } else { inst.fret_count as f32 };
        self.octave_offset = inst.midi.octave_offset;
        self.strings = [StringState::default(); MAX_STRINGS];
        self.sustain = false;
        self.last_string = None;
    }

    pub fn set_settings(&mut self, set: PerformerSettings) {
        self.set = set;
    }

    pub fn settings(&self) -> &PerformerSettings {
        &self.set
    }

    /// Fret currently held on each string (`None` if the string is silent).
    pub fn sounding(&self, s: usize) -> Option<f32> {
        let st = &self.strings[s];
        st.ringing.then_some(st.fret)
    }

    pub fn handle(&mut self, ev: InputEvent, out: &mut EventBuf) {
        match ev {
            InputEvent::NoteOn { channel, key, velocity, voice_id } => {
                if velocity <= 0.0 {
                    self.note_off(channel, key, voice_id, out);
                } else {
                    self.note_on(channel, key, velocity, voice_id, out);
                }
            }
            InputEvent::NoteOff { channel, key, voice_id } => {
                self.note_off(channel, key, voice_id, out)
            }
            InputEvent::Choke { channel, key, voice_id } => {
                if let Some(s) = self.find(channel, key, voice_id) {
                    self.release(s, ReleaseMode::Choke, out);
                }
            }
            InputEvent::PitchBend { channel, value } => self.pitch_bend(channel, value, out),
            InputEvent::Cc { channel: _, cc, value } => match cc {
                CC_SUSTAIN => self.set_sustain(value >= 0.5, out),
                CC_ALL_SOUND_OFF | CC_ALL_NOTES_OFF => self.all_off(out),
                _ => {}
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

    fn pitch(&self, key: u8) -> f32 {
        key as f32 + self.octave_offset as f32
    }

    fn note_on(
        &mut self,
        channel: u8,
        key: u8,
        velocity: f32,
        voice_id: Option<i32>,
        out: &mut EventBuf,
    ) {
        let pitch = self.pitch(key);
        let choice = match self.set.mode {
            InputMode::Guitar => {
                let s = channel.wrapping_sub(self.set.guitar_base_channel) as usize;
                if s >= self.n {
                    None
                } else {
                    let fret = pitch - self.open[s];
                    (fret >= -0.01 && fret <= self.fret_count + 0.01).then_some((s, fret.max(0.0)))
                }
            }
            InputMode::Keyboard | InputMode::Mpe => self.choose_string(pitch),
        };
        let Some((s, fret)) = choice else {
            self.out_of_range += 1;
            return;
        };
        self.clock += 1;
        let st = &mut self.strings[s];
        *st = StringState {
            note: Some(Note { channel, key, voice_id }),
            held: true,
            ringing: true,
            fret,
            age: self.clock,
            wheel: 0.0,
            tuning: 0.0,
        };
        self.last_string = Some(s);
        out.push(PerformanceEvent::Pluck { string: s as u8, position: fret, velocity });
        // Per-channel bend that arrived before the note (MPE, guitar mode).
        let initial = match self.set.mode {
            InputMode::Mpe if channel != 0 => {
                self.channel_bend[channel as usize & 15] * self.set.mpe_bend_range
            }
            InputMode::Guitar => self.channel_bend[channel as usize & 15] * self.set.bend_range,
            _ => 0.0,
        };
        if initial != 0.0 {
            self.strings[s].wheel = initial;
            self.emit_bend_glide(s, 0.0, out);
        }
    }

    /// Lowest-fret free string that can play `pitch`; otherwise steal the oldest candidate.
    fn choose_string(&self, pitch: f32) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32, (u8, f32))> = None;
        for s in 0..self.n {
            let fret = pitch - self.open[s];
            if fret < -0.01 || fret > self.fret_count + 0.01 {
                continue;
            }
            let st = &self.strings[s];
            // Rank: free strings first, then ringing-but-released, then held; within a class,
            // free strings by lowest fret and busy strings by oldest note.
            let rank = if !st.ringing {
                (0, fret)
            } else if !st.held {
                (1, st.age as f32)
            } else {
                (2, st.age as f32)
            };
            if best.is_none_or(|b| rank.0 < b.2.0 || (rank.0 == b.2.0 && rank.1 < b.2.1)) {
                best = Some((s, fret.max(0.0), rank));
            }
        }
        best.map(|(s, f, _)| (s, f))
    }

    fn find(&self, channel: u8, key: u8, voice_id: Option<i32>) -> Option<usize> {
        (0..self.n).find(|&s| {
            self.strings[s].note.is_some_and(|n| match (voice_id, n.voice_id) {
                (Some(a), Some(b)) => a == b,
                _ => n.channel == channel && n.key == key,
            })
        })
    }

    fn note_off(&mut self, channel: u8, key: u8, voice_id: Option<i32>, out: &mut EventBuf) {
        let Some(s) = self.find(channel, key, voice_id) else { return };
        let st = &mut self.strings[s];
        st.held = false;
        if !self.sustain {
            self.release(s, ReleaseMode::Mute, out);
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
        for s in 0..self.n {
            if self.strings[s].ringing {
                self.release(s, ReleaseMode::Choke, out);
            }
        }
        self.channel_bend = [0.0; 16];
    }

    fn pitch_bend(&mut self, channel: u8, value: f32, out: &mut EventBuf) {
        let ch = channel as usize & 15;
        self.channel_bend[ch] = value.clamp(-1.0, 1.0);
        match self.set.mode {
            InputMode::Keyboard => {
                if let Some(s) = self.last_string {
                    let st = &mut self.strings[s];
                    if st.fret > 0.0 || self.set.bend_open_strings {
                        st.wheel = self.channel_bend[ch] * self.set.bend_range;
                        self.emit_bend(s, out);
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

    fn on(p: &mut Performer, ch: u8, key: u8, out: &mut EventBuf) {
        p.handle(InputEvent::NoteOn { channel: ch, key, velocity: 0.8, voice_id: None }, out);
    }

    #[test]
    fn keyboard_picks_lowest_fret_free_string() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 40, &mut out); // E2: only the low E string
        on(&mut p, 0, 45, &mut out); // A2: open A string
        on(&mut p, 0, 45, &mut out); // A2 again: A string busy, low E fret 5
        assert_eq!(plucks(&out), vec![(5, 0.0), (4, 0.0), (5, 5.0)]);
    }

    #[test]
    fn out_of_range_is_ignored() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 30, &mut out);
        on(&mut p, 0, 100, &mut out);
        assert!(out.is_empty());
        assert_eq!(p.out_of_range, 2);
    }

    #[test]
    fn note_off_releases_unless_sustained() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 52, &mut out);
        p.handle(InputEvent::NoteOff { channel: 0, key: 52, voice_id: None }, &mut out);
        assert!(matches!(out.as_slice().last(), Some(PerformanceEvent::Release { .. })));
        out.clear();
        p.handle(InputEvent::Cc { channel: 0, cc: 64, value: 1.0 }, &mut out);
        on(&mut p, 0, 52, &mut out);
        p.handle(InputEvent::NoteOff { channel: 0, key: 52, voice_id: None }, &mut out);
        assert!(!out.as_slice().iter().any(|e| matches!(e, PerformanceEvent::Release { .. })));
        p.handle(InputEvent::Cc { channel: 0, cc: 64, value: 0.0 }, &mut out);
        assert!(matches!(out.as_slice().last(), Some(PerformanceEvent::Release { .. })));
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
            PerformanceEvent::Bend { string, semitones, .. } => {
                assert_eq!(string, 0);
                assert!((semitones - 24.0).abs() < 1e-4);
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn keyboard_wheel_does_not_bend_open_strings_by_default() {
        let mut p = Performer::new(&inst(), PerformerSettings::default());
        let mut out = EventBuf::default();
        on(&mut p, 0, 40, &mut out);
        out.clear();
        p.handle(InputEvent::PitchBend { channel: 0, value: 1.0 }, &mut out);
        assert!(out.is_empty());
        on(&mut p, 0, 42, &mut out);
        out.clear();
        p.handle(InputEvent::PitchBend { channel: 0, value: 1.0 }, &mut out);
        assert_eq!(out.len(), 1);
    }
}
