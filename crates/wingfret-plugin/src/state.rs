//! Plugin state saved with the project, next to the parameters.
//!
//! Versioned: every change to this struct bumps [`STATE_VERSION`] and adds a step to
//! [`SavedState::migrate`], so projects saved by any earlier version still load. The instrument
//! file is embedded, so a project keeps the instrument it was made with even when the shipped
//! instrument files change.
//!
//! The tuning is kept apart from the instrument: the name of a preset and, on top of it, whole
//! semitones for each string. The instrument is stored exactly as it was loaded, and the one to
//! play is built from it under the tuning whenever it is needed, never stored in its place. So
//! a tuning applied twice is applied once, and a project recalled twice plays the same.

use serde::{Deserialize, Serialize};
use wingfret_instrument::InstrumentDef;
use wingfret_instrument::tuning;

/// Current state version. 0 = projects saved before the state existed (M1, M2); 1 = before
/// tuning presets, when every instrument played in its own tuning.
pub const STATE_VERSION: u32 = 2;

/// The tuning of an instrument that plays in its own tuning.
pub const STANDARD: &str = "Standard";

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
    /// The tuning preset by name, one of those [`wingfret_instrument::tuning::presets`] has for
    /// the instrument's string count, [`STANDARD`] for the instrument's own tuning.
    #[serde(default = "standard")]
    pub tuning: String,
    /// Whole semitones added to each string on top of the preset, in the file's string order.
    #[serde(default)]
    pub string_offsets: Vec<i8>,
}

fn standard() -> String {
    STANDARD.to_string()
}

/// What a saved state comes to once migrated and tuned: the instrument the engine plays, and
/// the warnings a reader should see beside it.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub def: InstrumentDef,
    pub warnings: Vec<String>,
}

impl SavedState {
    /// State for a new instance playing `toml`, in its own tuning.
    pub fn new(toml: &str) -> Self {
        let name = wingfret_instrument::parse(toml).map(|l| l.def.name).unwrap_or_default();
        Self {
            version: STATE_VERSION,
            instrument: name,
            instrument_toml: toml.to_string(),
            tuning: standard(),
            string_offsets: Vec::new(),
        }
    }

    /// Bring a loaded state up to the current version. `default_toml` is the instrument that
    /// older versions always played.
    pub fn migrate(mut self, default_toml: &str) -> Self {
        if self.version == 0 {
            // Before version 1 the plugin had one built-in instrument and saved nothing here.
            self = Self::new(default_toml);
        } else if self.version < 2 {
            // Before version 2 every instrument played in its own tuning.
            self.tuning = standard();
            self.string_offsets.clear();
        }
        if self.tuning.is_empty() {
            self.tuning = standard();
        }
        self.version = STATE_VERSION;
        self
    }

    /// The instrument as it was loaded: the embedded copy if it loads, else `default_toml`.
    /// Newer states (from a later plugin version) are read as far as they can be.
    pub fn stored_instrument(&self, default_toml: &str) -> InstrumentDef {
        self.load_instrument(default_toml).def
    }

    /// The instrument to play: the stored one under the tuning, as
    /// [`wingfret_instrument::tuning::retune`] makes it. When the tuning cannot be put on the
    /// instrument, a preset its string count does not have, a name it does not know, or an
    /// offset that takes a string beyond what an instrument may be tuned to, the stored
    /// instrument itself: nothing a project saves may keep it from sounding. [`resolved`] says
    /// why, with the warnings.
    pub fn instrument_def(&self, default_toml: &str) -> InstrumentDef {
        self.resolved(default_toml).def
    }

    /// The instrument to play and everything worth telling the user about how it came to be:
    /// the file's own warnings, the tuning's, a line when the per-string semitones do not
    /// number the instrument's strings and were not applied, and a line when the tuning could
    /// not be put on and the instrument plays in its own tuning. Read-only: nothing here
    /// changes the state. The engine and the editor both take the instrument from here, so
    /// the fretboard shown is the one played.
    pub fn resolved(&self, default_toml: &str) -> Resolved {
        let (def, warnings, _) = Self::under_tuning(
            self.load_instrument(default_toml),
            &self.tuning,
            &self.string_offsets,
        );
        Resolved { def, warnings }
    }

