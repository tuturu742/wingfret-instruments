//! The complete instrument without any plugin framework: performer, string bank, pickups and
//! output stage. The plugin shell and the offline tools both drive this.
//!
//! Construction allocates; everything else is real-time safe.

use crate::event::{EventBuf, InputEvent, LegatoKind, PerformanceEvent, ReleaseMode};
use crate::performer::{FingeringView, Performer, PerformerSettings, slide_ms};
use crate::scheduler::{Flush, Scheduler};
use wingfret_core::output::{OutputSettings, OutputStage};
use wingfret_core::pickup::{PICKUP_BLOCK, PickupSettings, PickupStage, Selector};
use wingfret_core::{
    BankOutput, Capacity, Damping, Excitation, ExcitationKind, Glide, Stop, StringBank, Taps,
    WaveguideBank,
};
use wingfret_instrument::{InstrumentDef, MAX_PICKUPS, MAX_STRINGS};

/// Glide used when a per-string detune setting changes.
const DETUNE_GLIDE_MS: f32 = 20.0;
/// Hammer-on strength relative to the note velocity.
const HAMMER_LEVEL: f32 = 0.35;
/// Events handled per batch (events due at the same sample).
const BATCH: usize = 64;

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
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            performer: PerformerSettings::default(),
            pickups: PickupRoles::default(),
            output: OutputSettings::default(),
            reference_hz: 440.0,
            capo: 0.0,
            pick_position_m: 0.11,
            pick_hardness: 0.7,
            release_mute: 0.85,
            idle_mute: true,
            damping: 0.0,
            string_level: [1.0; MAX_STRINGS],
            string_damping: [0.0; MAX_STRINGS],
            string_detune_cents: [0.0; MAX_STRINGS],
            vibrato_rate_hz: 5.5,
            hand_lock: None,
        }
    }
}

/// The instrument.
pub struct Engine {
    inst: InstrumentDef,
    fs: f32,
    n: usize,
    bank: WaveguideBank,
    bank_out: BankOutput,
    taps: Taps,
    pickups: PickupStage,
    output: OutputStage,
    performer: Performer,
    events: EventBuf,
    settings: EngineSettings,
    bend: [f32; MAX_STRINGS],
    /// Vibrato offset currently applied, semitones.
    vib: [f32; MAX_STRINGS],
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
}

impl Engine {
    /// Build an engine for `inst` at `fs`. Allocates; not real-time safe.
    pub fn new(inst: InstrumentDef, fs: f32) -> Self {
        let caps = Capacity::for_rate(PICKUP_BLOCK, fs);
        let mut bank = WaveguideBank::new();
        bank.prepare(fs, &caps);
        bank.set_instrument(&inst);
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
            events: EventBuf::default(),
            settings,
            bend: [0.0; MAX_STRINGS],
            vib: [0.0; MAX_STRINGS],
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
        };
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

    pub fn bank(&self) -> &WaveguideBank {
        &self.bank
    }

    /// Silence everything and clear filter state.
    pub fn reset(&mut self) {
        self.scheduler.flush(self.clock, Flush::All);
        self.events.clear();
        self.performer.handle(InputEvent::AllNotesOff, &mut self.events);
        self.events.clear();
        for s in 0..self.n {
            self.bank.reset(s);
            self.bend[s] = 0.0;
            self.vib[s] = 0.0;
        }
        self.vib_depth = 0.0;
        self.pickups.reset();
        self.output.reset();
        self.apply_all_settings();
    }

