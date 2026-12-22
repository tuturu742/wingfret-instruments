//! Natural harmonics through the real string bank and transducers: what the gesture does to
//! the sound, on every course of every launch definition.

use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, Control, Controls, CourseIndex, Gesture, Main, Note, OutputBuses,
    RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_models::{UkeScale, UkeTuning, nylon6, steel6, steel12, uke4};
use wingfret_acoustic_perform::engine::Engine;
use wingfret_acoustic_perform::solver::HARMONIC_KEYS;
use wingfret_measure::{Spectrum, cents};

const FS: f64 = 48_000.0;
const BLOCK: usize = 128;
const FRAMES: usize = 48_000;
/// For the measurement after the finger has lifted: 0.2 to 2.2 s.
const LONG_FRAMES: usize = 105_600;

fn models() -> Vec<(&'static str, AcousticDef)> {
    vec![
        ("steel6", steel6()),
        ("steel12", steel12()),
        ("nylon6", nylon6()),
        ("uke4-concert-high-g", uke4(UkeScale::Concert, UkeTuning::HighG)),
        ("uke4-concert-low-g", uke4(UkeScale::Concert, UkeTuning::LowG)),
        ("uke4-tenor-high-g", uke4(UkeScale::Tenor, UkeTuning::HighG)),
        ("uke4-tenor-low-g", uke4(UkeScale::Tenor, UkeTuning::LowG)),
    ]
}

/// One second of one note on one course, on the main bus with the piezo alone.
fn render(def: &AcousticDef, key: u8, course: u8, gesture: Gesture) -> (Vec<f32>, u64) {
    render_frames(def, key, course, gesture, FRAMES)
}

fn render_frames(
    def: &AcousticDef,
    key: u8,
    course: u8,
    gesture: Gesture,
    frames: usize,
) -> (Vec<f32>, u64) {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    let mut e: Engine<AcousticBank, AcousticTransducers> =
        Engine::prepare(def, FS as f32, BLOCK, controls, 67).unwrap();
    let on = AcousticEvent::NoteOn {
        note: Note { channel: 0, key, note_id: None },
        velocity: 1.0,
        course: Some(CourseIndex(course)),
        stroke: Stroke::Down,
        gesture,
    };
    let mut audio = vec![0.0f32; frames];
    for (i, block) in audio.chunks_mut(BLOCK).enumerate() {
        let events = [Timed { offset_samples: 0, event: on }];
        let out = OutputBuses { main: Main::Mono(block), mic: None, piezo: None };
        e.render(Transport::default(), &[], if i == 0 { &events } else { &[] }, out).unwrap();
    }
    assert!(audio.iter().all(|x| x.is_finite()));
    (audio, e.counters().unplaced)
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.max(1e-12).log10()
}

/// What one harmonic did, against the same course played open with a pick.
struct Heard {
    /// The sounding partial against the same partial of the open note, in cents.
    own_cents: f64,
    /// Against a whole multiple of the open note's first partial: the string's stiffness.
    stretch_cents: f64,
    /// Fundamental, and the strongest partial below `2 n` that is not a multiple of `n`,
    /// relative to the sounding partial.
    fundamental_db: f64,
    other_db: f64,
}

fn hear(def: &AcousticDef, course: usize) -> Vec<(u8, Heard)> {
    let slot = usize::from(def.courses[course].primary_member.min(def.courses[course].count - 1));
    let open_key = def.members[usize::from(def.courses[course].members[slot])].open_midi;
    let nominal = 440.0 * 2f64.powf((f64::from(open_key) - 69.0) / 12.0);
    let (plain, _) = render(def, open_key, course as u8, Gesture::Pick);
    let plain = Spectrum::new(&plain, FS, 7200, 36_000, 8);
    let (f1, _) = plain.peak(nominal * 0.97, nominal * 1.03).expect("open note");
    HARMONIC_KEYS
        .iter()
        .map(|&(semitones, partial)| {
            let n = f64::from(partial);
            let (audio, unplaced) =
                render(def, open_key + semitones, course as u8, Gesture::Harmonic);
            assert_eq!(unplaced, 0);
            let s = Spectrum::new(&audio, FS, 7200, 36_000, 8);
            let near = |spectrum: &Spectrum, k: f64| {
                spectrum.peak(k * f1 * 0.985, k * f1 * 1.015).unwrap_or((k * f1, 0.0))
            };
            let (hz, amp) = near(&s, n);
            let others = (1..2 * u32::from(partial))
                .filter(|k| k % u32::from(partial) != 0)
                .map(|k| near(&s, f64::from(k)).1)
                .fold(0.0, f64::max);
            let heard = Heard {
                own_cents: cents(hz, near(&plain, n).0),
                stretch_cents: cents(hz, n * f1),
                fundamental_db: db(near(&s, 1.0).1 / amp),
                other_db: db(others / amp),
            };
            (partial, heard)
        })
        .collect()
}

