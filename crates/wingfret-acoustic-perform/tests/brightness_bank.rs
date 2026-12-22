//! Velocity to brightness through the real string bank and transducers: what the two slopes
//! of a definition do to the sound, per gesture, between a soft and a loud note.

use std::f64::consts::PI;
use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, Control, Controls, CourseIndex, Gesture, Main, Note, OutputBuses,
    RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_models::{UkeScale, UkeTuning, nylon6, steel6, steel12, uke4};
use wingfret_acoustic_perform::engine::Engine;
use wingfret_acoustic_perform::solver::HARMONIC_KEYS;

const FS: f64 = 48_000.0;
const BLOCK: usize = 128;
/// 80 to 350 ms after the strike: the sustained part, past the strike itself.
const WINDOW: (usize, usize) = (3840, 16_800);
/// The soft and loud notes the dynamics are judged between: MIDI velocities 40 and 110.
const SOFT: f32 = 40.0 / 127.0;
const LOUD: f32 = 110.0 / 127.0;

fn models() -> Vec<(&'static str, AcousticDef)> {
    vec![
        ("steel6", steel6()),
        ("steel12", steel12()),
        ("nylon6", nylon6()),
        ("uke4-concert-high-g", uke4(UkeScale::Concert, UkeTuning::HighG)),
        ("uke4-tenor-low-g", uke4(UkeScale::Tenor, UkeTuning::LowG)),
    ]
}

fn with_slopes(def: &AcousticDef, hardness: f32, octaves: f32) -> AcousticDef {
    let mut def = def.clone();
    def.velocity_hardness = hardness;
    def.velocity_contact_octaves = octaves;
    def
}

fn open_key(def: &AcousticDef, course: usize) -> u8 {
    let c = &def.courses[course];
    def.members[usize::from(c.members[usize::from(c.primary_member.min(c.count - 1))])].open_midi
}

/// The open note of one course on the main bus with the piezo alone, to the end of the window.
fn render(def: &AcousticDef, course: usize, key: u8, velocity: f32, gesture: Gesture) -> Vec<f32> {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    let mut e: Engine<AcousticBank, AcousticTransducers> =
        Engine::prepare(def, FS as f32, BLOCK, controls, 67).unwrap();
    let on = AcousticEvent::NoteOn {
        note: Note { channel: 0, key, note_id: None },
        velocity,
        course: Some(CourseIndex(course as u8)),
        stroke: Stroke::Down,
        gesture,
    };
    let mut audio = vec![0.0f32; WINDOW.1.next_multiple_of(BLOCK)];
    for (i, block) in audio.chunks_mut(BLOCK).enumerate() {
        let events = [Timed { offset_samples: 0, event: on }];
        let out = OutputBuses { main: Main::Mono(block), mic: None, piezo: None };
        e.render(Transport::default(), &[], if i == 0 { &events } else { &[] }, out).unwrap();
    }
    assert!(audio.iter().all(|x| x.is_finite()));
    assert_eq!(e.counters().unplaced, 0);
    audio
}

/// Power around the fundamental, in 1.5 to 4.5 kHz and in 4.5 to 9 kHz.
fn bands(audio: &[f32], f1: f64) -> [f64; 3] {
    let x = &audio[WINDOW.0..WINDOW.1];
    let n = x.len();
    let windowed: Vec<f64> = x
        .iter()
        .enumerate()
        .map(|(i, &s)| f64::from(s) * (0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos()))
        .collect();
    let mut power = [0.0f64; 3];
    for (band, (lo, hi)) in
        [(f1 * 0.9, f1 * 1.1), (1500.0, 4500.0), (4500.0, 9000.0)].into_iter().enumerate()
    {
        let (k0, k1) = ((lo * n as f64 / FS) as usize, (hi * n as f64 / FS) as usize);
        let step = ((k1 - k0) / 120).max(1);
        for k in (k0..=k1).step_by(step) {
            let w = 2.0 * PI * k as f64 / n as f64;
            let (re, im) = windowed.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, &s)| {
                (re + s * (w * i as f64).cos(), im + s * (w * i as f64).sin())
            });
            power[band] += (re * re + im * im) * step as f64;
        }
    }
    power
}

fn db(power_ratio: f64) -> f64 {
    10.0 * power_ratio.max(1e-30).log10()
}

/// How much brighter the loud note is than the soft one, relative to the fundamental, in the
/// two bands; averaged over the courses of the definition.
fn swing(def: &AcousticDef, gesture: Gesture) -> (f64, f64) {
    let (mut mid, mut high) = (0.0, 0.0);
    let courses = def.courses.len();
    for course in 0..courses {
        let key = open_key(def, course);
        let f1 = 440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0);
        let soft = bands(&render(def, course, key, SOFT, gesture), f1);
        let loud = bands(&render(def, course, key, LOUD, gesture), f1);
        mid += db(loud[1] / loud[0]) - db(soft[1] / soft[0]);
        high += db(loud[2] / loud[0]) - db(soft[2] / soft[0]);
    }
    (mid / courses as f64, high / courses as f64)
}

