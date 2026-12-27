//! String taps and body knocks through the real string bank and transducers.
//!
//! The launch definitions have no body modes yet, so a knock through them is its noise burst
//! alone. Until the fit gives them a body, knocks are measured on a steel six-string with a
//! six-mode test body of the kind the bank's own tests use.

use std::f64::consts::PI;
use wingfret_acoustic_core::{AcousticBank, AcousticTransducers};
use wingfret_acoustic_def::{
    AcousticDef, AcousticEvent, BodyMode, Control, Controls, CourseIndex, Gesture, Main, Note,
    NoteTarget, OutputBuses, RenderHarness, Stroke, Timed, Transport,
};
use wingfret_acoustic_models::{UkeScale, UkeTuning, nylon6, steel6, steel12, uke4};
use wingfret_acoustic_perform::engine::Engine;
use wingfret_measure::{Spectrum, cents, peak, rms};

const FS: f64 = 48_000.0;
const BLOCK: usize = 128;

/// A steel six-string with a test body: frequency, peak mobility relative to the string
/// impedance scale used by the bank's tests, and Q.
/// A steel six-string with no body, whatever the launch definition has by then: the knock's
/// noise burst alone.
fn rigid() -> AcousticDef {
    let mut def = steel6();
    def.modes.clear();
    def
}

fn coupled() -> AcousticDef {
    let mut def = steel6();
    def.modes = [
        (100.0, 0.045, 30.0),
        (195.0, 0.080, 24.0),
        (380.0, 0.022, 35.0),
        (520.0, 0.009, 36.0),
        (600.0, 0.010, 40.0),
        (750.0, 0.007, 38.0),
    ]
    .into_iter()
    .map(|(f, y, q): (f64, f64, f64)| BodyMode {
        frequency_hz: f,
        q,
        effective_mass_kg: q / (2.0 * PI * f * y),
        radiation_monopole: 0.7,
        radiation_dipole: 0.3,
        radiation_axis_deg: 90.0,
    })
    .collect();
    def.validate(440.0).unwrap();
    def
}

/// Renders events given by the block they start in, on the main bus, with one mix and seed.
fn render_events(
    def: &AcousticDef,
    piezo_mix: f32,
    seed: u64,
    events: &[(usize, AcousticEvent)],
    seconds: f64,
) -> Vec<f32> {
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, piezo_mix);
    let mut e: Engine<AcousticBank, AcousticTransducers> =
        Engine::prepare(def, FS as f32, BLOCK, controls, seed).unwrap();
    let frames = ((seconds * FS) as usize).next_multiple_of(BLOCK);
    let mut audio = vec![0.0f32; frames];
    for (i, block) in audio.chunks_mut(BLOCK).enumerate() {
        let now: Vec<_> = events
            .iter()
            .filter(|(at, _)| *at == i)
            .map(|&(_, event)| Timed { offset_samples: 0, event })
            .collect();
        let out = OutputBuses { main: Main::Mono(block), mic: None, piezo: None };
        e.render(Transport::default(), &[], &now, out).unwrap();
    }
    assert!(audio.iter().all(|x| x.is_finite()));
    audio
}

fn render(def: &AcousticDef, piezo_mix: f32, event: AcousticEvent, seconds: f64) -> Vec<f32> {
    render_events(def, piezo_mix, 67, &[(0, event)], seconds)
}

/// Blocks in the first second, used to strike and release every string so that all are
/// damped, and the block at which the measured event then starts.
const SETTLE_BLOCKS: usize = 375;

