//! M5 checks on every built-in instrument: definitions load cleanly, pitch on every string
//! (multiscale included), and bass low-end level and sub content.

use wingfret_cli::analysis::{Spectrum, cents, fit_pitch};
use wingfret_cli::render::{BankEvent, RenderSpec, Signal, render};
use wingfret_core::pickup::Selector;
use wingfret_core::pitch::midi_to_hz;
use wingfret_instrument::InstrumentDef;
use wingfret_perform::{Engine, EngineSettings, InputEvent, Plucking};

const ALL: [(&str, &str); 9] = [
    ("wren", include_str!("../../../instruments/wren.toml")),
    ("kestrel", include_str!("../../../instruments/kestrel.toml")),
    ("noctule", include_str!("../../../instruments/noctule.toml")),
    ("tawny", include_str!("../../../instruments/tawny.toml")),
    ("vesper", include_str!("../../../instruments/vesper.toml")),
    ("swift", include_str!("../../../instruments/swift.toml")),
    ("rook", include_str!("../../../instruments/rook.toml")),
    ("linnet", include_str!("../../../instruments/linnet.toml")),
    ("serotine", include_str!("../../../instruments/serotine.toml")),
];

fn load(text: &str) -> InstrumentDef {
    let l = wingfret_instrument::parse(text).unwrap();
    assert!(l.warnings.is_empty(), "{}: {:?}", l.def.name, l.warnings);
    l.def
}

#[test]
fn every_instrument_loads_without_warnings() {
    let counts: Vec<usize> = ALL.iter().map(|(_, t)| load(t).strings.len()).collect();
    assert_eq!(counts, vec![6, 7, 9, 4, 5, 6, 6, 6, 4]);
    let noctule = load(ALL[2].1);
    assert!(noctule.strings[8].scale_length_m > noctule.strings[0].scale_length_m + 0.05);
}

/// Pitch error (cents) of partial 1 and of the fitted series for each string and fret.
fn pitch_errors(inst: &InstrumentDef, frets: &[f32]) -> Vec<(usize, f32, f64, f64)> {
    let fs = 48_000.0f32;
    let mut out = Vec::new();
    for s in 0..inst.strings.len() {
        for &fret in frets {
            let ev = vec![
                (0.0, BankEvent::Stop { string: s, fret, glide_ms: 0.0 }),
                (0.0, BankEvent::Pluck { string: s, position_m: 0.1, velocity: 0.8 }),
            ];
            let spec = RenderSpec {
                sample_rate: fs,
                duration_s: 1.6,
                signal: Signal::Displacement,
                ..Default::default()
            };
            let x = render(inst, &ev, &spec);
            let want = midi_to_hz(inst.strings[s].note + fret, 440.0) as f64;
            let sp = Spectrum::new(&x, fs as f64, (0.3 * fs) as usize, (1.2 * fs) as usize, 8);
            let b = inst.strings[s].inharmonicity as f64;
            let fit = fit_pitch(&sp, want, b, 5000.0, -60.0).expect("no partials");
            let peak = fit.f1_measured.unwrap_or(fit.f1_fit);
            out.push((s, fret, cents(peak, want), cents(fit.f1_fit, want)));
        }
    }
    out
}

/// Tuning, scale lengths (multiscale included) and loop compensation, with the body held still.
#[test]
fn pitch_within_one_cent_on_every_instrument() {
    let mut bad = Vec::new();
    let mut worst = 0.0f64;
    for (name, text) in ALL {
        let mut inst = load(text);
        inst.bridge.admittance = 0.0;
        let frets = [0.0f32, 5.0, 12.0, inst.fret_count as f32];
        for (s, fret, c, _) in pitch_errors(&inst, &frets) {
            worst = worst.max(c.abs());
            if fret == 12.0 && s == 0 {
                eprintln!("{name} string 1 fret 12: {c:+.4} cents");
            }
            if c.abs() > 1.0 {
                bad.push(format!("{name} string {} fret {fret}: {c:+.3} cents", s + 1));
            }
        }
    }
    eprintln!("worst pitch error: {worst:.3} cents");
    assert!(bad.is_empty(), "{bad:#?}");
}