    /// What the tuning selector shows: the preset's name, or that name with "+ per string" after
    /// it once a per-string semitone differs from zero, so the preset "Return to preset" goes
    /// back to stays in view.
    pub fn tuning_shown(&self) -> String {
        if self.string_offsets.iter().any(|&semitone| semitone != 0) {
            format!("{} + per string", self.tuning)
        } else {
            self.tuning.clone()
        }
    }

    /// The per-string semitones as the controls show them: one for each of the instrument's
    /// strings, zero where none is stored or where the stored ones do not number the strings,
    /// in which case they are not applied.
    pub fn offsets_shown(&self, default_toml: &str) -> Vec<i8> {
        let strings = self.load_instrument(default_toml).def.strings.len();
        if self.string_offsets.len() == strings {
            self.string_offsets.clone()
        } else {
            vec![0; strings]
        }
    }

    /// This state under preset `name`, the per-string semitones kept as they are: the two
    /// together must be playable, or [`Cause`] says why they are not, and then neither changes.
    pub fn with_preset(&self, default_toml: &str, name: &str) -> Result<SavedState, Cause> {
        let next = SavedState { tuning: name.to_string(), ..self.clone() };
        next.tuned_or_refused(default_toml)
    }

    /// This state with string `string` (in the file's order) moved `semitones` on top of the
    /// preset, the other strings as they are. The semitones are stored for every string or for
    /// none: all zero, they are not stored.
    pub fn with_string_offset(
        &self,
        default_toml: &str,
        string: usize,
        semitones: i8,
    ) -> Result<SavedState, Cause> {
        let mut offsets = self.offsets_shown(default_toml);
        if string >= offsets.len() {
            return Err(Cause::NoString { string });
        }
        offsets[string] = semitones;
        if offsets.iter().all(|&semitone| semitone == 0) {
            offsets.clear();
        }
        let next = SavedState { string_offsets: offsets, ..self.clone() };
        next.tuned_or_refused(default_toml)
    }

    /// This state with its per-string semitones cleared and the preset as it was.
    pub fn with_preset_alone(&self, default_toml: &str) -> Result<SavedState, Cause> {
        let next = SavedState { string_offsets: Vec::new(), ..self.clone() };
        next.tuned_or_refused(default_toml)
    }

    /// This state when its tuning can be played, else what stands between a string and its
    /// pitch. The instrument's own warnings are not a refusal.
    fn tuned_or_refused(&self, default_toml: &str) -> Result<SavedState, Cause> {
        match Self::under_tuning(
            self.load_instrument(default_toml),
            &self.tuning,
            &self.string_offsets,
        ) {
            (_, _, None) => Ok(self.clone()),
            (_, _, Some(cause)) => Err(cause),
        }
    }

