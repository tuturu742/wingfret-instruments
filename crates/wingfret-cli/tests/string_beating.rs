//! The strings' second plane of vibration (both string models): partials wobble around a
//! straight decay instead of following it exactly, the note keeps its level and pitch, and
//! with the setting at 0 nothing changes.

use wingfret_cli::analysis::{Spectrum, cents, rms};
use wingfret_core::pitch::midi_to_hz;
use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent, Plucking};

const FS: f32 = 48_000.0;

fn play(model: BankKind, beating: f32, key: u8) -> Vec<f32> {
    let inst = wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap();
    let mut st = EngineSettings { string_model: model, noise: 0.0, ..Default::default() };
    st.performer.keyswitch_base = 0;
    st.plucking = Plucking::Pick;
    st.string_beating = beating;
    let mut e = Engine::new(inst.def, FS);
    e.set_settings(&st);
    e.handle(InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None });
    let mut x = vec![0.0f32; (3.0 * FS) as usize];
    for c in x.chunks_mut(256) {
        e.render(c);
    }
    x
}

/// How far the levels of partials 1 to 6 stray from a straight decay between 0.2 s and 2.6 s
/// (dB RMS, median over the partials).
fn wobble_db(x: &[f32], f1: f64) -> f64 {
    let mut all = Vec::new();
    for h in 1..=6 {
        let hz = f1 * h as f64;
        let mut db = Vec::new();
        let mut t = 0.2;
        while t < 2.6 {
            let sp = Spectrum::new(x, FS as f64, (t * FS as f64) as usize, (0.08 * FS) as usize, 4);
            db.push(20.0 * sp.peak(hz * 0.97, hz * 1.03).expect("no partial").1.log10());
            t += 0.02;
        }
        // Least-squares line through the levels.
        let n = db.len() as f64;
        let mx = (n - 1.0) / 2.0;
        let my = db.iter().sum::<f64>() / n;
        let (mut sxy, mut sxx) = (0.0, 0.0);
        for (i, y) in db.iter().enumerate() {
            sxy += (i as f64 - mx) * (y - my);
            sxx += (i as f64 - mx) * (i as f64 - mx);
        }
        let slope = sxy / sxx;
        let dev = db.iter().enumerate().map(|(i, y)| (y - my - slope * (i as f64 - mx)).powi(2));
        all.push((dev.sum::<f64>() / n).sqrt());
    }
    all.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (all[2] + all[3]) / 2.0
}

#[test]
fn the_second_plane_makes_partials_beat_and_keeps_level_and_pitch() {
    for model in [BankKind::Waveguide, BankKind::Modal] {
        for key in [45u8, 59] {
            let f1 = midi_to_hz(key as f32, 440.0) as f64;
            let one = play(model, 0.0, key);
            let two = play(model, 1.0, key);
            let (w1, w2) = (wobble_db(&one, f1), wobble_db(&two, f1));
            eprintln!("{model:?} key {key}: wobble {w1:.2} -> {w2:.2} dB");
            // Reference DI takes measured 0.5 to 1.9 dB.
            assert!(w1 < 0.15, "{model:?} key {key}: {w1:.2} dB with one plane");
            assert!((0.2..2.0).contains(&w2), "{model:?} key {key}: {w2:.2} dB with two");
            let n = (0.5 * FS) as usize;
            let level = 20.0 * (rms(&two[..n]) / rms(&one[..n])).log10();
            assert!(level.abs() < 0.5, "{model:?} key {key}: level {level:+.2} dB");
            let sp = Spectrum::new(&two, FS as f64, (0.3 * FS) as usize, (2.0 * FS) as usize, 8);
            let c = cents(sp.peak(f1 * 0.97, f1 * 1.03).unwrap().0, f1);
            assert!(c.abs() < 1.0, "{model:?} key {key}: {c:+.2} cents");
        }
    }
}