/// With the moving body, a note on a body resonance is pulled a little (a wolf note); everything
/// else stays within a cent.
#[test]
fn body_resonances_only_pull_notes_slightly() {
    for (name, text) in ALL {
        let inst = load(text);
        let modes: Vec<f64> = inst.bridge.modes.iter().map(|m| m.hz as f64).collect();
        let mut frets = vec![0.0f32, 7.0, 12.0, inst.fret_count as f32];
        if name == "noctule" {
            // Include the upper frets where coupling pulled the low strings out of tune.
            frets.extend([17.0, 19.0, 23.0]);
        }
        for (s, fret, peak, fit) in pitch_errors(&inst, &frets) {
            if name == "noctule" {
                assert!(peak.abs() <= 1.0, "{name} string {} fret {fret}: {peak:+.2} cents", s + 1);
            }
            let f = midi_to_hz(inst.strings[s].note + fret, 440.0) as f64;
            let on_mode = modes.iter().any(|m| (f / m).log2().abs() < 0.04);
            let limit = if on_mode { 5.0 } else { 1.0 };
            assert!(
                peak.abs() <= limit || fit.abs() <= 1.0,
                "{name} string {} fret {fret} ({f:.0} Hz): {peak:+.2} cents",
                s + 1
            );
        }
    }
}

/// Band energy of `x` between `lo` and `hi` Hz, dB.
fn band_db(x: &[f32], fs: f32, lo: f64, hi: f64) -> f64 {
    let sp = Spectrum::new(x, fs as f64, 0, x.len(), 2);
    let mut e = 0.0;
    let n = ((hi - lo) / 0.5).ceil().max(1.0) as usize;
    for k in 0..n {
        let f = lo + (hi - lo) * (k as f64 + 0.5) / n as f64;
        e += sp.amp_at(f).powi(2);
    }
    10.0 * (e / n as f64 * (hi - lo)).max(1e-30).log10()
}

fn play(inst: InstrumentDef, key: u8, velocity: f32, secs: f32) -> Vec<f32> {
    let fs = 48_000.0;
    let bass = inst.kind == wingfret_instrument::Kind::Bass;
    let mut e = Engine::new(inst, fs);
    let mut set = EngineSettings { noise: 0.0, ..Default::default() };
    if bass {
        // The Bass entry's defaults: fingers, both pickups, keyswitches below the range.
        set.performer.keyswitch_base = 0;
        set.plucking = Plucking::Fingers;
        set.pick_position_m = 0.14;
        set.pickups.selector = Selector::Middle;
    }
    e.set_settings(&set);
    e.queue(0, InputEvent::NoteOn { channel: 0, key, velocity, voice_id: None });
    let mut x = vec![0.0f32; (secs * fs) as usize];
    for c in x.chunks_mut(512) {
        e.render(c);
    }
    x
}

#[test]
fn basses_have_weight_without_sub_rumble() {
    let fs = 48_000.0;
    let guitar = play(load(ALL[0].1), 52, 0.7, 2.0);
    for (name, text, key) in
        [("tawny", ALL[3].1, 28u8), ("vesper", ALL[4].1, 23), ("serotine", ALL[8].1, 28)]
    {
        let x = play(load(text), key, 0.7, 2.0);
        let f1 = midi_to_hz(key as f32, 440.0) as f64;
        let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let peak_db = 20.0 * peak.log10();
        let fund = band_db(&x, fs, f1 * 0.9, f1 * 1.1);
        let low = band_db(&x, fs, f1 * 0.9, 250.0);
        let all = band_db(&x, fs, 20.0, 8000.0);
        let sub = band_db(&x, fs, 2.0, f1 * 0.6);
        let g_peak = 20.0 * guitar.iter().fold(0.0f32, |m, v| m.max(v.abs())).log10();
        eprintln!(
            "{name}: peak {peak_db:.1} dBFS (guitar {g_peak:.1}), low/all {:.1} dB, fundamental {fund:.1}, sub {:.1} dB under it",
            low - all,
            fund - sub
        );
        // A bass DI sits in the same range as the guitar's.
        assert!((peak_db - g_peak).abs() < 8.0, "{name} level {peak_db:.1} vs guitar {g_peak:.1}");
        // Most of the energy is below 250 Hz, the fundamental is present...
        assert!(low - all > -3.0, "{name}: thin low end");
        assert!(fund > all - 15.0, "{name}: weak fundamental");
        // ...and there is nothing below it.
        assert!(fund - sub > 30.0, "{name}: sub content");
    }
}

