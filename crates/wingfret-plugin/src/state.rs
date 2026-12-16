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
        self.load_instrument(default_toml).def
    }

    pub(crate) fn load_instrument(&self, default_toml: &str) -> wingfret_instrument::Loaded {
        wingfret_instrument::parse(&self.instrument_toml).unwrap_or_else(|error| {
            let mut loaded =
                wingfret_instrument::parse(default_toml).expect("built-in instrument is valid");
            loaded.warnings.push(format!(
                "Using the built-in instrument because the saved file could not be read. {error}"
            ));
            loaded
        })
    }
}

/// A field saved with the project that counts how often the host sets it (a project or preset
/// loaded, undo, A/B), so the audio thread can notice with one atomic load. The plugin's own
/// writes (`write`) are not counted. Saved exactly like `Arc<RwLock<T>>`.
pub struct Watched<T>(std::sync::Arc<WatchedInner<T>>);

pub struct WatchedInner<T> {
    value: std::sync::RwLock<T>,
    sets: std::sync::atomic::AtomicU32,
}

impl<T> Watched<T> {
    pub fn new(value: T) -> Self {
        Self(std::sync::Arc::new(WatchedInner {
            value: std::sync::RwLock::new(value),
            sets: std::sync::atomic::AtomicU32::new(0),
        }))
    }

    pub fn read(&self) -> std::sync::LockResult<std::sync::RwLockReadGuard<'_, T>> {
        self.0.value.read()
    }

    pub fn write(&self) -> std::sync::LockResult<std::sync::RwLockWriteGuard<'_, T>> {
        self.0.value.write()
    }

    /// How many times the host has set the value. Real-time safe.
    pub fn sets(&self) -> u32 {
        self.0.sets.load(std::sync::atomic::Ordering::Acquire)
    }
}

impl<T> Clone for Watched<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<'a, T> nice_plug::params::persist::PersistentField<'a, T> for Watched<T>
where
    T: Serialize + Deserialize<'a> + Send + Sync,
{
    fn set(&self, new_value: T) {
        if let Ok(mut v) = self.0.value.write() {
            *v = new_value;
        }
        self.0.sets.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    fn map<F, R>(&self, f: F) -> R
    where
        F: Fn(&T) -> R,
    {
        match self.0.value.read() {
            Ok(v) => f(&v),
            Err(poisoned) => f(&poisoned.into_inner()),
        }
    }
}

/// The instrument to play for selector `index` (`toml` is its built-in file, `name` its name):
/// the copy saved with the project when it is the same instrument, so a project keeps the
/// instrument it was made with; otherwise the built-in one. Also returns the state to save.
pub fn resolve(
    loaded: SavedState,
    toml: &str,
    name: &str,
    first_toml: &str,
) -> (SavedState, InstrumentDef) {
    let mut state = loaded.migrate(first_toml);
    if state.instrument != name {
        state = SavedState::new(toml);
    }
    let def = state.instrument_def(toml);
    (state, def)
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
        let mut edited = WREN.replace("t60_low_s = 15.6", "t60_low_s = 4.0");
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

    const TAWNY: &str = include_str!("../../../instruments/tawny.toml");

    #[test]
    fn host_sets_are_counted_and_own_writes_are_not() {
        use nice_plug::params::persist::PersistentField;
        let w = Watched::new(String::from("a.wav"));
        let seen = w.clone();
        assert_eq!(seen.sets(), 0);
        *w.write().unwrap() = "b.wav".into();
        assert_eq!(seen.sets(), 0, "the plugin's own write is not a host load");
        w.set("c.wav".into());
        assert_eq!(seen.sets(), 1);
        assert_eq!(*seen.read().unwrap(), "c.wav");
    }

    #[test]
    fn watched_saves_like_a_plain_lock() {
        use nice_plug::params::persist::PersistentField;
        let s = SavedState::new(WREN);
        let plain = std::sync::RwLock::new(s.clone());
        let watched = Watched::new(s);
        let a = plain.map(|v| serde_json::to_string(v).unwrap());
        let b = watched.map(|v| serde_json::to_string(v).unwrap());
        assert_eq!(a, b);
    }

    #[test]
    fn a_project_keeps_its_instrument_until_the_selector_changes() {
        // Saved with an older Tawny; the selector still says Tawny: the saved copy plays.
        let (head, rest) = TAWNY.split_once("t60_low_s = ").unwrap();
        let (_, tail) = rest.split_once('\n').unwrap();
        let old = format!("{head}t60_low_s = 8.0\n{tail}");
        assert_ne!(old, TAWNY);
        let saved = SavedState::new(&old);
        let (state, def) = resolve(saved.clone(), TAWNY, "Tawny", WREN);
        assert_eq!(state, saved);
        assert_eq!(def.strings[0].t60_low_s, 8.0);
        // The selector moved to the Wren: the built-in Wren, and the state follows.
        let (state, def) = resolve(saved, WREN, "Wren", WREN);
        assert_eq!(def.name, "Wren");
        assert_eq!(state, SavedState::new(WREN));
    }
}
