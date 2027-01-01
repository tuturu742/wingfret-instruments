//! Wingfret plugin shell (CLAP + VST3): two entries, Wingfret Guitars and Wingfret Bass, from one
//! library. They differ only in their instrument list and some defaults ([`Entry`]).
//!
//! Thin by design: framework code lives only in this crate. All sound and performance logic is in
//! `wingfret_perform::Engine`, which the offline tools drive too.

pub mod art;
pub mod editor;
mod finish;
mod ir;
pub mod palette;
mod params;
pub mod preset_files;
pub mod presets;
pub mod shared;
pub mod state;
mod swap;

use ir::CabUpdate;
use nice_plug::editor::dpi::LogicalSize;
use nice_plug::midi::Channel;
use nice_plug::prelude::*;
use nice_plug_egui::{EguiEditor, EguiEditorState, EguiNiceSettings, RepaintNotifier};
use shared::Shared;
use std::marker::PhantomData;
use std::sync::Arc;
use swap::{Builder, Built, EngineSwap, Handover};
use wingfret_core::rig::Rig;
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};
use wingfret_perform::{Engine, FingeringView, InputEvent};

pub use params::{CabParam, EntryDefaults, WingfretParams};

/// Instrument files shipped inside the plugin.
pub const WREN_TOML: &str = include_str!("../../../instruments/wren.toml");
pub const KESTREL_TOML: &str = include_str!("../../../instruments/kestrel.toml");
pub const NOCTULE_TOML: &str = include_str!("../../../instruments/noctule.toml");
pub const TAWNY_TOML: &str = include_str!("../../../instruments/tawny.toml");
pub const VESPER_TOML: &str = include_str!("../../../instruments/vesper.toml");
pub const SWIFT_TOML: &str = include_str!("../../../instruments/swift.toml");
pub const ROOK_TOML: &str = include_str!("../../../instruments/rook.toml");
pub const LINNET_TOML: &str = include_str!("../../../instruments/linnet.toml");
pub const SEROTINE_TOML: &str = include_str!("../../../instruments/serotine.toml");

/// One plugin entry.
pub trait Entry: 'static + Send + Sync {
    const NAME: &'static str;
    const CLAP_ID: &'static str;
    const VST3_ID: [u8; 16];
    const DEFAULTS: EntryDefaults;
    /// Instrument files in selector order (their names are `DEFAULTS.instruments`).
    const INSTRUMENTS: &'static [&'static str];
    /// Which factory presets this entry shows.
    const PRESETS: presets::PresetEntry;
    const WINDOW_W: f32;
}

pub struct Guitars;
pub struct Bass;

impl Entry for Guitars {
    const NAME: &'static str = "Wingfret Guitars";
    // The M1 IDs: projects saved since then keep loading.
    const CLAP_ID: &'static str = "io.github.wingfret.guitars";
    const VST3_ID: [u8; 16] = *b"WingfretGuitars1";
    const DEFAULTS: EntryDefaults = EntryDefaults::GUITARS;
    const INSTRUMENTS: &'static [&'static str] =
        &[WREN_TOML, KESTREL_TOML, NOCTULE_TOML, SWIFT_TOML, ROOK_TOML, LINNET_TOML];
    const PRESETS: presets::PresetEntry = presets::PresetEntry::Guitars;
    const WINDOW_W: f32 = editor::WINDOW_W;
}

impl Entry for Bass {
    const NAME: &'static str = "Wingfret Bass";
    const CLAP_ID: &'static str = "io.github.wingfret.bass";
    const VST3_ID: [u8; 16] = *b"WingfretBass0001";
    const DEFAULTS: EntryDefaults = EntryDefaults::BASS;
    const INSTRUMENTS: &'static [&'static str] = &[TAWNY_TOML, VESPER_TOML, SEROTINE_TOML];
    const PRESETS: presets::PresetEntry = presets::PresetEntry::Bass;
    const WINDOW_W: f32 = editor::BASS_WINDOW_W;
}

pub type WingfretGuitars = Wingfret<Guitars>;
pub type WingfretBass = Wingfret<Bass>;

