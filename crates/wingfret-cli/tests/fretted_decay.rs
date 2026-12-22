//! Notes high up the neck fade sooner on instruments that say so (`fretted_decay_per_khz`): the
//! Wren's high E at the 17th fret loses clearly more level in two seconds than the open string,
//! and more than it would with the loss at 0. Both string models; the pitch stays in tune.

use wingfret_cli::analysis::{Spectrum, cents, rms};
use wingfret_core::pitch::midi_to_hz;
use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent, Plucking};

const FS: f32 = 48_000.0;

/// Level drop from 0.1-0.4 s to 2.0-2.6 s (dB) and the pitch error (cents).
fn fade(model: BankKind, per_khz: Option<f32>, key: u8) -> (f64, f64) {
    let mut inst =
        wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap().def;
    if let Some(v) = per_khz {
        inst.fretted_decay_per_khz = v;
    }
    let mut st = EngineSettings { string_model: model, noise: 0.0, ..Default::default() };
    st.performer.keyswitch_base = 0;
    st.plucking = Plucking::Pick;
    let mut e = Engine::new(inst, FS);
    e.set_settings(&st);
    e.handle(InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None });
    let mut x = vec![0.0f32; (2.7 * FS) as usize];
    for c in x.chunks_mut(256) {
        e.render(c);
    }
    let at = |t: f32| (t * FS) as usize;
    let drop = 20.0 * (rms(&x[at(0.1)..at(0.4)]) / rms(&x[at(2.0)..at(2.6)])).log10();
    let hz = midi_to_hz(key as f32, 440.0) as f64;
    let sp = Spectrum::new(&x, FS as f64, at(0.3), at(1.0), 8);
    (drop, cents(sp.peak(hz * 0.97, hz * 1.03).expect("no fundamental").0, hz))
}

#[test]
fn notes_high_up_the_neck_fade_sooner() {
    for model in [BankKind::Waveguide, BankKind::Modal] {
        let (open, _) = fade(model, None, 64);
        let (high, c) = fade(model, None, 81);
        let (plain, _) = fade(model, Some(0.0), 81);
        eprintln!("{model:?}: open E {open:.1} dB, 17th fret {high:.1} dB ({plain:.1} dB without)");
        // Wren reference DI measured 23.1 dB open, 37.6 dB at the 17th fret.
        assert!(high > open + 6.0, "{model:?}: open {open:.1} dB, 17th fret {high:.1} dB");
        assert!(high > plain + 5.0, "{model:?}: {high:.1} dB with the loss, {plain:.1} dB without");
        assert!(c.abs() < 1.0, "{model:?}: {c:+.2} cents");
    }
}
