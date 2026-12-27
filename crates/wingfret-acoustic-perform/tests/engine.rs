//! The engine through the fake bank: what the bank is asked to do, and when.

use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, AcousticExcitationKind, AcousticVoiceBank, Control, ControlChange,
    Controls, CourseDef, CourseIndex, Gesture, Main, MemberDef, Note, NoteTarget, OutputBuses,
    RenderCounters, RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_perform::engine::{
    BRIGHTNESS_ANCHOR_VELOCITY, CONTACT_MS, Engine, HARMONIC_HOLD_MS, HARMONIC_TOUCH,
    PALM_POSITION_M,
};
use wingfret_acoustic_perform::fake::{BankCall, FakeBank, FakeTransducers};
use wingfret_acoustic_perform::variation::{POSITION_M, STIFFNESS, STRENGTH_DB};

type Fake = Engine<FakeBank, FakeTransducers>;
const PAIR: u64 = 96; // pair_ms default 2 ms at 48 kHz

fn model(courses: &[&[u8]], primary: &[u8]) -> AcousticDef {
    let mut members = Vec::new();
    let mut defs = Vec::new();
    for (c, pitches) in courses.iter().enumerate() {
        let base = members.len() as u8;
        members.extend(pitches.iter().map(|&open_midi| MemberDef {
            open_midi,
            scale_length_m: 0.648,
            linear_density_kg_per_m: 0.001,
            diameter_m: 0.0004,
            wound: false,
            detune_cents: 0.0,
            t60_low_s: 4.0,
            t60_high_s: 1.0,
            loss_corner_hz: 1500.0,
            inharmonicity: 0.0,
            intonation_cents: 0.0,
            pluck_offset_m: 0.0,
        }));
        defs.push(CourseDef {
            members: [base, if pitches.len() == 2 { base + 1 } else { 0 }],
            count: pitches.len() as u8,
            primary_member: primary[c],
            first_fret: 0,
            last_fret: 20,
        });
    }
    AcousticDef {
        velocity_exponent: 1.0,
        velocity_hardness: 0.0,
        velocity_contact_octaves: 0.0,
        excitation_impedance_ref_kg_per_s: 0.0,
        excitation_length_exponent: 0.0,
        piezo_trim_db: 0.0,
        tight_timing: false,
        hf_radiation_gain: 0.0,
        hf_radiation_corner_hz: 2000.0,
        courses: defs,
        members,
        modes: Vec::new(),
    }
}

fn steel6() -> AcousticDef {
    model(&[&[40], &[45], &[50], &[55], &[59], &[64]], &[0; 6])
}

fn steel12() -> AcousticDef {
    model(&[&[52, 40], &[57, 45], &[62, 50], &[67, 55], &[59, 59], &[64, 64]], &[1, 1, 1, 1, 0, 0])
}

fn engine(def: &AcousticDef, seed: u64) -> Fake {
    // The fake transducers put the saddle force on main scaled by piezo_mix, which defaults to 0.
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    Engine::prepare(def, 48_000.0, 64, controls, seed).unwrap()
}

fn note(key: u8) -> Note {
    Note { channel: 0, key, note_id: None }
}

fn on(key: u8, stroke: Stroke) -> AcousticEvent {
    AcousticEvent::NoteOn {
        note: note(key),
        velocity: 0.8,
        course: None,
        stroke,
        gesture: Gesture::Pick,
    }
}

fn on_course(key: u8, course: u8) -> AcousticEvent {
    AcousticEvent::NoteOn {
        note: note(key),
        velocity: 0.8,
        course: Some(CourseIndex(course)),
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    }
}

fn off(key: u8) -> AcousticEvent {
    AcousticEvent::NoteOff { target: note(key).into(), velocity: 0.0 }
}

fn cc(cc: u8, value: u8) -> AcousticEvent {
    AcousticEvent::Cc { channel: 0, cc, value }
}

/// Plays absolute-time events through host blocks of the given sizes, repeating the list.
fn play(e: &mut Fake, events: &[(u64, AcousticEvent)], length: u64, sizes: &[usize]) -> Vec<f32> {
    let mut audio = Vec::new();
    for &n in sizes.iter().cycle() {
        let start = e.clock();
        if start >= length {
            break;
        }
        let end = (start + n as u64).min(length);
        let block: Vec<Timed<AcousticEvent>> = events
            .iter()
            .filter(|(t, _)| (start..end).contains(t))
            .map(|&(t, event)| Timed { offset_samples: (t - start) as u32, event })
            .collect();
        let mut main = vec![f32::NAN; (end - start) as usize];
        let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
        e.render(Transport::default(), &[], &block, out).unwrap();
        audio.extend(main);
    }
    audio
}

fn excites(e: &Fake) -> Vec<(u64, u8)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(t, call)| match call {
            BankCall::Excite { member, .. } => Some((*t, *member)),
            _ => None,
        })
        .collect()
}

fn stops(e: &Fake) -> Vec<(u8, f32)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(_, call)| match call {
            BankCall::Stop { member, stop_frets, .. } => Some((*member, *stop_frets)),
            _ => None,
        })
        .collect()
}

fn dampings(e: &Fake) -> Vec<(u64, u8, f32)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(t, call)| match call {
            BankCall::Damping { member, amount } if *amount > 0.0 => Some((*t, *member, *amount)),
            _ => None,
        })
        .collect()
}

/// E major on the twelve-string, down and up: frets 0 2 2 1 0 0.
#[test]
fn twelve_string_e_major_sounds_in_stroke_order_whatever_the_key_order() {
    let keys = [40, 47, 52, 56, 59, 64];
    let scrambled = [56, 52, 59, 64, 40, 47];
    for order in [keys, scrambled] {
        let mut e = engine(&steel12(), 1);
        let events: Vec<_> = order.iter().map(|&k| (0, on(k, Stroke::Down))).collect();
        play(&mut e, &events, 400, &[64]);
        let first = [0, 2, 4, 6, 8, 10].map(|m| (0, m));
        let partners = [1, 3, 5, 7, 9, 11].map(|m| (PAIR, m));
        assert_eq!(excites(&e), [first, partners].concat(), "downstroke, keys {order:?}");

        let mut e = engine(&steel12(), 1);
        let events: Vec<_> = order.iter().map(|&k| (0, on(k, Stroke::Up))).collect();
        play(&mut e, &events, 400, &[64]);
        let first = [11, 9, 7, 5, 3, 1].map(|m| (0, m));
        let partners = [10, 8, 6, 4, 2, 0].map(|m| (PAIR, m));
        assert_eq!(excites(&e), [first, partners].concat(), "upstroke, keys {order:?}");
        // Both members of a course share the stop: E major is 0 2 2 1 0 0.
        let frets = [0.0, 2.0, 2.0, 1.0, 0.0, 0.0];
        for (member, stop) in stops(&e) {
            assert_eq!(stop, frets[usize::from(member / 2)], "member {member}");
        }
        assert_eq!(e.counters(), RenderCounters::default());
    }
}

#[test]
fn each_strike_follows_the_bank_call_order() {
    let mut e = engine(&steel6(), 1);
    play(&mut e, &[(10, on(47, Stroke::Down))], 64, &[64]);
    let kinds: Vec<&str> = e
        .bank()
        .log
        .iter()
        .filter(|(t, _)| *t == 10)
        .map(|(_, call)| match call {
            BankCall::Retake { .. } => "retake",
            BankCall::Stop { .. } => "stop",
            BankCall::WaveSpeed { .. } => "wave speed",
            BankCall::Damping { .. } => "damping",
            BankCall::Excite { .. } => "excite",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["retake", "stop", "wave speed", "damping", "excite"]);
    assert_eq!(stops(&e), [(1, 2.0)]);
}

/// Codex: a high D-major ordering that differs from the joint placement, replayed across block
/// cuts. The fingering depends on sample times, never on the partition.
#[test]
fn spread_arrival_follows_the_hand_and_is_the_same_for_every_block_cut() {
    // D-major shape up the neck, frets 10 9 7 7 7 10: keys 50 54 57 62 66 74.
    let together: Vec<_> =
        [50, 54, 57, 62, 66, 74].iter().map(|&k| (0, on(k, Stroke::Down))).collect();
    let mut joint = engine(&steel6(), 1);
    play(&mut joint, &together, 2000, &[64]);
    let mut joint_stops = stops(&joint);
    joint_stops.sort_by_key(|a| a.0);
    assert_eq!(joint_stops, [(0, 10.0), (1, 9.0), (2, 7.0), (3, 7.0), (4, 7.0), (5, 10.0)]);

    // The same keys 100 samples apart, top note first.
    let spread: Vec<_> = [74, 66, 62, 57, 54, 50]
        .iter()
        .enumerate()
        .map(|(i, &k)| (i as u64 * 100, on(k, Stroke::Down)))
        .collect();
    let run = |sizes: &[usize]| {
        let mut e = engine(&steel6(), 1);
        let audio = play(&mut e, &spread, 2000, sizes);
        (audio, e.bank().log.clone(), e.counters())
    };
    let reference = run(&[1]);
    let mut spread_stops: Vec<_> = reference
        .1
        .iter()
        .filter_map(|(_, c)| match c {
            BankCall::Stop { member, stop_frets, .. } => Some((*member, *stop_frets)),
            _ => None,
        })
        .collect();
    spread_stops.sort_by_key(|a| a.0);
    assert_ne!(spread_stops, joint_stops, "one key at a time is a different fingering here");
    assert_eq!(spread_stops.len(), 6, "every key still sounds");
    for sizes in [&[64][..], &[512], &[7, 1, 300, 64, 65, 2, 129]] {
        let other = run(sizes);
        assert!(reference == other, "host blocks {sizes:?} changed the result");
    }
}

/// Seeded mix of attacks, releases, pedal, chokes, knocks and a panic on a twelve-string.
#[test]
fn a_seeded_performance_is_identical_for_every_block_cut() {
    let mut state = 67_u32;
    let mut next = move |n: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) % n
    };
    let mut events = Vec::new();
    let mut t = 0u64;
    while t < 12_000 {
        let key = 40 + next(36) as u8;
        let stroke = if next(2) == 0 { Stroke::Down } else { Stroke::Up };
        let event = match next(12) {
            0..=5 => on(key, stroke),
            6 | 7 => off(key),
            8 => cc(64, if next(2) == 0 { 127 } else { 0 }),
            9 => AcousticEvent::Choke { target: note(key).into() },
            10 => AcousticEvent::BodyKnock { strength: 0.5, brightness: 0.5 },
            _ => {
                if next(8) == 0 {
                    AcousticEvent::Panic
                } else {
                    cc(123, 0)
                }
            }
        };
        events.push((t, event));
        if next(3) != 0 {
            t += 1 + u64::from(next(150));
        }
    }
    let run = |sizes: &[usize]| {
        let mut e = engine(&steel12(), 9);
        let audio = play(&mut e, &events, 12_000, sizes);
        assert!(!e.bank().log_overflowed);
        (
            audio,
            e.bank().log.clone(),
            e.transducers().knock_log.clone(),
            e.counters(),
            e.diagnostics(),
        )
    };
    let reference = run(&[1]);
    assert!(reference.1.len() > 500 && !reference.2.is_empty());
    assert!(reference.0.iter().any(|x| *x != 0.0));
    for sizes in [&[32][..], &[64], &[512], &[7, 1, 300, 64, 65, 2, 129], &[12_000]] {
        let other = run(sizes);
        assert_eq!(reference.3, other.3, "counters, host blocks {sizes:?}");
        assert_eq!(reference.4, other.4, "diagnostics, host blocks {sizes:?}");
        assert_eq!(reference.2, other.2, "knocks, host blocks {sizes:?}");
        let first = reference.1.iter().zip(&other.1).position(|(x, y)| x != y);
        if let Some(i) = first {
            panic!("bank call {i} differs for {sizes:?}: {:?} vs {:?}", reference.1[i], other.1[i]);
        }
        assert_eq!(reference.1.len(), other.1.len(), "bank calls, host blocks {sizes:?}");
        assert!(reference.0 == other.0, "audio, host blocks {sizes:?}");
    }
}

/// Codex: pedal-held wildcard release. NoteOff ALL respects sustain; a choke does not.
#[test]
fn a_wildcard_release_waits_for_the_pedal_and_a_choke_does_not() {
    let all_off = AcousticEvent::NoteOff { target: NoteTarget::ALL, velocity: 0.0 };
    let chord = [(0, on(40, Stroke::Down)), (0, on(47, Stroke::Down)), (0, on(52, Stroke::Down))];
    let mut events = chord.to_vec();
    events.extend([(100, cc(64, 127)), (200, all_off), (900, cc(64, 0))]);
    let mut e = engine(&steel6(), 1);
    play(&mut e, &events, 1000, &[64]);
    // Nothing is damped at 200; the three strings are damped at pedal-up with release_mute 0.5.
    assert_eq!(dampings(&e), [(900, 0, 0.5), (900, 1, 0.5), (900, 2, 0.5)]);
    assert!(e.ledger().is_empty(), "entries are freed at note-off, pedal or not");

    let mut events = chord.to_vec();
    events.extend([(100, cc(64, 127)), (200, AcousticEvent::Choke { target: NoteTarget::ALL })]);
    let mut e = engine(&steel6(), 1);
    play(&mut e, &events, 1000, &[64]);
    assert_eq!(dampings(&e), [(200, 0, 1.0), (200, 1, 1.0), (200, 2, 1.0)]);

    // Without the pedal a note-off damps at once; with release_mute 0 it never damps.
    let mut e = engine(&steel6(), 1);
    play(&mut e, &[(0, on(40, Stroke::Down)), (50, off(40))], 200, &[64]);
    assert_eq!(dampings(&e), [(50, 0, 0.5)]);
    let mut ringing = Controls::default();
    ringing.set(Control::ReleaseMute, 0.0);
    let mut e: Fake = Engine::prepare(&steel6(), 48_000.0, 64, ringing, 1).unwrap();
    play(&mut e, &[(0, on(40, Stroke::Down)), (50, off(40))], 200, &[64]);
    assert_eq!(dampings(&e), []);
}

