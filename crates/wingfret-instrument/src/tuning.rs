//! Tuning presets: whole semitones per string, relative to the instrument's own tuning.
//!
//! A tuning adds no mechanism. It is a change to the instrument before the engine sees it: a
//! string's open pitch moves by its offset, and its tension and stiffness follow, so everything
//! that reads the instrument agrees by construction: the fingering, the strings' pitch, and the
//! notes shown on screen. The instrument as loaded is never changed; the shifted copy is built
//! from it whenever it is needed, so a tuning applied twice is applied once.
//!
//! The offsets of a [`Tuning`] are written from the lowest string upwards, as a player counts
//! them. An instrument file lists its strings from the highest down, so [`Tuning::by_string`]
//! gives them in file order, which is also the order [`retune`] takes.

use crate::InstrumentDef;

/// A tuning preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tuning {
    pub name: &'static str,
    /// Semitones from the instrument's own open pitch, from the lowest string upwards.
    pub offsets: &'static [i8],
}

/// The six-string presets, in the order a selector shows them. Standard comes first.
pub const SIX: &[Tuning] = &[
    Tuning { name: "Standard", offsets: &[0, 0, 0, 0, 0, 0] },
    Tuning { name: "Drop D", offsets: &[-2, 0, 0, 0, 0, 0] },
    Tuning { name: "Double drop D", offsets: &[-2, 0, 0, 0, 0, -2] },
    Tuning { name: "Drop C", offsets: &[-4, -2, -2, -2, -2, -2] },
    Tuning { name: "C standard", offsets: &[-4, -4, -4, -4, -4, -4] },
    Tuning { name: "Half step down", offsets: &[-1, -1, -1, -1, -1, -1] },
    Tuning { name: "Whole step down", offsets: &[-2, -2, -2, -2, -2, -2] },
    Tuning { name: "DADGAD", offsets: &[-2, 0, 0, 0, -2, -2] },
    Tuning { name: "Open D", offsets: &[-2, 0, 0, -1, -2, -2] },
    Tuning { name: "Open G", offsets: &[-2, -2, 0, 0, 0, -2] },
    Tuning { name: "Open E", offsets: &[0, 2, 2, 1, 0, 0] },
    Tuning { name: "Open A", offsets: &[0, 0, 2, 2, 2, 0] },
];

/// The label of a seven-string row that moves the upper six strings and leaves the low B where
/// it is. It is part of the name, because the name is what a session saves.
pub const LOW_B_KEPT: &str = " (low B kept)";

/// The seven-string presets, B1 E2 A2 D3 G3 B3 E4. Rows that re-tune the guitar as a whole move
/// all seven strings: the half and the whole step down, G standard, which is the six-string's C
/// standard with the low B four semitones down as well, and Drop G, its Drop C. Rows that change
/// one relationship of the six keep the low B and say so in their names. Drop A takes the low B
/// down two semitones alone.
pub const SEVEN: &[Tuning] = &[
    Tuning { name: "Standard", offsets: &[0, 0, 0, 0, 0, 0, 0] },
    Tuning { name: "Drop A", offsets: &[-2, 0, 0, 0, 0, 0, 0] },
    Tuning { name: "Drop D (low B kept)", offsets: &[0, -2, 0, 0, 0, 0, 0] },
    Tuning { name: "Double drop D (low B kept)", offsets: &[0, -2, 0, 0, 0, 0, -2] },
    Tuning { name: "Drop G", offsets: &[-4, -2, -2, -2, -2, -2, -2] },
    Tuning { name: "G standard", offsets: &[-4, -4, -4, -4, -4, -4, -4] },
    Tuning { name: "Half step down", offsets: &[-1, -1, -1, -1, -1, -1, -1] },
    Tuning { name: "Whole step down", offsets: &[-2, -2, -2, -2, -2, -2, -2] },
    Tuning { name: "DADGAD (low B kept)", offsets: &[0, -2, 0, 0, 0, -2, -2] },
    Tuning { name: "Open D (low B kept)", offsets: &[0, -2, 0, 0, -1, -2, -2] },
    Tuning { name: "Open G (low B kept)", offsets: &[0, -2, -2, 0, 0, 0, -2] },
    Tuning { name: "Open E (low B kept)", offsets: &[0, 0, 2, 2, 1, 0, 0] },
    Tuning { name: "Open A (low B kept)", offsets: &[0, 0, 0, 2, 2, 2, 0] },
];

