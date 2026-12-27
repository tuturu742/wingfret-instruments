//! The definitions against the contract and the Acoustic brief's first-stage gate.

use wingfret_acoustic_def::{AcousticDef, MemberDef};
use wingfret_acoustic_models::{UkeScale, UkeTuning, nylon6, steel6, steel12, uke4};

fn hz(midi: u8) -> f64 {
    440.0 * 2.0f64.powf((f64::from(midi) - 69.0) / 12.0)
}

fn cents(f: f64, reference: f64) -> f64 {
    1200.0 * (f / reference).log2()
}

/// The ideal fundamental of a flexible string from the definition's own data.
fn ideal_hz(m: &MemberDef) -> f64 {
    (m.open_tension_n(440.0) / m.linear_density_kg_per_m).sqrt() / (2.0 * m.scale_length_m)
}

/// The published tension of every member at the model's scale, in newtons at 440 Hz, in the
/// order the definitions list their members. The definitions never read these; the test does.
fn chart_tensions() -> Vec<(&'static str, AcousticDef, Vec<f64>)> {
    let concert = |fourth: f64| vec![fourth, 37.8, 42.8, 48.0];
    let tenor = |fourth: f64| vec![fourth, 51.7, 57.9, 65.7];
    vec![
        ("steel6", steel6(), vec![111.2, 129.0, 133.4, 134.0, 103.9, 104.1]),
        (
            "steel12",
            steel12(),
            vec![115.3, 85.3, 100.3, 105.7, 79.4, 114.4, 62.9, 119.5, 76.5, 76.5, 69.5, 69.5],
        ),
        ("nylon6", nylon6(), vec![63.2, 70.7, 69.3, 52.9, 53.4, 72.1]),
        ("uke4-concert-high-g", uke4(UkeScale::Concert, UkeTuning::HighG), concert(44.2)),
        ("uke4-concert-low-g", uke4(UkeScale::Concert, UkeTuning::LowG), concert(42.9)),
        ("uke4-tenor-high-g", uke4(UkeScale::Tenor, UkeTuning::HighG), tenor(61.8)),
        ("uke4-tenor-low-g", uke4(UkeScale::Tenor, UkeTuning::LowG), tenor(55.2)),
    ]
}

#[test]
fn every_model_validates_at_both_reference_ends() {
    for (name, model, _) in chart_tensions() {
        for reference_hz in [415.0, 440.0, 466.0] {
            assert_eq!(model.validate(reference_hz), Ok(()), "{name} at {reference_hz} Hz");
        }
    }
}

#[test]
fn every_member_is_within_one_cent_of_its_pitch_at_zero_detune() {
    // The brief's first-stage gate with definition detune offsets explicitly zeroed: holds by
    // construction while the contract derives tension from the open pitch; stays so that a
    // definition that ever stores tension cannot drift.
    for (name, model, _) in chart_tensions() {
        for m in &model.members {
            let mut zeroed = *m;
            zeroed.detune_cents = 0.0;
            let c = cents(ideal_hz(&zeroed), hz(zeroed.open_midi));
            assert!(c.abs() <= 1.0, "{name}: member {} is {c:+.3} cents", zeroed.open_midi);
        }
    }
}

#[test]
fn tuned_members_hit_their_intended_pitch_and_only_steel12_unisons_are_detuned() {
    for (name, model, _) in chart_tensions() {
        for (i, m) in model.members.iter().enumerate() {
            let expected_detune =
                if name == "steel12" && i >= 8 { if i % 2 == 0 { -1.0 } else { 1.0 } } else { 0.0 };
            assert_eq!(
                m.detune_cents, expected_detune,
                "{name}: member {i} (midi {}) detune",
                m.open_midi
            );
            let intended_hz = hz(m.open_midi) * 2.0f64.powf(m.detune_cents / 1200.0);
            let err_c = cents(ideal_hz(m), intended_hz);
            assert!(
                err_c.abs() <= 0.01,
                "{name}: member {i} is {err_c:+.4} cents from intended pitch"
            );
        }
    }
}

#[test]
fn derived_tension_reproduces_the_published_charts() {
    // Linear density is derived from the published tension at the published scale, so each
    // member must return that tension. The brief flags a discrepancy above 5%; as these are
    // the very values the density came from, 1% catches a slip in copying.
    for (name, model, chart) in chart_tensions() {
        assert_eq!(model.members.len(), chart.len(), "{name}");
        for (m, &published) in model.members.iter().zip(&chart) {
            let derived = m.open_tension_n(440.0);
            let error = (derived / published - 1.0).abs();
            assert!(
                error < 0.01,
                "{name}: member {} has {derived:.2} N against {published:.1} N",
                m.open_midi
            );
        }
    }
}

