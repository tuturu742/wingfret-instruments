//! The complete instrument without any plugin framework: performer, string bank, pickups and
//! output stage. The plugin shell and the offline tools both drive this.
//!
//! Construction allocates; everything else is real-time safe.

use crate::event::{EventBuf, InputEvent, LegatoKind, PerformanceEvent, PluckKind, ReleaseMode};
use crate::performer::{FingeringView, Performer, PerformerSettings, slide_ms};
use crate::scheduler::{Flush, SCHEDULER_CAPACITY, Scheduler, TimedQueue};
use crate::strum::{PATTERNS, StepClock, StrumMode};
use wingfret_core::noise::hash;
use wingfret_core::output::{OutputSettings, OutputStage};
use wingfret_core::pickup::{PICKUP_BLOCK, PickupSettings, PickupStage, Selector};
use wingfret_core::piezo::Piezo;
use wingfret_core::{
    BankKind, BankOutput, Banks, Capacity, Damping, Excitation, ExcitationKind, Glide, NoiseBurst,
    Stop, StringBank, Taps, Termination,
};
use wingfret_instrument::{InstrumentDef, MAX_PICKUPS, MAX_STRINGS};

/// Glide used when a per-string detune setting changes.
const DETUNE_GLIDE_MS: f32 = 20.0;
/// Hammer-on strength relative to the note velocity.
const HAMMER_LEVEL: f32 = 0.15;
/// How long a hammer-on or pull-off takes to move the stop. The string closes on the fret fast,
/// but not at once: an instant change moves the waveguide's read point by many samples in one
/// step, a click (loudest through the piezo).
const LEGATO_STOP_MS: f32 = 1.5;
/// Events handled per batch (events due at the same sample).
const BATCH: usize = 64;
/// Fade of the previous note when a sounding string is picked again.
const RETAKE_FADE_MS: f32 = 8.0;
/// Tapped note strength relative to the note velocity.
const TAP_LEVEL: f32 = 0.22;
/// How long the finger stays on a natural or artificial harmonic node.
const HARMONIC_TOUCH_MS: f32 = 70.0;
/// How long the thumb grazes the string in a pinch harmonic, and where (past the pick).
const PINCH_TOUCH_MS: f32 = 18.0;
const PINCH_THUMB_M: f32 = 0.012;
/// Noise levels at the default noise setting (0.5), millimetres per sample.
const PICK_NOISE_MM: f32 = 0.05;
const RELEASE_NOISE_MM: f32 = 0.024;
const SQUEAK_NOISE_MM: f32 = 0.02;
const TAP_NOISE_MM: f32 = 0.03;
/// Humaniser ranges at amount 1: timing (late only), velocity, pick position.
const HUMAN_LATE_MS: f32 = 12.0;
const HUMAN_VELOCITY: f32 = 0.25;
const HUMAN_PICK_M: f32 = 0.008;
/// What plucks normal notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Plucking {
    #[default]
    Pick,
    /// Finger plucks: a wider, softer contact, little pick noise.
    Fingers,
}

/// Slap and pop level relative to a pluck of the same velocity: a hard slap peaks about 12 dB
/// above a finger note (a strike's harmonics fall at 6 dB/octave, a pluck's at 12).
const SLAP_LEVEL: f32 = 0.5;
const POP_LEVEL: f32 = 0.5;
/// How fast the pitch rise of a pluck settles (time constant), where it ends, and the step in
/// which the string follows it.
const GLIDE_SETTLE_S: f32 = 0.45;
const GLIDE_END_CENTS: f32 = 0.2;
const GLIDE_STEP_CENTS: f32 = 0.25;
const GLIDE_STEP_MS: f32 = 3.0;
/// A picked note's first tenth of a second is brighter than what rings on: on reference DI takes
/// the band from 3 to 6 kHz starts 4 to 9 dB above Wingfret's and falls to it within 0.2 s
/// (the string sheds the pick's snap fast). A shelf above this corner, opened by each picked
/// note (more for hard notes and hard picks), closing with this time constant.
const SNAP_CORNER_HZ: f32 = 2800.0;
const SNAP_GAIN: f32 = 2.24;
const SNAP_DECAY_S: f32 = 0.12;

/// Timed string events (strums) waiting to happen.
const STROKE_QUEUE: usize = 512;
/// Tempo for patterns while the host transport is stopped, if it never reported one.
const FREE_BPM: f64 = 120.0;
/// Humaniser time grid (ticks per beat) used to seed each note.
const HUMAN_TICKS_PER_BEAT: f64 = 960.0;

/// Pickup settings addressed by role (bridge, middle, neck) rather than by index, so the same
/// parameters work for instruments with one, two or three pickups.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickupRoles {
    pub selector: Selector,
    /// Linear levels for bridge, middle, neck.
    pub levels: [f32; 3],
    /// Shifts toward the neck in metres for bridge, middle, neck.
    pub shifts_m: [f32; 3],
    pub coil_split: bool,
    pub resonance_scale: f32,
}

impl Default for PickupRoles {
    fn default() -> Self {
        Self {
            selector: Selector::Bridge,
            levels: [1.0; 3],
            shifts_m: [0.0; 3],
            coil_split: false,
            resonance_scale: 1.0,
        }
    }
}

impl PickupRoles {
    fn for_count(&self, n: usize) -> PickupSettings {
        // Rank (from the bridge) -> role index.
        let roles: &[usize] = match n {
            0 | 1 => &[0],
            2 => &[0, 2],
            _ => &[0, 1, 2],
        };
        let mut levels = [1.0; MAX_PICKUPS];
        let mut shifts = [0.0; MAX_PICKUPS];
        for (rank, &role) in roles.iter().enumerate() {
            levels[rank] = self.levels[role];
            shifts[rank] = self.shifts_m[role];
        }
        PickupSettings {
            selector: self.selector,
            levels,
            shifts_m: shifts,
            coil_split: self.coil_split,
            resonance_scale: self.resonance_scale,
        }
    }
}

