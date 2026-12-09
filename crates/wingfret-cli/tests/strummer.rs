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
    // Stroke keys follow the eight articulation keyswitches: 32 down, 33 up, 34 chuck, 35 mute.
    e.queue(0, on(34, 0.9));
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
