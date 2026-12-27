//! Course solver against chords with one stated fingering. The oracle is the fret list, which
//! does not share code with the solver.

use wingfret_acoustic_def::{AcousticDef, CourseDef, CourseIndex, MAX_COURSES, MemberDef};
use wingfret_acoustic_perform::solver::{
    Board, CourseUse, HARMONIC_KEYS, Occupancy, Placement, Request, Solver,
};

fn member(open_midi: u8) -> MemberDef {
    MemberDef {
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
    }
}

/// `courses[c]` lists member pitches in downstroke order; `primary[c]` indexes into it.
fn model(courses: &[&[u8]], primary: &[u8], last_fret: u8) -> AcousticDef {
    let mut members = Vec::new();
    let mut defs = Vec::new();
    for (c, pitches) in courses.iter().enumerate() {
        let base = members.len() as u8;
        members.extend(pitches.iter().map(|&p| member(p)));
        defs.push(CourseDef {
            members: [base, if pitches.len() == 2 { base + 1 } else { 0 }],
            count: pitches.len() as u8,
            primary_member: primary[c],
            first_fret: 0,
            last_fret,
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

fn uke(low_g: bool) -> AcousticDef {
    let g: &[u8] = if low_g { &[55] } else { &[67] };
    model(&[g, &[60], &[64], &[69]], &[0, 0, 0, 0], 15)
}

fn steel6() -> AcousticDef {
    model(&[&[40], &[45], &[50], &[55], &[59], &[64]], &[0; 6], 20)
}

fn steel12() -> AcousticDef {
    model(
        &[&[52, 40], &[57, 45], &[62, 50], &[67, 55], &[59, 59], &[64, 64]],
        &[1, 1, 1, 1, 0, 0],
        20,
    )
}

const FREE: [Option<u8>; MAX_COURSES] = [None; MAX_COURSES];

fn keys(list: &[u8]) -> Vec<Request> {
    list.iter().map(|&key| Request { key, course: None, harmonic: false }).collect()
}

fn solve(
    s: &Solver,
    capo: u8,
    held: &[Option<u8>; MAX_COURSES],
    r: &[Request],
) -> Vec<Option<(u8, u8)>> {
    let mut out = vec![None; r.len()];
    on_board(s, &Board::held(capo, held), r, &mut out)
}

fn on_board(
    s: &Solver,
    board: &Board,
    r: &[Request],
    out: &mut [Option<Placement>],
) -> Vec<Option<(u8, u8)>> {
    s.solve(board, r, out);
    out.iter()
        .map(|p| p.map(|Placement { course, stop_frets, .. }| (course.0, stop_frets)))
        .collect()
}

/// Every ordering of `items`, by Heap's algorithm.
fn orderings<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    fn go<T: Clone>(k: usize, a: &mut Vec<T>, out: &mut Vec<Vec<T>>) {
        if k <= 1 {
            out.push(a.clone());
            return;
        }
        for i in 0..k {
            go(k - 1, a, out);
            a.swap(if k.is_multiple_of(2) { i } else { 0 }, k - 1);
        }
    }
    let mut out = Vec::new();
    go(items.len(), &mut items.to_vec(), &mut out);
    out
}

/// The chord given as frets per course must come back as those frets, for every arrival order.
fn chord_is_found(def: &AcousticDef, open: &[u8], frets: &[u8]) -> usize {
    let s = Solver::new(def);
    let wanted: Vec<(u8, (u8, u8))> =
        (0..frets.len()).map(|c| (open[c] + frets[c], (c as u8, frets[c]))).collect();
    let all = orderings(&wanted);
    for order in &all {
        let r = keys(&order.iter().map(|w| w.0).collect::<Vec<_>>());
        // Compared as a set of (key, course, fret): two equal keys may swap courses.
        let mut got: Vec<_> =
            r.iter().zip(solve(&s, 0, &FREE, &r)).map(|(q, p)| (q.key, p)).collect();
        let mut want: Vec<_> = order.iter().map(|w| (w.0, Some(w.1))).collect();
        got.sort();
        want.sort();
        assert_eq!(got, want, "arrival order {:?}", order.iter().map(|w| w.0).collect::<Vec<_>>());
    }
    all.len()
}

#[test]
fn stated_chords_are_found_in_every_arrival_order() {
    let high = [67, 60, 64, 69];
    let low = [55, 60, 64, 69];
    assert_eq!(chord_is_found(&uke(false), &high, &[0, 0, 0, 0]), 24);
    chord_is_found(&uke(false), &high, &[0, 0, 0, 3]); // C major: G4 stays on course 0
    chord_is_found(&uke(false), &high, &[2, 0, 1, 0]); // F major
    chord_is_found(&uke(true), &low, &[0, 0, 0, 0]);
    chord_is_found(&uke(true), &low, &[0, 0, 0, 3]);
    let guitar = [40, 45, 50, 55, 59, 64];
    assert_eq!(chord_is_found(&steel12(), &guitar, &[0, 2, 2, 1, 0, 0]), 720); // E major
    chord_is_found(&steel6(), &guitar, &[0, 2, 2, 1, 0, 0]);
    chord_is_found(&steel6(), &guitar, &[3, 2, 0, 0, 0, 3]); // G major
    chord_is_found(&steel6(), &guitar, &[1, 3, 3, 2, 1, 1]); // F major barre
}

#[test]
fn twelve_string_matches_keys_against_the_primary_member() {
    // E2 is the second member of course 0; its octave partner E3 must not attract key 52.
    let s = Solver::new(&steel12());
    assert_eq!(solve(&s, 0, &FREE, &keys(&[40])), [Some((0, 0))]);
    assert_eq!(solve(&s, 0, &FREE, &keys(&[52])), [Some((2, 2))]);
}

#[test]
fn capo_moves_the_lowest_fret_and_reports_absolute_frets() {
    let s = Solver::new(&steel6());
    // Capo 2: the open-shape E major sounds F sharp major, stops are absolute.
    let r = keys(&[42, 49, 54, 58, 61, 66]);
    let got = solve(&s, 2, &FREE, &r);
    assert_eq!(got, [(0, 2), (1, 4), (2, 4), (3, 3), (4, 2), (5, 2)].map(Some));
    // Below the capo nothing can sound E2.
    assert_eq!(solve(&s, 2, &FREE, &keys(&[40])), [None]);
    assert_eq!(s.stop_for(0, 41, 2), None);
    assert_eq!(s.stop_for(0, 42, 2), Some(2));
}

#[test]
fn out_of_range_and_surplus_requests_are_left_unplaced() {
    let s = Solver::new(&uke(false));
    // 59 is below every course; 127 above every last fret.
    assert_eq!(solve(&s, 0, &FREE, &keys(&[59, 127])), [None, None]);
    // Five keys on four courses: four are placed, the answer still names every request.
    let got = solve(&s, 0, &FREE, &keys(&[60, 64, 67, 69, 72]));
    assert_eq!(got.iter().flatten().count(), 4);
    // Seven requests on a six-course instrument: the seventh is beyond the search and unplaced.
    let g = Solver::new(&steel6());
    let got = solve(&g, 0, &FREE, &keys(&[40, 45, 50, 55, 59, 64, 67]));
    assert_eq!(got.iter().flatten().count(), 6);
    assert_eq!(got[6], None);
    // A short output slice bounds the work and never panics.
    let mut short = [None; 2];
    assert_eq!(g.solve(&Board::default(), &keys(&[40, 45, 50]), &mut short), 2);
}

#[test]
fn a_chosen_course_is_respected_or_refused() {
    let s = Solver::new(&steel6());
    let on = |key, c| Request { key, course: Some(CourseIndex(c)), harmonic: false };
    // E4 on the B string, fifth fret, although the open top string is cheaper.
    assert_eq!(solve(&s, 0, &FREE, &[on(64, 4)]), [Some((4, 5))]);
    // E4 cannot sound on the top string below its nut, nor on a course that is not there.
    assert_eq!(solve(&s, 0, &FREE, &[on(60, 5)]), [None]);
    assert_eq!(solve(&s, 0, &FREE, &[on(64, 9)]), [None]);
    // Two keys forced to one course: one is placed.
    assert_eq!(solve(&s, 0, &FREE, &[on(64, 4), on(66, 4)]).iter().flatten().count(), 1);
}

#[test]
fn a_free_course_is_preferred_to_cutting_a_held_note() {
    let s = Solver::new(&steel6());
    // Top string holds its open E. A new E4 goes to the B string at fret 5 and both ring.
    let mut held = FREE;
    held[5] = Some(0);
    assert_eq!(solve(&s, 0, &held, &keys(&[64])), [Some((4, 5))]);
    // With every course that can sound it held, the note takes one over and is not dropped.
    let all = [Some(0); MAX_COURSES];
    assert_eq!(solve(&s, 0, &all, &keys(&[64])), [Some((5, 0))]);
}

#[test]
fn the_hand_stays_near_notes_that_are_still_held() {
    let s = Solver::new(&steel6());
    // Hand at the seventh fret on the A string (E3). B3 is then closer at G fret 4 than open B?
    // Open strings cost no span, so open B wins; C4 has no open string and goes to G fret 5
    // (two frets from the hand), not B fret 1 (six frets away).
    let mut held = FREE;
    held[1] = Some(7);
    assert_eq!(solve(&s, 0, &held, &keys(&[59])), [Some((4, 0))]);
    assert_eq!(solve(&s, 0, &held, &keys(&[60])), [Some((3, 5))]);
    assert_eq!(solve(&s, 0, &FREE, &keys(&[60])), [Some((4, 1))]);
}

/// Report, not a gate: a chord whose keys arrive on different samples is solved one key at a
/// time against what is already held. How often does that differ from the joint answer?
#[test]
fn report_one_key_at_a_time_against_the_joint_answer() {
    let guitar = [40, 45, 50, 55, 59, 64];
    for (name, frets) in [
        ("E major", [0, 2, 2, 1, 0, 0]),
        ("G major", [3, 2, 0, 0, 0, 3]),
        ("F barre", [1, 3, 3, 2, 1, 1]),
        ("C major (x32010, five notes + low E)", [0, 3, 2, 0, 1, 0]),
        ("D major shape up the neck", [10, 9, 7, 7, 7, 10]),
    ] {
        let s = Solver::new(&steel6());
        let wanted: Vec<(u8, (u8, u8))> =
            (0..6).map(|c| (guitar[c] + frets[c], (c as u8, frets[c]))).collect();
        let all = orderings(&wanted);
        let mut same = 0;
        for order in &all {
            let mut held = FREE;
            let mut ok = true;
            for (key, want) in order {
                let got = solve(&s, 0, &held, &keys(&[*key]))[0];
                ok &= got == Some(*want);
                if let Some((c, f)) = got {
                    held[usize::from(c)] = Some(f);
                }
            }
            same += usize::from(ok);
        }
        println!("{name}: {same} of {} arrival orders match the joint fingering", all.len());
    }
}

fn one(s: &Solver, board: &Board, key: u8) -> Option<(u8, u8)> {
    on_board(s, board, &keys(&[key]), &mut [None])[0]
}

fn ringing(key: u8, stop_frets: u8, level: f32, age_samples: u32) -> CourseUse {
    CourseUse { occupancy: Occupancy::Ringing, stop_frets, key, level, age_samples }
}

/// GLM's review, change 1, with the electric plugins' test: A minor pentatonic from the fifth
/// fret, one note at a time with nothing held. The line stays in position or uses open strings.
#[test]
fn a_scale_run_stays_in_position() {
    let s = Solver::new(&steel6());
    let mut board = Board { hand: Some(5), ..Board::default() };
    let mut fretted = 0;
    for key in [45, 48, 50, 52, 55, 57, 60, 62, 64, 67, 69, 72] {
        let (_, fret) = one(&s, &board, key).unwrap();
        assert!(fret == 0 || (4..=8).contains(&fret), "key {key} went to fret {fret}");
        if fret > 0 {
            fretted += 1;
            let hand = board.hand.unwrap();
            board.hand = Some(hand.min(fret).max(fret.saturating_sub(3)));
        }
    }
    assert!(fretted >= 6, "the run is not just open strings");
    // Without a remembered hand the same keys fall back to first position.
    assert_eq!(one(&s, &Board::default(), 60), Some((4, 1)));
    assert_eq!(one(&s, &Board { hand: Some(5), ..Board::default() }, 60), Some((3, 5)));
}

/// GLM's review, change 2: a key that is still down keeps its string, a released one that
/// still rings is struck again on its own string.
#[test]
fn a_restruck_pitch_retakes_its_ringing_course_but_not_a_held_one() {
    let s = Solver::new(&steel6());
    let mut board = Board::default();
    board.courses[5] = ringing(64, 0, 0.2, 4800);
    assert_eq!(one(&s, &board, 64), Some((5, 0)), "released and ringing: the same string");
    board.courses[5].occupancy = Occupancy::Held;
    assert_eq!(one(&s, &board, 64), Some((4, 5)), "still held: another string, both sound");
    // A chosen course wins over the retake.
    board.courses[5] = ringing(64, 0, 0.2, 4800);
    let forced =
        [Request { key: 64, course: Some(wingfret_acoustic_def::CourseIndex(4)), harmonic: false }];
    assert_eq!(on_board(&s, &board, &forced, &mut [None]), [Some((4, 5))]);
    // The ringing pitch must be the requested one: a ringing F on that string is no retake.
    board.courses[5] = ringing(65, 1, 0.2, 4800);
    assert_eq!(one(&s, &board, 64), Some((4, 5)));
}

#[test]
fn another_key_prefers_a_silent_course_then_a_ringing_one_then_a_held_one() {
    // Two courses with the same open pitch, so only occupancy separates them.
    let s = Solver::new(&model(&[&[60], &[60]], &[0, 0], 15));
    let mut board = Board::default();
    board.courses[0] = ringing(61, 1, 0.2, 4800);
    assert_eq!(one(&s, &board, 62), Some((1, 2)), "silent before ringing");
    board.courses[1] =
        CourseUse { occupancy: Occupancy::Held, stop_frets: 3, key: 63, ..CourseUse::default() };
    assert_eq!(one(&s, &board, 62), Some((0, 2)), "ringing before held");
    board.courses[0] = board.courses[1];
    assert!(one(&s, &board, 62).is_some(), "held everywhere: taken over, not dropped");
}

/// Codex: level and age as tie-breaks when a ringing note must be cut.
#[test]
fn the_quieter_then_the_older_ringing_note_is_cut() {
    let s = Solver::new(&model(&[&[60], &[60]], &[0, 0], 15));
    let mut board = Board::default();
    board.courses[0] = ringing(61, 1, 0.5, 4800);
    board.courses[1] = ringing(63, 3, 0.1, 4800);
    assert_eq!(one(&s, &board, 62), Some((1, 2)), "the quieter one");
    board.courses[0].level = 0.1;
    board.courses[0].age_samples = 48_000;
    assert_eq!(one(&s, &board, 62), Some((0, 2)), "equal level: the older one");
}

/// Report, not a gate (GLM): time of the worst joint solve, six keys that each fit every
/// course, with and without a board that makes every course ringing. Run in release:
/// `cargo test --release -p wingfret-acoustic-perform --test solver -- --ignored --nocapture`.
#[test]
#[ignore = "timing report; run in release"]
fn report_worst_case_solve_time() {
    let s = Solver::new(&steel6());
    let ringing = CourseUse {
        occupancy: Occupancy::Ringing,
        stop_frets: 3,
        key: 60,
        level: 0.1,
        age_samples: 1000,
    };
    let busy = Board { capo: 0, courses: [ringing; MAX_COURSES], hand: Some(7) };
    for (name, board) in
        [("empty board", Board::default()), ("six ringing courses, hand at 7", busy)]
    {
        let mut worst = std::time::Duration::ZERO;
        let mut total = std::time::Duration::ZERO;
        let mut runs = 0u32;
        let mut out = [None; MAX_COURSES];
        // Every six-key set from E4 to A4 plus spread chords: all can sit on any course.
        for base in 64..=72u8 {
            for step in 0..=2u8 {
                let keys: Vec<Request> = (0..6)
                    .map(|i| Request { key: base + i * step, course: None, harmonic: false })
                    .collect();
                for _ in 0..200 {
                    let t = std::time::Instant::now();
                    std::hint::black_box(s.solve(&board, std::hint::black_box(&keys), &mut out));
                    let dt = t.elapsed();
                    worst = worst.max(dt);
                    total += dt;
                    runs += 1;
                }
            }
        }
        println!("{name}: mean {:?}, worst {:?} over {runs} six-key solves", total / runs, worst);
    }
}

// --- Natural harmonics ---

/// `(course, stop, partial)` of each harmonic request, each asked alone on a free board.
fn harmonic(s: &Solver, capo: u8, key: u8, course: Option<u8>) -> Option<(u8, u8, u8)> {
    let request = Request { key, course: course.map(CourseIndex), harmonic: true };
    let mut out = [None];
    s.solve(&Board::held(capo, &FREE), &[request], &mut out);
    out[0].map(|p| (p.course.0, p.stop_frets, p.partial))
}

#[test]
fn a_harmonic_key_is_the_pitch_that_sounds_and_the_course_stays_unfretted() {
    let s = Solver::new(&steel6());
    // Sixth string E2 = 40: octave, twelfth, double octave and the fifth partial.
    assert_eq!(harmonic(&s, 0, 52, None), Some((0, 0, 2)));
    assert_eq!(harmonic(&s, 0, 59, None), Some((0, 0, 3)));
    assert_eq!(harmonic(&s, 0, 68, None), Some((0, 0, 5)));
    // E4 = 64 is partial 4 of the sixth string and partial 3 of the fifth: the lower partial.
    assert_eq!(harmonic(&s, 0, 64, None), Some((1, 0, 3)));
    // A4 = 69: partial 4 of the fifth string, 3 of the fourth (D3 = 50).
    assert_eq!(harmonic(&s, 0, 69, None), Some((2, 0, 3)));
    // The player's choice of course is kept, with the partial that course needs.
    assert_eq!(harmonic(&s, 0, 64, Some(0)), Some((0, 0, 4)));
    // No open string has a harmonic on F3, and a harmonic never falls back to a fretted note.
    assert_eq!(harmonic(&s, 0, 53, None), None);
    assert_eq!(harmonic(&s, 0, 52, Some(1)), None);
    // The same key as an ordinary note is fretted as usual.
    assert_eq!(solve(&s, 0, &FREE, &keys(&[52])), [Some((2, 2))]);
}

#[test]
fn every_listed_interval_gives_its_partial_on_every_course() {
    for def in [steel6(), steel12(), uke(false), uke(true)] {
        let s = Solver::new(&def);
        for c in 0..s.courses() {
            let open = (0..=127).find(|&k| s.stop_for(c, k, 0) == Some(0)).unwrap();
            for (semitones, partial) in HARMONIC_KEYS {
                assert_eq!(s.harmonic_for(c, open + semitones, 0), Some((0, partial)));
            }
            for semitones in (0..40).filter(|n| HARMONIC_KEYS.iter().all(|h| h.0 != *n)) {
                assert_eq!(s.harmonic_for(c, open + semitones, 0), None, "{semitones}");
            }
        }
    }
}

#[test]
fn a_capo_raises_the_harmonics_with_the_strings_and_is_applied_once() {
    let s = Solver::new(&steel6());
    // Capo at 2: the sixth string is F#2 = 42, its octave harmonic F#3 = 54, stop at the capo.
    assert_eq!(harmonic(&s, 2, 54, None), Some((0, 2, 2)));
    assert_eq!(harmonic(&s, 2, 52, None), None, "the uncapoed harmonic is gone");
    // A capo above the last fret leaves nothing to play.
    assert_eq!(harmonic(&s, 21, 73, None), None);
}

#[test]
fn harmonics_walk_the_courses_in_physical_order_on_a_re_entrant_tuning() {
    // High G: G4 C4 E4 A4. G5 = 79 is partial 2 of the first course and partial 3 of the
    // second, which is the lowest string: the lower partial wins, not the lower string.
    let s = Solver::new(&uke(false));
    assert_eq!(harmonic(&s, 0, 79, None), Some((0, 0, 2)));
    assert_eq!(harmonic(&s, 0, 72, None), Some((1, 0, 2)));
    // Low G: G3 = 55, so G4 = 67 is its octave harmonic and G5 = 79 its double octave; the
    // second course still gives G5 as partial 3.
    let s = Solver::new(&uke(true));
    assert_eq!(harmonic(&s, 0, 67, None), Some((0, 0, 2)));
    assert_eq!(harmonic(&s, 0, 79, None), Some((1, 0, 3)));
}

#[test]
fn two_courses_at_the_same_pitch_give_the_one_nearer_the_bass_edge() {
    let s = Solver::new(&model(&[&[45], &[50], &[50], &[59]], &[0; 4], 20));
    assert_eq!(harmonic(&s, 0, 62, None), Some((1, 0, 2)));
}

#[test]
fn a_harmonic_prefers_a_silent_course_then_a_ringing_one_then_a_held_one() {
    let s = Solver::new(&steel6());
    let request = [Request { key: 64, course: None, harmonic: true }];
    let mut out = [None];
    // E4 is partial 3 of the fifth string and partial 4 of the sixth. With the fifth held,
    // the sixth is taken although its partial is higher.
    let mut held = FREE;
    held[1] = Some(3);
    assert_eq!(on_board(&s, &Board::held(0, &held), &request, &mut out), [Some((0, 0))]);
    assert_eq!(out[0].map(|p| p.partial), Some(4));
    // With both held it takes the lower partial and interrupts that note; it is still a
    // harmonic, never an ordinary E4.
    held[0] = Some(3);
    assert_eq!(on_board(&s, &Board::held(0, &held), &request, &mut out), [Some((1, 0))]);
    assert_eq!(out[0].map(|p| p.partial), Some(3));
}

#[test]
fn harmonics_and_ordinary_notes_share_a_chord_without_sharing_a_course() {
    let s = Solver::new(&steel6());
    // E2 fretted nowhere (open sixth) with the harmonic E4: the sixth string is taken by the
    // ordinary note, so the harmonic goes to the fifth as partial 3.
    let requests = [
        Request { key: 40, course: None, harmonic: false },
        Request { key: 64, course: None, harmonic: true },
    ];
    let mut out = [None; 2];
    assert_eq!(
        on_board(&s, &Board::held(0, &FREE), &requests, &mut out),
        [Some((0, 0)), Some((1, 0))]
    );
    assert_eq!(out.map(|p| p.map(|p| p.partial)), [Some(0), Some(3)]);
}

#[test]
fn the_documented_offsets_of_the_harmonic_keys_are_those_of_whole_multiples() {
    // Cents by which partial n of an ideal string differs from the key that names it.
    let offsets: Vec<f64> = HARMONIC_KEYS
        .iter()
        .map(|&(semitones, partial)| {
            1200.0 * f64::from(partial).log2() - 100.0 * f64::from(semitones)
        })
        .collect();
    for (got, want) in offsets.iter().zip([0.0, 1.955, 0.0, -13.686]) {
        assert!((got - want).abs() < 0.001, "{got}");
    }
}

// ---- Reach as a distance along the neck ----

use wingfret_acoustic_models as models;

/// The same hand covers more frets up the neck and on a shorter scale: frets narrow.
#[test]
fn the_same_hand_covers_more_frets_up_the_neck_and_on_a_short_scale() {
    let long = Solver::new(&models::steel6());
    // 648 mm: three frets above the first, as the fret-count rule had it everywhere.
    assert_eq!([1, 3, 5].map(|h| long.reach_top(h) - h), [3, 3, 3]);
    assert_eq!([7, 10, 12].map(|h| long.reach_top(h) - h), [4, 5, 6]);
    let nylon = Solver::new(&models::nylon6());
    assert_eq!([1, 7, 12].map(|h| nylon.reach_top(h) - h), [3, 4, 6]);
    let tenor = Solver::new(&models::uke4(models::UkeScale::Tenor, models::UkeTuning::HighG));
    let concert = Solver::new(&models::uke4(models::UkeScale::Concert, models::UkeTuning::HighG));
    assert_eq!([1, 5, 10].map(|h| tenor.reach_top(h) - h), [4, 6, 9]);
    assert_eq!([1, 5, 10].map(|h| concert.reach_top(h) - h), [5, 7, 10]);
    // The two directions agree: the lowest index fret that covers a fret, covers it.
    for s in [&long, &nylon, &tenor, &concert] {
        for fret in 1..=20u8 {
            let bottom = s.reach_bottom(fret);
            assert!(s.reach_top(bottom) >= fret, "fret {fret} from {bottom}");
            assert!(
                bottom == 0 || s.reach_top(bottom - 1) < fret,
                "fret {fret}: {bottom} is lowest"
            );
        }
    }
}

/// The same span in frets is a stretch low on a long neck and none high on it or on a
/// ukulele.
#[test]
fn the_same_fret_span_is_a_stretch_low_and_none_high() {
    let s = Solver::new(&steel6());
    // Codex's case: F sharp 2, D3 and D sharp 3 with nothing held. Both answers span four
    // frets. Counting frets, the solver chose frets 2, 5 and 1, which lie 126.1 mm apart;
    // by distance it chooses 2, the open D string and 6, which lie 119.1 mm apart. The same
    // with the hand remembered at the first fret.
    let want = [Some((0, 2)), Some((2, 0)), Some((1, 6))];
    assert_eq!(solve(&s, 0, &FREE, &keys(&[42, 50, 51])), want);
    let board = Board { hand: Some(1), ..Board::default() };
    let mut out = [None; 3];
    assert_eq!(on_board(&s, &board, &keys(&[42, 50, 51]), &mut out), want);
    // With the hand at the tenth fret, four frets up are inside the hand: F sharp 3 is taken
    // at fret 14 on the lowest string, with no shift. Before, fret 14 was outside a
    // three-fret hand and the note went one fret under the hand, to fret 9 on the next string.
    let board = Board { hand: Some(10), ..Board::default() };
    let mut out = [None; 1];
    assert_eq!(on_board(&s, &board, &keys(&[54]), &mut out)[0], Some((0, 14)));
    // Low on the neck nothing changes: with the hand at 3 the reach still ends at fret 6.
    assert_eq!(s.reach_top(3), 6);
}

/// The hand after a slide: it moves only as far as it must, by distance.
#[test]
fn the_hand_follows_a_slide_by_distance() {
    let s = Solver::new(&steel6());
    assert_eq!(s.hand_after(None, 5), 5);
    // Up from the fifth fret to the twelfth: the little finger takes the twelfth, and the
    // index comes to the eighth, four narrow frets below. The fret-count rule said the ninth.
    assert_eq!(s.hand_after(Some(5), 12), 8);
    // Down again to the third: the index takes it.
    assert_eq!(s.hand_after(Some(8), 3), 3);
    // Inside the hand nothing moves.
    assert_eq!(s.hand_after(Some(8), 11), 8);
    // Low on the neck the two rules agree.
    assert_eq!(s.hand_after(Some(1), 6), 3);
    let concert = Solver::new(&models::uke4(models::UkeScale::Concert, models::UkeTuning::HighG));
    assert_eq!(concert.hand_after(Some(1), 7), 2);
}

/// A short course is defined at its first fret; the neck is its length carried back to the
/// nut, so a short course of the right length leaves every reach as it was, and the frets
/// are absolute on that neck.
#[test]
fn a_short_course_measures_reach_on_the_whole_neck() {
    let plain = Solver::new(&steel6());
    let mut def = steel6();
    def.courses[0].first_fret = 5;
    let member = usize::from(def.courses[0].members[0]);
    def.members[member].scale_length_m /= (5.0f64 / 12.0).exp2();
    let short = Solver::new(&def);
    for hand in 0..=20u8 {
        assert_eq!(short.reach_top(hand), plain.reach_top(hand), "hand {hand}");
        assert_eq!(short.reach_bottom(hand), plain.reach_bottom(hand), "fret {hand}");
    }
    // The short course's own frets start at its first fret: its open pitch is fret 5, which
    // costs the hand nothing, and two frets up is absolute fret 7.
    assert_eq!(
        solve(
            &short,
            0,
            &FREE,
            &[Request { key: 42, course: Some(CourseIndex(0)), harmonic: false }]
        ),
        [Some((0, 7))]
    );
}