/// Everything the user can set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineSettings {
    pub performer: PerformerSettings,
    pub pickups: PickupRoles,
    pub output: OutputSettings,
    pub reference_hz: f32,
    pub capo: f32,
    /// Distance of the picking hand from the bridge, metres.
    pub pick_position_m: f32,
    /// 0 = soft, 1 = hard pick.
    pub pick_hardness: f32,
    /// How firmly a released note is muted (0..1).
    pub release_mute: f32,
    /// Unplayed strings are lightly muted by the hands.
    pub idle_mute: bool,
    /// Damping on every string (0..1), added to the per-string damping.
    pub damping: f32,
    pub string_level: [f32; MAX_STRINGS],
    pub string_damping: [f32; MAX_STRINGS],
    pub string_detune_cents: [f32; MAX_STRINGS],
    /// Fretting-hand vibrato rate.
    pub vibrato_rate_hz: f32,
    /// Manual hand position (fret), or `None` to let the solver move the hand.
    pub hand_lock: Option<f32>,
    /// Pick, finger and fret noises (0 = none, 0.5 = natural, 1 = exaggerated).
    pub noise: f32,
    /// How easily strings buzz against the next fret (0..1).
    pub fret_buzz: f32,
    /// How much a plucked string starts sharp before it settles (1 = the instrument's own
    /// `pluck_glide_cents`, 0 = none, the default here: the plugin and scripts turn it on).
    pub pitch_glide: f32,
    /// How much of the strings' second plane of vibration plays (0..1): partials beat slowly
    /// and notes fade fast at first, slowly later. 0 (the default here) plays one plane.
    pub string_beating: f32,
    /// Humaniser amount (0 = off): late timing, velocity and pick position variation.
    pub humanize: f32,
    /// Humaniser seed: the same seed plays the same variations at the same song positions.
    pub humanize_seed: u32,
    /// Fingers instead of a pick for normal notes.
    pub plucking: Plucking,
    /// Fretless neck: the fingertip stops the string anywhere and slides glide.
    pub fretless: bool,
    /// A heavier set of strings than the instrument's own (both string models).
    pub heavy_strings: bool,
    /// Piezo pickup share of the main output (0 = magnetic only, 1 = piezo only).
    pub piezo_mix: f32,
    /// Lookahead for DAW playback (0 = live): notes are delayed by this much, so strums can be
    /// centred on the beat, humanising can move notes earlier and chords played slightly apart
    /// are gathered. The plugin reports it to the host as latency.
    pub lookahead_ms: f32,
    /// String model: waveguide (default) or modal.
    pub string_model: BankKind,
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            performer: PerformerSettings::default(),
            pickups: PickupRoles::default(),
            output: OutputSettings::default(),
            reference_hz: 440.0,
            capo: 0.0,
            pick_position_m: 0.09,
            pick_hardness: 0.7,
            release_mute: 0.85,
            idle_mute: true,
            damping: 0.0,
            string_level: [1.0; MAX_STRINGS],
            string_damping: [0.0; MAX_STRINGS],
            string_detune_cents: [0.0; MAX_STRINGS],
            vibrato_rate_hz: 5.5,
            hand_lock: None,
            noise: 0.5,
            fret_buzz: 0.0,
            pitch_glide: 0.0,
            string_beating: 0.0,
            humanize: 0.0,
            humanize_seed: 1,
            lookahead_ms: 0.0,
            plucking: Plucking::Pick,
            fretless: false,
            heavy_strings: false,
            piezo_mix: 0.0,
            string_model: BankKind::Waveguide,
        }
    }
}

/// The instrument.
pub struct Engine {
    inst: InstrumentDef,
    fs: f32,
    n: usize,
    bank: Banks,
    bank_out: BankOutput,
    taps: Taps,
    pickups: PickupStage,
    output: OutputStage,
    piezo: Piezo,
    piezo_buf: [f32; PICKUP_BLOCK],
    performer: Performer,
    events: EventBuf,
    settings: EngineSettings,
    bend: [f32; MAX_STRINGS],
    /// Vibrato offset currently applied, semitones.
    vib: [f32; MAX_STRINGS],
    /// Pitch rise left from the last pluck per string (cents), and the part of it in the bank.
    glide_cents: [f32; MAX_STRINGS],
    glide_applied_cents: [f32; MAX_STRINGS],
    /// The pick's snap per string: shelf gain now, and the shelf's low-pass state.
    snap_gain: [f32; MAX_STRINGS],
    snap_lp: [f32; MAX_STRINGS],
    /// The same shelf on the piezo (one signal for all strings: it follows the strongest snap).
    snap_piezo_lp: f32,
    vib_depth: f32,
    vib_phase: f32,
    fret: [f32; MAX_STRINGS],
    scheduler: Scheduler,
    batch: [InputEvent; BATCH],
    /// Samples rendered since construction (the scheduler's clock).
    clock: u64,
    string_buf: [[f32; PICKUP_BLOCK]; MAX_STRINGS],
    last_frames: usize,
    pickups_dirty: bool,
    /// Bank silent and every filter flushed: render zeros without processing.
    quiet: bool,
    /// Host song position: engine clock at the anchor, beats there, samples per beat.
    transport: Option<(u64, f64, f64)>,
    strokes: TimedQueue<PerformanceEvent>,
    step_clock: StepClock,
    /// Pattern steps are scheduled up to this clock.
    pattern_until: u64,
    /// Clock when a pattern started without the host transport, and the tempo it uses.
    free_start: Option<u64>,
    /// The humaniser's delay of each sounding note (channel, key), samples: its note-off gets
    /// the same, so a note keeps its length.
    human_delay: [[i32; 128]; 16],
    /// CLAP releases may omit both key and channel. Each ID keeps its own timing.
    voice_delays: Vec<(i32, i32)>,
    /// Earliest time a note following a queued keyswitch or CC may start.
    control_at: u64,
    /// Where each key's last note-off was queued, plus one (clock samples; 0: none): a later
    /// note-on of the key is never scheduled before it (at the same sample it is queued after
    /// it, so it still comes second).
    off_at: [[u64; 128]; 16],
    last_spb: f64,
    /// The last plucks (clock, string, muted), newest at `pluck_count - 1` (ring buffer).
    pluck_log: [(u64, u8, bool); PLUCK_LOG],
    pluck_count: usize,
}

/// Plucks remembered for tests and the view.
pub const PLUCK_LOG: usize = 128;

impl Engine {
    /// Build an engine for `inst` at `fs`. Allocates; not real-time safe.
    pub fn new(inst: InstrumentDef, fs: f32) -> Self {
        let caps = Capacity::for_rate(PICKUP_BLOCK, fs);
        let mut bank = Banks::new();
        bank.prepare(fs, &caps);
        bank.set_instrument(&inst);
        bank.prepare_open_dispersion();
        let settings = EngineSettings::default();
        let mut e = Self {
            n: inst.strings.len().min(MAX_STRINGS),
            performer: Performer::new(&inst, settings.performer),
            inst,
            fs,
            bank,
            bank_out: BankOutput::new(&caps),
            taps: Taps::single(0.1),
            pickups: PickupStage::new(fs),
            output: OutputStage::new(fs),
            piezo: Piezo::new(fs),
            piezo_buf: [0.0; PICKUP_BLOCK],
            events: EventBuf::default(),
            settings,
            bend: [0.0; MAX_STRINGS],
            vib: [0.0; MAX_STRINGS],
            glide_cents: [0.0; MAX_STRINGS],
            glide_applied_cents: [0.0; MAX_STRINGS],
            snap_gain: [0.0; MAX_STRINGS],
            snap_lp: [0.0; MAX_STRINGS],
            snap_piezo_lp: 0.0,
            vib_depth: 0.0,
            vib_phase: 0.0,
            fret: [0.0; MAX_STRINGS],
            scheduler: Scheduler::new(),
            batch: [InputEvent::AllNotesOff; BATCH],
            clock: 0,
            string_buf: [[0.0; PICKUP_BLOCK]; MAX_STRINGS],
            last_frames: 0,
            pickups_dirty: true,
            quiet: false,
            transport: None,
            strokes: TimedQueue::new(STROKE_QUEUE),
            step_clock: StepClock::default(),
            pattern_until: 0,
            free_start: None,
            human_delay: [[0; 128]; 16],
            voice_delays: Vec::with_capacity(SCHEDULER_CAPACITY),
            control_at: 0,
            off_at: [[0; 128]; 16],
            last_spb: 0.0,
            pluck_log: [(0, 0, false); PLUCK_LOG],
            pluck_count: 0,
        };
        e.piezo.set_trim_db(e.inst.bridge.piezo_trim_db);
        e.apply_all_settings();
        e
    }