/// The event after every course has been played softly and released, which leaves each string
/// damped as a hand resting on it would. Returns the audio from the event on.
fn render_damped(
    def: &AcousticDef,
    piezo_mix: f32,
    event: AcousticEvent,
    seconds: f64,
) -> Vec<f32> {
    let mut events = Vec::new();
    for course in 0..def.courses.len() {
        let c = &def.courses[course];
        let key = def.members[usize::from(c.members[0])].open_midi;
        let on = AcousticEvent::NoteOn {
            note: Note { channel: 1, key, note_id: None },
            velocity: 0.05,
            course: Some(CourseIndex(course as u8)),
            stroke: Stroke::Down,
            gesture: Gesture::Finger,
        };
        let off = AcousticEvent::NoteOff {
            target: NoteTarget::Oldest { channel: 1, key },
            velocity: 0.0,
        };
        events.push((0, on));
        events.push((8, off));
    }
    events.push((SETTLE_BLOCKS, event));
    let audio = render_events(def, piezo_mix, 67, &events, 1.0 + seconds);
    let start = SETTLE_BLOCKS * BLOCK;
    assert!(
        f64::from(peak(&audio[start - 4800..start])) < 1e-4,
        "the strings were not at rest before the event"
    );
    audio[start..].to_vec()
}

fn note(key: u8, course: u8, gesture: Gesture) -> AcousticEvent {
    AcousticEvent::NoteOn {
        note: Note { channel: 0, key, note_id: None },
        velocity: 0.8,
        course: Some(CourseIndex(course)),
        stroke: Stroke::Down,
        gesture,
    }
}

fn knock(strength: f32, brightness: f32) -> AcousticEvent {
    AcousticEvent::BodyKnock { strength, brightness }
}

/// Spectral centroid of the first 100 ms, in Hz, up to 12 kHz.
fn centroid_hz(audio: &[f32]) -> f64 {
    let s = Spectrum::new(audio, FS, 0, 4800, 1);
    let (mut weighted, mut total) = (0.0, 0.0);
    let mut f = 20.0;
    while f < 12_000.0 {
        let p = s.amp_at(f).powi(2);
        weighted += f * p;
        total += p;
        f += 10.0;
    }
    weighted / total.max(1e-30)
}

/// Centroid of the first 100 ms weighted by magnitude, not power, in Hz, up to 12 kHz. A knock
/// is a short bright burst on a longer low thump: by power the thump decides, by magnitude
/// the burst is seen. The bank's own knock tests use magnitude.
fn magnitude_centroid_hz(audio: &[f32]) -> f64 {
    let s = Spectrum::new(audio, FS, 0, 4800, 1);
    let (mut weighted, mut total) = (0.0, 0.0);
    let mut f = 20.0;
    while f < 12_000.0 {
        let a = s.amp_at(f);
        weighted += f * a;
        total += a;
        f += 10.0;
    }
    weighted / total.max(1e-30)
}

/// Time from the start until the 5 ms RMS has fallen 40 dB under its maximum, in ms.
fn fall_40_db_ms(audio: &[f32]) -> f64 {
    let win = 240;
    let env: Vec<f64> = audio.chunks(win).map(rms).collect();
    let top = env.iter().cloned().fold(0.0, f64::max);
    let at = env.iter().rposition(|&e| e > top * 0.01).unwrap_or(0);
    (at + 1) as f64 * win as f64 / FS * 1e3
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.max(1e-12).log10()
}

// ---- String taps ----

/// A tap sounds the fretted note: the same pitch as a pick on that fret, within a cent, on
/// steel, nylon and ukulele strings.
#[test]
fn a_string_tap_sounds_the_fretted_pitch() {
    let models = [
        ("steel6", steel6()),
        ("nylon6", nylon6()),
        ("uke4-concert-high-g", uke4(UkeScale::Concert, UkeTuning::HighG)),
    ];
    for (name, def) in models {
        for course in [0, def.courses.len() - 1] {
            let open = def.members[usize::from(def.courses[course].members[0])].open_midi;
            for fret in [3u8, 7, 12] {
                let key = open + fret;
                let f = 440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0);
                let pitch = |gesture: Gesture| {
                    let a = render(&def, 1.0, note(key, course as u8, gesture), 1.0);
                    let s = Spectrum::new(&a, FS, 2400, 36_000, 4);
                    s.peak(f * 0.97, f * 1.03).expect("a fundamental").0
                };
                for gesture in [Gesture::StringTap, Gesture::Hammer] {
                    let off = cents(pitch(gesture), pitch(Gesture::Pick));
                    assert!(
                        off.abs() <= 1.0,
                        "{name} course {course} fret {fret} {gesture:?}: {off:+.2}"
                    );
                }
            }
        }
    }
}

