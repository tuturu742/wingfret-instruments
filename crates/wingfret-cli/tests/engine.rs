//! M0 engine tests: pitch, bends, positions, decay, stability. Metrics, not golden audio.

use wingfret_cli::analysis::{Spectrum, cents, fit_pitch, rms_envelope};
use wingfret_cli::render::{BankEvent, RenderSpec, Signal, render};
use wingfret_core::filters::LossCoefs;
use wingfret_core::pitch::{midi_to_hz, stop_length_m};
use wingfret_instrument::InstrumentDef;

fn test6() -> InstrumentDef {
    wingfret_instrument::parse(include_str!("../../../instruments/test6.toml")).unwrap().def
}

fn spec(fs: f32, dur: f32) -> RenderSpec {
    RenderSpec {
        sample_rate: fs,
        duration_s: dur,
        signal: Signal::Displacement,
        ..Default::default()
    }
}

fn pluck(string: usize, fret: f32) -> Vec<(f32, BankEvent)> {
    vec![
        (0.0, BankEvent::Stop { string, fret, glide_ms: 0.0 }),
        (0.0, BankEvent::Pluck { string, position_m: 0.12, velocity: 0.8 }),
    ]
}

/// Partial-1 frequency of a single note via the stiff-string fit.
fn measure(x: &[f32], fs: f32, expect: f64, b: f64, start_s: f32) -> f64 {
    let sp = Spectrum::new(x, fs as f64, (start_s * fs) as usize, fs as usize, 8);
    let fit = fit_pitch(&sp, expect, b, 5000.0, -60.0).expect("no partials");
    fit.f1_measured.unwrap_or(fit.f1_fit)
}

fn expected_hz(inst: &InstrumentDef, s: usize, semis: f32, a4: f32) -> f64 {
    midi_to_hz(inst.strings[s].note + semis, a4) as f64
}

#[test]
fn pitch_within_one_cent_across_strings_frets_and_rates() {
    let inst = test6();
    let mut worst: f64 = 0.0;
    for &fs in &[44_100.0f32, 48_000.0, 96_000.0, 192_000.0] {
        for s in 0..inst.strings.len() {
            for &fret in &[0.0f32, 1.0, 5.0, 7.0, 12.0, 19.0, 24.0] {
                let x = render(&inst, &pluck(s, fret), &spec(fs, 1.25));
                let want = expected_hz(&inst, s, fret, 440.0);
                let got = measure(&x, fs, want, inst.strings[s].inharmonicity as f64, 0.2);
                let c = cents(got, want);
                worst = worst.max(c.abs());
                assert!(c.abs() <= 1.0, "fs {fs} string {} fret {fret}: {c:+.3} cents", s + 1);
            }
        }
    }
    eprintln!("worst pitch error: {worst:.3} cents");
}

#[test]
fn reference_pitch_and_capo() {
    let inst = test6();
    for &a4 in &[432.0f32, 445.0] {
        let mut sp = spec(48_000.0, 1.25);
        sp.reference_hz = a4;
        let x = render(&inst, &pluck(4, 3.0), &sp);
        let want = expected_hz(&inst, 4, 3.0, a4);
        let c = cents(measure(&x, 48_000.0, want, 5e-5, 0.2), want);
        assert!(c.abs() <= 1.0, "A4={a4}: {c:+.3}");
    }
    // Capo at 2 plus fret 3 sounds like fret 5.
    let mut ev = vec![(0.0, BankEvent::Capo { fret: 2.0 })];
    ev.extend(pluck(2, 3.0));
    let x = render(&inst, &ev, &spec(48_000.0, 1.25));
    let want = expected_hz(&inst, 2, 5.0, 440.0);
    let c = cents(measure(&x, 48_000.0, want, 1.2e-4, 0.2), want);
    assert!(c.abs() <= 1.0, "capo: {c:+.3}");
}

