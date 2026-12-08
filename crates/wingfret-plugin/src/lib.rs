//! Wingfret Guitars plugin shell (CLAP + VST3).
//!
//! Thin by design: framework code lives only in this crate. All sound and performance logic is in
//! `wingfret_perform::Engine`, which the offline tools drive too.

mod params;

use nice_plug::midi::Channel;
use nice_plug::prelude::*;
use std::sync::Arc;
use wingfret_instrument::{InstrumentDef, MAX_STRINGS};
use wingfret_perform::{Engine, InputEvent};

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

fn builtin_instrument() -> InstrumentDef {
    wingfret_instrument::parse(WREN_TOML).expect("built-in instrument is valid").def
}

pub struct Wingfret {
    params: Arc<WingfretParams>,
    engine: Option<Engine>,
}

impl Default for Wingfret {
    fn default() -> Self {
        Self { params: Arc::new(WingfretParams::default()), engine: None }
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

    type Editor = ();
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn activate(
        &mut self,
        _layout: &AudioIOLayout,
        config: &BufferConfig,
        _context: &mut impl ActivateContext<Self>,
    ) -> bool {
        if !(config.sample_rate > 0.0 && config.sample_rate <= 768_000.0) {
            return false;
        }
        let rebuild = self.engine.as_ref().is_none_or(|e| e.sample_rate() != config.sample_rate);
        if rebuild {
            self.engine = Some(Engine::new(builtin_instrument(), config.sample_rate));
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
        engine.set_settings(&self.params.settings());

        let frames = buffer.samples();
        let outs = buffer.as_slice();
        let n_strings = engine.string_count();
        let mut next = context.next_event();
        let mut pos = 0;
        while pos < frames {
            while let Some(ev) = next {
                if ev.timing() as usize > pos {
                    break;
                }
                if let Some(input) = to_input(&ev) {
                    engine.handle(input);
                }
                next = context.next_event();
            }
            let until = next.map_or(frames, |e| (e.timing() as usize).clamp(pos + 1, frames));
            while pos < until {
                let (first, rest) = outs.split_at_mut(1);
                let done = engine.render_block(&mut first[0][pos..until]);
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
