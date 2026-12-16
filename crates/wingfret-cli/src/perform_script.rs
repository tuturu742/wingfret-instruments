//! Performance scripts: notes, controllers, keyswitches and pitch bends played through the full
//! engine (performer, fingering, articulations), as a host would send them.
//!
//! ```toml
//! instrument = "../../instruments/wren.toml"   # relative to the script
//! duration_s = 4.0
//! [settings]                 # optional engine settings
//! pickup = "neck"            # bridge | bridge_middle | middle | middle_neck | neck
//! plucking = "fingers"       # pick | fingers
//! fretless = true
//! strings = "heavy"          # standard (default) | heavy
//! string_model = "modal"     # waveguide (default) | modal
//! piezo_mix = 1.0
//! # Basses start from the Bass entry's defaults: fingers at 140 mm, both pickups, keyswitch
//! # base 0 (below the lowest string).
//! [[events]]
//! t = 0.0
//! note = "A3"                # or key = 57; MIDI note names with C4 = 60
//! len = 0.5                  # optional: note-off after this many seconds
//! velocity = 0.8
//! [[events]]
//! t = 0.5
//! keyswitch = "palm_mute"    # normal | palm_mute | legato | slide | dead | harmonic | pinch | tap
//!                            # | slap | pop
//! [[events]]
//! t = 1.0
//! cc = 1                     # controller number with value 0..1
//! value = 1.0
//! [[events]]
//! t = 1.5
//! bend = 0.5                 # pitch wheel, -1..1
//! ```

use serde::Deserialize;
use std::path::{Path, PathBuf};
use wingfret_core::amp::Voicing;
use wingfret_core::cab::{Cab, CabModel, prepare_ir};
use wingfret_core::pickup::Selector;
use wingfret_core::rig::{CabChoice, Rig, RigSettings};
use wingfret_instrument::InstrumentDef;
use wingfret_perform::strum::{PATTERNS, StrumDirection, StrumMode, VoicingMode};
use wingfret_perform::{Articulation, BankKind, Engine, EngineSettings, InputEvent, Plucking};

