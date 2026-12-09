//! Wingfret plugin shell (CLAP + VST3): two entries, Wingfret Guitars and Wingfret Bass, from one
//! library. They differ only in their instrument list and some defaults ([`Entry`]).
//!
//! Thin by design: framework code lives only in this crate. All sound and performance logic is in
//! `wingfret_perform::Engine`, which the offline tools drive too.

pub mod editor;
mod params;
pub mod shared;
pub mod state;
mod swap;

use nice_plug::editor::dpi::LogicalSize;
use nice_plug::midi::Channel;
use nice_plug::prelude::*;
use nice_plug_egui::{EguiEditor, EguiEditorState, EguiNiceSettings, RepaintNotifier};
use shared::Shared;
use std::marker::PhantomData;
use std::sync::Arc;
use swap::{Built, EngineSwap};
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};
use wingfret_perform::{Engine, FingeringView, InputEvent};

pub use params::{EntryDefaults, WingfretParams};

/// Instrument files shipped inside the plugin.
pub const WREN_TOML: &str = include_str!("../../../instruments/wren.toml");
pub const KESTREL_TOML: &str = include_str!("../../../instruments/kestrel.toml");
pub const NOCTULE_TOML: &str = include_str!("../../../instruments/noctule.toml");
pub const TAWNY_TOML: &str = include_str!("../../../instruments/tawny.toml");
pub const VESPER_TOML: &str = include_str!("../../../instruments/vesper.toml");

/// One plugin entry.
pub trait Entry: 'static + Send + Sync {
    const NAME: &'static str;
    const CLAP_ID: &'static str;
    const VST3_ID: [u8; 16];
    const DEFAULTS: EntryDefaults;
    /// Instrument files in selector order (their names are `DEFAULTS.instruments`).
    const INSTRUMENTS: &'static [&'static str];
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
    const INSTRUMENTS: &'static [&'static str] = &[WREN_TOML, KESTREL_TOML, NOCTULE_TOML];
    const WINDOW_W: f32 = editor::WINDOW_W;
}

impl Entry for Bass {
    const NAME: &'static str = "Wingfret Bass";
    const CLAP_ID: &'static str = "io.github.wingfret.bass";
    const VST3_ID: [u8; 16] = *b"WingfretBass0001";
    const DEFAULTS: EntryDefaults = EntryDefaults::BASS;
    const INSTRUMENTS: &'static [&'static str] = &[TAWNY_TOML, VESPER_TOML];
    const WINDOW_W: f32 = editor::BASS_WINDOW_W;
}

pub type WingfretGuitars = Wingfret<Guitars>;
pub type WingfretBass = Wingfret<Bass>;

/// Work done off the audio thread.
pub enum Task {
    /// Build an engine for instrument `index` at `sample_rate` and offer it to the audio thread.
    Build { index: usize, sample_rate: f32 },
    /// Drop the engine the audio thread retired.
    Collect,
}

/// Names of the per-string outputs.
const STRING_PORT_NAMES: [&str; MAX_STRINGS] = [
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
    sample_rate: f32,
    shared: Arc<Shared>,
    editor_state: Arc<EguiEditorState>,
    repaint: RepaintNotifier,
    last_view: Option<FingeringView>,
    /// Transport position expected at the start of the next block (to detect jumps and loops).
    expected_pos: Option<i64>,
    was_playing: bool,
    /// Lookahead in use since the last activation: latency may only change in `activate`.
    active_lookahead_ms: f32,
    /// The lookahead parameter changed and a restart was requested.
    restart_requested: bool,
    _entry: PhantomData<E>,
}

