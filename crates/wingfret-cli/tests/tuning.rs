//! Tunings through the real engine. On every shipped instrument and every preset that fits it,
//! each open string sounds within 1 cent of its intended note, on both string models, and a
//! fretted note on a moved string likewise. With Drop D the fingering follows the moved string.

use wingfret_cli::analysis::{Spectrum, cents, fit_pitch};
use wingfret_core::pitch::midi_to_hz;
use wingfret_instrument::InstrumentDef;
use wingfret_instrument::tuning;
use wingfret_perform::fingering::{BoardState, Fretboard, Occupancy, Placement};
use wingfret_perform::{BankKind, Engine, EngineSettings, InputEvent, InputMode, Plucking};

const FS: f32 = 48_000.0;

const SHIPPED: [(&str, &str); 10] = [
    ("wren", include_str!("../../../instruments/wren.toml")),
    ("linnet", include_str!("../../../instruments/linnet.toml")),
    ("rook", include_str!("../../../instruments/rook.toml")),
    ("swift", include_str!("../../../instruments/swift.toml")),
    ("test6", include_str!("../../../instruments/test6.toml")),
    ("kestrel", include_str!("../../../instruments/kestrel.toml")),
    ("noctule", include_str!("../../../instruments/noctule.toml")),
    ("serotine", include_str!("../../../instruments/serotine.toml")),
    ("tawny", include_str!("../../../instruments/tawny.toml")),
    ("vesper", include_str!("../../../instruments/vesper.toml")),
];

fn loaded(text: &str) -> InstrumentDef {
    wingfret_instrument::parse(text).unwrap().def
}

/// An engine on `def`. In guitar mode a MIDI channel is a string, channel `c` being string `c`
/// in file order, so a test chooses the string; keyswitches are off, so every key is a note.
fn engine(def: InstrumentDef, model: BankKind, mode: InputMode) -> Engine {
    let mut e = Engine::new(def, FS);
    let mut s = EngineSettings { string_model: model, noise: 0.0, ..Default::default() };
    s.performer.keyswitch_base = 0;
    s.performer.mode = mode;
    s.plucking = Plucking::Pick;
    e.set_settings(&s);
    e
}

fn hz(note: f32) -> f64 {
    f64::from(midi_to_hz(note, 440.0))
}

/// The cents of the fundamental in what was rendered, over 0.3 to 1.5 s, from `intended`.
fn cents_of(x: &[f32], intended: f64) -> f64 {
    let sp = Spectrum::new(x, FS as f64, (0.3 * FS) as usize, (1.2 * FS) as usize, 8);
    let fit = fit_pitch(&sp, intended, 1e-4, 5000.0, -60.0).expect("no partials");
    cents(fit.f1_measured.unwrap_or(fit.f1_fit), intended)
}

/// The cents from the string's own pitch of the note `frets` above it, played on `string` alone.
fn string_in_tune(def: &InstrumentDef, model: BankKind, string: usize, frets: u8) -> f64 {
    let mut e = engine(def.clone(), model, InputMode::Guitar);
    let key = (def.strings[string].note.round() as u8) + frets;
    e.handle(InputEvent::NoteOn { channel: string as u8, key, velocity: 0.8, voice_id: None });
    let mut x = vec![0.0f32; (2.0 * FS) as usize];
    e.render(&mut x);
    cents_of(&x, hz(def.strings[string].note + f32::from(frets)))
}

#[test]
fn every_open_string_of_every_preset_is_within_a_cent() {
    let mut worst = 0.0f64;
    let mut count = 0usize;
    for (name, text) in SHIPPED {
        let def = loaded(text);
        // An instrument without pickups has no output to measure.
        let Some(list) = tuning::presets(def.strings.len()).filter(|_| !def.pickups.is_empty())
        else {
            continue;
        };
        for t in list {
            let retuned = tuning::retune(&def, &t.by_string()).unwrap();
            // Both string models on the six-string Wren, the waveguide everywhere else.
            let models: &[BankKind] = if name == "wren" {
                &[BankKind::Waveguide, BankKind::Modal]
            } else {
                &[BankKind::Waveguide]
            };
            for model in models {
                let mut preset_worst = 0.0f64;
                for string in 0..def.strings.len() {
                    let c = string_in_tune(&retuned.def, *model, string, 0);
                    preset_worst = preset_worst.max(c.abs());
                    count += 1;
                    assert!(
                        c.abs() < 1.0,
                        "{name} {} {model:?} string {string}: {c:+.2} cents",
                        t.name
                    );
                }
                eprintln!("{name:<9} {:<15} {:?} worst {preset_worst:.3} cents", t.name, model);
                worst = worst.max(preset_worst);
            }
        }
    }
    eprintln!("{count} open strings, the worst {worst:.3} cents from the intended note");
    assert!(count > 400);
}

