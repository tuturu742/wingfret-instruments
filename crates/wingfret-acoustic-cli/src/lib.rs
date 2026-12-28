//! Command-line harness for the acoustic engine (A4b).
//!
//! Reads a performance as JSON lines and runs it through the engine. [`run`] uses the
//! recording fake bank, so the bank calls can be dumped and compared with an expected log.
//! [`render`] uses the real string bank and transducers with one of the launch models and
//! returns stereo audio.
//!
//! Input: the first line is a header, every other line one event.
//! Header keys used: `courses_open_midi` (one list per course, members in downstroke order),
//! `primary_member`, and optionally `model` (`uke4` ends at fret 18, anything else at 20),
//! `rate_hz`, `block_frames`, `duration_samples`, `seed`, `timing_mode`, `controls_initial`
//! (control keys as in `Control::spec`). Other header keys are ignored.
//! Event keys: `t` in samples, `event` (or `type`): `note_on`, `note_off`, `choke`, `cc`,
//! `strum`, `body_knock`, `panic`. A velocity above 1 is read as a MIDI byte.
//! A body knock takes a required `strength` and optional `brightness` (default 0.48),
//! both in the inclusive range 0 to 1.

use serde_json::{Value, json};
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, BodyMode, Control, Controls, CourseDef, CourseIndex, Gesture,
    MAX_BODY_MODES, Main, MemberDef, Note, OutputBuses, RenderCounters, RenderHarness, Stroke,
    Timed, Transport,
};
use wingfret_acoustic_perform::engine::{Diagnostics, Engine};
use wingfret_acoustic_perform::fake::{BankCall, FakeBank, FakeTransducers, LOG_CAPACITY};
use wingfret_acoustic_perform::pairs;

#[derive(Clone, Debug)]
pub struct Fixture {
    /// The header's `model`, if it names one.
    pub model: Option<String>,
    pub def: AcousticDef,
    pub rate_hz: f32,
    pub block_frames: usize,
    pub duration_samples: u64,
    pub seed: u64,
    pub controls: Controls,
    /// `(sample, event)`, in file order. Times never decrease.
    pub events: Vec<(u64, AcousticEvent)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// One JSON object per bank call, in the order the bank received them.
    pub lines: Vec<String>,
    pub counters: RenderCounters,
    pub diagnostics: Diagnostics,
    pub pairs: pairs::Counters,
    pub held_at_end: usize,
}

fn uint(v: &Value, key: &str, line: usize) -> Result<u64, String> {
    v.get(key).and_then(Value::as_u64).ok_or(format!("line {line}: `{key}` must be a whole number"))
}

fn byte(v: &Value, key: &str, limit: u64, line: usize) -> Result<u8, String> {
    let n = uint(v, key, line)?;
    if n < limit { Ok(n as u8) } else { Err(format!("line {line}: `{key}` {n} is out of range")) }
}

fn stroke(v: &Value, line: usize) -> Result<Stroke, String> {
    match v.get("stroke").and_then(Value::as_str) {
        None | Some("down") => Ok(Stroke::Down),
        Some("up") => Ok(Stroke::Up),
        Some(other) => Err(format!("line {line}: unknown stroke `{other}`")),
    }
}

fn gesture(v: &Value, line: usize) -> Result<Gesture, String> {
    Ok(match v.get("gesture").and_then(Value::as_str) {
        None | Some("pick") => Gesture::Pick,
        Some("finger") => Gesture::Finger,
        Some("thumb") => Gesture::Thumb,
        Some("nail") => Gesture::Nail,
        Some("string_tap") => Gesture::StringTap,
        Some("hammer") => Gesture::Hammer,
        Some("dead") => Gesture::Dead,
        Some("harmonic") => Gesture::Harmonic,
        Some(other) => return Err(format!("line {line}: unknown gesture `{other}`")),
    })
}

fn note(v: &Value, line: usize) -> Result<Note, String> {
    let note_id = match v.get("note_id") {
        None | Some(Value::Null) => None,
        Some(id) => Some(
            id.as_i64()
                .and_then(|id| i32::try_from(id).ok())
                .ok_or(format!("line {line}: `note_id` must be a 32-bit whole number"))?,
        ),
    };
    Ok(Note { channel: byte(v, "channel", 16, line)?, key: byte(v, "key", 128, line)?, note_id })
}

