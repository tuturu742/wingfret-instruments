//! The display snapshot: what an editor reads to draw the instrument.

use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, Control, Controls, CourseIndex, Gesture, Main, Note, NoteTarget,
    OutputBuses, RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_models::{UkeScale, UkeTuning, steel6, steel12, uke4};
use wingfret_acoustic_perform::display::{CourseStatus, Snapshot};
use wingfret_acoustic_perform::engine::Engine;
use wingfret_acoustic_perform::fake::{FakeBank, FakeTransducers};

type Fake = Engine<FakeBank, FakeTransducers>;

fn engine(def: &AcousticDef, set: &[(Control, f32)]) -> Fake {
    let mut controls = Controls::default();
    for &(control, value) in set {
        controls.set(control, value);
    }
    Engine::prepare(def, 48_000.0, 64, controls, 67).unwrap()
}

/// Renders up to `until` in blocks of 64, giving each event at its sample.
fn run(e: &mut Fake, events: &[(u64, AcousticEvent)], until: u64) {
    let mut buffer = [0.0f32; 64];
    while e.clock() < until {
        let start = e.clock();
        let frames = (until - start).min(64);
        let timed: Vec<_> = events
            .iter()
            .filter(|(t, _)| (start..start + frames).contains(t))
            .map(|&(t, event)| Timed { offset_samples: (t - start) as u32, event })
            .collect();
        let out = OutputBuses {
            main: Main::Mono(&mut buffer[..frames as usize]),
            mic: None,
            piezo: None,
        };
        e.render(Transport::default(), &[], &timed, out).unwrap();
    }
}

fn on(key: u8, course: u8, gesture: Gesture) -> AcousticEvent {
    AcousticEvent::NoteOn {
        note: Note { channel: 0, key, note_id: None },
        velocity: 0.8,
        course: Some(CourseIndex(course)),
        stroke: Stroke::Up,
        gesture,
    }
}

fn off(key: u8) -> AcousticEvent {
    AcousticEvent::NoteOff { target: NoteTarget::Oldest { channel: 0, key }, velocity: 0.0 }
}

#[test]
fn a_fresh_engine_shows_its_courses_idle_at_their_open_pitches() {
    let snapshot = engine(&steel12(), &[]).snapshot();
    assert_eq!((snapshot.clock, snapshot.course_count, snapshot.held_notes), (0, 6, 0));
    assert_eq!((snapshot.last_knock_at, snapshot.last_strum), (None, None));
    // Open pitch with the definition's own detune, whatever the model sets it to.
    let def = steel12();
    for (c, course) in snapshot.courses.iter().enumerate() {
        assert_eq!((course.status, course.member_count), (CourseStatus::Idle, 2));
        assert_eq!(course.pending_partner, None);
        for slot in 0..2 {
            let member = course.members[slot];
            assert_eq!(usize::from(member.member), 2 * c + slot);
            let string = &def.members[2 * c + slot];
            let open = f32::from(string.open_midi) + (string.detune_cents / 100.0) as f32;
            assert_eq!((member.struck_at, member.sounding_midi), (None, open));
        }
    }
    let uke = engine(&uke4(UkeScale::Tenor, UkeTuning::HighG), &[]).snapshot();
    assert_eq!(uke.course_count, 4);
    assert!(uke.courses[..4].iter().all(|c| c.member_count == 1));
    assert_eq!(uke.courses[4], Default::default(), "courses the model lacks stay blank");
}

