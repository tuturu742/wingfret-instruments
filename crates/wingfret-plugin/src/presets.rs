//! Factory presets: TOML files in `presets/`, embedded in the plugin.
//!
//! A preset sets the sound-defining parameters (instrument, pickups, plucking, noise, strummer,
//! DI shaping, amp and cabinet). Any of those it leaves out go back to their defaults, so a
//! preset always sounds the same whatever was set before. Performance settings (input mode,
//! keyswitch base, bend range, ...) are left alone.
//!
//! ```toml
//! name = "Wren Crunch Rhythm"
//! entry = "guitars"            # or "bass"
//! instrument = "Wren"
//! [values]
//! pickup = "bridge"            # parameter ids; enum values by their ids
//! amp_on = true
//! amp_gain = 0.6
//! ```

use crate::params::{
    AmpVoicingParam, CabParam, PatternParam, PluckingParam, SelectorParam, StringsParam,
    StrumModeParam, VoicingParam, WingfretParams, effective_position,
};
use nice_plug::plugin::ParamValue;
use nice_plug::prelude::{
    BoolParam, Enum, EnumParam, FloatParam, IntParam, Param, ParamPtr, ParamSetter, Params,
    PluginState,
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use wingfret_instrument::{InstrumentDef, PickupKind};

/// Every factory preset file.
pub const FACTORY: &[&str] = &[
    include_str!("../../../presets/wren-clean-di.toml"),
    include_str!("../../../presets/wren-neck-warm.toml"),
    include_str!("../../../presets/wren-crunch-rhythm.toml"),
    include_str!("../../../presets/wren-high-gain-chug.toml"),
    include_str!("../../../presets/wren-folk-strummer.toml"),
    include_str!("../../../presets/kestrel-di.toml"),
    include_str!("../../../presets/kestrel-tight-seven.toml"),
    include_str!("../../../presets/kestrel-heavy-chug.toml"),
    include_str!("../../../presets/kestrel-clean-neck.toml"),
    include_str!("../../../presets/kestrel-lead.toml"),
    include_str!("../../../presets/noctule-di.toml"),
    include_str!("../../../presets/noctule-low-riff.toml"),
    include_str!("../../../presets/noctule-clean-neck.toml"),
    include_str!("../../../presets/noctule-piezo-shimmer.toml"),
    include_str!("../../../presets/swift-in-between-di.toml"),
    include_str!("../../../presets/swift-neck-clean.toml"),
    include_str!("../../../presets/swift-funk-quack.toml"),
    include_str!("../../../presets/swift-bridge-bite.toml"),
    include_str!("../../../presets/swift-lead.toml"),
    include_str!("../../../presets/rook-neck-warm-di.toml"),
    include_str!("../../../presets/rook-both-clean.toml"),
    include_str!("../../../presets/rook-bridge-crunch.toml"),
    include_str!("../../../presets/rook-high-gain-rhythm.toml"),
    include_str!("../../../presets/rook-lead.toml"),
    include_str!("../../../presets/linnet-twang-di.toml"),
    include_str!("../../../presets/linnet-country-clean.toml"),
    include_str!("../../../presets/linnet-neck-mellow.toml"),
    include_str!("../../../presets/linnet-both-jangle.toml"),
    include_str!("../../../presets/linnet-crunch.toml"),
    include_str!("../../../presets/tawny-fingerstyle-di.toml"),
    include_str!("../../../presets/tawny-neck-round.toml"),
    include_str!("../../../presets/tawny-pick-rock.toml"),
    include_str!("../../../presets/tawny-heavy-metal.toml"),
    include_str!("../../../presets/tawny-slap-bright.toml"),
    include_str!("../../../presets/vesper-fingerstyle-di.toml"),
    include_str!("../../../presets/vesper-fretless.toml"),
    include_str!("../../../presets/vesper-driven.toml"),
    include_str!("../../../presets/vesper-metal-pick.toml"),
    include_str!("../../../presets/serotine-fingerstyle-di.toml"),
    include_str!("../../../presets/serotine-vintage-thump.toml"),
    include_str!("../../../presets/serotine-pick-punk.toml"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PresetEntry {
    Guitars,
    Bass,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub entry: PresetEntry,
    pub instrument: String,
    #[serde(default)]
    pub values: Values,
}

/// Preset values by parameter id; `None` = the parameter's default.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Values {
    pub pickup: Option<String>,
    pub pick_position: Option<f32>,
    pub pick_hardness: Option<f32>,
    pub plucking: Option<String>,
    pub fretless: Option<bool>,
    pub strings: Option<String>,
    pub piezo_mix: Option<f32>,
    pub noise: Option<f32>,
    pub fret_buzz: Option<f32>,
    pub humanize: Option<f32>,
    pub strum_mode: Option<String>,
    pub strum_voicing: Option<String>,
    pub strum_pattern: Option<String>,
    pub output_trim: Option<f32>,
    pub di_tilt: Option<f32>,
    pub amp_on: Option<bool>,
    pub amp_voicing: Option<String>,
    pub amp_gain: Option<f32>,
    pub amp_bass: Option<f32>,
    pub amp_mid: Option<f32>,
    pub amp_treble: Option<f32>,
    pub amp_level: Option<f32>,
    pub cab_on: Option<bool>,
    pub cab_model: Option<String>,
    pub cab_mix: Option<f32>,
}

/// The factory presets of one plugin entry.
pub fn factory(entry: PresetEntry) -> Vec<Preset> {
    FACTORY.iter().filter_map(|t| parse(t).ok()).filter(|p| p.entry == entry).collect()
}

pub fn parse(text: &str) -> Result<Preset, String> {
    let p: Preset = toml::from_str(text).map_err(|e| e.to_string())?;
    p.check()?;
    Ok(p)
}

fn enum_by_id<T: Enum>(id: &str) -> Option<T> {
    T::ids()?.iter().position(|i| *i == id).map(T::from_index)
}

fn magnetic_count(inst: &InstrumentDef) -> usize {
    inst.pickups.iter().filter(|pu| pu.kind != PickupKind::Piezo).count()
}

/// Where a preset's values go: the host's parameters, or a saved state.
trait Sink {
    fn float(&mut self, param: &FloatParam, v: f32);
    fn int(&mut self, param: &IntParam, v: i32);
    fn boolean(&mut self, param: &BoolParam, v: bool);
    fn choice<T: Enum + PartialEq + 'static>(&mut self, param: &EnumParam<T>, v: T);

    // Applying or saving a preset always writes the entire host parameter set.
    fn pickups(&mut self, p: &WingfretParams, v: SelectorParam) {
        self.choice(&p.pickup, v);
        self.pickup_controls(p, None);
    }
    fn pickup_controls(&mut self, p: &WingfretParams, inst: Option<&InstrumentDef>) {
        let count = inst.map_or(3, magnetic_count);
        let split =
            inst.is_none_or(|i| i.pickups.iter().any(|pu| pu.kind == PickupKind::Humbucker));
        for (level, shift) in [
            (&p.pu_bridge_level, &p.pu_bridge_shift),
            (&p.pu_neck_level, &p.pu_neck_shift),
            (&p.pu_middle_level, &p.pu_middle_shift),
        ]
        .into_iter()
        .take(count)
        {
            self.float(level, level.default_plain_value());
            self.float(shift, shift.default_plain_value());
        }
        if split {
            self.boolean(&p.coil_split, p.coil_split.default_plain_value());
        }
    }
}

/// Compare only the controls this preset writes. Ignore transient host modulation.
struct Matches<'a> {
    equal: bool,
    instrument: &'a InstrumentDef,
}
impl Sink for Matches<'_> {
    fn pickups(&mut self, p: &WingfretParams, v: SelectorParam) {
        let count = magnetic_count(self.instrument);
        if count > 1 {
            self.equal &= effective_position(count, p.pickup.unmodulated_plain_value())
                == effective_position(count, v);
        }
        self.pickup_controls(p, Some(self.instrument));
    }
    fn float(&mut self, p: &FloatParam, v: f32) {
        self.equal &= (p.unmodulated_normalized_value() - p.preview_normalized(v)).abs() < 1e-5;
    }
    fn int(&mut self, p: &IntParam, v: i32) {
        self.equal &= p.unmodulated_plain_value() == v;
    }
    fn boolean(&mut self, p: &BoolParam, v: bool) {
        self.equal &= p.unmodulated_plain_value() == v;
    }
    fn choice<T: Enum + PartialEq + 'static>(&mut self, p: &EnumParam<T>, v: T) {
        self.equal &= p.unmodulated_plain_value() == v;
    }
}

