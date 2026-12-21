//! The seven launch definitions, each with a name for messages.

use wingfret_acoustic_def::AcousticDef;
use wingfret_acoustic_models::{UkeScale, UkeTuning, nylon6, steel6, steel12, uke4};

pub fn models() -> Vec<(&'static str, AcousticDef)> {
    vec![
        ("steel6", steel6()),
        ("steel12", steel12()),
        ("nylon6", nylon6()),
        ("uke4-concert-high-g", uke4(UkeScale::Concert, UkeTuning::HighG)),
        ("uke4-concert-low-g", uke4(UkeScale::Concert, UkeTuning::LowG)),
        ("uke4-tenor-high-g", uke4(UkeScale::Tenor, UkeTuning::HighG)),
        ("uke4-tenor-low-g", uke4(UkeScale::Tenor, UkeTuning::LowG)),
    ]
}
