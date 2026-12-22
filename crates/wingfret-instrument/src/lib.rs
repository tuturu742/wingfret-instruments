//! Instrument definitions: TOML loading, validation and schema migration.
//!
//! Strings are listed from the highest-pitched (guitar "string 1") to the lowest, and index 0 is
//! always the highest string. All lengths are metres; positions are measured from the bridge.
//!
//! Every value is range-checked and clamped on load, with a warning for each change, so a bad file
//! can never produce an unstable engine or a delay line larger than capacity.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub mod tuning;

/// Maximum number of strings any instrument may have (headroom for 12-string courses).
pub const MAX_STRINGS: usize = 12;
/// Maximum number of pickups on one instrument.
pub const MAX_PICKUPS: usize = 4;
/// Most body modes in a bridge definition.
pub const MAX_BRIDGE_MODES: usize = 6;
/// Current instrument file schema version.
pub const SCHEMA_VERSION: u32 = 1;
/// Lowest open-string frequency an instrument file may ask for. Capacity is sized from this.
pub const MIN_OPEN_HZ: f32 = 30.0;

/// The lowest open pitch an instrument may be tuned to, as a MIDI note: [`MIN_OPEN_HZ`].
/// Validation rounds a string's note up to the whole semitone above it, so the ceiling of this
/// is the floor a file may give.
pub fn lowest_note() -> f32 {
    12.0 * (MIN_OPEN_HZ / 440.0).log2() + 69.0
}
/// The highest open pitch an instrument may be tuned to, as a MIDI note.
pub const HIGHEST_NOTE: f32 = 100.0;
/// The tension a file may give a string, in newtons.
pub const TENSION_N: (f32, f32) = (10.0, 400.0);
/// The inharmonicity a file may give a string.
pub const INHARMONICITY: (f32, f32) = (0.0, 2.0e-3);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read instrument file: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid instrument file: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("instrument schema version {found} is newer than supported version {SCHEMA_VERSION}")]
    TooNew { found: u32 },
    #[error("instrument has no strings")]
    NoStrings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Guitar,
    Bass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickupKind {
    #[default]
    SingleCoil,
    Humbucker,
    Piezo,
}

/// One string. Physical data only; nothing here is automatable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StringDef {
    /// Open-string pitch as a MIDI note number (fractional allowed for detuned strings).
    pub note: f32,
    /// Bridge-to-nut length in metres. Different per string on a multiscale instrument.
    pub scale_length_m: f32,
    /// Diameter in inches (as printed on string packs).
    #[serde(default = "d_gauge")]
    pub gauge_in: f32,
    /// Nominal tension in newtons at the open-string pitch.
    #[serde(default = "d_tension")]
    pub tension_n: f32,
    #[serde(default)]
    pub wound: bool,
    /// Stiffness: inharmonicity coefficient B of the open string (partials at n·f0·sqrt(1+B·n²)).
    #[serde(default = "d_inharmonicity")]
    pub inharmonicity: f32,
    /// Decay time (60 dB) of the low partials of the open string, seconds.
    #[serde(default = "d_t60_low")]
    pub t60_low_s: f32,
    /// Decay time (60 dB) of the highest partials, seconds (the decay rate levels off above
    /// about 1 to 2 kHz).
    #[serde(default = "d_t60_high")]
    pub t60_high_s: f32,
    /// Frequency where the decay rate is halfway between the low and the high one, Hz.
    #[serde(default = "d_loss_corner")]
    pub loss_corner_hz: f32,
    /// Intentional intonation offset in cents (saddle compensation error, applied to fretted notes).
    #[serde(default)]
    pub intonation_cents: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickupDef {
    pub name: String,
    #[serde(default)]
    pub kind: PickupKind,
    /// Distance from the bridge at the treble (highest string) end, metres.
    pub treble_m: f32,
    /// Distance from the bridge at the bass (lowest string) end, metres. Differs from `treble_m` on
    /// an angled pickup.
    pub bass_m: f32,
    /// Distance between the two coils of a humbucker, metres.
    #[serde(default = "d_coil_spacing")]
    pub coil_spacing_m: f32,
    /// Width of the magnetic window along the string, metres.
    #[serde(default = "d_aperture")]
    pub aperture_m: f32,
    /// Loaded resonance frequency of the coil, Hz.
    #[serde(default = "d_resonance")]
    pub resonance_hz: f32,
    /// Resonance Q.
    #[serde(default = "d_q")]
    pub resonance_q: f32,
    /// Relative output level (1.0 = typical passive pickup).
    #[serde(default = "d_one")]
    pub output: f32,
}

