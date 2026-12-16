//! M4 checks: strums across block boundaries, pattern sync through tempo changes and loops,
//! guitar voicings, chucks, lookahead.

use wingfret_perform::strum::{StrumDirection, StrumMode, VoicingMode};
use wingfret_perform::{Engine, EngineSettings, InputEvent};

const FS: f32 = 48_000.0;

fn wren() -> wingfret_instrument::InstrumentDef {
    wingfret_instrument::parse(include_str!("../../../instruments/wren.toml")).unwrap().def
}

fn on(key: u8, velocity: f32) -> InputEvent {
    InputEvent::NoteOn { channel: 0, key, velocity, voice_id: None }
}

fn engine(set: impl FnOnce(&mut EngineSettings)) -> Engine {
    let mut e = Engine::new(wren(), FS);
    let mut s = EngineSettings { noise: 0.0, ..Default::default() };
    s.performer.strum.mode = StrumMode::Strum;
    s.performer.strum.direction = StrumDirection::Down;
    set(&mut s);
    e.set_settings(&s);
    e
}

fn render_in_blocks(e: &mut Engine, total: usize, block: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; total];
    for chunk in out.chunks_mut(block) {
        e.render(chunk);
    }
    out
}

const C_MAJOR: [u8; 5] = [48, 52, 55, 60, 64];

#[test]
fn strums_cross_block_boundaries() {
    let run = |block: usize| {
        let mut e = engine(|s| s.performer.strum.time_ms = 30.0);
        for k in C_MAJOR {
            e.queue(100, on(k, 0.8));
        }
        let x = render_in_blocks(&mut e, 9600, block);
        (x, e.pluck_log().collect::<Vec<_>>())
    };
    let (a, log_a) = run(4096);
    let (b, log_b) = run(37);
    let (c, log_c) = run(64);
    assert_eq!(log_a, log_b);
    assert_eq!(log_a, log_c);
    assert_eq!(a, b, "output depends on the block size");
    assert_eq!(a, c);
    // Down stroke: low strings first, evenly over 30 ms.
    assert_eq!(log_a.len(), 5);
    let step = 30.0 * FS / 1000.0 / 4.0;
    for (k, &(t, s, muted)) in log_a.iter().enumerate() {
        assert!(!muted);
        let want = 100.0 + k as f32 * step;
        assert!((t as f32 - want).abs() <= 1.0, "string {s} at {t}, want {want}");
        if k > 0 {
            assert!(s < log_a[k - 1].1, "not in down-stroke order: {log_a:?}");
        }
    }
}

#[test]
fn up_strokes_reach_only_the_top_strings_and_alternate() {
    let mut e = engine(|s| s.performer.strum.direction = StrumDirection::Alternate);
    for k in C_MAJOR {
        e.queue(0, on(k, 0.8));
    }
    for k in C_MAJOR {
        e.queue(12_000, InputEvent::NoteOff { channel: 0, key: k, voice_id: None });
        e.queue(24_000, on(k, 0.8));
    }
    render_in_blocks(&mut e, 36_000, 256);
    let log: Vec<_> = e.pluck_log().collect();
    let (down, up) = log.split_at(5);
    assert!(down[0].1 > down[4].1);
    assert_eq!(up.len(), 4, "{up:?}");
    assert!(up[0].1 < up[3].1, "up stroke starts at the high string");
}