#[test]
fn a_struck_pair_shows_its_fret_pitches_and_the_partner_still_to_come() {
    let mut e = engine(&steel12(), &[]);
    // Fret 3 on the lowest course: the octave string first on an upstroke or the low one,
    // whichever the pair rule says; the display only has to agree with the bank calls.
    run(&mut e, &[(10, on(43, 0, Gesture::Finger))], 40);
    let course = e.snapshot().courses[0];
    assert_eq!(course.status, CourseStatus::Held);
    assert_eq!((course.key, course.stop_frets, course.partial), (43, 3, 0));
    assert_eq!(
        (course.gesture, course.stroke, course.struck_at),
        (Gesture::Finger, Stroke::Up, 10)
    );
    assert_eq!(course.velocity, 0.8);
    // The default pair spacing is 2 ms, 96 samples: one string has sounded, one is due.
    let (member, due) = course.pending_partner.expect("a partner is waiting");
    assert_eq!(due, 106);
    let waiting = course.members.iter().find(|m| m.member == member).unwrap();
    let sounded = course.members.iter().find(|m| m.member != member).unwrap();
    assert_eq!((sounded.struck_at, waiting.struck_at), (Some(10), None));
    // Codex: the string still to come shows what it sounds now, its open pitch.
    let open = if waiting.member == course.members[0].member { 52.0 } else { 40.0 };
    assert_eq!(waiting.sounding_midi, open);
    assert_eq!(sounded.sounding_midi, 95.0 - open, "the other string, three frets up");
    assert_eq!(e.snapshot().held_notes, 1);

    run(&mut e, &[], 200);
    let course = e.snapshot().courses[0];
    assert_eq!(course.pending_partner, None);
    let mut times: Vec<_> = course.members.iter().map(|m| m.struck_at).collect();
    times.sort();
    assert_eq!(times, [Some(10), Some(106)]);
    assert_eq!([course.members[0].sounding_midi, course.members[1].sounding_midi], [55.0, 43.0]);
    // The display agrees with what the bank was told.
    assert_eq!(
        e.bank()
            .log
            .iter()
            .filter(|(t, c)| *t == 106
                && matches!(c, wingfret_acoustic_perform::fake::BankCall::Excite { .. }))
            .count(),
        1
    );
}

#[test]
fn bend_tuning_detune_and_a_harmonic_show_in_the_sounding_pitch() {
    let mut e = engine(&steel12(), &[(Control::PairDetuneCents, 5.0)]);
    let note = Note { channel: 0, key: 43, note_id: None };
    run(
        &mut e,
        &[
            (0, on(43, 0, Gesture::Pick)),
            (200, AcousticEvent::Bend { channel: 0, amount: 0.5 }),
            (300, AcousticEvent::NoteTuning { target: note.into(), semitones: 0.25 }),
        ],
        400,
    );
    let members = e.snapshot().courses[0].members;
    // Bend range 2 semitones: half of it is 1. First string 55 + 1 + 0.25, the second 5 cents on.
    assert!((members[0].sounding_midi - 56.25).abs() < 1e-4, "{}", members[0].sounding_midi);
    assert!((members[1].sounding_midi - 44.30).abs() < 1e-4, "{}", members[1].sounding_midi);

    // The twelfth-fret harmonic of the open sixth string of a six-string: an octave up.
    let mut e = engine(&steel6(), &[]);
    run(&mut e, &[(0, on(52, 0, Gesture::Harmonic))], 64);
    let course = e.snapshot().courses[0];
    assert_eq!((course.partial, course.stop_frets), (2, 0));
    assert!((course.members[0].sounding_midi - 52.0).abs() < 1e-4);
}

#[test]
fn held_ringing_and_damped_are_told_apart() {
    // Release left to ring.
    let mut e = engine(&steel6(), &[(Control::ReleaseMute, 0.0)]);
    run(&mut e, &[(0, on(40, 0, Gesture::Pick)), (100, off(40))], 200);
    assert_eq!(e.snapshot().courses[0].status, CourseStatus::Ringing);
    assert_eq!(e.snapshot().held_notes, 0);
    // A choke of the ringing string damps it.
    let choke = AcousticEvent::Choke { target: NoteTarget::Oldest { channel: 0, key: 40 } };
    run(&mut e, &[(200, choke)], 300);
    assert_eq!(e.snapshot().courses[0].status, CourseStatus::Damped);
    // The other courses were never touched.
    assert!(e.snapshot().courses[1..6].iter().all(|c| c.status == CourseStatus::Idle));

    // A panic leaves nothing held.
    let mut e = engine(&steel6(), &[]);
    run(&mut e, &[(0, on(40, 0, Gesture::Pick)), (0, on(45, 1, Gesture::Pick))], 64);
    assert_eq!(e.snapshot().held_notes, 2);
    run(&mut e, &[(64, AcousticEvent::Panic)], 128);
    let snapshot = e.snapshot();
    assert_eq!(snapshot.held_notes, 0);
    assert!(snapshot.courses[..2].iter().all(|c| c.status == CourseStatus::Damped));
}