// Match the acoustic preview for strength-only performances.
const DEFAULT_KNOCK_BRIGHTNESS: f32 = 0.48;

fn event(v: &Value, courses: usize, line: usize) -> Result<AcousticEvent, String> {
    let kind = v
        .get("event")
        .or_else(|| v.get("type"))
        .and_then(Value::as_str)
        .ok_or(format!("line {line}: no `event`"))?;
    let event = match kind {
        "note_on" => {
            let velocity = v
                .get("velocity")
                .and_then(Value::as_f64)
                .ok_or(format!("line {line}: `velocity` must be a number"))?;
            let velocity = if velocity > 1.0 { velocity / 127.0 } else { velocity };
            let course = match v.get("course") {
                None | Some(Value::Null) => None,
                Some(_) => Some(CourseIndex(byte(v, "course", courses as u64, line)?)),
            };
            AcousticEvent::NoteOn {
                note: note(v, line)?,
                velocity: velocity as f32,
                course,
                stroke: stroke(v, line)?,
                gesture: gesture(v, line)?,
            }
        }
        "note_off" => AcousticEvent::NoteOff { target: note(v, line)?.into(), velocity: 0.0 },
        "choke" => AcousticEvent::Choke { target: note(v, line)?.into() },
        "cc" => AcousticEvent::Cc {
            channel: byte(v, "channel", 16, line)?,
            cc: byte(v, "cc", 128, line)?,
            value: byte(v, "value", 128, line)?,
        },
        "strum" => AcousticEvent::Strum { stroke: stroke(v, line)? },
        "body_knock" => {
            let unit = |key: &str| {
                v.get(key)
                    .and_then(Value::as_f64)
                    .filter(|value| (0.0..=1.0).contains(value))
                    .map(|value| value as f32)
                    .ok_or_else(|| format!("line {line}: `{key}` must be a number from 0 to 1"))
            };
            AcousticEvent::BodyKnock {
                strength: unit("strength")?,
                brightness: if v.get("brightness").is_some() {
                    unit("brightness")?
                } else {
                    DEFAULT_KNOCK_BRIGHTNESS
                },
            }
        }
        "panic" => AcousticEvent::Panic,
        other => return Err(format!("line {line}: unknown event `{other}`")),
    };
    if event.is_valid(courses) { Ok(event) } else { Err(format!("line {line}: invalid {kind}")) }
}

/// Builds the model the header describes. String data the fake bank does not read is nominal.
fn def(header: &Value) -> Result<AcousticDef, String> {
    let courses = header
        .get("courses_open_midi")
        .and_then(Value::as_array)
        .ok_or("header: `courses_open_midi` must be a list of courses")?;
    let primary = header
        .get("primary_member")
        .and_then(Value::as_array)
        .ok_or("header: `primary_member` must be a list")?;
    if courses.is_empty() || courses.len() > 6 || primary.len() != courses.len() {
        return Err("header: one to six courses, each with a primary member".into());
    }
    let last_fret =
        if header.get("model").and_then(Value::as_str) == Some("uke4") { 18 } else { 20 };
    let mut members = Vec::new();
    let mut defs = Vec::new();
    for (pitches, primary) in courses.iter().zip(primary) {
        let pitches = pitches.as_array().filter(|p| matches!(p.len(), 1 | 2));
        let pitches = pitches.ok_or("header: a course has one or two members")?;
        let primary_member = primary.as_u64().filter(|&p| (p as usize) < pitches.len());
        let primary_member =
            primary_member.ok_or("header: a primary member is out of range")? as u8;
        let base = members.len() as u8;
        for pitch in pitches {
            let open_midi = pitch.as_u64().filter(|&p| p < 128).ok_or("header: open pitch")? as u8;
            members.push(MemberDef {
                open_midi,
                scale_length_m: 0.648,
                linear_density_kg_per_m: 0.001,
                diameter_m: 0.0004,
                wound: false,
                detune_cents: 0.0,
                t60_low_s: 4.0,
                t60_high_s: 1.0,
                loss_corner_hz: 1500.0,
                inharmonicity: 0.0,
                intonation_cents: 0.0,
                pluck_offset_m: 0.0,
            });
        }
        defs.push(CourseDef {
            members: [base, if pitches.len() == 2 { base + 1 } else { 0 }],
            count: pitches.len() as u8,
            primary_member,
            first_fret: 0,
            last_fret,
        });
    }
    Ok(AcousticDef {
        velocity_exponent: 1.0,
        velocity_hardness: 0.0,
        velocity_contact_octaves: 0.0,
        excitation_impedance_ref_kg_per_s: 0.0,
        excitation_length_exponent: 0.0,
        piezo_trim_db: 0.0,
        tight_timing: header.get("timing_mode").and_then(Value::as_str) == Some("tight"),
        hf_radiation_gain: 0.0,
        hf_radiation_corner_hz: 2000.0,
        courses: defs,
        members,
        modes: Vec::new(),
    })
}

