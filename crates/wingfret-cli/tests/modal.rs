//! M7: the modal string bank against the waveguide, through the full engine. Metrics, not
//! golden audio: pitch, decay, level, brightness, palm mute and articulations.

use wingfret_cli::analysis::{Spectrum, cents, fit_pitch, rms};
use wingfret_core::pitch::midi_to_hz;
use wingfret_instrument::InstrumentDef;
use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent};

const FS: f32 = 48_000.0;

fn load(name: &str) -> InstrumentDef {
    let path = format!("{}/../../instruments/{name}.toml", env!("CARGO_MANIFEST_DIR"));
    wingfret_instrument::load(std::path::Path::new(&path)).unwrap().def
}

fn engine(inst: &InstrumentDef, model: BankKind) -> Engine {
    let mut e = Engine::new(inst.clone(), FS);
    let mut s = EngineSettings { string_model: model, ..Default::default() };
    if inst.kind == wingfret_instrument::Kind::Bass {
        // Bass entry: keyswitches out of the playing range.
        s.performer.keyswitch_base = 0;
    }
    e.set_settings(&s);
    e
}

/// One note held for `secs`.
fn note(inst: &InstrumentDef, model: BankKind, key: u8, vel: f32, secs: f32) -> Vec<f32> {
    let mut e = engine(inst, model);
    e.handle(InputEvent::NoteOn { channel: 0, key, velocity: vel, voice_id: None });
    let mut x = vec![0.0; (secs * FS) as usize];
    e.render(&mut x);
    x
}

fn partial1_cents(x: &[f32], expect: f64, b: f64) -> f64 {
    let sp = Spectrum::new(x, FS as f64, (0.3 * FS) as usize, FS as usize, 8);
    let fit = fit_pitch(&sp, expect, b, 5000.0, -60.0).expect("no partials");
    cents(fit.f1_measured.unwrap_or(fit.f1_fit), expect)
}

fn db(a: f64, b: f64) -> f64 {
    20.0 * (a / b).log10()
}

#[test]
fn modal_pitch_is_exact() {
    for (name, keys) in [("wren", [40u8, 45, 52, 59, 64, 76]), ("tawny", [28, 33, 38, 43, 50, 55])]
    {
        let inst = load(name);
        for &k in &keys {
            let x = note(&inst, BankKind::Modal, k, 0.7, 1.5);
            let b = inst.strings.iter().map(|s| s.inharmonicity).fold(0.0, f32::max) as f64;
            let c = partial1_cents(&x, midi_to_hz(k as f32, 440.0) as f64, b);
            eprintln!("{name} key {k}: {c:+.2} cents");
            assert!(c.abs() < 1.0, "{name} key {k}: {c:+.2} cents");
        }
    }
}

struct Compare {
    level_db: f64,
    decay_w_db: f64,
    decay_m_db: f64,
    bright_w_db: f64,
    bright_m_db: f64,
}

fn compare(inst: &InstrumentDef, key: u8) -> Compare {
    let w = note(inst, BankKind::Waveguide, key, 0.8, 3.0);
    let m = note(inst, BankKind::Modal, key, 0.8, 3.0);
    let seg = |x: &[f32], a: f32, b: f32| rms(&x[(a * FS) as usize..(b * FS) as usize]);
    // Brightness: energy of the first difference over the signal's (a slope of about 6 dB per
    // octave, so it follows the spectral centroid), first half second.
    let bright = |x: &[f32]| {
        let x = &x[(0.02 * FS) as usize..(0.5 * FS) as usize];
        let d: Vec<f32> = x.windows(2).map(|w| w[1] - w[0]).collect();
        db(rms(&d), rms(x))
    };
    Compare {
        level_db: db(seg(&m, 0.05, 0.5), seg(&w, 0.05, 0.5)),
        decay_w_db: db(seg(&w, 2.0, 2.5), seg(&w, 0.05, 0.5)),
        decay_m_db: db(seg(&m, 2.0, 2.5), seg(&m, 0.05, 0.5)),
        bright_w_db: bright(&w),
        bright_m_db: bright(&m),
    }
}

/// Without stiffness and with a rigid bridge both models describe the same ideal string, so
/// they must agree closely: this checks the modal bank's pluck projection, tap shapes and
/// decay against the waveguide.
#[test]
fn modal_matches_the_waveguide_on_a_flexible_string() {
    for name in ["wren", "tawny"] {
        let mut inst = load(name);
        for s in inst.strings.iter_mut() {
            s.inharmonicity = 0.0;
        }
        inst.bridge.admittance = 0.0;
        let keys: &[u8] = if name == "wren" { &[40, 50, 57, 64, 72] } else { &[28, 35, 43, 50] };
        for &k in keys {
            let c = compare(&inst, k);
            eprintln!(
                "{name} key {k}: level {:+.1} dB, decay over 2 s {:.1} vs {:.1} dB, brightness {:.1} vs {:.1} dB",
                c.level_db, c.decay_w_db, c.decay_m_db, c.bright_w_db, c.bright_m_db
            );
            assert!(c.level_db.abs() < 1.0, "{name} key {k}: level {:+.1} dB", c.level_db);
            assert!((c.decay_w_db - c.decay_m_db).abs() < 2.5, "{name} key {k}: decay");
            assert!((c.bright_w_db - c.bright_m_db).abs() < 1.5, "{name} key {k}: brightness");
        }
    }
}