/// Auxiliary outputs: one per string, then the piezo pickup.
/// Click-to-play: velocity of a clicked note, and the shortest time it sounds.
const AUDITION_VELOCITY: f32 = 0.75;
const AUDITION_MIN_S: f32 = 0.3;

const AUX_PORTS: usize = MAX_STRINGS + 1;
const AUX_PORT_NAMES: [&str; AUX_PORTS] = [
    "String 1",
    "String 2",
    "String 3",
    "String 4",
    "String 5",
    "String 6",
    "String 7",
    "String 8",
    "String 9",
    "String 10",
    "String 11",
    "String 12",
    "Piezo",
];

const MONO: NonZeroU32 = new_nonzero_u32(1);

/// The first built-in instrument of the guitar entry.
pub fn builtin_instrument() -> InstrumentDef {
    parse_builtin(WREN_TOML)
}

fn parse_builtin(toml: &str) -> InstrumentDef {
    wingfret_instrument::parse(toml).expect("built-in instrument is valid").def
}

pub struct Wingfret<E: Entry> {
    params: Arc<WingfretParams>,
    /// The instrument this instance plays (from the saved state) and its selector index.
    instrument: InstrumentDef,
    index: usize,
    /// Instrument index of an engine being built in the background.
    pending: Option<usize>,
    engine: Option<Box<Built>>,
    swap: Arc<EngineSwap>,
    /// Built-in amp and cabinet, after the DI (created at activation).
    rig: Option<Rig>,
    /// User cabinets loaded off the audio thread.
    cabs: Arc<Handover<CabUpdate>>,
    /// Right channel for the rig when the host gives a mono output.
    scratch: Vec<f32>,
    builder: Builder,
    sample_rate: f32,
    shared: Arc<Shared>,
    editor_state: Arc<EguiEditorState>,
    repaint: RepaintNotifier,
    last_view: Option<(FingeringView, u32, u32)>,
    /// Click-to-play: the last press handled, and the string still sounding with how long it
    /// has sounded (samples).
    audition_seen: Option<u16>,
    audition_held: Option<(u16, usize, u32)>,
    /// Transport position expected at the start of the next block (to detect jumps and loops).
    expected_pos: Option<i64>,
    was_playing: bool,
    /// Lookahead in use since the last latency notification.
    active_lookahead_ms: f32,
    /// Generation of the current activation; background engine builds from older generations are
    /// discarded.
    build_gen: u64,
    /// How many times the host had set the saved state and the user IR path when they were
    /// last applied (a project or preset load, undo, A/B: the instrument and IR follow).
    state_sets: u32,
    ir_sets: u32,
    installed_ir: u32,
    _entry: PhantomData<E>,
}

impl<E: Entry> Default for Wingfret<E> {
    fn default() -> Self {
        let params = Arc::new(WingfretParams::new(&E::DEFAULTS));
        let shared = Arc::new(Shared::default());
        let swap = Arc::new(EngineSwap::default());
        let cabs = Arc::new(Handover::<CabUpdate>::default());
        let builder = {
            let params = params.clone();
            let (ir_params, ir_shared, ir_cabs) = (params.clone(), shared.clone(), cabs.clone());
            Builder::spawn(
                swap.clone(),
                move |index, sample_rate, generation| {
                    let index = index.min(E::INSTRUMENTS.len() - 1);
                    let def = resolve_instrument::<E>(&params, index);
                    let mut engine = Engine::new(def.clone(), sample_rate);
                    engine.set_settings(&params.settings());
                    Box::new(Built { index, generation, engine, def })
                },
                move || {
                    ir_cabs.collect();
                    let rate = ir_shared.rate();
                    if rate > 0.0 && !ir_shared.ir_is_loaded(rate) {
                        let generation = ir_shared.ir_generation();
                        ir_shared.set_ir_loaded(generation, rate);
                        let path = ir_params.user_ir.read().map(|p| p.clone()).unwrap_or_default();
                        let (update, status) = CabUpdate::load(&path, rate, generation);
                        if generation == ir_shared.ir_generation() && rate == ir_shared.rate() {
                            ir_cabs.offer(Box::new(update));
                            ir_shared.set_ir_status(status);
                        }
                    }
                },
            )
        };
        Self {
            params,
            instrument: parse_builtin(E::INSTRUMENTS[0]),
            index: 0,
            pending: None,
            engine: None,
            swap,
            rig: None,
            cabs,
            scratch: Vec::new(),
            builder,
            sample_rate: 0.0,
            shared,
            editor_state: EguiEditorState::from_size(
                LogicalSize::new(E::WINDOW_W, editor::WINDOW_H),
                1.0,
            ),
            repaint: RepaintNotifier::new(),
            last_view: None,
            audition_seen: None,
            audition_held: None,
            expected_pos: None,
            was_playing: false,
            active_lookahead_ms: 0.0,
            build_gen: 0,
            state_sets: 0,
            ir_sets: 0,
            installed_ir: 0,
            _entry: PhantomData,
        }
    }
}