/// Brief: default damping, 6 ms pair, release at 2 ms, without and with the pedal.
#[test]
fn a_short_note_on_a_pair_cancels_its_partner_unless_the_pedal_holds_it() {
    let six_ms = [Timed {
        offset_samples: 0,
        event: ControlChange { control: Control::PairMs, target: 6.0, duration_samples: 0 },
    }];
    let run = |pedal: bool| {
        let mut e = engine(&steel12(), 1);
        let mut main = [0.0f32; 64];
        let mut events = vec![Timed { offset_samples: 0, event: on(40, Stroke::Down) }];
        if pedal {
            events.insert(0, Timed { offset_samples: 0, event: cc(64, 127) });
        }
        let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
        e.render(Transport::default(), &six_ms, &events, out).unwrap();
        play(&mut e, &[(96, off(40))], 1000, &[64]);
        excites(&e)
    };
    assert_eq!(run(false), [(0, 0)]);
    assert_eq!(run(true), [(0, 0), (288, 1)]);
}

/// Brief: late release after a same-key steal must not damp the new note.
#[test]
fn the_release_of_a_replaced_note_does_not_damp_its_successor() {
    let mut e = engine(&steel6(), 1);
    let events = [(0, on_course(64, 5)), (100, on_course(64, 5)), (200, off(64)), (300, off(64))];
    play(&mut e, &events, 400, &[64]);
    assert_eq!(excites(&e), [(0, 5), (100, 5)]);
    assert_eq!(dampings(&e), [(300, 5, 0.5)]);
    assert_eq!(e.pairs().counters().stale_releases, 1);
}

#[test]
fn a_transport_jump_cancels_pending_partners_and_leaves_strings_ringing() {
    let mut e = engine(&steel12(), 1);
    play(&mut e, &[(0, on(40, Stroke::Down))], 64, &[64]);
    let mut main = [0.0f32; 64];
    let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
    e.render(Transport { jump: true, ..Transport::default() }, &[], &[], out).unwrap();
    play(&mut e, &[], 1000, &[64]);
    assert_eq!(excites(&e), [(0, 0)], "the partner due at 96 did not sound");
    assert_eq!(dampings(&e), [], "the first string was left ringing");
    assert!(main.iter().any(|x| *x != 0.0));
}

/// Codex: seed replay. Reset returns the random stream to the prepare seed.
#[test]
fn reset_replays_the_same_knocks_and_another_seed_does_not() {
    let knock = AcousticEvent::BodyKnock { strength: 0.7, brightness: 0.4 };
    let events = [(5, knock), (40, knock), (41, on(52, Stroke::Down)), (300, knock)];
    let mut e = engine(&steel6(), 67);
    let first = play(&mut e, &events, 600, &[64]);
    let seeds: Vec<u32> = e.transducers().knock_log.iter().map(|(_, k)| k.seed).collect();
    assert_eq!(seeds.len(), 3);
    assert!(seeds[0] != seeds[1] && seeds[1] != seeds[2]);
    e.reset();
    assert_eq!((e.clock(), e.counters()), (0, RenderCounters::default()));
    let second = play(&mut e, &events, 600, &[7, 300]);
    let again: Vec<u32> = e.transducers().knock_log.iter().map(|(_, k)| k.seed).collect();
    assert_eq!(again, seeds);
    assert_eq!(first, second);
    let mut other = engine(&steel6(), 68);
    play(&mut other, &events, 600, &[64]);
    assert_ne!(other.transducers().knock_log[0].1.seed, seeds[0]);
}

#[test]
fn what_cannot_be_played_is_counted() {
    let mut e = engine(&steel6(), 1);
    let bad_velocity = AcousticEvent::NoteOn {
        note: note(60),
        velocity: 2.0,
        course: None,
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    };
    let block = [
        Timed { offset_samples: 0, event: on(20, Stroke::Down) }, // below every string
        Timed { offset_samples: 0, event: bad_velocity },
        Timed { offset_samples: 3, event: AcousticEvent::Strum { stroke: Stroke::Down } },
        Timed { offset_samples: 64, event: on(60, Stroke::Down) }, // at the block length: carried
        Timed { offset_samples: 900, event: on(62, Stroke::Down) },
    ];
    let mut main = [0.0f32; 64];
    let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
    e.render(Transport::default(), &[], &block, out).unwrap();
    let c = e.counters();
    assert_eq!((c.unplaced, c.invalid, c.dropped), (1, 1, 1));
    assert_eq!(e.diagnostics().unsupported, 1);
    // The event at the block length waits for the next block and sounds on its first sample.
    assert_eq!(excites(&e), []);
    play(&mut e, &[], 128, &[64]);
    assert_eq!(excites(&e), [(64, 4)]);
    assert_eq!(e.counters().dropped, 1);
    // Mismatched buses are an error, not a panic.
    let (mut l, mut r) = ([0.0f32; 8], [0.0f32; 9]);
    let out = OutputBuses { main: Main::Stereo(&mut l, &mut r), mic: None, piezo: None };
    assert!(e.render(Transport::default(), &[], &[], out).is_err());
}

#[test]
fn capo_and_reference_pitch_reach_the_bank() {
    let change = |control, target| Timed {
        offset_samples: 0,
        event: ControlChange { control, target, duration_samples: 0 },
    };
    let mut e = engine(&steel6(), 1);
    let mut main = [0.0f32; 64];
    let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
    let changes = [change(Control::Capo, 2.0), change(Control::ReferenceHz, 432.0)];
    let events = [Timed { offset_samples: 0, event: on(42, Stroke::Down) }];
    e.render(Transport::default(), &changes, &events, out).unwrap();
    // F sharp 2 on the low string behind a capo at fret 2: absolute stop 2.
    assert_eq!(stops(&e), [(0, 2.0)]);
    assert!(
        e.bank().log.iter().any(|(_, c)| matches!(c, BankCall::ReferenceHz(hz) if *hz == 432.0))
    );
}

/// An event at offset N of one block is the same event as offset 0 of the next: it meets that
/// block's own offset-zero keys in one joint solve and is not struck before the due partner.
#[test]
fn an_event_on_the_block_boundary_equals_one_at_the_next_blocks_start() {
    let run = |boundary: bool| {
        let mut e = engine(&steel12(), 1);
        let (mut a, mut b) = ([0.0f32; 96], [0.0f32; 64]);
        // A pair whose partner is due at sample 96, the boundary.
        let first = Timed { offset_samples: 0, event: on(40, Stroke::Down) };
        let low =
            Timed { offset_samples: if boundary { 96 } else { 0 }, event: on(74, Stroke::Down) };
        let high = Timed { offset_samples: 0, event: on(66, Stroke::Down) };
        let lift = Timed {
            offset_samples: if boundary { 96 } else { 0 },
            event: ControlChange { control: Control::Capo, target: 1.0, duration_samples: 0 },
        };
        let (one, two): (Vec<_>, Vec<_>) =
            if boundary { (vec![first, low], vec![high]) } else { (vec![first], vec![low, high]) };
        let (c1, c2): (Vec<_>, Vec<_>) =
            if boundary { (vec![lift], vec![]) } else { (vec![], vec![lift]) };
        let out = OutputBuses { main: Main::Mono(&mut a), mic: None, piezo: None };
        e.render(Transport::default(), &c1, &one, out).unwrap();
        let out = OutputBuses { main: Main::Mono(&mut b), mic: None, piezo: None };
        e.render(Transport::default(), &c2, &two, out).unwrap();
        assert_eq!(e.counters(), RenderCounters::default());
        (e.bank().log.clone(), a, b)
    };
    let at_start = run(false);
    assert!(
        at_start.0.iter().any(|(t, c)| *t == 96 && matches!(c, BankCall::Excite { member: 1, .. }))
    );
    assert!(at_start == run(true));
}

/// GLM's review, change 1 at engine level: the hand position outlives the note for a while.
#[test]
fn the_hand_position_is_remembered_and_then_lapses() {
    // E3 on the A string, fret 7, released at once. Then C4.
    let line = |gap: u64| {
        let mut e = engine(&steel6(), 1);
        let events = [(0, on_course(52, 1)), (100, off(52)), (gap, on(60, Stroke::Down))];
        play(&mut e, &events, gap + 64, &[64]);
        stops(&e)[1]
    };
    // Half a second later the hand is still at the seventh fret: C4 on the D string, fret 10.
    assert_eq!(line(24_000), (2, 10.0));
    // Three seconds later it has lapsed: C4 in first position, B string fret 1.
    assert_eq!(line(144_000), (4, 1.0));
}

/// GLM's review, change 2 at engine level: a note released under the pedal still rings, and
/// striking its key again uses the same string. While the key is down a repeat takes another.
#[test]
fn a_repeated_key_retakes_its_ringing_string_under_the_pedal() {
    let mut e = engine(&steel6(), 1);
    let events =
        [(0, cc(64, 127)), (0, on(64, Stroke::Down)), (500, off(64)), (1000, on(64, Stroke::Down))];
    play(&mut e, &events, 1100, &[64]);
    assert_eq!(excites(&e), [(0, 5), (1000, 5)]);

    let mut e = engine(&steel6(), 1);
    play(&mut e, &[(0, on(64, Stroke::Down)), (1000, on(64, Stroke::Down))], 1100, &[64]);
    assert_eq!(excites(&e), [(0, 5), (1000, 4)]);
    assert_eq!(stops(&e), [(5, 0.0), (4, 5.0)]);
}

/// Codex's probe at 520ff59, kept under its name: channel sound-off reaches a note that was
/// released under the pedal, cancels its partner and damps the string.
#[test]
fn codex_sound_off_after_pedal_release() {
    let mut e = engine(&steel12(), 1);
    let events = [(0, cc(64, 127)), (0, on_course(40, 0)), (12, off(40)), (24, cc(120, 0))];
    play(&mut e, &events, 128, &[64]);
    assert_eq!(excites(&e), [(0, 0)]);
    assert!(dampings(&e).contains(&(24, 0, 1.0)));
    assert!(dampings(&e).contains(&(24, 1, 1.0)), "both members");
}

/// Codex's probe at 520ff59, kept under its name: an attack refused by a full ledger leaves
/// the pending partner of an earlier attack where it was.
#[test]
fn codex_full_does_not_replace_pending_pair() {
    let mut e = engine(&steel12(), 1);
    let mut events: Vec<_> = (0..62).map(|t| (t, on_course(50, 2))).collect();
    events.extend([(62, on_course(45, 1)), (63, on_course(40, 0)), (63, on_course(46, 1))]);
    play(&mut e, &events, 180, &[64]);
    assert_eq!(e.diagnostics().refused, 1);
    assert!(
        excites(&e).contains(&(158, 3)),
        "{:?}",
        excites(&e).iter().rev().take(6).collect::<Vec<_>>()
    );
}

/// Sound-off on one channel leaves a string that rings for another channel alone.
#[test]
fn sound_off_on_one_channel_spares_another_channels_ringing_string() {
    let mut e = engine(&steel6(), 1);
    let other = Note { channel: 3, key: 45, note_id: None };
    let on_3 = AcousticEvent::NoteOn {
        note: other,
        velocity: 0.8,
        course: None,
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    };
    let pedal_3 = AcousticEvent::Cc { channel: 3, cc: 64, value: 127 };
    let off_3 = AcousticEvent::NoteOff { target: other.into(), velocity: 0.0 };
    let events = [
        (0, cc(64, 127)),
        (0, pedal_3),
        (0, on(40, Stroke::Down)),
        (0, on_3),
        (10, off(40)),
        (10, off_3),
        (20, cc(120, 0)),
    ];
    play(&mut e, &events, 64, &[64]);
    assert_eq!(dampings(&e), [(20, 0, 1.0)]);
}

/// Codex's regression at e67f97b, kept under its name: a hand position that has lapsed must
/// not come back through the next fretted note.
#[test]
fn codex_expired_hand_cannot_return() {
    let line = |prior: bool| {
        let mut e = engine(&steel6(), 1);
        let mut events = vec![];
        if prior {
            events.extend([(0, on_course(41, 0)), (100, off(41))]);
        }
        events.extend([
            (144_000, on_course(52, 1)),
            (144_100, off(52)),
            (168_000, on(60, Stroke::Down)),
        ]);
        play(&mut e, &events, 168_064, &[64]);
        *stops(&e).last().unwrap()
    };
    assert_eq!(line(true), line(false));
    assert_eq!(line(false), (2, 10.0));
}

/// Codex: overlapping repeats of one key, one ringing after its release and one still held.
/// A MIDI choke has one target; a key-wide selector reaches both strings.
#[test]
fn a_midi_choke_takes_one_string_and_a_key_selector_takes_all() {
    // Pedal down. E4 struck and released (rings on course 5), forced onto the B string and
    // held (course 4, fret 5), so both strings sound E4.
    let setup =
        [(0, cc(64, 127)), (0, on(64, Stroke::Down)), (100, off(64)), (200, on_course(64, 4))];
    let run = |choke: AcousticEvent| {
        let mut e = engine(&steel6(), 1);
        let mut events = setup.to_vec();
        events.push((300, choke));
        play(&mut e, &events, 400, &[64]);
        dampings(&e)
    };
    // One FIFO target: the held entry. The ringing string is left alone.
    assert_eq!(run(AcousticEvent::Choke { target: note(64).into() }), [(300, 4, 1.0)]);
    let key_wide = NoteTarget::Matching { channel: Some(0), key: Some(64), note_id: None };
    assert_eq!(run(AcousticEvent::Choke { target: key_wide }), [(300, 4, 1.0), (300, 5, 1.0)]);
    // With nothing held, a MIDI choke silences one ringing string of that key: the oldest.
    let mut e = engine(&steel6(), 1);
    let events = [
        (0, cc(64, 127)),
        (0, on(64, Stroke::Down)),
        (100, off(64)),
        (200, on_course(64, 4)),
        (250, off(64)),
        (300, AcousticEvent::Choke { target: note(64).into() }),
    ];
    play(&mut e, &events, 400, &[64]);
    assert_eq!(dampings(&e), [(300, 5, 1.0)]);
}

