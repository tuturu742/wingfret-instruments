//! Check one staged Linux bundle without loading plugin code or touching installed presets.
//! Run after export_presets with the package name and staging directory.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use wingfret_registry::{Bundle, PACKAGED};

// A release stage belongs to one package. Never apply this to shared user preset roots.
fn check_dirs(dir: &Path, expected: &[&str]) -> io::Result<()> {
    for entry in dir.read_dir().map_err(|e| io::Error::other(format!("{}: {e}", dir.display())))? {
        let entry = entry?;
        let known = entry.file_name().to_str().is_some_and(|s| expected.contains(&s));
        if !known || !entry.file_type()?.is_dir() {
            return Err(io::Error::other(format!(
                "unexpected preset entry {}",
                entry.path().display()
            )));
        }
    }
    for name in expected {
        let path = dir.join(name);
        if !path.is_dir() {
            return Err(io::Error::other(format!("missing preset directory {}", path.display())));
        }
    }
    Ok(())
}

fn check_preset_tree(root: &Path, bundle: &Bundle) -> io::Result<()> {
    let classes: Vec<_> = bundle.classes.iter().map(|class| class.preset_dir).collect();
    check_dirs(root, &["clap", "vst3"])?;
    check_dirs(&root.join("clap"), &classes)?;
    check_dirs(&root.join("vst3"), &[bundle.vendor])?;
    check_dirs(&root.join("vst3").join(bundle.vendor), &classes)
}

fn require_file(path: &Path) -> io::Result<()> {
    if !path.is_file() || path.metadata()?.len() == 0 {
        return Err(io::Error::other(format!("missing or empty file {}", path.display())));
    }
    Ok(())
}

fn stems(dir: &Path, extension: &str) -> io::Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for entry in dir.read_dir().map_err(|e| io::Error::other(format!("{}: {e}", dir.display())))? {
        let path = entry?.path();
        require_file(&path)?;
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if name.is_empty() || path.extension().is_none_or(|ext| ext != extension) {
            return Err(io::Error::other(format!("unexpected preset {}", path.display())));
        }
        names.insert(name.to_owned());
    }
    if names.is_empty() {
        return Err(io::Error::other(format!("no presets in {}", dir.display())));
    }
    Ok(names)
}

// The Linux exporter wraps identical state bytes in both formats. The CLAP stream
// starts with its length. The VST3 component starts at 48 and ends at the chunk list.
fn matching_state(clap: &[u8], vst: &[u8], id: &str) -> bool {
    if clap.len() <= 8 || vst.len() < 48 {
        return false;
    }
    let state = &clap[8..];
    let end = 48 + state.len();
    clap[..8] == (state.len() as u64).to_le_bytes()
        && &vst[..8] == b"VST3\x01\0\0\0"
        && &vst[8..40] == id.as_bytes()
        && vst[40..48] == (end as u64).to_le_bytes()
        && vst.get(48..end) == Some(state)
        && vst.get(end..).is_some_and(|list| {
            list.starts_with(b"List\x01\0\0\0Comp")
                && list.get(12..20) == Some(&48u64.to_le_bytes())
                && list.get(20..) == Some(&(state.len() as u64).to_le_bytes())
        })
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [package, root] = args.as_slice() else {
        return Err(io::Error::other("usage: check_linux_bundle <package> <staging-directory>"));
    };
    let bundle = PACKAGED
        .iter()
        .find(|b| package == b.package)
        .ok_or_else(|| io::Error::other(format!("unregistered package {package:?}")))?;
    let root = Path::new(root);
    let name = bundle.name;
    require_file(&root.join(format!("{name}.clap")))?;
    require_file(&root.join(format!("{name}.vst3/Contents/x86_64-linux/{name}.so")))?;
    check_preset_tree(&root.join("presets"), bundle)?;
    for class in bundle.classes {
        let clap = root.join("presets/clap").join(class.preset_dir);
        let vst = root.join("presets/vst3").join(bundle.vendor).join(class.preset_dir);
        let names = stems(&clap, "clap-state")?;
        let vst_names = stems(&vst, "vstpreset")?;
        if names != vst_names {
            return Err(io::Error::other(format!(
                "{}: unmatched presets {:?}",
                class.name,
                names.symmetric_difference(&vst_names).collect::<Vec<_>>()
            )));
        }
        let id = class.vst3_id.iter().map(|b| format!("{b:02X}")).collect::<String>();
        for stem in &names {
            let a = fs::read(clap.join(format!("{stem}.clap-state")))?;
            let b = fs::read(vst.join(format!("{stem}.vstpreset")))?;
            if !matching_state(&a, &b, &id) {
                return Err(io::Error::other(format!(
                    "{}: wrong class or state for {stem}",
                    class.name
                )));
            }
        }
        println!("{}: {} matching preset pairs", class.name, names.len());
    }
    Ok(())
}

#[test]
fn rejects_a_different_class_state_or_chunk_layout() {
    let id = "57696E67667265744775697461727331";
    let clap = b"\x02\0\0\0\0\0\0\0{}";
    let vst = b"VST3\x01\0\0\x0057696E67667265744775697461727331\x32\0\0\0\0\0\0\0{}List\x01\0\0\0Comp\x30\0\0\0\0\0\0\0\x02\0\0\0\0\0\0\0";
    assert!(matching_state(clap, vst, id));
    for i in 0..vst.len() {
        let mut bad = *vst;
        bad[i] ^= 1;
        assert!(!matching_state(clap, &bad, id), "changed VST3 byte {i}");
        assert!(!matching_state(clap, &vst[..i], id), "truncated at {i}");
    }
    for i in 0..clap.len() {
        let mut bad = *clap;
        bad[i] ^= 1;
        assert!(!matching_state(&bad, vst, id), "changed CLAP byte {i}");
    }
}

#[test]
fn rejects_stale_classes_and_vendors_in_a_single_bundle_stage() -> io::Result<()> {
    use wingfret_registry::ELECTRIC;
    let root = std::env::temp_dir().join(format!("wingfret-stage-{}", std::process::id()));
    fs::create_dir(&root)?;
    let clap = root.join("clap");
    let vst = root.join("vst3").join(ELECTRIC.vendor);
    for class in ELECTRIC.classes {
        fs::create_dir_all(clap.join(class.preset_dir))?;
        fs::create_dir_all(vst.join(class.preset_dir))?;
    }
    check_preset_tree(&root, &ELECTRIC)?;
    for parent in [&root, &clap, &root.join("vst3"), &vst] {
        let extra = parent.join("Stale");
        fs::create_dir(&extra)?;
        let error = check_preset_tree(&root, &ELECTRIC).unwrap_err();
        assert!(error.to_string().contains("Stale"));
        fs::remove_dir(extra)?;
    }
    fs::remove_dir(vst.join(ELECTRIC.classes[0].preset_dir))?;
    assert!(check_preset_tree(&root, &ELECTRIC).is_err());
    fs::remove_dir_all(root)
}