#[test]
fn plain_members_have_the_density_of_their_material() {
    // Mass per length and diameter must belong to the same string. For a plain string the
    // ratio is the material's density; a wound string reads lower and is not checked.
    for (name, model, _) in chart_tensions() {
        for m in model.members.iter().filter(|m| !m.wound) {
            let area = std::f64::consts::PI * m.diameter_m * m.diameter_m / 4.0;
            let density = m.linear_density_kg_per_m / area;
            let (target, tolerance) = match name {
                "nylon6" => (1150.0, 0.20),
                n if n.starts_with("uke4") => (1300.0, 0.10),
                _ => (7850.0, 0.05),
            };
            assert!(
                (density / target - 1.0).abs() <= tolerance,
                "{name}: member {} has density {density:.0} kg/m3",
                m.open_midi
            );
        }
    }
}

#[test]
fn courses_follow_the_brief() {
    // Twelve-string: members in downstroke order, the octave first on the four bass courses,
    // and the solver's primary is the fundamental there and the first member elsewhere.
    let twelve = steel12();
    assert_eq!(twelve.courses.len(), 6);
    assert_eq!(twelve.members.len(), 12);
    for (c, course) in twelve.courses.iter().enumerate() {
        assert_eq!(course.count, 2);
        let [a, b] = course.members;
        let (first, second) = (&twelve.members[usize::from(a)], &twelve.members[usize::from(b)]);
        if c < 4 {
            assert_eq!(first.open_midi, second.open_midi + 12);
            assert_eq!(course.primary_member, 1);
        } else {
            assert_eq!(first.open_midi, second.open_midi);
            assert_eq!(course.primary_member, 0);
        }
    }
    // MIDI 40 resolves to the first course, open, on its primary member.
    let course = &twelve.courses[0];
    let primary = usize::from(course.members[usize::from(course.primary_member)]);
    assert_eq!(twelve.members[primary].open_midi, 40);

    // Every model as the brief's table lists it: each course's members in downstroke order.
    assert_eq!(course_pitches(&steel6()), [[40], [45], [50], [55], [59], [64]]);
    assert_eq!(course_pitches(&nylon6()), [[40], [45], [50], [55], [59], [64]]);
    assert_eq!(
        course_pitches(&twelve),
        [[52, 40], [57, 45], [62, 50], [67, 55], [59, 59], [64, 64]]
    );
    for scale in [UkeScale::Concert, UkeScale::Tenor] {
        assert_eq!(course_pitches(&uke4(scale, UkeTuning::HighG)), [[67], [60], [64], [69]]);
        assert_eq!(course_pitches(&uke4(scale, UkeTuning::LowG)), [[55], [60], [64], [69]]);
    }
    for (name, model, _) in chart_tensions() {
        if name == "steel12" {
            continue;
        }
        assert!(
            model.courses.iter().all(|c| c.count == 1 && c.primary_member == 0),
            "{name}: only the twelve-string has two members per course"
        );
    }

    // Ukulele, re-entrant: courses run fourth to first string, so the first course is G4,
    // above the second course's C4. No model may sort its courses by pitch.
    for scale in [UkeScale::Concert, UkeScale::Tenor] {
        let pitches: Vec<u8> =
            uke4(scale, UkeTuning::HighG).members.iter().map(|m| m.open_midi).collect();
        assert_eq!(pitches, [67, 60, 64, 69]);
        assert_eq!(pitches.iter().min(), Some(&60));
    }
}

/// The open pitch of each course's members in downstroke order, ignoring unused slots.
fn course_pitches(model: &AcousticDef) -> Vec<Vec<u8>> {
    model
        .courses
        .iter()
        .map(|course| {
            course.members[..usize::from(course.count)]
                .iter()
                .map(|&i| model.members[usize::from(i)].open_midi)
                .collect()
        })
        .collect()
}

#[test]
fn scales_and_fret_limits_are_the_briefs() {
    let scales = |model: &AcousticDef| {
        let mut s: Vec<f64> = model.members.iter().map(|m| m.scale_length_m).collect();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        s.dedup();
        s
    };
    assert_eq!(scales(&steel6()), [0.648]);
    assert_eq!(scales(&steel12()), [0.635]);
    assert_eq!(scales(&nylon6()), [0.650]);
    assert_eq!(scales(&uke4(UkeScale::Concert, UkeTuning::HighG)), [0.380]);
    assert_eq!(scales(&uke4(UkeScale::Tenor, UkeTuning::HighG)), [0.432]);

    let last = |model: &AcousticDef| model.courses.iter().map(|c| c.last_fret).collect::<Vec<_>>();
    assert_eq!(last(&steel6()), [20; 6]);
    assert_eq!(last(&steel12()), [20; 6]);
    assert_eq!(last(&nylon6()), [19; 6]);
    assert_eq!(last(&uke4(UkeScale::Concert, UkeTuning::HighG)), [15; 4]);
    assert_eq!(last(&uke4(UkeScale::Tenor, UkeTuning::HighG)), [18; 4]);
    for (name, model, _) in chart_tensions() {
        assert!(model.courses.iter().all(|c| c.first_fret == 0), "{name}: F01 starts at zero");
    }
}

