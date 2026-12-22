//! Writes the factory presets as files (see `wingfret_plugin::preset_files`):
//!
//! ```text
//! cargo run -p wingfret-plugin --example export_presets -- <folder> [--check]
//!   <folder>/vst3/Wingfret/Wingfret Guitars/<name>.vstpreset   -> ~/.vst3/presets/
//!   <folder>/clap/Wingfret Guitars/<name>.clap-state
//! ```

//!
//! With `--check`, verify the staged class folders against the current factory catalogue.
//! No files or directories are created, updated or removed.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use wingfret_plugin::preset_files::{clap_state, file_stem, state_json, vstpreset};
use wingfret_plugin::presets::factory;
use wingfret_plugin::{Bass, Entry, Guitars, WingfretParams};

const VENDOR: &str = "Wingfret";

fn stage(dir: &Path, files: BTreeMap<String, Vec<u8>>, check: bool) -> io::Result<()> {
    if !check {
        std::fs::create_dir_all(dir)?;
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes)?;
        }
        return Ok(());
    }

    for (name, expected) in &files {
        let path = dir.join(name);
        let actual = std::fs::read(&path)
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
        if actual != *expected {
            return Err(io::Error::other(format!("factory state mismatch: {}", path.display())));
        }
    }
    for entry in dir.read_dir()? {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(|name| files.contains_key(name)) {
            return Err(io::Error::other(format!("unexpected preset: {}", entry.path().display())));
        }
    }
    Ok(())
}

fn export<E: Entry>(out: &Path, check: bool) -> io::Result<usize> {
    let params = WingfretParams::new(&E::DEFAULTS);
    let mut vst3 = BTreeMap::new();
    let mut clap = BTreeMap::new();
    let presets = factory(E::PRESETS);
    for p in &presets {
        let state = p.state(&params, E::DEFAULTS.instruments, env!("CARGO_PKG_VERSION"));
        let json = state_json(&state);
        let stem = file_stem(&p.name);
        if clap.insert(format!("{stem}.clap-state"), clap_state(&json)).is_some() {
            return Err(io::Error::other(format!("duplicate preset filename: {stem}")));
        }
        vst3.insert(format!("{stem}.vstpreset"), vstpreset(&E::VST3_ID, &json));
    }
    stage(&out.join("vst3").join(VENDOR).join(E::NAME), vst3, check)?;
    stage(&out.join("clap").join(E::NAME), clap, check)?;
    Ok(presets.len())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (out, check) = match args.as_slice() {
        [out] if out != "--check" => (out, false),
        [out, flag] if flag == "--check" => (out, true),
        _ => {
            eprintln!("usage: export_presets <folder> [--check]");
            std::process::exit(2);
        }
    };
    let out = Path::new(out);
    let n = export::<Guitars>(out, check)? + export::<Bass>(out, check)?;
    let action = if check { "verified in" } else { "written to" };
    println!("{n} presets {action} {}", out.display());
    Ok(())
}