    pub fn instrument(&self) -> &InstrumentDef {
        &self.inst
    }

    pub fn sample_rate(&self) -> f32 {
        self.fs
    }

    pub fn string_count(&self) -> usize {
        self.n
    }

    pub fn performer(&self) -> &Performer {
        &self.performer
    }

    /// Test hook: corrupt string `s` (inject NaN) to check that the outputs survive it.
    #[doc(hidden)]
    pub fn poke_string(&mut self, s: usize, v: f32) {
        self.bank.poke(s, v);
        self.quiet = false;
    }

    pub fn bank(&self) -> &Banks {
        &self.bank
    }

    /// Silence everything and clear filter state.
    pub fn reset(&mut self) {
        self.scheduler.flush(self.clock, Flush::All);
        self.reset_timing();
        self.strokes.clear();
        self.step_clock.reset();
        self.events.clear();
        self.performer.handle(InputEvent::AllNotesOff, &mut self.events);
        self.performer.reset_vibrato();
        self.events.clear();
        for s in 0..self.n {
            self.bank.reset(s);
            self.bend[s] = 0.0;
            self.vib[s] = 0.0;
            self.glide_cents[s] = 0.0;
            self.glide_applied_cents[s] = 0.0;
        }
        self.vib_depth = 0.0;
        self.snap_gain = [0.0; MAX_STRINGS];
        self.snap_lp = [0.0; MAX_STRINGS];
        self.snap_piezo_lp = 0.0;
        self.pickups.reset();
        self.piezo.reset();
        self.output.reset();
        self.apply_all_settings();
    }

    fn apply_all_settings(&mut self) {
        let s = self.settings;
        self.bank.set_kind(s.string_model);
        self.bank.set_reference_pitch(s.reference_hz);
        self.bank.set_capo(s.capo);
        self.performer.set_capo(s.capo);
        self.events.clear();
        self.performer.set_settings(s.performer, &mut self.events);
        self.apply_events();
        self.performer.set_hand_lock(s.hand_lock);
        self.output.configure(&s.output);
        self.bank.set_fret_buzz(s.fret_buzz);
        self.bank.set_beating(s.string_beating);
        for i in 0..self.n {
            self.bank.set_base_damping(i, (s.damping + s.string_damping[i]).min(1.0));
            self.bank.set_idle_damping(i, s.idle_mute && self.performer.sounding(i).is_none());
            self.apply_tension(i, Glide::INSTANT);
        }
        self.pickups_dirty = true;
    }

    /// Apply new settings; only what changed is touched. Real-time safe.
    pub fn set_settings(&mut self, new: &EngineSettings) {
        let old = self.settings;
        if *new == old {
            return;
        }
        self.settings = *new;
        if new.string_model != old.string_model {
            self.bank.set_kind(new.string_model);
            self.quiet = false;
        }
        if new.reference_hz != old.reference_hz {
            self.bank.set_reference_pitch(new.reference_hz);
        }
        if new.capo != old.capo {
            self.bank.set_capo(new.capo);
            self.performer.set_capo(new.capo);
        }
        if new.performer != old.performer {
            if new.performer.mode != old.performer.mode
                || new.performer.strum.mode != old.performer.strum.mode
            {
                self.strokes.clear();
            }
            self.performer.set_settings(new.performer, &mut self.events);
            self.apply_events();
            if new.performer.palm_position_m != old.performer.palm_position_m {
                let palm = self.performer.palm();
                for i in 0..self.n {
                    self.bank.set_palm_mute(i, palm, new.performer.palm_position_m);
                }
            }
        }
        if new.hand_lock != old.hand_lock {
            self.performer.set_hand_lock(new.hand_lock);
        }
        if new.output != old.output {
            self.output.configure(&new.output);
        }
        if new.pickups != old.pickups {
            self.pickups_dirty = true;
        }
        if new.heavy_strings != old.heavy_strings {
            self.bank.set_heavy_strings(new.heavy_strings);
        }
        if new.fret_buzz != old.fret_buzz {
            self.bank.set_fret_buzz(new.fret_buzz);
        }
        if new.string_beating != old.string_beating {
            self.bank.set_beating(new.string_beating);
        }
        for i in 0..self.n {
            if new.damping != old.damping || new.string_damping[i] != old.string_damping[i] {
                self.bank.set_base_damping(i, (new.damping + new.string_damping[i]).min(1.0));
            }
            if new.string_detune_cents[i] != old.string_detune_cents[i] {
                self.apply_tension(i, Glide::ms(DETUNE_GLIDE_MS));
            }
            if new.idle_mute != old.idle_mute {
                self.bank
                    .set_idle_damping(i, new.idle_mute && self.performer.sounding(i).is_none());
            }
        }
    }

    pub fn settings(&self) -> &EngineSettings {
        &self.settings
    }

    /// Handle one input event now (call between render blocks for sample accuracy).
    pub fn handle(&mut self, ev: InputEvent) {
        self.handle_batch(&[ev]);
    }

    /// Handle events that happen at the same instant (chords are fingered together).
    pub fn handle_batch(&mut self, evs: &[InputEvent]) {
        if evs.iter().any(InputEvent::is_panic) {
            self.scheduler.cancel_notes(self.clock, self.clock);
            self.reset_timing();
        }
        self.dispatch(evs);
    }

    fn dispatch(&mut self, evs: &[InputEvent]) {
        self.quiet = false;
        if evs.iter().any(InputEvent::is_panic) {
            self.strokes.clear();
        }
        self.events.clear();
        self.performer.handle_batch(evs, &mut self.events);
        self.apply_events();
    }

    /// Play `string` at `fret` now (`Some`), or release it (`None`): the instrument window's
    /// click-to-play. Bypasses the fingering, uses the current articulation.
    pub fn audition(&mut self, string: usize, fret: Option<f32>, velocity: f32) {
        self.quiet = false;
        self.events.clear();
        match fret {
            Some(f) => self.performer.audition(string, f, velocity, &mut self.events),
            None => self.performer.audition_off(string, &mut self.events),
        }
        self.apply_events();
    }

    fn reset_timing(&mut self) {
        self.off_at = [[0; 128]; 16];
        self.human_delay = [[0; 128]; 16];
        self.voice_delays.clear();
        self.control_at = 0;
    }