/// Convert a framework note event to an engine input event.
///
/// CLAP hosts may target an active voice by `voice_id` with wildcard `key = -1`. Those use
/// sentinel key `254` (distinct from MIDI `0..=127` and audition `255`) so `Performer` matches
/// strictly by `voice_id`.
fn to_input(ev: &NoteEvent<()>) -> Option<InputEvent> {
    const WILDCARD_KEY: u8 = 254;
    let ch = |c: &Channel| c.number().unwrap_or(0);
    Some(match *ev {
        NoteEvent::NoteOn { channel, key, velocity, voice_id, .. } => InputEvent::NoteOn {
            channel: ch(&channel),
            key: key.number()?,
            velocity,
            voice_id: voice_id.id(),
        },
        NoteEvent::NoteOff { channel, key, voice_id, .. } => {
            let vid = voice_id.id();
            let k = match (key.number(), vid) {
                (Some(k), _) => k,
                (None, Some(_)) => WILDCARD_KEY,
                (None, None) => return None,
            };
            InputEvent::NoteOff { channel: ch(&channel), key: k, voice_id: vid }
        }
        NoteEvent::Choke { channel, key, voice_id, .. } => match (key.number(), voice_id.id()) {
            (Some(k), vid) => InputEvent::Choke { channel: ch(&channel), key: k, voice_id: vid },
            (None, Some(vid)) => {
                InputEvent::Choke { channel: ch(&channel), key: WILDCARD_KEY, voice_id: Some(vid) }
            }
            (None, None) => InputEvent::AllNotesOff,
        },
        NoteEvent::PolyTuning { channel, key, voice_id, tuning, .. } => {
            let vid = voice_id.id();
            let k = match (key.number(), vid) {
                (Some(k), _) => k,
                (None, Some(_)) => WILDCARD_KEY,
                (None, None) => return None,
            };
            InputEvent::NoteTuning {
                channel: ch(&channel),
                key: k,
                voice_id: vid,
                semitones: tuning,
            }
        }
        NoteEvent::MidiPitchBend { channel, value, .. } => {
            // MIDI centre is 8192 of 16383. Hosts may also send exactly 0.5.
            let raw = value.clamp(0., 1.) * 16383. - 8192.;
            let value = if !value.is_finite() || raw.abs() <= 0.5 {
                0.
            } else if raw < 0. {
                raw / 8192.
            } else {
                raw / 8191.
            };
            InputEvent::PitchBend { channel, value }
        }
        NoteEvent::MidiChannelPressure { channel, pressure, .. } => {
            InputEvent::ChannelPressure { channel, value: pressure }
        }
        NoteEvent::MidiCC { channel, cc, value, .. } => InputEvent::Cc { channel, cc, value },
        _ => return None,
    })
}

/// The instrument for selector `index`: the copy saved with the project when it is that
/// instrument, else the built-in one. Updates the saved state to match. Not on the audio thread.
fn resolve_instrument<E: Entry>(params: &WingfretParams, index: usize) -> InstrumentDef {
    let loaded = params.state.read().map(|s| s.clone()).unwrap_or_default();
    let (state, def) = state::resolve(
        loaded.clone(),
        E::INSTRUMENTS[index],
        E::DEFAULTS.instruments[index],
        E::INSTRUMENTS[0],
    );
    // Written back only when nothing was written since it was read: the host may have loaded
    // another project in between, or the editor may have changed the tuning.
    if state != loaded {
        params.state.set_if_unchanged(&loaded, state);
    }
    def
}