#[test]
fn a_fretted_note_on_a_moved_string_is_in_tune() {
    let wren = loaded(SHIPPED[0].1);
    let drop_d = tuning::retune(&wren, &tuning::preset("Drop D", 6).unwrap().by_string()).unwrap();
    // The low E, now a D: its fifth fret is G2 and its twelfth is D3.
    assert_eq!(drop_d.def.strings[5].note, 38.0);
    for model in [BankKind::Waveguide, BankKind::Modal] {
        for (frets, intended) in [(1u8, 39.0f32), (5, 43.0), (12, 50.0)] {
            let c = string_in_tune(&drop_d.def, model, 5, frets);
            eprintln!("Drop D {model:?}, low string fret {frets}: {c:+.3} cents from {intended}");
            assert!(c.abs() < 1.0, "{model:?} fret {frets}: {c:+.2} cents");
        }
    }
}

/// Where the solver puts a key on an instrument with nothing else held: its string, in file
/// order, and its fret.
fn place(def: &InstrumentDef, key: f32) -> Option<Placement> {
    Fretboard::new(def).solve_note(&BoardState::default(), key, None)
}

#[test]
fn with_drop_d_the_fingering_follows_the_low_string() {
    let wren = loaded(SHIPPED[0].1);
    let drop_d = tuning::retune(&wren, &tuning::preset("Drop D", 6).unwrap().by_string()).unwrap();
    // D2 cannot be played in standard tuning. With Drop D it is the low string open, E2 is
    // the second fret of the low string, and D3 the D string open.
    assert!(!Fretboard::new(&wren).playable(38.0));
    assert_eq!(place(&drop_d.def, 38.0), Some(Placement { string: 5, fret: 0.0 }));
    assert_eq!(place(&drop_d.def, 40.0), Some(Placement { string: 5, fret: 2.0 }));
    assert_eq!(place(&drop_d.def, 50.0), Some(Placement { string: 3, fret: 0.0 }));
    // A chord of D2 and D3 keeps D2 on the open low string and takes D3 on the open D string.
    let board = Fretboard::new(&drop_d.def);
    let mut held = BoardState::default();
    held.occ[5] = Occupancy::Held;
    assert_eq!(board.solve_note(&held, 50.0, None), Some(Placement { string: 3, fret: 0.0 }));
    // What the solver chooses sounds in tune: E2 in keyboard mode.
    let mut e = engine(drop_d.def.clone(), BankKind::Waveguide, InputMode::Keyboard);
    e.handle(InputEvent::NoteOn { channel: 0, key: 40, velocity: 0.8, voice_id: None });
    let mut x = vec![0.0f32; (2.0 * FS) as usize];
    e.render(&mut x);
    let c = cents_of(&x, hz(40.0));
    eprintln!("Drop D, E2 by the solver: {c:+.3} cents");
    assert!(c.abs() < 1.0);
}

#[test]
fn no_preset_takes_a_key_away_that_the_instrument_could_play_before() {
    // The keys an instrument can play before a tuning it can play after it, and the presets
    // only add keys below: a string moved down takes the lowest key down with it.
    for (name, text) in SHIPPED {
        let def = loaded(text);
        let Some(list) = tuning::presets(def.strings.len()) else { continue };
        let before = Fretboard::new(&def);
        let keys_before: Vec<f32> =
            (0..=127).map(|k| k as f32).filter(|k| before.playable(*k)).collect();
        for t in list {
            let retuned = tuning::retune(&def, &t.by_string()).unwrap();
            let after = Fretboard::new(&retuned.def);
            let lost: Vec<f32> =
                keys_before.iter().copied().filter(|k| !after.playable(*k)).collect();
            assert!(lost.iter().all(|k| *k >= retuned.highest_note), "{name} {}: {lost:?}", t.name);
        }
    }
}
