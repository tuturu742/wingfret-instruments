//! Plugin identities shared by adapters, packaging tools and preset writers.
//! Keep this crate independent of plugin frameworks and exported symbols.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Class {
    pub name: &'static str,
    pub clap_id: &'static str,
    pub vst3_id: [u8; 16],
    pub state_version: u32,
    /// Directory below clap/ and vst3/<vendor>/ in the preset export.
    pub preset_dir: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct Bundle {
    pub package: &'static str,
    pub name: &'static str,
    pub vendor: &'static str,
    pub classes: &'static [Class],
}

pub const GUITARS: Class = Class {
    name: "Wingfret Guitars",
    clap_id: "io.github.wingfret.guitars",
    vst3_id: *b"WingfretGuitars1",
    state_version: 2,
    preset_dir: "Wingfret Guitars",
};

pub const BASS: Class = Class {
    name: "Wingfret Bass",
    clap_id: "io.github.wingfret.bass",
    vst3_id: *b"WingfretBass0001",
    state_version: 2,
    preset_dir: "Wingfret Bass",
};

pub const ELECTRIC: Bundle = Bundle {
    package: "wingfret-plugin",
    name: "Wingfret Guitars",
    vendor: "Wingfret",
    classes: &[GUITARS, BASS],
};

/// Provisional until the acoustic adapter and its state schema are reviewed.
pub const ACOUSTIC: Class = Class {
    name: "Wingfret Acoustic",
    clap_id: "io.github.wingfret.acoustic",
    vst3_id: *b"WingfretAcoust01",
    state_version: 1,
    preset_dir: "Wingfret Acoustic",
};

pub const ACOUSTIC_BUNDLE: Bundle = Bundle {
    package: "wingfret-acoustic-plugin",
    name: "Wingfret Acoustic",
    vendor: "Wingfret",
    classes: &[ACOUSTIC],
};

/// Only these packages may appear in bundler.toml.
pub const PACKAGED: &[Bundle] = &[ELECTRIC];
/// Reserve identities before adding a package to the build.
pub const PLANNED: &[Bundle] = &[ACOUSTIC_BUNDLE];