/// Against a pick on the same fret at the same velocity a tap is quieter, brighter and slower
/// to arrive, and a hammer-on is a little softer and duller than a tap. The amounts are
/// reported, and only their direction is asserted: nobody has said what they should be.
#[test]
fn a_tap_is_quieter_brighter_and_slower_than_a_pick() {
    let def = steel6();
    for (course, open, fret) in [(0u8, 40u8, 5u8), (2, 50, 7), (5, 64, 12)] {
        let measure = |gesture: Gesture| {
            let a = render(&def, 1.0, note(open + fret, course, gesture), 1.0);
            let half = a.iter().position(|x| x.abs() >= 0.5 * peak(&a)).unwrap();
            (rms(&a[..24_000]), centroid_hz(&a), half)
        };
        let (pick, tap, hammer) =
            (measure(Gesture::Pick), measure(Gesture::StringTap), measure(Gesture::Hammer));
        println!(
            "course {course} fret {fret}: tap {:+.1} dB re pick, centroid {:.1} times, half peak \
             after {} against {} samples; hammer {:+.1} dB re tap, centroid {:.2} times the tap's",
            db(tap.0 / pick.0),
            tap.1 / pick.1,
            tap.2,
            pick.2,
            db(hammer.0 / tap.0),
            hammer.1 / tap.1
        );
        assert!(tap.0 < pick.0 && tap.1 > pick.1 && tap.2 > pick.2, "course {course}");
        assert!(hammer.0 < tap.0 && hammer.1 < tap.1, "course {course}");
    }
}

/// GLM: paired courses. On the twelve-string's octave pairs and a unison pair a tap sounds
/// the fretted pitch of each string within a cent of a pick's. The rest is reported for the
/// ear and not asserted: the level against a pick, and on the octave pairs how much louder
/// the octave string's fundamental stands against the low string's than with a pick. That
/// reading includes the low string's own second partial, which lies on the same frequency.
#[test]
fn glm_a_tap_on_a_paired_course_sounds_both_strings_at_the_fretted_pitch() {
    let def = steel12();
    for course in [0usize, 3, 4] {
        let members = def.courses[course].members;
        let pitches = [0, 1].map(|i| def.members[usize::from(members[i])].open_midi + 5);
        let (low, high) = (pitches[0].min(pitches[1]), pitches[0].max(pitches[1]));
        let hz = |key: u8| 440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0);
        let measure = |gesture: Gesture| {
            let a = render(&def, 1.0, note(low, course as u8, gesture), 1.0);
            let s = Spectrum::new(&a, FS, 2400, 36_000, 4);
            let at = |key: u8| s.peak(hz(key) * 0.97, hz(key) * 1.03).expect("a fundamental");
            (at(low), at(high), rms(&a[..24_000]))
        };
        let (pick, tap) = (measure(Gesture::Pick), measure(Gesture::StringTap));
        for (name, got, want) in [("low", tap.0.0, pick.0.0), ("high", tap.1.0, pick.1.0)] {
            let off = cents(got, want);
            assert!(off.abs() <= 1.0, "course {course}, {name} string: {off:+.2} cents");
        }
        let balance = |m: &((f64, f64), (f64, f64), f64)| db(m.1.1 / m.0.1);
        if high == low {
            println!("course {course}, unison: tap {:+.1} dB re pick", db(tap.2 / pick.2));
        } else {
            println!(
                "course {course}, octave pair: tap {:+.1} dB re pick; octave string against \
                 the low string {:+.1} dB with a pick, {:+.1} dB with a tap",
                db(tap.2 / pick.2),
                balance(&pick),
                balance(&tap)
            );
        }
    }
}