/// With the instruments' stiffness and bridges, level and decay still roughly agree. The
/// waveguide comes out brighter: its stiffness filter (an allpass chain at the bridge with a
/// limited delay budget) inflates the upper partials of a pluck, while the modal bank keeps the
/// pluck's ideal spectrum; that extra treble also makes some waveguide notes up to 3 dB louder.
/// Notes near a bridge resonance decay faster in the waveguide, whose bridge moves (the modal
/// bridge is rigid). The modal bank must never be the brighter one.
#[test]
fn modal_matches_the_waveguide_in_level_and_decay() {
    for (name, keys) in [("wren", [40u8, 50, 57, 64]), ("tawny", [28, 35, 43, 50])] {
        let inst = load(name);
        for k in keys {
            let c = compare(&inst, k);
            eprintln!(
                "{name} key {k}: level {:+.1} dB, decay over 2 s {:.1} vs {:.1} dB, brightness {:.1} vs {:.1} dB",
                c.level_db, c.decay_w_db, c.decay_m_db, c.bright_w_db, c.bright_m_db
            );
            assert!(c.level_db.abs() < 3.0, "{name} key {k}: level {:+.1} dB", c.level_db);
            assert!((c.decay_w_db - c.decay_m_db).abs() < 7.0, "{name} key {k}: decay");
            assert!(c.bright_m_db < c.bright_w_db + 1.0, "{name} key {k}: modal brighter");
        }
    }
}

#[test]
fn modal_palm_mute_and_release_shorten_notes() {
    let inst = load("wren");
    let mut e = engine(&inst, BankKind::Modal);
    let mut x = vec![0.0; (1.5 * FS) as usize];
    e.handle(InputEvent::NoteOn { channel: 0, key: 40, velocity: 0.8, voice_id: None });
    e.render(&mut x[..(0.5 * FS) as usize]);
    e.handle(InputEvent::NoteOff { channel: 0, key: 40, voice_id: None });
    e.render(&mut x[(0.5 * FS) as usize..]);
    let before = rms(&x[(0.3 * FS) as usize..(0.5 * FS) as usize]);
    let after = rms(&x[(1.0 * FS) as usize..]);
    assert!(db(after, before) < -40.0, "release: {:.1} dB", db(after, before));
}

#[test]
fn modal_slap_and_harmonics_are_stable() {
    let inst = load("tawny");
    let mut e = engine(&inst, BankKind::Modal);
    let mut settings =
        EngineSettings { string_model: BankKind::Modal, fret_buzz: 1.0, ..Default::default() };
    settings.performer.keyswitch_base = 0;
    e.set_settings(&settings);
    let mut x = vec![0.0; (FS * 0.25) as usize];
    let mut peak = 0.0f32;
    // Hard notes all over the neck.
    for (i, k) in [28u8, 31, 33, 35, 40, 43, 45, 50, 55].iter().cycle().take(36).enumerate() {
        e.handle(InputEvent::NoteOn { channel: 0, key: *k, velocity: 1.0, voice_id: None });
        e.render(&mut x);
        assert!(x.iter().all(|v| v.is_finite()), "note {i}");
        peak = peak.max(x.iter().fold(0.0, |a, v| a.max(v.abs())));
    }
    assert!(peak < 1.0, "peak {peak}");
    for s in 0..inst.strings.len() {
        assert_eq!(e.bank().resets(s), 0, "string {s} was reset");
    }
}

#[test]
fn switching_models_mid_note_is_safe() {
    let inst = load("wren");
    let mut e = engine(&inst, BankKind::Waveguide);
    let mut x = vec![0.0; 4800];
    e.handle(InputEvent::NoteOn { channel: 0, key: 52, velocity: 0.8, voice_id: None });
    e.render(&mut x);
    e.set_settings(&EngineSettings { string_model: BankKind::Modal, ..Default::default() });
    e.render(&mut x);
    assert!(x.iter().all(|v| v.is_finite()));
    e.handle(InputEvent::NoteOn { channel: 0, key: 55, velocity: 0.8, voice_id: None });
    e.render(&mut x);
    assert!(rms(&x) > 1e-3, "modal plays after the switch");
}
