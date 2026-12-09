//! Wingfret Guitars plugin shell (CLAP + VST3).
//!
//! Thin by design: framework code lives only in this crate. All sound and performance logic is in
//! `wingfret_perform::Engine`, which the offline tools drive too.

pub mod editor;
mod params;
pub mod shared;
pub mod state;

use nice_plug::editor::dpi::LogicalSize;
use nice_plug::midi::Channel;
use nice_plug::prelude::*;
use nice_plug_egui::{EguiEditor, EguiEditorState, EguiNiceSettings, RepaintNotifier};
use shared::Shared;
use std::sync::Arc;
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};
use wingfret_perform::{Engine, FingeringView, InputEvent};

pub use params::WingfretParams;

/// Instrument files shipped inside the plugin.
const WREN_TOML: &str = include_str!("../../../instruments/wren.toml");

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

/// The instrument the plugin plays until the instrument selector arrives (M5).
pub fn builtin_instrument() -> InstrumentDef {
    wingfret_instrument::parse(WREN_TOML).expect("built-in instrument is valid").def
}

pub struct Wingfret {
    params: Arc<WingfretParams>,
    /// The instrument this instance plays (from the saved state).
    instrument: InstrumentDef,
    engine: Option<Engine>,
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
}

impl Default for Wingfret {
    fn default() -> Self {
        Self {
            params: Arc::new(WingfretParams::default()),
            instrument: builtin_instrument(),
            engine: None,
            shared: Arc::new(Shared::default()),
            editor_state: EguiEditorState::from_size(
                LogicalSize::new(editor::WINDOW_W, editor::WINDOW_H),
                1.0,
            ),
            repaint: RepaintNotifier::new(),
            last_view: None,
            expected_pos: None,
            was_playing: false,
            active_lookahead_ms: 0.0,
            restart_requested: false,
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

impl Plugin for Wingfret {
    const NAME: &'static str = "Wingfret Guitars";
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
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        nice_plug_egui::create_egui_editor(
            self.editor_state.clone(),
            self.repaint.clone(),
            EguiNiceSettings { title: "Wingfret Guitars".into(), ..Default::default() },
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
        let loaded = self.params.state.read().map(|s| s.clone()).unwrap_or_default();
        let state = loaded.migrate(WREN_TOML);
        let def = state.instrument_def(WREN_TOML);
        if let Ok(mut s) = self.params.state.write() {
            *s = state;
        }
        if def != self.instrument {
            self.instrument = def;
            self.engine = None;
        }
        let rebuild = self.engine.as_ref().is_none_or(|e| e.sample_rate() != config.sample_rate);
        if rebuild {
            self.engine = Some(Engine::new(self.instrument.clone(), config.sample_rate));
        }
        if let Some(e) = self.engine.as_mut() {
            let settings = self.params.settings();
            self.active_lookahead_ms = settings.lookahead_ms;
            self.restart_requested = false;
            e.set_settings(&settings);
            context.set_latency_samples(e.latency_samples());
        }
        true
    }

    fn reset(&mut self) {
        if let Some(e) = self.engine.as_mut() {
            e.reset();
        }
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let Some(engine) = self.engine.as_mut() else {
            return ProcessStatus::Error("not activated");
        };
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

impl ClapPlugin for Wingfret {
    const CLAP_ID: &'static str = "io.github.wingfret.guitars";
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

impl Vst3Plugin for Wingfret {
    const VST3_CLASS_ID: [u8; 16] = *b"WingfretGuitars1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Instrument, Vst3SubCategory::Synth, Vst3SubCategory::Stereo];
}

nice_export_clap!(Wingfret);
nice_export_vst3!(Wingfret);
