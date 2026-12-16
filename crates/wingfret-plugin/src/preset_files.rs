//! Factory presets as files a host can list and load, written by the `export_presets` example
//! (the plugin framework has no preset interface of its own to show them through).
//!
//! Both formats carry the state the plugin saves in a project, with only the parameters the
//! preset defines (see [`Preset::state`](crate::presets::Preset::state)):
//!
//! - `.vstpreset`: the standard VST 3 preset file. Hosts list the ones in
//!   `~/.vst3/presets/<vendor>/<plugin>/` (Linux).
//! - `.clap-state`: the bytes of a CLAP state stream, for hosts that load a plugin's saved
//!   state from a file (Spinus: "Preset files"). CLAP has no preset file format of its own.

use nice_plug::prelude::PluginState;

/// The state as the plugin's wrappers write it: JSON.
pub fn state_json(state: &PluginState) -> Vec<u8> {
    serde_json::to_vec(state).expect("a plugin state is plain data")
}

/// The CLAP state stream of `json`: its length (64 bits, little-endian), then the JSON.
pub fn clap_state(json: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + json.len());
    out.extend_from_slice(&(json.len() as u64).to_le_bytes());
    out.extend_from_slice(json);
    out
}

const HEADER_BYTES: usize = 48;

/// A `.vstpreset` file holding `json` as the component state of the class `class_id`.
///
/// Layout (VST 3 SDK, `vstpresetfile`): "VST3", version 1, the class id as 32 hex digits, the
/// offset of the chunk list; the chunks; then "List", the chunk count and for each chunk its
/// id, offset and size. The class id is written byte by byte, as on every platform but Windows.
pub fn vstpreset(class_id: &[u8; 16], json: &[u8]) -> Vec<u8> {
    let list_offset = (HEADER_BYTES + json.len()) as i64;
    let mut out = Vec::with_capacity(HEADER_BYTES + json.len() + 28);
    out.extend_from_slice(b"VST3");
    out.extend_from_slice(&1i32.to_le_bytes());
    for b in class_id {
        out.extend_from_slice(format!("{b:02X}").as_bytes());
    }
    out.extend_from_slice(&list_offset.to_le_bytes());
    debug_assert_eq!(out.len(), HEADER_BYTES);
    out.extend_from_slice(json);
    out.extend_from_slice(b"List");
    out.extend_from_slice(&1i32.to_le_bytes());
    out.extend_from_slice(b"Comp");
    out.extend_from_slice(&(HEADER_BYTES as i64).to_le_bytes());
    out.extend_from_slice(&(json.len() as i64).to_le_bytes());
    out
}

/// A preset name as a file name: the characters no file system refuses.
pub fn file_stem(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() || " -_+()".contains(c) { c } else { '_' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{EntryDefaults, WingfretParams};
    use crate::presets::{PresetEntry, factory};
    use nice_plug::plugin::ParamValue;
    use nice_plug::prelude::Params;

    fn le64(b: &[u8]) -> usize {
        i64::from_le_bytes(b.try_into().unwrap()) as usize
    }

    #[test]
    fn a_preset_state_sets_the_sound_and_nothing_else() {
        for (entry, d) in [
            (PresetEntry::Guitars, EntryDefaults::GUITARS),
            (PresetEntry::Bass, EntryDefaults::BASS),
        ] {
            let params = WingfretParams::new(&d);
            let ids: Vec<String> = params.param_map().into_iter().map(|(id, _, _)| id).collect();
            for p in factory(entry) {
                let st = p.state(&params, d.instruments, "0.1.0");
                assert!(st.fields.is_empty(), "{}: a preset keeps the project's fields", p.name);
                for id in st.params.keys() {
                    assert!(ids.contains(id), "{}: unknown parameter {id}", p.name);
                }
                // The instrument by its place in the selector; enums by their ids.
                let want = d.instruments.iter().position(|n| n.eq_ignore_ascii_case(&p.instrument));
                assert!(
                    matches!(st.params["instrument"], ParamValue::I32(i) if Some(i as usize) == want)
                );
                assert!(matches!(st.params["plucking"], ParamValue::String(_)));
                if let Some(g) = p.values.amp_gain {
                    assert!(matches!(st.params["amp_gain"], ParamValue::F32(v) if v == g));
                }
                // Performance settings stay as the player has them.
                for keep in ["input_mode", "bend_range", "capo", "string_model", "left_handed"] {
                    assert!(ids.iter().any(|i| i == keep), "{keep} is a parameter");
                    assert!(!st.params.contains_key(keep), "{}: sets {keep}", p.name);
                }
                // Every preset of an entry sets the same parameters: one always replaces another.
                assert_eq!(st.params.len(), 45 + 3 * params.strings.len(), "{}", p.name);
                for id in [
                    "coil_split",
                    "pitch_glide",
                    "string_beating",
                    "damping",
                    "di_resonance",
                    "strum_direction",
                    "strum_time",
                    "strum_up_strings",
                ] {
                    assert!(st.params.contains_key(id), "{}: missing {id}", p.name);
                }
                for id in ids.iter().filter(|id| {
                    id.starts_with("pu_")
                        || id.starts_with("detune_")
                        || id.starts_with("level_")
                        || id.starts_with("damping_")
                }) {
                    assert!(st.params.contains_key(id), "{}: missing {id}", p.name);
                }
                let back: PluginState = serde_json::from_slice(&state_json(&st)).unwrap();
                assert_eq!(back.params.len(), st.params.len());
            }
        }
    }

    #[test]
    fn the_files_have_their_formats_layout() {
        let json = br#"{"version":"0.1.0","params":{},"fields":{}}"#;
        let c = clap_state(json);
        assert_eq!(le64(&c[..8]), json.len());
        assert_eq!(&c[8..], json);

        let v = vstpreset(b"WingfretGuitars1", json);
        assert_eq!(&v[..4], b"VST3");
        assert_eq!(i32::from_le_bytes(v[4..8].try_into().unwrap()), 1);
        assert_eq!(&v[8..40], b"57696E67667265744775697461727331");
        let list = le64(&v[40..48]);
        assert_eq!(&v[48..list], json);
        assert_eq!(&v[list..list + 4], b"List");
        assert_eq!(i32::from_le_bytes(v[list + 4..list + 8].try_into().unwrap()), 1);
        assert_eq!(&v[list + 8..list + 12], b"Comp");
        let (off, size) = (le64(&v[list + 12..list + 20]), le64(&v[list + 20..list + 28]));
        assert_eq!(&v[off..off + size], json);
        assert_eq!(v.len(), list + 28);
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_stem("Swift In-Between DI"), "Swift In-Between DI");
        assert_eq!(file_stem("a/b:c"), "a_b_c");
    }
}