struct Host<'a, 'b>(&'a ParamSetter<'b>);

impl Host<'_, '_> {
    fn set<P: Param>(&self, param: &P, value: P::Plain) {
        self.0.begin_set_parameter(param);
        self.0.set_parameter(param, value);
        self.0.end_set_parameter(param);
    }
}

impl Sink for Host<'_, '_> {
    fn float(&mut self, param: &FloatParam, v: f32) {
        self.set(param, v);
    }
    fn int(&mut self, param: &IntParam, v: i32) {
        self.set(param, v);
    }
    fn boolean(&mut self, param: &BoolParam, v: bool) {
        self.set(param, v);
    }
    fn choice<T: Enum + PartialEq + 'static>(&mut self, param: &EnumParam<T>, v: T) {
        self.set(param, v);
    }
}

struct State {
    ids: HashMap<ParamPtr, String>,
    params: BTreeMap<String, ParamValue>,
}

impl State {
    fn put(&mut self, ptr: ParamPtr, v: ParamValue) {
        let id = self.ids.get(&ptr).expect("a preset parameter is in the parameter map");
        self.params.insert(id.clone(), v);
    }
}

impl Sink for State {
    fn float(&mut self, param: &FloatParam, v: f32) {
        self.put(param.as_ptr(), ParamValue::F32(v));
    }
    fn int(&mut self, param: &IntParam, v: i32) {
        self.put(param.as_ptr(), ParamValue::I32(v));
    }
    fn boolean(&mut self, param: &BoolParam, v: bool) {
        self.put(param.as_ptr(), ParamValue::Bool(v));
    }
    fn choice<T: Enum + PartialEq + 'static>(&mut self, param: &EnumParam<T>, v: T) {
        // Saved by the variant's id where it has one, as the plugin saves its own state.
        let value = match T::ids() {
            Some(ids) => ParamValue::String(ids[v.to_index()].to_string()),
            None => ParamValue::I32(v.to_index() as i32),
        };
        self.put(param.as_ptr(), value);
    }
}