// ---- Body knocks ----

/// What a knock on one definition measures, on the main bus with the given mix.
struct Knock {
    peak: f32,
    /// With every string damped: time to fall 40 dB, the body's own decay with the burst.
    damped_fall_ms: f64,
    /// With the strings open and free: level 300 to 500 ms after the knock against a picked
    /// lowest string in the same window. What the strings add by sympathy.
    free_ring_db: f64,
    /// The same with every string damped.
    damped_ring_db: f64,
}

fn measure_knock(def: &AcousticDef, mix: f32) -> Knock {
    let lowest = def.members[usize::from(def.courses[0].members[0])].open_midi;
    let window = 14_400..24_000;
    // Matched strength, not matched physics: the pick's velocity is chosen so that its strength after the model's
    // curve equals the knock's.
    let strength = 0.8f32;
    let velocity = strength.powf(1.0 / def.velocity_exponent);
    let pick = AcousticEvent::NoteOn {
        note: Note { channel: 0, key: lowest, note_id: None },
        velocity,
        course: Some(CourseIndex(0)),
        stroke: Stroke::Down,
        gesture: Gesture::Pick,
    };
    let picked = render(def, mix, pick, 1.0);
    let free = render(def, mix, knock(strength, 0.5), 1.0);
    let damped = render_damped(def, mix, knock(strength, 0.5), 3.0);
    Knock {
        peak: peak(&free),
        damped_fall_ms: fall_40_db_ms(&damped),
        free_ring_db: db(rms(&free[window.clone()]) / rms(&picked[window.clone()])),
        damped_ring_db: db(rms(&damped[window.clone()]) / rms(&picked[window])),
    }
}

/// The checks a definition with a body must pass. Run on the test body below and, by
/// itself, on every launch definition once the fit gives it modes.
fn check_knock_on_a_body(name: &str, def: &AcousticDef) {
    assert!(!def.modes.is_empty());
    for mix in [0.0f32, 1.0] {
        let k = measure_knock(def, mix);
        println!(
            "{name}, mix {mix}: knock peak {:.3}; strings damped, falls 40 dB in {:.0} ms and \
             rings {:.1} dB re a pick at 300 to 500 ms; strings free, {:.1} dB re the pick",
            k.peak, k.damped_fall_ms, k.damped_ring_db, k.free_ring_db
        );
        assert!(k.peak > 0.0, "{name}: a knock on a body is heard on both paths");
        // The body alone decays far faster than a string: with the strings damped the knock
        // is gone when a picked string is still ringing.
        assert!(k.damped_fall_ms < 1500.0, "{name} mix {mix}: {:.0} ms", k.damped_fall_ms);
        assert!(k.damped_ring_db < -12.0, "{name} mix {mix}: {:.1} dB", k.damped_ring_db);
        // Free strings ring on in sympathy: more than damped ones, less than a picked one.
        assert!(k.free_ring_db > k.damped_ring_db + 6.0, "{name} mix {mix}");
        assert!(k.free_ring_db < 0.0, "{name} mix {mix}: {:.1} dB", k.free_ring_db);
    }
    // Level follows strength linearly and brightness raises the centroid.
    let at =
        |strength: f32, brightness: f32| render_damped(def, 0.0, knock(strength, brightness), 0.5);
    let (soft, loud) = (at(0.4, 0.5), at(0.8, 0.5));
    let ratio = f64::from(peak(&loud)) / f64::from(peak(&soft));
    assert!(
        (ratio - 2.0).abs() < 0.02,
        "{name}: twice the strength gave {ratio:.3} times the peak"
    );
    // Brightness raises the magnitude centroid. The power centroid is reported for listening:
    // it need not rise, because the burst gets shorter as it gets brighter.
    let by_magnitude = [0.0f32, 0.5, 1.0].map(|b| magnitude_centroid_hz(&at(0.8, b)));
    let by_power = [0.0f32, 0.5, 1.0].map(|b| centroid_hz(&at(0.8, b)));
    println!(
        "{name}: at brightness 0, 0.5, 1 the magnitude centroid is {:.0}, {:.0}, {:.0} Hz and \
         the power centroid {:.0}, {:.0}, {:.0} Hz",
        by_magnitude[0], by_magnitude[1], by_magnitude[2], by_power[0], by_power[1], by_power[2]
    );
    assert!(by_magnitude[0] < by_magnitude[1] && by_magnitude[1] < by_magnitude[2], "{name}");
}