/// Host blocks with a tempo change and a loop: every pattern step fires once, on its sample.
#[test]
fn pattern_stays_in_sync_through_tempo_changes_and_loops() {
    let mut e = engine(|s| {
        s.performer.strum.mode = StrumMode::Pattern;
        s.performer.strum.pattern = 0; // down eighths
        s.performer.strum.time_ms = 10.0;
    });
    let block = 512usize;
    let mut out = vec![0.0f32; block];
    let mut starts = Vec::new(); // (clock, beat, samples per beat) at each block start
    let mut first = true;
    let mut play = |e: &mut Engine, from: f64, until: f64, bpm: f64| {
        let spb = FS as f64 * 60.0 / bpm;
        let mut beat = from;
        while beat < until - 1e-9 {
            e.set_transport(Some((beat, spb)));
            starts.push((e.clock(), beat, spb));
            if first {
                for k in C_MAJOR {
                    e.queue(0, on(k, 0.8));
                }
                first = false;
            }
            e.render(&mut out);
            beat += block as f64 / spb;
        }
        beat
    };
    let b = play(&mut e, 0.0, 2.0, 120.0);
    play(&mut e, b, 4.0, 90.0);
    play(&mut e, 1.0, 2.5, 90.0); // loop back to beat 1
    // Stroke starts: the first pluck of each stroke is the lowest chord string (index 4).
    let strokes: Vec<u64> = e.pluck_log().filter(|p| p.1 == 4).map(|p| p.0).collect();
    // Expected: every half-beat step inside each block the host played, once, at its sample.
    let mut expect = Vec::new();
    for &(clock, b0, spb) in &starts {
        let b1 = b0 + block as f64 / spb;
        let mut k = (b0 / 0.5).ceil() as i64;
        while (k as f64) * 0.5 < b1 - 1e-12 {
            expect.push((clock as f64 + (k as f64 * 0.5 - b0) * spb).round() as u64);
            k += 1;
        }
    }
    assert_eq!(strokes.len(), expect.len(), "strokes {strokes:?} expected {expect:?}");
    for (s, x) in strokes.iter().zip(&expect) {
        assert!(s.abs_diff(*x) <= 1, "stroke at {s}, step at {x}");
    }
}

#[test]
fn guitar_voicing_plays_a_real_chord_shape_with_muted_strings() {
    let mut e = engine(|s| s.performer.strum.voicing = VoicingMode::Guitar);
    // C major held as three notes anywhere: strummed as x32010.
    for k in [60u8, 64, 67] {
        e.queue(0, on(k, 0.8));
    }
    render_in_blocks(&mut e, 4800, 256);
    let v = e.view();
    let frets: Vec<Option<f32>> = (0..6).rev().map(|s| v.frets[s]).collect();
    assert_eq!(frets, vec![None, Some(3.0), Some(2.0), Some(0.0), Some(1.0), Some(0.0)]);
    // The low E was struck muted (one string below the bass).
    let log: Vec<_> = e.pluck_log().collect();
    assert!(log.iter().any(|p| p.1 == 5 && p.2), "{log:?}");
}

#[test]
fn chuck_strikes_muted_strings_and_dies_quickly() {
    let mut e = engine(|_| {});
    // Stroke keys follow the ten articulation keyswitches: 34 down, 35 up, 36 chuck, 37 mute.
    e.queue(0, on(36, 0.9));
    let x = render_in_blocks(&mut e, 9600, 256);
    let log: Vec<_> = e.pluck_log().collect();
    assert_eq!(log.len(), 6);
    assert!(log.iter().all(|p| p.2));
    let peak = |a: &[f32]| a.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let (attack, tail) = (peak(&x[..2400]), peak(&x[7200..]));
    assert!(attack > 1e-3, "chuck is silent");
    assert!(tail < attack * 0.01, "chuck rings: {attack} -> {tail}");
}

#[test]
fn lookahead_centres_strums_and_gathers_late_chord_notes() {
    let mut e = engine(|s| {
        s.lookahead_ms = 30.0;
        s.performer.strum.time_ms = 20.0;
    });
    assert_eq!(e.latency_samples(), 1440);
    // Played as an up-the-neck roll: highest note first, 5 ms apart.
    for (i, k) in C_MAJOR.iter().rev().enumerate() {
        e.queue(i as u32 * 240, on(*k, 0.8));
    }
    render_in_blocks(&mut e, 9600, 128);
    let log: Vec<_> = e.pluck_log().collect();
    assert_eq!(log.len(), 5);
    // One down stroke in string order, starting 10 ms (half the strum) before the latency.
    assert_eq!(log[0].0, 1440 - 480);
    for w in log.windows(2) {
        assert!(w[1].1 < w[0].1, "{log:?}");
    }
}

fn off(key: u8) -> InputEvent {
    InputEvent::NoteOff { channel: 0, key, voice_id: None }
}

const G_MAJOR: [u8; 3] = [55, 59, 62];