impl<E: Entry> Default for Wingfret<E> {
    fn default() -> Self {
        Self {
            params: Arc::new(WingfretParams::new(&E::DEFAULTS)),
            instrument: parse_builtin(E::INSTRUMENTS[0]),
            index: 0,
            pending: None,
            engine: None,
            swap: Arc::new(EngineSwap::default()),
            sample_rate: 0.0,
            shared: Arc::new(Shared::default()),
            editor_state: EguiEditorState::from_size(
                LogicalSize::new(E::WINDOW_W, editor::WINDOW_H),
                1.0,
            ),
            repaint: RepaintNotifier::new(),
            last_view: None,
            expected_pos: None,
            was_playing: false,
            active_lookahead_ms: 0.0,
            restart_requested: false,
            _entry: PhantomData,
        }
    }
}

/// Convert a framework note event to an engine input event.
fn to_input(ev: &NoteEvent<()>) -> Option<InputEvent> {
    let ch = |c: &Channel| c.number().unwrap_or(0);
    Some(match *ev {
        NoteEvent::NoteOn { channel, key, velocity, voice_id, .. } => InputEvent::NoteOn {
            channel: ch(&channel),
            key: key.number()?,
            velocity,
            voice_id: voice_id.id(),
        },
        NoteEvent::NoteOff { channel, key, voice_id, .. } => InputEvent::NoteOff {
            channel: ch(&channel),
            key: key.number()?,
            voice_id: voice_id.id(),
        },
        NoteEvent::Choke { channel, key, voice_id, .. } => match key.number() {
            Some(k) => InputEvent::Choke { channel: ch(&channel), key: k, voice_id: voice_id.id() },
            None => InputEvent::AllNotesOff,
        },
        NoteEvent::PolyTuning { channel, key, voice_id, tuning, .. } => InputEvent::NoteTuning {
            channel: ch(&channel),
            key: key.number()?,
            voice_id: voice_id.id(),
            semitones: tuning,
        },
        NoteEvent::MidiPitchBend { channel, value, .. } => {
            InputEvent::PitchBend { channel, value: (value - 0.5) * 2.0 }
        }
        NoteEvent::MidiChannelPressure { channel, pressure, .. } => {
            InputEvent::ChannelPressure { channel, value: pressure }
        }
        NoteEvent::MidiCC { channel, cc, value, .. } => InputEvent::Cc { channel, cc, value },
        _ => return None,
    })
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
            aux_output_ports: &[MONO; MAX_STRINGS],
            names: PortNames {
                layout: Some("Stereo + per-string outputs"),
                main_input: None,
                main_output: Some("Main"),
                aux_inputs: &[],
                aux_outputs: &STRING_PORT_NAMES,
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
    type BackgroundTask = Task;

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn task_executor(&mut self) -> TaskExecutor<Self> {
        let swap = self.swap.clone();
        let params = self.params.clone();
        let shared = self.shared.clone();
        Box::new(move |task| match task {
            Task::Build { index, sample_rate } => {
                let toml = E::INSTRUMENTS[index.min(E::INSTRUMENTS.len() - 1)];
                let def = parse_builtin(toml);
                let mut engine = Engine::new(def.clone(), sample_rate);
                engine.set_settings(&params.settings());
                if let Ok(mut s) = params.state.write() {
                    *s = state::SavedState::new(toml);
                }
                shared.set_instrument(&def);
                swap.offer(Box::new(Built { index, engine }));
            }
            Task::Collect => swap.collect(),
        })
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        nice_plug_egui::create_egui_editor(
            self.editor_state.clone(),
            self.repaint.clone(),
            EguiNiceSettings { title: E::NAME.into(), ..Default::default() },
            editor::Editor::new(self.params.clone(), self.shared.clone(), self.instrument.clone()),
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
        let toml = E::INSTRUMENTS[index];
        let loaded = self.params.state.read().map(|s| s.clone()).unwrap_or_default();
        let mut state = loaded.migrate(E::INSTRUMENTS[0]);
        if state.instrument != E::DEFAULTS.instruments[index] {
            state = state::SavedState::new(toml);
        }
        let def = state.instrument_def(toml);
        if let Ok(mut s) = self.params.state.write() {
            *s = state;
        }
        if def != self.instrument || index != self.index {
            self.instrument = def;
            self.index = index;
            self.engine = None;
            self.shared.set_instrument(&self.instrument);
        }
        // A build started before deactivation is for the old state: drop it.
        self.pending = None;
        self.swap.collect();
        while let Some(b) = self.swap.take() {
            drop(b);
        }
        self.sample_rate = config.sample_rate;
        let rebuild =
            self.engine.as_ref().is_none_or(|b| b.engine.sample_rate() != config.sample_rate);
        if rebuild {
            let engine = Engine::new(self.instrument.clone(), config.sample_rate);
            self.engine = Some(Box::new(Built { index, engine }));
        }
        if let Some(b) = self.engine.as_mut() {
            let settings = self.params.settings();
            self.active_lookahead_ms = settings.lookahead_ms;
            self.restart_requested = false;
            b.engine.set_settings(&settings);
            context.set_latency_samples(b.engine.latency_samples());
        }
        true
    }

    fn reset(&mut self) {
        if let Some(b) = self.engine.as_mut() {
            b.engine.reset();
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
        if let Some(new) = self.swap.take() {
            if new.engine.sample_rate() == self.sample_rate {
                self.index = new.index;
                if let Some(old) = self.engine.replace(new) {
                    self.swap.retire(old);
                    context.execute_background(Task::Collect);
                }
                self.last_view = None;
            } else {
                self.swap.retire(new);
                context.execute_background(Task::Collect);
            }
            self.pending = None;
        }
        if want != self.index && self.pending != Some(want) {
            self.pending = Some(want);
            context.execute_background(Task::Build { index: want, sample_rate: self.sample_rate });
        }
        let Some(built) = self.engine.as_mut() else {
            return ProcessStatus::Error("not activated");
        };
        let engine = &mut built.engine;
        let mut settings = self.params.settings();
        if settings.lookahead_ms != self.active_lookahead_ms && !self.restart_requested {
            // Lookahead switched: latency can only change while the plugin is reactivated.
            context.request_restart();
            self.restart_requested = true;
        }
        settings.lookahead_ms = self.active_lookahead_ms;
        engine.set_settings(&settings);

        let frames = buffer.samples();

        // Transport stop, jump or loop: drop queued future notes (none are queued in live mode
        // yet; strums and humanising will queue ahead).
        let t = context.transport();
        let pos_now = t.pos_samples();
        let jumped = match (self.expected_pos, pos_now) {
            (Some(e), Some(p)) => t.playing && self.was_playing && e != p,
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
            (Some(beats), Some(bpm)) if t.playing && bpm > 0.0 => {
                Some((beats, t.sample_rate as f64 * 60.0 / bpm))
            }
            _ => None,
        };
        engine.set_transport(song);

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
                    if s < n_strings {
                        ch[pos..pos + done].copy_from_slice(engine.string_output(s));
                    } else {
                        ch[pos..pos + done].fill(0.0);
                    }
                }
            }
            pos += done;
        }

        // Publish the fingering for the fretboard view.
        let view = engine.view();
        if self.last_view != Some(view) {
            let perf = engine.performer();
            self.shared.publish(&view, perf.dropped, perf.out_of_range);
            self.last_view = Some(view);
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
            if E::NAME == "Wingfret Bass" {
                assert!(top <= lowest, "{name}: keyswitches reach {top}, lowest note {lowest}");
            }
        }
    }

    #[test]
    fn entries_match_their_instrument_files() {
        check::<Guitars>();
        check::<Bass>();
    }

    #[test]
    fn guitar_entry_keeps_its_ids() {
        assert_eq!(Guitars::CLAP_ID, "io.github.wingfret.guitars");
        assert_eq!(&Guitars::VST3_ID, b"WingfretGuitars1");
        assert_ne!(Bass::CLAP_ID, Guitars::CLAP_ID);
        assert_ne!(Bass::VST3_ID, Guitars::VST3_ID);
    }
}