/// With both slopes at zero, as in every launch definition today, velocity changes level and
/// nothing else.
#[test]
fn zero_slopes_leave_the_spectrum_alone() {
    for (name, def) in models() {
        assert_eq!((def.velocity_hardness, def.velocity_contact_octaves), (0.0, 0.0), "{name}");
        for gesture in [Gesture::Pick, Gesture::Finger] {
            let (mid, high) = swing(&def, gesture);
            assert!(mid.abs() < 0.05 && high.abs() < 0.05, "{name} {gesture:?}: {mid} {high}");
        }
    }
}

/// What the slopes can reach, per gesture, at the steepest contact slope with and without a
/// moderate hardness slope. Each slope brightens; together they brighten more; the order of
/// the gestures is pick or nail, then finger, then thumb.
#[test]
fn each_slope_brightens_the_loud_note_and_the_reach_is_reported() {
    for (name, def) in models() {
        let contact = with_slopes(&def, 0.0, 5.5);
        let hardness = with_slopes(&def, 0.3, 0.0);
        let both = with_slopes(&def, 0.3, 5.5);
        let pick_contact = swing(&contact, Gesture::Pick);
        let pick_hardness = swing(&hardness, Gesture::Pick);
        let pick_both = swing(&both, Gesture::Pick);
        let nail = swing(&both, Gesture::Nail);
        let finger = swing(&both, Gesture::Finger);
        let thumb = swing(&both, Gesture::Thumb);
        println!(
            "{name}: loud against soft, 1.5-4.5 kHz / 4.5-9 kHz re fundamental: pick contact only {:+.1} / {:+.1} dB, pick hardness only {:+.1} / {:+.1}, pick both {:+.1} / {:+.1}, nail {:+.1} / {:+.1}, finger {:+.1} / {:+.1}, thumb {:+.1} / {:+.1}",
            pick_contact.0,
            pick_contact.1,
            pick_hardness.0,
            pick_hardness.1,
            pick_both.0,
            pick_both.1,
            nail.0,
            nail.1,
            finger.0,
            finger.1,
            thumb.0,
            thumb.1
        );
        for (what, s) in [("contact", pick_contact), ("hardness", pick_hardness)] {
            assert!(s.0 > 1.0 && s.1 > 1.0, "{name} pick {what}: {s:?}");
        }
        assert!(pick_both.0 > pick_contact.0 && pick_both.1 > pick_contact.1, "{name}");
        assert!(pick_both.0 > pick_hardness.0 && pick_both.1 > pick_hardness.1, "{name}");
        // Flesh and nail take the contact slope alone.
        assert_eq!(swing(&contact, Gesture::Finger), finger, "{name}: hardness is the pick's");
        assert!(finger.1 > thumb.1 && thumb.1 > 1.0, "{name}: {finger:?} {thumb:?}");
        assert!(nail.1 > finger.1, "{name}: {nail:?} {finger:?}");
    }
}

/// Headroom at both ends of the velocity range with the steepest slopes: the loudest note is
/// no louder at its peak than the same note without the slopes by more than a few dB, and the
/// softest is not lost.
#[test]
fn the_steepest_slopes_keep_headroom_at_both_velocity_ends() {
    let peak = |audio: &[f32]| audio.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
    let (mut most, mut least) = (f64::MIN, f64::MAX);
    for (name, def) in models() {
        let steep = with_slopes(&def, 1.0, 5.5);
        for course in 0..def.courses.len() {
            let key = open_key(&def, course);
            for velocity in [1.0f32 / 127.0, 1.0] {
                for gesture in [Gesture::Pick, Gesture::Finger, Gesture::Thumb, Gesture::Nail] {
                    let plain = peak(&render(&def, course, key, velocity, gesture));
                    let bright = peak(&render(&steep, course, key, velocity, gesture));
                    let change = 20.0 * f64::from(bright / plain).log10();
                    most = most.max(change);
                    least = least.min(change);
                    assert!(bright <= 1.0, "{name} course {course} {gesture:?}: peak {bright}");
                    assert!(
                        (-9.0..=6.0).contains(&change),
                        "{name} course {course} {gesture:?} at {velocity}: {change:+.1} dB"
                    );
                }
            }
        }
    }
    println!("peak against the same note without slopes: {least:+.1} to {most:+.1} dB");
}

/// A picked harmonic takes both slopes and stays the harmonic it was.
#[test]
fn a_bright_harmonic_is_still_the_harmonic() {
    let def = with_slopes(&steel6(), 1.0, 5.5);
    for course in [0usize, 3, 5] {
        let open = open_key(&def, course);
        let f1 = 440.0 * 2f64.powf((f64::from(open) - 69.0) / 12.0);
        for (semitones, partial) in HARMONIC_KEYS {
            for velocity in [SOFT, 1.0] {
                let audio = render(&def, course, open + semitones, velocity, Gesture::Harmonic);
                let at = |k: f64| bands(&audio, k * f1)[0];
                let fundamental_db = db(at(1.0) / at(f64::from(partial)));
                assert!(
                    fundamental_db <= -30.0,
                    "course {course} partial {partial} at {velocity}: {fundamental_db:.1} dB"
                );
            }
        }
    }
}
