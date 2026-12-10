//! M2 checks on the full engine: legato, palm mute, slides, vibrato, scheduling, chords.

use wingfret_cli::analysis::{Spectrum, cents, fit_pitch, rms, t60};
use wingfret_instrument::InstrumentDef;
use wingfret_perform::{Engine, InputEvent};

const FS: f32 = 48_000.0;

fn wren() -> InstrumentDef {
    wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap().def
}

fn on(key: u8, velocity: f32) -> InputEvent {
    InputEvent::NoteOn { channel: 0, key, velocity, voice_id: None }
}

fn off(key: u8) -> InputEvent {
    InputEvent::NoteOff { channel: 0, key, voice_id: None }
}

fn cc(cc: u8, value: f32) -> InputEvent {
    InputEvent::Cc { channel: 0, cc, value }
}

fn hz(key: f64) -> f64 {
    440.0 * ((key - 69.0) / 12.0).exp2()
}

fn render(e: &mut Engine, seconds: f32) -> Vec<f32> {
    let mut buf = vec![0.0f32; (seconds * FS) as usize];
    e.render(&mut buf);
    buf
}

/// Pitch of partial 1 in `x[start..start+len]`.
fn pitch(x: &[f32], start: usize, len: usize, guess_hz: f64) -> f64 {
    let spec = Spectrum::new(x, FS as f64, start, len, 8);
    fit_pitch(&spec, guess_hz, 1e-4, 3000.0, -40.0).expect("pitch").f1_fit
}

fn ms(t: f32) -> usize {
    (t * FS / 1000.0) as usize
}

#[test]
fn hammer_and_pull_off_change_pitch_without_a_new_pick() {
    let mut e = Engine::new(wren(), FS);
    e.handle(on(57, 0.8)); // A3
    let a = render(&mut e, 0.3);
    e.handle(on(59, 0.8)); // B3 while A3 is held: hammer-on
    let b = render(&mut e, 0.4);
    e.handle(off(59)); // pull off back to A3
    let c = render(&mut e, 0.4);

    // One pick only: the strings carry one pluck event and the legato changes.
    let attack = rms(&a[..ms(30.0)]);
    let before_hammer = rms(&a[a.len() - ms(30.0)..]);
    let after_hammer = rms(&b[..ms(30.0)]);
    let before_pull = rms(&b[b.len() - ms(30.0)..]);
    let after_pull = rms(&c[..ms(30.0)]);
    eprintln!(
        "attack {attack:.4}, hammer {before_hammer:.4} -> {after_hammer:.4}, pull {before_pull:.4} -> {after_pull:.4}"
    );
    // The hammer adds a little to what is ringing (a new pick would start over), and stays
    // below the pick's attack.
    assert!(after_hammer < attack, "hammer must be softer than a pick");
    assert!(after_hammer < before_hammer * 1.41, "the hammer added more than 3 dB");
    // A pull-off adds no energy (allow 1 dB for the change of pickup comb with length).
    assert!(after_pull < before_pull * 1.12, "pull-off re-excited the string");

    let pb = pitch(&b, ms(100.0), ms(250.0), hz(59.0));
    let pc = pitch(&c, ms(100.0), ms(250.0), hz(57.0));
    eprintln!(
        "hammer pitch {:+.2} cents, pull pitch {:+.2} cents",
        cents(pb, hz(59.0)),
        cents(pc, hz(57.0))
    );
    assert!(cents(pb, hz(59.0)).abs() < 3.0);
    assert!(cents(pc, hz(57.0)).abs() < 3.0);
}

/// Tremolo picking through the humaniser: every note is delayed a little at random, and its
/// note-off by as much. A note delayed less than the one before it must not be cut by that
/// note's late note-off (it was: some notes of a doubled tremolo guitar came out 10 dB down or
/// silent, a part that "stumbles").
#[test]
fn humanized_repeated_notes_are_never_cut_by_the_note_before() {
    let mut e = Engine::new(wren(), FS);
    e.set_settings(&wingfret_perform::EngineSettings { humanize: 1.0, ..Default::default() });
    let step = 3912u32; // sixteenths at 184 BPM
    let gap = 150u32; // the note-off about 3 ms before the next note
    // A fretted two-note shape (fretted notes are muted when let go, open strings ring on).
    for k in 0..48 {
        for key in [62, 65] {
            e.queue(k * step, on(key, 0.7));
        }
        for key in [62, 65] {
            e.queue(k * step + step - gap, off(key));
        }
    }
    let x = render(&mut e, 48.0 * step as f32 / FS + 0.5);
    // Each note from after its latest possible start (12 ms) to 50 ms.
    let level: Vec<f64> = (0..48)
        .map(|k| {
            let s = (k * step) as usize;
            20.0 * rms(&x[s + ms(13.0)..s + ms(50.0)]).log10()
        })
        .collect();
    let mut sorted = level.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[24];
    eprintln!("note levels {:.1} .. {:.1} dB, median {median:.1}", sorted[0], sorted[47]);
    assert!(
        sorted[0] > median - 4.0,
        "a note came out {:.1} dB under the others",
        median - sorted[0]
    );
}

