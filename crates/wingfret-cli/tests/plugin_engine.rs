//! M1 tests on the full engine (performer + bank + pickups + output).

use wingfret_cli::analysis::peak;
use wingfret_core::output::TARGET_NOTE_PEAK_DBFS;
use wingfret_core::pickup::Selector;
use wingfret_instrument::InstrumentDef;
use wingfret_perform::{Engine, EngineSettings, InputEvent};

fn wren() -> InstrumentDef {
    wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap().def
}

fn note_peak_db(settings: &EngineSettings, key: u8, velocity: f32) -> f32 {
    let mut e = Engine::new(wren(), 48_000.0);
    e.set_settings(settings);
    e.handle(InputEvent::NoteOn { channel: 0, key, velocity, voice_id: None });
    let mut buf = vec![0.0f32; 48_000];
    e.render(&mut buf);
    20.0 * peak(&buf).log10()
}

const NOTES: [u8; 6] = [40, 47, 52, 57, 62, 67];

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

#[test]
fn di_level_is_calibrated() {
    let s = EngineSettings::default();
    let peaks: Vec<f32> = NOTES.iter().map(|&k| note_peak_db(&s, k, 0.8)).collect();
    let m = median(peaks.clone());
    eprintln!("bridge pickup note peaks (dBFS): {peaks:.1?}, median {m:.1}");
    assert!((m - TARGET_NOTE_PEAK_DBFS).abs() <= 2.0, "median note peak {m:.1} dBFS");
}

/// The piezo alone reaches the same DI level as the bridge pickup, and sounds brighter.
#[test]
fn piezo_level_is_calibrated() {
    let s = EngineSettings { piezo_mix: 1.0, ..Default::default() };
    let peaks: Vec<f32> = NOTES.iter().map(|&k| note_peak_db(&s, k, 0.8)).collect();
    let m = median(peaks.clone());
    eprintln!("piezo note peaks (dBFS): {peaks:.1?}, median {m:.1}");
    assert!((m - TARGET_NOTE_PEAK_DBFS).abs() <= 2.0, "median piezo note peak {m:.1} dBFS");
    // Brighter: more of the signal above 2 kHz than through the magnetic bridge pickup.
    let bright = |mix: f32| {
        let mut e = Engine::new(wren(), 48_000.0);
        e.set_settings(&EngineSettings { piezo_mix: mix, ..Default::default() });
        e.handle(InputEvent::NoteOn { channel: 0, key: 52, velocity: 0.8, voice_id: None });
        let mut x = vec![0.0f32; 24_000];
        e.render(&mut x);
        // Energy of the first difference over the energy of the signal: a brightness measure.
        let d: f32 = x.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum();
        let e: f32 = x.iter().map(|v| v * v).sum();
        d / e
    };
    let (mag, pz) = (bright(0.0), bright(1.0));
    eprintln!("brightness: magnetic {mag:.4}, piezo {pz:.4}");
    assert!(pz > 1.5 * mag, "piezo not brighter: {pz} vs {mag}");
}

#[test]
fn neck_pickup_is_within_a_few_db_of_bridge() {
    let mut s = EngineSettings::default();
    s.pickups.selector = Selector::Neck;
    let neck = median(NOTES.iter().map(|&k| note_peak_db(&s, k, 0.8)).collect());
    s.pickups.selector = Selector::Middle;
    let both = median(NOTES.iter().map(|&k| note_peak_db(&s, k, 0.8)).collect());
    eprintln!("neck {neck:.1} dBFS, both {both:.1} dBFS");
    assert!((neck - TARGET_NOTE_PEAK_DBFS).abs() <= 4.0);
    assert!((both - TARGET_NOTE_PEAK_DBFS).abs() <= 4.0);
}

#[test]
fn full_strum_does_not_clip() {
    let mut e = Engine::new(wren(), 48_000.0);
    let mut buf = vec![0.0f32; 480];
    for (i, k) in [40u8, 47, 52, 56, 59, 64].iter().enumerate() {
        e.handle(InputEvent::NoteOn { channel: 0, key: *k, velocity: 1.0, voice_id: None });
        let _ = i;
        e.render(&mut buf);
    }
    let mut tail = vec![0.0f32; 48_000];
    e.render(&mut tail);
    let p = 20.0 * peak(&tail).log10();
    eprintln!("full strum peak {p:.1} dBFS");
    assert!(p < -2.0, "strum peak {p:.1} dBFS");
}

/// A pluck sets the string's shape at once; the pickup must not turn that step into a click.
/// The level of a note must not depend on whether the engine has run before (in a host it always
/// has) or what was played before.
#[test]
fn note_level_does_not_depend_on_history() {
    let on = |k| InputEvent::NoteOn { channel: 0, key: k, velocity: 0.8, voice_id: None };
    let off = |k| InputEvent::NoteOff { channel: 0, key: k, voice_id: None };
    let chord = [48u8, 52, 55, 60, 64];
    let measure = |history: u8| {
        let mut e = Engine::new(wren(), 48_000.0);
        let mut buf = vec![0.0f32; 24_000];
        match history {
            1 => e.render(&mut buf),
            2 => {
                e.handle(on(57));
                e.render(&mut buf);
                e.handle(off(57));
                e.render(&mut buf);
            }
            _ => {}
        }
        e.handle_batch(&chord.map(on));
        e.render(&mut buf);
        20.0 * peak(&buf).log10()
    };
    let fresh = measure(0);
    let after_silence = measure(1);
    let after_note = measure(2);
    eprintln!(
        "chord peak: fresh {fresh:.1}, after silence {after_silence:.1}, after a note {after_note:.1} dBFS"
    );
    assert!((after_silence - fresh).abs() < 0.5);
    assert!((after_note - fresh).abs() < 1.0);
}

/// The built-in amp and cabinet keep a hard full strum below the safety limiter at every voicing
/// and cabinet with the gain all the way up, and a driven sound stays near the DI's loudness.
#[test]
fn amp_and_cab_leave_headroom() {
    use wingfret_core::amp::Voicing;
    use wingfret_core::cab::CAB_MODELS;
    use wingfret_core::rig::{CabChoice, Rig, RigSettings};
    let mut e = Engine::new(wren(), 48_000.0);
    let mut di = vec![0.0f32; 48_000];
    for k in [40u8, 47, 52, 56, 59, 64] {
        e.handle(InputEvent::NoteOn { channel: 0, key: k, velocity: 1.0, voice_id: None });
    }
    e.render(&mut di);
    let rms =
        |x: &[f32]| 20.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt().log10();
    for v in [Voicing::Clean, Voicing::Crunch, Voicing::HighGain, Voicing::Bass] {
        for m in CAB_MODELS {
            let mut rig = Rig::new(48_000.0);
            let mut set = RigSettings {
                amp_on: true,
                cab_on: true,
                cab: CabChoice::Builtin(m),
                ..Default::default()
            };
            set.amp.voicing = v;
            set.amp.gain = 1.0;
            rig.configure(&set);
            let mut l = di.clone();
            let mut r = vec![0.0; l.len()];
            rig.process(&mut l, &mut r);
            let p = 20.0 * peak(&l).log10();
            let lift = rms(&l) - rms(&di);
            eprintln!("{v:?} {m:?}: peak {p:.1} dBFS, {lift:+.1} dB RMS over the DI");
            assert!(p < -1.0, "{v:?} {m:?}: peak {p:.1} dBFS");
            assert!(lift < 12.0, "{v:?} {m:?}: {lift:.1} dB louder than the DI");
        }
    }
}