pub fn read_fixture(text: &str) -> Result<Fixture, String> {
    let mut lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty());
    let (_, first) = lines.next().ok_or("empty file")?;
    let header: Value = serde_json::from_str(first).map_err(|e| format!("header: {e}"))?;
    let def = def(&header)?;
    let mut controls = Controls::default();
    if let Some(initial) = header.get("controls_initial") {
        let initial = initial.as_object().ok_or("header: `controls_initial` must be an object")?;
        for (key, value) in initial {
            let control = Control::ALL.into_iter().find(|c| c.spec().key == key.as_str());
            let control = control.ok_or(format!("header: unknown control `{key}`"))?;
            let value =
                value.as_f64().ok_or(format!("header: control `{key}` must be a number"))?;
            controls.set(control, value as f32);
        }
    }
    let mut events = Vec::new();
    let mut last = 0;
    for (index, text) in lines {
        let line = index + 1;
        let v: Value = serde_json::from_str(text).map_err(|e| format!("line {line}: {e}"))?;
        let t = uint(&v, "t", line)?;
        if t < last {
            return Err(format!("line {line}: time {t} is before the line above"));
        }
        last = t;
        events.push((t, event(&v, def.courses.len(), line)?));
    }
    let rate_hz = header.get("rate_hz").and_then(Value::as_f64).unwrap_or(48_000.0) as f32;
    let block_frames = header.get("block_frames").and_then(Value::as_u64).unwrap_or(128) as usize;
    if !(1..=8192).contains(&block_frames) || !(8_000.0..=384_000.0).contains(&rate_hz) {
        return Err("header: `block_frames` or `rate_hz` is out of range".into());
    }
    // Without a stated length, one second after the last event.
    let duration_samples = match header.get("duration_samples") {
        Some(v) => v.as_u64().ok_or("header: `duration_samples` must be a whole number")?,
        None => last.checked_add(rate_hz as u64).ok_or("the performance is too long")?,
    };
    let seed = header.get("seed").and_then(Value::as_u64).unwrap_or(1);
    let model = header.get("model").and_then(Value::as_str).map(str::to_owned);
    Ok(Fixture { model, def, rate_hz, block_frames, duration_samples, seed, controls, events })
}

/// Feeds the fixture's events to `render_block` in blocks of `block` frames, with two buffers
/// of the block's length to fill.
///
/// The run ends one sample after the later of the stated duration and the last event, for
/// every block size, so releases that sit on the duration itself are still taken.
fn drive(
    fixture: &Fixture,
    block: usize,
    mut render_block: impl FnMut(&[Timed<AcousticEvent>], &mut [f32], &mut [f32]) -> Result<(), String>,
) -> Result<(), String> {
    let (mut left, mut right) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut timed = Vec::new();
    let mut next = 0;
    let mut start = 0u64;
    let end = fixture
        .duration_samples
        .max(fixture.events.last().map_or(0, |e| e.0))
        .checked_add(1)
        .ok_or("the performance is too long")?;
    while start < end {
        let frames = (end - start).min(block as u64);
        timed.clear();
        while let Some(&(t, event)) = fixture.events.get(next).filter(|e| e.0 < start + frames) {
            timed.push(Timed { offset_samples: (t - start) as u32, event });
            next += 1;
        }
        let n = frames as usize;
        render_block(&timed, &mut left[..n], &mut right[..n])
            .map_err(|e| format!("render at {start}: {e}"))?;
        start += frames;
    }
    Ok(())
}

