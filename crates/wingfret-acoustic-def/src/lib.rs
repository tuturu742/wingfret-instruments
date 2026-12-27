//! Interfaces for the acoustic bank, renderer and course allocator.
//! Public fields are for fixture construction. Check the definition before preparing the bank.

mod buses;
mod performance;
pub use performance::*;
mod validation;
pub use validation::DefinitionError;

pub const MAX_BODY_MODES: usize = 6;
pub const MAX_MEMBERS: usize = 12;
pub const MAX_COURSES: usize = 6;
/// Highest absolute stop supported by the acoustic bank.
pub const MAX_ACOUSTIC_FRET: u8 = 36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CourseIndex(pub u8);

#[derive(Clone, Copy, Debug)]
pub struct CourseDef {
    /// Member indices in physical downstroke order, unused slots ignored.
    pub members: [u8; 2],
    pub count: u8,
    /// Index within members, independent of physical order.
    pub primary_member: u8,
    /// Absolute fret where the member's open pitch and scale length are defined.
    /// Playable stops are max(first_fret, capo)..=last_fret. F01 starts at zero.
    pub first_fret: u8,
    pub last_fret: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct MemberDef {
    pub open_midi: u8,
    pub scale_length_m: f64,
    pub linear_density_kg_per_m: f64,
    pub diameter_m: f64,
    pub wound: bool,
    pub detune_cents: f64,
    /// Intrinsic decay before body coupling. High-band decay cannot exceed low-band decay.
    pub t60_low_s: f32,
    pub t60_high_s: f32,
    pub loss_corner_hz: f32,
    /// Stiffness coefficient B for the open string.
    pub inharmonicity: f32,
    /// Fretted-note compensation error. Excluded from open pitch and tension.
    pub intonation_cents: f32,
    /// Signed offset from the requested pluck point. Positive points toward the nut.
    pub pluck_offset_m: f32,
}
impl MemberDef {
    /// Apply the offset once at excitation. The stop takes priority on short strings.
    /// Requires a validated member, finite position and positive vibrating length.
    pub fn pluck_position_m(&self, requested_m: f32, vibrating_length_m: f32) -> f32 {
        (requested_m + self.pluck_offset_m).clamp(0.03, 0.30).min(0.9 * vibrating_length_m)
    }

    fn open_wave_speed_mps(&self, reference_hz: f64) -> f64 {
        let pitch_hz = reference_hz
            * 2_f64.powf((f64::from(self.open_midi) - 69.0 + self.detune_cents / 100.0) / 12.0);
        2.0 * self.scale_length_m * pitch_hz
    }

    pub fn open_tension_n(&self, reference_hz: f64) -> f64 {
        self.linear_density_kg_per_m * self.open_wave_speed_mps(reference_hz).powi(2)
    }

