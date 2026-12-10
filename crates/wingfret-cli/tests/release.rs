//! Letting go of a note damps it: the highs must fall with the rest, in both string models. The
//! waveguide used to click at every release (its read point and pickup cells jumped as the
//! damper's filter came on), a buzz on fast bass lines and palm-muted chugs.

use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent, Plucking};

const FS: f32 = 48_000.0;
const OFF_AT: usize = 9728;

fn tawny() -> wingfret_instrument::InstrumentDef {
    wingfret_instrument::parse(include_str!("../../../instruments/tawny.toml")).unwrap().def
}

/// A picked note through the bridge pickup, released at `OFF_AT` when `release`.
fn play(model: BankKind, key: u8, release: bool) -> Vec<f32> {
    let mut st = EngineSettings { string_model: model, noise: 0.0, ..Default::default() };
    st.performer.keyswitch_base = 0;
    st.plucking = Plucking::Pick;
    st.pickups.selector = wingfret_core::pickup::Selector::Bridge;
    let mut e = Engine::new(tawny(), FS);
    e.set_settings(&st);
    e.handle(InputEvent::NoteOn { channel: 0, key, velocity: 0.85, voice_id: None });
    let mut x = vec![0.0f32; OFF_AT + 2048];
    for (i, c) in x.chunks_mut(256).enumerate() {
        if release && i * 256 == OFF_AT {
            e.handle(InputEvent::NoteOff { channel: 0, key, voice_id: None });
        }
        e.render(c);
    }
    x
}

/// Mean power of the third difference (a highpass falling 18 dB per octave: a bass note's
/// fundamental is some 80 dB under its partials at 5 kHz) over `from..to`.
fn highs(x: &[f32], from: usize, to: usize) -> f64 {
    let d: Vec<f64> = (from..to)
        .map(|i| (x[i] - 3.0 * x[i - 1] + 3.0 * x[i - 2] - x[i - 3]) as f64)
        .collect();
    d.iter().map(|v| v * v).sum::<f64>() / d.len() as f64
}

#[test]
fn a_released_note_loses_its_highs_without_a_click() {
    for model in [BankKind::Waveguide, BankKind::Modal] {
        for key in [28u8, 31, 35] {
            let ringing = play(model, key, false);
            let released = play(model, key, true);
            let before = highs(&ringing, OFF_AT - 960, OFF_AT);
            let after = highs(&released, OFF_AT, OFF_AT + 1440);
            let db = 10.0 * (after / before).log10();
            // The click measured +15 to +22 dB; a clean release is a few dB under the ringing.
            assert!(db < 0.0, "{model:?} key {key}: highs after the release {db:+.1} dB");
        }
    }
}