/// The launch models by name.
pub const MODELS: [&str; 7] = [
    "steel6",
    "steel12",
    "nylon6",
    "uke4-concert-high-g",
    "uke4-concert-low-g",
    "uke4-tenor-high-g",
    "uke4-tenor-low-g",
];

/// The launch model of that name.
pub fn model(name: &str) -> Option<AcousticDef> {
    use wingfret_acoustic_models::{UkeScale, UkeTuning, nylon6, steel6, steel12, uke4};
    Some(match name {
        "steel6" => steel6(),
        "steel12" => steel12(),
        "nylon6" => nylon6(),
        "uke4-concert-high-g" => uke4(UkeScale::Concert, UkeTuning::HighG),
        "uke4-concert-low-g" => uke4(UkeScale::Concert, UkeTuning::LowG),
        "uke4-tenor-high-g" => uke4(UkeScale::Tenor, UkeTuning::HighG),
        "uke4-tenor-low-g" => uke4(UkeScale::Tenor, UkeTuning::LowG),
        _ => return None,
    })
}

/// Stereo audio of a performance on a real model.
#[derive(Clone, Debug, PartialEq)]
pub struct Rendered {
    pub rate_hz: f32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub counters: RenderCounters,
    pub diagnostics: Diagnostics,
    pub pairs: pairs::Counters,
    pub held_at_end: usize,
}

/// Why the fixture's strings are not the model's, or `None` when they are: the same courses,
/// each with the same open pitches in the same order and the same primary member.
fn mismatch(fixture: &AcousticDef, real: &AcousticDef) -> Option<String> {
    if fixture.courses.len() != real.courses.len() {
        return Some(format!(
            "the fixture has {} courses and the model {}",
            fixture.courses.len(),
            real.courses.len()
        ));
    }
    let pitches = |def: &AcousticDef, c: usize| -> Vec<u8> {
        let course = &def.courses[c];
        (0..usize::from(course.count))
            .map(|i| def.members[usize::from(course.members[i])].open_midi)
            .collect()
    };
    for c in 0..real.courses.len() {
        let (got, want) = (pitches(fixture, c), pitches(real, c));
        if got != want {
            return Some(format!("course {c} is {got:?} in the fixture and {want:?} in the model"));
        }
        let (got, want) = (fixture.courses[c].primary_member, real.courses[c].primary_member);
        if got != want {
            return Some(format!(
                "course {c} has primary member {got} in the fixture and {want} in the model"
            ));
        }
    }
    None
}

/// Renders the fixture through the engine with the real string bank and transducers.
///
/// The model is `name`, or the fixture's own `model` when `None`. The fixture is refused when
/// its courses are not the model's, since its events were written for other strings. The
/// model's own string data, velocity curve and body are used; of the header only the timing
/// mode, the controls, the seed, the rate and the length apply.
///
/// The audio is one frame longer than the later of `duration_samples` and the last event's
/// time, as the call log is, so that an event on the last sample is taken: 48 001 frames for
/// a duration of 48 000. A measurement over `[0, duration_samples)` leaves that frame out.
pub fn render(
    fixture: &Fixture,
    name: Option<&str>,
    block_frames: Option<usize>,
) -> Result<Rendered, String> {
    render_with_body(fixture, name, block_frames, None)
}

/// Limits of a body file. Inside them every mode is a passive resonator: positive mass and
/// positive damping. A file outside them is refused, not clamped, so that a render is never
/// of a body other than the one in the file.
pub const BODY_FREQUENCY_HZ: (f64, f64) = (20.0, 20_000.0);
pub const BODY_Q: (f64, f64) = (1.0, 500.0);
pub const BODY_MASS_KG: (f64, f64) = (1.0e-3, 100.0);
pub const BODY_RADIATION: f64 = 16.0;
pub const BODY_AXIS_DEG: f64 = 360.0;
pub const BODY_HF_GAIN: f64 = 4.0;
pub const BODY_HF_CORNER_HZ: (f64, f64) = (1000.0, 4000.0);
pub const BODY_PIEZO_TRIM_DB: f64 = 24.0;

