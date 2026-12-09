//! Plugin parameters. The layout is fixed: it never depends on the instrument or string count.
//! Per-string parameters have 12 slots; slots beyond the instrument's string count are ignored.
//!
//! Parameter IDs are part of saved projects. Never rename or reuse one.

use nice_plug::prelude::*;
use wingfret_core::pickup::Selector;
use wingfret_instrument::MAX_STRINGS;
use wingfret_perform::{EngineSettings, InputMode, PickupRoles};

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputModeParam {
    #[id = "keyboard"]
    Keyboard,
    #[id = "mpe"]
    #[name = "MPE"]
    Mpe,
    #[id = "guitar"]
    #[name = "MIDI guitar (channel per string)"]
    Guitar,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectorParam {
    #[id = "bridge"]
    Bridge,
    #[id = "bridge_middle"]
    #[name = "Bridge + Middle"]
    BridgeMiddle,
    #[id = "middle"]
    #[name = "Middle (both on 2-pickup instruments)"]
    Middle,
    #[id = "middle_neck"]
    #[name = "Middle + Neck"]
    MiddleNeck,
    #[id = "neck"]
    Neck,
}

#[derive(Params)]
pub struct StringParams {
    #[id = "level"]
    pub level: FloatParam,
    #[id = "damping"]
    pub damping: FloatParam,
    #[id = "detune"]
    pub detune: FloatParam,
}

impl StringParams {
    fn new(index: usize) -> Self {
        let n = index + 1;
        Self {
            level: FloatParam::new(
                format!("String {n} Level"),
                0.0,
                FloatRange::Linear { min: -24.0, max: 6.0 },
            )
            .with_unit(" dB")
            .with_step_size(0.1),
            damping: FloatParam::new(
                format!("String {n} Damping"),
                0.0,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            )
            .with_unit(" %")
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage()),
            detune: FloatParam::new(
                format!("String {n} Detune"),
                0.0,
                FloatRange::Linear { min: -50.0, max: 50.0 },
            )
            .with_unit(" cents")
            .with_step_size(0.1),
        }
    }
}

fn mm(name: &str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min, max })
        .with_unit(" mm")
        .with_step_size(0.5)
}

fn percent(name: &str, default: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min: 0.0, max: 1.0 })
        .with_unit(" %")
        .with_value_to_string(formatters::v2s_f32_percentage(0))
        .with_string_to_value(formatters::s2v_f32_percentage())
}

fn db(name: &str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min, max })
        .with_unit(" dB")
        .with_step_size(0.1)
}

#[derive(Params)]
pub struct WingfretParams {
    // The "instrument" parameter (non-automatable enum) arrives in M5 with the second instrument;
    // a one-choice enum has an empty range, which hosts reject.
    #[id = "input_mode"]
    pub input_mode: EnumParam<InputModeParam>,
    #[id = "guitar_channel"]
    pub guitar_channel: IntParam,
    #[id = "bend_range"]
    pub bend_range: FloatParam,
    #[id = "mpe_bend_range"]
    pub mpe_bend_range: FloatParam,
    #[id = "bend_open"]
    pub bend_open: BoolParam,

    #[id = "reference"]
    pub reference: FloatParam,
    #[id = "capo"]
    pub capo: IntParam,

    #[id = "pickup"]
    pub pickup: EnumParam<SelectorParam>,
    #[id = "pu_bridge_level"]
    pub pu_bridge_level: FloatParam,
    #[id = "pu_middle_level"]
    pub pu_middle_level: FloatParam,
    #[id = "pu_neck_level"]
    pub pu_neck_level: FloatParam,
    #[id = "pu_bridge_shift"]
    pub pu_bridge_shift: FloatParam,
    #[id = "pu_middle_shift"]
    pub pu_middle_shift: FloatParam,
    #[id = "pu_neck_shift"]
    pub pu_neck_shift: FloatParam,
    #[id = "coil_split"]
    pub coil_split: BoolParam,

    #[id = "pick_position"]
    pub pick_position: FloatParam,
    #[id = "pick_hardness"]
    pub pick_hardness: FloatParam,
    #[id = "release_mute"]
    pub release_mute: FloatParam,
    #[id = "idle_mute"]
    pub idle_mute: BoolParam,
    #[id = "damping"]
    pub damping: FloatParam,

    #[id = "output_trim"]
    pub output_trim: FloatParam,
    #[id = "di_tilt"]
    pub di_tilt: FloatParam,
    #[id = "di_resonance"]
    pub di_resonance: FloatParam,

    #[nested(array, group = "Strings")]
    pub strings: [StringParams; MAX_STRINGS],
}

