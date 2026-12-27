//! The Acoustic model definitions (A3): strings and courses for the four launch models.
//!
//! Each function returns a definition that passes `AcousticDef::validate` at every reference
//! pitch. Where every number comes from is stated per field, because they are not all alike:
//!
//! * **Strings.** Open pitch, scale, linear density, diameter and construction are taken from
//!   published tension charts, one common set of each kind. A chart rounds its tensions too
//!   much to serve as the pitch source, so linear density is derived from the chart's tension
//!   at the chart's scale, and the contract derives tension from the open pitch. The sources
//!   are named in a provenance note kept outside the repository.
//! * **Loss of the steel six-string.** Starting values from a fit of the rendered bank's band
//!   decay to a reference recording, made with a provisional body in the bank. They are the
//!   string's own loss, so a body takes energy on top. Because they were fitted with a body
//!   present, they are refitted when a body is fitted for the repository; until then the
//!   rigid models here ring longer than the reference.
//! * **Loss elsewhere.** The twelve-string takes the six-string's values by pitch, with its
//!   octave strings interpolated between them. Nylon and ukulele loss holds starting values
//!   read from the training renders of their references.
//! * **Stiffness.** Estimated. Plain steel takes its pinned-end value times 1.25, the ratio
//!   measured on the two plain strings of the steel reference. Wound steel takes the electric
//!   family's value by gauge. Nylon and ukulele stiffness is read from the same renders.
//! * **Velocity.** Each guitar takes a starting exponent for the rise of loudness with
//!   velocity, read from its reference and exact for a linear bank. The ukuleles are linear
//!   until the engine maps velocity to brightness, because there the two rise together.
//! * **The fit.** None of these is fitted through the bank yet. A8a fits what the bank renders
//!   against the renders of the reference.
//! * **No body.** Body modes are a separate fit. Every model here has a rigid bridge, so the
//!   microphone bus carries nothing, and the piezo trim, measured on a provisional body, has
//!   nothing to balance until a body is fitted.
//! * **Intonation and pluck offset** are zero until measured.

use wingfret_acoustic_def::{AcousticDef, CourseDef, MemberDef};

/// How loud a note rises with velocity: the bank is linear, and the engine raises velocity to
/// this power. Each guitar's is its reference's rise in RMS from pp to ff, 12.6, 12.1 and
/// 14.3 dB, over the linear rise of 8.8 dB. A starting value, to be fitted again by A8a once
/// velocity also drives brightness. The ukuleles stay linear: there, loudness and brightness
/// rise together by too much to separate them from RMS alone.
const STEEL6_VELOCITY_EXPONENT: f32 = 1.44;
const STEEL12_VELOCITY_EXPONENT: f32 = 1.38;
const NYLON_VELOCITY_EXPONENT: f32 = 1.62;
const UKULELE_VELOCITY_EXPONENT: f32 = 1.0;

/// Starting symmetric detune (cents) on the twelve-string's two unison courses (B3 and E4),
/// derived from the training reference's per-partial beat rates (~2.0–2.5 cents). Keeps each
/// member within ±1 cent of concert pitch and avoids 2 ms pair-delay cancellation at open B3
/// and fret-14 E4 while preserving the 0-cent `PairDetuneCents` control default.
const STEEL12_UNISON_DETUNE_CENTS: f64 = 1.0;

/// Fret limits are a playable range, not physics.
const STEEL_FRETS: u8 = 20;
const NYLON_FRETS: u8 = 19;
/// Concert and tenor ukulele.
const UKULELE_FRETS: [u8; 2] = [15, 18];

/// Intrinsic decay in seconds of the low and the high partials, and the frequency in hertz
/// where the decay rate is halfway: (`t60_low_s`, `t60_high_s`, `loss_corner_hz`).
type Loss = (f32, f32, f32);