#[test]
fn bends_land_on_pitch() {
    let inst = test6();
    let fs = 48_000.0;
    for &(s, fret, semis) in
        &[(1usize, 8.0f32, 2.0f32), (2, 7.0, 1.0), (5, 0.0, -12.0), (0, 12.0, 3.0)]
    {
        let mut ev = pluck(s, fret);
        ev.push((0.05, BankEvent::Bend { string: s, semitones: semis, glide_ms: 100.0 }));
        let x = render(&inst, &ev, &spec(fs, 1.5));
        let want = expected_hz(&inst, s, fret + semis, 440.0);
        let c = cents(measure(&x, fs, want, inst.strings[s].inharmonicity as f64, 0.3), want);
        assert!(c.abs() <= 1.0, "string {} fret {fret} bend {semis}: {c:+.3}", s + 1);
    }
}

/// Level of partial `n` relative to the mean of its neighbours, dB.
fn notch_depth(x: &[f32], fs: f32, f1: f64, b: f64, n: usize, start_s: f32) -> f64 {
    let sp = Spectrum::new(x, fs as f64, (start_s * fs) as usize, fs as usize / 2, 8);
    let fit = fit_pitch(&sp, f1, b, 5000.0, -120.0).unwrap();
    let amp = |k: usize| fit.partials.iter().find(|p| p.n == k).map(|p| p.amp).unwrap_or(1e-12);
    20.0 * (amp(n) / (0.5 * (amp(n - 1) + amp(n + 1)))).log10()
}

#[test]
fn pick_position_puts_notches_at_the_right_partials() {
    let inst = test6();
    let fs = 48_000.0;
    let s = 5;
    let len = inst.strings[s].scale_length_m;
    for &div in &[5usize, 7] {
        let ev = vec![(
            0.0,
            BankEvent::Pluck { string: s, position_m: len / div as f32, velocity: 0.8 },
        )];
        let mut sp = spec(fs, 1.0);
        sp.tap_m = 0.093; // not at a low-order node
        let x = render(&inst, &ev, &sp);
        let d = notch_depth(&x, fs, expected_hz(&inst, s, 0.0, 440.0), 6e-5, div, 0.1);
        assert!(d < -15.0, "pluck at L/{div}: partial {div} only {d:.1} dB down");
    }
}

#[test]
fn tap_position_stays_physical_during_a_bend() {
    // A tap at L/4 notches partial 4. Bending changes tension, not length, so the notch stays.
    let inst = test6();
    let fs = 48_000.0;
    let s = 4;
    let len = inst.strings[s].scale_length_m;
    let mut sp = spec(fs, 1.6);
    sp.tap_m = len / 4.0;
    let ev = vec![
        (0.0, BankEvent::Pluck { string: s, position_m: 0.137, velocity: 0.8 }),
        (0.6, BankEvent::Bend { string: s, semitones: 2.0, glide_ms: 80.0 }),
    ];
    let x = render(&inst, &ev, &sp);
    let before = notch_depth(&x, fs, expected_hz(&inst, s, 0.0, 440.0), 5e-5, 4, 0.05);
    let after = notch_depth(&x, fs, expected_hz(&inst, s, 2.0, 440.0), 5e-5, 4, 0.9);
    assert!(before < -15.0 && after < -15.0, "notch before {before:.1} dB, after {after:.1} dB");

    // Fretting at 12 halves the length: the same tap is now at L/2, notching partial 2.
    let x = render(
        &inst,
        &[
            (0.0, BankEvent::Stop { string: s, fret: 12.0, glide_ms: 0.0 }),
            (0.0, BankEvent::Pluck { string: s, position_m: 0.07, velocity: 0.8 }),
        ],
        &sp,
    );
    assert!((stop_length_m(len, 12.0) - len / 2.0).abs() < 1e-6);
    let d = notch_depth(&x, fs, expected_hz(&inst, s, 12.0, 440.0), 5e-5, 2, 0.05);
    assert!(d < -15.0, "fret 12 tap at L/2: partial 2 only {d:.1} dB down");
}