/// The four-string bass presets, E1 A1 D2 G2.
pub const FOUR: &[Tuning] = &[
    Tuning { name: "Standard", offsets: &[0, 0, 0, 0] },
    Tuning { name: "Drop D", offsets: &[-2, 0, 0, 0] },
];

/// The five-string bass presets, B0 E1 A1 D2 G2. There is no Drop A: its low string would be
/// A0 at 27.5 Hz, under [`crate::MIN_OPEN_HZ`], the lowest pitch an instrument may be tuned to, so
/// [`retune`] would always refuse it. The same offsets given by hand are refused the same way,
/// and the note is never raised to the floor to make them fit.
pub const FIVE: &[Tuning] = &[Tuning { name: "Standard", offsets: &[0, 0, 0, 0, 0] }];

/// The presets that fit an instrument with `strings` strings, or None when there are none, in
/// which case the instrument keeps its own tuning and the per-string offsets alone apply. The
/// names are what a session saves, so they are part of the instrument's saved state.
pub fn presets(strings: usize) -> Option<&'static [Tuning]> {
    match strings {
        4 => Some(FOUR),
        5 => Some(FIVE),
        6 => Some(SIX),
        7 => Some(SEVEN),
        _ => None,
    }
}

/// The preset of that name for an instrument with `strings` strings.
pub fn preset(name: &str, strings: usize) -> Option<&'static Tuning> {
    presets(strings)?.iter().find(|t| t.name == name)
}

impl Tuning {
    /// The offsets in the file's string order, the highest string first.
    pub fn by_string(&self) -> Vec<i8> {
        self.offsets.iter().rev().copied().collect()
    }
}

/// Why a tuning cannot be put on an instrument. Each case names the string by its place in the
/// file, as the engine numbers strings, and from the bass, as a player counts them.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum TuningError {
    #[error("the instrument has no strings")]
    NoStrings,
    #[error("{given} offsets for an instrument with {strings} strings")]
    StringCount { given: usize, strings: usize },
    #[error(
        "string {string}, the {ordinal} from the bass, would sound at MIDI {note:.1}, below \
         the lowest an instrument may be tuned, {floor:.0}"
    )]
    TooLow { string: usize, ordinal: usize, note: f32, floor: f32 },
    #[error(
        "string {string}, the {ordinal} from the bass, would sound at MIDI {note:.1}, above \
         the highest an instrument may be tuned, {ceiling:.0}"
    )]
    TooHigh { string: usize, ordinal: usize, note: f32, ceiling: f32 },
    #[error(
        "string {string}, the {ordinal} from the bass, would need {tension:.1} N at that \
         pitch, outside the {lo:.0} to {hi:.0} N a file may give"
    )]
    Tension { string: usize, ordinal: usize, tension: f32, lo: f32, hi: f32 },
}

/// A retuned instrument.
#[derive(Debug, Clone)]
pub struct Retuned {
    /// The copy to hand to the engine. The instrument it was built from is untouched.
    pub def: InstrumentDef,
    /// The validation's warnings, as on load: a stiffness brought back into range, for one.
    pub warnings: Vec<String>,
    /// The lowest and the highest MIDI notes the instrument can now sound: its lowest open
    /// string, and its highest string at the last fret.
    pub lowest_note: f32,
    pub highest_note: f32,
}