    /// Queue host events in timestamp order. Offsets are relative to the next rendered frame.
    /// Returns false if the fixed queue is full.
    pub fn queue(&mut self, offset: u32, ev: InputEvent) -> bool {
        let source = self.clock + offset as u64;
        let base = source + self.input_delay_samples() as u64;
        let mut at = base;
        let mut event = ev;
        match ev {
            _ if ev.is_panic() => {
                // Leave strokes alone until dispatch, so the part before the panic still plays.
                self.scheduler.cancel_notes(source, base);
                self.reset_timing();
                self.control_at = base;
                event = InputEvent::AllNotesOff;
            }
            InputEvent::Cc { .. } => {
                at = self.scheduler.control_time(source, base).max(self.control_at);
                self.control_at = at;
            }
            InputEvent::NoteOn { key, velocity, .. }
                if velocity > 0.0 && self.performer.is_keyswitch(key) =>
            {
                at = self.scheduler.control_time(source, base).max(self.control_at);
                self.control_at = at;
            }
            InputEvent::NoteOn { channel, key, velocity, voice_id } if velocity > 0.0 => {
                let (delay, varied) = self.humanize(offset, ev);
                event = varied;
                let ch = (channel & 15) as usize;
                let k = (key & 127) as usize;
                // A re-pick waits for its previous release. Keep the effective delay
                // for this note's release, including any wait for a control.
                at = base
                    .saturating_add_signed(delay as i64)
                    .max(self.control_at)
                    .max(self.off_at[ch][k].saturating_sub(1));
                let effective =
                    (at as i64 - base as i64).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                self.human_delay[ch][k] = effective;
                if let Some(id) = voice_id {
                    self.voice_delays.retain(|&(old, _)| old != id);
                    if self.voice_delays.len() == SCHEDULER_CAPACITY {
                        self.voice_delays.remove(0);
                    }
                    self.voice_delays.push((id, effective));
                }
            }
            InputEvent::NoteOn { channel, key, voice_id, .. }
            | InputEvent::NoteOff { channel, key, voice_id }
            | InputEvent::Choke { channel, key, voice_id }
            | InputEvent::NoteTuning { channel, key, voice_id, .. } => {
                let release = !matches!(ev, InputEvent::NoteTuning { .. });
                let ch = (channel & 15) as usize;
                let mut delay = self.human_delay[ch].get(key as usize).copied().unwrap_or(0);
                if let Some(id) = voice_id
                    && let Some(i) = self.voice_delays.iter().position(|&(v, _)| v == id)
                {
                    delay = self.voice_delays[i].1;
                    if release {
                        self.voice_delays.swap_remove(i);
                    }
                }
                at = base.saturating_add_signed(delay as i64).max(self.clock).max(self.control_at);
                if release && key < 128 {
                    self.off_at[ch][key as usize] = at + 1;
                }
            }
            _ => {}
        }
        self.scheduler.schedule(source, at, event)
    }

    /// Latency the host must compensate (lookahead mode), samples.
    pub fn latency_samples(&self) -> u32 {
        (self.settings.lookahead_ms.max(0.0) * 0.001 * self.fs).round() as u32
    }

    fn lookahead_samples(&self) -> u32 {
        self.latency_samples()
    }

    /// How much earlier than the latency a strum starts with lookahead: half its time, so it is
    /// centred on the note (or on the pattern's beat).
    fn strum_early_samples(&self) -> u32 {
        let look = self.lookahead_samples();
        let strum = self.settings.performer.strum;
        if look == 0 || strum.mode == StrumMode::Off {
            return 0;
        }
        ((strum.time_ms * 0.5 * 0.001 * self.fs) as u32).min(look)
    }

    /// Delay of the host's events through the engine: the lookahead, less the strum's lead.
    fn input_delay_samples(&self) -> u32 {
        self.lookahead_samples() - self.strum_early_samples()
    }

    /// Tell the engine where the host song is: `beats` at the next rendered frame and the
    /// samples per beat (`None` when the transport is stopped). Seeds the humaniser, so the same
    /// note at the same song position always gets the same variation.
    pub fn set_transport(&mut self, pos: Option<(f64, f64)>) {
        let new = pos
            .filter(|&(b, spb)| b.is_finite() && spb.is_finite() && spb > 0.0)
            .map(|(b, spb)| (self.clock, b, spb));
        // A jump, loop or start/stop restarts the pattern grid.
        let continuous = match (self.transport, new) {
            (Some((c0, b0, spb0)), Some((c1, b1, _))) => {
                let predicted = b0 + (c1 - c0) as f64 / spb0;
                (predicted - b1).abs() < 1e-3
            }
            (None, None) => true,
            _ => false,
        };
        if !continuous {
            self.step_clock.reset();
            self.pattern_until = self.clock;
            self.free_start = None;
        }
        if let Some((_, _, spb)) = new {
            self.last_spb = spb;
        }
        self.transport = new;
    }

    /// Song position (beats) at engine clock `at`, from the host or the free-running clock.
    fn beats_at(&self, at: u64) -> Option<f64> {
        self.beats_at_f(at as f64)
    }

    fn beats_at_f(&self, at: f64) -> Option<f64> {
        match self.transport {
            Some((c, b, spb)) if spb > 0.0 => Some(b + (at - c as f64) / spb),
            _ => {
                let start = self.free_start?;
                Some((at - start as f64) / self.free_spb())
            }
        }
    }

    fn free_spb(&self) -> f64 {
        if self.last_spb > 0.0 { self.last_spb } else { self.fs as f64 * 60.0 / FREE_BPM }
    }

    /// Schedule the pattern's strokes up to `until` (engine clock).
    fn run_pattern(&mut self, until: u64) {
        let strum = self.settings.performer.strum;
        if strum.mode != StrumMode::Pattern || !self.performer.strum_held() {
            self.free_start = None;
            self.pattern_until = until;
            if strum.mode != StrumMode::Pattern {
                self.step_clock.reset();
            }
            return;
        }
        if self.transport.is_none() && self.free_start.is_none() {
            // Not playing: start a pattern of our own when the chord is pressed.
            self.free_start = Some(self.clock);
            self.step_clock.reset();
            self.pattern_until = self.clock;
        }
        let from_clock = self.pattern_until.max(self.clock);
        if until <= from_clock {
            return;
        }
        // The pattern runs on the host's events' timeline: they reach the performer
        // `input_delay` late, so a step strums the chord that was held at its beat. Without the
        // host transport the pattern has its own clock, started at the chord.
        let shift = if self.transport.is_some() { self.input_delay_samples() as f64 } else { 0.0 };
        let (Some(b0), Some(b1)) =
            (self.beats_at_f(from_clock as f64 - shift), self.beats_at_f(until as f64 - shift))
        else {
            return;
        };
        self.pattern_until = until;
        let pat = &PATTERNS[(strum.pattern as usize).min(PATTERNS.len() - 1)];
        let spb = match self.transport {
            Some((_, _, spb)) => spb,
            None => self.free_spb(),
        };
        let mut steps = [(0i64, 0.0f64); 16];
        let mut n = 0;
        self.step_clock.steps(pat, strum.swing, b0, b1, |k, b| {
            if n < steps.len() {
                steps[n] = (k, b);
                n += 1;
            }
        });
        for &(k, b) in &steps[..n] {
            let at = from_clock as f64 + (b - b0) * spb;
            let delay_ms = ((at - self.clock as f64).max(0.0) / self.fs as f64 * 1000.0) as f32;
            self.events.clear();
            self.performer.pattern_step(pat.step_signed(k), delay_ms, &mut self.events);
            self.apply_events();
        }
    }