    /// A stored instrument under a tuning: the instrument to play, the warnings in the order
    /// [`resolved`](Self::resolved) gives them, and when the tuning could not be put on, its
    /// cause. Then the instrument plays as it was stored: nothing a project saves may keep it
    /// from sounding.
    fn under_tuning(
        stored: wingfret_instrument::Loaded,
        name: &str,
        offsets: &[i8],
    ) -> (InstrumentDef, Vec<String>, Option<Cause>) {
        let mut warnings = stored.warnings;
        let strings = stored.def.strings.len();
        let mut semitones = match tuning::preset(name, strings) {
            Some(preset) => preset.by_string(),
            None if name == STANDARD => vec![0; strings],
            None => {
                warnings.push(format!(
                    "The tuning \"{}\" is not one for an instrument with {strings} strings. \
                     The instrument plays in its own tuning.",
                    name
                ));
                return (
                    stored.def,
                    warnings,
                    Some(Cause::NotATuning { name: name.to_string(), strings }),
                );
            }
        };
        if !offsets.is_empty() && offsets.len() != strings {
            // The preset alone: the per-string semitones are the player's addition, and are
            // dropped when they do not fit, said and all.
            warnings.push(format!(
                "The per-string semitones number {} strings and the instrument has \
                 {strings}. They were not applied.",
                offsets.len()
            ));
        } else {
            for (semitone, user) in semitones.iter_mut().zip(offsets) {
                *semitone = semitone.saturating_add(*user);
            }
        }
        if semitones.iter().all(|&semitone| semitone == 0) {
            return (stored.def, warnings, None);
        }
        match tuning::retune(&stored.def, &semitones) {
            Ok(retuned) => {
                warnings.extend(retuned.warnings);
                (retuned.def, warnings, None)
            }
            Err(why) => {
                warnings.push(format!(
                    "The tuning could not be put on the instrument, which plays in its own \
                     tuning: {why}"
                ));
                (stored.def, warnings, Some(Cause::Tuning(why)))
            }
        }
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

/// Why a tuning could not be put on an instrument as it is stored. A loaded project is told
/// in a sentence built from it; a change refused at the controls is told in the window's words,
/// which name the string as the player sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum Cause {
    /// A name the instrument's string count has no preset for.
    NotATuning { name: String, strings: usize },
    /// There is no string of that number, in the file's order.
    NoString { string: usize },
    /// What the instrument cannot be tuned to, as [`tuning::retune`] names it.
    Tuning(tuning::TuningError),
}

/// Why a change of tuning made from the window was not made.
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// The tuning cannot be put on the instrument, and nothing was written.
    Cannot(Cause),
    /// The host loaded another project while the change was being made, and that stands.
    Replaced,
}

