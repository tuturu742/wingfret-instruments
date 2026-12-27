//! Pair timing against the cases the Acoustic brief names. Times are samples at 48 kHz.

use wingfret_acoustic_def::{AcousticDef, CourseDef, CourseIndex, MAX_COURSES, MemberDef, Stroke};
use wingfret_acoustic_perform::pairs::{Pairs, Strike};

const MS: u64 = 48;
const PAIR_6_MS: u32 = 288;
const C: CourseIndex = CourseIndex(0);

/// Course 0 is an octave pair (members 0, 1), course 1 a unison pair (2, 3), course 2 single (4).
fn pairs() -> Pairs {
    let member = MemberDef {
        open_midi: 52,
        scale_length_m: 0.635,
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
    };
    let course = |members, count| CourseDef {
        members,
        count,
        primary_member: 0,
        first_fret: 0,
        last_fret: 20,
    };
    Pairs::new(&AcousticDef {
        velocity_exponent: 1.0,
        velocity_hardness: 0.0,
        velocity_contact_octaves: 0.0,
        excitation_impedance_ref_kg_per_s: 0.0,
        excitation_length_exponent: 0.0,
        piezo_trim_db: 0.0,
        tight_timing: false,
        hf_radiation_gain: 0.0,
        hf_radiation_corner_hz: 2000.0,
        courses: vec![course([0, 1], 2), course([2, 3], 2), course([4, 0], 1)],
        members: vec![member; 5],
        modes: Vec::new(),
    })
}

/// Every partner that sounds up to `until`, as (time, member).
fn sounded(p: &mut Pairs, until: u64) -> Vec<(u64, u8)> {
    let mut all = Vec::new();
    let mut out = [Strike { course: C, member: 0, generation: 0, at: 0 }; MAX_COURSES];
    while let Some(due) = p.next_due().filter(|&d| d <= until) {
        let n = p.take_due(due, &mut out);
        all.extend(out[..n].iter().map(|s| (s.at, s.member)));
    }
    all
}

#[test]
fn stroke_direction_sets_which_member_leads() {
    let mut p = pairs();
    let down = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    assert_eq!((down.first.member, down.first.at, down.second), (0, 0, None));
    assert_eq!(sounded(&mut p, 1000), [(288, 1)]);
    let up = p.attack(C, 1000, PAIR_6_MS, Stroke::Up, false).unwrap();
    assert_eq!(up.first.member, 1);
    assert_eq!(sounded(&mut p, 2000), [(1288, 0)]);
    // A single course has no partner; an absent course has no attack.
    let single = p.attack(CourseIndex(2), 0, PAIR_6_MS, Stroke::Up, false).unwrap();
    assert_eq!((single.first.member, single.second), (4, None));
    assert_eq!(p.next_due(), None);
    assert!(p.attack(CourseIndex(3), 0, PAIR_6_MS, Stroke::Down, false).is_none());
}

#[test]
fn zero_spacing_sounds_both_members_at_once() {
    let mut p = pairs();
    let a = p.attack(C, 500, 0, Stroke::Up, false).unwrap();
    assert_eq!(a.first.member, 1);
    assert_eq!(a.second.map(|s| (s.member, s.at)), Some((0, 500)));
    assert_eq!(p.next_due(), None);
}

/// Brief: default damping, 6 ms pair, release at 2 ms; without hold, with hold, with choke.
#[test]
fn a_damping_release_at_2_ms_cancels_the_partner_unless_the_pedal_holds_it() {
    // No pedal: the partner never sounds.
    let mut p = pairs();
    let a = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.release(C, a.generation, true, None);
    assert_eq!(sounded(&mut p, 10_000), []);
    assert_eq!(p.counters().partners_cancelled, 1);

    // Pedal held throughout: the pair completes at 6 ms.
    let mut p = pairs();
    let a = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.release(C, a.generation, true, Some(0));
    assert_eq!(sounded(&mut p, 10_000), [(288, 1)]);

    // Pedal held, then lifted at 4 ms before the partner is due: cancelled.
    let mut p = pairs();
    let a = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.release(C, a.generation, true, Some(0));
    assert_eq!(sounded(&mut p, 4 * MS), []);
    p.pedal_up(0);
    assert_eq!(sounded(&mut p, 10_000), []);

    // Pedal lifted after the partner sounded: nothing left to cancel.
    let mut p = pairs();
    let a = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.release(C, a.generation, true, Some(0));
    assert_eq!(sounded(&mut p, 7 * MS), [(288, 1)]);
    p.pedal_up(0);
    assert_eq!(p.counters().partners_cancelled, 0);

    // Pedal held and a choke at 3 ms: choke overrides the pedal.
    let mut p = pairs();
    let a = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.release(C, a.generation, true, Some(0));
    p.choke(C);
    assert_eq!(sounded(&mut p, 10_000), []);

    // A key still held when the pedal lifts keeps its partner.
    let mut p = pairs();
    p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.pedal_up(0);
    assert_eq!(sounded(&mut p, 10_000), [(288, 1)]);
}

