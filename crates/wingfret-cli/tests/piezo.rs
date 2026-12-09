//! The piezo against the magnetic pickups on every instrument: turning "Piezo Mix" up changes
//! the tone, not the loudness, and a hard strum through the piezo stays under the limiter.

use wingfret_instrument::InstrumentDef;
use wingfret_perform::strum::{StrumMode, VoicingMode};
use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent};

const FS: f32 = 48_000.0;
const INSTRUMENTS: [&str; 5] = ["wren", "kestrel", "noctule", "tawny", "vesper"];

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
    let mut e = Engine::new(inst.clone(), FS);
    e.set_settings(&settings(inst, mix, BankKind::Waveguide));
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

/// A C chord through the strummer with guitar shapes (low strings repeated).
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
        // The modal bank is darker (see tests/modal.rs) and the piezo hears mostly the upper
        // partials, so on basses it reads up to about 4 dB lower there; the trims are set on the waveguide.
        assert!(m.abs() <= 5.0, "{name} modal notes: piezo {m:+.1} dB from the magnetic level");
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

/// Halfway up, the blend is as loud as either end (equal-power crossfade).
#[test]
fn piezo_mix_keeps_the_loudness_steady() {
    for name in ["wren", "noctule", "tawny"] {
        let inst = load(name);
        let lv = |mix: f32| power_db(&open_strum(&inst, mix, 0.8));
        let (a, b, c) = (lv(0.0), lv(0.5), lv(1.0));
        eprintln!("{name}: mix 0 {a:.1} dB, 0.5 {b:.1} dB, 1 {c:.1} dB");
        assert!((b - 0.5 * (a + c)).abs() <= 1.5, "{name}: mid-knob {b:.1} vs ends {a:.1}/{c:.1}");
    }
}
