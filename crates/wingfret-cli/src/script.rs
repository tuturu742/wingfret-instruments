//! Event scripts: TOML files describing an instrument, render settings and timed events.
//!
//! ```toml
//! instrument = "../../instruments/test6.toml"   # relative to the script
//! duration_s = 3.0
//! [[events]]
//! t = 0.0
//! kind = "pluck"     # pluck | stop | bend | damp | idle_mute | capo
//! string = 6         # 1 = highest string
//! fret = 3           # pluck and stop: fret to hold (pluck sets the stop first)
//! velocity = 0.8
//! ```

use crate::render::{BankEvent, RenderSpec, Signal};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use wingfret_instrument::InstrumentDef;

#[derive(Debug, thiserror::Error)]
pub enum ScriptError {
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
struct RawScript {
    instrument: PathBuf,
    #[serde(default = "d_sr")]
    sample_rate: f32,
    #[serde(default = "d_dur")]
    duration_s: f32,
    #[serde(default = "d_tap")]
    tap_m: f32,
    #[serde(default)]
    signal: RawSignal,
    #[serde(default = "d_ref")]
    reference_hz: f32,
    #[serde(default)]
    events: Vec<RawEvent>,
}

#[derive(Debug, Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum RawSignal {
    Displacement,
    #[default]
    Velocity,
    Bridge,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    t: f32,
    kind: String,
    string: Option<usize>,
    fret: Option<f32>,
    velocity: Option<f32>,
    position_m: Option<f32>,
    glide_ms: Option<f32>,
    semitones: Option<f32>,
    amount: Option<f32>,
    muted: Option<bool>,
}

fn d_sr() -> f32 {
    48_000.0
}
fn d_dur() -> f32 {
    3.0
}
fn d_tap() -> f32 {
    0.1
}
fn d_ref() -> f32 {
    440.0
}

/// A parsed script, ready to render.
#[derive(Debug, Clone)]
pub struct Script {
    pub instrument: InstrumentDef,
    pub instrument_warnings: Vec<String>,
    pub spec: RenderSpec,
    pub events: Vec<(f32, BankEvent)>,
}

pub fn load(path: &Path) -> Result<Script, ScriptError> {
    let text = std::fs::read_to_string(path)?;
    parse(&text, path.parent().unwrap_or(Path::new(".")))
}

pub fn parse(text: &str, base: &Path) -> Result<Script, ScriptError> {
    let raw: RawScript = toml::from_str(text)?;
    let loaded = wingfret_instrument::load(&base.join(&raw.instrument))?;
    let n = loaded.def.strings.len();
    let mut events = Vec::new();
    for (index, e) in raw.events.iter().enumerate() {
        let err = |msg: &str| ScriptError::Event { index, msg: msg.to_string() };
        let string = || -> Result<usize, ScriptError> {
            let s = e.string.ok_or_else(|| err("missing 'string'"))?;
            if s == 0 || s > n {
                return Err(err(&format!("string {s} out of range 1..={n}")));
            }
            Ok(s - 1)
        };
        let ev = match e.kind.as_str() {
            "pluck" => {
                let s = string()?;
                if let Some(fret) = e.fret {
                    events.push((e.t, BankEvent::Stop { string: s, fret, glide_ms: 0.0 }));
                }
                BankEvent::Pluck {
                    string: s,
                    position_m: e.position_m.unwrap_or(0.12),
                    velocity: e.velocity.unwrap_or(0.8),
                }
            }
            "stop" => BankEvent::Stop {
                string: string()?,
                fret: e.fret.ok_or_else(|| err("missing 'fret'"))?,
                glide_ms: e.glide_ms.unwrap_or(0.0),
            },
            "bend" => BankEvent::Bend {
                string: string()?,
                semitones: e.semitones.ok_or_else(|| err("missing 'semitones'"))?,
                glide_ms: e.glide_ms.unwrap_or(0.0),
            },
            "damp" => BankEvent::Damp { string: string()?, amount: e.amount.unwrap_or(1.0) },
            "idle_mute" => {
                BankEvent::IdleMute { string: string()?, muted: e.muted.unwrap_or(true) }
            }
            "capo" => BankEvent::Capo { fret: e.fret.ok_or_else(|| err("missing 'fret'"))? },
            other => return Err(err(&format!("unknown kind '{other}'"))),
        };
        events.push((e.t, ev));
    }
    let spec = RenderSpec {
        sample_rate: raw.sample_rate,
        duration_s: raw.duration_s,
        tap_m: raw.tap_m,
        signal: match raw.signal {
            RawSignal::Displacement => Signal::Displacement,
            RawSignal::Velocity => Signal::Velocity,
            RawSignal::Bridge => Signal::Bridge,
        },
        reference_hz: raw.reference_hz,
        block: 256,
    };
    Ok(Script { instrument: loaded.def, instrument_warnings: loaded.warnings, spec, events })
}