    fn apply_all_settings(&mut self) {
        let s = self.settings;
        self.bank.set_reference_pitch(s.reference_hz);
        self.bank.set_capo(s.capo);
        self.events.clear();
        self.performer.set_settings(s.performer, &mut self.events);
        self.apply_events();
        self.performer.set_hand_lock(s.hand_lock);
        self.output.configure(&s.output);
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
        if new.reference_hz != old.reference_hz {
            self.bank.set_reference_pitch(new.reference_hz);
        }
        if new.capo != old.capo {
            self.bank.set_capo(new.capo);
        }
        if new.performer != old.performer {
            if new.performer.mode != old.performer.mode {
                self.events.clear();
                self.performer.handle(InputEvent::AllNotesOff, &mut self.events);
                self.apply_events();
            }
            self.performer.set_settings(new.performer, &mut self.events);
            self.apply_events();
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
        self.quiet = false;
        self.events.clear();
        self.performer.handle_batch(evs, &mut self.events);
        self.apply_events();
    }

    /// Queue an event `offset` samples after the start of the next rendered frame. Events are
    /// dispatched sample-accurately by [`Engine::render_block`]. Returns false if the queue is full.
    pub fn queue(&mut self, offset: u32, ev: InputEvent) -> bool {
        if matches!(ev, InputEvent::AllNotesOff) {
            self.scheduler.flush(self.clock, Flush::All);
        }
        self.scheduler.push(self.clock + offset as u64, ev)
    }

    /// The host transport jumped, looped or stopped: drop queued future notes (note-offs still
    /// happen).
    pub fn transport_jump(&mut self) {
        self.scheduler.flush(self.clock, Flush::Resync);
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
        let semis = self.bend[s] + self.vib[s] + self.settings.string_detune_cents[s] * 0.01;
        self.bank.set_tension(s, (semis / 12.0).exp2(), glide);
    }

    fn apply_events(&mut self) {
        for i in 0..self.events.len() {
            let ev = self.events.as_slice()[i];
            match ev {
                PerformanceEvent::Pluck { string, position, velocity } => {
                    let s = string as usize;
                    self.fret[s] = position;
                    self.bank.set_stop(s, Stop::fret(position), Glide::INSTANT);
                    self.bend[s] = 0.0;
                    self.apply_tension(s, Glide::INSTANT);
                    self.bank.set_idle_damping(s, false);
                    let e = Excitation {
                        position_m: self.settings.pick_position_m,
                        velocity,
                        kind: ExcitationKind::Pick { stiffness: self.settings.pick_hardness },
                        contact_ms: 1.0,
                    };
                    self.bank.excite(s, &e);
                    self.pickups.string_excited(s);
                }
                PerformanceEvent::Release { string, mode } => {
                    let s = string as usize;
                    let amount = match mode {
                        ReleaseMode::Mute => self.settings.release_mute,
                        ReleaseMode::Choke => 1.0,
                    };
                    self.bank.damp(s, &Damping { amount });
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
                            self.bank.set_stop(s, Stop::fret(position), Glide::INSTANT);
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
                            self.bank.set_stop(s, Stop::fret(position), Glide::INSTANT);
                            // An instant length change remaps the waves under the pickup.
                            self.pickups.string_excited(s);
                        }
                        LegatoKind::Slide => {
                            // Fret by fret on a fretted neck; a smooth glide when fretless.
                            let ms = slide_ms(position - from);
                            let glide = if self.inst.fret_count == 0 {
                                Glide::ms(ms)
                            } else {
                                Glide::stepped(ms)
                            };
                            self.bank.set_stop(s, Stop::fret(position), glide);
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
        self.events.clear();
    }

    /// Render up to [`PICKUP_BLOCK`] frames of the main (mono) output into `main`. Returns the
    /// number of frames rendered; per-string signals for those frames are then available from
    /// [`Engine::string_output`].
    pub fn render_block(&mut self, main: &mut [f32]) -> usize {
        // Dispatch events due now, then render up to the next queued event.
        loop {
            let n = self.scheduler.pop_due(self.clock, &mut self.batch);
            if n == 0 {
                break;
            }
            let batch = self.batch;
            self.handle_batch(&batch[..n]);
        }
        let mut frames = main.len().min(PICKUP_BLOCK);
        if let Some(t) = self.scheduler.next_time() {
            frames = frames.min((t - self.clock) as usize);
        }
        if frames == 0 {
            return 0;
        }
        self.clock += frames as u64;
        self.performer.tick(frames as f64 * 1000.0 / self.fs as f64);
        self.update_vibrato(frames);
        if self.quiet && self.bank.is_silent() {
            main[..frames].fill(0.0);
            for s in 0..self.n {
                self.string_buf[s][..frames].fill(0.0);
            }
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
        for s in 0..self.n {
            let lvl = self.settings.string_level[s];
            for x in self.string_buf[s][..frames].iter_mut() {
                *x *= lvl;
            }
        }
        let mut block_peak = 0.0f32;
        for i in 0..frames {
            let mut sum = 0.0;
            for s in 0..self.n {
                sum += self.string_buf[s][i];
            }
            let y = flush(self.output.process(sum));
            block_peak = block_peak.max(y.abs());
            main[i] = y;
        }
        // Per-string outputs carry the same calibration gain (no tone shaping or limiting).
        for s in 0..self.n {
            for x in self.string_buf[s][..frames].iter_mut() {
                *x = flush(*x * gain);
            }
        }
        // Once the strings are silent and the filters have rung out, stop processing and clear
        // the filters so they never decay into subnormal numbers.
        if self.bank.is_silent() && block_peak < QUIET_LEVEL {
            self.pickups.reset();
            self.output.reset();
            self.quiet = true;
        }
        self.last_frames = frames;
        frames
    }

    /// Vibrato is a control-rate LFO on tension: each block glides to the next LFO value.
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

    /// True when nothing is sounding.
    pub fn is_silent(&self) -> bool {
        self.bank.is_silent()
    }
}

/// Output level (linear) below which a silent bank counts as fully quiet (-140 dBFS).
const QUIET_LEVEL: f32 = 1.0e-7;

/// Replace values too small to matter with zero (keeps subnormals out of the output).
#[inline]
fn flush(x: f32) -> f32 {
    if x.abs() < 1.0e-15 { 0.0 } else { x }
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