impl<E: Entry> Wingfret<E> {
    fn wanted_index(&self) -> usize {
        (self.params.instrument.value().max(0) as usize).min(E::INSTRUMENTS.len() - 1)
    }
}

impl<E: Entry> Plugin for Wingfret<E> {
    const NAME: &'static str = E::NAME;
    const VENDOR: &'static str = "Wingfret";
    const URL: &'static str = env!("CARGO_PKG_REPOSITORY");
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: None,
            main_output_channels: NonZeroU32::new(2),
            aux_input_ports: &[],
            aux_output_ports: &[MONO; AUX_PORTS],
            names: PortNames {
                layout: Some("Stereo + per-string and piezo outputs"),
                main_input: None,
                main_output: Some("Main"),
                aux_inputs: &[],
                aux_outputs: &AUX_PORT_NAMES,
            },
        },
        AudioIOLayout {
            main_input_channels: None,
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: None,
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type Editor = EguiEditor<editor::Editor>;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        nice_plug_egui::create_egui_editor(
            self.editor_state.clone(),
            self.repaint.clone(),
            EguiNiceSettings { title: E::NAME.into(), ..Default::default() },
            editor::Editor::new(
                E::NAME.trim_start_matches("Wingfret "),
                self.params.clone(),
                self.shared.clone(),
                E::INSTRUMENTS,
                presets::factory(E::PRESETS),
                E::DEFAULTS.instruments,
            ),
        )
    }

    fn activate(
        &mut self,
        _layout: &AudioIOLayout,
        config: &BufferConfig,
        context: &mut impl ActivateContext<Self>,
    ) -> bool {
        if !(config.sample_rate > 0.0 && config.sample_rate <= 768_000.0) {
            return false;
        }
        // Runs after a project's state was loaded: bring it up to date and load its instrument.
        // The selector decides which instrument; the project's embedded copy of that instrument
        // file is used when it matches, so a project keeps the instrument it was made with.
        let index = self.wanted_index();
        self.state_sets = self.params.state.sets();
        let ir_sets_now = self.params.user_ir.sets();
        let ir_changed = ir_sets_now != self.ir_sets;
        self.ir_sets = ir_sets_now;
        let def = resolve_instrument::<E>(&self.params, index);
        if def != self.instrument || index != self.index {
            self.instrument = def;
            self.index = index;
            self.engine = None;
        }
        // A build started before deactivation is for the old state: cancel and drop it.
        self.pending = None;
        self.build_gen = self.builder.cancel();
        self.swap.collect();
        while let Some(b) = self.swap.take() {
            drop(b);
        }
        self.cabs.collect();
        while let Some(c) = self.cabs.take() {
            drop(c);
        }
        self.sample_rate = config.sample_rate;
        // The rig (built-in cabinets) and the user IR for this rate, loaded here so even an
        // offline render starts with them; the builder thread takes over later changes.
        let need_rig = self.rig.is_none() || self.shared.rate() != config.sample_rate;
        if need_rig {
            self.rig = Some(Rig::new(config.sample_rate));
        }
        if need_rig || ir_changed || self.installed_ir != self.shared.ir_generation() {
            // Invalidate any in-flight build, even at the same sample rate.
            self.shared.request_ir_load();
            let generation = self.shared.ir_generation();
            self.shared.set_ir_loaded(generation, config.sample_rate);
            let path = self.params.user_ir.read().map(|p| p.clone()).unwrap_or_default();
            if let Some(rig) = self.rig.as_mut() {
                let (mut update, status) = CabUpdate::load(&path, config.sample_rate, generation);
                update.install(rig, config.sample_rate, generation);
                self.installed_ir = generation;
                self.shared.set_ir_status(status);
            }
        }
        self.shared.set_rate(config.sample_rate);
        self.scratch = vec![0.0; config.max_buffer_size as usize];
        let rebuild =
            self.engine.as_ref().is_none_or(|b| b.engine.sample_rate() != config.sample_rate);
        if rebuild {
            let engine = Engine::new(self.instrument.clone(), config.sample_rate);
            let def = self.instrument.clone();
            self.engine = Some(Box::new(Built { index, generation: self.build_gen, engine, def }));
        }
        if let Some(b) = self.engine.as_mut() {
            let settings = self.params.settings();
            self.active_lookahead_ms = settings.lookahead_ms;
            b.engine.set_settings(&settings);
            context.set_latency_samples(b.engine.latency_samples());
        }
        true
    }

    fn reset(&mut self) {
        if let Some(b) = self.engine.as_mut() {
            b.engine.reset();
        }
        if let Some(r) = self.rig.as_mut() {
            r.reset();
        }
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        // Instrument switching: build the new engine in the background, swap it in when ready.
        let want = self.wanted_index();
        if let Some(mut new) = self.swap.take() {
            if new.generation == self.build_gen && new.engine.sample_rate() == self.sample_rate {
                self.index = new.index;
                // The new engine's instrument becomes this instance's; the old one moves into
                // the new box (dropped with it later, never here: freeing is not real-time safe).
                std::mem::swap(&mut self.instrument, &mut new.def);
                if let Some(old) = self.engine.replace(new) {
                    // Dropped by the builder thread.
                    self.swap.retire(old);
                }
                self.last_view = None;
                self.pending = None;
            } else {
                self.swap.retire(new);
            }
        }
        // The host loaded a project or preset (or undid, or switched A/B) while running: build
        // the instrument it saved, and load its IR. nice-plug does not activate the plugin again
        // after a state load, so this cannot wait for `activate`.
        let state_sets = self.params.state.sets();
        let reload = state_sets != self.state_sets;
        self.state_sets = state_sets;
        let ir_sets = self.params.user_ir.sets();
        if ir_sets != self.ir_sets {
            self.ir_sets = ir_sets;
            self.shared.request_ir_load();
        }
        if reload || (want != self.index && self.pending != Some(want)) {
            self.pending = Some(want);
            self.builder.request(want, self.sample_rate);
        }
        let Some(built) = self.engine.as_mut() else {
            return ProcessStatus::Error("not activated");
        };
        let engine = &mut built.engine;
        let settings = self.params.settings();
        engine.set_settings(&settings);
        if settings.lookahead_ms != self.active_lookahead_ms {
            self.active_lookahead_ms = settings.lookahead_ms;
            // Updates the wrapper's reported latency immediately (required for VST3) and notifies
            // the host (CLAP requests a restart, VST3 fires kLatencyChanged).
            context.set_latency_samples(engine.latency_samples());
        }

        let frames = buffer.samples();

        // Transport stop, jump or loop: drop queued future notes (none are queued in live mode
        // yet; strums and humanising will queue ahead).
        let t = context.transport();
        let pos_now = t.pos_samples();
        // A jump is a move of more than a millisecond: hosts with varispeed or rounding in their
        // sample position drift by a sample or two, and a false jump drops queued notes.
        let tolerance = (t.sample_rate as f64 * 0.001).max(2.0) as i64;
        let jumped = match (self.expected_pos, pos_now) {
            (Some(e), Some(p)) => t.playing && self.was_playing && (e - p).abs() > tolerance,
            _ => false,
        };
        if jumped || (self.was_playing && !t.playing) {
            engine.transport_jump();
        }
        self.was_playing = t.playing;
        self.expected_pos = pos_now.map(|p| p + if t.playing { frames as i64 } else { 0 });

        // Song position seeds the humaniser: the same note at the same beat gets the same
        // variation, however playback started.
        let song = match (t.pos_beats(), t.tempo) {
            (Some(beats), Some(bpm))
                if t.playing && beats.is_finite() && bpm.is_finite() && bpm > 0.0 =>
            {
                Some((beats, t.sample_rate as f64 * 60.0 / bpm))
            }
            _ => None,
        };
        engine.set_transport(song);

        // Click-to-play from the instrument window: a press plays at once; the release mutes,
        // but not before the note has sounded a moment (a quick click is still heard).
        let (press, released) = self.shared.audition();
        if let Some(a) = press
            && self.audition_seen != Some(a.seq)
        {
            self.audition_seen = Some(a.seq);
            let next_s = a.string as usize;
            if let Some((_, prev_s, _)) = self.audition_held
                && prev_s != next_s
            {
                engine.audition(prev_s, None, 0.0);
            }
            engine.audition(next_s, Some(a.fret as f32), AUDITION_VELOCITY);
            self.audition_held = Some((a.seq, next_s, 0));
        }
        if let Some((seq, s, age)) = self.audition_held {
            let min = (AUDITION_MIN_S * self.sample_rate) as u32;
            if released == seq && age >= min {
                engine.audition(s, None, 0.0);
                self.audition_held = None;
            } else {
                self.audition_held = Some((seq, s, age.saturating_add(frames as u32)));
            }
        }

        // Queue the block's events; the engine dispatches them at their sample.
        while let Some(ev) = context.next_event() {
            if let Some(input) = to_input(&ev) {
                engine.queue(ev.timing(), input);
            }
        }

        let outs = buffer.as_slice();
        let n_strings = engine.string_count();
        let mut pos = 0;
        while pos < frames {
            let (first, rest) = outs.split_at_mut(1);
            let done = engine.render_block(&mut first[0][pos..frames]);
            for ch in rest.iter_mut() {
                ch[pos..pos + done].copy_from_slice(&first[0][pos..pos + done]);
            }
            for (s, port) in aux.outputs.iter_mut().enumerate() {
                for ch in port.as_slice().iter_mut() {
                    if s == MAX_STRINGS {
                        ch[pos..pos + done].copy_from_slice(engine.piezo_output());
                    } else if s < n_strings {
                        ch[pos..pos + done].copy_from_slice(engine.string_output(s));
                    } else {
                        ch[pos..pos + done].fill(0.0);
                    }
                }
            }
            pos += done;
        }

        // Built-in amp and cabinet. A new user cabinet is swapped in here; the old one goes back
        // to the builder thread to be dropped.
        if let Some(rig) = self.rig.as_mut() {
            if let Some(mut update) = self.cabs.take() {
                let generation = self.shared.ir_generation();
                if update.install(rig, self.sample_rate, generation) {
                    self.installed_ir = generation;
                }
                self.cabs.retire(update);
            }
            rig.configure(&self.params.rig_settings());
            match outs {
                [left, right, ..] => rig.process(&mut left[..frames], &mut right[..frames]),
                [mono] => {
                    let chunk = self.scratch.len();
                    if chunk > 0 {
                        let mut off = 0;
                        while off < frames {
                            let n = (frames - off).min(chunk);
                            rig.process(&mut mono[off..off + n], &mut self.scratch[..n]);
                            off += n;
                        }
                    }
                }
                [] => {}
            }
        }

        // Publish the fingering for the fretboard view.
        let view = engine.view();
        let perf = engine.performer();
        let snapshot = (view, perf.dropped, perf.out_of_range);
        if self.last_view != Some(snapshot) {
            self.shared.publish(&view, perf.dropped, perf.out_of_range);
            self.last_view = Some(snapshot);
            if self.editor_state.is_open() {
                self.repaint.request_repaint();
            }
        }
        ProcessStatus::Normal
    }
}