// --- Triggered strum ---

fn triggered(def: &AcousticDef) -> Fake {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    controls.set(Control::StrumMode, 1.0);
    Engine::prepare(def, 48_000.0, 64, controls, 1).unwrap()
}

fn strum(stroke: Stroke) -> AcousticEvent {
    AcousticEvent::Strum { stroke }
}

const E_MAJOR: [u8; 6] = [40, 47, 52, 56, 59, 64];
/// GLM's fixture header: 24 ms over six courses at 48 kHz, rounded to whole samples.
const ONSETS: [u64; 6] = [0, 230, 461, 691, 922, 1152];

fn held_chord() -> Vec<(u64, AcousticEvent)> {
    E_MAJOR.iter().map(|&k| (0, on(k, Stroke::Down))).collect()
}

#[test]
fn held_keys_are_silent_until_a_stroke_and_then_sweep_in_stroke_order() {
    let mut e = triggered(&steel6());
    play(&mut e, &held_chord(), 1000, &[64]);
    assert_eq!(excites(&e), [], "a key only sets a target in triggered mode");
    assert_eq!(e.ledger().len(), 6);

    let mut events = held_chord();
    events.push((2000, strum(Stroke::Down)));
    let mut e = triggered(&steel6());
    play(&mut e, &events, 4000, &[64]);
    let down: Vec<_> = (0..6).map(|i| (2000 + ONSETS[i], i as u8)).collect();
    assert_eq!(excites(&e), down);

    let mut events = held_chord();
    events.push((2000, strum(Stroke::Up)));
    let mut e = triggered(&steel6());
    play(&mut e, &events, 4000, &[64]);
    let up: Vec<_> = (0..6).map(|i| (2000 + ONSETS[i], 5 - i as u8)).collect();
    assert_eq!(excites(&e), up);
    assert_eq!(e.counters(), RenderCounters::default());
}

#[test]
fn a_twelve_string_stroke_sounds_each_pair_in_turn() {
    let mut events = held_chord();
    events.push((0, strum(Stroke::Down)));
    let mut e = triggered(&steel12());
    play(&mut e, &events, 2000, &[64]);
    let mut want: Vec<(u64, u8)> = Vec::new();
    for c in 0..6u8 {
        want.push((ONSETS[usize::from(c)], 2 * c));
        want.push((ONSETS[usize::from(c)] + PAIR, 2 * c + 1));
    }
    want.sort();
    assert_eq!(excites(&e), want);
    let frets = [0.0, 2.0, 2.0, 1.0, 0.0, 0.0];
    for (member, stop) in stops(&e) {
        assert_eq!(stop, frets[usize::from(member / 2)]);
    }
}

/// Brief: triggered strokes complete all courses before normal release, including a 10 ms
/// six-course stab.
#[test]
fn a_10_ms_stab_still_sounds_every_course_and_is_released_when_the_stroke_is_complete() {
    let mut events = held_chord();
    events.push((0, strum(Stroke::Down)));
    events.extend(E_MAJOR.iter().map(|&k| (480, off(k))));
    let mut e = triggered(&steel12());
    play(&mut e, &events, 3000, &[64]);
    assert_eq!(excites(&e).len(), 12, "all six pairs sounded");
    let damped = dampings(&e);
    assert_eq!(damped.len(), 12);
    // The stroke is complete one pair spacing after its last course: 1152 + 96.
    assert!(damped.iter().all(|&(t, _, amount)| t == 1248 && amount == 0.5), "{damped:?}");
    assert!(e.ledger().is_empty());
}

#[test]
fn a_choke_a_jump_and_a_new_stroke_interrupt_the_sweep() {
    // Choke of the top key at 300: courses 0 and 1 have sounded, course 5 never does.
    let mut events = held_chord();
    events.extend([
        (0, strum(Stroke::Down)),
        (300, AcousticEvent::Choke { target: note(64).into() }),
    ]);
    let mut e = triggered(&steel6());
    play(&mut e, &events, 3000, &[64]);
    assert_eq!(excites(&e).iter().map(|x| x.1).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);

    // A new stroke at 500 replaces what is left of the first: 0 1 2 from the first, then all six.
    let mut events = held_chord();
    events.extend([(0, strum(Stroke::Down)), (500, strum(Stroke::Up))]);
    let mut e = triggered(&steel6());
    play(&mut e, &events, 3000, &[64]);
    let members: Vec<u8> = excites(&e).iter().map(|x| x.1).collect();
    assert_eq!(members, [0, 1, 2, 5, 4, 3, 2, 1, 0]);

    // A transport jump at sample 256 cancels the rest and leaves what sounded ringing.
    let mut e = triggered(&steel6());
    let mut events = held_chord();
    events.push((0, strum(Stroke::Down)));
    play(&mut e, &events, 256, &[64]);
    let mut main = [0.0f32; 64];
    let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
    e.render(Transport { jump: true, ..Transport::default() }, &[], &[], out).unwrap();
    play(&mut e, &[], 3000, &[64]);
    assert_eq!(excites(&e).iter().map(|x| x.1).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(dampings(&e), []);
}

#[test]
fn repeated_strokes_keep_their_fingering_and_are_identical_for_every_block_cut() {
    let mut events = vec![(0, cc(64, 127))];
    events.extend(held_chord());
    for i in 0..8u64 {
        events.push((i * 3000, strum(if i % 2 == 0 { Stroke::Down } else { Stroke::Up })));
    }
    events.extend(E_MAJOR.iter().map(|&k| (26_000, off(k))));
    events.push((28_000, cc(64, 0)));
    let run = |sizes: &[usize]| {
        let mut e = triggered(&steel12());
        let audio = play(&mut e, &events, 30_000, sizes);
        assert!(!e.bank().log_overflowed);
        assert_eq!(e.pairs().counters().partners_late, 0);
        (audio, e.bank().log.clone(), e.counters(), e.diagnostics())
    };
    let reference = run(&[1]);
    let stopped: Vec<(u8, f32)> = reference
        .1
        .iter()
        .filter_map(|(_, c)| match c {
            BankCall::Stop { member, stop_frets, .. } => Some((*member, *stop_frets)),
            _ => None,
        })
        .collect();
    let frets = [0.0, 2.0, 2.0, 1.0, 0.0, 0.0];
    assert_eq!(stopped.len(), 8 * 12);
    assert!(
        stopped.iter().all(|&(m, f)| f == frets[usize::from(m / 2)]),
        "the fingering never moves"
    );
    for sizes in [&[64][..], &[512], &[7, 1, 300, 64, 65, 2, 129]] {
        assert!(reference == run(sizes), "host blocks {sizes:?} changed the result");
    }
}

/// GLM's A4b additions: 60 s of strokes every 250 ms with the pedal held, as in the sustain
/// fixture, and at most one retake per member per stroke.
#[test]
fn sixty_seconds_of_pedalled_strokes_stay_bounded() {
    let mut events = vec![(0, cc(64, 127))];
    events.extend(held_chord());
    events.extend((0..240u64).map(|i| (i * 12_000, strum(Stroke::Down))));
    events.extend(E_MAJOR.iter().map(|&k| (2_880_000, off(k))));
    let mut e = triggered(&steel12());
    play(&mut e, &events, 2_880_064, &[512]);
    let (mut retakes, mut strikes) = ([0u32; 12], [0u32; 12]);
    // The fake bank's log is bounded; its overflow is expected here, so count from the engine.
    let pairs = e.pairs().counters();
    assert_eq!(pairs.partners_sounded, 240 * 6);
    assert_eq!((pairs.partners_cancelled, pairs.partners_late, pairs.stale_releases), (0, 0, 0));
    // Count whole strokes only: the bounded log stops somewhere inside one.
    let whole = e
        .bank()
        .log
        .iter()
        .rposition(|(_, call)| matches!(call, BankCall::Excite { member: 11, .. }))
        .expect("at least one whole stroke is logged");
    assert!(whole > 4000, "the logged part covers many strokes");
    for (_, call) in &e.bank().log[..=whole] {
        match call {
            BankCall::Retake { member, .. } => retakes[usize::from(*member)] += 1,
            BankCall::Excite { member, .. } => strikes[usize::from(*member)] += 1,
            _ => {}
        }
    }
    assert!(strikes.iter().all(|&n| n > 0));
    assert_eq!(retakes, strikes, "one retake per member per stroke, never more");
    assert!(e.ledger().is_empty(), "six entries held for 60 s, then freed");
    assert_eq!(e.counters(), RenderCounters::default());
    assert_eq!(e.diagnostics().refused, 0);
}

// Codex's three probes at 7459be8, kept under their names.

#[test]
fn codex_triggered_explicit_course() {
    let mut e = triggered(&steel6());
    play(&mut e, &[(0, on_course(64, 4)), (1, strum(Stroke::Down))], 128, &[64]);
    assert_eq!(stops(&e), [(4, 5.0)]);
}

#[test]
fn codex_triggered_repeat_owners() {
    let mut e = triggered(&steel6());
    let events = [(0, on(64, Stroke::Down)), (1, on(64, Stroke::Down)), (2, strum(Stroke::Down))];
    play(&mut e, &events, 1500, &[64]);
    assert_eq!(excites(&e).len(), 2);
    assert_eq!(e.ledger().held().iter().flatten().count(), 2);
}

#[test]
fn codex_triggered_sound_off_beats_sweep() {
    let mut e = triggered(&steel6());
    let events = [
        (0, on_course(40, 0)),
        (0, on_course(64, 5)),
        (1, strum(Stroke::Down)),
        (30, off(64)),
        (60, cc(120, 0)),
    ];
    play(&mut e, &events, 1500, &[64]);
    assert_eq!(excites(&e), [(1, 0)]);
    // The deferred release of the cancelled course is dropped with it.
    assert_eq!(dampings(&e), [(60, 0, 1.0)]);
}

/// Each of two held repeats is released on its own, and a MIDI choke during the stroke stops
/// one pending step, not both.
#[test]
fn repeated_held_keys_are_separate_owners_through_release_and_choke() {
    let mut e = triggered(&steel6());
    let events = [
        (0, on(64, Stroke::Down)),
        (0, on(64, Stroke::Down)),
        (0, strum(Stroke::Down)),
        (3000, off(64)),
        (4000, off(64)),
    ];
    play(&mut e, &events, 5000, &[64]);
    // Stroke order: B string at fret 5, then the open E string.
    assert_eq!(excites(&e), [(0, 4), (1152, 5)]);
    assert_eq!(dampings(&e).len(), 2);
    assert_ne!(dampings(&e)[0].1, dampings(&e)[1].1, "each release damps its own string");
    assert!(e.ledger().is_empty());

    let mut e = triggered(&steel6());
    let events = [
        (0, on(59, Stroke::Down)),
        (0, on(59, Stroke::Down)),
        (0, on(40, Stroke::Down)),
        (0, strum(Stroke::Down)),
        (100, AcousticEvent::Choke { target: note(59).into() }),
    ];
    play(&mut e, &events, 3000, &[64]);
    assert_eq!(excites(&e).len(), 2, "low E and one of the two B3s");
}

/// Codex: no automatic attack on a mode switch; release and re-entry are clean.
#[test]
fn switching_strum_mode_with_keys_held_sounds_nothing() {
    let mode = |value| Timed {
        offset_samples: 0,
        event: ControlChange { control: Control::StrumMode, target: value, duration_samples: 0 },
    };
    let block =
        |e: &mut Fake, changes: &[Timed<ControlChange>], events: &[Timed<AcousticEvent>]| {
            let mut main = [0.0f32; 64];
            let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
            e.render(Transport::default(), changes, events, out).unwrap();
        };
    let at_0 = |event| Timed { offset_samples: 0, event };
    let mut e = triggered(&steel6());
    block(&mut e, &[], &[at_0(on(40, Stroke::Down)), at_0(on(47, Stroke::Down))]);
    block(&mut e, &[mode(0.0)], &[]);
    assert_eq!(excites(&e), [], "held targets do not sound when direct mode begins");
    // A direct note still plays, on its own course, while the silent targets are held.
    block(&mut e, &[], &[at_0(on(52, Stroke::Down))]);
    assert_eq!(excites(&e), [(128, 2)]);
    block(&mut e, &[], &[at_0(off(40)), at_0(off(47)), at_0(off(52))]);
    assert!(e.ledger().is_empty());
    assert_eq!(dampings(&e), [(192, 2, 0.5)], "silent targets release without touching a string");
    // Back in triggered mode with nothing held, a stroke sounds nothing.
    block(&mut e, &[mode(1.0)], &[at_0(strum(Stroke::Down))]);
    assert_eq!(excites(&e).len(), 1);
    assert_eq!(e.counters(), RenderCounters::default());
}

/// Codex's probe at f0971aa, kept under its name: a second MIDI choke moves on to the next
/// ringing string of that key.
#[test]
fn codex_two_chokes_advance() {
    let mut e = engine(&steel6(), 1);
    let choke = AcousticEvent::Choke { target: note(64).into() };
    let events = [
        (0, cc(64, 127)),
        (0, on_course(64, 5)),
        (100, off(64)),
        (200, on_course(64, 4)),
        (250, off(64)),
        (300, choke),
        (350, choke),
        (380, choke),
    ];
    play(&mut e, &events, 400, &[64]);
    assert_eq!(dampings(&e), [(300, 5, 1.0), (350, 4, 1.0)], "a third choke finds nothing left");
}

/// Codex's probe at 95c9771, kept under its name: a string that has died away cannot use up
/// a MIDI choke while another string of that key still sounds.
#[test]
fn codex_silent_string_cannot_consume_choke() {
    use wingfret_acoustic_def::AcousticVoiceBank;
    let mut e = engine(&steel6(), 1);
    let events = [
        (0, cc(64, 127)),
        (0, on_course(64, 5)),
        (100, off(64)),
        (16000, on_course(64, 4)),
        (16100, off(64)),
        (16200, AcousticEvent::Choke { target: note(64).into() }),
    ];
    play(&mut e, &events, 16200, &[64]);
    assert_eq!(e.bank().member_level(5), 0.);
    assert!(e.bank().member_level(4) > 0.1);
    play(&mut e, &events, 16201, &[64]);
    assert_eq!(dampings(&e), [(16200, 4, 1.0)]);
}

/// A twelve-string course whose first member has not sounded its partner yet is still a
/// target: the choke cancels the partner.
#[test]
fn a_choke_reaches_a_course_whose_partner_is_still_pending() {
    let mut e = engine(&steel12(), 1);
    let events = [
        (0, cc(64, 127)),
        (0, on_course(40, 0)),
        (10, off(40)),
        (20, AcousticEvent::Choke { target: note(40).into() }),
    ];
    play(&mut e, &events, 300, &[64]);
    assert_eq!(excites(&e), [(0, 0)], "the partner due at 96 never sounds");
    assert_eq!(e.pairs().counters().partners_cancelled, 1);
}

// Codex's two probes at 2dabd9b, kept under their names: a render call with no frames.

#[test]
fn codex_zero_frame_keeps_retake_ahead_of_partner() {
    let run = |zero: bool| {
        let mut e = engine(&steel12(), 1);
        play(&mut e, &[(0, on_course(40, 0))], 96, &[96]);
        if zero {
            let out = OutputBuses { main: Main::Mono(&mut []), mic: None, piezo: None };
            e.render(Transport::default(), &[], &[], out).unwrap();
        }
        play(&mut e, &[(96, on_course(41, 0))], 200, &[64]);
        excites(&e)
    };
    assert_eq!(run(false), [(0, 0), (96, 0), (192, 1)]);
    assert_eq!(run(true), run(false));
}

#[test]
fn codex_zero_frame_queues_notes() {
    let mut e = engine(&steel6(), 1);
    let out = OutputBuses { main: Main::Mono(&mut []), mic: None, piezo: None };
    let events = [Timed { offset_samples: 0, event: on_course(40, 0) }];
    e.render(Transport::default(), &[], &events, out).unwrap();
    assert!(excites(&e).is_empty());
    assert!(!e.is_silent());
    play(&mut e, &[], 1, &[1]);
    assert_eq!(excites(&e), [(0, 0)]);
}

/// A call with no frames still applies its control changes at once.
#[test]
fn a_zero_frame_call_applies_control_changes() {
    let mut e = engine(&steel6(), 1);
    let out = OutputBuses { main: Main::Mono(&mut []), mic: None, piezo: None };
    let change = Timed {
        offset_samples: 0,
        event: ControlChange { control: Control::ReferenceHz, target: 432.0, duration_samples: 0 },
    };
    e.render(Transport::default(), &[change], &[], out).unwrap();
    assert!(
        e.bank().log.iter().any(|(_, c)| matches!(c, BankCall::ReferenceHz(hz) if *hz == 432.0))
    );
}

/// Codex's probe at c2adf20, kept under its name: an attack the previous timeline left on the
/// block boundary does not sound after a transport jump.
#[test]
fn codex_seek_cancels_carried_attack() {
    let mut e = engine(&steel6(), 1);
    let mut buf = [0.0; 64];
    let out = OutputBuses { main: Main::Mono(&mut buf), mic: None, piezo: None };
    let carried = [Timed { offset_samples: 64, event: on_course(40, 0) }];
    e.render(Transport::default(), &[], &carried, out).unwrap();
    let out = OutputBuses { main: Main::Mono(&mut buf), mic: None, piezo: None };
    e.render(Transport { jump: true, ..Transport::default() }, &[], &[], out).unwrap();
    assert_eq!(excites(&e), []);
}

/// The same for attacks queued by a call with no frames, and for a strum and a knock. The
/// jump block's own first note still plays, and a carried release still ends its note.
#[test]
fn a_jump_drops_queued_attacks_and_keeps_releases_and_the_new_note() {
    let jump = Transport { jump: true, ..Transport::default() };
    let at = |offset_samples, event| Timed { offset_samples, event };

    let mut e = engine(&steel6(), 1);
    let out = OutputBuses { main: Main::Mono(&mut []), mic: None, piezo: None };
    let queued = [
        at(0, on_course(40, 0)),
        at(0, AcousticEvent::Strum { stroke: Stroke::Down }),
        at(0, AcousticEvent::BodyKnock { strength: 0.5, brightness: 0.5 }),
    ];
    e.render(Transport::default(), &[], &queued, out).unwrap();
    assert!(!e.is_silent());
    let mut buf = [0.0; 64];
    let out = OutputBuses { main: Main::Mono(&mut buf), mic: None, piezo: None };
    e.render(jump, &[], &[at(0, on_course(45, 1))], out).unwrap();
    assert_eq!(excites(&e), [(0, 1)], "only the note of the new timeline");
    assert!(e.transducers().knock_log.is_empty());
    assert_eq!(e.ledger().len(), 1);

    // A note held across the jump whose release was carried: the release still applies.
    let mut e = engine(&steel6(), 1);
    let out = OutputBuses { main: Main::Mono(&mut buf), mic: None, piezo: None };
    e.render(Transport::default(), &[], &[at(0, on_course(40, 0)), at(64, off(40))], out).unwrap();
    assert_eq!(e.ledger().len(), 1);
    let out = OutputBuses { main: Main::Mono(&mut buf), mic: None, piezo: None };
    e.render(jump, &[], &[], out).unwrap();
    assert!(e.ledger().is_empty());
    assert_eq!(dampings(&e), [(64, 0, 0.5)]);
}

/// Codex's probe at 6cb83ac, kept under its name: a release kept across a jump stays ahead of
/// an attack queued after it, so the stale release cannot end the new note.
#[test]
fn codex_empty_seek_preserves_fifo() {
    let mut e = engine(&steel6(), 1);
    let at_zero = |event| Timed { offset_samples: 0, event };
    let out = OutputBuses { main: Main::Mono(&mut []), mic: None, piezo: None };
    let old = [at_zero(on_course(40, 0)), at_zero(off(40))];
    e.render(Transport::default(), &[], &old, out).unwrap();
    let out = OutputBuses { main: Main::Mono(&mut []), mic: None, piezo: None };
    let jump = Transport { jump: true, ..Transport::default() };
    e.render(jump, &[], &[at_zero(on_course(40, 0))], out).unwrap();
    play(&mut e, &[], 1, &[1]);
    assert!(!e.ledger().is_empty(), "old release killed the new attack");
    assert_eq!(excites(&e), [(0, 0)]);
}

// --- Channel bend and per-note tuning ---

/// `(sample, member, ratio, glide samples)` of every wave speed call.
fn wave_speeds(e: &Fake) -> Vec<(u64, u8, f32, u32)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(t, c)| match c {
            BankCall::WaveSpeed { member, ratio, glide } => {
                Some((*t, *member, *ratio, glide.samples))
            }
            _ => None,
        })
        .collect()
}

