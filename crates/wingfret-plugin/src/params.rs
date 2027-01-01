//! Plugin parameters. The layout is fixed: it never depends on the instrument or string count.
//! Per-string parameters have 12 slots; slots beyond the instrument's string count are ignored.
//!
//! Parameter IDs are part of saved projects. Never rename or reuse one.

use nice_plug::prelude::*;
use wingfret_core::amp::{AmpSettings, Voicing};
use wingfret_core::cab::CabModel;
use wingfret_core::pickup::Selector;
use wingfret_core::rig::{CabChoice, RigSettings};
use wingfret_instrument::MAX_STRINGS;
use wingfret_perform::performer::MAX_KEYSWITCH_BASE;
use wingfret_perform::strum::{StrumDirection, StrumMode, VoicingMode};
use wingfret_perform::{
    Articulation, EngineSettings, InputMode, LegatoMode, NotePriority, OutOfRange, PickupRoles,
    Plucking, WheelMode,
};

/// Lookahead used when "Lookahead (DAW playback)" is on.
pub const LOOKAHEAD_MS: f32 = 30.0;

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrumModeParam {
    #[id = "off"]
    Off,
    #[id = "strum"]
    #[name = "Strum Chords"]
    Strum,
    #[id = "pattern"]
    #[name = "Pattern"]
    Pattern,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoicingParam {
    #[id = "as_played"]
    #[name = "Notes as Played"]
    AsPlayed,
    #[id = "guitar"]
    #[name = "Guitar Chord Shapes"]
    Guitar,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectionParam {
    #[id = "down"]
    Down,
    #[id = "up"]
    Up,
    #[id = "alternate"]
    Alternate,
}

/// Strumming patterns, in the order of `wingfret_perform::strum::PATTERNS`.
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternParam {
    #[id = "down_8ths"]
    #[name = "Down Eighths"]
    DownEighths,
    #[id = "folk"]
    #[name = "Folk (D DU UDU)"]
    Folk,
    #[id = "pop_16ths"]
    #[name = "Pop Sixteenths"]
    Pop,
    #[id = "funk_16ths"]
    #[name = "Funk Sixteenths"]
    Funk,
    #[id = "chuck_groove"]
    #[name = "Chuck Groove"]
    Chuck,
    #[id = "reggae"]
    #[name = "Reggae Offbeat"]
    Reggae,
    #[id = "gallop"]
    Gallop,
    #[id = "waltz"]
    #[name = "Waltz (3/4)"]
    Waltz,
    #[id = "whole"]
    #[name = "Whole Notes"]
    Whole,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputModeParam {
    #[id = "keyboard"]
    Keyboard,
    #[id = "mpe"]
    #[name = "MPE"]
    Mpe,
    #[id = "guitar"]
    #[name = "MIDI Guitar"]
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
    #[name = "Middle / Both"]
    Middle,
    #[id = "middle_neck"]
    #[name = "Middle + Neck"]
    MiddleNeck,
    #[id = "neck"]
    Neck,
}

pub(crate) fn effective_position(count: usize, value: SelectorParam) -> SelectorParam {
    use SelectorParam::*;
    match (count, value) {
        (2, BridgeMiddle | MiddleNeck) => Middle,
        _ => value,
    }
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArticulationParam {
    #[id = "normal"]
    Normal,
    #[id = "palm_mute"]
    #[name = "Palm Mute"]
    PalmMute,
    #[id = "legato"]
    Legato,
    #[id = "slide"]
    Slide,
    #[id = "dead"]
    #[name = "Dead Notes"]
    Dead,
    #[id = "harmonic"]
    #[name = "Harmonics"]
    Harmonic,
    #[id = "pinch"]
    #[name = "Pinch Harmonics"]
    Pinch,
    #[id = "tap"]
    #[name = "Tapping"]
    Tap,
    #[id = "slap"]
    #[name = "Slap and Pop"]
    Slap,
    #[id = "pop"]
    Pop,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringsParam {
    #[id = "standard"]
    Standard,
    #[id = "heavy"]
    Heavy,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringModelParam {
    #[id = "waveguide"]
    Waveguide,
    #[id = "modal"]
    Modal,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluckingParam {
    #[id = "pick"]
    Pick,
    #[id = "fingers"]
    Fingers,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmpVoicingParam {
    #[id = "clean"]
    Clean,
    #[id = "crunch"]
    Crunch,
    #[id = "high_gain"]
    #[name = "High Gain"]
    HighGain,
    #[id = "bass"]
    Bass,
}

impl AmpVoicingParam {
    pub fn to_core(self) -> Voicing {
        match self {
            Self::Clean => Voicing::Clean,
            Self::Crunch => Voicing::Crunch,
            Self::HighGain => Voicing::HighGain,
            Self::Bass => Voicing::Bass,
        }
    }
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CabParam {
    #[id = "open_1x12"]
    #[name = "1x12 Open"]
    Open1x12,
    #[id = "closed_4x12"]
    #[name = "4x12 Closed"]
    Closed4x12,
    #[id = "bass_4x10"]
    #[name = "4x10 Bass"]
    Bass4x10,
    #[id = "bass_1x15"]
    #[name = "1x15 Bass"]
    Bass1x15,
    #[id = "user"]
    #[name = "User IR"]
    User,
}

impl CabParam {
    pub fn to_core(self) -> CabChoice {
        match self {
            Self::Open1x12 => CabChoice::Builtin(CabModel::Open1x12),
            Self::Closed4x12 => CabChoice::Builtin(CabModel::Closed4x12),
            Self::Bass4x10 => CabChoice::Builtin(CabModel::Bass4x10),
            Self::Bass1x15 => CabChoice::Builtin(CabModel::Bass1x15),
            Self::User => CabChoice::User,
        }
    }
}

/// What differs between the plugin entries: the instruments offered and some defaults.
#[derive(Debug, Clone, Copy)]
pub struct EntryDefaults {
    /// Instrument names in selector order.
    pub instruments: &'static [&'static str],
    pub keyswitch_base: i32,
    pub plucking: PluckingParam,
    pub pick_position_mm: f32,
    pub pickup: SelectorParam,
    pub voicing: AmpVoicingParam,
    pub cab: CabParam,
}

impl EntryDefaults {
    pub const GUITARS: EntryDefaults = EntryDefaults {
        instruments: &["Wren", "Kestrel", "Noctule", "Swift", "Rook", "Linnet"],
        keyswitch_base: 0,
        plucking: PluckingParam::Pick,
        pick_position_mm: 90.0,
        pickup: SelectorParam::Bridge,
        voicing: AmpVoicingParam::Crunch,
        cab: CabParam::Closed4x12,
    };
    /// Basses reach down to B0 (MIDI 23): keyswitches go below that.
    pub const BASS: EntryDefaults = EntryDefaults {
        instruments: &["Tawny", "Vesper", "Serotine"],
        keyswitch_base: 0,
        plucking: PluckingParam::Fingers,
        pick_position_mm: 140.0,
        pickup: SelectorParam::Middle,
        voicing: AmpVoicingParam::Bass,
        cab: CabParam::Bass4x10,
    };
}

impl ArticulationParam {
    pub fn to_engine(self) -> Articulation {
        match self {
            Self::Normal => Articulation::Normal,
            Self::PalmMute => Articulation::PalmMute,
            Self::Legato => Articulation::Legato,
            Self::Slide => Articulation::Slide,
            Self::Dead => Articulation::Dead,
            Self::Harmonic => Articulation::Harmonic,
            Self::Pinch => Articulation::Pinch,
            Self::Tap => Articulation::Tap,
            Self::Slap => Articulation::Slap,
            Self::Pop => Articulation::Pop,
        }
    }

    pub fn from_engine(a: Articulation) -> Self {
        match a {
            Articulation::Normal => Self::Normal,
            Articulation::PalmMute => Self::PalmMute,
            Articulation::Legato => Self::Legato,
            Articulation::Slide => Self::Slide,
            Articulation::Dead => Self::Dead,
            Articulation::Harmonic => Self::Harmonic,
            Articulation::Pinch => Self::Pinch,
            Articulation::Tap => Self::Tap,
            Articulation::Slap => Self::Slap,
            Articulation::Pop => Self::Pop,
        }
    }
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelModeParam {
    #[id = "last"]
    #[name = "Last Note"]
    LastNote,
    #[id = "all"]
    #[name = "All Notes"]
    AllNotes,
    #[id = "off"]
    Off,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutOfRangeParam {
    #[id = "ignore"]
    Ignore,
    #[id = "fold"]
    #[name = "Fold by Octaves"]
    Fold,
}

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriorityParam {
    #[id = "newest"]
    #[name = "Newest Note"]
    Newest,
    #[id = "oldest"]
    #[name = "Oldest Note"]
    Oldest,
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
    /// Index into the entry's instrument list (not automatable: switching builds a new engine).
    #[id = "instrument"]
    pub instrument: IntParam,
    #[id = "plucking"]
    pub plucking: EnumParam<PluckingParam>,
    #[id = "fretless"]
    pub fretless: BoolParam,
    #[id = "strings"]
    pub string_set: EnumParam<StringsParam>,
    #[id = "string_model"]
    pub string_model: EnumParam<StringModelParam>,
    /// Piezo pickup share of the main output.
    #[id = "piezo_mix"]
    pub piezo_mix: FloatParam,
    /// Mirrors the instrument drawing (display only).
    #[id = "left_handed"]
    pub left_handed: BoolParam,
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

    // Performance (M2).
    #[id = "articulation"]
    pub articulation: EnumParam<ArticulationParam>,
    #[id = "palm_mute"]
    pub palm_mute: FloatParam,
    #[id = "palm_depth"]
    pub palm_depth: FloatParam,
    #[id = "palm_position"]
    pub palm_position: FloatParam,
    #[id = "auto_legato"]
    pub auto_legato: BoolParam,
    #[id = "legato_range"]
    pub legato_range: IntParam,
    #[id = "vibrato_depth"]
    pub vibrato_depth: FloatParam,
    #[id = "vibrato_rate"]
    pub vibrato_rate: FloatParam,
    #[id = "hand_position"]
    pub hand_position: IntParam,
    #[id = "keyswitches"]
    pub keyswitches: BoolParam,
    #[id = "keyswitch_base"]
    pub keyswitch_base: IntParam,
    #[id = "palm_cc"]
    pub palm_cc: IntParam,
    #[id = "vibrato_cc"]
    pub vibrato_cc: IntParam,
    #[id = "wheel_mode"]
    pub wheel_mode: EnumParam<WheelModeParam>,
    #[id = "out_of_range"]
    pub out_of_range: EnumParam<OutOfRangeParam>,
    #[id = "priority"]
    pub priority: EnumParam<PriorityParam>,

    // Realism (M3).
    #[id = "noise"]
    pub noise: FloatParam,
    #[id = "fret_buzz"]
    pub fret_buzz: FloatParam,
    #[id = "pitch_glide"]
    pub pitch_glide: FloatParam,
    #[id = "string_beating"]
    pub string_beating: FloatParam,
    #[id = "ghost_velocity"]
    pub ghost_velocity: FloatParam,
    #[id = "humanize"]
    pub humanize: FloatParam,
    #[id = "humanize_seed"]
    pub humanize_seed: IntParam,

    // Strummer (M4).
    #[id = "strum_mode"]
    pub strum_mode: EnumParam<StrumModeParam>,
    #[id = "strum_voicing"]
    pub strum_voicing: EnumParam<VoicingParam>,
    #[id = "strum_direction"]
    pub strum_direction: EnumParam<DirectionParam>,
    #[id = "strum_time"]
    pub strum_time: FloatParam,
    #[id = "strum_curve"]
    pub strum_curve: FloatParam,
    #[id = "strum_falloff"]
    pub strum_falloff: FloatParam,
    #[id = "strum_up_strings"]
    pub strum_up_strings: IntParam,
    #[id = "strum_pattern"]
    pub strum_pattern: EnumParam<PatternParam>,
    #[id = "strum_swing"]
    pub strum_swing: FloatParam,
    #[id = "lookahead"]
    pub lookahead: BoolParam,

    #[id = "output_trim"]
    pub output_trim: FloatParam,
    #[id = "di_tilt"]
    pub di_tilt: FloatParam,
    #[id = "di_resonance"]
    pub di_resonance: FloatParam,

    // Built-in amp and cabinet (bypassed by default).
    #[id = "amp_on"]
    pub amp_on: BoolParam,
    #[id = "amp_voicing"]
    pub amp_voicing: EnumParam<AmpVoicingParam>,
    #[id = "amp_gain"]
    pub amp_gain: FloatParam,
    #[id = "amp_bass"]
    pub amp_bass: FloatParam,
    #[id = "amp_mid"]
    pub amp_mid: FloatParam,
    #[id = "amp_treble"]
    pub amp_treble: FloatParam,
    #[id = "amp_level"]
    pub amp_level: FloatParam,
    #[id = "cab_on"]
    pub cab_on: BoolParam,
    #[id = "cab_model"]
    pub cab_model: EnumParam<CabParam>,
    #[id = "cab_mix"]
    pub cab_mix: FloatParam,

    #[nested(array, group = "Strings")]
    pub strings: [StringParams; MAX_STRINGS],

    /// Versioned state saved with the project (instrument copy).
    #[persist = "wingfret_state"]
    pub state: crate::state::Watched<crate::state::SavedState>,
    /// Path of the user cabinet impulse response (WAV); empty = none.
    #[persist = "user_ir"]
    pub user_ir: crate::state::Watched<String>,
}

impl Default for WingfretParams {
    fn default() -> Self {
        Self::new(&EntryDefaults::GUITARS)
    }
}

impl WingfretParams {
    pub fn new(d: &EntryDefaults) -> Self {
        let names = d.instruments;
        Self {
            instrument: IntParam::new(
                "Instrument",
                0,
                IntRange::Linear { min: 0, max: names.len() as i32 - 1 },
            )
            .non_automatable()
            .with_value_to_string(std::sync::Arc::new(move |v| {
                names.get(v.max(0) as usize).copied().unwrap_or("?").to_string()
            }))
            .with_string_to_value(std::sync::Arc::new(move |t| {
                let t = t.trim();
                names.iter().position(|n| n.eq_ignore_ascii_case(t)).map(|i| i as i32)
            })),
            plucking: EnumParam::new("Plucking", d.plucking),
            fretless: BoolParam::new("Fretless", false).non_automatable(),
            string_set: EnumParam::new("Strings", StringsParam::Standard).non_automatable(),
            string_model: EnumParam::new("String Model", StringModelParam::Waveguide)
                .non_automatable(),
            piezo_mix: percent("Piezo Mix", 0.0),
            left_handed: BoolParam::new("Left-Handed View", false).non_automatable(),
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
            pickup: EnumParam::new("Pickup Selector", d.pickup),
            pu_bridge_level: percent("Bridge Pickup Level", 1.0),
            pu_middle_level: percent("Middle Pickup Level", 1.0),
            pu_neck_level: percent("Neck Pickup Level", 1.0),
            pu_bridge_shift: mm("Bridge Pickup Shift", 0.0, -20.0, 20.0),
            pu_middle_shift: mm("Middle Pickup Shift", 0.0, -20.0, 20.0),
            pu_neck_shift: mm("Neck Pickup Shift", 0.0, -20.0, 20.0),
            coil_split: BoolParam::new("Coil Split", false),
            pick_position: mm("Pick Position (from bridge)", d.pick_position_mm, 20.0, 300.0),
            pick_hardness: percent("Pick Hardness", 0.7),
            release_mute: percent("Release Mute", 0.85),
            idle_mute: BoolParam::new("Mute Unplayed Strings", true),
            damping: percent("String Damping", 0.0),
            articulation: EnumParam::new("Articulation", ArticulationParam::Normal),
            palm_mute: percent("Palm Mute", 0.0),
            palm_depth: percent("Palm Mute Depth (keyswitch)", 0.6),
            palm_position: mm("Palm Position (from bridge)", 12.0, 3.0, 60.0),
            auto_legato: BoolParam::new("Auto Legato (overlapping notes)", true),
            legato_range: IntParam::new("Hammer-on Range", 5, IntRange::Linear { min: 1, max: 12 })
                .with_unit(" st"),
            vibrato_depth: FloatParam::new(
                "Vibrato Depth",
                0.4,
                FloatRange::Linear { min: 0.0, max: 2.0 },
            )
            .with_unit(" st")
            .with_step_size(0.01),
            vibrato_rate: FloatParam::new(
                "Vibrato Rate",
                5.5,
                FloatRange::Linear { min: 2.0, max: 10.0 },
            )
            .with_unit(" Hz")
            .with_step_size(0.1),
            hand_position: IntParam::new(
                "Fret Hand Position",
                0,
                IntRange::Linear { min: 0, max: 24 },
            )
            .with_value_to_string(std::sync::Arc::new(|v| {
                if v == 0 { "Auto".to_string() } else { format!("Fret {v}") }
            }))
            .with_string_to_value(std::sync::Arc::new(|s| {
                let t = s.trim().trim_start_matches("Fret").trim();
                if t.eq_ignore_ascii_case("auto") { Some(0) } else { t.parse().ok() }
            })),
            keyswitches: BoolParam::new("Keyswitches", true).non_automatable(),
            keyswitch_base: IntParam::new(
                "Keyswitch Base Key",
                d.keyswitch_base,
                IntRange::Linear { min: 0, max: MAX_KEYSWITCH_BASE as i32 },
            )
            .non_automatable(),
            palm_cc: IntParam::new("Palm Mute CC", 4, IntRange::Linear { min: 0, max: 119 })
                .non_automatable(),
            vibrato_cc: IntParam::new("Vibrato CC", 1, IntRange::Linear { min: 0, max: 119 })
                .non_automatable(),
            wheel_mode: EnumParam::new("Pitch Wheel Bends", WheelModeParam::LastNote)
                .non_automatable(),
            out_of_range: EnumParam::new("Out-of-Range Notes", OutOfRangeParam::Ignore)
                .non_automatable(),
            priority: EnumParam::new("When Strings Run Out, Keep", PriorityParam::Newest)
                .non_automatable(),
            noise: percent("String Noise", 0.5),
            fret_buzz: percent("Fret Buzz", 0.0),
            pitch_glide: percent("Pitch Glide", 1.0),
            string_beating: percent("String Beating", 1.0),
            ghost_velocity: FloatParam::new(
                "Ghost Notes Below Velocity",
                0.08,
                FloatRange::Linear { min: 0.0, max: 0.3 },
            )
            .with_value_to_string(formatters::v2s_f32_percentage(0))
            .with_string_to_value(formatters::s2v_f32_percentage())
            .with_unit(" %")
            .non_automatable(),
            humanize: percent("Humanize", 0.0),
            humanize_seed: IntParam::new(
                "Humanize Seed",
                1,
                IntRange::Linear { min: 1, max: 9999 },
            )
            .non_automatable(),
            strum_mode: EnumParam::new("Strummer", StrumModeParam::Off),
            strum_voicing: EnumParam::new("Strum Voicing", VoicingParam::AsPlayed),
            strum_direction: EnumParam::new("Strum Direction", DirectionParam::Alternate),
            strum_time: FloatParam::new(
                "Strum Time",
                28.0,
                FloatRange::Skewed { min: 0.0, max: 150.0, factor: 0.6 },
            )
            .with_unit(" ms")
            .with_step_size(0.5),
            strum_curve: FloatParam::new(
                "Strum Curve",
                0.0,
                FloatRange::Linear { min: -1.0, max: 1.0 },
            )
            .with_step_size(0.01),
            strum_falloff: db("Strum Level Falloff", -3.0, -12.0, 6.0),
            strum_up_strings: IntParam::new(
                "Up Stroke Strings",
                4,
                IntRange::Linear { min: 1, max: MAX_STRINGS as i32 },
            ),
            strum_pattern: EnumParam::new("Strum Pattern", PatternParam::Folk),
            strum_swing: percent("Strum Swing", 0.0),
            lookahead: BoolParam::new("Lookahead (DAW playback)", false).non_automatable(),
            output_trim: db("Output Trim", 0.0, -24.0, 12.0),
            di_tilt: db("DI Tilt", 0.0, -6.0, 6.0),
            di_resonance: FloatParam::new(
                "DI Resonance",
                1.0,
                FloatRange::Linear { min: 0.5, max: 2.0 },
            )
            .with_unit(" x")
            .with_step_size(0.01),
            amp_on: BoolParam::new("Amp", false),
            amp_voicing: EnumParam::new("Amp Voicing", d.voicing).non_automatable(),
            amp_gain: percent("Amp Gain", 0.5),
            amp_bass: db("Amp Bass", 0.0, -12.0, 12.0),
            amp_mid: db("Amp Mid", 0.0, -12.0, 12.0),
            amp_treble: db("Amp Treble", 0.0, -12.0, 12.0),
            amp_level: db("Amp Level", 0.0, -30.0, 12.0),
            cab_on: BoolParam::new("Cabinet", false),
            cab_model: EnumParam::new("Cabinet Model", d.cab).non_automatable(),
            cab_mix: percent("Cabinet Mix", 1.0),
            strings: std::array::from_fn(StringParams::new),
            state: crate::state::Watched::new(crate::state::SavedState::default()),
            user_ir: crate::state::Watched::new(String::new()),
        }
    }
}

impl WingfretParams {
    /// Snapshot the amp and cabinet parameters. Real-time safe.
    pub fn rig_settings(&self) -> RigSettings {
        RigSettings {
            amp_on: self.amp_on.value(),
            amp: AmpSettings {
                voicing: self.amp_voicing.value().to_core(),
                gain: self.amp_gain.value(),
                bass_db: self.amp_bass.value(),
                mid_db: self.amp_mid.value(),
                treble_db: self.amp_treble.value(),
                level_db: self.amp_level.value(),
            },
            cab_on: self.cab_on.value(),
            cab: self.cab_model.value().to_core(),
            cab_mix: self.cab_mix.value(),
        }
    }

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
        s.performer.articulation = self.articulation.value().to_engine();
        s.performer.palm = self.palm_mute.value();
        s.performer.palm_depth = self.palm_depth.value();
        s.performer.palm_position_m = self.palm_position.value() * 1e-3;
        s.performer.legato =
            if self.auto_legato.value() { LegatoMode::Overlap } else { LegatoMode::Off };
        s.performer.legato_max = self.legato_range.value() as f32;
        s.performer.vibrato_depth = self.vibrato_depth.value();
        s.vibrato_rate_hz = self.vibrato_rate.value();
        let hand = self.hand_position.value();
        s.hand_lock = (hand > 0).then_some(hand as f32);
        s.performer.keyswitches = self.keyswitches.value();
        s.performer.keyswitch_base =
            self.keyswitch_base.value().clamp(0, MAX_KEYSWITCH_BASE as i32) as u8;
        s.performer.palm_cc = self.palm_cc.value().clamp(0, 119) as u8;
        s.performer.vibrato_cc = self.vibrato_cc.value().clamp(0, 119) as u8;
        s.performer.wheel_mode = match self.wheel_mode.value() {
            WheelModeParam::LastNote => WheelMode::LastNote,
            WheelModeParam::AllNotes => WheelMode::AllNotes,
            WheelModeParam::Off => WheelMode::Off,
        };
        s.performer.out_of_range = match self.out_of_range.value() {
            OutOfRangeParam::Ignore => OutOfRange::Ignore,
            OutOfRangeParam::Fold => OutOfRange::Fold,
        };
        s.performer.priority = match self.priority.value() {
            PriorityParam::Newest => NotePriority::Newest,
            PriorityParam::Oldest => NotePriority::Oldest,
        };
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
        let st = &mut s.performer.strum;
        st.mode = match self.strum_mode.value() {
            StrumModeParam::Off => StrumMode::Off,
            StrumModeParam::Strum => StrumMode::Strum,
            StrumModeParam::Pattern => StrumMode::Pattern,
        };
        st.voicing = match self.strum_voicing.value() {
            VoicingParam::AsPlayed => VoicingMode::AsPlayed,
            VoicingParam::Guitar => VoicingMode::Guitar,
        };
        st.direction = match self.strum_direction.value() {
            DirectionParam::Down => StrumDirection::Down,
            DirectionParam::Up => StrumDirection::Up,
            DirectionParam::Alternate => StrumDirection::Alternate,
        };
        st.time_ms = self.strum_time.value();
        st.curve = self.strum_curve.value();
        st.falloff_db = self.strum_falloff.value();
        st.up_strings = self.strum_up_strings.value().clamp(1, MAX_STRINGS as i32) as u8;
        st.pattern = self.strum_pattern.value() as u8;
        st.swing = self.strum_swing.value();
        s.lookahead_ms = if self.lookahead.value() { LOOKAHEAD_MS } else { 0.0 };
        s.plucking = match self.plucking.value() {
            PluckingParam::Pick => Plucking::Pick,
            PluckingParam::Fingers => Plucking::Fingers,
        };
        s.fretless = self.fretless.value();
        s.heavy_strings = self.string_set.value() == StringsParam::Heavy;
        s.string_model = match self.string_model.value() {
            StringModelParam::Waveguide => wingfret_perform::BankKind::Waveguide,
            StringModelParam::Modal => wingfret_perform::BankKind::Modal,
        };
        s.piezo_mix = self.piezo_mix.value();
        s.noise = self.noise.value();
        s.fret_buzz = self.fret_buzz.value();
        s.pitch_glide = self.pitch_glide.value();
        s.string_beating = self.string_beating.value();
        s.performer.ghost_velocity = self.ghost_velocity.value();
        s.humanize = self.humanize.value();
        s.humanize_seed = self.humanize_seed.value().max(1) as u32;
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

#[cfg(test)]
mod tests {
    use super::*;
    use wingfret_perform::strum::PATTERNS;

    #[test]
    fn pattern_choices_match_the_engine_patterns() {
        let names = PatternParam::variants();
        assert_eq!(names.len(), PATTERNS.len());
        for (n, p) in names.iter().zip(PATTERNS.iter()) {
            assert_eq!(*n, p.name);
        }
    }
}
