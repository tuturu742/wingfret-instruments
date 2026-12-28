//! The reader and the dump, on small performances written inline.

use wingfret_acoustic_cli::{read_fixture, run};

const HEADER_12: &str = r#"{"model": "steel12", "courses_open_midi": [[52, 40], [57, 45], [62, 50], [67, 55], [59, 59], [64, 64]], "primary_member": [1, 1, 1, 1, 0, 0], "block_frames": 128, "duration_samples": 4800"#;

fn excites(lines: &[String]) -> Vec<(u64, u64, f64)> {
    lines
        .iter()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .filter(|v| v["call"] == "excite")
        .map(|v| {
            (
                v["t"].as_u64().unwrap(),
                v["member"].as_u64().unwrap(),
                v["stop_frets"].as_f64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn a_direct_chord_in_both_event_dialects_gives_the_same_dump() {
    // MIDI-byte velocity and `type`, as in the A4 fixtures; 0 to 1 and `event`, as in A8's.
    let a4: String = [64, 59, 56, 52, 47, 40]
        .iter()
        .map(|k| format!("\n{{\"t\": 0, \"type\": \"note_on\", \"channel\": 0, \"key\": {k}, \"velocity\": 127, \"stroke\": \"down\"}}"))
        .collect();
    let a8: String = [40, 47, 52, 56, 59, 64]
        .iter()
        .map(|k| format!("\n{{\"t\": 0, \"event\": \"note_on\", \"channel\": 0, \"key\": {k}, \"note_id\": null, \"velocity\": 1.0, \"course\": null, \"stroke\": \"down\", \"gesture\": \"pick\"}}"))
        .collect();
    let one = run(&read_fixture(&format!("{HEADER_12}}}{a4}")).unwrap(), None).unwrap();
    let two = run(&read_fixture(&format!("{HEADER_12}}}{a8}")).unwrap(), None).unwrap();
    assert_eq!(one, two);
    let frets = [0.0, 2.0, 2.0, 1.0, 0.0, 0.0];
    let mut want = Vec::new();
    for c in 0..6u64 {
        want.push((0, 2 * c, frets[c as usize]));
    }
    for c in 0..6u64 {
        want.push((96, 2 * c + 1, frets[c as usize]));
    }
    assert_eq!(excites(&one.lines), want);
    assert_eq!(one.held_at_end, 6);
}

#[test]
fn a_triggered_performance_is_the_same_for_every_block_size() {
    let mut text =
        format!("{HEADER_12}, \"controls_initial\": {{\"strum_mode\": 1.0, \"strum_ms\": 24.0}}}}");
    text.push_str("\n{\"t\": 0, \"event\": \"cc\", \"channel\": 0, \"cc\": 64, \"value\": 127}");
    for k in [40, 47, 52, 56, 59, 64] {
        text.push_str(&format!("\n{{\"t\": 0, \"event\": \"note_on\", \"channel\": 0, \"key\": {k}, \"velocity\": 1.0}}"));
    }
    text.push_str("\n{\"t\": 0, \"event\": \"strum\", \"stroke\": \"down\"}");
    text.push_str("\n{\"t\": 2400, \"event\": \"strum\", \"stroke\": \"up\"}");
    for k in [40, 47, 52, 56, 59, 64] {
        text.push_str(&format!(
            "\n{{\"t\": 4800, \"event\": \"note_off\", \"channel\": 0, \"key\": {k}}}"
        ));
    }
    let fixture = read_fixture(&text).unwrap();
    let reference = run(&fixture, None).unwrap();
    assert_eq!(excites(&reference.lines).len(), 24);
    assert_eq!(excites(&reference.lines)[..3], [(0, 0, 0.0), (96, 1, 0.0), (230, 2, 2.0)]);
    assert_eq!(reference.held_at_end, 0, "the releases on the last sample are taken");
    for block in [1, 64, 500] {
        assert_eq!(run(&fixture, Some(block)).unwrap(), reference, "block {block}");
    }
}

#[test]
fn bad_input_is_refused_with_its_line_number() {
    let bad = |tail: &str| read_fixture(&format!("{HEADER_12}}}\n{tail}")).unwrap_err();
    assert!(
        bad(r#"{"t": 0, "event": "note_on", "channel": 0, "key": 200, "velocity": 1.0}"#)
            .starts_with("line 2")
    );
    assert!(bad(r#"{"t": 0, "event": "wobble"}"#).contains("unknown event"));
    assert!(
        bad("{\"t\": 5, \"event\": \"panic\"}\n{\"t\": 4, \"event\": \"panic\"}")
            .starts_with("line 3")
    );
    assert!(read_fixture(r#"{"courses_open_midi": [[40]], "primary_member": [1]}"#).is_err());
    assert!(
        read_fixture(&format!("{HEADER_12}, \"controls_initial\": {{\"nope\": 1}}}}"))
            .unwrap_err()
            .contains("unknown control")
    );
}

/// Codex's reproducer at b8a92a0: a stroke still running when the performance ends. The run
/// stops one sample after the stated duration for every block size.
#[test]
fn codex_an_unfinished_stroke_ends_at_the_same_sample_for_every_block_size() {
    let header = HEADER_12.replace("\"duration_samples\": 4800", "\"duration_samples\": 64");
    let mut text = format!("{header}, \"controls_initial\": {{\"strum_mode\": 1.0}}}}");
    for k in [40, 47, 52, 56, 59, 64] {
        text.push_str(&format!("\n{{\"t\": 0, \"event\": \"note_on\", \"channel\": 0, \"key\": {k}, \"velocity\": 1.0}}"));
    }
    text.push_str("\n{\"t\": 0, \"event\": \"strum\", \"stroke\": \"down\"}");
    let fixture = read_fixture(&text).unwrap();
    assert_eq!(fixture.duration_samples, 64);
    let reference = run(&fixture, Some(1)).unwrap();
    assert_eq!(excites(&reference.lines), [(0, 0, 0.0)], "only what falls inside 65 samples");
    for block in [128, 512] {
        assert_eq!(run(&fixture, Some(block)).unwrap(), reference, "block {block}");
    }
    assert!(run(&fixture, Some(0)).is_err());
    assert!(run(&fixture, Some(8193)).is_err());
}

/// A dump the bounded log cannot hold is an error, never a short success.
#[test]
fn a_performance_too_long_for_the_log_is_refused() {
    let mut text = format!("{HEADER_12}}}");
    for i in 0..3000u64 {
        let t = i * 200;
        text.push_str(&format!("\n{{\"t\": {t}, \"event\": \"note_on\", \"channel\": 0, \"key\": 64, \"velocity\": 1.0}}"));
        text.push_str(&format!(
            "\n{{\"t\": {t}, \"event\": \"note_off\", \"channel\": 0, \"key\": 64}}"
        ));
    }
    let why = run(&read_fixture(&text).unwrap(), None).unwrap_err();
    assert!(why.contains("cut short"), "{why}");
}

#[test]
fn body_knocks_preserve_sample_time_and_optional_brightness() {
    let events = r#"{"t":0,"type":"body_knock","strength":1}
{"t":128,"event":"body_knock","strength":0.5,"brightness":0}"#;
    let fixture = read_fixture(&format!("{HEADER_12}}}\n{events}")).unwrap();
    let dump = run(&fixture, None).unwrap();
    let knocks: Vec<_> = dump
        .lines
        .iter()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
        .filter(|v| v["call"] == "knock")
        .collect();
    assert_eq!(knocks.len(), 2);
    for (v, (t, strength, brightness)) in knocks.iter().zip([(0, 1.0, 0.48), (128, 0.5, 0.0)]) {
        assert_eq!(v["t"], t);
        assert_eq!(v["strength"].as_f64(), Some(strength));
        assert!((v["brightness"].as_f64().unwrap() - brightness).abs() < 1e-6);
    }
}

#[test]
fn malformed_knock_parameters_report_the_input_line() {
    for fields in [
        r#""brightness":1"#,
        r#""strength":"loud""#,
        r#""strength":-0.1"#,
        r#""strength":1.00000001"#,
        r#""strength":1,"brightness":null"#,
        r#""strength":1,"brightness":2"#,
    ] {
        let text = format!("{HEADER_12}}}\n{{\"event\":\"body_knock\",\"t\":0,{fields}}}");
        assert!(read_fixture(&text).unwrap_err().contains("line 2"), "{fields}");
    }
}