/// One member of each course of `def` on its own, so that the two strings of a pair can be
/// told apart: in the course's sum their overtones fall on the same frequencies.
fn isolated(def: &AcousticDef, slot: usize) -> AcousticDef {
    let mut alone = def.clone();
    alone.members.clear();
    for (c, course) in alone.courses.iter_mut().enumerate() {
        let member = course.members[slot.min(usize::from(course.count) - 1)];
        alone.members.push(def.members[usize::from(member)]);
        course.members = [c as u8, 0];
        course.count = 1;
        course.primary_member = 0;
    }
    alone
}

/// Every string of every launch definition, one at a time.
fn strings() -> Vec<(String, AcousticDef)> {
    let mut all = Vec::new();
    for (name, def) in models() {
        if def.courses.iter().any(|c| c.count == 2) {
            all.push((format!("{name} first strings"), isolated(&def, 0)));
            all.push((format!("{name} second strings"), isolated(&def, 1)));
        } else {
            all.push((name.to_string(), def));
        }
    }
    all
}

/// The harmonic is the string's own partial: not a tempered note and not a whole multiple of
/// the fundamental, because a stiff string's partials run sharp. Everything else is far down.
#[test]
fn a_harmonic_sounds_the_strings_own_partial_and_little_else() {
    let (mut worst_fundamental, mut worst_other, mut most_stretch) = (f64::MIN, f64::MIN, 0.0f64);
    for (name, def) in strings() {
        for course in 0..def.courses.len() {
            for (partial, heard) in hear(&def, course) {
                let what = format!("{name}, course {course}, partial {partial}");
                assert!(heard.own_cents.abs() <= 0.05, "{what}: {:+.3} cents", heard.own_cents);
                assert!(heard.fundamental_db <= -35.0, "{what}: {:.1} dB", heard.fundamental_db);
                assert!(heard.other_db <= -30.0, "{what}: others {:.1} dB", heard.other_db);
                assert!(heard.stretch_cents >= -0.05, "{what}: flat of a whole multiple");
                worst_fundamental = worst_fundamental.max(heard.fundamental_db);
                worst_other = worst_other.max(heard.other_db);
                most_stretch = most_stretch.max(heard.stretch_cents);
            }
        }
    }
    println!(
        "fundamental at most {worst_fundamental:.1} dB, other partials at most {worst_other:.1} dB, \
         sharpest against a whole multiple {most_stretch:+.2} cents"
    );
}

/// On the octave courses of the twelve-string both strings are touched at the same fraction,
/// so the course sounds the target and the octave string's own harmonic an octave above it.
#[test]
fn an_octave_pair_sounds_the_harmonic_and_its_octave() {
    let def = steel12();
    let octave_courses: Vec<usize> = (0..def.courses.len())
        .filter(|&c| {
            let m = def.courses[c].members;
            def.courses[c].count == 2
                && def.members[usize::from(m[0])].open_midi
                    != def.members[usize::from(m[1])].open_midi
        })
        .collect();
    assert_eq!(octave_courses, [0, 1, 2, 3]);
    for &course in &octave_courses {
        let low = isolated(&def, usize::from(def.courses[course].primary_member));
        let high = isolated(&def, 1 - usize::from(def.courses[course].primary_member));
        let open_key = low.members[usize::from(low.courses[course].members[0])].open_midi;
        let f1 = 440.0 * 2f64.powf((f64::from(open_key) - 69.0) / 12.0);
        for (semitones, partial) in HARMONIC_KEYS {
            let n = f64::from(partial);
            let key = open_key + semitones;
            let level = |def: &AcousticDef, k: f64| {
                let (audio, _) = render(def, key, course as u8, Gesture::Harmonic);
                let s = Spectrum::new(&audio, FS, 7200, 36_000, 8);
                s.peak(k * f1 * 0.985, k * f1 * 1.015).map_or(0.0, |p| p.1)
            };
            // Alone, each string is asked for its own harmonic of the same number: the high
            // string is forced to the course, so its key is an octave above.
            let what = format!("course {course}, partial {partial}");
            let target = level(&low, n);
            assert!(target > 0.0, "{what}");
            let (octave_audio, unplaced) = render(&high, key + 12, course as u8, Gesture::Harmonic);
            assert_eq!(unplaced, 0, "{what}");
            let s = Spectrum::new(&octave_audio, FS, 7200, 36_000, 8);
            let octave = s.peak(2.0 * n * f1 * 0.985, 2.0 * n * f1 * 1.015).map_or(0.0, |p| p.1);
            let below = s.peak(n * f1 * 0.985, n * f1 * 1.015).map_or(0.0, |p| p.1);
            assert!(
                db(below / octave) <= -30.0,
                "{what}: the high string has nothing at the target"
            );
            // Together, through the engine as a pair: both are there.
            let (pair, _) = render(&def, key, course as u8, Gesture::Harmonic);
            let s = Spectrum::new(&pair, FS, 7200, 36_000, 8);
            let at = |k: f64| s.peak(k * f1 * 0.985, k * f1 * 1.015).map_or(0.0, |p| p.1);
            // The target is the low string's, untouched by the high one.
            let target_db = db(at(n) / target);
            assert!(target_db.abs() <= 0.5, "{what}: target {target_db:+.1} dB");
            // The octave is the high string's. From partial 3 up the low string has next to
            // nothing there, because it is struck on the node of its own partial 2 n. For
            // partial 2 the strike stays at the pluck control, the low string's partial 4
            // lands on the same frequency, and the two add or cancel by a few dB.
            let octave_db = db(at(2.0 * n) / octave);
            let low_there_db = db(level(&low, 2.0 * n) / octave);
            if partial == 2 {
                assert!(octave_db.abs() <= 9.0, "{what}: octave {octave_db:+.1} dB");
            } else {
                assert!(low_there_db <= -30.0, "{what}: low string {low_there_db:+.1} dB");
                assert!(octave_db.abs() <= 0.5, "{what}: octave {octave_db:+.1} dB");
            }
        }
    }
}