/// The steel six-string's loss by open pitch, as fitted.
const STEEL6_LOSS: [(u8, Loss); 6] = [
    (40, (14.0, 1.7, 5000.0)),
    (45, (20.0, 2.2, 1500.0)),
    (50, (17.0, 2.2, 2500.0)),
    (55, (20.0, 2.8, 1500.0)),
    (59, (17.0, 2.2, 2500.0)),
    (64, (10.0, 3.5, 1500.0)),
];

/// Loss and stiffness of the three strings that both ukulele tunings share, third to first
/// course. The two renders of them disagree, so each takes one value pooled over both.
const UKULELE_SHARED: [(Loss, f32); 3] = [
    ((7.57, 1.225, 951.0), 3.40e-4),
    ((3.52, 1.165, 1890.0), 1.72e-4),
    ((5.27, 1.110, 1980.0), 1.12e-4),
];

/// Young's modulus of music wire, pascals.
const STEEL_PA: f64 = 200.0e9;
/// Stiffness of a plain steel string as a multiple of its pinned-end value. The two plain
/// strings of the steel reference measure 1.18 and 1.28 times it. The electric family's two
/// thicker plain strings sit at 1.1 and 1.5; its thinnest sits at 3.0 and is not followed.
const PLAIN_STEEL_FACTOR: f64 = 1.25;
/// The electric family's wound steel strings: diameter in millimetres and stiffness.
const ELECTRIC_WOUND_STEEL: [(f64, f32); 4] =
    [(0.660, 4.0e-5), (0.914, 5.0e-5), (1.168, 6.0e-5), (1.499, 8.0e-5)];

fn hz(open_midi: u8) -> f64 {
    440.0 * 2.0f64.powf((f64::from(open_midi) - 69.0) / 12.0)
}

/// Loss for a steel member at `open_midi`: the fitted string's own, and for any other pitch,
/// such as a twelve-string's octave string, linear in pitch between its two neighbours.
fn steel_loss(open_midi: u8) -> Loss {
    let first = STEEL6_LOSS[0];
    let last = STEEL6_LOSS[STEEL6_LOSS.len() - 1];
    if open_midi <= first.0 {
        return first.1;
    }
    if open_midi >= last.0 {
        return last.1;
    }
    let i =
        STEEL6_LOSS.iter().position(|&(midi, _)| midi > open_midi).unwrap_or(STEEL6_LOSS.len() - 1);
    let (midi_lo, lo) = STEEL6_LOSS[i - 1];
    let (midi_hi, hi) = STEEL6_LOSS[i];
    let part = f64::from(open_midi - midi_lo) / f64::from(midi_hi - midi_lo);
    let between = |a: f32, b: f32| (f64::from(a) + (f64::from(b) - f64::from(a)) * part) as f32;
    (between(lo.0, hi.0), between(lo.1, hi.1), between(lo.2, hi.2))
}

/// Stiffness of a plain steel string: its pinned-end value, `pi^2 E I / (T L^2)` for a solid
/// round section, times [`PLAIN_STEEL_FACTOR`].
fn plain_steel_stiffness(diameter_m: f64, tension_n: f64, scale_m: f64) -> f32 {
    let pi = std::f64::consts::PI;
    let second_moment = pi * diameter_m.powi(4) / 64.0;
    let pinned = pi * pi * STEEL_PA * second_moment / (tension_n * scale_m * scale_m);
    (PLAIN_STEEL_FACTOR * pinned) as f32
}

/// Stiffness of a wound steel string by gauge: linear between the electric family's wound
/// strings and constant beyond them.
fn wound_steel_stiffness(diameter_m: f64) -> f32 {
    let d = diameter_m * 1e3;
    let last = ELECTRIC_WOUND_STEEL.len() - 1;
    let Some(i) = ELECTRIC_WOUND_STEEL.iter().position(|&(gauge, _)| gauge > d) else {
        return ELECTRIC_WOUND_STEEL[last].1;
    };
    if i == 0 {
        return ELECTRIC_WOUND_STEEL[0].1;
    }
    let (g_lo, b_lo) = ELECTRIC_WOUND_STEEL[i - 1];
    let (g_hi, b_hi) = ELECTRIC_WOUND_STEEL[i];
    (f64::from(b_lo) + (f64::from(b_hi) - f64::from(b_lo)) * ((d - g_lo) / (g_hi - g_lo))) as f32
}

