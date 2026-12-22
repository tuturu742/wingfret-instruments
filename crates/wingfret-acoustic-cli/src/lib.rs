//! Command-line harness for the acoustic engine (A4b).
//!
//! Reads a performance as JSON lines and runs it through the engine with the recording fake
//! bank, so the bank calls can be dumped and compared with an expected log. No audio yet: the
//! real bank and transducers are wired in once A1 and A2 are on a shared branch.
//!
//! Input: the first line is a header, every other line one event.
//! Header keys used: `courses_open_midi` (one list per course, members in downstroke order),
//! `primary_member`, and optionally `model` (`uke4` ends at fret 18, anything else at 20),
//! `rate_hz`, `block_frames`, `duration_samples`, `seed`, `timing_mode`, `controls_initial`
//! (control keys as in `Control::spec`). Other header keys are ignored.
//! Event keys: `t` in samples, `event` (or `type`): `note_on`, `note_off`, `choke`, `cc`,
//! `strum`, `panic`. A velocity above 1 is read as a MIDI byte.

use serde_json::{Value, json};
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, Control, Controls, CourseDef, CourseIndex, Gesture, Main,
    MemberDef, Note, OutputBuses, RenderCounters, RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_perform::engine::{Diagnostics, Engine};
use wingfret_acoustic_perform::fake::{BankCall, FakeBank, FakeTransducers, LOG_CAPACITY};
use wingfret_acoustic_perform::pairs;

#[derive(Clone, Debug)]
pub struct Fixture {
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
    Ok(Fixture { def, rate_hz, block_frames, duration_samples, seed, controls, events })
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
    let mut main = vec![0.0f32; block];
    let mut timed = Vec::new();
    let mut next = 0;
    let mut start = 0u64;
    // The run ends one sample after the later of the stated duration and the last event, for
    // every block size, so releases that sit on the duration itself are still taken.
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
        let main = &mut main[..frames as usize];
        let out = OutputBuses { main: Main::Mono(main), mic: None, piezo: None };
        engine
            .render(Transport::default(), &[], &timed, out)
            .map_err(|e| format!("render at {start}: {e:?}"))?;
        start += frames;
    }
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