#[test]
fn palm_mute_shortens_decay_and_darkens_the_tone() {
    let measure = |palm: f32| {
        let mut e = Engine::new(wren(), FS);
        e.handle(cc(4, palm));
        e.handle(on(52, 0.8)); // E3
        let x = render(&mut e, 2.0);
        let decay = t60(&x, FS as f64, 0.05, if palm > 0.0 { 0.4 } else { 1.5 }).unwrap();
        let spec = Spectrum::new(&x, FS as f64, ms(20.0), ms(150.0), 2);
        let mut lo = 0.0;
        let mut hi = 0.0;
        for (k, m) in spec.mag.iter().enumerate() {
            let f = k as f64 * spec.bin_hz;
            if f < 1000.0 {
                lo += m * m;
            } else if f < 8000.0 {
                hi += m * m;
            }
        }
        let p = pitch(&x, ms(50.0), ms(200.0), hz(52.0));
        (decay, 10.0 * (hi / lo).log10(), cents(p, hz(52.0)))
    };
    let (t_open, tilt_open, c_open) = measure(0.0);
    let (t_pm, tilt_pm, c_pm) = measure(1.0);
    eprintln!(
        "t60 {t_open:.2}s -> {t_pm:.2}s, highs/lows {tilt_open:.1} dB -> {tilt_pm:.1} dB, pitch {c_open:+.1} -> {c_pm:+.1} cents"
    );
    assert!(t_pm < t_open * 0.25, "palm mute must shorten the decay a lot");
    assert!(tilt_pm < tilt_open - 3.0, "palm mute must darken the tone");
    assert!(c_pm.abs() < 8.0, "palm mute must not detune much");
}

#[test]
fn slide_arrives_at_the_target_pitch() {
    let mut e = Engine::new(wren(), FS);
    e.handle(on(27, 0.8)); // slide keyswitch
    e.handle(on(57, 0.8));
    render(&mut e, 0.2);
    e.handle(on(62, 0.8)); // overlapping: slide A3 -> D4 on one string
    let x = render(&mut e, 0.6);
    let p = pitch(&x, ms(250.0), ms(300.0), hz(62.0));
    eprintln!("after slide {:+.2} cents", cents(p, hz(62.0)));
    assert!(cents(p, hz(62.0)).abs() < 3.0);
}

#[test]
fn vibrato_raises_the_average_pitch_by_half_its_depth() {
    let mut e = Engine::new(wren(), FS);
    e.handle(on(57, 0.8));
    e.handle(cc(1, 1.0)); // full mod wheel: 0.4 semitone one-sided vibrato
    let x = render(&mut e, 1.5);
    // Short windows at different LFO phases spread over about the full depth.
    let track: Vec<f64> = (0..12)
        .map(|i| cents(pitch(&x, ms(300.0) + i * ms(30.0), ms(60.0), hz(57.0)), hz(57.0)))
        .collect();
    let lo = track.iter().cloned().fold(f64::MAX, f64::min);
    let hi = track.iter().cloned().fold(f64::MIN, f64::max);
    eprintln!("vibrato track {track:.1?}");
    assert!(hi - lo > 20.0 && hi - lo < 60.0, "spread {:.1} cents", hi - lo);
    assert!(lo > -10.0, "vibrato must not go flat");
}

#[test]
fn queued_events_are_sample_accurate() {
    let mut e = Engine::new(wren(), FS);
    assert!(e.queue(1000, on(64, 0.8)));
    let x = render(&mut e, 0.1);
    let first = x.iter().position(|&v| v != 0.0).unwrap();
    assert!((1000..1010).contains(&first), "first sound at {first}");
}

