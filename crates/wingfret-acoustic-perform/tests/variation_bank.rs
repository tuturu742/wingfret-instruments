//! Seeded variation through the real string bank and transducers: how far the partials of a
//! repeated open note move between strikes at full amount.

use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, Control, Controls, CourseIndex, Gesture, Main, Note, OutputBuses,
    RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_models::{UkeScale, UkeTuning, nylon6, steel6, steel12, uke4};
use wingfret_acoustic_perform::engine::Engine;
use wingfret_measure::Spectrum;

const FS: f64 = 48_000.0;
const BLOCK: usize = 128;
const FRAMES: usize = 12_032;
const STRIKES: u64 = 24;
const PARTIALS: usize = 8;

fn models() -> Vec<(&'static str, AcousticDef)> {
    vec![
        ("steel6", steel6()),
        ("steel12", steel12()),
        ("nylon6", nylon6()),
        ("uke4-concert-high-g", uke4(UkeScale::Concert, UkeTuning::HighG)),
        ("uke4-tenor-low-g", uke4(UkeScale::Tenor, UkeTuning::LowG)),
    ]
}

/// Levels of the first partials of one open note, in dB. Each strike is the first after a
/// prepare with its own seed, which draws from the same distribution as successive strikes.
fn partials(
    def: &AcousticDef,
    course: usize,
    amount: f32,
    pluck_m: f32,
    seed: u64,
) -> [f64; PARTIALS] {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    controls.set(Control::Variation, amount);
    controls.set(Control::PluckPosM, pluck_m);
    let mut e: Engine<AcousticBank, AcousticTransducers> =
        Engine::prepare(def, FS as f32, BLOCK, controls, seed).unwrap();
    let c = &def.courses[course];
    let key = def.members[usize::from(c.members[usize::from(c.primary_member.min(c.count - 1))])]
        .open_midi;
    let on = AcousticEvent::NoteOn {
        note: Note { channel: 0, key, note_id: None },
        velocity: 0.6,
        course: Some(CourseIndex(course as u8)),
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    };
    let mut audio = vec![0.0f32; FRAMES];
    for (i, block) in audio.chunks_mut(BLOCK).enumerate() {
        let events = [Timed { offset_samples: 0, event: on }];
        let out = OutputBuses { main: Main::Mono(block), mic: None, piezo: None };
        e.render(Transport::default(), &[], if i == 0 { &events } else { &[] }, out).unwrap();
    }
    let f1 = 440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0);
    let s = Spectrum::new(&audio, FS, 960, 9600, 4);
    let mut levels = [0.0; PARTIALS];
    for (k, level) in levels.iter_mut().enumerate() {
        let f = (k + 1) as f64 * f1;
        let amp = s.peak(f * 0.98, f * 1.03).map_or(0.0, |p| p.1);
        *level = 20.0 * amp.max(1e-12).log10();
    }
    levels
}

/// Over the strikes: the largest range of any partial's level, which partial that is and how
/// far it lies under the fundamental in the plain strike, and the range of the fundamental.
struct Spread {
    worst_db: f64,
    partial: usize,
    under_fundamental_db: f64,
    fundamental_db: f64,
}

fn spread(def: &AcousticDef, course: usize, pluck_m: f32) -> Spread {
    let all: Vec<[f64; PARTIALS]> =
        (0..STRIKES).map(|seed| partials(def, course, 1.0, pluck_m, 1000 + seed)).collect();
    let plain = partials(def, course, 0.0, pluck_m, 1);
    let range = |k: usize| {
        let (lo, hi) =
            all.iter().fold((f64::MAX, f64::MIN), |(lo, hi), l| (lo.min(l[k]), hi.max(l[k])));
        hi - lo
    };
    // Partials that are next to nothing in the plain strike are left out: their level is
    // decided by the notch, with or without variation.
    let strongest = plain.iter().cloned().fold(f64::MIN, f64::max);
    let (mut worst_db, mut worst) = (0.0, 0);
    for k in 0..PARTIALS {
        if plain[k] > strongest - 30.0 && range(k) > worst_db {
            (worst_db, worst) = (range(k), k);
        }
    }
    Spread {
        worst_db,
        partial: worst + 1,
        under_fundamental_db: plain[0] - plain[worst],
        fundamental_db: range(0),
    }
}

/// From GLM's review. At full amount, on every open course of five definitions: the
/// fundamental moves by the strength range and little more, and no partial that matters moves
/// by more than a few dB, although the default pluck position lies near a node on several.
#[test]
fn partials_of_a_repeated_note_move_by_a_few_db_and_never_jump() {
    let (mut most, mut most_fundamental) = (0.0f64, 0.0f64);
    for (name, def) in models() {
        for course in 0..def.courses.len() {
            let s = spread(&def, course, 0.12);
            println!(
                "{name} course {course}: partial {} moves {:.1} dB and lies {:.1} dB under the \
                 fundamental; fundamental {:.1} dB",
                s.partial, s.worst_db, s.under_fundamental_db, s.fundamental_db
            );
            assert!(s.fundamental_db <= 3.2, "{name} course {course}");
            assert!(s.worst_db <= 6.0, "{name} course {course}");
            most = most.max(s.worst_db);
            most_fundamental = most_fundamental.max(s.fundamental_db);
        }
    }
    println!(
        "over {STRIKES} strikes the fundamental moves by at most {most_fundamental:.1} dB and \
         any partial within 30 dB of the strongest by at most {most:.1} dB"
    );
}

/// The same with the pluck control set on a node: a quarter of the open string, where partial
/// 4 and 8 are next to nothing. The notched partials are left out, as in the plain strike
/// their level is the notch's; the others still move by a few dB only.
#[test]
fn a_pluck_position_on_a_node_does_not_make_the_other_partials_jump() {
    for (name, def, course) in [
        ("steel6", steel6(), 0usize),
        ("steel6", steel6(), 5),
        ("uke4-concert-high-g", uke4(UkeScale::Concert, UkeTuning::HighG), 1),
    ] {
        let member = usize::from(def.courses[course].members[0]);
        let quarter_m = (def.members[member].scale_length_m / 4.0) as f32;
        let s = spread(&def, course, quarter_m);
        println!(
            "{name} course {course}, pluck at {quarter_m:.3} m: partial {} moves {:.1} dB and \
             lies {:.1} dB under the fundamental; fundamental {:.1} dB",
            s.partial, s.worst_db, s.under_fundamental_db, s.fundamental_db
        );
        assert!(s.fundamental_db <= 3.2 && s.worst_db <= 6.0, "{name} course {course}");
    }
}

/// The strength draw multiplies the strength after the model's curve, so its spread in dB is
/// the same whatever the model's exponent.
#[test]
fn the_level_spread_is_the_same_for_any_velocity_exponent() {
    let range = |exponent: f32| {
        let mut def = steel6();
        def.velocity_exponent = exponent;
        spread(&def, 2, 0.12).fundamental_db
    };
    let (linear, steep) = (range(1.0), range(1.62));
    assert!((linear - steep).abs() < 0.05, "{linear:.2} dB against {steep:.2} dB");
}