/// Weights for the fingering solver. Every field has a default; an instrument file may override
/// any of them in a `[fingering]` table. Costs are unitless; lower total cost wins.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FingeringWeights {
    /// Longest comfortable stretch of the fretting hand, millimetres along the neck (between the
    /// lowest and highest fretted fret wires). About four frets at the nut on a 25.5" scale.
    pub max_span_mm: f32,
    /// Cost per fret of moving the hand away from its current position.
    pub move_per_fret: f32,
    /// Cost per fret of playing higher up the neck.
    pub height_per_fret: f32,
    /// Bonus (negative cost) for an open string.
    pub open_string: f32,
    /// Cost of cutting off a string that is still ringing after its key was released.
    pub cut_ringing: f32,
    /// Cost of taking a string whose key is still held (the old note stops).
    pub steal_held: f32,
    /// Cost per unplayed string between played strings of a chord (it must be muted).
    pub inner_gap: f32,
    /// Bonus for staying on the same string for a legato transition.
    pub legato_same_string: f32,
}

impl Default for FingeringWeights {
    fn default() -> Self {
        Self {
            max_span_mm: 105.0,
            move_per_fret: 1.0,
            height_per_fret: 0.15,
            open_string: 1.5,
            cut_ringing: 3.0,
            steal_held: 40.0,
            inner_gap: 2.0,
            legato_same_string: 12.0,
        }
    }
}

/// One resonant mode of the body as seen from the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeMode {
    pub hz: f32,
    pub q: f32,
    /// Peak admittance of this mode relative to the others.
    #[serde(default = "d_one")]
    pub weight: f32,
}

/// How much the bridge moves: couples the strings (sympathetic ringing) and lets the body take
/// energy from them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeDef {
    /// Peak admittance relative to the mean string impedance (0 = rigid bridge). Solid bodies are
    /// small (around 0.005); acoustic bodies are much larger.
    #[serde(default = "d_admittance")]
    pub admittance: f32,
    #[serde(default = "d_modes")]
    pub modes: Vec<BridgeMode>,
    /// Level of the under-saddle piezo, dB, set so it plays about as loud as the magnetic
    /// pickups of this instrument (calibrated by a test).
    #[serde(default)]
    pub piezo_trim_db: f32,
}

impl Default for BridgeDef {
    fn default() -> Self {
        Self { admittance: d_admittance(), modes: d_modes(), piezo_trim_db: 0.0 }
    }
}

fn d_admittance() -> f32 {
    0.005
}