/// A body read from a file. The three values beside the modes replace the model's when the
/// file gives them and leave the model's alone when it does not.
#[derive(Clone, Debug)]
pub struct Body {
    pub modes: Vec<BodyMode>,
    pub hf_radiation_gain: Option<f32>,
    pub hf_radiation_corner_hz: Option<f32>,
    pub piezo_trim_db: Option<f32>,
}

const BODY_KEYS: [&str; 6] = [
    "frequency_hz",
    "q",
    "effective_mass_kg",
    "radiation_monopole",
    "radiation_dipole",
    "radiation_axis_deg",
];

/// Reads a body file:
///
/// ```json
/// {"modes": [{"frequency_hz": 100.0, "q": 30.0, "effective_mass_kg": 0.1,
///             "radiation_monopole": 0.7, "radiation_dipole": 0.3, "radiation_axis_deg": 90.0}],
///  "hf_radiation_gain": 0.25, "hf_radiation_corner_hz": 2000.0, "piezo_trim_db": 0.0}
/// ```
///
/// One to `MAX_BODY_MODES` modes, every field of a mode required. The three values beside
/// `modes` are optional. Nothing else is allowed, so a misspelt key is an error and not a
/// default, and every value must be a finite number inside the limits above.
pub fn read_body(text: &str) -> Result<Body, String> {
    fn number(
        object: &serde_json::Map<String, Value>,
        key: &str,
        (lo, hi): (f64, f64),
        whose: &str,
    ) -> Result<Option<f64>, String> {
        let Some(v) = object.get(key) else { return Ok(None) };
        let x = v.as_f64().ok_or_else(|| format!("{whose}: `{key}` is not a number"))?;
        // A range check alone lets NaN through on neither side; say finite first.
        if !x.is_finite() || !(lo..=hi).contains(&x) {
            return Err(format!("{whose}: `{key}` is {x}, outside {lo} to {hi}"));
        }
        Ok(Some(x))
    }
    let v: Value = serde_json::from_str(text).map_err(|e| format!("body file: {e}"))?;
    let top = v.as_object().ok_or("body file: not an object")?;
    const TOP_KEYS: [&str; 4] =
        ["modes", "hf_radiation_gain", "hf_radiation_corner_hz", "piezo_trim_db"];
    if let Some(key) = top.keys().find(|k| !TOP_KEYS.contains(&k.as_str())) {
        return Err(format!("body file: unknown key `{key}`"));
    }
    let list = top.get("modes").and_then(Value::as_array).ok_or("body file: no `modes` list")?;
    if !(1..=MAX_BODY_MODES).contains(&list.len()) {
        return Err(format!("body file: {} modes; 1 to {MAX_BODY_MODES} allowed", list.len()));
    }
    let mut modes = Vec::with_capacity(list.len());
    for (i, entry) in list.iter().enumerate() {
        let whose = format!("body mode {i}");
        let entry = entry.as_object().ok_or_else(|| format!("{whose}: not an object"))?;
        if let Some(key) = entry.keys().find(|k| !BODY_KEYS.contains(&k.as_str())) {
            return Err(format!("{whose}: unknown key `{key}`"));
        }
        let field = |key: &str, range: (f64, f64)| -> Result<f64, String> {
            number(entry, key, range, &whose)?.ok_or_else(|| format!("{whose}: no `{key}`"))
        };
        modes.push(BodyMode {
            frequency_hz: field("frequency_hz", BODY_FREQUENCY_HZ)?,
            q: field("q", BODY_Q)?,
            effective_mass_kg: field("effective_mass_kg", BODY_MASS_KG)?,
            radiation_monopole: field("radiation_monopole", (-BODY_RADIATION, BODY_RADIATION))?
                as f32,
            radiation_dipole: field("radiation_dipole", (-BODY_RADIATION, BODY_RADIATION))? as f32,
            radiation_axis_deg: field("radiation_axis_deg", (-BODY_AXIS_DEG, BODY_AXIS_DEG))?
                as f32,
        });
    }
    let beside = |key: &str, range: (f64, f64)| -> Result<Option<f32>, String> {
        Ok(number(top, key, range, "body file")?.map(|x| x as f32))
    };
    Ok(Body {
        modes,
        hf_radiation_gain: beside("hf_radiation_gain", (-BODY_HF_GAIN, BODY_HF_GAIN))?,
        hf_radiation_corner_hz: beside("hf_radiation_corner_hz", BODY_HF_CORNER_HZ)?,
        piezo_trim_db: beside("piezo_trim_db", (-BODY_PIEZO_TRIM_DB, BODY_PIEZO_TRIM_DB))?,
    })
}