#[test]
fn knocks_strokes_and_what_could_not_be_played_are_shown() {
    let mut e = engine(&steel6(), &[(Control::StrumMode, 1.0)]);
    let mut events: Vec<_> =
        [40u8, 47, 52, 56, 59, 64].iter().map(|&k| (0, on(k, 0, Gesture::Pick))).collect();
    for event in &mut events {
        if let AcousticEvent::NoteOn { course, .. } = &mut event.1 {
            *course = None;
        }
    }
    events.push((100, AcousticEvent::Strum { stroke: Stroke::Up }));
    events.push((150, AcousticEvent::BodyKnock { strength: 0.5, brightness: 0.5 }));
    run(&mut e, &events, 4800);
    let snapshot = e.snapshot();
    assert_eq!(snapshot.last_strum, Some((100, Stroke::Up)));
    assert_eq!(snapshot.last_knock_at, Some(150));
    assert_eq!(snapshot.counters, e.counters());
    assert_eq!(snapshot.diagnostics, e.diagnostics());
    assert_eq!(snapshot.pairs, e.pairs().counters());
    assert_eq!(snapshot.clock, 4800);
    // Every course of the chord was swept.
    assert!(snapshot.courses.iter().all(|c| c.members[0].struck_at.is_some()));

    // In direct play a key no course can reach is counted as unplaced, and a note on a course
    // that is still draining a stolen one is refused; both show.
    let mut e = engine(&steel6(), &[]);
    let unreachable = AcousticEvent::NoteOn {
        note: Note { channel: 0, key: 127, note_id: None },
        velocity: 0.8,
        course: None,
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    };
    run(&mut e, &[(0, unreachable)], 64);
    let snapshot = e.snapshot();
    assert_eq!(snapshot.counters.unplaced, 1);
    assert_eq!((snapshot.held_notes, snapshot.diagnostics.refused), (0, 0));
    assert!(snapshot.courses.iter().all(|c| c.status == CourseStatus::Idle));
}

#[test]
fn taking_a_snapshot_changes_nothing_and_a_reset_clears_it() {
    let events = [
        (0, on(43, 0, Gesture::Pick)),
        (50, AcousticEvent::BodyKnock { strength: 0.5, brightness: 0.5 }),
        (300, off(43)),
    ];
    let render = |watch: bool| {
        let mut e = engine(&steel12(), &[]);
        let mut seen: Vec<Snapshot> = Vec::new();
        for until in (64..=960).step_by(64) {
            run(&mut e, &events, until);
            if watch {
                seen.push(e.snapshot());
                assert_eq!(e.snapshot(), *seen.last().unwrap(), "the same until more is rendered");
            }
        }
        (e.bank().log.clone(), e.counters(), e.snapshot())
    };
    assert!(render(true) == render(false));

    let mut e = engine(&steel12(), &[]);
    let fresh = e.snapshot();
    run(&mut e, &events, 960);
    assert_ne!(e.snapshot(), fresh);
    e.reset();
    assert_eq!(e.snapshot(), fresh);
}

/// Small enough to copy across threads every block.
#[test]
fn the_snapshot_is_a_small_fixed_value() {
    fn is_copy<T: Copy + Send + 'static>() {}
    is_copy::<Snapshot>();
    let size = std::mem::size_of::<Snapshot>();
    println!("Snapshot is {size} bytes");
    assert!(size <= 1024, "{size} bytes");
}