/// Modes of a typical solid body: neck and body bending, then plate-like modes.
fn d_modes() -> Vec<BridgeMode> {
    vec![
        BridgeMode { hz: 95.0, q: 25.0, weight: 0.8 },
        BridgeMode { hz: 180.0, q: 30.0, weight: 1.0 },
        BridgeMode { hz: 330.0, q: 35.0, weight: 0.7 },
        BridgeMode { hz: 620.0, q: 30.0, weight: 0.5 },
        BridgeMode { hz: 1150.0, q: 25.0, weight: 0.35 },
    ]
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MidiConventions {
    /// Added to incoming MIDI notes (in semitones) before they are matched to strings.
    #[serde(default)]
    pub octave_offset: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstrumentDef {
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub kind: Kind,
    /// Body vector asset name, such as `wren` or `swift`.
    #[serde(default)]
    pub body: String,
    /// Headstock vector asset name; `None` for headless instruments.
    #[serde(default)]
    pub headstock: Option<String>,
    /// Number of frets; 0 = fretless.
    #[serde(default = "d_frets")]
    pub fret_count: u32,
    /// Fret where a multiscale fan is perpendicular to the strings (drawing only).
    #[serde(default)]
    pub neutral_fret: f32,
    /// String height above the last fret at the 12th fret, millimetres.
    #[serde(default = "d_action")]
    pub action_mm: f32,
    /// How many cents sharp a wound string starts when plucked at full velocity (it settles in
    /// about a second). Thin plain strings get less.
    #[serde(default = "d_pluck_glide")]
    pub pluck_glide_cents: f32,
    /// What fretted notes lose at the finger, as 1 / T60 (per second) for each kHz of the note's
    /// pitch: notes high up the neck fade sooner. 0 = fretted notes ring like open ones.
    #[serde(default)]
    pub fretted_decay_per_khz: f32,
    pub strings: Vec<StringDef>,
    #[serde(default)]
    pub pickups: Vec<PickupDef>,
    #[serde(default)]
    pub midi: MidiConventions,
    #[serde(default)]
    pub fingering: FingeringWeights,
    #[serde(default)]
    pub bridge: BridgeDef,
}

fn d_gauge() -> f32 {
    0.012
}
fn d_tension() -> f32 {
    70.0
}
fn d_inharmonicity() -> f32 {
    5.0e-5
}
fn d_t60_low() -> f32 {
    6.0
}
fn d_t60_high() -> f32 {
    1.2
}
fn d_loss_corner() -> f32 {
    1000.0
}
fn d_coil_spacing() -> f32 {
    0.018
}
fn d_aperture() -> f32 {
    0.008
}
fn d_resonance() -> f32 {
    4500.0
}
fn d_q() -> f32 {
    1.5
}
fn d_one() -> f32 {
    1.0
}
fn d_frets() -> u32 {
    24
}
fn d_action() -> f32 {
    1.8
}
fn d_pluck_glide() -> f32 {
    12.0
}

/// A loaded instrument plus any warnings produced while validating it.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub def: InstrumentDef,
    pub warnings: Vec<String>,
}

impl InstrumentDef {
    pub fn string_count(&self) -> usize {
        self.strings.len()
    }

    /// Distance of pickup `p` from the bridge under string `s`, interpolated between the treble
    /// and bass ends so angled pickups give each string its own position.
    pub fn pickup_position_m(&self, p: usize, s: usize) -> f32 {
        let pu = &self.pickups[p];
        let n = self.strings.len();
        let t = if n > 1 { s as f32 / (n - 1) as f32 } else { 0.0 };
        pu.treble_m + (pu.bass_m - pu.treble_m) * t
    }
}

/// Parse and validate an instrument file from TOML text.
pub fn parse(text: &str) -> Result<Loaded, Error> {
    let raw: toml::Table = toml::from_str(text)?;
    let version = match raw.get("schema_version") {
        None => 0u32,
        Some(v) => match v.as_integer() {
            Some(n) if n >= 0 && n <= u32::MAX as i64 => n as u32,
            Some(n) if n > u32::MAX as i64 => return Err(Error::TooNew { found: u32::MAX }),
            _ => {
                // Let TOML deserialization produce a typed Parse error (or reject negative/non-int).
                let _: u32 = v.clone().try_into()?;
                return Err(Error::TooNew { found: u32::MAX });
            }
        },
    };
    if version > SCHEMA_VERSION {
        return Err(Error::TooNew { found: version });
    }
    let migrated = migrate(raw, version);
    let def: InstrumentDef = migrated.try_into()?;
    validate(def)
}

/// Load and validate an instrument file from disk.
pub fn load(path: &Path) -> Result<Loaded, Error> {
    parse(&std::fs::read_to_string(path)?)
}

/// Bring an older schema up to the current version. Version 1 is the first, so there is nothing
/// to migrate yet; files with no version are treated as version 1.
fn migrate(mut raw: toml::Table, _from: u32) -> toml::Table {
    raw.insert("schema_version".into(), toml::Value::Integer(SCHEMA_VERSION as i64));
    raw
}

struct Clamp<'a> {
    warnings: &'a mut Vec<String>,
}

impl Clamp<'_> {
    fn f(&mut self, what: &str, v: &mut f32, lo: f32, hi: f32) {
        let orig = *v;
        if !orig.is_finite() {
            *v = lo;
        } else {
            *v = orig.clamp(lo, hi);
        }
        if *v != orig {
            self.warnings.push(format!("{what}: {orig} out of range [{lo}, {hi}], set to {}", *v));
        }
    }
}

