//! The pick's snap: a picked note's first moments are brighter than what rings on (on reference DI
//! takes the band from 3 to 6 kHz falls 8 to 13 dB between the first 25 ms and 0.2 to 0.4 s; it
//! fell 6 to 7 dB here). A fingered note has none, and a soft note less than a hard one.

use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent, Plucking};

const FS: f32 = 48_000.0;

fn play(model: BankKind, plucking: Plucking, velocity: f32) -> Vec<f32> {
    let inst = wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap();
    let mut st = EngineSettings { string_model: model, noise: 0.0, ..Default::default() };
    st.performer.keyswitch_base = 0;
    st.plucking = plucking;
    let mut e = Engine::new(inst.def, FS);
    e.set_settings(&st);
    e.handle(InputEvent::NoteOn { channel: 0, key: 50, velocity, voice_id: None });
    let mut x = vec![0.0f32; FS as usize];
    for c in x.chunks_mut(256) {
        e.render(c);
    }
    x
}

/// Level from 3 to 6 kHz between `t0` and `t1` seconds, dB.
fn band_db(x: &[f32], t0: f32, t1: f32) -> f64 {
    // Two one-pole high-passes at 3 kHz and two low-passes at 6 kHz.
    let (ah, al) = (
        1.0 - (-std::f32::consts::TAU * 3000.0 / FS).exp(),
        1.0 - (-std::f32::consts::TAU * 6000.0 / FS).exp(),
    );
    let (mut h1, mut h2, mut l1, mut l2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let (i0, i1) = ((t0 * FS) as usize, (t1 * FS) as usize);
    let mut sum = 0.0f64;
    for (i, &v) in x.iter().enumerate().take(i1) {
        h1 += ah * (v - h1);
        let a = v - h1;
        h2 += ah * (a - h2);
        let b = a - h2;
        l1 += al * (b - l1);
        l2 += al * (l1 - l2);
        if i >= i0 {
            sum += (l2 as f64).powi(2);
        }
    }
    10.0 * (sum / (i1 - i0) as f64).log10()
}

/// How far the band falls from the first 25 ms to 0.2-0.4 s.
fn fall_db(x: &[f32]) -> f64 {
    band_db(x, 0.0, 0.025) - band_db(x, 0.2, 0.4)
}

#[test]
fn a_picked_note_starts_brighter_than_it_rings() {
    for model in [BankKind::Waveguide, BankKind::Modal] {
        let hard = fall_db(&play(model, Plucking::Pick, 0.8));
        let soft = fall_db(&play(model, Plucking::Pick, 0.3));
        let finger = fall_db(&play(model, Plucking::Fingers, 0.8));
        eprintln!("{model:?}: pick {hard:.1} dB, soft pick {soft:.1} dB, fingers {finger:.1} dB");
        // 3.3 dB without the snap, with these filters and this note.
        assert!((4.5..12.0).contains(&hard), "{model:?}: picked note falls {hard:.1} dB");
        assert!(soft < hard - 1.0, "{model:?}: soft {soft:.1} dB, hard {hard:.1} dB");
        assert!(finger < hard - 2.0, "{model:?}: fingers {finger:.1} dB, pick {hard:.1} dB");
    }
}