impl Preset {
    pub fn matches_sound(
        &self,
        p: &WingfretParams,
        instruments: &[&str],
        instrument: &InstrumentDef,
    ) -> bool {
        let mut matched = Matches { equal: true, instrument };
        self.visit(p, instruments, &mut matched);
        matched.equal
    }

    /// Every enum value names a known variant.
    pub fn check(&self) -> Result<(), String> {
        let v = &self.values;
        let bad = |what: &str, id: &str| format!("{}: unknown {what} '{id}'", self.name);
        macro_rules! check_enum {
            ($field:ident, $ty:ty) => {
                if let Some(id) = &v.$field {
                    enum_by_id::<$ty>(id).ok_or_else(|| bad(stringify!($field), id))?;
                }
            };
        }
        check_enum!(pickup, SelectorParam);
        check_enum!(plucking, PluckingParam);
        check_enum!(strings, StringsParam);
        check_enum!(strum_mode, StrumModeParam);
        check_enum!(strum_voicing, VoicingParam);
        check_enum!(strum_pattern, PatternParam);
        check_enum!(amp_voicing, AmpVoicingParam);
        check_enum!(cab_model, CabParam);
        Ok(())
    }

    /// Sets the parameters through the host (each change is one automation gesture).
    /// `instruments`: the entry's instrument names in selector order.
    pub fn apply(&self, p: &WingfretParams, setter: &ParamSetter, instruments: &[&str]) {
        self.visit(p, instruments, &mut Host(setter));
    }

    /// The preset as plugin state, as a host saves it: the parameters the preset defines and
    /// nothing else, so loading it leaves the performance settings and the rest alone, like
    /// [`apply`](Self::apply). `version`: the plugin version.
    pub fn state(&self, p: &WingfretParams, instruments: &[&str], version: &str) -> PluginState {
        let ids = p.param_map().into_iter().map(|(id, ptr, _)| (ptr, id)).collect();
        let mut out = State { ids, params: BTreeMap::new() };
        self.visit(p, instruments, &mut out);
        PluginState { version: version.to_string(), params: out.params, fields: BTreeMap::new() }
    }

