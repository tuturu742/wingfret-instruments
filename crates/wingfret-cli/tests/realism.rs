//! M3 checks: retaking a string, humaniser, harmonics, pinch harmonics, ghost notes, tapping,
//! sympathetic ringing.

use wingfret_cli::analysis::{Spectrum, fit_pitch, rms};
use wingfret_perform::{Engine, EngineSettings, InputEvent, InputMode};

const FS: f32 = 48_000.0;

fn wren() -> wingfret_instrument::InstrumentDef {
    wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap().def
}

fn on(key: u8, velocity: f32) -> InputEvent {
    InputEvent::NoteOn { channel: 0, key, velocity, voice_id: None }
}

fn off(key: u8) -> InputEvent {
    InputEvent::NoteOff { channel: 0, key, voice_id: None }
}

fn ms(t: f32) -> usize {
    (t * FS / 1000.0) as usize
}

fn hz(key: f32) -> f64 {
    440.0 * ((key as f64 - 69.0) / 12.0).exp2()
}

fn engine(set: impl FnOnce(&mut EngineSettings)) -> Engine {
    let mut e = Engine::new(wren(), FS);
    let mut s = EngineSettings { noise: 0.0, ..Default::default() };
    set(&mut s);
    e.set_settings(&s);
    e
}

fn play(e: &mut Engine, script: &[(f32, InputEvent)], seconds: f32) -> Vec<f32> {
    for &(t, ev) in script {
        e.queue((t * FS) as u32, ev);
    }
    let mut x = vec![0.0f32; (seconds * FS) as usize];
    e.render(&mut x);
    x
}

/// Energy of the first difference (high frequencies) in a window, dB.
fn hf_db(x: &[f32], from: usize, len: usize) -> f64 {
    let e: f64 = x[from..from + len].windows(2).map(|w| ((w[1] - w[0]) as f64).powi(2)).sum();
    10.0 * e.max(1e-30).log10()
}

#[test]
fn retaken_string_has_no_click() {
    // Guitar mode: channel 1 is string 1, so every note lands on the same string.
    let mode = |s: &mut EngineSettings| s.performer.mode = InputMode::Guitar;
    let note = |key| InputEvent::NoteOn { channel: 0, key, velocity: 0.8, voice_id: None };
    let note_off = |key| InputEvent::NoteOff { channel: 0, key, voice_id: None };
    // Fresh pluck on a silent string.
    let fresh = play(&mut engine(mode), &[(0.1, note(71))], 0.2);
    // The same pluck while the string rings loudly at another fret.
    let retake =
        play(&mut engine(mode), &[(0.0, note(69)), (0.1, note_off(69)), (0.1, note(71))], 0.2);
    let at = ms(100.0);
    let (f, r) = (hf_db(&fresh, at, ms(5.0)), hf_db(&retake, at, ms(5.0)));
    eprintln!("high-frequency energy at the pick: fresh {f:.1} dB, retaken {r:.1} dB");
    assert!(r < f + 3.0, "retake clicks: {r:.1} dB vs fresh {f:.1} dB");
    // The new note is at its own pitch.
    let spec = Spectrum::new(&retake, FS as f64, at + ms(30.0), ms(60.0), 8);
    let p = fit_pitch(&spec, hz(71.0), 1e-4, 4000.0, -40.0).unwrap();
    assert!((p.f1_fit / hz(71.0) - 1.0).abs() < 0.003, "{}", p.f1_fit);
}

#[test]
fn humaniser_is_the_same_from_any_start_point() {
    let spb = 24_000.0; // 120 bpm
    let human = |s: &mut EngineSettings| s.humanize = 1.0;
    // The same note every 8 beats, short, so the instrument (sympathetic strings included) is
    // silent again before the next one.
    let beats: Vec<usize> = (0..4).map(|i| i * 8).collect();
    let run = |start_beat: usize| {
        let mut e = engine(human);
        e.set_transport(Some((start_beat as f64, spb)));
        for &b in beats.iter().filter(|&&b| b >= start_beat) {
            let at = ((b - start_beat) as f64 * spb) as u32;
            e.queue(at, on(57, 0.7));
            e.queue(at + 6_000, off(57));
        }
        let len = ((32 - start_beat) as f64 * spb) as usize;
        let mut x = vec![0.0f32; len];
        e.render(&mut x);
        x
    };
    let full = run(0);
    let late = run(16);
    let from = (16.0 * spb) as usize;
    assert_eq!(&full[from..], &late[..], "humanised notes differ with the start point");
    // And it does vary the notes: onsets are not all on the grid, levels differ.
    let onset = |b: usize| {
        let s = (b as f64 * spb) as usize;
        full[s..].iter().position(|v| v.abs() > 1e-4).unwrap()
    };
    let delays: Vec<usize> = beats.iter().map(|&b| onset(b)).collect();
    eprintln!("onset delays (samples): {delays:?}");
    assert!(delays.iter().any(|&d| d != delays[0]), "humaniser did nothing");
    assert!(delays.iter().all(|&d| d < ms(14.0)), "late by more than the range");
}

