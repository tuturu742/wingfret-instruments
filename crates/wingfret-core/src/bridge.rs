//! The bridge junction where every string meets the body.
//!
//! Each sample, all strings' incoming waves meet here and the junction returns the outgoing waves.
//! Written as a scattering junction solved in closed form so it stays passive. M0 uses a rigid
//! bridge (zero bridge motion); the admittance model replaces it in place later.

use wingfret_instrument::MAX_STRINGS;

#[derive(Debug, Clone, Copy, Default)]
pub enum Model {
    #[default]
    Rigid,
}

/// Bridge junction state.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bridge {
    pub model: Model,
    /// Previous `outgoing - incoming` per string, for the force derivative.
    prev_diff: [f32; MAX_STRINGS],
}

impl Bridge {
    /// `incoming[s]` is the physical displacement wave arriving at the bridge on string `s`.
    /// Writes the reflected waves into `outgoing` and returns the total transverse force on the
    /// bridge (arbitrary units). For displacement waves the string slope at the bridge is
    /// proportional to the time derivative of `outgoing - incoming`.
    #[inline]
    pub fn scatter(
        &mut self,
        n: usize,
        incoming: &[f32; MAX_STRINGS],
        outgoing: &mut [f32; MAX_STRINGS],
    ) -> f32 {
        match self.model {
            Model::Rigid => {
                // Bridge displacement y_b = 0: outgoing = 2 y_b - incoming.
                for s in 0..n {
                    outgoing[s] = -incoming[s];
                }
            }
        }
        let mut force = 0.0;
        for s in 0..n {
            let diff = outgoing[s] - incoming[s];
            force += diff - self.prev_diff[s];
            self.prev_diff[s] = diff;
        }
        force
    }

    pub fn reset(&mut self) {
        self.prev_diff = [0.0; MAX_STRINGS];
    }
}