/// The instrument with each string moved by its offset in semitones, the offsets in file order.
///
/// A string moved by `s` semitones, with `r` the semitone ratio, keeps its scale and its gauge,
/// so: its note moves by `s`; its tension goes with the square of `r`, as a string's does when
/// it is tuned; its inharmonicity goes against the square of `r`, stiffness relative to pitch
/// falling as tension rises, and is brought back into range by the validation if it leaves it.
/// Together the string's wave impedance, tension over twice length times pitch, goes with `r`.
///
/// What the file could not have given is refused and named, never clamped: a pitch under the
/// lowest or over the highest an instrument may be tuned to, or a tension outside the file's
/// range. A preset of another string count is refused too.
pub fn retune(def: &InstrumentDef, offsets: &[i8]) -> Result<Retuned, TuningError> {
    if def.strings.is_empty() {
        return Err(TuningError::NoStrings);
    }
    if offsets.len() != def.strings.len() {
        return Err(TuningError::StringCount { given: offsets.len(), strings: def.strings.len() });
    }
    let floor = crate::lowest_note().ceil();
    let mut out = def.clone();
    for (string, (s, &semitones)) in out.strings.iter_mut().zip(offsets).enumerate() {
        if semitones == 0 {
            continue;
        }
        let ordinal = def.strings.len() - string;
        let ratio = 2.0f32.powf(f32::from(semitones) / 12.0);
        s.note += f32::from(semitones);
        if s.note < floor {
            return Err(TuningError::TooLow { string, ordinal, note: s.note, floor });
        }
        if s.note > crate::HIGHEST_NOTE {
            return Err(TuningError::TooHigh {
                string,
                ordinal,
                note: s.note,
                ceiling: crate::HIGHEST_NOTE,
            });
        }
        s.tension_n *= ratio * ratio;
        if s.tension_n < crate::TENSION_N.0 || s.tension_n > crate::TENSION_N.1 {
            return Err(TuningError::Tension {
                string,
                ordinal,
                tension: s.tension_n,
                lo: crate::TENSION_N.0,
                hi: crate::TENSION_N.1,
            });
        }
        s.inharmonicity /= ratio * ratio;
    }
    // Validation refuses only an instrument with no strings, and this one has as many as
    // before. Both extrema come from the validated definition, so they follow its fret count
    // after any clamping.
    let loaded =
        crate::validate(out).expect("an instrument with strings is never refused by validation");
    let lowest_note = loaded.def.strings.iter().map(|s| s.note).fold(f32::MAX, f32::min);
    let highest_note = loaded.def.strings.iter().map(|s| s.note).fold(f32::MIN, f32::max)
        + loaded.def.fret_count as f32;
    Ok(Retuned { def: loaded.def, warnings: loaded.warnings, lowest_note, highest_note })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(name: &str) -> InstrumentDef {
        crate::parse(&std::fs::read_to_string(format!("../../instruments/{name}.toml")).unwrap())
            .unwrap()
            .def
    }

    /// A string's wave impedance as the bank takes it: tension over twice its length and pitch.
    fn impedance(s: &crate::StringDef) -> f32 {
        let hz = 440.0 * 2.0f32.powf((s.note - 69.0) / 12.0);
        s.tension_n / (2.0 * s.scale_length_m * hz)
    }

    const SHIPPED: [(&str, usize); 10] = [
        ("wren", 6),
        ("linnet", 6),
        ("rook", 6),
        ("swift", 6),
        ("test6", 6),
        ("kestrel", 7),
        ("noctule", 9),
        ("serotine", 4),
        ("tawny", 4),
        ("vesper", 5),
    ];

    #[test]
    fn every_preset_fits_its_string_count_and_no_name_is_repeated() {
        for strings in 4..=7 {
            let list = presets(strings).unwrap();
            assert_eq!(list[0].name, "Standard");
            assert!(list[0].offsets.iter().all(|&s| s == 0));
            for (i, t) in list.iter().enumerate() {
                assert_eq!(t.offsets.len(), strings, "{}", t.name);
                assert!(list[i + 1..].iter().all(|o| o.name != t.name), "{} twice", t.name);
            }
        }
        assert!(presets(9).is_none() && presets(12).is_none());
        assert_eq!(preset("Drop D", 6).unwrap().offsets, &[-2, 0, 0, 0, 0, 0]);
        assert!(preset("Drop D", 5).is_none());
    }

    #[test]
    fn the_table_reads_from_the_lowest_string_and_the_files_from_the_highest() {
        let wren = loaded("wren");
        assert_eq!(wren.strings[0].note, 64.0, "the first string in the file is the high E");
        assert_eq!(wren.strings[5].note, 40.0);
        let drop_d = retune(&wren, &preset("Drop D", 6).unwrap().by_string()).unwrap();
        let notes: Vec<f32> = drop_d.def.strings.iter().map(|s| s.note).collect();
        assert_eq!(notes, [64.0, 59.0, 55.0, 50.0, 45.0, 38.0]);
        assert_eq!(drop_d.lowest_note, 38.0);
        assert_eq!(drop_d.highest_note, 64.0 + drop_d.def.fret_count as f32);
    }

    /// The open notes of a retuned instrument in file order, from the highest string down.
    fn notes(retuned: &Retuned) -> Vec<f32> {
        retuned.def.strings.iter().map(|s| s.note).collect()
    }

    #[test]
    fn the_seven_string_rows_that_keep_the_low_b_are_the_six_string_rows() {
        assert_eq!(SIX.len() + 1, SEVEN.len());
        for seven in SEVEN {
            let Some(base) = seven.name.strip_suffix(LOW_B_KEPT) else { continue };
            let six = preset(base, 6).unwrap();
            assert_eq!(seven.offsets.to_vec(), [&[0][..], six.offsets].concat(), "{}", seven.name);
            assert_ne!(six.name, "Standard");
        }
        // The six-string rows that re-tune the whole guitar keep their names and gain the
        // low B; its C standard and Drop C are named for what the low B becomes.
        for both in ["Half step down", "Whole step down"] {
            let (six, seven) = (preset(both, 6).unwrap(), preset(both, 7).unwrap());
            assert!(
                six.offsets.iter().all(|&s| s == six.offsets[0]),
                "{both} moves every string alike"
            );
            assert_eq!(seven.offsets.to_vec(), vec![six.offsets[0]; 7], "{both}");
        }
        assert!(preset("C standard", 7).is_none() && preset("Drop C", 7).is_none());
        assert!(
            preset("G standard", 6).is_none()
                && preset("Drop G", 6).is_none()
                && preset("Drop A", 6).is_none()
        );
        // Every row that leaves the low B alone while moving another string says so.
        for seven in SEVEN.iter().skip(1) {
            let keeps = seven.offsets[0] == 0;
            assert_eq!(seven.name.ends_with(LOW_B_KEPT), keeps, "{}", seven.name);
        }
    }

    #[test]
    fn the_seven_string_rows_sound_as_named_on_the_kestrel() {
        let kestrel = loaded("kestrel");
        assert_eq!(
            notes(&retune(&kestrel, &[0; 7]).unwrap()),
            [64.0, 59.0, 55.0, 50.0, 45.0, 40.0, 35.0]
        );
        // From the highest string down, by the note names of each row.
        for (name, expected) in [
            ("Drop A", [64.0, 59.0, 55.0, 50.0, 45.0, 40.0, 33.0]), // E4 B3 G3 D3 A2 E2 A1
            ("Drop D (low B kept)", [64.0, 59.0, 55.0, 50.0, 45.0, 38.0, 35.0]), // E4 B3 G3 D3 A2 D2 B1
            ("Double drop D (low B kept)", [62.0, 59.0, 55.0, 50.0, 45.0, 38.0, 35.0]), // D4 B3 G3 D3 A2 D2 B1
            ("Drop G", [62.0, 57.0, 53.0, 48.0, 43.0, 38.0, 31.0]), // D4 A3 F3 C3 G2 D2 G1
            ("G standard", [60.0, 55.0, 51.0, 46.0, 41.0, 36.0, 31.0]), // C4 G3 Eb3 Bb2 F2 C2 G1
            ("Half step down", [63.0, 58.0, 54.0, 49.0, 44.0, 39.0, 34.0]), // Eb4 Bb3 F#3 Db3 Ab2 Eb2 Bb1
            ("Whole step down", [62.0, 57.0, 53.0, 48.0, 43.0, 38.0, 33.0]), // D4 A3 F3 C3 G2 D2 A1
            ("DADGAD (low B kept)", [62.0, 57.0, 55.0, 50.0, 45.0, 38.0, 35.0]), // D4 A3 G3 D3 A2 D2 B1
            ("Open D (low B kept)", [62.0, 57.0, 54.0, 50.0, 45.0, 38.0, 35.0]), // D4 A3 F#3 D3 A2 D2 B1
            ("Open G (low B kept)", [62.0, 59.0, 55.0, 50.0, 43.0, 38.0, 35.0]), // D4 B3 G3 D3 G2 D2 B1
            ("Open E (low B kept)", [64.0, 59.0, 56.0, 52.0, 47.0, 40.0, 35.0]), // E4 B3 G#3 E3 B2 E2 B1
            ("Open A (low B kept)", [64.0, 61.0, 57.0, 52.0, 45.0, 40.0, 35.0]), // E4 C#4 A3 E3 A2 E2 B1
        ] {
            let got = notes(&retune(&kestrel, &preset(name, 7).unwrap().by_string()).unwrap());
            assert_eq!(got, expected, "{name}");
        }
    }

    #[test]
    fn no_two_lowest_strings_of_any_preset_come_closer_than_a_minor_third() {
        for (name, strings) in SHIPPED {
            let def = loaded(name);
            let Some(list) = presets(strings) else { continue };
            for t in list {
                let retuned = retune(&def, &t.by_string()).unwrap();
                let gap =
                    retuned.def.strings[strings - 2].note - retuned.def.strings[strings - 1].note;
                assert!(
                    gap >= 3.0,
                    "{name} {}: {gap} semitones between the two lowest strings",
                    t.name
                );
            }
        }
    }

    #[test]
    fn two_semitones_down_scale_tension_impedance_and_stiffness() {
        let wren = loaded("wren");
        let d = retune(&wren, &preset("Whole step down", 6).unwrap().by_string()).unwrap();
        let (t, z, b) =
            (2.0f32.powf(-4.0 / 12.0), 2.0f32.powf(-2.0 / 12.0), 2.0f32.powf(4.0 / 12.0));
        assert!(
            (t - 0.7937).abs() < 1e-4 && (z - 0.8909).abs() < 1e-4 && (b - 1.2599).abs() < 1e-4
        );
        for (before, after) in wren.strings.iter().zip(&d.def.strings) {
            assert!((after.tension_n / before.tension_n - t).abs() < 1e-5, "tension");
            assert!((impedance(after) / impedance(before) - z).abs() < 1e-5, "impedance");
            let b_after = after.inharmonicity.min(crate::INHARMONICITY.1);
            assert!((b_after / before.inharmonicity - b).abs() < 1e-5, "stiffness");
            assert_eq!(after.scale_length_m, before.scale_length_m);
            assert_eq!(after.gauge_in, before.gauge_in);
        }
        let up = retune(&wren, &preset("Open E", 6).unwrap().by_string()).unwrap();
        let r = 2.0f32.powf(2.0 / 12.0);
        assert!((up.def.strings[4].tension_n / wren.strings[4].tension_n - r * r).abs() < 1e-5);
        assert!((impedance(&up.def.strings[4]) / impedance(&wren.strings[4]) - r).abs() < 1e-5);
    }

    #[test]
    fn no_offsets_is_the_instrument_itself() {
        for (name, strings) in SHIPPED {
            let def = loaded(name);
            let same = retune(&def, &vec![0; strings]).unwrap();
            assert_eq!(same.def, def, "{name}");
            assert!(same.warnings.is_empty(), "{name}");
            assert_eq!(
                same.lowest_note,
                def.strings.iter().map(|s| s.note).fold(f32::MAX, f32::min)
            );
        }
    }

    #[test]
    fn every_preset_on_every_shipped_instrument_stays_inside_the_file_bounds() {
        for (name, strings) in SHIPPED {
            let def = loaded(name);
            let Some(list) = presets(strings) else { continue };
            for t in list {
                let retuned = retune(&def, &t.by_string())
                    .unwrap_or_else(|e| panic!("{name} {}: {e}", t.name));
                for ((before, after), semitones) in
                    def.strings.iter().zip(&retuned.def.strings).zip(t.by_string())
                {
                    assert_eq!(after.note, before.note + f32::from(semitones), "{name} {}", t.name);
                }
                for w in &retuned.warnings {
                    eprintln!("{name} {}: {w}", t.name);
                }
            }
        }
    }

    #[test]
    fn the_five_string_bass_drop_a_offsets_by_hand_are_refused_and_not_clamped() {
        let vesper = loaded("vesper");
        assert_eq!(vesper.strings[4].note, 23.0, "the low B0, just above the floor in hertz");
        assert!(presets(5).unwrap().iter().all(|t| t.name != "Drop A"));
        // The same offsets a Drop A would give, by hand: A0 is under the floor. The refusal
        // names the string and the note it would have had, 21 and not the floor's 23.
        match retune(&vesper, &[0, 0, 0, 0, -2]) {
            Err(TuningError::TooLow { string: 4, ordinal: 1, note: 21.0, floor: 23.0 }) => {}
            Err(other) => panic!("refused for another reason: {other}"),
            Ok(retuned) => panic!(
                "an instrument came back, its low string at MIDI {}",
                retuned.def.strings[4].note
            ),
        }
        // One semitone down is Bb0 at 29.1 Hz, still under the floor.
        assert!(matches!(
            retune(&vesper, &[0, 0, 0, 0, -1]),
            Err(TuningError::TooLow { note: 22.0, .. })
        ));
        assert_eq!(vesper, loaded("vesper"));
    }

    #[test]
    fn an_instrument_without_strings_is_refused_and_the_extrema_follow_validation() {
        // Codex's two probes of 16:21Z.
        let mut none = loaded("wren");
        none.strings.clear();
        assert_eq!(retune(&none, &[]).err(), Some(TuningError::NoStrings));
        let mut long_neck = loaded("wren");
        long_neck.fret_count = 50;
        let retuned = retune(&long_neck, &[0; 6]).unwrap();
        assert_eq!(retuned.def.fret_count, 36);
        assert_eq!(retuned.highest_note, 64.0 + 36.0);
        assert_eq!(retuned.lowest_note, 40.0);
    }

    #[test]
    fn what_the_file_could_not_give_is_refused_and_named() {
        let wren = loaded("wren");
        let e = retune(&wren, &[0, 0, 0]).unwrap_err();
        assert_eq!(e, TuningError::StringCount { given: 3, strings: 6 });
        // The high E four octaves up is over the ceiling.
        let e = retune(&wren, &[40, 0, 0, 0, 0, 0]).unwrap_err();
        assert_eq!(e, TuningError::TooHigh { string: 0, ordinal: 6, note: 104.0, ceiling: 100.0 });
        // A slack string dropped four semitones would need less tension than a file may give.
        let mut slack = wren.clone();
        slack.strings[5].tension_n = 11.0;
        let e = retune(&slack, &preset("C standard", 6).unwrap().by_string()).unwrap_err();
        assert!(
            matches!(e, TuningError::Tension { string: 5, ordinal: 1, tension, lo: 10.0, hi: 400.0 } if (tension - 6.93).abs() < 0.01)
        );
        assert_eq!(wren, loaded("wren"), "a refusal changes nothing");
    }
}