fn member(
    open_midi: u8,
    scale_m: f64,
    linear_density: f64,
    diameter_mm: f64,
    wound: bool,
    loss: Loss,
    stiffness: f32,
) -> MemberDef {
    MemberDef {
        open_midi,
        scale_length_m: scale_m,
        linear_density_kg_per_m: linear_density,
        diameter_m: diameter_mm * 1e-3,
        wound,
        detune_cents: 0.0,
        t60_low_s: loss.0,
        t60_high_s: loss.1,
        loss_corner_hz: loss.2,
        inharmonicity: stiffness,
        intonation_cents: 0.0,
        pluck_offset_m: 0.0,
    }
}

/// A steel member: its loss by pitch and its stiffness from its construction and tension.
fn steel(
    open_midi: u8,
    scale_m: f64,
    linear_density: f64,
    diameter_mm: f64,
    wound: bool,
) -> MemberDef {
    let tension_n = linear_density * (2.0 * scale_m * hz(open_midi)).powi(2);
    let stiffness = if wound {
        wound_steel_stiffness(diameter_mm * 1e-3)
    } else {
        plain_steel_stiffness(diameter_mm * 1e-3, tension_n, scale_m)
    };
    member(open_midi, scale_m, linear_density, diameter_mm, wound, steel_loss(open_midi), stiffness)
}

fn course(members: [u8; 2], count: u8, primary_member: u8, last_fret: u8) -> CourseDef {
    CourseDef { members, count, primary_member, first_fret: 0, last_fret }
}

fn definition(
    piezo_trim_db: f32,
    velocity_exponent: f32,
    courses: Vec<CourseDef>,
    members: Vec<MemberDef>,
) -> AcousticDef {
    AcousticDef {
        tight_timing: false,
        piezo_trim_db,
        hf_radiation_gain: 0.0,
        hf_radiation_corner_hz: 2000.0,
        velocity_exponent,
        velocity_hardness: 0.0,
        velocity_contact_octaves: 0.0,
        excitation_impedance_ref_kg_per_s: 0.0,
        excitation_length_exponent: 0.0,
        courses,
        members,
        modes: Vec::new(),
    }
}

/// Steel six-string: a light phosphor-bronze set, 0.012 to 0.053 inches, at a 648 mm scale.
///
/// Courses run from the bass-side edge to the treble-side edge. Bass courses (E2 and D3) carry
/// steel6-specific high-band loss overrides without altering the shared table used by `steel12`.
/// Excitation scaling (`Z_ref = 0.55 kg/s`, length exponent `0.5`) balances string-to-string
/// and fretted saddle force across the neck.
pub fn steel6() -> AcousticDef {
    let scale = 0.648;
    // Open pitch, linear density and diameter of each string, bass side first.
    let strings = [
        (40, 9.759e-3, 1.346, true),
        (45, 6.352e-3, 1.067, true),
        (50, 3.688e-3, 0.813, true),
        (55, 2.078e-3, 0.610, true),
        (59, 1.015e-3, 0.406, false),
        (64, 5.711e-4, 0.305, false),
    ];
    let members = strings
        .iter()
        .map(|&(midi, density, diameter, wound)| {
            let mut m = steel(midi, scale, density, diameter, wound);
            match midi {
                40 => {
                    m.t60_high_s = 1.0;
                    m.loss_corner_hz = 1200.0;
                }
                50 => m.loss_corner_hz = 1500.0,
                _ => {}
            }
            m
        })
        .collect();
    let courses = (0..6).map(|i| course([i, 0], 1, 0, STEEL_FRETS)).collect();
    let mut def = definition(0.0, STEEL6_VELOCITY_EXPONENT, courses, members);
    def.excitation_impedance_ref_kg_per_s = 0.55;
    def.excitation_length_exponent = 0.5;
    def
}