/// Strings of the plucks from clock `from` on.
fn strings_from(e: &Engine, from: u64) -> Vec<u8> {
    e.pluck_log().filter(|p| p.0 >= from).map(|p| p.1).collect()
}

/// Strum mode with lookahead: a chord change (old notes off, new on, same sample) strums the
/// new chord alone. Strums start early to be centred on the note; the note-offs must move with
/// them, or the old notes are still held when the new chord is strummed.
#[test]
fn lookahead_chord_changes_strum_only_the_new_chord() {
    let mut e = engine(|s| {
        s.lookahead_ms = 30.0;
        s.performer.strum.time_ms = 20.0;
    });
    for k in C_MAJOR {
        e.queue(0, on(k, 0.8));
    }
    render_in_blocks(&mut e, 24_000, 256);
    let change = e.clock();
    for k in C_MAJOR {
        e.queue(100, off(k));
    }
    for k in G_MAJOR {
        e.queue(100, on(k, 0.8));
    }
    render_in_blocks(&mut e, 24_000, 256);
    let after = strings_from(&e, change);
    assert_eq!(after.len(), G_MAJOR.len(), "strummed {after:?}");
}

/// Pattern mode, host playing in 512-sample blocks: a chord pressed in the middle of a block,
/// on a step, is strummed on that step (not from the next block on), and a chord change
/// strums the new chord on its own step, with and without lookahead.
#[test]
fn pattern_strums_chords_on_the_step_they_are_pressed() {
    for lookahead_ms in [0.0, 30.0] {
        let mut e = engine(|s| {
            s.performer.strum.mode = StrumMode::Pattern;
            s.performer.strum.pattern = 0; // down eighths
            s.performer.strum.time_ms = 10.0;
            s.lookahead_ms = lookahead_ms;
        });
        let spb = FS as f64 * 60.0 / 120.0; // 24000 samples per beat
        let block = 512usize;
        let mut out = vec![0.0f32; block];
        let step_at = |beat: f64| (beat * spb).round() as u64;
        // Beat 1 (sample 24000) is inside the block that starts at 23552.
        let (press, change) = (1.0, 3.0);
        let mut beat = 0.0;
        while beat < 5.0 {
            let start = e.clock();
            e.set_transport(Some((beat, spb)));
            for (b, keys_off, keys_on) in
                [(press, &[][..], &C_MAJOR[..]), (change, &C_MAJOR[..], &G_MAJOR[..])]
            {
                let t = step_at(b);
                if t >= start && t < start + block as u64 {
                    for &k in keys_off {
                        e.queue((t - start) as u32, off(k));
                    }
                    for &k in keys_on {
                        e.queue((t - start) as u32, on(k, 0.8));
                    }
                }
            }
            e.render(&mut out);
            beat += block as f64 / spb;
        }
        let late = e.latency_samples() as u64;
        let early = (10.0 * 0.5 * 0.001 * FS) as u64;
        let delay = if late > 0 { late - early } else { 0 };
        let log: Vec<_> = e.pluck_log().collect();
        // The first stroke starts on beat 1 (plus the engine's delay).
        let first = log.first().expect("no strokes").0;
        let want = step_at(press) + delay;
        assert!(
            first.abs_diff(want) <= 1,
            "lookahead {lookahead_ms}: first stroke {first}, step {want}"
        );
        // From the change on, only the G chord's strings are struck, from its first stroke.
        let at_change = step_at(change) + delay;
        let g: Vec<_> = log.iter().filter(|p| p.0 >= at_change - 1).collect();
        assert!(!g.is_empty());
        assert!(g[0].0.abs_diff(at_change) <= 1, "lookahead {lookahead_ms}: {:?}", &g[..3]);
        let per_stroke = g.iter().filter(|p| p.0 < at_change + 6_000).count();
        assert_eq!(per_stroke, G_MAJOR.len(), "lookahead {lookahead_ms}: {g:?}");
    }
}