#[derive(Debug, thiserror::Error)]
pub enum PlayError {
    #[error("cannot read script: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid script: {0}")]
    Parse(#[from] toml::de::Error),
    #[error(transparent)]
    Instrument(#[from] wingfret_instrument::Error),
    #[error("event {index}: {msg}")]
    Event { index: usize, msg: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    instrument: PathBuf,
    #[serde(default = "d_sr")]
    sample_rate: f32,
    #[serde(default = "d_dur")]
    duration_s: f32,
    #[serde(default)]
    settings: RawSettings,
    #[serde(default)]
    events: Vec<RawEvent>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawSettings {
    pickup: Option<String>,
    pick_position_mm: Option<f32>,
    vibrato_depth: Option<f32>,
    auto_legato: Option<bool>,
    noise: Option<f32>,
    fret_buzz: Option<f32>,
    pitch_glide: Option<f32>,
    string_beating: Option<f32>,
    humanize: Option<f32>,
    idle_mute: Option<bool>,
    plucking: Option<String>,
    fretless: Option<bool>,
    strings: Option<String>,
    string_model: Option<String>,
    piezo_mix: Option<f32>,
    /// off | clean | crunch | high_gain | bass
    amp: Option<String>,
    amp_gain: Option<f32>,
    amp_bass: Option<f32>,
    amp_mid: Option<f32>,
    amp_treble: Option<f32>,
    amp_level_db: Option<f32>,
    /// off | open_1x12 | closed_4x12 | bass_4x10 | bass_1x15
    cab: Option<String>,
    /// A WAV impulse response (relative to the script); used instead of `cab`.
    cab_ir: Option<String>,
    cab_mix: Option<f32>,
    keyswitch_base: Option<u8>,
    /// off | strum | pattern
    strum: Option<String>,
    /// as_played | guitar
    voicing: Option<String>,
    /// down | up | alternate
    direction: Option<String>,
    strum_ms: Option<f32>,
    /// Index into the pattern library.
    pattern: Option<u8>,
    swing: Option<f32>,
    /// Host tempo: the script plays as if the transport runs from beat 0 at this tempo.
    bpm: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    t: f32,
    note: Option<String>,
    key: Option<u8>,
    len: Option<f32>,
    #[serde(default = "d_vel")]
    velocity: f32,
    keyswitch: Option<String>,
    cc: Option<u8>,
    value: Option<f32>,
    bend: Option<f32>,
}

fn d_sr() -> f32 {
    48_000.0
}
fn d_dur() -> f32 {
    3.0
}
fn d_vel() -> f32 {
    0.8
}

/// A loaded performance script.
pub struct PlayScript {
    pub inst: InstrumentDef,
    /// Host tempo, if the script runs with a playing transport.
    pub bpm: Option<f64>,
    pub sample_rate: f32,
    pub duration_s: f32,
    pub settings: EngineSettings,
    /// Built-in amp and cabinet after the DI, and a user IR for it (channels, sample rate).
    pub rig: RigSettings,
    pub user_ir: Option<(Vec<Vec<f32>>, f32)>,
    /// Events with their time in seconds, in file order.
    pub events: Vec<(f32, InputEvent)>,
}

/// True if the file is a performance script (note-level events) rather than a string-level
/// event script (events with `kind = ...`).
pub fn is_perform_script(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| {
        !t.lines().any(|l| l.trim_start().starts_with("kind"))
            && t.lines().any(|l| {
                let l = l.trim_start();
                l.starts_with("note") || l.starts_with("keyswitch") || l.starts_with("key ")
            })
    })
}

/// Parse a note name such as "A3", "C#4" or "Eb2" (C4 = 60).
pub fn parse_note(s: &str) -> Option<u8> {
    let s = s.trim();
    let mut chars = s.chars();
    let base = match chars.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let (acc, oct) = if let Some(r) = rest.strip_prefix('#') {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b') {
        (-1, r)
    } else {
        (0, rest.as_str())
    };
    let octave: i32 = oct.parse().ok()?;
    u8::try_from((octave + 1) * 12 + base + acc).ok()
}

fn articulation(name: &str) -> Option<Articulation> {
    Some(match name {
        "normal" => Articulation::Normal,
        "palm_mute" => Articulation::PalmMute,
        "legato" => Articulation::Legato,
        "slide" => Articulation::Slide,
        "dead" => Articulation::Dead,
        "harmonic" => Articulation::Harmonic,
        "pinch" => Articulation::Pinch,
        "tap" => Articulation::Tap,
        "slap" => Articulation::Slap,
        "pop" => Articulation::Pop,
        _ => return None,
    })
}

/// Parses a string model name.
pub fn string_model(name: &str) -> Result<BankKind, PlayError> {
    match name {
        "waveguide" => Ok(BankKind::Waveguide),
        "modal" => Ok(BankKind::Modal),
        o => Err(PlayError::Event { index: 0, msg: format!("unknown string model {o}") }),
    }
}

pub fn load(path: &Path) -> Result<PlayScript, PlayError> {
    let raw: Raw = toml::from_str(&std::fs::read_to_string(path)?)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let inst = wingfret_instrument::load(&dir.join(&raw.instrument))?.def;
    let mut settings = EngineSettings::default();
    if inst.kind == wingfret_instrument::Kind::Bass {
        // The Bass entry's defaults.
        settings.plucking = Plucking::Fingers;
        settings.pick_position_m = 0.14;
        settings.pickups.selector = Selector::Middle;
    }
    // Preserve the original script mapping on instruments where it fits.
    if inst.strings.iter().any(|s| s.note < 38.0) {
        settings.performer.keyswitch_base = 0;
    }
    if let Some(p) = &raw.settings.plucking {
        settings.plucking = match p.as_str() {
            "pick" => Plucking::Pick,
            "fingers" => Plucking::Fingers,
            o => return Err(PlayError::Event { index: 0, msg: format!("unknown plucking {o}") }),
        };
    }
    if let Some(m) = raw.settings.piezo_mix {
        settings.piezo_mix = m.clamp(0.0, 1.0);
    }
    if let Some(f) = raw.settings.fretless {
        settings.fretless = f;
    }
    if let Some(s) = &raw.settings.strings {
        settings.heavy_strings = match s.as_str() {
            "standard" => false,
            "heavy" => true,
            o => {
                return Err(PlayError::Event {
                    index: 0,
                    msg: format!("unknown strings {o} (standard | heavy)"),
                });
            }
        };
    }
    if let Some(m) = &raw.settings.string_model {
        settings.string_model = string_model(m)?;
    }
    if let Some(k) = raw.settings.keyswitch_base {
        settings.performer.keyswitch_base = k.min(wingfret_perform::performer::MAX_KEYSWITCH_BASE);
    }
    if let Some(p) = &raw.settings.pickup {
        settings.pickups.selector = match p.as_str() {
            "bridge" => Selector::Bridge,
            "bridge_middle" => Selector::BridgeMiddle,
            "middle" => Selector::Middle,
            "middle_neck" => Selector::MiddleNeck,
            "neck" => Selector::Neck,
            other => {
                return Err(PlayError::Event { index: 0, msg: format!("unknown pickup {other}") });
            }
        };
    }
    if let Some(mm) = raw.settings.pick_position_mm {
        settings.pick_position_m = mm * 1e-3;
    }
    if let Some(d) = raw.settings.vibrato_depth {
        settings.performer.vibrato_depth = d;
    }
    if let Some(v) = raw.settings.noise {
        settings.noise = v.clamp(0.0, 1.0);
    }
    if let Some(v) = raw.settings.fret_buzz {
        settings.fret_buzz = v.clamp(0.0, 1.0);
    }
    settings.pitch_glide = raw.settings.pitch_glide.unwrap_or(1.0).clamp(0.0, 2.0);
    settings.string_beating = raw.settings.string_beating.unwrap_or(1.0).clamp(0.0, 1.0);
    if let Some(v) = raw.settings.humanize {
        settings.humanize = v.clamp(0.0, 1.0);
    }
    if let Some(v) = raw.settings.idle_mute {
        settings.idle_mute = v;
    }
    let bad =
        |what: &str, v: &str| PlayError::Event { index: 0, msg: format!("unknown {what} {v}") };
    let mut rig = RigSettings::default();
    if let Some(a) = &raw.settings.amp {
        rig.amp_on = a != "off";
        rig.amp.voicing = match a.as_str() {
            "off" => rig.amp.voicing,
            "clean" => Voicing::Clean,
            "crunch" => Voicing::Crunch,
            "high_gain" => Voicing::HighGain,
            "bass" => Voicing::Bass,
            o => return Err(bad("amp", o)),
        };
    }
    let a = &mut rig.amp;
    for (v, dst) in [
        (raw.settings.amp_gain, &mut a.gain),
        (raw.settings.amp_bass, &mut a.bass_db),
        (raw.settings.amp_mid, &mut a.mid_db),
        (raw.settings.amp_treble, &mut a.treble_db),
        (raw.settings.amp_level_db, &mut a.level_db),
    ] {
        if let Some(v) = v {
            *dst = v;
        }
    }
    if let Some(c) = &raw.settings.cab {
        rig.cab_on = c != "off";
        rig.cab = match c.as_str() {
            "off" => rig.cab,
            "open_1x12" => CabChoice::Builtin(CabModel::Open1x12),
            "closed_4x12" => CabChoice::Builtin(CabModel::Closed4x12),
            "bass_4x10" => CabChoice::Builtin(CabModel::Bass4x10),
            "bass_1x15" => CabChoice::Builtin(CabModel::Bass1x15),
            o => return Err(bad("cab", o)),
        };
    }
    let mut user_ir = None;
    if let Some(f) = &raw.settings.cab_ir {
        let (fs, chans) = crate::wav::read_channels(&dir.join(f))
            .map_err(|e| PlayError::Event { index: 0, msg: format!("cab_ir: {e}") })?;
        rig.cab_on = true;
        rig.cab = CabChoice::User;
        user_ir = Some((chans, fs as f32));
    }
    if let Some(m) = raw.settings.cab_mix {
        rig.cab_mix = m.clamp(0.0, 1.0);
    }
    let st = &mut settings.performer.strum;
    if let Some(m) = &raw.settings.strum {
        st.mode = match m.as_str() {
            "off" => StrumMode::Off,
            "strum" => StrumMode::Strum,
            "pattern" => StrumMode::Pattern,
            o => return Err(bad("strum mode", o)),
        };
    }
    if let Some(v) = &raw.settings.voicing {
        st.voicing = match v.as_str() {
            "as_played" => VoicingMode::AsPlayed,
            "guitar" => VoicingMode::Guitar,
            o => return Err(bad("voicing", o)),
        };
    }
    if let Some(d) = &raw.settings.direction {
        st.direction = match d.as_str() {
            "down" => StrumDirection::Down,
            "up" => StrumDirection::Up,
            "alternate" => StrumDirection::Alternate,
            o => return Err(bad("direction", o)),
        };
    }
    if let Some(ms) = raw.settings.strum_ms {
        st.time_ms = ms.clamp(0.0, 200.0);
    }
    if let Some(p) = raw.settings.pattern {
        st.pattern = p.min(PATTERNS.len() as u8 - 1);
    }
    if let Some(sw) = raw.settings.swing {
        st.swing = sw.clamp(0.0, 1.0);
    }
    if let Some(false) = raw.settings.auto_legato {
        settings.performer.legato = wingfret_perform::LegatoMode::Off;
    }
    let base = settings.performer.keyswitch_base;
    let mut events = Vec::new();
    for (index, e) in raw.events.iter().enumerate() {
        let err = |msg: &str| PlayError::Event { index, msg: msg.to_string() };
        if e.t < 0.0 {
            return Err(err("negative time"));
        }
        let key = match (&e.note, e.key) {
            (Some(n), _) => Some(parse_note(n).ok_or_else(|| err("bad note name"))?),
            (None, k) => k,
        };
        if let Some(key) = key {
            let velocity = e.velocity.clamp(0.0, 1.0);
            events.push((e.t, InputEvent::NoteOn { channel: 0, key, velocity, voice_id: None }));
            if let Some(len) = e.len {
                events.push((
                    e.t + len.max(0.0),
                    InputEvent::NoteOff { channel: 0, key, voice_id: None },
                ));
            }
        } else if let Some(k) = &e.keyswitch {
            let a = articulation(k).ok_or_else(|| err("unknown keyswitch"))?;
            let key = base + a.index();
            events
                .push((e.t, InputEvent::NoteOn { channel: 0, key, velocity: 1.0, voice_id: None }));
            events.push((e.t, InputEvent::NoteOff { channel: 0, key, voice_id: None }));
        } else if let Some(cc) = e.cc {
            let value = e.value.ok_or_else(|| err("cc needs a value"))?.clamp(0.0, 1.0);
            events.push((e.t, InputEvent::Cc { channel: 0, cc, value }));
        } else if let Some(b) = e.bend {
            events.push((e.t, InputEvent::PitchBend { channel: 0, value: b.clamp(-1.0, 1.0) }));
        } else {
            return Err(err("event needs note/key, keyswitch, cc or bend"));
        }
    }
    Ok(PlayScript {
        inst,
        bpm: raw.settings.bpm.filter(|b| *b > 0.0),
        sample_rate: raw.sample_rate,
        duration_s: raw.duration_s,
        settings,
        rig,
        user_ir,
        events,
    })
}

/// Render a performance script through the full engine (main output).
pub fn render(script: &PlayScript) -> Vec<f32> {
    let mut e = Engine::new(script.inst.clone(), script.sample_rate);
    e.set_settings(&script.settings);
    // Stable sort keeps file order for events at the same time.
    let mut evs = script.events.clone();
    evs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total = (script.duration_s * script.sample_rate) as usize;
    let mut out = vec![0.0f32; total];
    let mut pos = 0usize;
    let mut next = 0;
    while pos < total {
        // Set transport before queueing so the humaniser sees song beats even in the first second.
        if let Some(bpm) = script.bpm
            && bpm > 0.0
        {
            let spb = script.sample_rate as f64 * 60.0 / bpm;
            e.set_transport(Some((pos as f64 / spb, spb)));
        }
        // Queue the events of the next second; the engine places them sample-accurately.
        let horizon = pos + script.sample_rate as usize;
        while next < evs.len() && (evs[next].0 * script.sample_rate) as usize <= horizon {
            let at = ((evs[next].0 * script.sample_rate) as usize).max(pos);
            e.queue((at - pos) as u32, evs[next].1);
            next += 1;
        }
        let end = horizon.min(total);
        if let Some(bpm) = script.bpm
            && bpm > 0.0
        {
            // A host plays in blocks and reports its position at each one.
            let spb = script.sample_rate as f64 * 60.0 / bpm;
            let mut p = pos;
            while p < end {
                let q = (p + 512).min(end);
                e.set_transport(Some((p as f64 / spb, spb)));
                e.render(&mut out[p..q]);
                p = q;
            }
        } else {
            e.render(&mut out[pos..end]);
        }
        pos = end;
    }
    apply_rig(script, &mut out);
    out
}

/// The built-in amp and cabinet after the DI (left channel; a stereo IR's right side is dropped).
fn apply_rig(script: &PlayScript, out: &mut [f32]) {
    if script.rig.is_bypassed() {
        return;
    }
    let fs = script.sample_rate;
    let mut rig = Rig::new(fs);
    if let Some((chans, ir_fs)) = &script.user_ir
        && let Some(prepared) = prepare_ir(chans, *ir_fs, fs)
    {
        rig.set_user_cab(Some(Box::new(Cab::new(&prepared, fs))));
    }
    rig.configure(&script.rig);
    let mut right = vec![0.0f32; out.len()];
    rig.process(out, &mut right);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_names() {
        assert_eq!(parse_note("C4"), Some(60));
        assert_eq!(parse_note("A3"), Some(57));
        assert_eq!(parse_note("E2"), Some(40));
        assert_eq!(parse_note("C#4"), Some(61));
        assert_eq!(parse_note("Eb2"), Some(39));
        assert_eq!(parse_note("H2"), None);
    }
}