#[test]
fn fundamental_decays_at_the_instrument_rate() {
    let inst = test6();
    let fs = 48_000.0;
    for s in [0usize, 5] {
        let x = render(&inst, &pluck(s, 0.0), &spec(fs, 3.0));
        let f1 = expected_hz(&inst, s, 0.0, 440.0);
        let a = |t: f32| {
            Spectrum::new(&x, fs as f64, (t * fs) as usize, (0.5 * fs) as usize, 4)
                .peak(f1 * 0.97, f1 * 1.03)
                .unwrap()
                .1
        };
        let db_per_s = 20.0 * (a(2.2) / a(0.2)).log10() / 2.0;
        let t60 = -60.0 / db_per_s;
        // The loss filter's decay at the fundamental: near t60_low for a low string, already
        // a little faster on the top E (330 Hz is on the way to the loss corner).
        let d = &inst.strings[s];
        let c = LossCoefs::design(
            d.t60_low_s as f64,
            d.t60_high_s as f64,
            d.loss_corner_hz as f64,
            f1,
            fs as f64,
        );
        let per_pass_db = 20.0 * c.magnitude(2.0 * std::f64::consts::PI * f1 / fs as f64).log10();
        let want = -60.0 / (per_pass_db * f1);
        assert!(want <= d.t60_low_s as f64 + 1e-9);
        assert!((t60 / want - 1.0).abs() < 0.15, "string {}: T60 {t60:.2} s, want {want}", s + 1);
    }
}

#[test]
fn energy_never_grows() {
    // Long sustain, all strings ringing, a bend and a fret change mid-note.
    let inst = test6();
    let fs = 48_000.0;
    let mut ev = Vec::new();
    for s in 0..6 {
        ev.push((0.0, BankEvent::Pluck { string: s, position_m: 0.12, velocity: 1.0 }));
    }
    ev.push((1.0, BankEvent::Stop { string: 2, fret: 2.0, glide_ms: 0.0 }));
    ev.push((1.5, BankEvent::Bend { string: 1, semitones: 1.0, glide_ms: 200.0 }));
    let mut sp = spec(fs, 6.0);
    sp.signal = Signal::Bridge;
    let x = render(&inst, &ev, &sp);
    assert!(x.iter().all(|v| v.is_finite()));
    let env = rms_envelope(&x, (0.25 * fs) as usize);
    for w in env.windows(2).skip(1) {
        assert!(w[1] <= w[0] * 1.05, "energy grew: {:.4e} -> {:.4e}", w[0], w[1]);
    }
}

#[test]
fn out_of_range_instrument_is_clamped_and_stable() {
    let text = r#"
        schema_version = 1
        name = "bad"
        [[strings]]
        note = 1
        scale_length_m = 9.0
        inharmonicity = 1.0
        t60_low_s = 1e9
        t60_high_s = -4
        [[strings]]
        note = 127
        scale_length_m = 0.01
    "#;
    let l = wingfret_instrument::parse(text).unwrap();
    assert!(!l.warnings.is_empty());
    let mut ev = Vec::new();
    for s in 0..2 {
        for &fret in &[0.0, 24.0] {
            ev.push((fret / 24.0, BankEvent::Stop { string: s, fret, glide_ms: 0.0 }));
            ev.push((fret / 24.0, BankEvent::Pluck { string: s, position_m: 0.05, velocity: 1.0 }));
        }
        ev.push((1.5, BankEvent::Bend { string: s, semitones: -24.0, glide_ms: 50.0 }));
    }
    for &fs in &[44_100.0f32, 192_000.0] {
        let x = render(&l.def, &ev, &spec(fs, 2.5));
        assert!(x.iter().all(|v| v.is_finite() && v.abs() < 50.0), "unstable at {fs}");
    }
}

#[test]
fn reference_clips_render() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/clips");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "toml") {
            if wingfret_cli::perform_script::is_perform_script(&p) {
                let s = wingfret_cli::perform_script::load(&p)
                    .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                let x = wingfret_cli::perform_script::render(&s);
                assert!(x.iter().all(|v| v.is_finite()), "{}", p.display());
                let pk = wingfret_cli::analysis::peak(&x);
                // Headroom: a hard slap is the loudest thing a bass does and still stays well
                // under full scale.
                assert!(pk > 0.0 && pk < 0.8, "{}: peak {pk}", p.display());
                n += 1;
                continue;
            }
            let s =
                wingfret_cli::script::load(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let x = render(&s.instrument, &s.events, &s.spec);
            assert!(x.iter().all(|v| v.is_finite()), "{}", p.display());
            assert!(wingfret_cli::analysis::peak(&x) > 0.0, "{} is silent", p.display());
            n += 1;
        }
    }
    assert!(n >= 12);
}