/// `render` on the named model with its body replaced by `body`, as `read_body` gives it.
/// For trying a body that is not in the repository: the model's strings, losses and velocity
/// curve stay, and so do the three values beside the modes that the file leaves out. A mode at or above 0.45 of the sample rate is refused, and so is a definition
/// that no longer validates.
pub fn render_with_body(
    fixture: &Fixture,
    name: Option<&str>,
    block_frames: Option<usize>,
    body: Option<&Body>,
) -> Result<Rendered, String> {
    use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
    let block = block_frames.unwrap_or(fixture.block_frames);
    if !(1..=8192).contains(&block) {
        return Err(format!("block size {block} is outside 1 to 8192"));
    }
    let name = name
        .or(fixture.model.as_deref())
        .ok_or_else(|| format!("no model named; one of {}", MODELS.join(", ")))?;
    let mut def = model(name)
        .ok_or_else(|| format!("unknown model `{name}`; one of {}", MODELS.join(", ")))?;
    if let Some(why) = mismatch(&fixture.def, &def) {
        return Err(format!("the fixture does not fit `{name}`: {why}"));
    }
    def.tight_timing = fixture.def.tight_timing;
    if let Some(body) = body {
        let modes = &body.modes;
        let limit_hz = 0.45 * f64::from(fixture.rate_hz);
        if let Some(i) = modes.iter().position(|m| m.frequency_hz >= limit_hz) {
            return Err(format!(
                "body mode {i}: {} Hz is not under {limit_hz} Hz, 0.45 of the sample rate",
                modes[i].frequency_hz
            ));
        }
        def.modes = modes.clone();
        def.hf_radiation_gain = body.hf_radiation_gain.unwrap_or(def.hf_radiation_gain);
        def.hf_radiation_corner_hz =
            body.hf_radiation_corner_hz.unwrap_or(def.hf_radiation_corner_hz);
        def.piezo_trim_db = body.piezo_trim_db.unwrap_or(def.piezo_trim_db);
        def.validate(440.0).map_err(|e| format!("`{name}` with this body: {e:?}"))?;
    }
    let mut engine: Engine<AcousticBank, AcousticTransducers> =
        Engine::prepare(&def, fixture.rate_hz, block, fixture.controls, fixture.seed)
            .map_err(|e| format!("prepare: {e:?}"))?;
    let (mut left, mut right) = (Vec::new(), Vec::new());
    drive(fixture, block, |events, l, r| {
        let out = OutputBuses { main: Main::Stereo(l, r), mic: None, piezo: None };
        engine.render(Transport::default(), &[], events, out).map_err(|e| format!("{e:?}"))?;
        left.extend_from_slice(l);
        right.extend_from_slice(r);
        Ok(())
    })?;
    if left.iter().chain(&right).any(|x| !x.is_finite()) {
        return Err("the render is not finite".into());
    }
    Ok(Rendered {
        rate_hz: fixture.rate_hz,
        left,
        right,
        counters: engine.counters(),
        diagnostics: engine.diagnostics(),
        pairs: engine.pairs().counters(),
        held_at_end: engine.ledger().len(),
    })
}

/// Refuses an output path that is the input file under any name: the same path written
/// another way, a symbolic link to it or a hard link to it. An output that does not exist yet
/// cannot be the input.
pub fn check_output(input: &std::path::Path, out: &std::path::Path) -> Result<(), String> {
    check_not_input(input, out, "performance")
}

