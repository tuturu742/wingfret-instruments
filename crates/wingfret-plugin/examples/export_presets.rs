//! Writes the factory presets as files (see `wingfret_plugin::preset_files`):
//!
//! ```text
//! cargo run -p wingfret-plugin --example export_presets -- <folder>
//!   <folder>/vst3/Wingfret/Wingfret Guitars/<name>.vstpreset   -> ~/.vst3/presets/
//!   <folder>/clap/Wingfret Guitars/<name>.clap-state
//! ```

use std::path::Path;
use wingfret_plugin::preset_files::{clap_state, file_stem, state_json, vstpreset};
use wingfret_plugin::presets::factory;
use wingfret_plugin::{Bass, Entry, Guitars, WingfretParams};

const VENDOR: &str = "Wingfret";

fn export<E: Entry>(out: &Path) -> std::io::Result<usize> {
    let params = WingfretParams::new(&E::DEFAULTS);
    let vst3 = out.join("vst3").join(VENDOR).join(E::NAME);
    let clap = out.join("clap").join(E::NAME);
    std::fs::create_dir_all(&vst3)?;
    std::fs::create_dir_all(&clap)?;
    let presets = factory(E::PRESETS);
    for p in &presets {
        let state = p.state(&params, E::DEFAULTS.instruments, env!("CARGO_PKG_VERSION"));
        let json = state_json(&state);
        let stem = file_stem(&p.name);
        std::fs::write(vst3.join(format!("{stem}.vstpreset")), vstpreset(&E::VST3_ID, &json))?;
        std::fs::write(clap.join(format!("{stem}.clap-state")), clap_state(&json))?;
    }
    Ok(presets.len())
}

fn main() -> std::io::Result<()> {
    let Some(out) = std::env::args_os().nth(1) else {
        eprintln!("usage: export_presets <folder>");
        std::process::exit(2);
    };
    let out = Path::new(&out);
    let n = export::<Guitars>(out)? + export::<Bass>(out)?;
    println!("{n} presets written to {}", out.display());
    Ok(())
}
