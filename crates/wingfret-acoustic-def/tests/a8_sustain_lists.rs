//! The A8 event lists in `fixtures/acoustic/a8`, checked against the contract they are
//! written for. Each list exists twice, generated together by `make_sustain_fixtures.py`:
//! JSON lines for tools, and the same events as constants for tests.

use wingfret_acoustic_def::{
    AcousticEvent, Control, EventClass, Gesture, Note, NoteTarget, Stroke, Timed,
};

include!("../../../fixtures/acoustic/a8/steel6-sustain.events.rs");
include!("../../../fixtures/acoustic/a8/steel12-sustain.events.rs");
include!("../../../fixtures/acoustic/a8/steel6-single-strum.events.rs");
include!("../../../fixtures/acoustic/a8/steel12-single-strum.events.rs");
include!("../../../fixtures/acoustic/a8/steel6-emajor-07.events.rs");

const STEEL6_SUSTAIN_JSONL: &str =
    include_str!("../../../fixtures/acoustic/a8/steel6-sustain.events.jsonl");
const STEEL12_SUSTAIN_JSONL: &str =
    include_str!("../../../fixtures/acoustic/a8/steel12-sustain.events.jsonl");
const STEEL6_SINGLE_JSONL: &str =
    include_str!("../../../fixtures/acoustic/a8/steel6-single-strum.events.jsonl");
const STEEL12_SINGLE_JSONL: &str =
    include_str!("../../../fixtures/acoustic/a8/steel12-single-strum.events.jsonl");
const STEEL6_EMAJOR_JSONL: &str =
    include_str!("../../../fixtures/acoustic/a8/steel6-emajor-07.events.jsonl");

/// Checks every event with the contract and returns the counts of attack, controller and
/// release events.
fn tally(list: &[Timed<AcousticEvent>]) -> [usize; 3] {
    let mut n = [0; 3];
    for e in list {
        assert!(e.event.is_valid(6), "{:?}", e);
        let i = match e.event.class() {
            EventClass::Attack => 0,
            EventClass::Controller => 1,
            EventClass::Release => 2,
        };
        n[i] += 1;
    }
    n
}

fn strokes(list: &[Timed<AcousticEvent>]) -> Vec<u32> {
    list.iter()
        .filter(|e| matches!(e.event, AcousticEvent::Strum { .. }))
        .map(|e| e.offset_samples)
        .collect()
}

fn first_stroke(list: &[Timed<AcousticEvent>]) -> usize {
    list.iter().position(|e| matches!(e.event, AcousticEvent::Strum { .. })).unwrap()
}

/// The JSON lines and the constants come from one generator: one header line, then one line
/// per event.
fn jsonl_matches(name: &str, text: &str, list: &[Timed<AcousticEvent>]) {
    assert_eq!(text.lines().count(), list.len() + 1, "{name}");
    assert!(text.lines().next().unwrap().contains(&format!("\"fixture\": \"{name}\"")));
}

#[test]
fn sustain_lists_are_valid_spaced_and_start_with_their_keys() {
    for (name, list) in [("steel6-sustain", &STEEL6_SUSTAIN), ("steel12-sustain", &STEEL12_SUSTAIN)]
    {
        // Six note-ons and 240 strokes are attacks; the pedal-down is the one controller;
        // six note-offs and the pedal-up are releases.
        assert_eq!(tally(list), [246, 1, 7], "{name}");
        let s = strokes(list);
        assert_eq!(s.len(), 240, "{name}");
        assert_eq!(s[0], 0, "{name}");
        assert_eq!(s[239], 2_868_000, "{name}");
        assert!(s.windows(2).all(|w| w[1] - w[0] == 12_000), "{name}");
        assert_eq!(list.len(), 254, "{name}");
        // Keys and pedal go down before the first stroke on the same sample.
        let first = first_stroke(list);
        assert!(
            list[..first].iter().all(|e| matches!(
                e.event,
                AcousticEvent::NoteOn { .. } | AcousticEvent::Cc { cc: 64, value: 127, .. }
            )),
            "{name}"
        );
        // Releases sit on the first sample after the measurement window.
        assert!(list[first + 240..].iter().all(|e| e.offset_samples == 2_880_000), "{name}");
        jsonl_matches(
            name,
            if name == "steel6-sustain" { STEEL6_SUSTAIN_JSONL } else { STEEL12_SUSTAIN_JSONL },
            list,
        );
    }
}