/// Range-check and clamp every value.
pub fn validate(mut def: InstrumentDef) -> Result<Loaded, Error> {
    let mut warnings = Vec::new();
    if def.strings.is_empty() {
        return Err(Error::NoStrings);
    }
    if def.strings.len() > MAX_STRINGS {
        warnings.push(format!(
            "{} strings given, only the first {MAX_STRINGS} are used",
            def.strings.len()
        ));
        def.strings.truncate(MAX_STRINGS);
    }
    if def.pickups.len() > MAX_PICKUPS {
        warnings.push(format!(
            "{} pickups given, only the first {MAX_PICKUPS} are used",
            def.pickups.len()
        ));
        def.pickups.truncate(MAX_PICKUPS);
    }
    let mut c = Clamp { warnings: &mut warnings };
    if def.fret_count > 36 {
        c.warnings.push(format!("fret_count: {} too high, set to 36", def.fret_count));
        def.fret_count = 36;
    }
    c.f("neutral_fret", &mut def.neutral_fret, 0.0, 36.0);
    c.f("action_mm", &mut def.action_mm, 0.5, 6.0);
    c.f("pluck_glide_cents", &mut def.pluck_glide_cents, 0.0, 50.0);
    c.f("fretted_decay_per_khz", &mut def.fretted_decay_per_khz, 0.0, 1.0);
    for (i, s) in def.strings.iter_mut().enumerate() {
        let n = i + 1;
        c.f(&format!("string {n} note"), &mut s.note, lowest_note().ceil(), HIGHEST_NOTE);
        c.f(&format!("string {n} scale_length_m"), &mut s.scale_length_m, 0.3, 1.0);
        c.f(&format!("string {n} gauge_in"), &mut s.gauge_in, 0.005, 0.150);
        c.f(&format!("string {n} tension_n"), &mut s.tension_n, TENSION_N.0, TENSION_N.1);
        c.f(
            &format!("string {n} inharmonicity"),
            &mut s.inharmonicity,
            INHARMONICITY.0,
            INHARMONICITY.1,
        );
        c.f(&format!("string {n} t60_low_s"), &mut s.t60_low_s, 0.2, 60.0);
        let hi = s.t60_low_s;
        c.f(&format!("string {n} t60_high_s"), &mut s.t60_high_s, 0.05, hi);
        c.f(&format!("string {n} loss_corner_hz"), &mut s.loss_corner_hz, 100.0, 8000.0);
        c.f(&format!("string {n} intonation_cents"), &mut s.intonation_cents, -20.0, 20.0);
    }
    let shortest = def.strings.iter().map(|s| s.scale_length_m).fold(f32::MAX, f32::min);
    for p in def.pickups.iter_mut() {
        let name = format!("pickup '{}'", p.name);
        let hi = shortest * 0.45;
        c.f(&format!("{name} treble_m"), &mut p.treble_m, 0.01, hi);
        c.f(&format!("{name} bass_m"), &mut p.bass_m, 0.01, hi);
        c.f(&format!("{name} coil_spacing_m"), &mut p.coil_spacing_m, 0.005, 0.04);
        c.f(&format!("{name} aperture_m"), &mut p.aperture_m, 0.001, 0.03);
        c.f(&format!("{name} resonance_hz"), &mut p.resonance_hz, 1000.0, 12000.0);
        c.f(&format!("{name} resonance_q"), &mut p.resonance_q, 0.3, 6.0);
        c.f(&format!("{name} output"), &mut p.output, 0.0, 8.0);
    }
    let b = &mut def.bridge;
    c.f("bridge admittance", &mut b.admittance, 0.0, 0.2);
    c.f("bridge piezo_trim_db", &mut b.piezo_trim_db, -24.0, 24.0);
    if b.modes.len() > MAX_BRIDGE_MODES {
        c.warnings.push(format!(
            "{} bridge modes given, only the first {MAX_BRIDGE_MODES} are used",
            b.modes.len()
        ));
        b.modes.truncate(MAX_BRIDGE_MODES);
    }
    for (i, m) in b.modes.iter_mut().enumerate() {
        let n = i + 1;
        c.f(&format!("bridge mode {n} hz"), &mut m.hz, 30.0, 5000.0);
        c.f(&format!("bridge mode {n} q"), &mut m.q, 1.0, 200.0);
        c.f(&format!("bridge mode {n} weight"), &mut m.weight, 0.0, 1.0);
    }
    let f = &mut def.fingering;
    c.f("fingering max_span_mm", &mut f.max_span_mm, 40.0, 250.0);
    for (name, v) in [
        ("move_per_fret", &mut f.move_per_fret),
        ("height_per_fret", &mut f.height_per_fret),
        ("open_string", &mut f.open_string),
        ("cut_ringing", &mut f.cut_ringing),
        ("steal_held", &mut f.steal_held),
        ("inner_gap", &mut f.inner_gap),
        ("legato_same_string", &mut f.legato_same_string),
    ] {
        c.f(&format!("fingering {name}"), v, 0.0, 1000.0);
    }
    if def.midi.octave_offset < -4 || def.midi.octave_offset > 4 {
        let orig = def.midi.octave_offset;
        def.midi.octave_offset = orig.clamp(-4, 4);
        c.warnings.push(format!(
            "midi octave_offset: {orig} out of range [-4, 4], set to {}",
            def.midi.octave_offset
        ));
    }
    Ok(Loaded { def, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: &str = r#"
        schema_version = 1
        name = "t"
        [[strings]]
        note = 64
        scale_length_m = 0.648
    "#;

    #[test]
    fn minimal_file_loads_with_defaults() {
        let l = parse(MIN).unwrap();
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        assert_eq!(l.def.strings.len(), 1);
        assert_eq!(l.def.fret_count, 24);
    }

    #[test]
    fn out_of_range_values_are_clamped_with_warnings() {
        let text = r#"
            schema_version = 1
            name = "bad"
            [[strings]]
            note = 5
            scale_length_m = 3.0
            t60_low_s = 1.0
            t60_high_s = 9.0
            inharmonicity = -1.0
        "#;
        let l = parse(text).unwrap();
        let s = &l.def.strings[0];
        assert!(s.note >= 23.0);
        assert_eq!(s.scale_length_m, 1.0);
        assert_eq!(s.t60_high_s, 1.0);
        assert_eq!(s.inharmonicity, 0.0);
        assert_eq!(l.warnings.len(), 4);
    }

    #[test]
    fn newer_schema_is_rejected() {
        let text = MIN.replace("schema_version = 1", "schema_version = 99");
        assert!(matches!(parse(&text), Err(Error::TooNew { found: 99 })));
    }

    #[test]
    fn missing_version_is_migrated() {
        let text = MIN.replace("schema_version = 1", "");
        assert_eq!(parse(&text).unwrap().def.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn too_many_strings_truncated() {
        let mut text = String::from("schema_version = 1\nname = \"x\"\n");
        for _ in 0..14 {
            text.push_str("[[strings]]\nnote = 50\nscale_length_m = 0.6\n");
        }
        let l = parse(&text).unwrap();
        assert_eq!(l.def.strings.len(), MAX_STRINGS);
    }

    #[test]
    fn angled_pickup_interpolates_per_string() {
        let text = r#"
            schema_version = 1
            name = "x"
            [[strings]]
            note = 64
            scale_length_m = 0.648
            [[strings]]
            note = 40
            scale_length_m = 0.648
            [[pickups]]
            name = "bridge"
            treble_m = 0.04
            bass_m = 0.05
        "#;
        let d = parse(text).unwrap().def;
        assert!((d.pickup_position_m(0, 0) - 0.04).abs() < 1e-6);
        assert!((d.pickup_position_m(0, 1) - 0.05).abs() < 1e-6);
    }

    #[test]
    fn schema_version_rejects_bad_types_and_overflows() {
        let s = MIN.replace("schema_version = 1", r#"schema_version = "99""#);
        assert!(matches!(parse(&s), Err(Error::Parse(_))));
        let neg = MIN.replace("schema_version = 1", "schema_version = -1");
        assert!(matches!(parse(&neg), Err(Error::Parse(_))));
        let big = MIN.replace("schema_version = 1", "schema_version = 4294967297");
        assert!(matches!(parse(&big), Err(Error::TooNew { .. })));
    }

    #[test]
    fn shipped_instruments_load_cleanly() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../instruments");
        let mut count = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "toml") {
                let l = load(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                assert!(l.warnings.is_empty(), "{}: {:?}", p.display(), l.warnings);
                count += 1;
            }
        }
        assert!(count > 0);
    }
}