/// Steel twelve-string: a light set, 0.008 to 0.047 inches, at a 635 mm scale.
///
/// Each course lists its members in downstroke order. The four bass courses carry the octave
/// string first, and the solver matches the fundamental, which is member 1 there. The two
/// treble courses are unison pairs with a starting symmetric ±1 cent per-member detune
/// (`-1.0` / `+1.0` cents, derived from the training reference's per-partial beat rate),
/// keeping the `PairDetuneCents` control default at 0 while preventing 2 ms pair-delay
/// cancellation at open B3 and fret-14 E4. (Setting `PairDetuneCents` to `-2` shifts the
/// second member of every pair, including the octave courses, and brings the unisons together
/// at `-1` cent.) Loss is the six-string's by pitch. That interpolation ignores construction:
/// the A3 octave string, plain, lies between a wound and a plain neighbour, and the G4 octave
/// string takes the high E's values unchanged. No octave string's loss is fitted.
pub fn steel12() -> AcousticDef {
    let scale = 0.635;
    // Open pitch, linear density and diameter of each string, course by course in downstroke
    // order.
    let strings = [
        [(52, 2.632e-3, 0.686, true), (40, 7.786e-3, 1.194, true)],
        [(57, 1.285e-3, 0.457, false), (45, 5.413e-3, 0.991, true)],
        [(62, 5.711e-4, 0.305, false), (50, 3.290e-3, 0.762, true)],
        [(67, 2.539e-4, 0.203, false), (55, 1.929e-3, 0.584, true)],
        [(59, 7.774e-4, 0.356, false), (59, 7.774e-4, 0.356, false)],
        [(64, 3.967e-4, 0.254, false), (64, 3.967e-4, 0.254, false)],
    ];
    let members = strings
        .iter()
        .flat_map(|pair| {
            let unison = pair[0].0 == pair[1].0;
            pair.iter().enumerate().map(move |(slot, &(midi, density, diameter, wound))| {
                let mut m = steel(midi, scale, density, diameter, wound);
                if unison {
                    m.detune_cents = if slot == 0 {
                        -STEEL12_UNISON_DETUNE_CENTS
                    } else {
                        STEEL12_UNISON_DETUNE_CENTS
                    };
                }
                m
            })
        })
        .collect();
    let courses = strings
        .iter()
        .enumerate()
        .map(|(c, pair)| {
            let first = (2 * c) as u8;
            let [octave, fundamental] = *pair;
            let primary = if octave.0 == fundamental.0 + 12 { 1 } else { 0 };
            course([first, first + 1], 2, primary, STEEL_FRETS)
        })
        .collect();
    definition(0.0, STEEL12_VELOCITY_EXPONENT, courses, members)
}

/// Nylon six-string: a normal-tension set at a 650 mm scale.
///
/// Loss and stiffness are starting values read from the training renders of the nylon
/// reference. The loss of a string is set to the decay of its open fundamental and of the band
/// around 2 kHz on that recording, then corrected once through the rigid bank, so that here
/// every open string decays as on the reference. That decay includes the drain of the
/// reference's own body. A8a fits these through the bank.
pub fn nylon6() -> AcousticDef {
    let scale = 0.650;
    // Open pitch, linear density, diameter, wound, loss and stiffness, bass side first.
    let strings = [
        (40, 5.504e-3, 1.092, true, (10.22, 0.55, 4800.0), 2.03e-5),
        (45, 3.459e-3, 0.889, true, (14.43, 1.27, 2250.0), 1.45e-5),
        (50, 1.904e-3, 0.737, true, (12.63, 1.06, 3650.0), 1.26e-5),
        (55, 8.154e-4, 1.024, false, (3.18, 1.25, 2350.0), 6.82e-5),
        (59, 5.180e-4, 0.818, false, (4.37, 1.40, 2370.0), 3.72e-5),
        (64, 3.924e-4, 0.711, false, (5.01, 0.79, 3500.0), 2.09e-5),
    ];
    let members = strings
        .iter()
        .map(|&(midi, density, diameter, wound, loss, stiffness)| {
            member(midi, scale, density, diameter, wound, loss, stiffness)
        })
        .collect();
    let courses = (0..6).map(|i| course([i, 0], 1, 0, NYLON_FRETS)).collect();
    definition(4.0, NYLON_VELOCITY_EXPONENT, courses, members)
}