#[test]
fn the_ukulele_tunings_share_three_strings_and_the_concert_scales_its_stiffness() {
    let tenor_high = uke4(UkeScale::Tenor, UkeTuning::HighG);
    let tenor_low = uke4(UkeScale::Tenor, UkeTuning::LowG);
    let concert_high = uke4(UkeScale::Concert, UkeTuning::HighG);
    let concert_low = uke4(UkeScale::Concert, UkeTuning::LowG);
    // The third, second and first strings are the same strings in both tunings: the same loss
    // and stiffness, so that switching tuning does not change how long they ring.
    for i in 1..4 {
        for pair in [
            (&tenor_high.members[i], &tenor_low.members[i]),
            (&concert_high.members[i], &concert_low.members[i]),
        ] {
            let (a, b) = pair;
            assert_eq!(
                (a.t60_low_s, a.t60_high_s, a.loss_corner_hz, a.inharmonicity),
                (b.t60_low_s, b.t60_high_s, b.loss_corner_hz, b.inharmonicity),
                "string {i}"
            );
            assert_eq!(
                (a.open_midi, a.linear_density_kg_per_m, a.diameter_m),
                (b.open_midi, b.linear_density_kg_per_m, b.diameter_m),
                "string {i}"
            );
        }
    }
    // The fourth course differs by tuning, in pitch at least.
    assert_ne!(tenor_high.members[0].open_midi, tenor_low.members[0].open_midi);
    // The concert's loss is the tenor's. Its stiffness is higher, by its own strings'
    // d^4 / (T L^2): 1.53 to 1.59 times on the monofilaments, 1.66 on the wound fourth course.
    for i in 0..4 {
        let (t, c) = (&tenor_high.members[i], &concert_high.members[i]);
        assert_eq!(
            (t.t60_low_s, t.t60_high_s, t.loss_corner_hz),
            (c.t60_low_s, c.t60_high_s, c.loss_corner_hz),
            "string {i}"
        );
        let ratio = f64::from(c.inharmonicity) / f64::from(t.inharmonicity);
        assert!((1.52..=1.60).contains(&ratio), "string {i}: {ratio:.3}");
    }
    let ratio = f64::from(concert_low.members[0].inharmonicity)
        / f64::from(tenor_low.members[0].inharmonicity);
    assert!((1.64..=1.68).contains(&ratio), "wound fourth course: {ratio:.3}");
}

#[test]
fn each_guitar_takes_its_measured_exponent_and_the_ukuleles_stay_linear() {
    let near = |model: &AcousticDef, want: f32| (model.velocity_exponent - want).abs() < 1e-6;
    assert!(near(&steel6(), 1.44));
    assert!(near(&steel12(), 1.38));
    assert!(near(&nylon6(), 1.62));
    for scale in [UkeScale::Concert, UkeScale::Tenor] {
        for tuning in [UkeTuning::HighG, UkeTuning::LowG] {
            assert_eq!(uke4(scale, tuning).velocity_exponent, 1.0);
        }
    }
    // Every value is inside the range the contract validates, at both reference ends.
    for (name, model, _) in chart_tensions() {
        for reference_hz in [415.0, 440.0, 466.0] {
            assert_eq!(model.validate(reference_hz), Ok(()), "{name} at {reference_hz} Hz");
        }
    }
}

#[test]
fn no_model_carries_a_body_yet() {
    for (name, model, _) in chart_tensions() {
        assert!(model.modes.is_empty(), "{name}");
        assert_eq!(model.hf_radiation_gain, 0.0, "{name}");
    }
}

#[test]
fn nothing_is_detuned_or_shifted_before_it_is_measured() {
    for (name, model, _) in chart_tensions() {
        for m in &model.members {
            assert_eq!(m.intonation_cents, 0.0, "{name}: member {}", m.open_midi);
            assert_eq!(m.pluck_offset_m, 0.0, "{name}: member {}", m.open_midi);
        }
    }
}

#[test]
fn only_steel6_uses_excitation_scaling_and_isolated_bass_loss() {
    for (name, model, _) in chart_tensions() {
        if name == "steel6" {
            assert!((model.excitation_impedance_ref_kg_per_s - 0.55).abs() < 1e-12);
            assert!((model.excitation_length_exponent - 0.5).abs() < 1e-6);
        } else {
            assert_eq!(model.excitation_impedance_ref_kg_per_s, 0.0, "{name}");
            assert_eq!(model.excitation_length_exponent, 0.0, "{name}");
        }
    }
    let s6 = steel6();
    let s12 = steel12();
    // Steel6 bass-course high-band loss overrides stay isolated from steel12.
    assert_eq!(
        (s6.members[0].t60_low_s, s6.members[0].t60_high_s, s6.members[0].loss_corner_hz),
        (14.0, 1.0, 1200.0)
    );
    assert_eq!(
        (s6.members[2].t60_low_s, s6.members[2].t60_high_s, s6.members[2].loss_corner_hz),
        (17.0, 2.2, 1500.0)
    );
    assert_eq!(
        (s12.members[1].t60_low_s, s12.members[1].t60_high_s, s12.members[1].loss_corner_hz),
        (14.0, 1.7, 5000.0)
    );
    assert_eq!(
        (s12.members[5].t60_low_s, s12.members[5].t60_high_s, s12.members[5].loss_corner_hz),
        (17.0, 2.2, 2500.0)
    );
}