/// From GLM's review: the limits above are read from a window in which the finger is still
/// down part of the time, so look again after it has lifted, over 0.2 to 2.2 s. Two figures,
/// because the harmonic dies away faster than what is left of the fundamental and their ratio
/// drifts with time: the fundamental against the harmonic, and the fundamental against that
/// of the same string played open with a pick at the pluck control's position, which does not
/// drift. The harmonic may be struck nearer the saddle than that open note, so the second
/// figure compares with the standard open note and is not the touch's loss alone.
#[test]
fn the_fundamental_stays_away_after_the_finger_lifts() {
    let (mut worst_removed, mut worst_ratio) = (f64::MIN, f64::MIN);
    for (name, def) in strings() {
        for course in 0..def.courses.len() {
            let open_key = def.members[usize::from(def.courses[course].members[0])].open_midi;
            let f1 = 440.0 * 2f64.powf((f64::from(open_key) - 69.0) / 12.0);
            let level = |audio: &[f32], k: f64| {
                let s = Spectrum::new(audio, FS, 9600, 96_000, 2);
                s.peak(k * f1 * 0.985, k * f1 * 1.015).map_or(0.0, |p| p.1)
            };
            let (open, _) = render_frames(&def, open_key, course as u8, Gesture::Pick, LONG_FRAMES);
            let open_fundamental = level(&open, 1.0);
            for (semitones, partial) in HARMONIC_KEYS {
                let (audio, _) = render_frames(
                    &def,
                    open_key + semitones,
                    course as u8,
                    Gesture::Harmonic,
                    LONG_FRAMES,
                );
                let what = format!("{name}, course {course}, partial {partial}");
                // A silent render would pass every ratio below.
                let harmonic = level(&audio, f64::from(partial));
                assert!(open_fundamental > 1e-6 && harmonic > 1e-6, "{what}: nothing to measure");
                let removed_db = db(level(&audio, 1.0) / open_fundamental);
                let ratio_db = db(level(&audio, 1.0) / harmonic);
                // Measured -46.5 dB on the launch definitions, whose brightness slopes are zero
                // (-42.7 dB before the bass strings got eight dispersion stages).
                // GLM read -39.8 dB at the softest velocity with both slopes at their maximum,
                // on the earlier bank:
                // whoever sets the slopes will meet this limit and should decide it then, with
                // the fitted values in hand.
                assert!(removed_db <= -40.0, "{what}: {removed_db:.1} dB of the open note's");
                assert!(ratio_db <= -20.0, "{what}: {ratio_db:.1} dB under the harmonic");
                worst_removed = worst_removed.max(removed_db);
                worst_ratio = worst_ratio.max(ratio_db);
            }
        }
    }
    println!(
        "after the finger lifts the fundamental is at most {worst_removed:.1} dB of the open \
         note's and at most {worst_ratio:.1} dB under the harmonic"
    );
}