/// The same for any input file of a render, named in the refusal: `what` is "performance" or
/// "body file".
pub fn check_not_input(
    input: &std::path::Path,
    out: &std::path::Path,
    what: &str,
) -> Result<(), String> {
    let same = match (std::fs::canonicalize(input), std::fs::canonicalize(out)) {
        (Ok(a), Ok(b)) if a == b => true,
        (Ok(_), Ok(_)) => same_inode(input, out),
        _ => false,
    };
    if same {
        return Err(format!(
            "{} is the {what} itself; the render would overwrite it",
            out.display()
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn same_inode(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_inode(_: &std::path::Path, _: &std::path::Path) -> bool {
    false
}

/// Writes the render as a stereo 32-bit float WAV file.
pub fn write_wav(path: &std::path::Path, rendered: &Rendered) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rendered.rate_hz as u32,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let fail = |e: hound::Error| format!("{}: {e}", path.display());
    let mut writer = hound::WavWriter::create(path, spec).map_err(fail)?;
    for (l, r) in rendered.left.iter().zip(&rendered.right) {
        writer.write_sample(*l).map_err(fail)?;
        writer.write_sample(*r).map_err(fail)?;
    }
    writer.finalize().map_err(fail)
}

/// Renders the fixture in blocks of `block_frames` (the header's when `None`) through the
/// engine with the fake bank and returns the bank calls as JSON lines. Fails rather than
/// return a dump the fake bank's bounded log has cut short.
pub fn run(fixture: &Fixture, block_frames: Option<usize>) -> Result<Run, String> {
    let block = block_frames.unwrap_or(fixture.block_frames);
    if !(1..=8192).contains(&block) {
        return Err(format!("block size {block} is outside 1 to 8192"));
    }
    let mut engine: Engine<FakeBank, FakeTransducers> =
        Engine::prepare(&fixture.def, fixture.rate_hz, block, fixture.controls, fixture.seed)
            .map_err(|e| format!("prepare: {e:?}"))?;
    drive(fixture, block, |events, left, _| {
        let out = OutputBuses { main: Main::Mono(left), mic: None, piezo: None };
        engine.render(Transport::default(), &[], events, out).map_err(|e| format!("{e:?}"))
    })?;
    if engine.bank().log_overflowed {
        return Err(format!(
            "the performance makes more than {LOG_CAPACITY} bank calls; the dump would be cut short"
        ));
    }

    // Member index -> (course, open pitch, is primary).
    let mut member = Vec::new();
    for (c, course) in fixture.def.courses.iter().enumerate() {
        for i in 0..course.count {
            let m = usize::from(course.members[usize::from(i)]);
            member.push((c, fixture.def.members[m].open_midi, i == course.primary_member));
        }
    }
    let mut stop = vec![0.0f32; member.len()];
    let mut lines = Vec::new();
    for (t, call) in &engine.bank().log {
        let line = match *call {
            BankCall::Stop { member: m, stop_frets, .. } => {
                stop[usize::from(m)] = stop_frets;
                continue;
            }
            BankCall::Excite { member: m, excitation } => {
                let (course, open_midi, primary) = member[usize::from(m)];
                let frets = stop[usize::from(m)];
                json!({
                    "t": t, "call": "excite", "course": course, "member": m,
                    "stop_frets": frets, "sounding_midi": f32::from(open_midi) + frets,
                    "primary": primary, "strength": excitation.strength,
                    "upstroke": excitation.upstroke,
                })
            }
            BankCall::Retake { member: m, fade_ms } => {
                json!({"t": t, "call": "retake", "course": member[usize::from(m)].0, "member": m, "fade_ms": fade_ms})
            }
            BankCall::Damping { member: m, amount } => {
                json!({"t": t, "call": "damping", "course": member[usize::from(m)].0, "member": m, "amount": amount})
            }
            BankCall::Knock(knock) => {
                json!({"t": t, "call": "knock", "strength": knock.strength, "brightness": knock.brightness})
            }
            BankCall::ReferenceHz(_)
            | BankCall::WaveSpeed { .. }
            | BankCall::PalmMute { .. }
            | BankCall::Harmonic { .. } => continue,
        };
        lines.push(line.to_string());
    }
    Ok(Run {
        lines,
        counters: engine.counters(),
        diagnostics: engine.diagnostics(),
        pairs: engine.pairs().counters(),
        held_at_end: engine.ledger().len(),
    })
}