#[test]
fn a_knock_on_the_test_body_decays_like_a_body_and_leaves_the_strings_to_sympathy() {
    check_knock_on_a_body("steel6 with the test body", &coupled());
}

fn launch() -> Vec<(&'static str, AcousticDef)> {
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

/// The launch definitions. One without modes has no body to knock on: the knock is its noise
/// burst alone, on the mic path only, short and under full scale. One with modes takes the
/// same checks as the test body, with nothing to switch on when the fit adds them.
#[test]
fn a_knock_on_each_launch_definition() {
    for (name, def) in launch() {
        if !def.modes.is_empty() {
            check_knock_on_a_body(name, &def);
            continue;
        }
        let burst = render(&def, 0.0, knock(1.0, 1.0), 1.0);
        let on_piezo = render(&def, 1.0, knock(1.0, 1.0), 1.0);
        println!(
            "{name}, no body: the burst peaks at {:.3} and falls 40 dB in {:.0} ms",
            peak(&burst),
            fall_40_db_ms(&burst)
        );
        assert!(peak(&burst) > 0.0 && peak(&burst) < 1.0, "{name}");
        assert!(fall_40_db_ms(&burst) < 200.0, "{name}");
        assert!(peak(&on_piezo) < 1e-6, "{name}: without a body nothing reaches the saddle");
    }
}

/// The noise burst and the modal decay apart: the burst is what the rigid model renders, and
/// the body's ringing is what the test body adds to it.
#[test]
fn the_noise_burst_is_short_and_the_modal_decay_is_the_bodys() {
    let burst = render(&rigid(), 0.0, knock(0.8, 0.5), 1.0);
    let body = render_damped(&coupled(), 0.0, knock(0.8, 0.5), 1.0);
    let (burst_ms, body_ms) = (fall_40_db_ms(&burst), fall_40_db_ms(&body));
    println!(
        "burst alone: peak {:.3}, 40 dB down in {burst_ms:.0} ms; with the test body and damped \
         strings: peak {:.3}, 40 dB down in {body_ms:.0} ms",
        peak(&burst),
        peak(&body)
    );
    assert!(burst_ms < 200.0 && body_ms > 2.0 * burst_ms);
    // The slowest mode is 100 Hz with a Q of 30: 60 dB in 0.66 s, 40 dB in 0.44 s.
    assert!((200.0..900.0).contains(&body_ms), "{body_ms:.0} ms");
}

#[test]
fn a_knock_is_the_same_for_a_seed_and_its_burst_differs_between_seeds() {
    let def = coupled();
    let run = |seed: u64| render_events(&def, 0.0, seed, &[(0, knock(0.8, 0.5))], 0.5);
    assert!(run(67) == run(67));
    assert!(run(67) != run(68));
}

/// The brief asks for a bounded pulse: a knock at full strength and brightness stays well under
/// full scale on the test body, on the mic path, the piezo and between, with the strings free.
#[test]
fn a_full_knock_stays_under_full_scale() {
    let def = coupled();
    for mix in [0.0f32, 0.5, 1.0] {
        let k = render(&def, mix, knock(1.0, 1.0), 0.5);
        println!("full knock, mix {mix}: peak {:.3}", peak(&k));
        assert!(peak(&k) <= 0.5, "mix {mix}: peak {:.2}", peak(&k));
    }
}

#[test]
fn reconnecting_every_output_after_discard_preserves_the_body_and_stem_tails() {
    type Steel = Engine<AcousticBank, AcousticTransducers>;
    let mut controls = Controls::default();
    controls.set(Control::PiezoMix, 0.5);
    let prepare = || Steel::prepare(&coupled(), FS as f32, 32, controls, 67).unwrap();
    let mut reference = prepare();
    let mut discarded = prepare();
    let events = [
        Timed {
            offset_samples: 17,
            event: AcousticEvent::NoteOn {
                note: Note { channel: 0, key: 42, note_id: None },
                velocity: 0.8,
                course: Some(CourseIndex(0)),
                stroke: Stroke::Down,
                gesture: Gesture::StringTap,
            },
        },
        Timed {
            offset_samples: 480,
            event: AcousticEvent::BodyKnock { strength: 0.7, brightness: 0.5 },
        },
    ];
    let full = |e: &mut Steel, frames, events: &[Timed<AcousticEvent>]| {
        let mut audio = [(); 5].map(|_| vec![f32::NAN; frames]);
        let [l, r, ml, mr, p] = &mut audio;
        let out = OutputBuses { main: Main::Stereo(l, r), mic: Some((ml, mr)), piezo: Some(p) };
        e.render(Transport::default(), &[], events, out).unwrap();
        audio
    };
    full(&mut reference, 513, &events);
    discarded.render_discard(Transport::default(), &[], &events, 513).unwrap();
    assert_eq!(discarded.snapshot(), reference.snapshot());
    let expected = full(&mut reference, 4096, &[]);
    let actual = full(&mut discarded, 4096, &[]);
    for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
        assert!(a.iter().any(|x| x.abs() > 1e-6), "silent channel {i}");
        assert!(
            a.iter().zip(b).all(|(x, y)| x.is_finite() && x.to_bits() == y.to_bits()),
            "channel {i}"
        );
    }
}