/// Codex: the course's first fret is subtracted once, as the solver and the bank do.
#[test]
fn codex_a_course_that_starts_at_a_fret_shows_its_open_pitch_there() {
    let mut def = steel6();
    def.courses[0].first_fret = 5;
    let mut e = engine(&def, &[]);
    run(&mut e, &[(0, on(40, 0, Gesture::Pick))], 10);
    let course = e.snapshot().courses[0];
    assert_eq!(course.stop_frets, 5);
    assert_eq!(course.members[0].sounding_midi, 40.0);
    let mut e = engine(&def, &[]);
    run(&mut e, &[(0, on(43, 0, Gesture::Pick))], 10);
    assert_eq!(e.snapshot().courses[0].members[0].sounding_midi, 43.0);
}

/// Codex: a string keeps what it last sounded until its own strike, through a retake of the
/// course and when a release cancels the partner.
#[test]
fn codex_a_pending_string_keeps_its_earlier_pitch_until_its_own_strike() {
    let mut e = engine(&steel12(), &[]);
    run(&mut e, &[(0, on(43, 0, Gesture::Pick))], 10);
    let course = e.snapshot().courses[0];
    let waiting = course.members.iter().find(|m| m.struck_at.is_none()).unwrap();
    assert_eq!(
        waiting.sounding_midi,
        f32::from(steel12().members[usize::from(waiting.member)].open_midi)
    );

    // Both strings at fret 3, then a retake at fret 5: at once one string moves, the other
    // stays at fret 3 until it is struck 96 samples later.
    let mut e = engine(&steel12(), &[]);
    run(&mut e, &[(0, on(43, 0, Gesture::Pick)), (1000, on(45, 0, Gesture::Pick))], 1010);
    let course = e.snapshot().courses[0];
    let (member, due) = course.pending_partner.unwrap();
    assert_eq!(due, 1096);
    let waiting = course.members.iter().find(|m| m.member == member).unwrap();
    let sounded = course.members.iter().find(|m| m.member != member).unwrap();
    assert!(waiting.struck_at < Some(1000) && sounded.struck_at == Some(1000));
    let open = |m: u8| f32::from(steel12().members[usize::from(m)].open_midi);
    assert_eq!(waiting.sounding_midi, open(waiting.member) + 3.0);
    assert_eq!(sounded.sounding_midi, open(sounded.member) + 5.0);
    run(&mut e, &[], 1100);
    let course = e.snapshot().courses[0];
    assert!(course.members.iter().all(|m| m.sounding_midi == open(m.member) + 5.0));

    // The second note is released before its partner sounds, with full damping: the partner
    // is cancelled and still shows fret 3, its last strike.
    let mut e = engine(&steel12(), &[(Control::ReleaseMute, 1.0)]);
    run(
        &mut e,
        &[
            (0, on(43, 0, Gesture::Pick)),
            (500, off(43)),
            (1000, on(45, 0, Gesture::Pick)),
            (1020, off(45)),
        ],
        1200,
    );
    let course = e.snapshot().courses[0];
    assert_eq!(course.pending_partner, None);
    let mut pitches: Vec<f32> =
        course.members.iter().map(|m| m.sounding_midi - open(m.member)).collect();
    pitches.sort_by(f32::total_cmp);
    assert_eq!(pitches, [3.0, 5.0]);
}

/// Codex: the definition's own detune shows in the open and in the struck pitch, and the pair
/// detune control is added once, to the second string only.
#[test]
fn codex_the_definitions_detune_shows_and_the_pair_detune_is_added_once() {
    let mut def = steel12();
    let (first, second) = (def.courses[4].members[0], def.courses[4].members[1]);
    def.members[usize::from(first)].detune_cents = -1.0;
    def.members[usize::from(second)].detune_cents = 1.0;
    let near = |got: f32, want: f32| assert!((got - want).abs() < 1e-4, "{got} for {want}");
    let fresh = engine(&def, &[]).snapshot().courses[4];
    near(fresh.members[0].sounding_midi, 58.99);
    near(fresh.members[1].sounding_midi, 59.01);
    let mut e = engine(&def, &[(Control::PairDetuneCents, 4.0)]);
    run(&mut e, &[(0, on(61, 4, Gesture::Pick))], 200);
    let course = e.snapshot().courses[4];
    near(course.members[0].sounding_midi, 60.99);
    near(course.members[1].sounding_midi, 61.05);
}