/// Brief: at zero release damping complete the pair even on 1 ms notes.
#[test]
fn a_ringing_release_completes_the_pair_even_on_a_1_ms_note() {
    let mut p = pairs();
    let a = p.attack(C, 0, 96, Stroke::Down, false).unwrap();
    p.release(C, a.generation, false, None); // released at 1 ms, release_mute = 0
    assert_eq!(sounded(&mut p, 10_000), [(96, 1)]);
}

/// Brief: on retake at 3 ms only the new partner at 9 ms can fire.
#[test]
fn a_retake_at_3_ms_leaves_only_the_new_partner_at_9_ms() {
    let mut p = pairs();
    let first = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    let second = p.attack(C, 3 * MS, PAIR_6_MS, Stroke::Down, false).unwrap();
    assert!(second.replaced_pending && !first.replaced_pending);
    assert!(second.generation > first.generation);
    assert_eq!(p.next_due(), Some(9 * MS));
    assert_eq!(sounded(&mut p, 10_000), [(9 * MS, 1)]);
}

/// Brief: late release after a same-key steal. The old note's release must not touch the new pair.
#[test]
fn a_late_release_of_a_replaced_attack_is_ignored() {
    let mut p = pairs();
    let old = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    let new = p.attack(C, 100, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.release(C, old.generation, true, None);
    assert_eq!(p.counters().stale_releases, 1);
    assert_eq!(p.generation(C), new.generation);
    assert_eq!(sounded(&mut p, 10_000), [(388, 1)]);
}

/// Brief: triggered strokes complete all courses before normal release; choke and jumps interrupt.
#[test]
fn a_triggered_stroke_completes_through_release_but_not_through_choke_or_jump() {
    let mut p = pairs();
    let a = p.attack(C, 0, PAIR_6_MS, Stroke::Down, true).unwrap();
    let b = p.attack(CourseIndex(1), 96, PAIR_6_MS, Stroke::Down, true).unwrap();
    p.release(C, a.generation, true, None);
    p.release(CourseIndex(1), b.generation, true, None);
    assert_eq!(sounded(&mut p, 10_000), [(288, 1), (384, 3)]);

    let mut p = pairs();
    p.attack(C, 0, PAIR_6_MS, Stroke::Down, true).unwrap();
    p.attack(CourseIndex(1), 96, PAIR_6_MS, Stroke::Down, true).unwrap();
    p.choke(C);
    assert_eq!(p.next_due(), Some(384));
    p.cancel_all(); // transport jump
    assert_eq!(sounded(&mut p, 10_000), []);
    assert_eq!(p.counters().partners_cancelled, 2);
}

#[test]
fn partners_due_on_one_sample_follow_attack_order_and_reset_forgets() {
    let mut p = pairs();
    p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.attack(CourseIndex(1), 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    assert_eq!(sounded(&mut p, 288), [(288, 1), (288, 3)]);
    // Different due times come out earliest first, whatever the attack order.
    p.attack(CourseIndex(1), 1000, 200, Stroke::Down, false).unwrap();
    p.attack(C, 1050, 100, Stroke::Down, false).unwrap();
    let mut out = [Strike { course: C, member: 0, generation: 0, at: 0 }; MAX_COURSES];
    assert_eq!(p.counters().partners_late, 0);
    assert_eq!(p.take_due(2000, &mut out), 2);
    assert_eq!(p.counters().partners_late, 2, "taken after their due time");
    assert_eq!((out[0].at, out[0].member, out[1].at, out[1].member), (1150, 1, 1200, 3));
    p.attack(C, 500, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.reset();
    assert_eq!((p.next_due(), p.generation(C)), (None, 0));
    assert_eq!(p.counters().partners_cancelled, 0);
    // Out-of-range courses are ignored by every call.
    p.release(CourseIndex(9), 1, true, None);
    p.choke(CourseIndex(9));
    assert_eq!(p.generation(CourseIndex(9)), 0);
}

/// Codex's review of efaed35: sustain is per channel.
#[test]
fn pedal_up_on_one_channel_leaves_another_channels_partner() {
    let mut p = pairs();
    let a = p.attack(C, 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    let b = p.attack(CourseIndex(1), 0, PAIR_6_MS, Stroke::Down, false).unwrap();
    p.release(C, a.generation, true, Some(1));
    p.release(CourseIndex(1), b.generation, true, Some(2));
    p.pedal_up(1);
    assert_eq!(sounded(&mut p, 10_000), [(288, 3)]);
    assert_eq!(p.counters().partners_cancelled, 1);
}

/// Codex's test, kept under its name: an upstroke's partners follow physical stroke order.
#[test]
fn codex_upstroke_partners_follow_physical_order() {
    let mut p = pairs();
    p.attack(CourseIndex(1), 0, 96, Stroke::Up, false).unwrap();
    p.attack(C, 0, 96, Stroke::Up, false).unwrap();
    assert_eq!(sounded(&mut p, 96), [(96, 2), (96, 0)]);
}

/// Codex's test, kept under its name.
#[test]
fn codex_retake_exactly_when_partner_due() {
    let mut p = pairs();
    let first = p.attack(C, 0, 96, Stroke::Up, false).unwrap();
    p.attack(C, 96, 96, Stroke::Down, false).unwrap();
    p.release(C, first.generation, true, None);
    assert_eq!(sounded(&mut p, 192), [(192, 1)]);
}