impl<E: Entry> ClapPlugin for Wingfret<E> {
    const CLAP_ID: &'static str = E::CLAP_ID;
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Physically modelled guitar and bass");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::Instrument,
        ClapFeature::Synthesizer,
        ClapFeature::Stereo,
        ClapFeature::Mono,
    ];
}

impl<E: Entry> Vst3Plugin for Wingfret<E> {
    const VST3_CLASS_ID: [u8; 16] = E::VST3_ID;
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Instrument, Vst3SubCategory::Synth, Vst3SubCategory::Stereo];
}

nice_export_clap!(WingfretGuitars, WingfretBass);
nice_export_vst3!(WingfretGuitars, WingfretBass);

#[cfg(test)]
mod tests {
    use super::*;

    fn check<E: Entry>() {
        assert_eq!(E::INSTRUMENTS.len(), E::DEFAULTS.instruments.len());
        assert!(E::INSTRUMENTS.len() >= 2, "a one-choice selector has an empty range");
        for (toml, name) in E::INSTRUMENTS.iter().zip(E::DEFAULTS.instruments) {
            let l = wingfret_instrument::parse(toml).unwrap();
            assert!(l.warnings.is_empty(), "{name}: {:?}", l.warnings);
            assert_eq!(l.def.name, *name);
            // Keyswitches (articulations, then stroke keys) stay below the lowest string.
            let lowest = l.def.strings.iter().map(|s| s.note).fold(f32::MAX, f32::min);
            let top = E::DEFAULTS.keyswitch_base as f32
                + wingfret_perform::Articulation::KEYSWITCHES.len() as f32
                + 4.0;
            assert!(top <= lowest, "{name}: keyswitches reach {top}, lowest note {lowest}");
        }
    }