/// A field saved with the project that counts how often the host sets it (a project or preset
/// loaded, undo, A/B), so the audio thread can notice with one atomic load. The plugin's own
/// writes (`write`) are not counted; its editor's changes go through [`Watched::set_counted`],
/// which counts, because the engine must be built again from them. Saved exactly like
/// `Arc<RwLock<T>>`.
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

    /// Set the value and count it, as a host does when it loads a project: the engine is built
    /// again from it by the builder thread, and the fretboard follows. For the editor's own
    /// changes to the state, never for the audio thread, which only compares [`sets`](Self::sets).
    pub fn set_counted(&self, new_value: T) {
        if let Ok(mut v) = self.0.value.write() {
            *v = new_value;
        }
        self.0.sets.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// [`set_counted`](Self::set_counted) only if the value is still `was`: a change made from
    /// what was read is not written over what has replaced it in the meantime. True when set.
    pub fn set_counted_if_unchanged(&self, was: &T, new: T) -> bool
    where
        T: PartialEq,
    {
        if let Ok(mut v) = self.0.value.write()
            && *v == *was
        {
            *v = new;
            self.0.sets.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            return true;
        }
        false
    }

    /// Set the value to `new` only if it is still `was`, as the builder thread brings an older
    /// state up to date: a project the host has loaded since, or a change made in the editor,
    /// must not be put back behind what it replaced. Not counted, like `write`. True when set.
    pub fn set_if_unchanged(&self, was: &T, new: T) -> bool
    where
        T: PartialEq,
    {
        if let Ok(mut v) = self.0.value.write()
            && *v == *was
        {
            *v = new;
            return true;
        }
        false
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
        self.set_counted(new_value);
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
    // The selector moved to another instrument: that instrument in its own tuning.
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
    fn the_current_version_round_trips_and_keeps_its_instrument() {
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
    fn a_version_1_session_recalls_as_standard_with_no_offsets() {
        // As a plugin at version 1 saved it: no tuning fields at all.
        #[derive(Serialize)]
        struct Version1 {
            version: u32,
            instrument: String,
            instrument_toml: String,
        }
        let json = serde_json::to_string(&Version1 {
            version: 1,
            instrument: "Wren".into(),
            instrument_toml: WREN.into(),
        })
        .unwrap();
        let fields =
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&json).unwrap();
        assert_eq!(fields.len(), 3, "a version 1 state has exactly these three fields");
        let loaded: SavedState = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.tuning, STANDARD);
        assert!(loaded.string_offsets.is_empty());
        let recalled = loaded.migrate(WREN);
        assert_eq!(recalled.version, STATE_VERSION);
        assert_eq!(recalled, SavedState::new(WREN));
        assert_eq!(recalled.instrument_def(WREN).strings[5].note, 40.0);
    }

    #[test]
    fn a_version_1_session_with_a_stray_tuning_field_still_recalls_as_standard() {
        // No plugin at version 1 ever wrote a tuning field. One found there came from
        // elsewhere, and does not make a version 1 session a tuned one.
        let stray: SavedState = serde_json::from_str(
            &serde_json::json!({
                "version": 1,
                "instrument": "Wren",
                "instrument_toml": WREN,
                "tuning": "Drop D",
                "string_offsets": [2, 0, 0, 0, 0, 0],
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(stray.tuning, "Drop D");
        let recalled = stray.migrate(WREN);
        assert_eq!(recalled.tuning, STANDARD);
        assert!(recalled.string_offsets.is_empty());
        assert_eq!(recalled.instrument_def(WREN).strings[5].note, 40.0);
    }

    #[test]
    fn a_version_1_session_with_an_edited_instrument_keeps_it() {
        #[derive(Serialize)]
        struct Version1 {
            version: u32,
            instrument: String,
            instrument_toml: String,
        }
        let json = serde_json::to_string(&Version1 {
            version: 1,
            instrument: "Wren (old)".into(),
            instrument_toml: WREN
                .replace("t60_low_s = 15.6", "t60_low_s = 4.0")
                .replace("name = \"Wren\"", "name = \"Wren (old)\""),
        })
        .unwrap();
        let recalled = serde_json::from_str::<SavedState>(&json).unwrap().migrate(WREN);
        let def = recalled.instrument_def(WREN);
        assert_eq!(recalled.tuning, STANDARD);
        assert_eq!(def.name, "Wren (old)");
        assert_eq!(def.strings[0].t60_low_s, 4.0);
    }

    #[test]
    fn a_tuned_session_round_trips_and_plays_the_retuned_instrument() {
        let saved = SavedState { tuning: "Drop D".into(), ..SavedState::new(WREN) };
        let back: SavedState =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(back.clone().migrate(WREN), saved);
        assert_eq!(back.instrument_def(WREN).strings[5].note, 38.0);
        assert_eq!(back.stored_instrument(WREN).strings[5].note, 40.0);
        // Per-string semitones come on top of the preset: the high E down as well is double
        // drop D by hand.
        let by_hand = SavedState {
            tuning: "Drop D".into(),
            string_offsets: vec![-2, 0, 0, 0, 0, 0],
            ..SavedState::new(WREN)
        };
        let def = by_hand.instrument_def(WREN);
        assert_eq!((def.strings[0].note, def.strings[5].note), (62.0, 38.0));
        // An instrument with no preset for its string count takes its own tuning and the
        // per-string semitones alone.
        let nine = SavedState {
            string_offsets: vec![0, 0, 0, 0, 0, 0, -2, 0, 0],
            ..SavedState::new(NOCTULE)
        };
        let def = nine.instrument_def(NOCTULE);
        assert_eq!((def.strings[6].note, def.strings[5].note), (33.0, 40.0));
    }

    #[test]
    fn a_tuned_session_resolved_again_and_again_is_transposed_once() {
        // The stored instrument never changes, so reloading applies the tuning once, however
        // many times the session is resolved or saved and loaded again.
        let saved = SavedState {
            tuning: "Drop D".into(),
            string_offsets: vec![-2, 0, 0, 0, 0, 0],
            ..SavedState::new(WREN)
        };
        let first = saved.resolved(WREN);
        assert_eq!((first.def.strings[0].note, first.def.strings[5].note), (62.0, 38.0));
        for _ in 0..3 {
            let reloaded: SavedState =
                serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
            let again = reloaded.clone().migrate(WREN).resolved(WREN);
            assert_eq!(again.def, first.def);
            let (state, def) = resolve(reloaded, WREN, "Wren", WREN);
            assert_eq!(def, first.def);
            assert_eq!(state, saved);
        }
        assert_eq!(saved.stored_instrument(WREN).strings[5].note, 40.0);
        assert_eq!(saved.instrument_toml, WREN, "the stored file is never rewritten");
    }

    #[test]
    fn changing_the_string_count_through_the_selector_starts_from_the_new_instrument() {
        // A Wren in double drop D by hand, then the selector moved to the Noctule: nine
        // strings in their own tuning, with no preset or semitone carried over.
        let saved = SavedState {
            tuning: "Drop D".into(),
            string_offsets: vec![-2, 0, 0, 0, 0, 0],
            ..SavedState::new(WREN)
        };
        let (state, def) = resolve(saved.clone(), NOCTULE, "Noctule", WREN);
        assert_eq!(state, SavedState::new(NOCTULE));
        assert_eq!(state.tuning, STANDARD);
        assert!(state.string_offsets.is_empty());
        assert_eq!(def, SavedState::new(NOCTULE).instrument_def(NOCTULE));
        assert_eq!(def.strings.len(), 9);
        // And back: the Wren as the project saved it, tuning and all.
        let (state, def) = resolve(saved.clone(), WREN, "Wren", WREN);
        assert_eq!(state, saved);
        assert_eq!(def.strings[5].note, 38.0);
    }

    #[test]
    fn the_resolution_says_why_the_instrument_is_what_it_is() {
        // Nothing to say for the instrument's own tuning, beyond the file's own warnings.
        assert!(SavedState::new(WREN).resolved(WREN).warnings.is_empty());
        // An offset that takes a string under the floor.
        let low = SavedState { string_offsets: vec![0, 0, 0, 0, 0, -18], ..SavedState::new(WREN) };
        let said = low.resolved(WREN);
        assert_eq!(said.def.strings[5].note, 40.0);
        assert_eq!(said.warnings.len(), 1);
        assert!(
            said.warnings[0].contains("could not be put on the instrument"),
            "{}",
            said.warnings[0]
        );
        assert!(said.warnings[0].contains("string 5, the 1 from the bass"), "{}", said.warnings[0]);
        // Offsets of the wrong number, and a name the string count does not have.
        let miscounted = SavedState { string_offsets: vec![1, 2], ..SavedState::new(WREN) };
        assert_eq!(miscounted.resolved(WREN).warnings.len(), 1);
        let odd = SavedState { tuning: "Drop A".into(), ..SavedState::new(WREN) };
        let said = odd.resolved(WREN);
        assert_eq!(said.def.strings[5].note, 40.0);
        assert_eq!(said.warnings.len(), 1);
        assert!(
            said.warnings[0].contains("not one for an instrument with 6 strings"),
            "{}",
            said.warnings[0]
        );
        // The file's own warnings stay first.
        let mut broken = SavedState::new("name = \"x\"\n");
        broken.instrument_toml = "not toml [".into();
        let said = broken.resolved(WREN);
        assert!(said.warnings[0].contains("saved file could not be read"), "{:?}", said.warnings);
    }

    #[test]
    fn choosing_a_preset_keeps_the_per_string_semitones_and_the_selector_says_so() {
        // The low string 14 semitones down in Standard, at MIDI 26.
        let saved =
            SavedState { string_offsets: vec![0, 0, 0, 0, 0, -14], ..SavedState::new(WREN) };
        assert_eq!(saved.resolved(WREN).def.strings[5].note, 26.0);
        assert_eq!(saved.tuning_shown(), "Standard + per string");
        assert_eq!(saved.offsets_shown(WREN), vec![0, 0, 0, 0, 0, -14]);
        // The semitones come on top of the new preset.
        let drop_d = saved.with_preset(WREN, "Drop D").unwrap();
        assert_eq!(
            (drop_d.tuning.as_str(), drop_d.string_offsets.clone()),
            ("Drop D", vec![0, 0, 0, 0, 0, -14])
        );
        assert_eq!(drop_d.resolved(WREN).def.strings[5].note, 24.0);
        assert_eq!(drop_d.tuning_shown(), "Drop D + per string");
        // The last semitone taken back: none is stored, and the selector shows the preset alone.
        let alone = drop_d.with_string_offset(WREN, 5, 0).unwrap();
        assert!(alone.string_offsets.is_empty());
        assert_eq!(alone.tuning_shown(), "Drop D");
        assert_eq!(alone.resolved(WREN).def.strings[5].note, 38.0);
        assert_eq!(drop_d.with_preset_alone(WREN).unwrap(), alone);
        // Where nothing is stored, or the stored semitones do not number the strings and are
        // not applied, the controls show zeros; an edit from there stores every string's.
        assert_eq!(SavedState::new(WREN).offsets_shown(WREN), vec![0; 6]);
        let odd = SavedState { string_offsets: vec![1, 2], ..SavedState::new(WREN) };
        assert_eq!(odd.offsets_shown(WREN), vec![0; 6]);
        let moved = odd.with_string_offset(WREN, 0, 2).unwrap();
        assert_eq!(moved.string_offsets, vec![2, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_preset_the_kept_semitones_would_make_unplayable_is_refused_whole() {
        use tuning::TuningError::*;
        // Standard with the low string at 26 plays, and so does C standard by itself. Together
        // they would take the string to MIDI 22, under the lowest an instrument may be tuned to.
        let saved =
            SavedState { string_offsets: vec![0, 0, 0, 0, 0, -14], ..SavedState::new(WREN) };
        assert!(SavedState::new(WREN).with_preset(WREN, "C standard").is_ok());
        assert_eq!(
            saved.with_preset(WREN, "C standard").unwrap_err(),
            Cause::Tuning(TooLow { string: 5, ordinal: 1, note: 22.0, floor: 23.0 })
        );
        // A semitone too far for the string as it is tuned, a preset the string count does not
        // have, and a string the instrument does not have.
        assert_eq!(
            saved.with_string_offset(WREN, 5, -18).unwrap_err(),
            Cause::Tuning(TooLow { string: 5, ordinal: 1, note: 22.0, floor: 23.0 })
        );
        assert_eq!(
            saved.with_preset(WREN, "Drop A").unwrap_err(),
            Cause::NotATuning { name: "Drop A".into(), strings: 6 }
        );
        assert_eq!(
            saved.with_string_offset(WREN, 6, 1).unwrap_err(),
            Cause::NoString { string: 6 }
        );
        // The high E, as the keyboard probe of 18:11Z typed it: twelve semitones up is within
        // its tension, nineteen are not.
        assert!(saved.with_string_offset(WREN, 0, 12).is_ok());
        assert!(matches!(
            saved.with_string_offset(WREN, 0, 19).unwrap_err(),
            Cause::Tuning(Tension { string: 0, ordinal: 6, .. })
        ));
    }

    #[test]
    fn a_chain_of_selector_changes_ends_in_standard_and_a_reloaded_project_in_its_tuning() {
        let project = SavedState {
            tuning: "Drop D".into(),
            string_offsets: vec![-1, 0, 0, 0, 0, 0],
            ..SavedState::new(WREN)
        };
        let stored = serde_json::to_string(&project).unwrap();
        // Wren to Noctule to Wren, each step from the state the plugin last wrote: the built-in
        // Wren in Standard, with no per-string semitones and no embedded copy.
        let (noctule, def) = resolve(project.clone(), NOCTULE, "Noctule", WREN);
        assert_eq!(def.strings.len(), 9);
        let (back, def) = resolve(noctule, WREN, "Wren", WREN);
        assert_eq!(back, SavedState::new(WREN));
        assert_eq!((def.strings[5].note, def.strings[0].note), (40.0, 64.0));
        // The same project loaded again: the host sets what it saved, and the Wren is in Drop D
        // with the high E down, as it was left.
        let (again, def) = resolve(serde_json::from_str(&stored).unwrap(), WREN, "Wren", WREN);
        assert_eq!(again, project);
        assert_eq!((def.strings[5].note, def.strings[0].note), (38.0, 63.0));
    }

    #[test]
    fn a_counted_set_is_made_only_from_the_state_it_was_asked_on() {
        let watched = Watched::new(SavedState::new(WREN));
        let read = watched.read().unwrap().clone();
        // The host, or the editor, has written something else since: not written, not counted.
        watched.set_counted(SavedState::new(NOCTULE));
        assert!(!watched.set_counted_if_unchanged(&read, SavedState::default()));
        assert_eq!(*watched.read().unwrap(), SavedState::new(NOCTULE));
        assert_eq!(watched.sets(), 1, "the host's set alone is counted");
        // Nothing written since it was read: written and counted.
        let read = watched.read().unwrap().clone();
        assert!(watched.set_counted_if_unchanged(&read, SavedState::default()));
        assert_eq!(*watched.read().unwrap(), SavedState::default());
        assert_eq!(watched.sets(), 2);
    }

    #[test]
    fn a_state_is_brought_up_to_date_only_when_nothing_was_written_since_it_was_read() {
        let watched = Watched::new(SavedState::new(WREN));
        let read = watched.read().unwrap().clone();
        // Someone writes first: a project the host loads, or a change made in the editor. The
        // older state, brought up to date, must not replace it.
        watched.set_counted(SavedState::new(NOCTULE));
        assert!(!watched.set_if_unchanged(&read, SavedState::default()));
        assert_eq!(*watched.read().unwrap(), SavedState::new(NOCTULE));
        assert_eq!(watched.sets(), 1, "bringing a state up to date is not counted");
        // Nothing written since it was read: it is brought up to date.
        let read = watched.read().unwrap().clone();
        assert!(watched.set_if_unchanged(&read, SavedState::default()));
        assert_eq!(*watched.read().unwrap(), SavedState::default());
        assert_eq!(watched.sets(), 1);
    }

    #[test]
    fn what_cannot_be_tuned_plays_the_stored_instrument() {
        // A preset the instrument's string count does not have.
        let odd = SavedState { tuning: "Drop A".into(), ..SavedState::new(WREN) };
        assert_eq!(odd.instrument_def(WREN), odd.stored_instrument(WREN));
        // An offset that takes the low E under the floor an instrument may be tuned to.
        let low = SavedState { string_offsets: vec![0, 0, 0, 0, 0, -18], ..SavedState::new(WREN) };
        assert_eq!(low.instrument_def(WREN).strings[5].note, 40.0);
        // Offsets that do not number the strings are not applied; the preset still is.
        let miscounted = SavedState {
            tuning: "Drop D".into(),
            string_offsets: vec![1, 2],
            ..SavedState::new(WREN)
        };
        let notes: Vec<f32> =
            miscounted.instrument_def(WREN).strings.iter().map(|s| s.note).collect();
        assert_eq!(notes, [64.0, 59.0, 55.0, 50.0, 45.0, 38.0]);
        // A state with the new fields left out is Standard with no offsets.
        let bare: SavedState = serde_json::from_str(
            &serde_json::json!({
                "version": 2,
                "instrument": "Wren",
                "instrument_toml": "name = \"x\"\n",
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!((bare.tuning, bare.string_offsets.len()), (STANDARD.to_string(), 0));
    }

    #[test]
    fn broken_embedded_instrument_falls_back() {
        let s = SavedState {
            version: 1,
            instrument: "x".into(),
            instrument_toml: "not toml [".into(),
            ..SavedState::new(WREN)
        };
        assert_eq!(s.instrument_def(WREN).name, "Wren");
    }

    #[test]
    fn unknown_fields_from_newer_versions_are_ignored() {
        let json = r#"{"version": 7, "instrument": "Wren", "instrument_toml": "", "future": 1}"#;
        let s: SavedState = serde_json::from_str(json).unwrap();
        assert_eq!(s.instrument_def(WREN).name, "Wren");
    }

    const TAWNY: &str = include_str!("../../../instruments/tawny.toml");
    const NOCTULE: &str = include_str!("../../../instruments/noctule.toml");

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
