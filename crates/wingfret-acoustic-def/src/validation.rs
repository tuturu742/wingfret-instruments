use super::{AcousticDef, MAX_ACOUSTIC_FRET, MAX_BODY_MODES, MAX_COURSES, MAX_MEMBERS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefinitionError {
    Capacity,
    Reference,
    VelocityExponent,
    VelocityHardness,
    VelocityContactOctaves,
    ExcitationImpedance,
    ExcitationLength,
    PiezoTrim,
    Radiation,
    Course(usize),
    Member(usize),
    Unassigned(usize),
    Tension(usize),
    BodyMode(usize),
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

impl AcousticDef {
    /// Structural checks for acoustic definitions. The bank must still validate
    /// rate-dependent delay lengths and mode frequencies during preparation.
    pub fn validate(&self, reference_hz: f64) -> Result<(), DefinitionError> {
        use DefinitionError as Error;
        if !(1..=MAX_COURSES).contains(&self.courses.len())
            || !(1..=MAX_MEMBERS).contains(&self.members.len())
            || self.modes.len() > MAX_BODY_MODES
        {
            return Err(Error::Capacity);
        }
        if !(415.0..=466.0).contains(&reference_hz) {
            return Err(Error::Reference);
        }
        if !(0.5..=3.0).contains(&self.velocity_exponent) {
            return Err(Error::VelocityExponent);
        }
        if !(0.0..=1.0).contains(&self.velocity_hardness) {
            return Err(Error::VelocityHardness);
        }
        if !(0.0..=5.5).contains(&self.velocity_contact_octaves) {
            return Err(Error::VelocityContactOctaves);
        }
        if self.excitation_impedance_ref_kg_per_s != 0.0
            && !(0.05..=10.0).contains(&self.excitation_impedance_ref_kg_per_s)
        {
            return Err(Error::ExcitationImpedance);
        }
        if !(0.0..=1.0).contains(&self.excitation_length_exponent) {
            return Err(Error::ExcitationLength);
        }
        if !self.piezo_trim_db.is_finite() {
            return Err(Error::PiezoTrim);
        }

        if !self.hf_radiation_gain.is_finite()
            || !(1000.0..=4000.0).contains(&self.hf_radiation_corner_hz)
        {
            return Err(Error::Radiation);
        }

        let mut assigned = [false; MAX_MEMBERS];
        for (i, course) in self.courses.iter().enumerate() {
            if !(1..=2).contains(&course.count)
                || course.primary_member >= course.count
                || course.first_fret > course.last_fret
                || course.last_fret > MAX_ACOUSTIC_FRET
            {
                return Err(Error::Course(i));
            }
            for &index in &course.members[..usize::from(course.count)] {
                let member = usize::from(index);
                if member >= self.members.len() || assigned[member] {
                    return Err(Error::Course(i));
                }
                assigned[member] = true;
            }
        }

        for (i, member) in self.members.iter().enumerate() {
            if !assigned[i] {
                return Err(Error::Unassigned(i));
            }
            if member.open_midi > 127
                || !positive(member.scale_length_m)
                || !positive(member.linear_density_kg_per_m)
                || !positive(member.diameter_m)
                || !member.detune_cents.is_finite()
                || !(0.2..=60.0).contains(&member.t60_low_s)
                || !(0.05..=member.t60_low_s).contains(&member.t60_high_s)
                || !(100.0..=8000.0).contains(&member.loss_corner_hz)
                || !(0.0..=0.002).contains(&member.inharmonicity)
                || !(-20.0..=20.0).contains(&member.intonation_cents)
                || !member.pluck_offset_m.is_finite()
            {
                return Err(Error::Member(i));
            }
            // Tension increases with the square of the reference frequency.
            // A definition must remain valid across the full automation range.
            if ![415.0, 466.0]
                .into_iter()
                .all(|hz| (5.0..=200.0).contains(&member.open_tension_n(hz)))
            {
                return Err(Error::Tension(i));
            }
        }
        for (i, mode) in self.modes.iter().enumerate() {
            if !positive(mode.frequency_hz)
                || !positive(mode.q)
                || !positive(mode.effective_mass_kg)
                || !mode.radiation_monopole.is_finite()
                || !mode.radiation_dipole.is_finite()
                || !mode.radiation_axis_deg.is_finite()
                || !(mode.radiation_monopole.abs() + mode.radiation_dipole.abs()).is_finite()
            {
                return Err(Error::BodyMode(i));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BodyMode, CourseDef, MemberDef};

    fn pair() -> AcousticDef {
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
            courses: vec![CourseDef {
                members: [0, 1],
                count: 2,
                primary_member: 1,
                first_fret: 0,
                last_fret: 20,
            }],
            members: [52, 40]
                .map(|open_midi| MemberDef {
                    open_midi,
                    scale_length_m: 0.635,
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
                })
                .to_vec(),
            modes: vec![],
        }
    }

    #[test]
    fn rejects_invalid_ownership_without_indexing_untrusted_values() {
        let mut def = pair();
        assert_eq!(def.validate(440.0), Ok(()));
        for (count, primary, second) in [(255, 1, 1), (2, 2, 1), (2, 1, 0), (2, 1, 255), (0, 0, 1)]
        {
            let course = &mut def.courses[0];
            course.count = count;
            course.primary_member = primary;
            course.members[1] = second;
            assert_eq!(def.validate(440.0), Err(DefinitionError::Course(0)));
        }
        def.courses[0].count = 1;
        assert_eq!(def.validate(440.0), Err(DefinitionError::Unassigned(1)));
    }

    #[test]
    fn course_stops_fit_the_bank_before_rendering() {
        let mut def = pair();
        for (first, last) in [(0, 36), (36, 36)] {
            def.courses[0].first_fret = first;
            def.courses[0].last_fret = last;
            assert_eq!(def.validate(440.0), Ok(()));
        }
        for (first, last) in [(0, 37), (37, 37), (255, 255), (6, 5)] {
            def.courses[0].first_fret = first;
            def.courses[0].last_fret = last;
            assert_eq!(def.validate(440.0), Err(DefinitionError::Course(0)));
        }
    }

    #[test]
    fn load_rejects_tension_violations_at_either_automation_endpoint() {
        let mut def = pair();
        def.members[0].linear_density_kg_per_m = 0.0043;
        assert!(def.members[0].open_tension_n(440.0) < 200.0);
        assert_eq!(def.validate(440.0), Err(DefinitionError::Tension(0)));
        def.members[0].linear_density_kg_per_m = 0.00012;
        assert!(def.members[0].open_tension_n(440.0) > 5.0);
        assert_eq!(def.validate(440.0), Err(DefinitionError::Tension(0)));
        assert_eq!(def.validate(f64::NAN), Err(DefinitionError::Reference));
    }

    #[test]
    fn rejects_nonphysical_modes_and_members() {
        let mut def = pair();
        def.modes.push(BodyMode {
            frequency_hz: 180.0,
            q: f64::INFINITY,
            effective_mass_kg: 0.1,
            radiation_monopole: 1.0,
            radiation_dipole: 0.0,
            radiation_axis_deg: 0.0,
        });
        assert_eq!(def.validate(440.0), Err(DefinitionError::BodyMode(0)));
        def.members[0].scale_length_m = -0.635;
        assert_eq!(def.validate(440.0), Err(DefinitionError::Member(0)));
    }

    #[test]
    fn rejects_invalid_loss_and_stiffness() {
        let mut def = pair();
        let original = def.members[0];
        for bad in [
            MemberDef { t60_low_s: 0.0, ..original },
            MemberDef { t60_low_s: 1000.0, ..original },
            MemberDef { intonation_cents: 21.0, ..original },
            MemberDef { inharmonicity: 0.003, ..original },
            MemberDef { t60_high_s: original.t60_low_s + 1.0, ..original },
            MemberDef { loss_corner_hz: f32::NAN, ..original },
            MemberDef { inharmonicity: -0.01, ..original },
            MemberDef { pluck_offset_m: f32::INFINITY, ..original },
        ] {
            def.members[0] = bad;
            assert_eq!(def.validate(440.0), Err(DefinitionError::Member(0)));
        }
    }

    #[test]
    fn pluck_offset_respects_bridge_and_stop() {
        let mut m = pair().members[0];
        m.pluck_offset_m = -0.15;
        assert_eq!(m.pluck_position_m(0.1, 0.635), 0.03);
        m.pluck_offset_m = 0.15;
        assert_eq!(m.pluck_position_m(0.3, 0.635), 0.30);
        assert_eq!(m.pluck_position_m(0.1, 0.02), 0.9 * 0.02);
    }

    #[test]
    fn angular_radiation_preserves_mid_when_width_changes() {
        let mut mode = BodyMode {
            frequency_hz: 180.0,
            q: 12.0,
            effective_mass_kg: 0.1,
            radiation_monopole: 0.5,
            radiation_dipole: 0.0,
            radiation_axis_deg: 90.0,
        };
        assert_eq!(mode.radiation_weights(-45.0), (0.5, 0.0));
        mode.radiation_dipole = 0.75;
        let (mid, side) = mode.radiation_weights(0.0);
        assert!((mid - 0.5).abs() < 1e-6 && (side + 0.75).abs() < 1e-6);
        assert_eq!(mode.radiation_weights(90.0), (1.25, 0.0));
        for angle in -90..=90 {
            let (m, s) = mode.radiation_weights(angle as f32);
            for w in [0.0, 0.5, 1.0] {
                assert!(((m + w * s + (m - w * s)) * 0.5 - m).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn velocity_exponent_accepts_only_finite_values_in_range() {
        let mut def = pair();
        for exponent in [0.5, 1.0, 1.67, 3.0] {
            def.velocity_exponent = exponent;
            assert_eq!(def.validate(440.0), Ok(()));
        }
        for exponent in [f32::NEG_INFINITY, 0.0, 0.499, 3.001, f32::INFINITY, f32::NAN] {
            def.velocity_exponent = exponent;
            assert_eq!(def.validate(440.0), Err(DefinitionError::VelocityExponent));
        }
    }

    #[test]
    fn velocity_brightness_bounds_are_inclusive_and_finite() {
        let mut def = pair();
        for (hardness, octaves) in [(0.0, 0.0), (0.25, 4.0), (1.0, 5.5)] {
            def.velocity_hardness = hardness;
            def.velocity_contact_octaves = octaves;
            assert_eq!(def.validate(440.0), Ok(()));
        }
        for bad in [f32::NEG_INFINITY, -0.001, 1.001, f32::INFINITY, f32::NAN] {
            def.velocity_hardness = bad;
            assert_eq!(def.validate(440.0), Err(DefinitionError::VelocityHardness));
        }
        def.velocity_hardness = 0.0;
        for bad in [f32::NEG_INFINITY, -0.001, 5.501, f32::INFINITY, f32::NAN] {
            def.velocity_contact_octaves = bad;
            assert_eq!(def.validate(440.0), Err(DefinitionError::VelocityContactOctaves));
        }
    }

    #[test]
    fn rejects_invalid_feed_forward_data() {
        let mut def = pair();
        def.hf_radiation_gain = f32::NAN;
        assert_eq!(def.validate(440.0), Err(DefinitionError::Radiation));
        def.hf_radiation_gain = 1.0;
        def.modes.push(BodyMode {
            frequency_hz: 180.0,
            q: 12.0,
            effective_mass_kg: 0.1,
            radiation_monopole: 0.5,
            radiation_dipole: 0.0,
            radiation_axis_deg: f32::NAN,
        });
        assert_eq!(def.validate(440.0), Err(DefinitionError::BodyMode(0)));
    }

    #[test]
    fn excitation_scaling_bounds_are_inclusive_and_finite() {
        let mut def = pair();
        for z_ref in [0.0, 0.05, 0.55, 10.0] {
            def.excitation_impedance_ref_kg_per_s = z_ref;
            assert_eq!(def.validate(440.0), Ok(()));
        }
        for bad in [f64::NEG_INFINITY, -0.5, 0.01, 0.049, 10.001, f64::INFINITY, f64::NAN] {
            def.excitation_impedance_ref_kg_per_s = bad;
            assert_eq!(def.validate(440.0), Err(DefinitionError::ExcitationImpedance));
        }
        def.excitation_impedance_ref_kg_per_s = 0.0;
        for exp in [0.0, 0.5, 1.0] {
            def.excitation_length_exponent = exp;
            assert_eq!(def.validate(440.0), Ok(()));
        }
        for bad in [f32::NEG_INFINITY, -0.001, 1.001, f32::INFINITY, f32::NAN] {
            def.excitation_length_exponent = bad;
            assert_eq!(def.validate(440.0), Err(DefinitionError::ExcitationLength));
        }
    }
}
