//! The piezo against the magnetic pickups on every instrument: turning "Piezo Mix" up changes
//! the tone, not the loudness, and a hard strum through the piezo stays under the limiter.

use wingfret_instrument::InstrumentDef;
use wingfret_perform::strum::{StrumMode, VoicingMode};
use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent};

const FS: f32 = 48_000.0;
const INSTRUMENTS: [&str; 9] =
    ["wren", "kestrel", "noctule", "tawny", "vesper", "swift", "rook", "linnet", "serotine"];

fn load(name: &str) -> InstrumentDef {
    let path = format!("{}/../../instruments/{name}.toml", env!("CARGO_MANIFEST_DIR"));
    wingfret_instrument::load(std::path::Path::new(&path)).unwrap().def
}

fn settings(inst: &InstrumentDef, mix: f32, model: BankKind) -> EngineSettings {
    let mut st = EngineSettings { piezo_mix: mix, string_model: model, ..Default::default() };
    if inst.kind == wingfret_instrument::Kind::Bass {
        // The Bass entry's defaults: fingers, both pickups, keyswitches out of the way.
        st.performer.keyswitch_base = 0;
        st.plucking = wingfret_perform::Plucking::Fingers;
        st.pick_position_m = 0.14;
        st.pickups.selector = wingfret_core::pickup::Selector::Middle;
    }
    st
}

fn power_db(x: &[f32]) -> f64 {
    10.0 * (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).log10()
}

/// Every string, one note each (3 frets up), 1 s apiece: mean power.
fn notes(inst: &InstrumentDef, mix: f32, model: BankKind) -> f64 {
    let mut all = Vec::new();
    for sd in &inst.strings {
        let mut e = Engine::new(inst.clone(), FS);
        e.set_settings(&settings(inst, mix, model));
        let key = sd.note as u8 + 3;
        e.handle(InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None });
        let mut x = vec![0.0f32; FS as usize];
        e.render(&mut x);
        all.extend(x);
    }
    power_db(&all)
}

/// All open strings, 10 ms apart, then 2 s ringing.
fn open_strum(inst: &InstrumentDef, mix: f32, vel: f32) -> Vec<f32> {
    open_strum_with(inst, mix, vel, BankKind::Waveguide)
}

fn open_strum_with(inst: &InstrumentDef, mix: f32, vel: f32, kind: BankKind) -> Vec<f32> {
    let mut e = Engine::new(inst.clone(), FS);
    e.set_settings(&settings(inst, mix, kind));
    let mut x = vec![0.0f32; 2 * FS as usize];
    for (i, sd) in inst.strings.iter().enumerate() {
        e.handle(InputEvent::NoteOn {
            channel: 0,
            key: sd.note as u8,
            velocity: vel,
            voice_id: None,
        });
        e.render(&mut x[i * 480..(i + 1) * 480]);
    }
    let n = inst.strings.len() * 480;
    e.render(&mut x[n..]);
    x
}

/// A C chord through the strummer with guitar shapes, its keys pressed one by one.
fn strummed(inst: &InstrumentDef, mix: f32) -> f64 {
    let mut e = Engine::new(inst.clone(), FS);
    let mut st = settings(inst, mix, BankKind::Waveguide);
    st.performer.strum.mode = StrumMode::Strum;
    st.performer.strum.voicing = VoicingMode::Guitar;
    e.set_settings(&st);
    for k in [48u8, 52, 55] {
        e.handle(InputEvent::NoteOn { channel: 0, key: k, velocity: 0.8, voice_id: None });
    }
    let mut x = vec![0.0f32; 2 * FS as usize];
    e.render(&mut x);
    power_db(&x)
}

#[test]
fn piezo_matches_the_magnetic_level() {
    for name in INSTRUMENTS {
        let inst = load(name);
        let n = notes(&inst, 1.0, BankKind::Waveguide) - notes(&inst, 0.0, BankKind::Waveguide);
        let s = power_db(&open_strum(&inst, 1.0, 0.8)) - power_db(&open_strum(&inst, 0.0, 0.8));
        let c = strummed(&inst, 1.0) - strummed(&inst, 0.0);
        let m = notes(&inst, 1.0, BankKind::Modal) - notes(&inst, 0.0, BankKind::Modal);
        eprintln!(
            "{name}: piezo - magnetic: notes {n:+.1} dB, open strum {s:+.1} dB, strummed chord {c:+.1} dB, modal notes {m:+.1} dB"
        );
        for (what, d) in [("notes", n), ("open strum", s), ("strummed chord", c)] {
            assert!(d.abs() <= 2.0, "{name} {what}: piezo {d:+.1} dB from the magnetic level");
        }
        // The trims are set on the waveguide; the modal bank agrees with it (tests/modal.rs).
        assert!(m.abs() <= 2.0, "{name} modal notes: piezo {m:+.1} dB from the magnetic level");
    }
}

#[test]
fn hard_piezo_strums_leave_headroom() {
    for name in INSTRUMENTS {
        let x = open_strum(&load(name), 1.0, 1.0);
        let peak = 20.0 * x.iter().fold(0.0f32, |a, v| a.max(v.abs())).log10();
        let y = open_strum(&load(name), 0.0, 1.0);
        let mag = 20.0 * y.iter().fold(0.0f32, |a, v| a.max(v.abs())).log10();
        eprintln!(
            "{name}: hard strum peaks at {peak:.1} dBFS through the piezo, {mag:.1} magnetic"
        );
        assert!(peak < -3.0, "{name}: {peak:.1} dBFS");
    }
}