fn bend(channel: u8, amount: f32) -> AcousticEvent {
    AcousticEvent::Bend { channel, amount }
}

fn ratio(semitones: f32) -> f32 {
    (semitones / 12.0).exp2()
}

#[test]
fn a_bend_moves_the_notes_of_its_channel_and_later_notes_start_bent() {
    let mut e = engine(&steel6(), 1);
    let other = Note { channel: 3, key: 45, note_id: None };
    let on_3 = AcousticEvent::NoteOn {
        note: other,
        velocity: 0.8,
        course: None,
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    };
    let events = [
        (0, on_course(40, 0)),
        (0, on_3),
        (100, bend(0, 1.0)),
        (200, on_course(64, 5)),
        (300, bend(0, -0.5)),
    ];
    play(&mut e, &events, 400, &[64]);
    assert_eq!(
        wave_speeds(&e),
        [
            (0, 0, 1.0, 0),
            (0, 1, 1.0, 0),
            // Full bend at the default range of two semitones: only channel 0's string moves,
            // gliding over one control step.
            (100, 0, ratio(2.0), 16),
            // A note struck while the wheel is up starts bent, with no glide.
            (200, 5, ratio(2.0), 0),
            (300, 0, ratio(-1.0), 16),
            (300, 5, ratio(-1.0), 16),
        ]
    );
    assert_eq!(e.counters(), RenderCounters::default());
    assert_eq!(e.diagnostics().unsupported, 0);
}

#[test]
fn a_new_bend_range_applies_from_the_next_bend_event() {
    let mut e = engine(&steel6(), 1);
    let mut buf = [0.0f32; 64];
    let mut block =
        |e: &mut Fake, changes: &[Timed<ControlChange>], events: &[Timed<AcousticEvent>]| {
            let out = OutputBuses { main: Main::Mono(&mut buf), mic: None, piezo: None };
            e.render(Transport::default(), changes, events, out).unwrap();
        };
    let at_0 = |event| Timed { offset_samples: 0, event };
    block(&mut e, &[], &[at_0(on_course(40, 0)), at_0(bend(0, 1.0))]);
    let range = Timed {
        offset_samples: 0,
        event: ControlChange { control: Control::BendRange, target: 12.0, duration_samples: 0 },
    };
    block(&mut e, &[range], &[]);
    block(&mut e, &[], &[at_0(bend(0, 1.0))]);
    let ratios: Vec<f32> = wave_speeds(&e).iter().map(|w| w.2).collect();
    // The strike, the bend that follows it on the same sample, then the bend at the new range.
    assert_eq!(ratios, [1.0, ratio(2.0), ratio(12.0)], "the range change alone moves nothing");
}

#[test]
fn note_tuning_reaches_its_note_adds_to_the_bend_and_is_clamped_and_counted() {
    let mut e = engine(&steel6(), 1);
    let tune =
        |key: u8, semitones| AcousticEvent::NoteTuning { target: note(key).into(), semitones };
    let events = [
        (0, on_course(40, 0)),
        (0, on_course(45, 1)),
        (10, tune(45, 0.5)),
        (20, bend(0, 1.0)),
        (30, tune(45, 30.0)),
        (40, tune(99, 1.0)), // nothing held on that key
        // A new attack on the course starts with no tuning of its own.
        (50, off(45)),
        (60, on_course(46, 1)),
    ];
    play(&mut e, &events, 100, &[64]);
    assert_eq!(
        wave_speeds(&e),
        [
            (0, 0, 1.0, 0),
            (0, 1, 1.0, 0),
            (10, 1, ratio(0.5), 16),
            (20, 0, ratio(2.0), 16),
            (20, 1, ratio(2.5), 16),
            (30, 1, 4.0, 16),
            (60, 1, ratio(2.0), 0),
        ]
    );
    assert_eq!(e.counters().pitch_clamps, 1);
}

#[test]
fn a_selector_tunes_every_match_and_the_pair_detune_is_added_on_the_second_member() {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    controls.set(Control::PairDetuneCents, 6.0);
    let mut e: Fake = Engine::prepare(&steel12(), 48_000.0, 64, controls, 1).unwrap();
    let all = NoteTarget::Matching { channel: Some(0), key: None, note_id: None };
    let events = [
        (0, on_course(40, 0)),
        (0, on_course(45, 1)),
        (200, AcousticEvent::NoteTuning { target: all, semitones: -1.0 }),
    ];
    play(&mut e, &events, 300, &[64]);
    let detuned = ratio(0.06);
    assert_eq!(
        wave_speeds(&e),
        [
            (0, 0, 1.0, 0),
            (0, 2, 1.0, 0),
            (96, 1, detuned, 0),
            (96, 3, detuned, 0),
            (200, 0, ratio(-1.0), 16),
            (200, 1, ratio(-0.94), 16),
            (200, 2, ratio(-1.0), 16),
            (200, 3, ratio(-0.94), 16),
        ]
    );
}

#[test]
fn bends_and_tuning_are_identical_for_every_block_cut() {
    let mut events = vec![(0, cc(64, 127))];
    events.extend(E_MAJOR.iter().map(|&k| (0, on(k, Stroke::Down))));
    for i in 0..200u64 {
        let amount = ((i as f32) * 0.37).sin();
        events.push((100 + i * 13, bend(0, amount)));
        if i % 7 == 0 {
            let target = note(E_MAJOR[(i % 6) as usize]).into();
            events.push((
                100 + i * 13,
                AcousticEvent::NoteTuning { target, semitones: amount * 3.0 },
            ));
        }
    }
    events.sort_by_key(|e| e.0);
    let run = |sizes: &[usize]| {
        let mut e = engine(&steel12(), 1);
        let audio = play(&mut e, &events, 3000, sizes);
        assert!(!e.bank().log_overflowed);
        (audio, e.bank().log.clone(), e.counters())
    };
    let reference = run(&[1]);
    assert!(
        reference.1.iter().filter(|(_, c)| matches!(c, BankCall::WaveSpeed { .. })).count() > 2000
    );
    for sizes in [&[64][..], &[512], &[7, 1, 300, 64, 65, 2, 129]] {
        assert!(reference == run(sizes), "host blocks {sizes:?} changed the result");
    }
}

/// Pressure is damping (brief): it damps the course of the held note it targets and nothing
/// else, and the release still applies the release damping.
#[test]
fn pressure_damps_the_held_note_it_targets() {
    let mut e = engine(&steel12(), 1);
    let press = |key: u8, amount| AcousticEvent::Pressure { target: note(key).into(), amount };
    let events = [
        (0, on_course(40, 0)),
        (0, on_course(45, 1)),
        (200, press(45, 0.3)),
        (300, press(45, 0.0)),
        (400, press(99, 1.0)), // nothing held on that key
        (500, off(45)),
        (600, press(45, 1.0)), // released: no longer a target
    ];
    play(&mut e, &events, 700, &[64]);
    let after_strikes: Vec<_> = dampings(&e).into_iter().filter(|d| d.0 >= 200).collect();
    assert_eq!(after_strikes, [(200, 2, 0.3), (200, 3, 0.3), (500, 2, 0.5), (500, 3, 0.5)]);
    // Pressure back at zero lets the course ring again.
    let lifted = e.bank().log.iter().filter(|(t, c)| {
        *t == 300 && matches!(c, BankCall::Damping { member: 2 | 3, amount } if *amount == 0.0)
    });
    assert_eq!(lifted.count(), 2);
    assert_eq!(e.diagnostics().unsupported, 0);
}