/// On `steel6`, impedance and length excitation scaling apply uniformly to picks, taps and
/// hammers so high-fret and treble strikes keep their relative ordering, pitch and headroom.
#[test]
fn steel6_strikes_stay_ordered_and_in_headroom_across_courses_and_frets() {
    let def = steel6();
    for course in 0..def.courses.len() {
        let open = def.members[usize::from(def.courses[course].members[0])].open_midi;
        for fret in [5u8, 12, 20] {
            let key = open + fret;
            let expected_hz = 440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0);
            let measure = |gesture: Gesture| {
                let a = render(&def, 1.0, note(key, course as u8, gesture), 0.75);
                let s = Spectrum::new(&a, FS, 2400, 24_000, 4);
                let f = s.peak(expected_hz * 0.97, expected_hz * 1.03).expect("fundamental").0;
                (rms(&a[..24_000]), peak(&a), f)
            };
            let (pick, tap, hammer) =
                (measure(Gesture::Pick), measure(Gesture::StringTap), measure(Gesture::Hammer));
            assert!(
                tap.0 < pick.0 && hammer.0 < tap.0,
                "course {course} fret {fret}: tap {:+.1} dB re pick, hammer {:+.1} dB re tap",
                db(tap.0 / pick.0),
                db(hammer.0 / tap.0)
            );
            for (name, m) in [("pick", pick), ("tap", tap), ("hammer", hammer)] {
                assert!(m.1 > 0.0 && m.1 < 1.0, "course {course} fret {fret} {name} peak {}", m.1);
                let off = cents(m.2, expected_hz);
                assert!(
                    off.abs() <= 1.0,
                    "course {course} fret {fret} {name}: pitch error {off:+.2} cents"
                );
            }
        }
    }
}