    pub fn wave_impedance_kg_per_s(&self, reference_hz: f64) -> f64 {
        self.linear_density_kg_per_m * self.open_wave_speed_mps(reference_hz)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BodyMode {
    pub frequency_hz: f64,
    pub q: f64,
    pub effective_mass_kg: f64,
    pub radiation_monopole: f32,
    pub radiation_dipole: f32,
    pub radiation_axis_deg: f32,
}

impl BodyMode {
    /// Coincident mid and side weights. Apply width only to side during decoding.
    /// This readout has no effect on the passive bridge.
    pub fn radiation_weights(&self, mic_angle_deg: f32) -> (f32, f32) {
        let (sin, cos) = (mic_angle_deg - self.radiation_axis_deg).to_radians().sin_cos();
        (self.radiation_monopole + self.radiation_dipole * cos, self.radiation_dipole * sin)
    }
}

/// Provisional construction data. Validate bounds before preparing any DSP.
#[derive(Clone, Debug)]
pub struct AcousticDef {
    /// Prepared state only. Changing timing requires rebuilding the transducers.
    pub tight_timing: bool,
    /// Performance maps normalized note velocity v to strike strength v^exponent.
    /// Use 1.0 for a linear response. Valid range is 0.5 through 3.0 inclusive.
    pub velocity_exponent: f32,
    /// Pick stiffness increase per unit of raw velocity, anchored at 0.60.
    /// Valid range 0..=1. Zero preserves the hardness control.
    pub velocity_hardness: f32,
    /// Contact duration halvings per unit of raw velocity, anchored at 1 ms
    /// at velocity 0.60. Valid range 0..=5.5. Zero keeps duration fixed.
    pub velocity_contact_octaves: f32,
    /// Reference open wave impedance (kg/s) for `sqrt(Z_ref / Z_open)` excitation
    /// velocity scaling across strings. Valid values are 0.0 (disabled, constant
    /// peak velocity across strings) or 0.05..=10.0 inclusive.
    pub excitation_impedance_ref_kg_per_s: f64,
    /// Exponent for `(vibrating_length_m / scale_length_m).powf(exp)` excitation
    /// velocity scaling on stopped strings. Valid range 0..=1. Zero disables
    /// length scaling.
    pub excitation_length_exponent: f32,
    pub piezo_trim_db: f32,
    /// Feed-forward force radiation only. Zero gain bypasses this path.
    pub hf_radiation_gain: f32,
    pub hf_radiation_corner_hz: f32,
    pub courses: Vec<CourseDef>,
    pub members: Vec<MemberDef>,
    pub modes: Vec<BodyMode>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct BridgePortOutput {
    pub saddle_force_n: f32,
    pub active_modes: u8,
    /// Same order as AcousticDef::modes. Unused slots are zero.
    pub mode_velocities_mps: [f32; MAX_BODY_MODES],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcousticTermination {
    Open,
    HardFret,
    Finger,
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Glide {
    pub samples: u32,
    pub stepped: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AcousticExcitationKind {
    Pick { stiffness: f32 },
    Finger,
    Nail,
    Thumb,
    StringTap,
    Hammer,
    Dead,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AcousticExcitation {
    pub position_m: f32,
    /// Normalized physical drive after velocity mapping. The bank applies it linearly.
    pub strength: f32,
    pub kind: AcousticExcitationKind,
    /// Contact duration in milliseconds. See [Self::bounded_contact_ms].
    pub contact_ms: f32,
    pub upstroke: bool,
}

impl AcousticExcitation {
    /// Duration at the anchor velocity and fallback for nonfinite input.
    pub const DEFAULT_CONTACT_MS: f32 = 1.0;

    /// Shared by the performance engine and the bank, which also accepts direct strikes.
    #[inline]
    pub fn bounded_contact_ms(contact_ms: f32) -> f32 {
        if contact_ms.is_finite() { contact_ms.clamp(0.1, 10.0) } else { Self::DEFAULT_CONTACT_MS }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyKnock {
    pub seed: u32,
    pub strength: f32,
    pub brightness: f32,
}

/// Mutations apply in call order starting at the next rendered sample.
/// Retake before changing the stop so the tail retains its old length. Then
/// set wave speed, damping, palm mute and harmonic touch before excitation.
/// Apply body knocks after member commands. The bank converts contact, fade
/// and hold times from milliseconds at its prepared rate. Glides use samples.
pub trait AcousticVoiceBank: Sized + Send {
    type Error: core::fmt::Debug;
    fn prepare(def: &AcousticDef, rate_hz: f32, max_block: usize) -> Result<Self, Self::Error>;
    fn set_reference_hz(&mut self, a4_hz: f32);
    /// Absolute fret from nut. The allocator already applied the capo.
    /// For a short course, subtract first_fret once when computing the
    /// displacement from open. Banks lacking this support must reject it at prepare.
    fn set_stop(&mut self, member: u8, stop_frets: f32, term: AcousticTermination, glide: Glide);
    /// Finite, nonnegative RMS transverse velocity in m/s. Exactly zero when silent.
    /// Smooth squared velocity per sample with a 5 ms exponential time constant.
    /// Return exactly zero below 1e-6 m/s RMS. A scheduled partner can still
    /// sound on a course whose members currently all report zero.
    fn member_level(&self, member: u8) -> f32;
    fn vibrating_length_m(&self, member: u8) -> f32;
    /// Relative to the member's nominal wave speed. An octave up is 2.0.
    fn set_wave_speed_ratio(&mut self, member: u8, ratio: f32, glide: Glide);
    fn excite(&mut self, member: u8, e: &AcousticExcitation);
    fn retake(&mut self, member: u8, fade_ms: f32);
    fn set_damping(&mut self, member: u8, amount: f32);
    fn set_palm_mute(&mut self, member: u8, amount: f32, position_m: f32);
    fn touch_harmonic(&mut self, member: u8, node_frac: f32, amount: f32, hold_ms: f32);
    fn body_knock(&mut self, knock: &BodyKnock);
    /// Overwrite every frame. The caller supplies 1..=max_block frames.
    fn render_port(&mut self, out: &mut [BridgePortOutput]);
    fn is_silent(&self) -> bool;
    fn reset(&mut self);
}
pub enum Main<'a> {
    Mono(&'a mut [f32]),
    Stereo(&'a mut [f32], &'a mut [f32]),
}
pub struct OutputBuses<'a> {
    pub main: Main<'a>,
    pub mic: Option<(&'a mut [f32], &'a mut [f32])>,
    pub piezo: Option<&'a mut [f32]>,
}
/// Offset equal to the block length carries into the next block at sample zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timed<E> {
    pub offset_samples: u32,
    pub event: E,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MicControls {
    pub mic_distance_m: f32,
    pub mic_angle_deg: f32,
    pub width: f32,
    pub piezo_mix: f32,
    pub gain_db: f32,
}
pub trait Transducers: Sized + Send {
    type Error: core::fmt::Debug;
    fn prepare(def: &AcousticDef, rate_hz: f32, max_block: usize) -> Result<Self, Self::Error>;
    /// Advance all stem histories even with mono Main or disconnected outputs.
    /// Reconnecting a stem after a discarded block must preserve its delay and filter state.
    fn process(&mut self, port: &[BridgePortOutput], controls: &MicControls, out: OutputBuses<'_>);
    fn knock_noise(&mut self, knock: &BodyKnock);
    /// Use a 1e-6 full-scale amplitude floor (−120 dBFS) across all outputs.
    /// Account for queued delay tails, crossfades, knock bursts and filter state
    /// even when the current output samples are zero.
    fn is_silent(&self) -> bool;
    fn reset(&mut self);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contact_duration_preserves_valid_values_and_recovers_from_nonfinite_input() {
        for (input, expected) in [(-1.0, 0.1), (0.1, 0.1), (2.5, 2.5), (10.0, 10.0), (12.0, 10.0)] {
            assert_eq!(AcousticExcitation::bounded_contact_ms(input), expected);
        }
        for input in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(AcousticExcitation::bounded_contact_ms(input), 1.0);
        }
    }

    #[test]
    fn nominal_pitch_drives_tension() {
        let mut m = MemberDef {
            open_midi: 69,
            scale_length_m: 0.5,
            linear_density_kg_per_m: 0.0005,
            diameter_m: 0.0003,
            wound: false,
            detune_cents: 0.0,
            t60_low_s: 4.0,
            t60_high_s: 1.0,
            loss_corner_hz: 1500.0,
            inharmonicity: 0.0,
            intonation_cents: 0.0,
            pluck_offset_m: 0.0,
        };
        assert!((m.open_tension_n(440.0) - 96.8).abs() < 1e-10);
        assert!((m.wave_impedance_kg_per_s(440.0) - 0.22).abs() < 1e-12);
        m.intonation_cents = 12.0;
        m.open_midi -= 12;
        assert!((m.wave_impedance_kg_per_s(440.0) - 0.11).abs() < 1e-12);
        assert!((m.open_tension_n(440.0) - 24.2).abs() < 1e-10);
    }
}