    #[test]
    fn pitch_wheel_maps_midi_center_and_both_limits_exactly() {
        for (lo, hi, expected) in [(0, 0, -1.), (0, 64, 0.), (127, 127, 1.)] {
            let event = NoteEvent::from_midi(0, &[0xe3, lo, hi]).unwrap();
            let Some(InputEvent::PitchBend { channel: 3, value }) = to_input(&event) else {
                panic!()
            };
            assert_eq!(value, expected);
        }
    }

    #[test]
    fn entries_match_their_instrument_files() {
        check::<Guitars>();
        check::<Bass>();
    }

    #[test]
    fn exported_classes_match_the_registry() {
        use wingfret_registry::{BASS, Class, ELECTRIC, GUITARS};

        fn check_class<P: ClapPlugin + Vst3Plugin>(identity: Class) {
            assert_eq!(P::NAME, identity.name);
            assert_eq!(P::VENDOR, ELECTRIC.vendor);
            assert_eq!(P::CLAP_ID, identity.clap_id);
            assert_eq!(P::VST3_CLASS_ID, identity.vst3_id);
            assert_eq!(state::STATE_VERSION, identity.state_version);
            assert_eq!(P::NAME, identity.preset_dir);
        }

        assert_eq!(env!("CARGO_PKG_NAME"), ELECTRIC.package);
        assert_eq!(ELECTRIC.classes, &[GUITARS, BASS]);
        check_class::<WingfretGuitars>(GUITARS);
        check_class::<WingfretBass>(BASS);
    }

