//! Worst-case sizing. Every buffer is allocated once from these numbers.

use crate::MAX_TAPS;
use wingfret_instrument::{MAX_STRINGS, MIN_OPEN_HZ};

/// Fixed capacity for all allocations made in `prepare()`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Capacity {
    /// Highest sample rate supported.
    pub max_sample_rate: f32,
    /// Lowest open-string frequency an instrument file may request.
    pub min_open_hz: f32,
    /// Deepest downward pitch change (whammy dive, detune), semitones (positive number).
    pub max_dive_semitones: f32,
    pub max_strings: usize,
    pub max_taps: usize,
    pub max_block: usize,
}

/// Extra delay-line samples beyond the longest loop: interpolation support and filter margin.
const DELAY_MARGIN: usize = 16;

impl Capacity {
    /// The capacity every Wingfret instance uses.
    pub fn standard(max_block: usize) -> Self {
        Self {
            max_sample_rate: 192_000.0,
            min_open_hz: MIN_OPEN_HZ,
            max_dive_semitones: 24.0,
            max_strings: MAX_STRINGS,
            max_taps: MAX_TAPS,
            max_block,
        }
    }

    /// Standard capacity, raised to cover `sample_rate` if it is above the usual maximum.
    pub fn for_rate(max_block: usize, sample_rate: f32) -> Self {
        let mut c = Self::standard(max_block);
        c.max_sample_rate = c.max_sample_rate.max(sample_rate);
        c
    }

    /// Lowest frequency any string loop may ever reach.
    pub fn lowest_hz(&self) -> f32 {
        self.min_open_hz * (-self.max_dive_semitones / 12.0).exp2()
    }

    /// Longest loop delay in samples at the highest sample rate.
    pub fn longest_loop_samples(&self) -> f32 {
        self.max_sample_rate / self.lowest_hz()
    }

    /// Delay-line length (power of two) that holds the longest loop plus margin.
    pub fn delay_len(&self) -> usize {
        (self.longest_loop_samples().ceil() as usize + DELAY_MARGIN).next_power_of_two()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowest_tuning_with_deepest_dive_fits_at_highest_rate() {
        let c = Capacity::standard(512);
        // Low B of a 5-string bass (30.87 Hz) dived two octaves at 192 kHz.
        let low_b = 30.87_f32 * 0.25;
        let needed = 192_000.0 / low_b;
        assert!(needed + DELAY_MARGIN as f32 <= c.delay_len() as f32);
        // Anything a validated file can ask for also fits.
        assert!(c.longest_loop_samples() + DELAY_MARGIN as f32 <= c.delay_len() as f32);
        assert_eq!(c.delay_len(), 32768);
    }
}