impl Default for WingfretParams {
    fn default() -> Self {
        Self {
            input_mode: EnumParam::new("Input Mode", InputModeParam::Keyboard).non_automatable(),
            guitar_channel: IntParam::new(
                "Guitar Mode String 1 Channel",
                1,
                IntRange::Linear { min: 1, max: 16 },
            )
            .non_automatable(),
            bend_range: FloatParam::new(
                "Bend Range",
                2.0,
                FloatRange::Linear { min: 0.0, max: 24.0 },
            )
            .with_unit(" st")
            .with_step_size(1.0),
            mpe_bend_range: FloatParam::new(
                "MPE Bend Range",
                48.0,
                FloatRange::Linear { min: 1.0, max: 96.0 },
            )
            .with_unit(" st")
            .with_step_size(1.0),
            bend_open: BoolParam::new("Bend Open Strings", false),
            reference: FloatParam::new(
                "Reference Pitch (A4)",
                440.0,
                FloatRange::Linear { min: 415.0, max: 466.0 },
            )
            .with_unit(" Hz")
            .with_step_size(0.1),
            capo: IntParam::new("Capo", 0, IntRange::Linear { min: 0, max: 12 }).with_unit(" fret"),
            pickup: EnumParam::new("Pickup Selector", SelectorParam::Bridge),
            pu_bridge_level: percent("Bridge Pickup Level", 1.0),
            pu_middle_level: percent("Middle Pickup Level", 1.0),
            pu_neck_level: percent("Neck Pickup Level", 1.0),
            pu_bridge_shift: mm("Bridge Pickup Shift", 0.0, -20.0, 20.0),
            pu_middle_shift: mm("Middle Pickup Shift", 0.0, -20.0, 20.0),
            pu_neck_shift: mm("Neck Pickup Shift", 0.0, -20.0, 20.0),
            coil_split: BoolParam::new("Coil Split", false),
            pick_position: mm("Pick Position (from bridge)", 110.0, 20.0, 300.0),
            pick_hardness: percent("Pick Hardness", 0.7),
            release_mute: percent("Release Mute", 0.85),
            idle_mute: BoolParam::new("Mute Unplayed Strings", true),
            damping: percent("String Damping", 0.0),
            output_trim: db("Output Trim", 0.0, -24.0, 12.0),
            di_tilt: db("DI Tilt", 0.0, -6.0, 6.0),
            di_resonance: FloatParam::new(
                "DI Resonance",
                1.0,
                FloatRange::Linear { min: 0.5, max: 2.0 },
            )
            .with_unit(" x")
            .with_step_size(0.01),
            strings: std::array::from_fn(StringParams::new),
        }
    }
}

impl WingfretParams {
    /// Snapshot the parameters as engine settings. Real-time safe.
    pub fn settings(&self) -> EngineSettings {
        let mut s = EngineSettings::default();
        s.performer.mode = match self.input_mode.value() {
            InputModeParam::Keyboard => InputMode::Keyboard,
            InputModeParam::Mpe => InputMode::Mpe,
            InputModeParam::Guitar => InputMode::Guitar,
        };
        s.performer.guitar_base_channel = (self.guitar_channel.value() - 1).clamp(0, 15) as u8;
        s.performer.bend_range = self.bend_range.value();
        s.performer.mpe_bend_range = self.mpe_bend_range.value();
        s.performer.bend_open_strings = self.bend_open.value();
        s.reference_hz = self.reference.value();
        s.capo = self.capo.value() as f32;
        s.pickups = PickupRoles {
            selector: match self.pickup.value() {
                SelectorParam::Bridge => Selector::Bridge,
                SelectorParam::BridgeMiddle => Selector::BridgeMiddle,
                SelectorParam::Middle => Selector::Middle,
                SelectorParam::MiddleNeck => Selector::MiddleNeck,
                SelectorParam::Neck => Selector::Neck,
            },
            levels: [
                self.pu_bridge_level.value(),
                self.pu_middle_level.value(),
                self.pu_neck_level.value(),
            ],
            shifts_m: [
                self.pu_bridge_shift.value() * 1e-3,
                self.pu_middle_shift.value() * 1e-3,
                self.pu_neck_shift.value() * 1e-3,
            ],
            coil_split: self.coil_split.value(),
            resonance_scale: self.di_resonance.value(),
        };
        s.pick_position_m = self.pick_position.value() * 1e-3;
        s.pick_hardness = self.pick_hardness.value();
        s.release_mute = self.release_mute.value();
        s.idle_mute = self.idle_mute.value();
        s.damping = self.damping.value();
        s.output.trim_db = self.output_trim.value();
        s.output.tilt_db = self.di_tilt.value();
        for (i, p) in self.strings.iter().enumerate() {
            s.string_level[i] = 10f32.powf(p.level.value() / 20.0);
            s.string_damping[i] = p.damping.value();
            s.string_detune_cents[i] = p.detune.value();
        }
        s
    }
}