/// Codex: pressure between the two members of a pair reaches the partner when it strikes; a
/// retake clears it; another channel's note is not a target.
#[test]
fn pressure_follows_the_pair_is_cleared_by_a_retake_and_stays_on_its_channel() {
    let all_dampings = |e: &Fake| -> Vec<(u64, u8, f32)> {
        e.bank()
            .log
            .iter()
            .filter_map(|(t, c)| match c {
                BankCall::Damping { member, amount } => Some((*t, *member, *amount)),
                _ => None,
            })
            .collect()
    };
    let press = |channel: u8, key: u8, amount| AcousticEvent::Pressure {
        target: Note { channel, key, note_id: None }.into(),
        amount,
    };
    let mut e = engine(&steel12(), 1);
    let events = [
        (0, cc(64, 127)),
        (0, on_course(40, 0)),
        // Between the first member (0) and its partner (96).
        (40, press(0, 40, 0.6)),
        // The same key number on another channel holds nothing.
        (50, press(5, 40, 1.0)),
        // A second attack on the course: the pressure of the old note is gone.
        (300, on_course(41, 0)),
    ];
    play(&mut e, &events, 500, &[64]);
    assert_eq!(
        all_dampings(&e),
        [
            (0, 0, 0.0),
            (40, 0, 0.6),
            (40, 1, 0.6),
            (96, 1, 0.6), // the partner strikes already pressed
            (300, 0, 0.0),
            (396, 1, 0.0),
        ]
    );
    assert_eq!(excites(&e), [(0, 0), (96, 1), (300, 0), (396, 1)]);
}

/// Codex's probe at the first pressure commit, kept under its name: pressure applied between
/// the two members of a pair is still on the partner after it strikes.
#[test]
fn codex_pressure_between_pair_members() {
    let mut e = engine(&steel12(), 1);
    let events = [
        (0, on_course(40, 0)),
        (48, AcousticEvent::Pressure { target: note(40).into(), amount: 0.75 }),
    ];
    play(&mut e, &events, 128, &[64]);
    assert_eq!(excites(&e), [(0, 0), (96, 1)]);
    let mut last = [None; 2];
    for (_, call) in &e.bank().log {
        if let BankCall::Damping { member, amount } = call {
            last[usize::from(*member)] = Some(*amount);
        }
    }
    assert_eq!(last, [Some(0.75); 2]);
}

// --- Control ramps ---

fn ramp(control: Control, target: f32, duration_samples: u32) -> ControlChange {
    ControlChange { control, target, duration_samples }
}

/// Renders `frames` in blocks of `sizes` with control changes at absolute samples, and returns
/// `(sample, value)` of `watch` at every block edge where the value had changed.
fn run_ramps(
    e: &mut Fake,
    changes: &[(u64, ControlChange)],
    frames: u64,
    sizes: &[usize],
    watch: Control,
) -> Vec<(u64, f32)> {
    let mut seen = vec![(0, e.controls().get(watch))];
    let (mut at, mut turn) = (0u64, 0);
    let mut buf = vec![0.0f32; 8192];
    while at < frames {
        let n = (sizes[turn % sizes.len()] as u64).min(frames - at) as usize;
        turn += 1;
        let timed: Vec<Timed<ControlChange>> = changes
            .iter()
            .filter(|(t, _)| *t >= at && *t < at + n as u64)
            .map(|(t, c)| Timed { offset_samples: (*t - at) as u32, event: *c })
            .collect();
        let out = OutputBuses { main: Main::Mono(&mut buf[..n]), mic: None, piezo: None };
        e.render(Transport::default(), &timed, &[], out).unwrap();
        at += n as u64;
        let value = e.controls().get(watch);
        if seen.last().unwrap().1 != value {
            seen.push((at, value));
        }
    }
    seen
}

#[test]
fn a_ramp_moves_on_the_control_grid_and_lands_on_its_target() {
    let mut e = engine(&steel6(), 1);
    // Gain from its default of -6 dB to -8 dB over 40 samples, starting at sample 5: steps at
    // 21 and 37, the target at 45.
    let changes = [(5, ramp(Control::GainDb, -8.0, 40))];
    let seen = run_ramps(&mut e, &changes, 64, &[1], Control::GainDb);
    assert_eq!(seen, [(0, -6.0), (21, -6.8), (37, -7.6), (45, -8.0)]);
    assert_eq!(e.diagnostics().unsupported, 0);
    assert_eq!(e.counters(), RenderCounters::default());
}

#[test]
fn a_ramp_runs_across_blocks_and_a_new_change_starts_from_where_it_is() {
    let mut e = engine(&steel6(), 1);
    let changes = [
        (0, ramp(Control::GainDb, -12.0, 96)),
        // Half-way: the value is -9. A step ends the ramp; a later ramp starts from the step.
        (48, ramp(Control::GainDb, -3.0, 0)),
        (64, ramp(Control::GainDb, -4.0, 32)),
    ];
    let seen = run_ramps(&mut e, &changes, 128, &[16], Control::GainDb);
    assert_eq!(
        seen,
        [(0, -6.0), (16, -7.0), (32, -8.0), (48, -9.0), (64, -3.0), (80, -3.5), (96, -4.0)],
        "the value is read after each 16-sample block"
    );
}

#[test]
fn a_ramp_is_clamped_refuses_nonfinite_targets_and_steps_discrete_controls() {
    let mut e = engine(&steel6(), 1);
    let changes = [
        (0, ramp(Control::BendRange, 7.0, 4800)), // discrete: steps
        (0, ramp(Control::GainDb, f32::NAN, 100)),
        (0, ramp(Control::PiezoMix, 9.0, 32)), // clamped to 1
    ];
    run_ramps(&mut e, &changes, 64, &[64], Control::PiezoMix);
    assert_eq!(e.controls().get(Control::BendRange), 7.0);
    assert_eq!(e.controls().get(Control::GainDb), -6.0, "the default is kept");
    assert_eq!(e.controls().get(Control::PiezoMix), 1.0);
    assert_eq!(e.counters().invalid, 1);
}

#[test]
fn a_reference_pitch_ramp_retunes_the_bank_step_by_step() {
    let mut e = engine(&steel6(), 1);
    let changes = [(0, ramp(Control::ReferenceHz, 444.0, 64))];
    run_ramps(&mut e, &changes, 100, &[7, 64, 3], Control::ReferenceHz);
    let calls: Vec<(u64, f32)> = e
        .bank()
        .log
        .iter()
        .filter_map(|(t, c)| match c {
            BankCall::ReferenceHz(hz) => Some((*t, *hz)),
            _ => None,
        })
        .collect();
    // The first call is prepare's.
    assert_eq!(calls, [(0, 440.0), (16, 441.0), (32, 442.0), (48, 443.0), (64, 444.0)]);
}

#[test]
fn ramps_are_identical_for_every_block_cut() {
    let mut events = vec![(0, cc(64, 127))];
    events.extend(E_MAJOR.iter().map(|&k| (0, on(k, Stroke::Down))));
    events.extend(E_MAJOR.iter().map(|&k| (700, on(k, Stroke::Up))));
    let changes = [
        (3u64, ramp(Control::GainDb, -9.0, 1000)),
        (3, ramp(Control::PiezoMix, 0.2, 333)),
        (130, ramp(Control::PluckPosM, 0.05, 700)),
        (400, ramp(Control::ReferenceHz, 432.0, 517)),
        (650, ramp(Control::GainDb, 3.0, 90)),
    ];
    let run = |sizes: &[usize]| {
        let mut e = engine(&steel12(), 1);
        let (mut at, mut turn, frames) = (0u64, 0, 1500u64);
        let mut audio = Vec::new();
        let mut buf = vec![0.0f32; 8192];
        while at < frames {
            let n = (sizes[turn % sizes.len()] as u64).min(frames - at) as usize;
            turn += 1;
            let inside = |t: u64| t >= at && t < at + n as u64;
            let c: Vec<_> = changes
                .iter()
                .filter(|(t, _)| inside(*t))
                .map(|(t, c)| Timed { offset_samples: (*t - at) as u32, event: *c })
                .collect();
            let ev: Vec<_> = events
                .iter()
                .filter(|(t, _)| inside(*t))
                .map(|(t, e)| Timed { offset_samples: (*t - at) as u32, event: *e })
                .collect();
            let out = OutputBuses { main: Main::Mono(&mut buf[..n]), mic: None, piezo: None };
            e.render(Transport::default(), &c, &ev, out).unwrap();
            audio.extend_from_slice(&buf[..n]);
            at += n as u64;
        }
        assert!(!e.bank().log_overflowed);
        (audio, e.bank().log.clone(), e.counters(), e.controls())
    };
    let reference = run(&[1]);
    for sizes in [&[64][..], &[512], &[7, 1, 300, 64, 65, 2, 129]] {
        assert!(reference == run(sizes), "host blocks {sizes:?} changed the result");
    }
}

/// Codex: a ramp replaced on one of its grid steps, or on its last sample, starts from the
/// same value for every block size.
#[test]
fn codex_ramp_replacement_on_grid_and_at_endpoint() {
    for at in [32, 64] {
        let run = |sizes: &[usize]| {
            let mut e = engine(&steel6(), 1);
            let changes =
                [(0, ramp(Control::GainDb, -14., 64)), (at, ramp(Control::GainDb, 0., 32))];
            run_ramps(&mut e, &changes, at + 16, sizes, Control::GainDb);
            e.controls().get(Control::GainDb)
        };
        assert_eq!(run(&[128]), run(&[1]), "at {at}");
        assert_eq!(run(&[128]), (-6. - at as f32 / 8.) * 0.5);
    }
}

/// Codex: a reset keeps the value a ramp had reached and stops the ramp.
#[test]
fn codex_ramp_reset_keeps_current_value() {
    let mut e = engine(&steel6(), 1);
    run_ramps(&mut e, &[(0, ramp(Control::GainDb, -14., 64))], 32, &[64], Control::GainDb);
    assert_eq!(e.controls().get(Control::GainDb), -10.);
    e.reset();
    assert_eq!(e.controls().get(Control::GainDb), -10.);
    run_ramps(&mut e, &[], 64, &[64], Control::GainDb);
    assert_eq!(e.controls().get(Control::GainDb), -10., "the ramp does not resume");
}

// --- Velocity to strike strength ---

/// `(member, strength)` of every strike.
fn strengths(e: &Fake) -> Vec<(u8, f32)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(_, call)| match call {
            BankCall::Excite { member, excitation } => Some((*member, excitation.strength)),
            _ => None,
        })
        .collect()
}

fn on_at(key: u8, course: u8, velocity: f32) -> AcousticEvent {
    AcousticEvent::NoteOn {
        note: note(key),
        velocity,
        course: Some(CourseIndex(course)),
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    }
}

fn with_exponent(mut def: AcousticDef, exponent: f32) -> AcousticDef {
    def.velocity_exponent = exponent;
    def
}

#[test]
fn strike_strength_is_velocity_to_the_models_exponent() {
    // Velocities 55 and 90 of 127, the held-out dynamics, and full velocity.
    let (mp, f) = (55.0 / 127.0, 90.0 / 127.0);
    for exponent in [0.5f32, 1.0, 1.35, 1.67, 3.0] {
        let mut e = engine(&with_exponent(steel6(), exponent), 1);
        let events = [(0, on_at(40, 0, mp)), (0, on_at(45, 1, f)), (0, on_at(50, 2, 1.0))];
        play(&mut e, &events, 64, &[64]);
        let got = strengths(&e);
        assert_eq!(got.len(), 3);
        for ((_, strength), velocity) in got.iter().zip([mp, f, 1.0f32]) {
            let want = velocity.powf(exponent);
            assert!((strength - want).abs() <= 1e-6, "{exponent}: {strength} against {want}");
        }
        // The rise from mp to f in dB is the exponent times the linear rise, on a linear bank.
        let rise_db = 20.0 * (got[1].1 / got[0].1).log10();
        let linear_db = 20.0 * (f / mp).log10();
        assert!((rise_db - exponent * linear_db).abs() < 1e-3, "{exponent}: {rise_db} dB");
        assert_eq!(got[2].1, 1.0, "full velocity is full strength");
    }
}

#[test]
fn the_neutral_exponent_leaves_every_bank_call_and_sample_as_it_was() {
    let mut events = vec![(0, cc(64, 127))];
    events.extend(
        E_MAJOR
            .iter()
            .enumerate()
            .map(|(i, &k)| (i as u64 * 7, on_at(k, i as u8, 0.31 + 0.1 * i as f32))),
    );
    let run = |def: AcousticDef| {
        let mut e = engine(&def, 1);
        let audio = play(&mut e, &events, 600, &[64]);
        (audio, e.bank().log.clone())
    };
    let neutral = run(with_exponent(steel12(), 1.0));
    let velocities: Vec<f32> = (0..6).map(|i| 0.31 + 0.1 * i as f32).collect();
    let struck: Vec<f32> = neutral
        .1
        .iter()
        .filter_map(|(_, c)| match c {
            BankCall::Excite { excitation, .. } => Some(excitation.strength),
            _ => None,
        })
        .collect();
    // Both members of each pair take the played velocity, bit for bit.
    assert_eq!(struck.len(), 12);
    for strength in &struck {
        assert!(velocities.contains(strength), "{strength}");
    }
    // A curved model differs only in strength: the same calls at the same samples.
    let curved = run(with_exponent(steel12(), 1.4));
    assert_eq!(neutral.1.len(), curved.1.len());
    for ((ta, a), (tb, b)) in neutral.1.iter().zip(&curved.1) {
        assert_eq!(ta, tb);
        match (a, b) {
            (
                BankCall::Excite { member: ma, excitation: xa },
                BankCall::Excite { member: mb, excitation: xb },
            ) => {
                assert_eq!(ma, mb);
                assert!(xb.strength < xa.strength);
                assert_eq!(
                    (xa.position_m, xa.kind, xa.upstroke),
                    (xb.position_m, xb.kind, xb.upstroke)
                );
            }
            _ => assert_eq!(a, b),
        }
    }
}

