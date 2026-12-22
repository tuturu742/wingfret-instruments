//! The same open note at every sample rate the contract accepts, through the engine, the bank
//! and the transducers. A filter that failed to scale with the rate would show as a pitch or a
//! level that moves with the rate, which a check that each rate only makes a sound cannot see.
//! Everything is compared with the same note rendered at 48 kHz.

use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, Control, Controls, CourseIndex, Gesture, Main, Note, OutputBuses,
    RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_models::{UkeScale, UkeTuning, nylon6, steel6, steel12, uke4};
use wingfret_acoustic_perform::engine::Engine;
use wingfret_measure::{Spectrum, Window, cents};

/// Every rate the bank and the transducers accept.
const RATES: [f64; 6] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0];
const REFERENCE_HZ: f64 = 48_000.0;
const BLOCK: usize = 128;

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

/// One open note, picked at 0.8, on the main bus with the piezo alone, 1.5 s.
fn render(def: &AcousticDef, key: u8, course: usize, fs: f64) -> Vec<f32> {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 1.0);
    let mut e =
        Engine::<AcousticBank, AcousticTransducers>::prepare(def, fs as f32, BLOCK, controls, 67)
            .expect("the engine prepares");
    let mut audio = vec![0.0f32; (1.5 * fs) as usize + BLOCK];
    for (i, block) in audio.chunks_mut(BLOCK).enumerate() {
        let events = [Timed {
            offset_samples: 0,
            event: AcousticEvent::NoteOn {
                note: Note { channel: 0, key, note_id: None },
                velocity: 0.8,
                course: Some(CourseIndex(course as u8)),
                stroke: Stroke::Down,
                gesture: Gesture::Pick,
            },
        }];
        e.render(
            Transport::default(),
            &[],
            if i == 0 { &events } else { &[] },
            OutputBuses { main: Main::Mono(block), mic: None, piezo: None },
        )
        .expect("the engine renders");
    }
    audio
}

/// What one render of the note measures.
#[derive(Clone, Copy, Debug)]
struct Measured {
    /// The first partial over 0.2 to 1.0 s against the nominal pitch.
    pitch_cents: f64,
    /// Its level over the same window, and the rms over 80 to 350 ms, in dB.
    first_partial_db: f64,
    rms_db: f64,
    /// How far the first partial falls from 0.2 to 1.0 s to 1.05 to 1.45 s, in dB. A rigid
    /// steel string falls only a few dB in a second and a half, so a time to fall by a set
    /// amount would read the length of the file for most notes.
    fall_db: f64,
}

fn measure(x: &[f32], fs: f64, nominal: f64) -> Measured {
    let s = Spectrum::with_window(x, fs, (0.2 * fs) as usize, (0.8 * fs) as usize, 4, Window::Hann);
    let (f1, a1) = s.peak(nominal * 0.985, nominal * 1.015).expect("the first partial");
    let late =
        Spectrum::with_window(x, fs, (1.05 * fs) as usize, (0.4 * fs) as usize, 4, Window::Hann);
    let a_late = late.peak(f1 * 0.99, f1 * 1.01).map_or(0.0, |p| p.1);
    let seg = &x[(0.08 * fs) as usize..(0.35 * fs) as usize];
    let rms =
        (seg.iter().map(|v| f64::from(*v) * f64::from(*v)).sum::<f64>() / seg.len() as f64).sqrt();
    Measured {
        pitch_cents: cents(f1, nominal),
        first_partial_db: 20.0 * a1.max(1e-12).log10(),
        rms_db: 20.0 * rms.max(1e-12).log10(),
        fall_db: 20.0 * (a1 / a_late.max(1e-12)).log10(),
    }
}

/// Three courses, low, middle and high, whose strings differ in pitch. A unison course is left
/// out on purpose: its first partial is two partials a few cents apart, and which of them the
/// analysis finds strongest depends on its grid, which differs between rates, and not on the
/// model, and its beat changes how far the partial falls within a window.
fn courses(def: &AcousticDef) -> Vec<usize> {
    let single: Vec<usize> = (0..def.courses.len())
        .filter(|&c| {
            let course = &def.courses[c];
            let pitches: Vec<u8> = (0..course.count)
                .map(|i| def.members[usize::from(course.members[usize::from(i)])].open_midi)
                .collect();
            pitches.windows(2).all(|w| w[0] != w[1])
        })
        .collect();
    let last = single.len() - 1;
    let mut picked = vec![single[0], single[last / 2], single[last]];
    picked.sort_unstable();
    picked.dedup();
    picked
}

/// Pitch within 0.05 cents of nominal at every rate; the first partial's level, the rms and
/// the first partial's fall over the note within 0.5 dB, 0.5 dB and 0.1 dB of the 48 kHz
/// render. Measured on the launch definitions before the limits were set: 0.002 cents,
/// 0.02 dB and 0.012 dB.
#[test]
fn every_model_sounds_the_same_note_at_every_accepted_rate() {
    let (mut worst_pitch, mut worst_level, mut worst_fall) = (0.0f64, 0.0f64, 0.0f64);
    let mut notes = 0usize;
    for (name, def) in models() {
        for course in courses(&def) {
            let c = &def.courses[course];
            let key = def.members
                [usize::from(c.members[usize::from(c.primary_member.min(c.count - 1))])]
            .open_midi;
            let nominal = 440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0);
            let reference =
                measure(&render(&def, key, course, REFERENCE_HZ), REFERENCE_HZ, nominal);
            let (mut pitch, mut level, mut fall) = (0.0f64, 0.0f64, 0.0f64);
            for fs in RATES {
                let m = measure(&render(&def, key, course, fs), fs, nominal);
                let moved = (m.first_partial_db - reference.first_partial_db)
                    .abs()
                    .max((m.rms_db - reference.rms_db).abs());
                let slipped = (m.fall_db - reference.fall_db).abs();
                pitch = pitch.max(m.pitch_cents.abs());
                level = level.max(moved);
                fall = fall.max(slipped);
                assert!(m.pitch_cents.abs() < 0.05, "{name} course {course} at {fs} Hz: {m:?}");
                assert!(
                    moved < 0.5,
                    "{name} course {course} at {fs} Hz: {moved:.2} dB from 48 kHz, {m:?}"
                );
                assert!(
                    slipped < 0.1,
                    "{name} course {course} at {fs} Hz: the fall moved {slipped:.3} dB, {m:?}"
                );
            }
            println!(
                "  {name} course {course}: falls {:.2} dB; worst over the rates: pitch \
                 {pitch:+.3} cents, level {level:.2} dB, fall {fall:.3} dB",
                reference.fall_db
            );
            worst_pitch = worst_pitch.max(pitch);
            worst_level = worst_level.max(level);
            worst_fall = worst_fall.max(fall);
            notes += 1;
        }
    }
    println!(
        "{notes} notes on seven models at six rates: pitch within {worst_pitch:.3} cents of \
         nominal, level within {worst_level:.2} dB of 48 kHz, the fall within {worst_fall:.3} dB; \
         unison courses left out"
    );
}