#[test]
fn natural_harmonic_sounds_an_octave_up_without_the_fundamental() {
    // Harmonic keyswitch, then E3: the 12th-fret harmonic of the low E string.
    let mut e = engine(|_| {});
    let x = play(&mut e, &[(0.0, on(29, 1.0)), (0.0, off(29)), (0.01, on(52, 0.8))], 1.0);
    let spec = Spectrum::new(&x, FS as f64, ms(300.0), ms(500.0), 8);
    let fund = spec.amp_at(hz(40.0));
    let oct = spec.amp_at(hz(52.0));
    eprintln!("harmonic: fundamental {:.1} dB below the octave", 20.0 * (oct / fund).log10());
    assert!(oct > fund * 30.0, "fundamental not suppressed: {fund} vs {oct}");
    let p = fit_pitch(&spec, hz(52.0), 1e-4, 3000.0, -40.0).unwrap();
    assert!((p.f1_fit / hz(52.0) - 1.0).abs() < 0.003);
}

#[test]
fn artificial_harmonic_when_there_is_no_natural_one() {
    // C#5 (73) has no natural harmonic on Wren: fretted C#4, touched 12 frets higher.
    let mut e = engine(|_| {});
    let x = play(&mut e, &[(0.0, on(29, 1.0)), (0.0, off(29)), (0.01, on(73, 0.8))], 0.8);
    let spec = Spectrum::new(&x, FS as f64, ms(250.0), ms(400.0), 8);
    let fund = spec.amp_at(hz(61.0));
    let oct = spec.amp_at(hz(73.0));
    assert!(oct > fund * 10.0, "{fund} vs {oct}");
}

#[test]
fn pinch_harmonic_brings_out_an_upper_partial() {
    let level = |artic_key: u8| {
        let mut e = engine(|_| {});
        let x = play(
            &mut e,
            &[(0.0, on(artic_key, 1.0)), (0.0, off(artic_key)), (0.01, on(52, 0.9))],
            0.6,
        );
        let spec = Spectrum::new(&x, FS as f64, ms(150.0), ms(400.0), 8);
        let f1 = spec.amp_at(hz(52.0));
        let upper = (3..=9).map(|n| spec.amp_at(hz(52.0) * n as f64)).fold(0.0f64, f64::max);
        upper / f1
    };
    let (normal, pinch) = (level(24), level(30));
    eprintln!("strongest upper partial vs partial 1: normal {normal:.3}, pinch {pinch:.3}");
    assert!(pinch > normal * 3.0);
}

#[test]
fn ghost_notes_are_short_and_tapped_notes_are_softer() {
    let mut e = engine(|_| {});
    let ghost = play(&mut e, &[(0.0, on(57, 0.05))], 0.4);
    let early = rms(&ghost[..ms(20.0)]);
    let late = rms(&ghost[ms(200.0)..ms(300.0)]);
    assert!(late < early * 0.03, "ghost note rings: {early} -> {late}");

    let picked = play(&mut engine(|_| {}), &[(0.0, on(64, 0.8))], 0.3);
    let tapped =
        play(&mut engine(|_| {}), &[(0.0, on(31, 1.0)), (0.0, off(31)), (0.01, on(64, 0.8))], 0.3);
    let (p, t) = (rms(&picked[..ms(80.0)]), rms(&tapped[ms(10.0)..ms(90.0)]));
    assert!(t < p && t > p * 0.1, "tap {t} vs pick {p}");
    let spec = Spectrum::new(&tapped, FS as f64, ms(60.0), ms(200.0), 8);
    let f = fit_pitch(&spec, hz(64.0), 1e-4, 3000.0, -40.0).unwrap().f1_fit;
    assert!((f / hz(64.0) - 1.0).abs() < 0.003, "{f}");
}