#[test]
fn a_triggered_stroke_and_every_block_cut_use_the_same_curve() {
    let def = with_exponent(steel6(), 1.5);
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    controls.set(Control::StrumMode, 1.0);
    let events: Vec<(u64, AcousticEvent)> = E_MAJOR
        .iter()
        .map(|&k| {
            (
                0u64,
                AcousticEvent::NoteOn {
                    note: note(k),
                    velocity: 0.5,
                    course: None,
                    stroke: Stroke::Down,
                    gesture: Gesture::Pick,
                },
            )
        })
        .chain([(10, AcousticEvent::Strum { stroke: Stroke::Down })])
        .collect();
    let run = |sizes: &[usize]| {
        let mut e: Fake = Engine::prepare(&def, 48_000.0, 64, controls, 1).unwrap();
        let audio = play(&mut e, &events, 3000, sizes);
        (audio, e.bank().log.clone())
    };
    let reference = run(&[1]);
    let struck: Vec<f32> = reference
        .1
        .iter()
        .filter_map(|(_, c)| match c {
            BankCall::Excite { excitation, .. } => Some(excitation.strength),
            _ => None,
        })
        .collect();
    assert_eq!(struck.len(), 6);
    // The ledger keeps velocity in sixteen bits, so the swept strength is the curve of that.
    for strength in struck {
        assert!((strength - 0.5f32.powf(1.5)).abs() < 1e-4, "{strength}");
    }
    for sizes in [&[64][..], &[7, 1, 300, 64, 65, 2, 129]] {
        assert!(reference == run(sizes), "host blocks {sizes:?} changed the result");
    }
}

// --- Palm mute ---

/// `(sample, member, amount, position in metres)` of every palm mute call.
fn palms(e: &Fake) -> Vec<(u64, u8, f32, f32)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(t, c)| match c {
            BankCall::PalmMute { member, amount, position_m } => {
                Some((*t, *member, *amount, *position_m))
            }
            _ => None,
        })
        .collect()
}

fn palm(target: f32, duration_samples: u32) -> ControlChange {
    ControlChange { control: Control::PalmMute, target, duration_samples }
}

#[test]
fn the_palm_control_reaches_every_string_when_it_changes() {
    let mut e = engine(&steel12(), 1);
    run_ramps(&mut e, &[], 64, &[64], Control::PalmMute);
    assert!(palms(&e).is_empty(), "nothing is sent for a palm that was never laid");
    run_ramps(&mut e, &[(100, palm(0.7, 0))], 200, &[64], Control::PalmMute);
    let got = palms(&e);
    // All twelve strings at the sample of the change, at the same place.
    let mut members: Vec<u8> = got.iter().map(|g| g.1).collect();
    members.sort_unstable();
    assert_eq!(members, (0..12).collect::<Vec<u8>>());
    for (at, _, amount, position_m) in got {
        // The engine had already run 64 samples when the change arrived 100 samples later.
        assert_eq!((at, amount, position_m), (164, 0.7, PALM_POSITION_M));
    }
}

#[test]
fn a_palm_ramp_moves_all_strings_on_the_grid_and_ends_on_the_target() {
    let run = |sizes: &[usize]| {
        let mut e = engine(&steel6(), 1);
        run_ramps(&mut e, &[(5, palm(1.0, 64))], 200, sizes, Control::PalmMute);
        palms(&e)
    };
    let got = run(&[1]);
    // Steps at 16, 32 and 48 samples after the start and the exact target at 64, six strings each.
    let steps: Vec<(u64, f32)> = got.iter().filter(|g| g.1 == 0).map(|g| (g.0, g.2)).collect();
    assert_eq!(steps, [(21, 0.25), (37, 0.5), (53, 0.75), (69, 1.0)]);
    assert_eq!(got.len(), 4 * 6);
    for sizes in [&[64][..], &[7, 1, 300, 64, 65, 2, 129]] {
        assert_eq!(got, run(sizes), "host blocks {sizes:?} changed the result");
    }
}

#[test]
fn a_palm_out_of_range_is_clamped_and_a_non_finite_one_is_refused() {
    let mut e = engine(&steel6(), 1);
    let changes = [(0, palm(3.0, 0)), (10, palm(f32::NAN, 0)), (20, palm(-1.0, 0))];
    run_ramps(&mut e, &changes, 64, &[64], Control::PalmMute);
    let firsts: Vec<(u64, f32)> =
        palms(&e).iter().filter(|g| g.1 == 0).map(|g| (g.0, g.2)).collect();
    assert_eq!(firsts, [(0, 1.0), (20, 0.0)]);
    assert_eq!(e.counters().invalid, 1);
}

#[test]
fn a_palm_set_before_playing_is_laid_at_prepare_and_again_after_reset() {
    let mut controls = Controls::default();
    controls.set(Control::PalmMute, 0.4);
    let mut e: Fake = Engine::prepare(&steel6(), 48_000.0, 64, controls, 1).unwrap();
    let laid = |e: &Fake| palms(e).iter().map(|g| (g.1, g.2)).collect::<Vec<_>>();
    let all: Vec<(u8, f32)> = (0..6).map(|m| (m, 0.4)).collect();
    assert_eq!(laid(&e), all);
    run_ramps(&mut e, &[], 64, &[64], Control::PalmMute);
    e.reset();
    // The stand-in bank clears its log on reset, so these are the calls made after it.
    assert_eq!(laid(&e), all);
    assert_eq!(e.controls().get(Control::PalmMute), 0.4);
}

#[test]
fn palm_and_pressure_are_separate_states() {
    let mut e = engine(&steel6(), 1);
    let press = AcousticEvent::Pressure { target: note(40).into(), amount: 0.8 };
    play(&mut e, &[(0, on_course(40, 0)), (10, press)], 64, &[64]);
    assert!(palms(&e).is_empty(), "pressure never lays the palm");
    run_ramps(&mut e, &[(0, palm(0.5, 0))], 64, &[64], Control::PalmMute);
    // The palm arrives without touching the damping the pressure set.
    let after: Vec<&(u64, BankCall)> = e.bank().log.iter().filter(|(t, _)| *t >= 64).collect();
    assert_eq!(after.len(), 6);
    assert!(after.iter().all(|(_, c)| matches!(c, BankCall::PalmMute { .. })));
}

// --- Natural harmonics ---

fn harmonic(key: u8, course: Option<u8>) -> AcousticEvent {
    AcousticEvent::NoteOn {
        note: note(key),
        velocity: 0.8,
        course: course.map(CourseIndex),
        stroke: Stroke::Down,
        gesture: Gesture::Harmonic,
    }
}

/// `(sample, member, node fraction)` of every harmonic touch.
fn touches(e: &Fake) -> Vec<(u64, u8, f32)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(t, c)| match c {
            BankCall::Harmonic { member, node_frac, amount, hold_ms } => {
                assert_eq!((*amount, *hold_ms), (HARMONIC_TOUCH, HARMONIC_HOLD_MS));
                Some((*t, *member, *node_frac))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_harmonic_leaves_the_string_open_and_touches_the_node_before_the_strike() {
    let mut e = engine(&steel6(), 1);
    // E4 as a harmonic is partial 3 of the fifth string; B3 is partial 3 of the sixth.
    play(&mut e, &[(0, harmonic(64, None)), (20, harmonic(59, None))], 64, &[64]);
    assert_eq!(touches(&e), [(0, 1, 1.0 / 3.0), (20, 0, 1.0 / 3.0)]);
    assert_eq!(stops(&e), [(1, 0.0), (0, 0.0)]);
    // Bank order for one strike: retake, stop, wave speed, damping, touch, excite.
    let first: Vec<&BankCall> =
        e.bank().log.iter().filter(|(t, _)| *t == 0).map(|(_, c)| c).collect();
    let order: Vec<u8> = first
        .iter()
        .filter(|c| !matches!(c, BankCall::ReferenceHz(_)))
        .map(|c| match c {
            BankCall::Retake { .. } => 0,
            BankCall::Stop { .. } => 1,
            BankCall::WaveSpeed { .. } => 2,
            BankCall::Damping { .. } => 3,
            BankCall::Harmonic { .. } => 4,
            BankCall::Excite { .. } => 5,
            _ => 9,
        })
        .collect();
    assert_eq!(order, [0, 1, 2, 3, 4, 5]);
}

#[test]
fn each_partial_is_touched_at_one_over_its_number() {
    for (key, partial) in [(52u8, 2u8), (59, 3), (64, 4), (68, 5)] {
        let mut e = engine(&steel6(), 1);
        play(&mut e, &[(0, harmonic(key, Some(0)))], 64, &[64]);
        assert_eq!(touches(&e), [(0, 0, 1.0 / f32::from(partial))], "key {key}");
    }
}

#[test]
fn a_harmonic_no_open_string_can_sound_is_silent_and_counted() {
    let mut e = engine(&steel6(), 1);
    play(&mut e, &[(0, harmonic(53, None)), (5, harmonic(52, Some(1)))], 64, &[64]);
    assert!(excites(&e).is_empty(), "never played as an ordinary note");
    assert!(touches(&e).is_empty());
    assert_eq!(e.counters().unplaced, 2);
}

#[test]
fn both_strings_of_a_pair_are_touched_each_at_its_own_strike() {
    let mut e = engine(&steel12(), 1);
    // E3 = 52 is the octave harmonic of the sixth course, whose fundamental string is E2.
    play(&mut e, &[(0, harmonic(52, None))], 400, &[64]);
    let struck = excites(&e);
    assert_eq!(struck.len(), 2);
    let pair_samples = 96; // 2 ms at 48 kHz, the default pair delay
    assert_eq!(struck[1].0 - struck[0].0, pair_samples);
    // Same fraction on both, each on the sample its own string is struck.
    let touched = touches(&e);
    assert_eq!(touched.len(), 2);
    for (touch, strike) in touched.iter().zip(&struck) {
        assert_eq!((touch.0, touch.1, touch.2), (strike.0, strike.1, 0.5));
    }
}

#[test]
fn an_ordinary_note_after_a_harmonic_is_retaken_and_not_touched() {
    let mut e = engine(&steel6(), 1);
    // The harmonic on the sixth string, then an ordinary E2 on the same string well inside
    // the hold of the touch.
    play(&mut e, &[(0, harmonic(52, None)), (480, on_course(40, 0))], 600, &[64]);
    assert_eq!(touches(&e), [(0, 0, 0.5)]);
    // The second strike begins with the retake that lifts the finger in the bank.
    let second: Vec<&BankCall> =
        e.bank().log.iter().filter(|(t, _)| *t == 480).map(|(_, c)| c).collect();
    assert!(matches!(second[0], BankCall::Retake { member: 0, .. }));
    assert!(second.iter().all(|c| !matches!(c, BankCall::Harmonic { .. })));
}

#[test]
fn a_capo_moves_the_harmonic_with_the_string() {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    controls.set(Control::Capo, 2.0);
    let mut e: Fake = Engine::prepare(&steel6(), 48_000.0, 64, controls, 1).unwrap();
    play(&mut e, &[(0, harmonic(54, None)), (10, harmonic(52, None))], 64, &[64]);
    // F#3 over the capoed sixth string: stopped at the capo, touched at the middle of what
    // is left. The uncapoed E3 harmonic no longer exists.
    assert_eq!(stops(&e), [(0, 2.0)]);
    assert_eq!(touches(&e), [(0, 0, 0.5)]);
    assert_eq!(e.counters().unplaced, 1);
}

#[test]
fn a_triggered_stroke_sweeps_harmonics_and_every_block_cut_agrees() {
    let events = [
        (0, harmonic(52, None)),
        (0, harmonic(57, None)),
        (0, harmonic(62, None)),
        (10, strum(Stroke::Down)),
        (2000, harmonic(64, None)),
        (2000, strum(Stroke::Up)),
    ];
    let run = |sizes: &[usize]| {
        let mut e = triggered(&steel6());
        let audio = play(&mut e, &events, 4000, sizes);
        (audio, e.bank().log.clone())
    };
    let reference = run(&[1]);
    let touched: Vec<(u8, f32)> = reference
        .1
        .iter()
        .filter_map(|(_, c)| match c {
            BankCall::Harmonic { member, node_frac, .. } => Some((*member, *node_frac)),
            _ => None,
        })
        .collect();
    // The first stroke sweeps the three octave harmonics bass first. The second sweeps all
    // four held keys treble first; E4 is partial 3 of the fifth string, so the A3 harmonic
    // that held it moves or falls silent, and whatever sounds is still a harmonic.
    assert_eq!(&touched[..3], [(0, 0.5), (1, 0.5), (2, 0.5)]);
    assert!(touched.len() > 3);
    let struck = reference.1.iter().filter(|(_, c)| matches!(c, BankCall::Excite { .. })).count();
    assert_eq!(struck, touched.len(), "every strike of a harmonic is touched");
    for sizes in [&[64][..], &[7, 1, 300, 64, 65, 2, 129]] {
        assert!(reference == run(sizes), "host blocks {sizes:?} changed the result");
    }
}

#[test]
fn a_harmonic_is_struck_no_further_out_than_its_first_antinode() {
    let position = |key: u8| {
        let mut e = engine(&steel6(), 1);
        play(&mut e, &[(0, harmonic(key, Some(0)))], 64, &[64]);
        let length_m = AcousticVoiceBank::vibrating_length_m(e.bank(), 0);
        let struck = e.bank().log.iter().find_map(|(_, c)| match c {
            BankCall::Excite { excitation, .. } => Some(excitation.position_m),
            _ => None,
        });
        (struck.unwrap(), length_m)
    };
    let pluck_m = Controls::default().get(Control::PluckPosM);
    // Partial 2: the antinode at a quarter of the string lies beyond the pluck control,
    // which is kept.
    let (struck_m, length_m) = position(52);
    assert!(length_m / 4.0 > pluck_m);
    assert_eq!(struck_m, pluck_m);
    // Partial 5: the control would strike next to the partial's node at a fifth of the
    // string, so the strike moves in to a tenth.
    let (struck_m, length_m) = position(68);
    assert!((pluck_m - length_m / 5.0).abs() < 0.02, "the default sits near the node");
    assert_eq!(struck_m, length_m / 10.0);
    // An ordinary note is struck where the control says.
    let mut e = engine(&steel6(), 1);
    play(&mut e, &[(0, on_course(40, 0))], 64, &[64]);
    assert!(e.bank().log.iter().any(|(_, c)| matches!(
        c,
        BankCall::Excite { excitation, .. } if excitation.position_m == pluck_m
    )));
}

fn with_brightness(mut def: AcousticDef, hardness: f32, octaves: f32) -> AcousticDef {
    def.velocity_hardness = hardness;
    def.velocity_contact_octaves = octaves;
    def
}

fn struck(key: u8, course: u8, velocity: f32, gesture: Gesture) -> AcousticEvent {
    AcousticEvent::NoteOn {
        note: note(key),
        velocity,
        course: Some(CourseIndex(course)),
        stroke: Stroke::Down,
        gesture,
    }
}

/// Stiffness (picks only) and contact time of every strike, in order.
fn strikes(e: &Fake) -> Vec<(Option<f32>, f32)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(_, c)| match c {
            BankCall::Excite { excitation, .. } => Some((
                match excitation.kind {
                    AcousticExcitationKind::Pick { stiffness } => Some(stiffness),
                    _ => None,
                },
                excitation.contact_ms,
            )),
            _ => None,
        })
        .collect()
}

