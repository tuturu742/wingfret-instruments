//! The single place where stop position and tuning become frequency and length.
//!
//! Equal temperament only. Microtuning could be added later by replacing these functions.

/// Frequency of a (possibly fractional) MIDI note for reference pitch `a4_hz`.
#[inline]
pub fn midi_to_hz(note: f32, a4_hz: f32) -> f32 {
    a4_hz * ((note - 69.0) / 12.0).exp2()
}

/// Vibrating length (bridge to stop) for a continuous fret position, measured from the nut.
/// `frets` already includes the capo.
#[inline]
pub fn stop_length_m(scale_m: f32, frets: f32) -> f32 {
    scale_m * (-frets / 12.0).exp2()
}

/// Distance of fret `n` from the bridge.
#[inline]
pub fn fret_position_m(scale_m: f32, n: f32) -> f32 {
    stop_length_m(scale_m, n)
}