/// Compare the same RMS windows as the DI calibration, without any reference audio in CI.
fn fade_db(text: &str, settings: &EngineSettings, key: u8) -> f64 {
    use wingfret_cli::analysis::rms;

    let mut engine = Engine::new(load(text), 48_000.0);
    engine.set_settings(settings);
    engine.handle(InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None });
    let audio = run(&mut engine, 2.5);
    20.0 * (rms(&audio[2400..16800]) / rms(&audio[72000..120000])).log10()
}

#[test]
fn noctule_sustain_spans_all_nine_strings() {
    use wingfret_perform::BankKind;

    let text = include_str!("../../../instruments/noctule.toml");
    for model in [BankKind::Waveguide, BankKind::Modal] {
        let mut settings = EngineSettings {
            string_model: model,
            pitch_glide: 1.0,
            string_beating: 1.0,
            plucking: Plucking::Pick,
            ..Default::default()
        };
        settings.performer.keyswitch_base = 0;
        settings.pickups.selector = Selector::Bridge;
        for key in [25, 30, 35, 40, 45, 50, 55, 59, 64] {
            let fade = fade_db(text, &settings, key);
            // The three extended strings sustain longer than the top pair. The treble
            // strings naturally lose level faster but should still ring after two seconds.
            let expected = match key {
                25..=35 => 9.0..14.5,
                40..=55 => 7.0..15.0,
                _ => 13.0..21.0,
            };
            assert!(expected.contains(&fade), "{model:?} key {key}: {fade} dB");
        }
    }
}

#[test]
fn basses_sustain_across_the_neck() {
    use wingfret_perform::BankKind;

    for (name, text) in [
        ("Tawny", include_str!("../../../instruments/tawny.toml")),
        ("Serotine", include_str!("../../../instruments/serotine.toml")),
        ("Vesper", include_str!("../../../instruments/vesper.toml")),
    ] {
        for model in [BankKind::Waveguide, BankKind::Modal] {
            let picked = name == "Vesper";
            let mut settings = EngineSettings {
                string_model: model,
                pitch_glide: 1.0,
                string_beating: 1.0,
                plucking: if picked { Plucking::Pick } else { Plucking::Fingers },
                pick_position_m: 0.14,
                ..Default::default()
            };
            settings.performer.keyswitch_base = 0;
            settings.pickups.selector = if picked { Selector::Bridge } else { Selector::Middle };
            let fade_db = |key| fade_db(text, &settings, key);
            let open = [28, 33, 38, 43].map(fade_db);
            if picked {
                // The picked reference has a faster low end and a more even fade across all five strings.
                let low_b = fade_db(23);
                assert!(
                    open.iter().chain([&low_b]).all(|d| (9.0..15.0).contains(d)),
                    "{name} {model:?}: {low_b} {open:?}"
                );
            } else {
                assert!(open.iter().all(|d| (4.0..12.0).contains(d)), "{name} {model:?}: {open:?}");
            }
            let [b, c, cs] = [59, 60, 61].map(fade_db);
            assert!((c - (b + cs) / 2.0).abs() < 4.0, "{name} {model:?}: {b} {c} {cs}");
            if name == "Tawny" {
                // The dual-pickup reference loses level more quickly around G1 than on the upper G string.
                let g3 = fade_db(55);
                assert!((4.0..8.5).contains(&g3), "{name} {model:?}: G3 {g3} dB");
                if matches!(model, BankKind::Waveguide) {
                    let g1 = fade_db(31);
                    assert!(g1 - g3 > 2.0, "{name}: G1 {g1} dB, G3 {g3} dB");
                }
            } else if name == "Serotine" && matches!(model, BankKind::Waveguide) {
                // D♯3 and E3 fade faster in the ascending sweep. Keep the effect local and
                // moderate since descending split-coil captures sustain these notes much longer.
                let [d, ds, e, f] = [50, 51, 52, 53].map(fade_db);
                let adjacent = (d + f) / 2.0;
                for fade in [ds, e] {
                    assert!((1.5..6.0).contains(&(fade - adjacent)), "{name}: {d} {ds} {e} {f}");
                }
            }
        }
    }
}

fn bass_engine(fretless: bool) -> Engine {
    let mut e = Engine::new(load(ALL[3].1), 48_000.0);
    let mut set = EngineSettings { noise: 0.0, fretless, ..Default::default() };
    set.performer.keyswitch_base = 0;
    set.plucking = Plucking::Fingers;
    set.pick_position_m = 0.14;
    set.pickups.selector = Selector::Middle;
    e.set_settings(&set);
    e
}