    /// Every parameter a preset defines with its value: the preset's, or the default.
    fn visit<S: Sink>(&self, p: &WingfretParams, instruments: &[&str], to: &mut S) {
        fn float<S: Sink>(to: &mut S, param: &FloatParam, v: Option<f32>) {
            to.float(param, v.unwrap_or(param.default_plain_value()));
        }
        fn choice<S: Sink, T: Enum + PartialEq + 'static>(
            to: &mut S,
            param: &EnumParam<T>,
            id: &Option<String>,
        ) {
            let v = id.as_deref().and_then(enum_by_id::<T>).unwrap_or(param.default_plain_value());
            to.choice(param, v);
        }
        if let Some(i) = instruments.iter().position(|n| n.eq_ignore_ascii_case(&self.instrument)) {
            to.int(&p.instrument, i as i32);
        }
        let v = &self.values;
        // Sound controls without a TOML override still belong to the preset.
        for param in [
            &p.release_mute,
            &p.damping,
            &p.pitch_glide,
            &p.string_beating,
            &p.strum_time,
            &p.strum_curve,
            &p.strum_falloff,
            &p.strum_swing,
            &p.di_resonance,
        ] {
            float(to, param, None);
        }
        for string in &p.strings {
            for param in [&string.level, &string.damping, &string.detune] {
                float(to, param, None);
            }
        }
        to.boolean(&p.idle_mute, p.idle_mute.default_plain_value());
        to.choice(&p.strum_direction, p.strum_direction.default_plain_value());
        to.int(&p.strum_up_strings, p.strum_up_strings.default_plain_value());
        to.pickups(
            p,
            v.pickup.as_deref().and_then(enum_by_id).unwrap_or(p.pickup.default_plain_value()),
        );
        float(to, &p.pick_position, v.pick_position);
        float(to, &p.pick_hardness, v.pick_hardness);
        choice(to, &p.plucking, &v.plucking);
        to.boolean(&p.fretless, v.fretless.unwrap_or(false));
        choice(to, &p.string_set, &v.strings);
        float(to, &p.piezo_mix, v.piezo_mix);
        float(to, &p.noise, v.noise);
        float(to, &p.fret_buzz, v.fret_buzz);
        float(to, &p.humanize, v.humanize);
        choice(to, &p.strum_mode, &v.strum_mode);
        choice(to, &p.strum_voicing, &v.strum_voicing);
        choice(to, &p.strum_pattern, &v.strum_pattern);
        float(to, &p.output_trim, v.output_trim);
        float(to, &p.di_tilt, v.di_tilt);
        to.boolean(&p.amp_on, v.amp_on.unwrap_or(false));
        choice(to, &p.amp_voicing, &v.amp_voicing);
        float(to, &p.amp_gain, v.amp_gain);
        float(to, &p.amp_bass, v.amp_bass);
        float(to, &p.amp_mid, v.amp_mid);
        float(to, &p.amp_treble, v.amp_treble);
        float(to, &p.amp_level, v.amp_level);
        to.boolean(&p.cab_on, v.cab_on.unwrap_or(false));
        choice(to, &p.cab_model, &v.cab_model);
        float(to, &p.cab_mix, v.cab_mix);
    }

    /// Numeric values that the parameter would clamp (for tests and tools).
    pub fn out_of_range(&self, p: &WingfretParams) -> Vec<String> {
        let v = &self.values;
        let mut bad = Vec::new();
        let mut f = |name: &str, param: &FloatParam, x: Option<f32>| {
            if let Some(x) = x {
                let back = param.preview_plain(param.preview_normalized(x));
                if (back - x).abs() > 1e-3 * (1.0 + x.abs()) {
                    bad.push(format!("{} {name} = {x}", self.name));
                }
            }
        };
        f("pick_position", &p.pick_position, v.pick_position);
        f("pick_hardness", &p.pick_hardness, v.pick_hardness);
        f("piezo_mix", &p.piezo_mix, v.piezo_mix);
        f("noise", &p.noise, v.noise);
        f("fret_buzz", &p.fret_buzz, v.fret_buzz);
        f("humanize", &p.humanize, v.humanize);
        f("output_trim", &p.output_trim, v.output_trim);
        f("di_tilt", &p.di_tilt, v.di_tilt);
        f("amp_gain", &p.amp_gain, v.amp_gain);
        f("amp_bass", &p.amp_bass, v.amp_bass);
        f("amp_mid", &p.amp_mid, v.amp_mid);
        f("amp_treble", &p.amp_treble, v.amp_treble);
        f("amp_level", &p.amp_level, v.amp_level);
        f("cab_mix", &p.cab_mix, v.cab_mix);
        bad
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::EntryDefaults;

    #[test]
    fn label_compares_only_effective_pickup_controls() {
        use SelectorParam::*;
        let d = EntryDefaults::GUITARS;
        let mut p = WingfretParams::new(&d);
        let mut preset = parse(include_str!("../../../presets/wren-clean-di.toml")).unwrap();
        preset.values.pickup = Some("middle".into());
        let dual = crate::parse_builtin(crate::LINNET_TOML);
        let single = crate::parse_builtin(crate::SEROTINE_TOML);
        let triple = crate::parse_builtin(crate::SWIFT_TOML);
        let humbucker = crate::parse_builtin(crate::WREN_TOML);
        for position in [BridgeMiddle, MiddleNeck] {
            p.pickup = EnumParam::new("Pickup", position);
            assert!(preset.matches_sound(&p, d.instruments, &dual));
            assert!(!preset.matches_sound(&p, d.instruments, &triple));
        }
        p.pickup = EnumParam::new("Pickup", Neck);
        assert!(!preset.matches_sound(&p, d.instruments, &dual));
        assert!(preset.matches_sound(&p, d.instruments, &single));
        p.pickup = EnumParam::new("Pickup", Middle);
        assert!(preset.matches_sound(&p, d.instruments, &humbucker));
        for (inst, middle, neck, split) in [
            (&single, false, false, false),
            (&dual, false, true, false),
            (&triple, true, true, false),
            (&humbucker, false, true, true),
        ] {
            let ids = p.param_map().into_iter().map(|(id, ptr, _)| (ptr, id)).collect();
            let mut state = State { ids, params: BTreeMap::new() };
            state.pickup_controls(&p, Some(inst));
            for suffix in ["level", "shift"] {
                assert!(state.params.contains_key(&format!("pu_bridge_{suffix}")));
                assert_eq!(state.params.contains_key(&format!("pu_middle_{suffix}")), middle);
                assert_eq!(state.params.contains_key(&format!("pu_neck_{suffix}")), neck);
            }
            assert_eq!(state.params.contains_key("coil_split"), split);
        }
    }

    #[test]
    fn sound_label_tracks_model_and_sound_values() {
        let d = EntryDefaults::GUITARS;
        let params = WingfretParams::new(&d);
        let inst = crate::parse_builtin(crate::WREN_TOML);
        let mut clean = parse(include_str!("../../../presets/wren-clean-di.toml")).unwrap();
        assert!(clean.matches_sound(&params, d.instruments, &inst));
        clean.instrument = "Linnet".into();
        assert!(!clean.matches_sound(&params, d.instruments, &inst));
        clean.instrument = "Wren".into();
        clean.values.pickup = Some("neck".into());
        assert!(!clean.matches_sound(&params, d.instruments, &inst));
        clean.values.pickup = None;
        clean.values.pick_position = Some(120.);
        assert!(!clean.matches_sound(&params, d.instruments, &inst));
    }

    #[test]
    fn factory_presets_are_valid() {
        let mut names = std::collections::HashSet::new();
        for text in FACTORY {
            let p = parse(text).unwrap_or_else(|e| panic!("{e}\n{text}"));
            assert!(names.insert(p.name.clone()), "duplicate preset name {}", p.name);
            let d = match p.entry {
                PresetEntry::Guitars => EntryDefaults::GUITARS,
                PresetEntry::Bass => EntryDefaults::BASS,
            };
            assert!(
                d.instruments.iter().any(|n| n.eq_ignore_ascii_case(&p.instrument)),
                "{}: instrument {} is not in the {:?} entry",
                p.name,
                p.instrument,
                p.entry
            );
            let params = WingfretParams::new(&d);
            let bad = p.out_of_range(&params);
            assert!(bad.is_empty(), "out of range: {bad:?}");
        }
        // Every instrument has at least three, one of them a plain DI.
        for d in [EntryDefaults::GUITARS, EntryDefaults::BASS] {
            for inst in d.instruments {
                let of: Vec<Preset> = FACTORY
                    .iter()
                    .filter_map(|t| parse(t).ok())
                    .filter(|p| p.instrument.eq_ignore_ascii_case(inst))
                    .collect();
                assert!(of.len() >= 3, "{inst} has {} presets", of.len());
                assert!(
                    of.iter().any(|p| p.values.amp_on != Some(true)),
                    "{inst} has no DI preset"
                );
            }
        }
    }

    #[test]
    fn unknown_values_are_rejected() {
        let t =
            "name = \"x\"\nentry = \"bass\"\ninstrument = \"Tawny\"\n[values]\npickup = \"nope\"\n";
        assert!(parse(t).is_err());
        let t = "name = \"x\"\nentry = \"bass\"\ninstrument = \"Tawny\"\n[values]\nwhat = 1\n";
        assert!(parse(t).is_err());
        let t = "name = \"x\"\nentry = \"bass\"\ninstrument = \"Tawny\"\n[values]\nstrings = \"bogus\"\n";
        assert!(parse(t).is_err());
    }
}