    #[test]
    fn guitar_entry_keeps_its_ids() {
        assert_eq!(Guitars::CLAP_ID, "io.github.wingfret.guitars");
        assert_eq!(&Guitars::VST3_ID, b"WingfretGuitars1");
        assert_ne!(Bass::CLAP_ID, Guitars::CLAP_ID);
        assert_ne!(Bass::VST3_ID, Guitars::VST3_ID);
    }

    #[test]
    fn clap_wildcard_key_with_voice_id_is_preserved() {
        use nice_plug::midi::{Key, VoiceID};
        let off = NoteEvent::NoteOff {
            timing: 0,
            voice_id: VoiceID::ID(42),
            channel: Channel::Number(0),
            key: Key::Wildcard,
            velocity: 0.0,
        };
        assert_eq!(
            to_input(&off),
            Some(InputEvent::NoteOff { channel: 0, key: 254, voice_id: Some(42) })
        );
        let choke = NoteEvent::Choke {
            timing: 0,
            voice_id: VoiceID::ID(42),
            channel: Channel::Number(0),
            key: Key::Wildcard,
        };
        assert_eq!(
            to_input(&choke),
            Some(InputEvent::Choke { channel: 0, key: 254, voice_id: Some(42) })
        );
        let choke_all = NoteEvent::Choke {
            timing: 0,
            voice_id: VoiceID::Wildcard,
            channel: Channel::Wildcard,
            key: Key::Wildcard,
        };
        assert_eq!(to_input(&choke_all), Some(InputEvent::AllNotesOff));
        let tune = NoteEvent::PolyTuning {
            timing: 0,
            voice_id: VoiceID::ID(42),
            channel: Channel::Number(0),
            key: Key::Wildcard,
            tuning: 1.5,
        };
        assert_eq!(
            to_input(&tune),
            Some(InputEvent::NoteTuning {
                channel: 0,
                key: 254,
                voice_id: Some(42),
                semitones: 1.5,
            })
        );
    }
}