/// Ukulele scale length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UkeScale {
    /// 380 mm.
    Concert,
    /// 432 mm.
    Tenor,
}

/// Ukulele fourth-course tuning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UkeTuning {
    /// Re-entrant: the fourth course is tuned to G4, above the third course's C4.
    HighG,
    /// Linear: the fourth course is tuned to G3 on a wound string.
    LowG,
}

/// Ukulele: a synthetic-gut monofilament set, at a concert or a tenor scale, with a high or a
/// low fourth course.
///
/// Courses run from the fourth string to the first, so the first course is the highest pitch
/// in the re-entrant tuning and no rule here may sort by pitch.
///
/// The reference is a tenor. Loss and stiffness were read on it at full velocity, and A8a
/// fits them through the bank. As with the nylon model, the loss is set to the open fundamental
/// and the band around 2 kHz and corrected once through the rigid bank. The fourth course has
/// its own values for each tuning. The other three strings are the same strings in both
/// tunings and take one value each, pooled over both renders. On the reference the decay
/// depends on how hard the string is played: the wound low fourth course decays in 13.7 s at
/// pp and 6.2 s at ff, so A8a reports the dynamics separately.
///
/// The concert has the same strings at other gauges and tensions. Its loss is the tenor's. Its
/// stiffness follows from the tenor's by `d^4 / (T L^2)` of its own strings. The piezo trim is
/// a starting value for each tuning.
pub fn uke4(scale: UkeScale, tuning: UkeTuning) -> AcousticDef {
    let concert = matches!(scale, UkeScale::Concert);
    let high_g = matches!(tuning, UkeTuning::HighG);
    let (scale_m, frets) =
        if concert { (0.380, UKULELE_FRETS[0]) } else { (0.432, UKULELE_FRETS[1]) };
    // Loss and stiffness of the fourth course, read on the reference for the tuning.
    let fourth = match tuning {
        UkeTuning::HighG => ((2.98, 1.16, 1410.0), 1.39e-4),
        UkeTuning::LowG => ((6.49, 1.08, 2120.0), 4.21e-5),
    };
    let fit = [fourth, UKULELE_SHARED[0], UKULELE_SHARED[1], UKULELE_SHARED[2]];
    // Open pitch, linear density and diameter of each course, fourth to first, on each scale.
    let on_tenor = match tuning {
        UkeTuning::HighG => {
            [(67, 5.391e-4, 0.73), (60, 1.012e-3, 1.00), (64, 7.140e-4, 0.84), (69, 4.544e-4, 0.67)]
        }
        UkeTuning::LowG => {
            [(55, 1.927e-3, 0.70), (60, 1.012e-3, 1.00), (64, 7.140e-4, 0.84), (69, 4.544e-4, 0.67)]
        }
    };
    let on_concert = match tuning {
        UkeTuning::HighG => {
            [(67, 4.979e-4, 0.70), (60, 9.549e-4, 0.97), (64, 6.824e-4, 0.82), (69, 4.292e-4, 0.65)]
        }
        UkeTuning::LowG => {
            [(55, 1.934e-3, 0.70), (60, 9.549e-4, 0.97), (64, 6.824e-4, 0.82), (69, 4.292e-4, 0.65)]
        }
    };
    let trim_db = match tuning {
        UkeTuning::HighG => 9.0,
        UkeTuning::LowG => 7.5,
    };
    let members = fit
        .iter()
        .enumerate()
        .map(|(i, &(loss, stiffness))| {
            let (midi, density, diameter) = if concert { on_concert[i] } else { on_tenor[i] };
            let stiffness = if concert {
                stiffness_of_another_string(
                    stiffness,
                    (on_tenor[i].2, on_tenor[i].1, 0.432, on_tenor[i].0),
                    (diameter, density, 0.380, midi),
                )
            } else {
                stiffness
            };
            member(midi, scale_m, density, diameter, i == 0 && !high_g, loss, stiffness)
        })
        .collect();
    let courses = (0..4).map(|i| course([i, 0], 1, 0, frets)).collect();
    definition(trim_db, UKULELE_VELOCITY_EXPONENT, courses, members)
}