    /// Humaniser for a queued note: timing offset in samples and the
    /// event with its velocity varied. Notes at the same song position share one delay, so
    /// chords stay chords.
    fn humanize(&self, offset: u32, ev: InputEvent) -> (i32, InputEvent) {
        let amount = self.settings.humanize.clamp(0.0, 1.0);
        let InputEvent::NoteOn { channel, key, velocity, voice_id } = ev else {
            return (0, ev);
        };
        if amount <= 0.0 || velocity <= 0.0 || self.performer.is_keyswitch(key) {
            return (0, ev);
        }
        let tick = match self.transport {
            Some(_) => (self.beats_at(self.clock + offset as u64).unwrap_or(0.0)
                * HUMAN_TICKS_PER_BEAT)
                .round() as i64,
            None => (self.clock + offset as u64) as i64,
        };
        let seed = self.settings.humanize_seed;
        let unit = |h: u32| (h >> 8) as f32 / 16_777_216.0;
        let t = unit(hash(&[seed, tick as u32, (tick >> 32) as u32, 0x7417]));
        let v = unit(hash(&[seed, tick as u32, (tick >> 32) as u32, key as u32]));
        let range = amount * HUMAN_LATE_MS * 0.001 * self.fs;
        // Live: late only. With lookahead the note can also come early (centred on the grid),
        // bounded by `input_delay_samples` so NoteOn never clips ahead of its NoteOff.
        let early = self.input_delay_samples() as f32;
        let delay =
            if self.lookahead_samples() > 0 { ((t - 0.5) * range).max(-early) } else { t * range }
                as i32;
        let velocity =
            (velocity * (1.0 + (v - 0.5) * 2.0 * HUMAN_VELOCITY * amount)).clamp(0.01, 1.0);
        (delay, InputEvent::NoteOn { channel, key, velocity, voice_id })
    }

    /// The host transport jumped, looped or stopped: drop queued future notes (note-offs still
    /// happen).
    pub fn transport_jump(&mut self) {
        self.scheduler.flush(self.clock, Flush::Resync);
        self.reset_timing();
        // Deliver any already-scheduled releases right away and drop pending plucks so strings
        // released by a pattern step or chord change never hang.
        while let Some(ev) = self.strokes.pop_due(u64::MAX) {
            if matches!(ev, PerformanceEvent::Release { .. }) {
                self.apply_event(ev);
            }
        }
        self.step_clock.reset();
        self.pattern_until = self.clock;
    }

    /// Lock the fretting hand at a fret (manual override from the fretboard), or release it.
    pub fn set_hand_lock(&mut self, fret: Option<f32>) {
        self.performer.set_hand_lock(fret);
    }

    /// What the fretboard view shows.
    pub fn view(&self) -> FingeringView {
        self.performer.view()
    }

    fn apply_tension(&mut self, s: usize, glide: Glide) {
        let semis = self.bend[s]
            + self.vib[s]
            + (self.settings.string_detune_cents[s] + self.glide_applied_cents[s]) * 0.01;
        self.bank.set_tension(s, (semis / 12.0).exp2(), glide);
    }

    fn apply_events(&mut self) {
        for i in 0..self.events.len() {
            let ev = self.events.as_slice()[i];
            let delay = self.events.delay_ms(i);
            if delay > 0.0 {
                let at = self.clock + (delay * 0.001 * self.fs).round() as u64;
                if at > self.clock {
                    self.strokes.push(at, ev);
                    continue;
                }
            }
            self.apply_event(ev);
        }
        self.events.clear();
    }

    fn apply_event(&mut self, ev: PerformanceEvent) {
        {
            match ev {
                PerformanceEvent::Pluck { string, position, velocity, kind } => {
                    self.quiet = false;
                    self.pluck(string as usize, position, velocity, kind);
                }
                PerformanceEvent::Release { string, mode } => {
                    // Cancel any pending delayed pluck for this string (e.g. a strum interrupted
                    // mid-stroke by releasing the chord or AllNotesOff).
                    self.strokes.retain(|queued| {
                        !matches!(*queued, PerformanceEvent::Pluck { string: ps, .. } if ps == string)
                    });
                    let s = string as usize;
                    let amount = match mode {
                        ReleaseMode::Mute => self.settings.release_mute,
                        ReleaseMode::Choke => 1.0,
                    };
                    self.bank.damp(s, &Damping { amount });
                    if self.fret[s] > 0.0 && mode == ReleaseMode::Mute {
                        // The fretting finger lifts off the fret.
                        let level = self.noise_mm(RELEASE_NOISE_MM);
                        let b = NoiseBurst::band(0.96, level, 3.0, 60.0, 1500.0);
                        self.bank.inject(s, &b);
                    }
                    if self.settings.idle_mute {
                        self.bank.set_idle_damping(s, true);
                    }
                }
                PerformanceEvent::Bend { string, semitones, glide_ms } => {
                    let s = string as usize;
                    self.bend[s] = semitones;
                    self.apply_tension(s, Glide::ms(glide_ms));
                }
                PerformanceEvent::Legato { string, position, kind, velocity } => {
                    let s = string as usize;
                    let from = self.fret[s];
                    self.fret[s] = position;
                    match kind {
                        LegatoKind::Hammer => {
                            self.bank.set_stop(s, self.stop(position), Glide::ms(LEGATO_STOP_MS));
                            // The finger strikes the string right behind the fret.
                            let len = self.bank.vibrating_length_m(s);
                            let e = Excitation {
                                position_m: len * 0.95,
                                velocity: velocity * HAMMER_LEVEL,
                                kind: ExcitationKind::Hammer,
                                contact_ms: 1.0,
                            };
                            self.bank.excite(s, &e);
                            self.pickups.string_excited(s);
                        }
                        LegatoKind::Pull => {
                            self.bank.set_stop(s, self.stop(position), Glide::ms(LEGATO_STOP_MS));
                            // An instant length change remaps the waves under the pickup.
                            self.pickups.string_excited(s);
                        }
                        LegatoKind::Slide => {
                            // Fret by fret on a fretted neck; a smooth glide when fretless.
                            let ms = slide_ms(position - from);
                            let glide =
                                if self.fretless() { Glide::ms(ms) } else { Glide::stepped(ms) };
                            self.bank.set_stop(s, self.stop(position), glide);
                            if self.inst.strings[s].wound {
                                // The finger rubs over the windings: a click at every winding,
                                // much faster than the frets go by.
                                let speed = (position - from).abs() / (ms * 0.001);
                                let b = NoiseBurst {
                                    fraction: 0.96,
                                    level_mm: self.noise_mm(SQUEAK_NOISE_MM),
                                    attack_ms: ms * 0.2,
                                    decay_ms: ms,
                                    length_ms: ms,
                                    highpass_hz: 1500.0,
                                    lowpass_hz: 7000.0,
                                    pulse_hz: (speed * 40.0).clamp(80.0, 1200.0),
                                };
                                self.bank.inject(s, &b);
                            }
                        }
                    }
                    self.bank.set_idle_damping(s, false);
                }
                PerformanceEvent::Damp { string, amount } => {
                    let pos = self.settings.performer.palm_position_m;
                    match string {
                        Some(s) => self.bank.set_palm_mute(s as usize, amount, pos),
                        None => {
                            for s in 0..self.n {
                                self.bank.set_palm_mute(s, amount, pos);
                            }
                        }
                    }
                }
                PerformanceEvent::Vibrato { depth } => self.vib_depth = depth,
                PerformanceEvent::Sustain(_) => {}
            }
        }
    }