fn one_strike(
    def: &AcousticDef,
    velocity: f32,
    gesture: Gesture,
    hardness: f32,
) -> (Option<f32>, f32) {
    let mut controls = Controls::default();
    controls.set(Control::Hardness, hardness);
    let mut e: Fake = Engine::prepare(def, 48_000.0, 64, controls, 1).unwrap();
    // Key 52 is the octave harmonic of the sixth string and a fretted note on it otherwise.
    play(&mut e, &[(0, struck(52, 0, velocity, gesture))], 64, &[64]);
    let all = strikes(&e);
    assert_eq!(all.len(), 1, "{gesture:?}");
    all[0]
}

#[test]
fn brightness_follows_the_documented_formulas_on_raw_velocity() {
    assert_eq!(BRIGHTNESS_ANCHOR_VELOCITY, 0.60);
    assert_eq!(CONTACT_MS, 1.0);
    // The figures in the contract's README, at the steepest slope.
    // A velocity of zero strikes nothing, so the quietest strike is 1 of 127: 9.56 ms, under
    // the 9.85 ms the formula gives at zero.
    let steepest = with_brightness(steel6(), 1.0, 5.5);
    for (velocity, want_ms) in
        [(1.0f32 / 127.0, 9.56f32), (40.0 / 127.0, 2.96), (110.0 / 127.0, 0.36), (1.0, 0.218)]
    {
        let (_, contact_ms) = one_strike(&steepest, velocity, Gesture::Pick, 0.45);
        assert!((contact_ms / want_ms - 1.0).abs() < 0.01, "{velocity}: {contact_ms} ms");
        assert!((0.1..=10.0).contains(&contact_ms));
    }
    // The model's strength curve does not enter: any exponent gives the same brightness.
    for exponent in [0.5f32, 1.0, 1.62, 3.0] {
        let def = with_exponent(with_brightness(steel6(), 0.3, 3.0), exponent);
        for velocity in [0.2f32, 0.6, 0.9] {
            let d = velocity - 0.60;
            let (stiffness, contact_ms) = one_strike(&def, velocity, Gesture::Pick, 0.45);
            assert!((stiffness.unwrap() - (0.45 + d * 0.3)).abs() < 1e-6, "{exponent} {velocity}");
            assert!((contact_ms - (-d * 3.0).exp2()).abs() < 1e-6, "{exponent} {velocity}");
        }
    }
}

#[test]
fn at_the_anchor_velocity_or_with_zero_slopes_the_strike_is_unchanged() {
    for gesture in
        [Gesture::Pick, Gesture::Finger, Gesture::Thumb, Gesture::Nail, Gesture::Harmonic]
    {
        let plain = one_strike(&steel6(), 0.6, gesture, 0.45);
        assert_eq!(plain.1, 1.0);
        // Zero slopes: every velocity strikes as before.
        for velocity in [1.0f32 / 127.0, 0.3, 1.0] {
            assert_eq!(one_strike(&steel6(), velocity, gesture, 0.45), plain, "{gesture:?}");
        }
        // Any slopes: the anchor velocity strikes as before, exactly.
        assert_eq!(one_strike(&with_brightness(steel6(), 1.0, 5.5), 0.6, gesture, 0.45), plain);
    }
}

#[test]
fn brightness_rises_with_velocity_and_stays_in_range_at_both_ends() {
    let def = with_brightness(steel6(), 1.0, 5.5);
    for hardness in [0.0f32, 0.45, 1.0] {
        let mut last: Option<(f32, f32)> = None;
        for step in 1..=127u8 {
            let velocity = f32::from(step) / 127.0;
            let (stiffness, contact_ms) = one_strike(&def, velocity, Gesture::Pick, hardness);
            let stiffness = stiffness.unwrap();
            assert!((0.0..=1.0).contains(&stiffness), "{hardness} {velocity}: {stiffness}");
            assert!((0.1..=10.0).contains(&contact_ms), "{hardness} {velocity}: {contact_ms}");
            if let Some((s, c)) = last {
                assert!(stiffness >= s && contact_ms < c, "{hardness} {velocity}");
            }
            last = Some((stiffness, contact_ms));
        }
    }
    // The hardness control still moves the pick at every velocity where there is room.
    let soft = one_strike(&def, 0.6, Gesture::Pick, 0.2).0.unwrap();
    let hard = one_strike(&def, 0.6, Gesture::Pick, 0.8).0.unwrap();
    assert!((hard - soft - 0.6).abs() < 1e-6);
}

#[test]
fn each_gesture_takes_only_the_slopes_that_mean_something_for_it() {
    let def = with_brightness(steel6(), 0.5, 4.0);
    let (loud, anchor) = (1.0f32, 0.6f32);
    let shorter = (-(loud - anchor) * 4.0).exp2();
    // Picks and picked harmonics: both slopes.
    for gesture in [Gesture::Pick, Gesture::Harmonic] {
        let (stiffness, contact_ms) = one_strike(&def, loud, gesture, 0.45);
        assert!((stiffness.unwrap() - 0.65).abs() < 1e-6, "{gesture:?}");
        assert!((contact_ms - shorter).abs() < 1e-6, "{gesture:?}");
    }
    // Flesh and nail: contact only; they have no stiffness.
    for gesture in [Gesture::Finger, Gesture::Thumb, Gesture::Nail] {
        let (stiffness, contact_ms) = one_strike(&def, loud, gesture, 0.45);
        assert_eq!(stiffness, None, "{gesture:?}");
        assert!((contact_ms - shorter).abs() < 1e-6, "{gesture:?}");
    }
    // Taps, hammers and dead notes keep their strike.
    for gesture in [Gesture::StringTap, Gesture::Hammer, Gesture::Dead] {
        for velocity in [0.1f32, 1.0] {
            assert_eq!(one_strike(&def, velocity, gesture, 0.45), (None, 1.0), "{gesture:?}");
        }
    }
}

#[test]
fn a_bright_harmonic_keeps_its_touch_and_its_strike_position() {
    let position = |def: &AcousticDef, key: u8, velocity: f32| {
        let mut e = engine(def, 1);
        play(&mut e, &[(0, struck(key, 0, velocity, Gesture::Harmonic))], 64, &[64]);
        let length_m = AcousticVoiceBank::vibrating_length_m(e.bank(), 0);
        let touch = e.bank().log.iter().find_map(|(_, c)| match c {
            BankCall::Harmonic { node_frac, .. } => Some(*node_frac),
            _ => None,
        });
        let struck_m = e.bank().log.iter().find_map(|(_, c)| match c {
            BankCall::Excite { excitation, .. } => Some(excitation.position_m),
            _ => None,
        });
        (touch.unwrap(), struck_m.unwrap(), length_m)
    };
    let bright = with_brightness(steel6(), 1.0, 5.5);
    for velocity in [0.1f32, 1.0] {
        // Partial 5 of the sixth string: touched at a fifth, struck at a tenth.
        let (touch, struck_m, length_m) = position(&bright, 68, velocity);
        assert_eq!(touch, 0.2);
        assert_eq!(struck_m, length_m / 10.0);
        assert_eq!(position(&steel6(), 68, velocity), (touch, struck_m, length_m));
    }
}

/// From GLM's review: in a triggered stroke a held note keeps its course, so a harmonic whose
/// only course is taken is silent and counted. It is not moved to an ordinary note and does
/// not push the held note off its string.
#[test]
fn a_harmonic_does_not_take_the_course_of_a_held_note_in_a_stroke() {
    let mut e = triggered(&steel6());
    // The open sixth string is held and strummed. E3 as a harmonic can only be made on it.
    let events = [
        (0, on(40, Stroke::Down)),
        (10, strum(Stroke::Down)),
        (2000, harmonic(52, None)),
        (2010, strum(Stroke::Down)),
    ];
    play(&mut e, &events, 4000, &[64]);
    assert_eq!(e.counters().unplaced, 1);
    let log = &e.bank().log;
    assert!(!log.iter().any(|(_, c)| matches!(c, BankCall::Harmonic { .. })));
    let strikes: Vec<u8> = log
        .iter()
        .filter_map(|(_, c)| match c {
            BankCall::Excite { member, .. } => Some(*member),
            _ => None,
        })
        .collect();
    assert_eq!(strikes, [0, 0], "the held note is struck in both strokes, on its string");
}

// ---- Seeded variation between strikes ----

fn varied(def: &AcousticDef, amount: f32, seed: u64) -> Fake {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    controls.set(Control::Variation, amount);
    Engine::prepare(def, 48_000.0, 64, controls, seed).unwrap()
}

/// Member, strength, position and pick stiffness of every strike, in order.
fn strike_values(e: &Fake) -> Vec<(u8, f32, f32, f32)> {
    e.bank()
        .log
        .iter()
        .filter_map(|(_, c)| match c {
            BankCall::Excite { member, excitation } => Some((
                *member,
                excitation.strength,
                excitation.position_m,
                match excitation.kind {
                    AcousticExcitationKind::Pick { stiffness } => stiffness,
                    _ => f32::NAN,
                },
            )),
            _ => None,
        })
        .collect()
}

/// One key on the sixth course struck every 480 samples and released before the next strike,
/// so the ledger never fills.
fn restruck(count: u64, key: u8, velocity: f32, gesture: Gesture) -> Vec<(u64, AcousticEvent)> {
    (0..count)
        .flat_map(|i| {
            let off = AcousticEvent::NoteOff {
                target: NoteTarget::Oldest { channel: 0, key },
                velocity: 0.0,
            };
            [(i * 480, struck(key, 0, velocity, gesture)), (i * 480 + 400, off)]
        })
        .collect()
}

/// The open sixth string picked at velocity 0.6.
fn repeated(count: u64) -> Vec<(u64, AcousticEvent)> {
    restruck(count, 40, 0.6, Gesture::Pick)
}

#[test]
fn variation_off_is_the_plain_strike_for_every_seed() {
    let events = repeated(50);
    let plain: Vec<_> = {
        let mut e = varied(&steel6(), 0.0, 1);
        play(&mut e, &events, 50 * 480, &[64]);
        e.bank().log.clone()
    };
    for seed in [2u64, 67, u64::MAX] {
        let mut e = varied(&steel6(), 0.0, seed);
        play(&mut e, &events, 50 * 480, &[64]);
        assert!(e.bank().log == plain, "seed {seed}");
    }
    let mut e = varied(&steel6(), 0.0, 1);
    play(&mut e, &events, 50 * 480, &[64]);
    for (_, strength, position_m, stiffness) in strike_values(&e) {
        assert_eq!((strength, position_m, stiffness), (0.6, 0.12, 0.45));
    }
}

#[test]
fn full_variation_stays_inside_its_bounds_with_no_bias_and_never_repeats() {
    let count = 400u64;
    let mut e = varied(&steel6(), 1.0, 67);
    play(&mut e, &repeated(count), count * 480, &[64]);
    let values = strike_values(&e);
    assert_eq!(values.len() as u64, count);
    let (mut db_sum, mut position_sum, mut stiffness_sum) = (0.0f64, 0.0f64, 0.0f64);
    for &(_, strength, position_m, stiffness) in &values {
        let db = 20.0 * (strength / 0.6).log10();
        assert!(db.abs() <= STRENGTH_DB + 1e-3, "{db} dB");
        assert!((position_m - 0.12).abs() <= POSITION_M + 1e-6, "{position_m} m");
        assert!((stiffness - 0.45).abs() <= STIFFNESS + 1e-6, "{stiffness}");
        db_sum += f64::from(db);
        position_sum += f64::from(position_m - 0.12);
        stiffness_sum += f64::from(stiffness - 0.45);
    }
    // Away from every clamp, the mean of each quantity is that of the plain strike: within
    // four standard errors of a triangle's spread over this many strikes.
    let n = count as f64;
    let tolerance = |bound: f32| 4.0 * f64::from(bound) / 6f64.sqrt() / n.sqrt();
    assert!((db_sum / n).abs() < tolerance(STRENGTH_DB), "{} dB", db_sum / n);
    assert!((position_sum / n).abs() < tolerance(POSITION_M), "{} m", position_sum / n);
    assert!((stiffness_sum / n).abs() < tolerance(STIFFNESS), "{}", stiffness_sum / n);
    assert!(values.windows(2).all(|w| w[0].1 != w[1].1 && w[0].2 != w[1].2));
    // Half the amount, half the excursion of each strike, exactly in stiffness and position.
    let mut half = varied(&steel6(), 0.5, 67);
    play(&mut half, &repeated(count), count * 480, &[64]);
    for (full, half) in values.iter().zip(strike_values(&half)) {
        assert!(((half.2 - 0.12) - 0.5 * (full.2 - 0.12)).abs() < 1e-6);
        assert!(((half.3 - 0.45) - 0.5 * (full.3 - 0.45)).abs() < 1e-6);
    }
}