/// With the humaniser and lookahead, a note can be moved earlier or later; its note-off moves
/// with it, so a short note never ends before it starts (and never hangs).
#[test]
fn humanised_short_notes_end() {
    let mut e = engine(|s| {
        s.performer.strum.mode = StrumMode::Off;
        s.lookahead_ms = 30.0;
        s.humanize = 1.0;
    });
    let gap = 6_000u32;
    for i in 0..24u32 {
        let key = 60 + (i % 5) as u8;
        e.queue(i * gap, on(key, 0.8));
        e.queue(i * gap + 96, off(key));
    }
    let x = render_in_blocks(&mut e, 24 * gap as usize + 96_000, 256);
    let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
    let playing = rms(&x[..24 * gap as usize]);
    let tail = rms(&x[x.len() - 24_000..]);
    let db = 20.0 * (tail / playing).log10();
    assert!(db < -60.0, "notes still sound 1.5 s after the last note-off ({db:.1} dB)");
}

/// A chord pressed key by key inside the strum window: each key reshapes the chord and the
/// stroke takes the new shape, re-plucking strings whose fret changed. A string is played once
/// per instant (the last shape wins): both plucks used to sound, the first from a loop of the
/// wrong length (a strummed bass chord came out 4 dB louder, with a click in the attack).
#[test]
fn a_chord_forming_in_the_strum_window_plucks_each_string_once() {
    let vesper =
        wingfret_instrument::parse(include_str!("../../../instruments/vesper.toml")).unwrap().def;
    for inst in [wren(), vesper] {
        let mut e = Engine::new(inst.clone(), FS);
        let mut s = EngineSettings { noise: 0.0, ..Default::default() };
        s.performer.keyswitch_base = 0;
        s.performer.strum.mode = StrumMode::Strum;
        s.performer.strum.voicing = VoicingMode::Guitar;
        e.set_settings(&s);
        for k in [48u8, 52, 55] {
            e.handle(on(k, 0.8));
        }
        let mut x = vec![0.0f32; 9600];
        e.render(&mut x);
        let log: Vec<_> = e.pluck_log().collect();
        eprintln!("{}: {log:?}", inst.name);
        for (i, a) in log.iter().enumerate() {
            for b in &log[i + 1..] {
                assert!(
                    !(a.0 == b.0 && a.1 == b.1),
                    "{}: string {} plucked twice at {}: {log:?}",
                    inst.name,
                    a.1,
                    a.0
                );
            }
        }
    }
}

/// Supply only events whose timestamps are inside this host buffer.
#[test]
fn lookahead_uses_the_same_chord_at_every_host_buffer_size() {
    let run = |block: usize, humanize: f32| {
        let mut e = engine(|s| {
            s.lookahead_ms = 30.0;
            s.humanize = humanize;
        });
        let mut audio = vec![0.0; 48_000];
        for chunk in audio.chunks_mut(block) {
            let start = e.clock() as usize;
            for (i, &key) in C_MAJOR.iter().rev().enumerate() {
                let t = i * 240;
                if (start..start + chunk.len()).contains(&t) {
                    assert!(e.queue((t - start) as u32, on(key, 0.8)));
                }
            }
            e.render(chunk);
        }
        (e.pluck_log().collect::<Vec<_>>(), audio)
    };
    for amount in [0.0, 1.0] {
        let (expected, reference) = run(64, amount);
        assert_eq!(expected.len(), C_MAJOR.len());
        for block in [37, 256, 1024, 4096] {
            let (plucks, audio) = run(block, amount);
            assert_eq!(plucks, expected, "buffer {block}, humanize {amount}");
            let peak_error =
                audio.iter().zip(&reference).map(|(a, b)| (a - b).abs()).fold(0.0_f32, f32::max);
            assert!(
                peak_error < 1e-7,
                "buffer {block}, humanize {amount}, peak error {peak_error}"
            );
        }
    }
}

#[test]
fn starting_strummer_releases_the_previous_keyboard_note() {
    let mut e = engine(|s| s.performer.strum.mode = StrumMode::Off);
    e.handle(on(52, 0.8));
    e.render(&mut [0.0; 500]);
    assert!(e.view().held.contains(&true));
    let mut settings = *e.settings();
    settings.performer.strum.mode = StrumMode::Strum;
    e.set_settings(&settings);
    e.handle(off(52));
    assert!(!e.view().held.contains(&true));
}
