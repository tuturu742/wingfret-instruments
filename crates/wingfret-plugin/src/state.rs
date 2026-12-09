//! Plugin state saved with the project, next to the parameters.
//!
//! Versioned: every change to this struct bumps [`STATE_VERSION`] and adds a step to
//! [`SavedState::migrate`], so projects saved by any earlier version still load. The instrument
//! file is embedded, so a project keeps the instrument it was made with even when the shipped
//! instrument files change.

use serde::{Deserialize, Serialize};
use wingfret_instrument::InstrumentDef;

/// Current state version. 0 = projects saved before the state existed (M1, M2).
pub const STATE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SavedState {
    #[serde(default)]
    pub version: u32,
    /// Name of the instrument (as in its file).
    #[serde(default)]
    pub instrument: String,
    /// The instrument file the project was made with (TOML).
    #[serde(default)]
    pub instrument_toml: String,
}

impl SavedState {
    /// State for a new instance playing `toml`.
    pub fn new(toml: &str) -> Self {
        let name = wingfret_instrument::parse(toml).map(|l| l.def.name).unwrap_or_default();
        Self { version: STATE_VERSION, instrument: name, instrument_toml: toml.to_string() }
    }

    /// Bring a loaded state up to the current version. `default_toml` is the instrument that
    /// older versions always played.
    pub fn migrate(mut self, default_toml: &str) -> Self {
        if self.version == 0 {
            // Before version 1 the plugin had one built-in instrument and saved nothing here.
            self = Self::new(default_toml);
        }
        self.version = STATE_VERSION;
        self
    }

    /// The instrument to play: the embedded copy if it loads, else `default_toml`. Newer states
    /// (from a later plugin version) are read as far as they can be.
    pub fn instrument_def(&self, default_toml: &str) -> InstrumentDef {
        wingfret_instrument::parse(&self.instrument_toml)
            .or_else(|_| wingfret_instrument::parse(default_toml))
            .expect("built-in instrument is valid")
            .def
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WREN: &str = include_str!("../../../instruments/wren.toml");

    #[test]
    fn state_from_before_versioning_loads_as_wren() {
        // M1/M2 projects have no state field: the framework leaves the default in place.
        let old: SavedState = serde_json::from_str("{}").unwrap();
        let s = old.migrate(WREN);
        assert_eq!(s.version, STATE_VERSION);
        assert_eq!(s.instrument, "Wren");
        assert_eq!(s.instrument_def(WREN).strings.len(), 6);
    }

    #[test]
    fn version_1_round_trips_and_keeps_its_instrument() {
        let mut edited = WREN.replace("t60_low_s = 5.0", "t60_low_s = 4.0");
        edited = edited.replace("name = \"Wren\"", "name = \"Wren (old)\"");
        let s = SavedState::new(&edited);
        let json = serde_json::to_string(&s).unwrap();
        let back: SavedState = serde_json::from_str(&json).unwrap();
        let back = back.migrate(WREN);
        assert_eq!(back, s);
        let def = back.instrument_def(WREN);
        assert_eq!(def.name, "Wren (old)");
        assert_eq!(def.strings[0].t60_low_s, 4.0);
    }

    #[test]
    fn broken_embedded_instrument_falls_back() {
        let s =
            SavedState { version: 1, instrument: "x".into(), instrument_toml: "not toml [".into() };
        assert_eq!(s.instrument_def(WREN).name, "Wren");
    }

    #[test]
    fn unknown_fields_from_newer_versions_are_ignored() {
        let json = r#"{"version": 7, "instrument": "Wren", "instrument_toml": "", "future": 1}"#;
        let s: SavedState = serde_json::from_str(json).unwrap();
        assert_eq!(s.instrument_def(WREN).name, "Wren");
    }
}
