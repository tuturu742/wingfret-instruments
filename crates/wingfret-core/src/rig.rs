//! The built-in rig: amp then cabinet, after the DI output. Both are bypassed by default
//! (architecture section 8.9). Mono in, stereo out (a stereo user IR gives a stereo result).

use crate::amp::{Amp, AmpSettings};
use crate::cab::{CAB_MODELS, Cab, CabModel};
use crate::output::limit;

/// Which cabinet response runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CabChoice {
    Builtin(CabModel),
    /// The user IR (falls back to passing the amp through while none is loaded).
    User,
}

impl Default for CabChoice {
    fn default() -> Self {
        Self::Builtin(CabModel::default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigSettings {
    pub amp_on: bool,
    pub amp: AmpSettings,
    pub cab_on: bool,
    pub cab: CabChoice,
    /// Cabinet wet share (1 = only the cabinet).
    pub cab_mix: f32,
}

impl Default for RigSettings {
    fn default() -> Self {
        Self {
            amp_on: false,
            amp: AmpSettings::default(),
            cab_on: false,
            cab: CabChoice::default(),
            cab_mix: 1.0,
        }
    }
}

impl RigSettings {
    pub fn is_bypassed(&self) -> bool {
        !self.amp_on && !self.cab_on
    }
}

pub struct Rig {
    amp: Amp,
    builtin: [Cab; 4],
    user: Option<Box<Cab>>,
    set: RigSettings,
    amp_in_use: bool,
    cab_in_use: Option<CabChoice>,
}

impl Rig {
    /// Allocates the built-in cabinets for `fs`.
    pub fn new(fs: f32) -> Self {
        Self {
            amp: Amp::new(fs),
            builtin: CAB_MODELS.map(|m| Cab::builtin(m, fs)),
            user: None,
            set: RigSettings::default(),
            amp_in_use: false,
            cab_in_use: None,
        }
    }

    pub fn configure(&mut self, set: &RigSettings) {
        self.amp.configure(&set.amp);
        self.set = *set;
    }

    /// Installs a user cabinet (prepared for this rig's rate) and returns the previous one, so
    /// the caller can drop it off the audio thread.
    pub fn set_user_cab(&mut self, cab: Option<Box<Cab>>) -> Option<Box<Cab>> {
        if self.set.cab == CabChoice::User {
            self.cab_in_use = None;
        }
        std::mem::replace(&mut self.user, cab)
    }

    pub fn has_user_cab(&self) -> bool {
        self.user.is_some()
    }

    pub fn reset(&mut self) {
        self.amp.reset();
        for c in self.builtin.iter_mut() {
            c.reset();
        }
        if let Some(u) = self.user.as_mut() {
            u.reset();
        }
    }

    /// `left` holds the mono input; writes the stereo result into `left` and `right`.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        if self.set.is_bypassed() {
            self.amp_in_use = false;
            self.cab_in_use = None;
            right[..n].copy_from_slice(&left[..n]);
            return;
        }
        if self.set.amp_on && !self.amp_in_use {
            self.amp.reset();
        }
        self.amp_in_use = self.set.amp_on;
        let choice = self.set.cab_on.then_some(self.set.cab);
        if choice != self.cab_in_use {
            // A cabinet switched in starts from silence, not from stale history.
            match choice {
                Some(CabChoice::Builtin(m)) => self.builtin[model_index(m)].reset(),
                Some(CabChoice::User) => {
                    if let Some(u) = self.user.as_mut() {
                        u.reset();
                    }
                }
                None => {}
            }
            self.cab_in_use = choice;
        }
        let mix = self.set.cab_mix.clamp(0.0, 1.0);
        for i in 0..n {
            let x = left[i];
            let a = if self.set.amp_on { self.amp.process(x) } else { x };
            let cab = match choice {
                Some(CabChoice::Builtin(m)) => Some(&mut self.builtin[model_index(m)]),
                Some(CabChoice::User) => self.user.as_deref_mut(),
                None => None,
            };
            let (l, r) = match cab {
                Some(c) => {
                    let (l, r) = c.process(a);
                    (a + mix * (l - a), a + mix * (r - a))
                }
                None => (a, a),
            };
            if !l.is_finite() || !r.is_finite() {
                self.reset();
                left[i] = 0.0;
                right[i] = 0.0;
            } else {
                left[i] = limit(l);
                right[i] = limit(r);
            }
        }
    }
}

fn model_index(m: CabModel) -> usize {
    CAB_MODELS.iter().position(|&c| c == m).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::amp::Voicing;

    #[test]
    fn bypassed_rig_passes_the_di_unchanged() {
        let mut rig = Rig::new(48_000.0);
        let x: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.01).sin() * 0.3).collect();
        let mut l = x.clone();
        let mut r = vec![0.0; 1000];
        rig.process(&mut l, &mut r);
        assert_eq!(l, x);
        assert_eq!(r, x);
    }

    #[test]
    fn full_rig_is_bounded_and_mono_cab_is_centred() {
        let mut rig = Rig::new(48_000.0);
        rig.configure(&RigSettings {
            amp_on: true,
            amp: AmpSettings {
                voicing: Voicing::HighGain,
                gain: 1.0,
                level_db: 20.0,
                ..Default::default()
            },
            cab_on: true,
            ..Default::default()
        });
        let mut l: Vec<f32> = (0..20_000).map(|i| (i as f32 * 0.05).sin()).collect();
        let mut r = vec![0.0; l.len()];
        rig.process(&mut l, &mut r);
        assert!(l.iter().all(|v| v.abs() <= 1.0));
        assert_eq!(l, r);
    }

    #[test]
    fn bypass_and_nan_reset_rig_state() {
        let mut rig = Rig::new(48_000.0);
        rig.configure(&RigSettings { amp_on: true, cab_on: true, ..Default::default() });
        let mut l = vec![0.5; 256];
        let mut r = vec![0.0; 256];
        rig.process(&mut l, &mut r);
        // Bypass then re-enable: stale cab tail must be cleared.
        rig.configure(&RigSettings::default());
        let mut l = vec![0.0; 64];
        let mut r = vec![0.0; 64];
        rig.process(&mut l, &mut r);
        rig.configure(&RigSettings { amp_on: true, cab_on: true, ..Default::default() });
        let mut l = vec![0.0; 64];
        let mut r = vec![0.0; 64];
        rig.process(&mut l, &mut r);
        assert!(l.iter().all(|&v| v.abs() < 1e-6), "stale tail after bypass");
        // Inject NaN: rig resets and recovers to finite output on the next block.
        let mut l = vec![f32::NAN; 16];
        let mut r = vec![0.0; 16];
        rig.process(&mut l, &mut r);
        assert!(l.iter().all(|v| v.is_finite()));
        let mut l = vec![0.1; 64];
        let mut r = vec![0.0; 64];
        rig.process(&mut l, &mut r);
        assert!(l.iter().all(|v| v.is_finite()) && l.iter().any(|&v| v.abs() > 1e-4));
    }

    #[test]
    fn user_cab_is_used_when_chosen() {
        let mut rig = Rig::new(48_000.0);
        rig.configure(&RigSettings { cab_on: true, cab: CabChoice::User, ..Default::default() });
        // Without a user IR the signal passes.
        let mut l = vec![0.5, 0.0, 0.0];
        let mut r = vec![0.0; 3];
        rig.process(&mut l, &mut r);
        assert_eq!(l, vec![0.5, 0.0, 0.0]);
        // A stereo IR: left delayed by one sample, right inverted.
        let old =
            rig.set_user_cab(Some(Box::new(Cab::new(&[vec![0.0, 1.0], vec![-1.0]], 48_000.0))));
        assert!(old.is_none());
        let mut l = vec![0.5, 0.0, 0.0];
        let mut r = vec![0.0; 3];
        rig.process(&mut l, &mut r);
        assert_eq!(l, vec![0.0, 0.5, 0.0]);
        assert_eq!(r, vec![-0.5, 0.0, 0.0]);
    }
}