    fn noise_mm(&self, base: f32) -> f32 {
        // 0.5 is the natural level; 1 doubles it.
        base * 2.0 * self.settings.noise.clamp(0.0, 1.0)
    }

    /// Recent plucks, oldest first: (engine clock, string, muted).
    pub fn pluck_log(&self) -> impl Iterator<Item = (u64, u8, bool)> + '_ {
        let n = self.pluck_count.min(PLUCK_LOG);
        (self.pluck_count - n..self.pluck_count).map(|i| self.pluck_log[i % PLUCK_LOG])
    }

    /// Samples rendered so far (the clock events are scheduled against).
    pub fn clock(&self) -> u64 {
        self.clock
    }

    fn fretless(&self) -> bool {
        self.settings.fretless || self.inst.fret_count == 0
    }

    /// The stop for a fret position: a fret, or the fingertip on a fretless neck.
    fn stop(&self, position: f32) -> Stop {
        if self.fretless() && position > 0.0 {
            Stop { position_frets: position, termination: Termination::Finger }
        } else {
            Stop::fret(position)
        }
    }

    fn pluck(&mut self, s: usize, position: f32, velocity: f32, kind: PluckKind) {
        // A chord still forming in the strum window (keys pressed one by one) plucks a string
        // again, for the same instant, when a new key changes its fret: the last pluck replaces
        // the first, which never sounds. (Both used to sound: three dead strokes on one string,
        // a note on top of one from a loop of another length.)
        let logged = self.pluck_count.min(PLUCK_LOG);
        let earlier = (self.pluck_count - logged..self.pluck_count)
            .rev()
            .take_while(|&i| self.pluck_log[i % PLUCK_LOG].0 == self.clock)
            .find(|&i| self.pluck_log[i % PLUCK_LOG].1 == s as u8);
        if let Some(i) = earlier {
            self.bank.restart(s);
            for j in i..self.pluck_count - 1 {
                self.pluck_log[j % PLUCK_LOG] = self.pluck_log[(j + 1) % PLUCK_LOG];
            }
            self.pluck_count -= 1;
        }
        self.pluck_log[self.pluck_count % PLUCK_LOG] =
            (self.clock, s as u8, kind == PluckKind::Muted);
        self.pluck_count += 1;
        // A sounding string is stopped by the pick first: its old note fades on its own.
        self.bank.retake(s, RETAKE_FADE_MS);
        self.fret[s] = position;
        self.bank.set_stop(s, self.stop(position), Glide::INSTANT);
        self.bend[s] = 0.0;
        self.glide_cents[s] = 0.0;
        self.glide_applied_cents[s] = 0.0;
        self.apply_tension(s, Glide::INSTANT);
        self.bank.set_idle_damping(s, false);
        let len = self.bank.vibrating_length_m(s);
        let mut pick_m = self.settings.pick_position_m;
        let human = self.settings.humanize.clamp(0.0, 1.0);
        if human > 0.0 {
            let h = hash(&[self.settings.humanize_seed, s as u32, velocity.to_bits(), 0x91c]);
            let u = (h >> 8) as f32 / 16_777_216.0 - 0.5;
            pick_m += 2.0 * u * HUMAN_PICK_M * human;
        }
        let hard = self.settings.pick_hardness;
        // The fretting hand resting on the string (muted strokes) acts like a palm in the middle
        // of the string; other notes get the current palm mute back.
        if kind == PluckKind::Muted {
            self.bank.set_palm_mute(s, 1.0, len * 0.5);
        } else {
            let pos = self.settings.performer.palm_position_m;
            self.bank.set_palm_mute(s, self.performer.palm(), pos);
        }
        // Slaps and pops happen over the end of the fingerboard.
        let scale = self.inst.strings[s].scale_length_m;
        let neck_end_m = scale * (-(self.inst.fret_count.max(20) as f32) / 12.0).exp2() + 0.01;
        let fingers = self.settings.plucking == Plucking::Fingers;
        let e = match kind {
            PluckKind::Slap => Excitation {
                position_m: neck_end_m,
                velocity: velocity * SLAP_LEVEL,
                kind: ExcitationKind::Thumb,
                contact_ms: 0.5,
            },
            PluckKind::Pop => Excitation {
                position_m: neck_end_m,
                velocity: velocity * POP_LEVEL,
                kind: ExcitationKind::Pop,
                contact_ms: 0.5,
            },
            PluckKind::Tap => Excitation {
                // The fingertip hits right behind the fret.
                position_m: len * 0.95,
                velocity: velocity * TAP_LEVEL,
                kind: ExcitationKind::Tap,
                contact_ms: 1.0,
            },
            _ if fingers => Excitation {
                position_m: pick_m,
                velocity,
                kind: ExcitationKind::Finger,
                contact_ms: 2.0,
            },
            _ => Excitation {
                position_m: pick_m,
                velocity,
                kind: ExcitationKind::Pick { stiffness: hard },
                contact_ms: 1.0,
            },
        };
        // The finger of a harmonic, or a pinch's thumb, is on the string as the pick lets go.
        match kind {
            PluckKind::Harmonic { node } => {
                self.bank.touch(s, node, 1.0, HARMONIC_TOUCH_MS);
            }
            PluckKind::Pinch => {
                // The harmonic whose first node from the bridge is nearest the thumb.
                let thumb = (pick_m + PINCH_THUMB_M) / len;
                let n = (1.0 / thumb.max(0.05)).round().clamp(3.0, 9.0);
                self.bank.touch(s, 1.0 / n, 1.0, PINCH_TOUCH_MS);
            }
            _ => {}
        }
        self.start_glide(s, e.velocity);
        if let ExcitationKind::Pick { stiffness } = e.kind
            && kind != PluckKind::Muted
        {
            let g = SNAP_GAIN * e.velocity.clamp(0.0, 1.0).sqrt() * (0.4 + 0.6 * stiffness);
            self.snap_gain[s] = self.snap_gain[s].max(g);
        }
        self.bank.excite(s, &e);
        self.pickups.string_excited(s);
        if kind == PluckKind::Muted {
            self.bank.damp(s, &Damping { amount: 1.0 });
        }
        // The pick scraping over the string (wound strings are rougher), or the fingertip.
        let wound = self.inst.strings[s].wound;
        let b = match kind {
            PluckKind::Slap | PluckKind::Pop => NoiseBurst::band(
                (neck_end_m / len).clamp(0.02, 0.9),
                self.noise_mm(TAP_NOISE_MM) * velocity,
                1.5,
                200.0,
                5000.0,
            ),
            PluckKind::Tap => {
                NoiseBurst::band(0.95, self.noise_mm(TAP_NOISE_MM) * velocity, 1.5, 100.0, 3000.0)
            }
            _ if fingers => NoiseBurst::band(
                (pick_m / len).clamp(0.02, 0.9),
                self.noise_mm(PICK_NOISE_MM) * velocity * 0.3,
                2.0,
                300.0,
                3000.0,
            ),
            _ => {
                let level = self.noise_mm(PICK_NOISE_MM)
                    * velocity
                    * (0.4 + 0.6 * hard)
                    * if wound { 1.6 } else { 1.0 };
                NoiseBurst::band((pick_m / len).clamp(0.02, 0.9), level, 1.0, 1500.0, 9000.0)
            }
        };
        self.bank.inject(s, &b);
    }

    /// Render up to [`PICKUP_BLOCK`] frames of the main (mono) output into `main`. Returns the
    /// number of frames rendered; per-string signals for those frames are then available from
    /// [`Engine::string_output`].
    pub fn render_block(&mut self, main: &mut [f32]) -> usize {
        // Dispatch events due now, then render up to the next queued event.
        let gather = if self.settings.lookahead_ms > 0.0
            && self.settings.performer.strum.mode == StrumMode::Strum
        {
            // The host can only guarantee input through the current sample. A large
            // buffer may already contain later notes. Never peek into that extra time.
            let window = (self.settings.performer.strum.window_ms * 0.001 * self.fs) as u64;
            let early = (self.settings.humanize.clamp(0.0, 1.0) * HUMAN_LATE_MS * 0.0005 * self.fs)
                .ceil() as u64;
            window.min((self.input_delay_samples() as u64).saturating_sub(early))
        } else {
            0
        };
        loop {
            let mut n = self.scheduler.pop_due(self.clock, &mut self.batch);
            if n == 0 {
                break;
            }
            if gather > 0
                && n < BATCH
                && self.batch[..n].iter().any(|ev| {
                    matches!(*ev, InputEvent::NoteOn { key, velocity, .. }
                        if velocity > 0.0 && !self.performer.is_keyswitch(key))
                })
            {
                // Lookahead: notes of the same chord that arrive a little later join it,
                // without pulling in keyswitches or stroke keys.
                let performer = &self.performer;
                n += self.scheduler.pop_note_ons_until(
                    self.clock + gather,
                    &mut self.batch[n..],
                    |ev| {
                        matches!(*ev, InputEvent::NoteOn { key, .. } if !performer.is_keyswitch(key))
                    },
                );
            }
            let batch = self.batch;
            self.dispatch(&batch[..n]);
        }
        // Pattern steps are scheduled only up to the next queued event: a chord change there
        // must be in place before the steps after it are made.
        let mut horizon = self.clock + main.len().min(PICKUP_BLOCK) as u64;
        if let Some(t) = self.scheduler.next_time() {
            horizon = horizon.min(t);
        }
        self.run_pattern(horizon);
        while let Some(ev) = self.strokes.pop_due(self.clock) {
            self.quiet = false;
            self.apply_event(ev);
        }
        let mut frames = main.len().min(PICKUP_BLOCK);
        if let Some(t) = self.scheduler.next_time() {
            frames = frames.min((t - self.clock) as usize);
        }
        if let Some(t) = self.strokes.next_time() {
            frames = frames.min((t - self.clock) as usize);
        }
        if frames == 0 {
            return 0;
        }
        self.clock += frames as u64;
        self.performer.tick(frames as f64 * 1000.0 / self.fs as f64);
        self.update_vibrato(frames);
        self.update_glide(frames);
        if self.quiet && self.bank.is_silent() {
            main[..frames].fill(0.0);
            for s in 0..self.n {
                self.string_buf[s][..frames].fill(0.0);
            }
            self.piezo_buf[..frames].fill(0.0);
            // Silence leaves nothing behind in the snap shelves.
            self.snap_gain = [0.0; MAX_STRINGS];
            self.snap_lp = [0.0; MAX_STRINGS];
            self.snap_piezo_lp = 0.0;
            self.last_frames = frames;
            return frames;
        }
        if self.pickups_dirty {
            let set = self.settings.pickups.for_count(count_magnetic(&self.inst));
            self.pickups.configure(&self.inst, &set, &mut self.taps);
            self.pickups_dirty = false;
        }
        let mut speeds = [0.0f32; MAX_STRINGS];
        for (s, v) in speeds.iter_mut().enumerate().take(self.n) {
            *v = self.bank.wave_speed_mps(s);
        }
        self.pickups.update_strings(&speeds);
        self.bank.process(&self.taps, &mut self.bank_out, frames);
        self.pickups.process(&self.bank_out, &mut self.string_buf);
        let gain = self.output.gain();
        let snap_a = 1.0 - (-std::f32::consts::TAU * SNAP_CORNER_HZ / self.fs).exp();
        let snap_k = (-1.0 / (SNAP_DECAY_S * self.fs)).exp();
        // End the shelf on the same sample regardless of host block boundaries.
        let decay_snap = |gain: f32| {
            let next = gain * snap_k;
            if next < 1.0e-3 { 0.0 } else { next }
        };
        let mut snap_piezo = self.snap_gain[..self.n].iter().fold(0.0f32, |a, &g| a.max(g));
        for s in 0..self.n {
            // A string that blew up this block (the bank resets it at the block's end) is
            // silenced here, with its pickup filters, so it cannot poison the mix or its output.
            if !self.string_buf[s][..frames].iter().all(|x| x.is_finite()) {
                self.string_buf[s][..frames].fill(0.0);
                self.pickups.reset_string(s);
            }
            let lvl = self.settings.string_level[s];
            for x in self.string_buf[s][..frames].iter_mut() {
                *x *= lvl;
            }
            // The pick's snap (see SNAP_CORNER_HZ). The low-pass runs all the time, so the
            // shelf opens on a settled state.
            let (mut g, mut lp) = (self.snap_gain[s], self.snap_lp[s]);
            for x in self.string_buf[s][..frames].iter_mut() {
                lp += snap_a * (*x - lp);
                *x += g * (*x - lp);
                g = decay_snap(g);
            }
            self.snap_lp[s] = if lp.abs() < 1.0e-20 { 0.0 } else { lp };
            self.snap_gain[s] = g;
        }
        let mut block_peak = 0.0f32;
        // Equal-power blend: the magnetic and piezo signals are mostly uncorrelated, so a
        // straight crossfade would dip about 3 dB in the middle of the knob.
        let mix = self.settings.piezo_mix.clamp(0.0, 1.0);
        let (g_mag, g_pz) = if mix <= 0.0 {
            (1.0, 0.0)
        } else if mix >= 1.0 {
            (0.0, 1.0)
        } else {
            let (s, c) = (mix * std::f32::consts::FRAC_PI_2).sin_cos();
            (c, s)
        };
        for i in 0..frames {
            let mut sum = 0.0;
            for s in 0..self.n {
                sum += self.string_buf[s][i];
            }
            let force = self.bank_out.bridge()[i];
            let mut pz = self.piezo.process(if force.is_finite() { force } else { 0.0 });
            if !pz.is_finite() {
                self.piezo.reset();
                pz = 0.0;
            }
            self.snap_piezo_lp += snap_a * (pz - self.snap_piezo_lp);
            pz += snap_piezo * (pz - self.snap_piezo_lp);
            snap_piezo = decay_snap(snap_piezo);
            let pz_out = flush(pz * gain);
            self.piezo_buf[i] = pz_out;
            block_peak = block_peak.max(pz_out.abs());
            let mut y = self.output.process(g_mag * sum + g_pz * pz);
            if !y.is_finite() {
                // Never stay silent: clear the tone stage and go on.
                self.output.reset();
                y = 0.0;
            }
            let y = flush(y);
            block_peak = block_peak.max(y.abs());
            main[i] = y;
        }
        if self.snap_piezo_lp.abs() < 1.0e-20 {
            self.snap_piezo_lp = 0.0;
        }
        // Per-string outputs carry the same calibration gain (no tone shaping or limiting).
        for s in 0..self.n {
            for x in self.string_buf[s][..frames].iter_mut() {
                let v = flush(*x * gain);
                *x = v;
                block_peak = block_peak.max(v.abs());
            }
        }
        // Once the strings are silent and the filters have rung out, stop processing and clear
        // the filters so they never decay into subnormal numbers.
        if self.bank.is_silent() && block_peak < QUIET_LEVEL {
            self.pickups.reset();
            self.piezo.reset();
            self.output.reset();
            self.quiet = true;
        }
        self.last_frames = frames;
        frames
    }

    /// Vibrato is a control-rate LFO on tension: each block glides to the next LFO value.
    /// A plucked string is stretched by its own swing, so it starts sharp and settles as it
    /// decays. Thin plain strings stretch least.
    fn start_glide(&mut self, s: usize, velocity: f32) {
        let def = &self.inst.strings[s];
        let thin = ((def.gauge_in * 25.4 - 0.2) / 0.2).clamp(0.15, 1.0);
        let string = if def.wound { 1.0 } else { thin };
        let cents = self.inst.pluck_glide_cents
            * self.settings.pitch_glide
            * velocity.clamp(0.0, 1.0)
            * string;
        if cents > self.glide_cents[s] {
            self.glide_cents[s] = cents;
            self.glide_applied_cents[s] = cents;
            self.apply_tension(s, Glide::ms(0.0));
        }
    }

    fn update_glide(&mut self, frames: usize) {
        let dt = frames as f32 / self.fs;
        let k = (-dt / GLIDE_SETTLE_S).exp();
        for s in 0..self.n {
            if self.glide_cents[s] == 0.0 {
                continue;
            }
            let mut c = self.glide_cents[s] * k;
            if c < GLIDE_END_CENTS {
                c = 0.0;
            }
            self.glide_cents[s] = c;
            // The bank redesigns its filters on every change: follow in small steps.
            if c == 0.0 || (self.glide_applied_cents[s] - c).abs() >= GLIDE_STEP_CENTS {
                self.glide_applied_cents[s] = c;
                self.apply_tension(s, Glide::ms(GLIDE_STEP_MS));
            }
        }
    }

    fn update_vibrato(&mut self, frames: usize) {
        let active = self.vib_depth > 0.0;
        if !active && self.vib[..self.n].iter().all(|&v| v == 0.0) {
            self.vib_phase = 0.0;
            return;
        }
        let dt = frames as f32 / self.fs;
        self.vib_phase = (self.vib_phase + dt * self.settings.vibrato_rate_hz).fract();
        let lfo = (self.vib_phase * std::f32::consts::TAU).sin();
        let glide = Glide::ms(dt * 1000.0);
        let open_too = self.settings.performer.bend_open_strings;
        for s in 0..self.n {
            let fretted = self.performer.sounding(s).is_some_and(|f| f > 0.0 || open_too);
            // Vibrato is one-sided (pitch only rises), like pushing the string across the fret.
            let target = if active && fretted { self.vib_depth * 0.5 * (1.0 + lfo) } else { 0.0 };
            if target != self.vib[s] {
                self.vib[s] = target;
                self.apply_tension(s, glide);
            }
        }
    }

    /// Render `out.len()` frames of the main output.
    pub fn render(&mut self, out: &mut [f32]) {
        let mut pos = 0;
        while pos < out.len() {
            pos += self.render_block(&mut out[pos..]);
        }
    }

    /// Per-string output of the last rendered block (calibrated, before tone shaping).
    pub fn string_output(&self, s: usize) -> &[f32] {
        &self.string_buf[s][..self.last_frames]
    }

    /// Piezo output of the last rendered block (calibrated like the per-string outputs).
    pub fn piezo_output(&self) -> &[f32] {
        &self.piezo_buf[..self.last_frames]
    }

    /// True when nothing is sounding.
    pub fn is_silent(&self) -> bool {
        self.bank.is_silent()
    }
}