/// The stiffness of a string carried to another gauge, tension and scale, as `d^4 / (T L^2)`
/// says: (`diameter_mm`, `linear_density`, `scale_m`, `open_midi`) before and after. Tension
/// follows from the pitch, so it is derived here rather than passed.
fn stiffness_of_another_string(
    stiffness: f32,
    from: (f64, f64, f64, u8),
    to: (f64, f64, f64, u8),
) -> f32 {
    let tension = |(_, density, scale_m, midi): (f64, f64, f64, u8)| {
        density * (2.0 * scale_m * hz(midi)).powi(2)
    };
    let ratio = (to.0 / from.0).powi(4) * (tension(from) / tension(to)) * (from.2 / to.2).powi(2);
    (f64::from(stiffness) * ratio) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_steel_stiffness_is_the_pinned_end_value_times_the_factor() {
        // By hand for 0.406 mm at 104 N on 648 mm: I = 1.333e-15 m^4 with E = 200 GPa, so the
        // pinned-end value is 6.03e-5 before the factor.
        let got = plain_steel_stiffness(0.406e-3, 104.0, 0.648);
        let want = 6.03e-5 * PLAIN_STEEL_FACTOR;
        assert!((f64::from(got) / want - 1.0).abs() < 0.01, "{got:.3e} against {want:.3e}");
        // The factor is no more than the evidence for it: between the two ratios measured on
        // the plain strings of the reference.
        assert!((1.18..=1.28).contains(&PLAIN_STEEL_FACTOR), "{PLAIN_STEEL_FACTOR}");
        // The fourth power of the diameter, the inverse tension, the inverse square of the length.
        let base = plain_steel_stiffness(0.2032e-3, 62.9, 0.635);
        assert!(
            (plain_steel_stiffness(0.2032e-3 * 2.0f64.powf(0.25), 62.9, 0.635) / base - 2.0).abs()
                < 1e-4
        );
        assert!((plain_steel_stiffness(0.2032e-3, 125.8, 0.635) / base - 0.5).abs() < 1e-4);
        let long = plain_steel_stiffness(0.2032e-3, 62.9, 0.635 * 2.0f64.sqrt());
        assert!((long / base - 0.5).abs() < 1e-4);
    }

    #[test]
    fn wound_steel_stiffness_reproduces_the_electric_family_and_stops_at_its_ends() {
        for (diameter_mm, stiffness) in ELECTRIC_WOUND_STEEL {
            let got = wound_steel_stiffness(diameter_mm * 1e-3);
            assert!((got - stiffness).abs() <= stiffness * 1e-5);
        }
        let between = wound_steel_stiffness(0.813e-3);
        assert!(4.0e-5 < between && between < 5.0e-5, "{between:.3e}");
        assert_eq!(wound_steel_stiffness(0.610e-3), 4.0e-5);
        let heavy = wound_steel_stiffness(1.346e-3);
        assert!(6.0e-5 < heavy && heavy < 8.0e-5, "{heavy:.3e}");
    }

    #[test]
    fn steel_loss_is_the_fit_at_its_pitches_and_between_them_elsewhere() {
        for (midi, loss) in STEEL6_LOSS {
            assert_eq!(steel_loss(midi), loss, "{midi}");
        }
        assert_eq!(steel_loss(67), STEEL6_LOSS[5].1, "above the last fitted pitch");
        assert_eq!(steel_loss(28), STEEL6_LOSS[0].1, "below the first fitted pitch");
        assert_eq!(steel_loss(57), (18.5, 2.5, 2000.0), "halfway between two fitted pitches");
    }
}