#[test]
fn variation_is_the_same_for_a_seed_and_any_host_blocks_and_differs_between_seeds() {
    let mut events = repeated(40);
    events.extend(E_MAJOR.iter().map(|&k| (20_000, on(k, Stroke::Up))));
    let run = |seed: u64, sizes: &[usize]| {
        let mut e = varied(&steel12(), 1.0, seed);
        let audio = play(&mut e, &events, 24_000, sizes);
        (audio, e.bank().log.clone())
    };
    let reference = run(67, &[1]);
    for sizes in [&[64][..], &[7, 1, 300, 64, 65, 2, 129], &[4096]] {
        assert!(reference == run(67, sizes), "host blocks {sizes:?} changed the result");
    }
    assert!(reference.1 != run(68, &[64]).1, "another seed is another performance");
}

#[test]
fn the_strings_of_a_pair_share_strength_and_stiffness_and_each_has_its_own_place() {
    let mut e = varied(&steel12(), 1.0, 67);
    let events: Vec<_> = (0..40).map(|i| (i * 960, struck(40, 0, 0.6, Gesture::Pick))).collect();
    play(&mut e, &events, 40 * 960, &[64]);
    let values = strike_values(&e);
    assert_eq!(values.len(), 80);
    let mut same_place = 0;
    for pair in values.chunks(2) {
        assert_ne!(pair[0].0, pair[1].0, "two members");
        assert_eq!(pair[0].1, pair[1].1, "one hand, one strength");
        assert_eq!(pair[0].3, pair[1].3, "one pick, one stiffness");
        same_place += usize::from(pair[0].2 == pair[1].2);
    }
    assert_eq!(same_place, 0);
}

/// From Codex: the amount is read once, at the course attack. A change of the control while
/// the partner is still pending does not reach it, so the pair is never split.
#[test]
fn a_change_of_the_amount_during_the_pair_delay_does_not_split_the_pair() {
    for (start, target) in [(1.0f32, 0.0f32), (0.0, 1.0)] {
        let mut e = varied(&steel12(), start, 67);
        let mut main = [0.0f32; 64];
        let note = [Timed { offset_samples: 0, event: struck(40, 0, 0.6, Gesture::Pick) }];
        let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
        e.render(Transport::default(), &[], &note, out).unwrap();
        // The partner is due at 96. The control jumps at 64, and ramps would do the same.
        let change = [Timed {
            offset_samples: 0,
            event: ControlChange { control: Control::Variation, target, duration_samples: 0 },
        }];
        let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
        e.render(Transport::default(), &change, &[], out).unwrap();
        assert_eq!(e.controls().get(Control::Variation), target);
        let values = strike_values(&e);
        assert_eq!(values.len(), 2);
        assert_eq!(values[0].1, values[1].1, "{start} to {target}");
        assert_eq!(values[0].3, values[1].3, "{start} to {target}");
        assert_eq!(values[0].1 == 0.6, start == 0.0, "the first member's amount decides");
        assert_eq!(values[1].2 == 0.12, start == 0.0, "and the partner's position follows it");
    }
}

#[test]
fn a_knock_or_a_refused_note_between_strikes_changes_no_later_strike() {
    let plain = repeated(30);
    let run = |extra: &[(u64, AcousticEvent)]| {
        let mut events = plain.clone();
        events.extend_from_slice(extra);
        events.sort_by_key(|(t, _)| *t);
        let mut e = varied(&steel6(), 1.0, 67);
        play(&mut e, &events, 30 * 480, &[64]);
        strike_values(&e)
    };
    let reference = run(&[]);
    let knock = AcousticEvent::BodyKnock { strength: 0.7, brightness: 0.4 };
    assert_eq!(run(&[(100, knock), (5000, knock), (5001, knock)]), reference);
    // A key no course can play is counted and takes no place in the sequence.
    assert_eq!(run(&[(700, struck(127, 0, 0.6, Gesture::Pick))]), reference);
    // From GLM's review: nor does a note the ledger refuses. Sixty-four held notes fill it;
    // the note at 500 is refused, and the strike after it is the one it would have been.
    let full = |extra: bool| {
        let mut events: Vec<_> = (0..64).map(|t| (t, on_course(50, 2))).collect();
        if extra {
            events.push((500, on_course(45, 1)));
        }
        events.push((
            1000,
            AcousticEvent::NoteOff {
                target: NoteTarget::Oldest { channel: 0, key: 50 },
                velocity: 0.0,
            },
        ));
        events.push((1100, struck(40, 0, 0.6, Gesture::Pick)));
        let mut e = varied(&steel6(), 1.0, 67);
        play(&mut e, &events, 1200, &[64]);
        (e.diagnostics().refused, strike_values(&e))
    };
    let (refused, with_refusal) = full(true);
    assert_eq!(refused, 1);
    assert_eq!(with_refusal, full(false).1);
    // An accepted note does take a place: the strikes after it move on by one.
    let with_note = run(&[(700, struck(64, 5, 0.6, Gesture::Pick))]);
    let later: Vec<_> = with_note.iter().filter(|v| v.0 == 0).skip(2).copied().collect();
    assert_eq!(later[..5], reference[3..8]);
}

#[test]
fn the_index_advances_while_the_amount_is_zero() {
    // Ten strikes with variation off, then on: the later strikes get the values they would
    // have had with it on all along.
    let events = repeated(20);
    let mut on_throughout = varied(&steel6(), 1.0, 67);
    play(&mut on_throughout, &events, 20 * 480, &[64]);
    let mut e = varied(&steel6(), 0.0, 67);
    play(&mut e, &events[..20], 10 * 480, &[64]);
    let change = [Timed {
        offset_samples: 0,
        event: ControlChange { control: Control::Variation, target: 1.0, duration_samples: 0 },
    }];
    let mut main = [0.0f32; 1];
    let out = OutputBuses { main: Main::Mono(&mut main[..0]), mic: None, piezo: None };
    e.render(Transport::default(), &change, &[], out).unwrap();
    play(&mut e, &events, 20 * 480, &[64]);
    assert_eq!(strike_values(&e)[10..], strike_values(&on_throughout)[10..]);
}

/// From Codex: after a jump the sequence restarts from the song position. No position, a
/// non-finite one and either zero are the start; a finite position, negative ones before the
/// song included, has its own sequence, the same every time it is reached.
#[test]
fn a_jump_restarts_variation_from_the_song_position() {
    let after_jump = |pos_beats: Option<f64>| {
        let mut e = varied(&steel6(), 1.0, 67);
        play(&mut e, &repeated(7), 7 * 480, &[64]);
        let before = strike_values(&e).len();
        let mut main = [0.0f32; 64];
        let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
        e.render(Transport { jump: true, pos_beats, ..Transport::default() }, &[], &[], out)
            .unwrap();
        let start = e.clock();
        let events: Vec<_> = repeated(12).into_iter().map(|(t, ev)| (t + start, ev)).collect();
        play(&mut e, &events, start + 12 * 480, &[64]);
        strike_values(&e)[before..].to_vec()
    };
    let from_reset = {
        let mut e = varied(&steel6(), 1.0, 67);
        play(&mut e, &repeated(12), 12 * 480, &[64]);
        strike_values(&e)
    };
    for start in [None, Some(0.0), Some(-0.0), Some(f64::NAN), Some(f64::INFINITY)] {
        assert_eq!(after_jump(start), from_reset, "{start:?}");
    }
    let bar_nine = after_jump(Some(32.0));
    assert_eq!(bar_nine, after_jump(Some(32.0)), "the same passage, the same performance");
    assert_ne!(bar_nine, from_reset);
    assert_ne!(bar_nine, after_jump(Some(36.0)));
    let preroll = after_jump(Some(-4.0));
    assert_ne!(preroll, from_reset, "a negative position is a position");
    assert_ne!(preroll, after_jump(Some(4.0)));
    // A reset clears the epoch as well.
    let mut e = varied(&steel6(), 1.0, 67);
    let mut main = [0.0f32; 64];
    let out = OutputBuses { main: Main::Mono(&mut main), mic: None, piezo: None };
    e.render(
        Transport { jump: true, pos_beats: Some(32.0), ..Transport::default() },
        &[],
        &[],
        out,
    )
    .unwrap();
    e.reset();
    play(&mut e, &repeated(12), 12 * 480, &[64]);
    assert_eq!(strike_values(&e), from_reset);
}

#[test]
fn variation_respects_full_strength_the_control_ranges_and_the_harmonic_limit() {
    let run = |hardness: f32, pluck_m: f32, key: u8, gesture: Gesture| {
        let mut controls = Controls::default();
        controls.set(Control::Variation, 1.0);
        controls.set(Control::Hardness, hardness);
        controls.set(Control::PluckPosM, pluck_m);
        let mut e: Fake = Engine::prepare(&steel6(), 48_000.0, 64, controls, 67).unwrap();
        let events = restruck(200, key, 1.0, gesture);
        play(&mut e, &events, 200 * 480, &[64]);
        let length_m = AcousticVoiceBank::vibrating_length_m(e.bank(), 0);
        (strike_values(&e), length_m)
    };
    for (hardness, pluck_m) in [(1.0f32, 0.30f32), (0.0, 0.03)] {
        let (values, _) = run(hardness, pluck_m, 40, Gesture::Pick);
        assert!(values.iter().all(|v| v.1 <= 1.0), "full velocity is the ceiling");
        assert!(values.iter().any(|v| v.1 < 1.0), "and softer strikes still vary below it");
        assert!(values.iter().all(|v| (0.03..=0.30).contains(&v.2)));
        assert!(values.iter().all(|v| (0.0..=1.0).contains(&v.3)));
    }
    // Partial 5 of the sixth string: never past a tenth of the string, wherever it varies.
    let (values, length_m) = run(0.45, 0.12, 68, Gesture::Harmonic);
    assert_eq!(values.len(), 200);
    assert!(values.iter().all(|v| v.2 <= length_m / 10.0));
}

#[test]
fn each_gesture_varies_in_what_it_has() {
    for gesture in [
        Gesture::Pick,
        Gesture::Finger,
        Gesture::Thumb,
        Gesture::Nail,
        Gesture::StringTap,
        Gesture::Hammer,
        Gesture::Dead,
    ] {
        let mut e = varied(&steel6(), 1.0, 67);
        let events: Vec<_> = (0..30).map(|i| (i * 480, struck(41, 0, 0.6, gesture))).collect();
        play(&mut e, &events, 30 * 480, &[64]);
        let values = strike_values(&e);
        assert_eq!(values.len(), 30, "{gesture:?}");
        let plucked = !matches!(gesture, Gesture::StringTap | Gesture::Hammer | Gesture::Dead);
        // Strength varies for every gesture; the place only where a string is plucked.
        assert!(values.windows(2).all(|w| w[0].1 != w[1].1), "{gesture:?}");
        assert_eq!(values.iter().all(|v| v.2 == 0.12), !plucked, "{gesture:?}");
        assert_eq!(values.iter().all(|v| v.3.is_nan()), gesture != Gesture::Pick, "{gesture:?}");
    }
}

#[test]
fn every_step_of_a_triggered_stroke_takes_its_own_variation() {
    let run = |sizes: &[usize]| {
        let mut controls = Controls::default();
        controls.set(Control::PiezoMix, 1.0);
        controls.set(Control::StrumMode, 1.0);
        controls.set(Control::Variation, 1.0);
        let mut e: Fake = Engine::prepare(&steel6(), 48_000.0, 64, controls, 67).unwrap();
        let mut events = held_chord();
        events.push((10, strum(Stroke::Down)));
        events.push((6000, strum(Stroke::Up)));
        play(&mut e, &events, 12_000, sizes);
        strike_values(&e)
    };
    let values = run(&[64]);
    assert_eq!(values.len(), 12);
    let mut strengths: Vec<u32> = values.iter().map(|v| v.1.to_bits()).collect();
    strengths.sort_unstable();
    strengths.dedup();
    assert_eq!(strengths.len(), 12, "twelve attacks, twelve strengths");
    for sizes in [&[1][..], &[7, 1, 300, 64, 65, 2, 129]] {
        assert_eq!(run(sizes), values);
    }
}

/// A knock goes to the body and to the transducers' burst and nowhere else: no string is
/// struck, retaken, stopped or damped, no course is taken and the ledger holds nothing.
#[test]
fn a_knock_drives_no_string_and_takes_no_course() {
    let mut e = engine(&steel12(), 67);
    let knock = AcousticEvent::BodyKnock { strength: 0.8, brightness: 0.5 };
    play(&mut e, &[(0, on_course(40, 0)), (200, knock), (201, knock)], 1000, &[64]);
    let after: Vec<_> = e.bank().log.iter().filter(|(t, _)| *t >= 200).map(|(_, c)| *c).collect();
    assert_eq!(after.len(), 2);
    assert!(after.iter().all(|c| matches!(c, BankCall::Knock(k) if k.strength == 0.8)));
    assert_eq!(e.transducers().knock_log.len(), 2);
    assert_eq!(e.ledger().len(), 1, "only the note");
    assert_eq!(excites(&e).len(), 2, "the note's two strings, struck before the knocks");
}