#[test]
fn headroom_lists_are_valid() {
    for (name, list) in [
        ("steel6-single-strum", &STEEL6_SINGLE_STRUM),
        ("steel12-single-strum", &STEEL12_SINGLE_STRUM),
    ] {
        // Six note-ons and one stroke are attacks; the pedal-down is the one controller.
        assert_eq!(tally(list), [7, 1, 0], "{name}");
        assert_eq!(strokes(list), [0], "{name}");
        assert_eq!(list.len(), 8, "{name}");
        jsonl_matches(
            name,
            if name == "steel6-single-strum" { STEEL6_SINGLE_JSONL } else { STEEL12_SINGLE_JSONL },
            list,
        );
    }
}

#[test]
fn fretted_performance_is_valid_and_in_direct_order() {
    let list = &STEEL6_EMAJOR_07;
    // Twelve note-ons are attacks and CC120 is a release-class event.
    assert_eq!(tally(list), [12, 0, 1]);
    assert_eq!(list.len(), 13);
    let note_on = |e: &Timed<AcousticEvent>| matches!(e.event, AcousticEvent::NoteOn { .. });
    let first: Vec<u32> =
        list.iter().filter(|e| note_on(e)).take(6).map(|e| e.offset_samples).collect();
    assert_eq!(first, [0, 960, 1920, 2880, 3840, 4800]);
    assert!(list.iter().all(|e| e.offset_samples <= 144_000));
    jsonl_matches("steel6-emajor-07", STEEL6_EMAJOR_JSONL, list);
}

fn header_of(text: &str) -> &str {
    text.lines().next().unwrap()
}

#[test]
fn headers_carry_every_control_by_its_key() {
    for list in [
        STEEL6_SUSTAIN_JSONL,
        STEEL12_SUSTAIN_JSONL,
        STEEL6_SINGLE_JSONL,
        STEEL12_SINGLE_JSONL,
        STEEL6_EMAJOR_JSONL,
    ] {
        let header = header_of(list);
        let (_, controls) = header.split_once("\"controls_initial\": {").unwrap();
        let (controls, _) = controls.split_once('}').unwrap();
        let fields: Vec<_> = controls.split(", ").collect();
        assert_eq!(fields.len(), Control::ALL.len());
        for control in Control::ALL {
            let key = format!("\"{}\": ", control.spec().key);
            assert!(fields.iter().any(|field| field.starts_with(&key)), "{key} in {header}");
        }
        assert!(header.contains("\"humanisation\": \"off\""));
        assert!(fields.contains(&"\"variation\": 0.0"));
    }
}

#[test]
fn headers_say_what_each_list_does_after_the_window() {
    // A measurement runner reads the tail and the stroke repetition from the header, so each
    // list states its own. Only the sustain lists release at the end of the window and repeat.
    for text in [STEEL6_SUSTAIN_JSONL, STEEL12_SUSTAIN_JSONL] {
        let h = header_of(text);
        assert!(h.contains("\"stroke_every_samples\": 12000"), "{h}");
        assert!(h.contains("\"strokes\": 240"), "{h}");
        assert!(h.contains("releases at duration_samples"), "{h}");
    }
    for text in [STEEL6_SINGLE_JSONL, STEEL12_SINGLE_JSONL] {
        let h = header_of(text);
        assert!(!h.contains("stroke_every_samples"), "{h}");
        assert!(h.contains("\"strokes\": 1,"), "{h}");
        assert!(h.contains("no releases"), "{h}");
    }
    let h = header_of(STEEL6_EMAJOR_JSONL);
    assert!(!h.contains("stroke_every_samples"), "{h}");
    assert!(h.contains("\"at_samples\": 72000"), "{h}");
    assert!(h.contains("CC120 at 144000"), "{h}");
    assert!(h.contains("no releases"), "{h}");
}