fn run(e: &mut Engine, secs: f32) -> Vec<f32> {
    let mut x = vec![0.0f32; (secs * 48_000.0) as usize];
    for c in x.chunks_mut(256) {
        e.render(c);
    }
    x
}

/// Slap and pop hit the frets: at a similar fundamental, much more presence in the attack than
/// a finger pluck of the same velocity, at every velocity.
#[test]
fn slap_and_pop_are_bright_and_percussive() {
    let band = |x: &[f32], lo, hi| band_db(&x[..4800], 48_000.0, lo, hi);
    // Open A (a thumb string) and open G (popped); keyswitch base 0: 8 = slap.
    // Slaps and pops are played hard; a soft pop does not snap on a real bass either.
    for velocity in [0.7f32, 1.0] {
        let on = |key| InputEvent::NoteOn { channel: 0, key, velocity, voice_id: None };
        for (key, name) in [(33u8, "slap"), (43, "pop")] {
            let mut plain = bass_engine(false);
            plain.queue(0, on(key));
            let p = run(&mut plain, 0.5);
            let mut slap = bass_engine(false);
            slap.queue(0, on(8));
            slap.queue(10, on(key));
            let s = run(&mut slap, 0.5);
            let f1 = midi_to_hz(key as f32, 440.0) as f64;
            let fund = band(&s, f1 * 0.7, f1 * 1.4) - band(&p, f1 * 0.7, f1 * 1.4);
            let presence = band(&s, 1200.0, 3000.0) - band(&p, 1200.0, 3000.0);
            eprintln!(
                "{name} v{velocity}: fundamental {fund:+.1} dB, presence {presence:+.1} dB vs a finger pluck"
            );
            assert!(fund.abs() < 6.0, "{name} v{velocity}: fundamental {fund:+.1} dB");
            assert!(presence > fund + 6.0, "{name} v{velocity}: presence {presence:+.1} dB");
            let peak = s.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(peak.is_finite() && peak < 1.0);
        }
    }
}

/// On a fretless neck the fingertip stops the string: the upper partials die sooner than on a
/// fret (the soft "mwah"), while the fundamental keeps ringing.
#[test]
fn fretless_fingertip_softens_the_highs() {
    let on = |key| InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None };
    let tone = |fretless: bool| {
        let mut e = bass_engine(fretless);
        e.queue(0, on(40)); // E2: the D string at fret 2
        let x = run(&mut e, 1.2);
        let late = &x[24_000..57_600];
        let hf = band_db(late, 48_000.0, 400.0, 4000.0);
        let lf = band_db(late, 48_000.0, 60.0, 160.0);
        (hf, lf)
    };
    let ((hf_f, lf_f), (hf_x, lf_x)) = (tone(false), tone(true));
    eprintln!(
        "0.5-1.2 s: fretted HF {hf_f:.1} LF {lf_f:.1}; fretless HF {hf_x:.1} LF {lf_x:.1} dB"
    );
    assert!(hf_x < hf_f - 3.0, "fretless highs do not fall faster");
    assert!(lf_x > lf_f - 6.0, "fretless fundamental dies too");
}

/// Letting go of a note mutes it smoothly: no click louder than the note, even on the basses'
/// large low strings.
#[test]
fn releases_do_not_click() {
    for (name, text) in ALL {
        let inst = load(text);
        let bass = inst.kind == wingfret_instrument::Kind::Bass;
        let low = inst.strings.iter().map(|s| s.note).fold(f32::MAX, f32::min) as u8;
        let mut e = Engine::new(inst, 48_000.0);
        let mut set = EngineSettings { noise: 0.0, ..Default::default() };
        if bass {
            set.performer.keyswitch_base = 0;
        }
        e.set_settings(&set);
        // The lowest open string and a fretted note on it, each released after 100 ms.
        for key in [low, low + 3] {
            e.queue(0, InputEvent::NoteOn { channel: 0, key, velocity: 0.9, voice_id: None });
            e.queue(4800, InputEvent::NoteOff { channel: 0, key, voice_id: None });
            let x = run(&mut e, 0.5);
            let peak = |a: &[f32]| a.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            let (note, release) = (peak(&x[..4700]), peak(&x[4800..9600]));
            // The release window still holds the note's next passes (a bass seen from near the
            // bridge is a train of pulses, and a rounded pick makes the first no bigger than the
            // rest); a click would stand several dB above them.
            assert!(
                release <= note * 1.19,
                "{name} key {key}: release {:.1} dB over the note",
                20.0 * (release / note).log10()
            );
        }
    }
}