#[test]
fn unplayed_strings_ring_in_sympathy_unless_muted() {
    // E4 on string 2 (fret 5): the open high E is in unison.
    let ring = |idle_mute: bool| {
        let mut e = engine(|s| {
            s.performer.mode = InputMode::Guitar;
            s.idle_mute = idle_mute;
        });
        e.handle(InputEvent::NoteOn { channel: 1, key: 64, velocity: 0.9, voice_id: None });
        let mut buf = vec![0.0f32; 256];
        let (mut played, mut open) = (0.0f64, 0.0f64);
        for i in 0..(FS as usize * 3 / 256) {
            e.render(&mut buf);
            if i > (FS as usize * 2 / 256) {
                played += rms(e.string_output(1)).powi(2);
                open += rms(e.string_output(0)).powi(2);
            }
        }
        10.0 * (open / played).log10()
    };
    let (free, muted) = (ring(false), ring(true));
    eprintln!("open E vs played string after 2 s: free {free:.1} dB, hand-muted {muted:.1} dB");
    assert!(free > -30.0, "no sympathetic ringing: {free:.1} dB");
    assert!(muted < free - 10.0, "muting does not stop it: {muted:.1} vs {free:.1}");
}

#[test]
fn voice_only_releases_follow_humanised_starts() {
    let voice_id = Some(42);
    for release in [
        InputEvent::NoteOff { channel: 0, key: 254, voice_id },
        InputEvent::Choke { channel: 0, key: 254, voice_id },
    ] {
        let mut e = engine(|s| s.humanize = 1.0);
        e.queue(0, InputEvent::NoteOn { channel: 3, key: 52, velocity: 0.8, voice_id });
        e.render(&mut [0.0; 240]);
        e.queue(0, release);
        e.render(&mut [0.0; 400]);
        assert!(e.view().held.contains(&true));
        e.render(&mut [0.0; 1000]);
        assert!(!e.view().held.contains(&true));
    }
}

#[test]
fn panic_respects_its_timestamp_and_cancels_pending_starts() {
    for panic in [
        InputEvent::AllNotesOff,
        InputEvent::Cc { channel: 0, cc: 120, value: 0.0 },
        InputEvent::Cc { channel: 0, cc: 123, value: 0.0 },
    ] {
        for amount in [0.0, 1.0] {
            let mut e = engine(|s| s.humanize = amount);
            e.queue(0, on(52, 0.8));
            e.queue(240, panic);
            e.queue(2000, on(60, 0.8));
            e.render(&mut [0.0; 1800]);
            assert_eq!(e.pluck_log().count(), usize::from(amount == 0.0));
            assert!(!e.view().held.contains(&true));
            e.render(&mut [0.0; 1800]);
            assert!(e.view().held.contains(&true));
        }
    }
}

#[test]
fn a_later_dead_keyswitch_does_not_change_a_pending_pluck() {
    let mut e = engine(|s| s.humanize = 1.0);
    e.queue(0, on(52, 0.8));
    e.queue(240, on(28, 0.8));
    e.render(&mut [0.0; 1500]);
    assert!(e.view().held.contains(&true));
    assert_eq!(e.view().articulation, wingfret_perform::Articulation::Dead);
}

#[test]
fn same_sample_keyswitch_precedes_even_an_early_note() {
    for seed in 1..=8 {
        let mut e = engine(|s| {
            s.lookahead_ms = 30.0;
            s.humanize = 1.0;
            s.humanize_seed = seed;
        });
        e.queue(0, on(52, 0.8));
        e.queue(0, on(28, 0.8));
        e.render(&mut [0.0; 2000]);
        assert_eq!(e.pluck_log().count(), 1);
        assert!(!e.view().held.contains(&true), "seed {seed}");
    }
}

#[test]
fn a_delayed_pluck_cannot_separate_the_next_note_from_its_keyswitch() {
    for seed in 1..=16 {
        let mut e = engine(|s| {
            s.lookahead_ms = 30.0;
            s.humanize = 1.0;
            s.humanize_seed = seed;
        });
        e.queue(0, on(52, 0.8));
        e.queue(48, on(64, 0.8));
        e.queue(48, on(28, 0.8));
        e.render(&mut [0.0; 2400]);
        assert_eq!(e.view().held.iter().filter(|&&b| b).count(), 1, "seed {seed}");
    }
}
