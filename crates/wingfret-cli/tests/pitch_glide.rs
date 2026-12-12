//! A plucked string starts sharp and settles (both string models): by the instrument's own
//! amount on a wound string, less on a thin plain one, less when played softly, and not at all
//! with the setting at 0.

use wingfret_cli::analysis::{Spectrum, cents};
use wingfret_core::pitch::midi_to_hz;
use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent, Plucking};

const FS: f32 = 48_000.0;

fn play(model: BankKind, glide: f32, key: u8, velocity: f32) -> Vec<f32> {
    let inst = wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap();
    let mut st = EngineSettings { string_model: model, noise: 0.0, ..Default::default() };
    st.performer.keyswitch_base = 0;
    st.plucking = Plucking::Pick;
    st.pitch_glide = glide;
    let mut e = Engine::new(inst.def, FS);
    e.set_settings(&st);
    e.handle(InputEvent::NoteOn { channel: 0, key, velocity, voice_id: None });
    let mut x = vec![0.0f32; (3.2 * FS) as usize];
    for c in x.chunks_mut(256) {
        e.render(c);
    }
    x
}

/// Cents of the fundamental over 0.1 s from `t` against `hz`.
fn cents_at(x: &[f32], t: f64, hz: f64) -> f64 {
    let sp = Spectrum::new(x, FS as f64, (t * FS as f64) as usize, (0.1 * FS) as usize, 64);
    cents(sp.peak(hz * 0.97, hz * 1.03).expect("no fundamental").0, hz)
}

#[test]
fn a_plucked_string_starts_sharp_and_settles() {
    // Wren: 22 cents at full velocity on wound strings.
    for model in [BankKind::Waveguide, BankKind::Modal] {
        let low = midi_to_hz(40.0, 440.0) as f64;
        let high = midi_to_hz(64.0, 440.0) as f64;
        let x = play(model, 1.0, 40, 0.8);
        let (start, mid, end) =
            (cents_at(&x, 0.0, low), cents_at(&x, 0.4, low), cents_at(&x, 2.8, low));
        eprintln!("{model:?} low E: {start:+.1} {mid:+.1} {end:+.1} cents");
        assert!((12.0..20.0).contains(&start), "{model:?}: starts {start:+.1} cents");
        assert!(mid < 0.6 * start && mid > 2.0, "{model:?}: {mid:+.1} cents at 0.4 s");
        assert!(end.abs() < 1.0, "{model:?}: ends {end:+.1} cents");
        let soft = cents_at(&play(model, 1.0, 40, 0.4), 0.0, low);
        assert!(soft < 0.65 * start, "{model:?}: soft {soft:+.1}, hard {start:+.1} cents");
        let thin = cents_at(&play(model, 1.0, 64, 0.8), 0.0, high);
        assert!(thin < 0.4 * start && thin > 1.0, "{model:?}: high E starts {thin:+.1} cents");
        let none = cents_at(&play(model, 0.0, 40, 0.8), 0.0, low);
        assert!(none.abs() < 2.0, "{model:?}: {none:+.1} cents with the glide off");
    }
}