#[test]
fn queued_chord_is_fingered_together() {
    let mut e = Engine::new(wren(), FS);
    // C major at one instant, in scrambled order.
    for k in [64, 48, 55, 60, 52] {
        e.queue(10, on(k, 0.7));
    }
    render(&mut e, 0.05);
    let v = e.view();
    let chart: String = (0..6)
        .rev()
        .map(|s| v.frets[s].map_or("x".to_string(), |f| format!("{}", f as i32)))
        .collect();
    assert_eq!(chart, "x32010");
}

#[test]
fn transport_jump_drops_future_notes_but_keeps_note_offs() {
    let mut e = Engine::new(wren(), FS);
    e.queue(0, on(52, 0.8));
    e.queue(20_000, off(52));
    e.queue(30_000, on(55, 0.8));
    render(&mut e, 0.1);
    e.transport_jump();
    render(&mut e, 1.0);
    let v = e.view();
    assert!(v.frets.iter().all(|f| f.is_none()), "{:?}", v.frets);
}

/// A note held through a flood of pitch-bend data (dense automation, MPE): its note-off, queued
/// after more controller events than the queue holds, still arrives and the note stops.
#[test]
fn a_flood_of_controllers_never_swallows_a_note_off() {
    let mut e = Engine::new(wren(), FS);
    e.queue(0, on(57, 0.8));
    for i in 0..2000u32 {
        e.queue(10 + i * 10, InputEvent::PitchBend { channel: 0, value: (i % 7) as f32 * 0.01 });
    }
    e.queue(20_500, off(57));
    let x = render(&mut e, 2.0);
    let playing = rms(&x[..ms(300.0)]);
    let after = rms(&x[x.len() - ms(300.0)..]);
    assert!(after < playing * 0.01, "the note still sounds after its note-off");
}

/// A string that turns into NaN (a bug, or a value nothing clamped) is reset; the other strings,
/// the main output, the piezo and the per-string outputs keep playing and never carry NaN.
#[test]
fn a_broken_string_never_silences_or_poisons_the_outputs() {
    for model in [wingfret_perform::BankKind::Waveguide, wingfret_perform::BankKind::Modal] {
        let mut e = Engine::new(wren(), FS);
        let st = wingfret_perform::EngineSettings {
            string_model: model,
            piezo_mix: 0.5,
            ..Default::default()
        };
        e.set_settings(&st);
        e.handle(on(40, 0.8)); // low E string
        e.handle(on(64, 0.8)); // high E string
        let _ = render(&mut e, 0.2);
        e.poke_string(0, f32::NAN);
        let mut block = vec![0.0f32; 512];
        let mut all = Vec::new();
        for _ in 0..40 {
            e.render(&mut block);
            assert!(block.iter().all(|x| x.is_finite()), "{model:?}: NaN in the main output");
            assert!(e.piezo_output().iter().all(|x| x.is_finite()), "{model:?}: NaN in the piezo");
            for s in 0..6 {
                assert!(e.string_output(s).iter().all(|x| x.is_finite()), "{model:?}: string {s}");
            }
            all.extend_from_slice(&block);
        }
        // The low E keeps ringing after the high E string blew up.
        let late = rms(&all[all.len() - 4800..]);
        assert!(late > 1e-4, "{model:?}: the output went silent ({late:e})");
    }
}

/// Clicking a fret in the instrument window plays that string at that fret, bypassing the
/// fingering; it sounds until released, and host note-offs do not end it.
#[test]
fn audition_plays_the_clicked_string_and_fret() {
    let mut e = Engine::new(wren(), FS);
    // String 4 (A) at fret 7: E3, which the fingering would put elsewhere.
    e.audition(4, Some(7.0), 0.75);
    assert_eq!(e.view().frets[4], Some(7.0));
    e.handle(off(52)); // E3 from the host: not this note
    let held = render(&mut e, 0.5);
    assert!(rms(&held[ms(400.0)..]) > 1e-3, "the audition stopped");
    let want = 440.0 * 2f64.powf((52.0 - 69.0) / 12.0);
    let f = pitch(&held, ms(100.0), ms(300.0), want);
    assert!(cents(f, want).abs() < 5.0, "{f} Hz");
    e.audition(4, None, 0.0);
    let after = render(&mut e, 0.5);
    assert!(rms(&after[ms(300.0)..]) < rms(&held[ms(400.0)..]) * 0.05, "the release did not mute");
}
