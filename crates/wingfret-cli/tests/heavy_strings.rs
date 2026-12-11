//! Heavy strings (both string models): the middle partials die sooner, the fundamental keeps its
//! decay and every note stays in tune.

use wingfret_cli::analysis::{Spectrum, cents, fit_pitch};
use wingfret_core::pitch::midi_to_hz;
use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent, Plucking};

const FS: f32 = 48_000.0;

fn inst(text: &str) -> wingfret_instrument::InstrumentDef {
    wingfret_instrument::parse(text).unwrap().def
}

fn play(text: &str, model: BankKind, heavy: bool, key: u8) -> Vec<f32> {
    let mut st = EngineSettings { string_model: model, noise: 0.0, ..Default::default() };
    st.performer.keyswitch_base = 0;
    st.plucking = Plucking::Pick;
    st.heavy_strings = heavy;
    let mut e = Engine::new(inst(text), FS);
    e.set_settings(&st);
    e.handle(InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None });
    let mut x = vec![0.0f32; (2.2 * FS) as usize];
    for c in x.chunks_mut(256) {
        e.render(c);
    }
    x
}

/// Decay of the partial nearest `hz`, in dB per second, between 0.3 s and 1.5 s.
fn decay_db_per_s(x: &[f32], hz: f64) -> f64 {
    let len = (0.4 * FS) as usize;
    let at = |t: f64| {
        let sp = Spectrum::new(x, FS as f64, (t * FS as f64) as usize, len, 8);
        20.0 * sp.peak(hz * 0.97, hz * 1.03).expect("no partial").1.log10()
    };
    (at(0.3) - at(1.5)) / 1.2
}

#[test]
fn heavy_strings_shorten_the_middle_partials_in_tune() {
    let cases = [
        ("tawny", include_str!("../../../instruments/tawny.toml"), 33u8),
        ("kestrel", include_str!("../../../instruments/kestrel.toml"), 45u8),
    ];
    for (name, text, key) in cases {
        let f1 = midi_to_hz(key as f32, 440.0) as f64;
        for model in [BankKind::Waveguide, BankKind::Modal] {
            let std = play(text, model, false, key);
            let heavy = play(text, model, true, key);
            let sp = Spectrum::new(&heavy, FS as f64, (0.3 * FS) as usize, (1.2 * FS) as usize, 8);
            let fit = fit_pitch(&sp, f1, 1e-4, 5000.0, -60.0).expect("no partials");
            let c = cents(fit.f1_measured.unwrap_or(fit.f1_fit), f1);
            assert!(c.abs() < 1.0, "{name} {model:?} heavy: {c:+.2} cents");
            // The partial nearest 600 Hz and the fundamental.
            let n = (600.0 / f1).round();
            let mid = fit.f0 * n * (1.0 + fit.b * n * n).sqrt();
            let (ds, dh) = (decay_db_per_s(&std, mid), decay_db_per_s(&heavy, mid));
            eprintln!("{name} {model:?}: partial {n} decays {ds:.1} -> {dh:.1} dB/s");
            assert!(dh > 1.15 * ds, "{name} {model:?}: {ds:.1} -> {dh:.1} dB/s at {mid:.0} Hz");
            let (ls, lh) = (decay_db_per_s(&std, f1), decay_db_per_s(&heavy, f1));
            eprintln!("{name} {model:?}: fundamental decays {ls:.1} -> {lh:.1} dB/s");
            assert!((lh - ls).abs() < 0.25 * ls.max(1.0), "{name} {model:?}: {ls:.1} -> {lh:.1}");
        }
    }
}