/// Output level (linear) below which a silent bank counts as fully quiet (-140 dBFS).
const QUIET_LEVEL: f32 = 1.0e-7;

/// Replace values too small to matter with zero (keeps subnormals out of the output), and
/// anything not finite too.
#[inline]
fn flush(x: f32) -> f32 {
    if x.is_finite() && x.abs() >= 1.0e-15 { x } else { 0.0 }
}

fn count_magnetic(inst: &InstrumentDef) -> usize {
    inst.pickups.iter().filter(|p| p.kind != wingfret_instrument::PickupKind::Piezo).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wren() -> InstrumentDef {
        wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap().def
    }

    #[test]
    fn note_on_makes_sound_and_note_off_mutes() {
        let mut e = Engine::new(wren(), 48_000.0);
        let mut buf = vec![0.0f32; 4800];
        e.render(&mut buf);
        assert!(buf.iter().all(|&x| x == 0.0));
        e.handle(InputEvent::NoteOn { channel: 0, key: 52, velocity: 0.8, voice_id: None });
        e.render(&mut buf);
        let peak = buf.iter().fold(0.0f32, |a, &x| a.max(x.abs()));
        assert!(peak > 0.01, "peak {peak}");
        e.handle(InputEvent::NoteOff { channel: 0, key: 52, voice_id: None });
        for _ in 0..20 {
            e.render(&mut buf);
        }
        let tail = buf.iter().fold(0.0f32, |a, &x| a.max(x.abs()));
        assert!(tail < peak * 1e-3, "tail {tail} vs peak {peak}");
    }

    #[test]
    fn humanized_short_repeated_notes_never_hang() {
        let mut e = Engine::new(wren(), 48_000.0);
        let mut s = *e.settings();
        s.humanize = 1.0;
        e.set_settings(&s);
        let mut buf = vec![0.0f32; 480];
        for k in 0..20 {
            let off_pos = if k % 2 == 0 { 240 } else { 120 };
            e.queue(0, InputEvent::NoteOn { channel: 0, key: 57, velocity: 0.8, voice_id: None });
            e.queue(off_pos, InputEvent::NoteOff { channel: 0, key: 57, voice_id: None });
            e.render(&mut buf);
        }
        // After the last note-off, no string may remain held or ringing.
        for _ in 0..10 {
            e.render(&mut buf);
        }
        let v = e.view();
        assert!(v.held.iter().all(|&h| !h), "hung note: {:?}", v.held);
        assert!(v.frets.iter().all(|f| f.is_none()), "still ringing: {:?}", v.frets);
    }

    #[test]
    fn string_outputs_sum_to_main_before_shaping() {
        let mut e = Engine::new(wren(), 48_000.0);
        e.handle(InputEvent::NoteOn { channel: 0, key: 45, velocity: 0.5, voice_id: None });
        e.handle(InputEvent::NoteOn { channel: 0, key: 64, velocity: 0.5, voice_id: None });
        let mut buf = vec![0.0f32; 64];
        e.render_block(&mut buf);
        let s: f32 = (0..6).map(|s| e.string_output(s)[40]).sum();
        assert!((s - buf[40]).abs() < 1e-4, "{s} vs {}", buf[40]);
    }
}