/// Halfway up, the blend (an equal-power crossfade) is about as loud as either end, never
/// quieter: the piezo is wired in phase with the magnetic pickups, so the two add instead of
/// thinning each other out (the other polarity was 3 to 5 dB down, in both string models).
#[test]
fn piezo_mix_keeps_the_loudness_steady() {
    for kind in [BankKind::Waveguide, BankKind::Modal] {
        for name in ["wren", "noctule", "tawny"] {
            let inst = load(name);
            let lv = |mix: f32| power_db(&open_strum_with(&inst, mix, 0.8, kind));
            let (a, b, c) = (lv(0.0), lv(0.5), lv(1.0));
            let d = b - 0.5 * (a + c);
            eprintln!("{name} {kind:?}: mix 0 {a:.1} dB, 0.5 {b:.1} dB, 1 {c:.1} dB ({d:+.1})");
            assert!(
                (-1.0..=3.0).contains(&d),
                "{name} {kind:?}: mid-knob {b:.1} vs ends {a:.1}/{c:.1}"
            );
        }
    }
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

/// Notes `(beat, length in beats, key)` at 72 bpm, rendered with note-offs, fingers, piezo up.
fn travis(inst: &InstrumentDef, model: BankKind, notes: &[(f32, f32, u8)]) -> Vec<f32> {
    let beat = (FS * 60.0 / 72.0) as usize;
    let mut ev: Vec<(usize, bool, u8)> = Vec::new();
    for &(t, len, key) in notes {
        ev.push(((t * beat as f32) as usize, true, key));
        ev.push((((t + len) * beat as f32) as usize, false, key));
    }
    ev.sort();
    let mut e = Engine::new(inst.clone(), FS);
    let mut st = settings(inst, 0.85, model);
    st.plucking = wingfret_perform::Plucking::Fingers;
    st.pick_position_m = 0.14;
    e.set_settings(&st);
    let mut x = vec![0.0f32; 5 * beat];
    let mut at = 0;
    for (t, on, key) in ev {
        e.render(&mut x[at..t]);
        at = t;
        e.handle(if on {
            InputEvent::NoteOn { channel: 0, key, velocity: 0.6, voice_id: None }
        } else {
            InputEvent::NoteOff { channel: 0, key, voice_id: None }
        });
    }
    e.render(&mut x[at..]);
    x
}

/// Peak over RMS of the bar below. A click is a narrow peak far above the notes around it.
const CREST_DB: f64 = 21.0;

/// A bar of Travis picking over D (thumb on the D and A strings, fingers on top) with a
/// hammer-on: strings are played again while others ring, and the D string hammers to F#.
/// Through the piezo no onset may stand out as a click: a new note on a ringing string
/// hands the old one to a tail that still pushes on the bridge, and a hammer-on or pull-off
/// moves the stop over a moment, not in one sample.
#[test]
fn replayed_and_hammered_strings_do_not_click_in_the_piezo() {
    let inst = load("wren");
    let bar = [
        (0.0, 0.9, 50),
        (0.5, 0.8, 62),
        (1.0, 0.9, 57),
        (1.5, 0.8, 57),
        (2.0, 0.9, 50),
        (2.25, 0.8, 62),
        (2.75, 0.8, 54),
        (3.0, 0.9, 57),
        (3.5, 0.8, 57),
    ];
    for model in [BankKind::Waveguide, BankKind::Modal] {
        let x = travis(&inst, model, &bar);
        let rms = (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt();
        let crest_db = 20.0 * (peak(&x) as f64 / rms).log10();
        eprintln!("{model:?}: crest {crest_db:.1} dB");
        assert!(crest_db < CREST_DB, "{model:?}: a note clicks (crest {crest_db:.1} dB)");
    }
}

/// A hammer-on and a pull-off are no louder than the pluck they follow, by a margin, on every
/// instrument, both models, magnetic and piezo.
#[test]
fn hammer_ons_and_pull_offs_stay_under_the_pluck() {
    for name in INSTRUMENTS {
        let inst = load(name);
        let open = inst.strings[2].note as u8;
        for model in [BankKind::Waveguide, BankKind::Modal] {
            for mix in [0.0, 1.0] {
                let mut e = Engine::new(inst.clone(), FS);
                e.set_settings(&settings(&inst, mix, model));
                let n = (FS * 0.5) as usize;
                let mut x = vec![0.0f32; 3 * n];
                e.handle(InputEvent::NoteOn {
                    channel: 0,
                    key: open,
                    velocity: 0.7,
                    voice_id: None,
                });
                e.render(&mut x[..n]);
                // Open string held: the 4th fret is a hammer-on; letting it go pulls off.
                e.handle(InputEvent::NoteOn {
                    channel: 0,
                    key: open + 4,
                    velocity: 0.7,
                    voice_id: None,
                });
                e.render(&mut x[n..2 * n]);
                e.handle(InputEvent::NoteOff { channel: 0, key: open + 4, voice_id: None });
                e.render(&mut x[2 * n..]);
                let pluck = peak(&x[..4800]);
                for (what, at) in [("hammer-on", n), ("pull-off", 2 * n)] {
                    let db = 20.0 * (peak(&x[at..at + 4800]) / pluck).log10();
                    eprintln!("{name} {model:?} piezo {mix}: {what} {db:+.1} dB");
                    assert!(
                        db < 3.5,
                        "{name} {model:?} piezo {mix}: {what} {db:+.1} dB over the pluck"
                    );
                }
            }
        }
    }
}
