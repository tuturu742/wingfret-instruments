//! Check one staged Linux bundle without loading plugin code or touching installed presets.
//! Run after export_presets with the package name and staging directory.
//!
//! The stage is checked as a tree of real directories and regular files that holds what the
//! bundler and the exporter put there, and nothing else:
//!
//! ```text
//! <stage>/
//!   <name>.clap                               cargo xtask bundle
//!   <name>.vst3/Contents/x86_64-linux/<name>.so
//!   presets/clap/<class>/<stem>.clap-state    export_presets
//!   presets/vst3/<vendor>/<class>/<stem>.vstpreset
//! ```
//!
//! A symbolic link is refused wherever it stands, in place of the stage directory itself
//! included. An archive of the stage keeps a link and not its target, so a link would ship
//! broken or pointing out of the bundle. Hard links are not refused: they archive as files.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use wingfret_registry::{Bundle, PACKAGED};

/// The directory the bundler gives the VST3 library on Linux.
const VST3_ARCH: &str = "x86_64-linux";

// Every message begins with its reason and names the path after it, so a reader of the
// check's output sees why first, and a test can ask for the reason without parsing the path.

fn fault(reason: &str, path: &Path) -> io::Error {
    io::Error::other(format!("{reason}: {}", path.display()))
}

fn unreadable(path: &Path, error: io::Error) -> io::Error {
    io::Error::other(format!("cannot read {}: {error}", path.display()))
}

/// A path that must be a real directory. The metadata read does not follow a symbolic link,
/// so a link to a directory is refused like any other entry that is not a directory.
fn real_dir(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|e| unreadable(path, e))?;
    if meta.file_type().is_symlink() {
        return Err(fault("symbolic link where a directory belongs", path));
    }
    if !meta.is_dir() {
        return Err(fault("not a directory", path));
    }
    Ok(())
}

/// A path that must be a real, nonempty regular file.
fn real_file(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|e| unreadable(path, e))?;
    if meta.file_type().is_symlink() {
        return Err(fault("symbolic link where a file belongs", path));
    }
    if !meta.is_file() {
        return Err(fault("not a regular file", path));
    }
    if meta.len() == 0 {
        return Err(fault("empty file", path));
    }
    Ok(())
}

/// The entries of a directory with their own types: a symbolic link is seen as a link,
/// whatever it points at.
fn list(dir: &Path) -> io::Result<Vec<(PathBuf, fs::FileType)>> {
    let mut entries = Vec::new();
    for entry in dir.read_dir().map_err(|e| unreadable(dir, e))? {
        let entry = entry.map_err(|e| unreadable(dir, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| unreadable(&path, e))?;
        entries.push((path, kind));
    }
    Ok(entries)
}

/// An entry of a listed directory that does not belong there.
fn stray(path: &Path, kind: fs::FileType) -> io::Error {
    if kind.is_symlink() {
        fault("symbolic link in the stage", path)
    } else {
        fault("unexpected entry in the stage", path)
    }
}

/// Every entry of `dir` is a directory, or a file, named in `expected`, and every expected
/// name is there as a real one.
fn only(dir: &Path, expected: &[String], directories: bool) -> io::Result<()> {
    for (path, kind) in list(dir)? {
        let named = path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| expected.iter().any(|e| e.as_str() == name));
        let of_the_right_kind = if directories { kind.is_dir() } else { kind.is_file() };
        if !named || !of_the_right_kind {
            return Err(stray(&path, kind));
        }
    }
    for name in expected {
        let path = dir.join(name);
        if directories {
            real_dir(&path)?;
        } else {
            real_file(&path)?;
        }
    }
    Ok(())
}

/// The stage's top level: the two plugin bundles and the presets, and nothing else.
fn check_top(root: &Path, bundle: &Bundle) -> io::Result<()> {
    real_dir(root)?;
    let name = bundle.name;
    let clap = format!("{name}.clap");
    let vst3 = format!("{name}.vst3");
    for (path, kind) in list(root)? {
        let entry = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
        let allowed = (entry == clap && kind.is_file())
            || (entry == vst3 && kind.is_dir())
            || (entry == "presets" && kind.is_dir());
        if !allowed {
            return Err(stray(&path, kind));
        }
    }
    real_file(&root.join(clap))?;
    real_dir(&root.join(vst3))?;
    real_dir(&root.join("presets"))
}

/// The VST3 bundle as the bundler writes it on Linux: three real directories and one real
/// library, and nothing else.
fn check_vst3(vst3: &Path, name: &str) -> io::Result<()> {
    only(vst3, &["Contents".to_string()], true)?;
    let contents = vst3.join("Contents");
    only(&contents, &[VST3_ARCH.to_string()], true)?;
    only(&contents.join(VST3_ARCH), &[format!("{name}.so")], false)
}

// A release stage belongs to one package. Never apply this to shared user preset roots,
// where other packages and other vendors have every right to be.
fn check_preset_tree(presets: &Path, bundle: &Bundle) -> io::Result<()> {
    let classes: Vec<String> =
        bundle.classes.iter().map(|class| class.preset_dir.to_string()).collect();
    only(presets, &["clap".to_string(), "vst3".to_string()], true)?;
    only(&presets.join("clap"), &classes, true)?;
    let vst = presets.join("vst3");
    only(&vst, &[bundle.vendor.to_string()], true)?;
    only(&vst.join(bundle.vendor), &classes, true)
}

/// The names of the presets in a class directory, which must hold regular files of one
/// extension and nothing else.
fn stems(dir: &Path, extension: &str) -> io::Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for (path, _) in list(dir)? {
        real_file(&path)?;
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if name.is_empty() || path.extension().is_none_or(|ext| ext != extension) {
            return Err(fault("unexpected preset", &path));
        }
        names.insert(name.to_owned());
    }
    if names.is_empty() {
        return Err(fault("no presets in", dir));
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

/// Check the whole stage, and return each class with its number of matching preset pairs.
fn check(root: &Path, bundle: &Bundle) -> io::Result<Vec<(&'static str, usize)>> {
    // The stage is read by the names of its components. Spelled with a trailing separator or
    // a dot in the last place, a link there is resolved by the system before it can be seen.
    let root = root.components().as_path();
    check_top(root, bundle)?;
    check_vst3(&root.join(format!("{}.vst3", bundle.name)), bundle.name)?;
    let presets = root.join("presets");
    check_preset_tree(&presets, bundle)?;
    let mut counted = Vec::new();
    for class in bundle.classes {
        let clap = presets.join("clap").join(class.preset_dir);
        let vst = presets.join("vst3").join(bundle.vendor).join(class.preset_dir);
        let names = stems(&clap, "clap-state")?;
        let vst_names = stems(&vst, "vstpreset")?;
        if names != vst_names {
            return Err(io::Error::other(format!(
                "unmatched presets in {}: {:?}",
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
                    "wrong class or state for {stem} in {}",
                    class.name
                )));
            }
        }
        counted.push((class.name, names.len()));
    }
    Ok(counted)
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
    for (class, pairs) in check(Path::new(root), bundle)? {
        println!("{class}: {pairs} matching preset pairs");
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

#[cfg(test)]
mod stage {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wingfret_registry::ELECTRIC;

    static STAGES: AtomicUsize = AtomicUsize::new(0);

    /// An empty directory a test created, removed with whatever the test put in it when the
    /// test ends, however it ends. A test keeps its stage, and anything it moves out of the
    /// stage, inside it, so nothing it did not make is ever removed. A directory left behind
    /// by a failed run would make the next run of the same name fail at its first step.
    struct Owned(PathBuf);

    impl Owned {
        fn fresh(tag: &str) -> io::Result<Self> {
            let root = std::env::temp_dir().join(format!(
                "wingfret-stage-{}-{tag}-{}",
                std::process::id(),
                STAGES.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root)?;
            Ok(Self(root))
        }

        /// Where this test's stage goes: a directory of its own inside the one it owns.
        fn root(&self) -> PathBuf {
            self.0.join("stage")
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Remove a path that was moved out of a stage: the thing itself, a link not followed.
    fn remove(path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
            Ok(_) => fs::remove_file(path),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// A preset pair as the exporter writes it, laid out here from the file format and not
    /// through the checker's own reading of it.
    fn pair(state: &[u8], id: &[u8; 16]) -> (Vec<u8>, Vec<u8>) {
        let clap = (state.len() as u64).to_le_bytes().iter().chain(state).copied().collect();
        let mut vst = b"VST3\x01\0\0\0".to_vec();
        vst.extend(id.iter().flat_map(|b| format!("{b:02X}").into_bytes()));
        vst.extend_from_slice(&((48 + state.len()) as u64).to_le_bytes());
        vst.extend_from_slice(state);
        vst.extend_from_slice(b"List\x01\0\0\0Comp");
        vst.extend_from_slice(&48u64.to_le_bytes());
        vst.extend_from_slice(&(state.len() as u64).to_le_bytes());
        (clap, vst)
    }

    /// A whole stage of the electric bundle, as the bundler and the exporter leave it, with
    /// one preset in each class.
    fn stage(root: &Path) -> io::Result<()> {
        let name = ELECTRIC.name;
        let library = root.join(format!("{name}.vst3/Contents/{VST3_ARCH}"));
        fs::create_dir_all(&library)?;
        fs::write(root.join(format!("{name}.clap")), "the CLAP library")?;
        fs::write(library.join(format!("{name}.so")), "the VST3 library")?;
        for class in ELECTRIC.classes {
            let (clap, vst) = pair(b"{}", &class.vst3_id);
            let clap_dir = root.join("presets/clap").join(class.preset_dir);
            let vst_dir = root.join("presets/vst3").join(ELECTRIC.vendor).join(class.preset_dir);
            fs::create_dir_all(&clap_dir)?;
            fs::create_dir_all(&vst_dir)?;
            fs::write(clap_dir.join("One.clap-state"), clap)?;
            fs::write(vst_dir.join("One.vstpreset"), vst)?;
        }
        Ok(())
    }

    /// The checker must refuse the stage, and say `reason` first.
    fn refused(root: &Path, reason: &str) {
        let message = match check(root, &ELECTRIC) {
            Err(error) => error.to_string(),
            Ok(counted) => panic!("the stage passed with {counted:?}, wanted: {reason}"),
        };
        assert!(
            message.starts_with(reason),
            "wanted a message starting with {reason:?}, got: {message}"
        );
    }

    #[test]
    fn a_clean_stage_passes_and_counts_each_class() -> io::Result<()> {
        let work = Owned::fresh("clean")?;
        let root = work.root();
        stage(&root)?;
        let counted = check(&root, &ELECTRIC)?;
        let wanted: Vec<_> = ELECTRIC.classes.iter().map(|class| (class.name, 1)).collect();
        assert_eq!(counted, wanted);
        Ok(())
    }

    #[test]
    fn anything_missing_is_refused() -> io::Result<()> {
        let name = ELECTRIC.name;
        let guitar = ELECTRIC.classes[0].preset_dir;
        for (missing, reason) in [
            (format!("{name}.clap"), "cannot read"),
            (format!("{name}.vst3"), "cannot read"),
            (format!("{name}.vst3/Contents/{VST3_ARCH}/{name}.so"), "cannot read"),
            ("presets".to_string(), "cannot read"),
            ("presets/clap".to_string(), "cannot read"),
            (format!("presets/vst3/{}", ELECTRIC.vendor), "cannot read"),
            (format!("presets/clap/{guitar}"), "cannot read"),
            (format!("presets/clap/{guitar}/One.clap-state"), "no presets in"),
        ] {
            let work = Owned::fresh("removed")?;
            let root = work.root();
            stage(&root)?;
            remove(&root.join(&missing))?;
            refused(&root, reason);
        }
        Ok(())
    }

    #[test]
    fn anything_empty_or_unexpected_is_refused() -> io::Result<()> {
        let name = ELECTRIC.name;
        let guitar = ELECTRIC.classes[0].preset_dir;
        let library = format!("{name}.vst3/Contents/{VST3_ARCH}/{name}.so");
        // A plugin file emptied.
        for emptied in [format!("{name}.clap"), library.clone()] {
            let work = Owned::fresh("empty")?;
            let root = work.root();
            stage(&root)?;
            fs::write(root.join(&emptied), "")?;
            refused(&root, "empty file");
        }
        // A directory where none belongs, at the top level, in the bundle, in the tree, and
        // where the library itself belongs.
        for (stray, reason) in [
            ("left-over".to_string(), "unexpected entry in the stage"),
            (format!("{name}.vst3/Contents/x86_64-darwin"), "unexpected entry in the stage"),
            ("presets/au".to_string(), "unexpected entry in the stage"),
            (format!("presets/clap/{guitar}/backup"), "not a regular file"),
            (library, "unexpected entry in the stage"),
        ] {
            let work = Owned::fresh("stray")?;
            let root = work.root();
            stage(&root)?;
            let path = root.join(&stray);
            remove(&path)?;
            fs::create_dir(&path)?;
            refused(&root, reason);
        }
        // A file where none belongs, at the top level, in the bundle, beside the presets, and
        // where the vendor directory belongs.
        for (stray, reason) in [
            ("notes.txt".to_string(), "unexpected entry in the stage"),
            (format!("{name}.vst3/Contents/desktop.ini"), "unexpected entry in the stage"),
            (format!("presets/clap/{guitar}/readme.txt"), "unexpected preset"),
            (format!("presets/vst3/{}", ELECTRIC.vendor), "unexpected entry in the stage"),
        ] {
            let work = Owned::fresh("stray")?;
            let root = work.root();
            stage(&root)?;
            let path = root.join(&stray);
            remove(&path)?;
            fs::write(&path, "stray")?;
            refused(&root, reason);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_anywhere_in_the_stage_is_refused() -> io::Result<()> {
        let name = ELECTRIC.name;
        let (guitar, bass) = (ELECTRIC.classes[0].preset_dir, ELECTRIC.classes[1].preset_dir);
        for link_at in [
            format!("{name}.clap"),
            format!("{name}.vst3"),
            format!("{name}.vst3/Contents"),
            format!("{name}.vst3/Contents/{VST3_ARCH}"),
            format!("{name}.vst3/Contents/{VST3_ARCH}/{name}.so"),
            "presets".to_string(),
            "presets/clap".to_string(),
            "presets/vst3".to_string(),
            format!("presets/vst3/{}", ELECTRIC.vendor),
            format!("presets/clap/{guitar}"),
            format!("presets/clap/{guitar}/One.clap-state"),
            format!("presets/vst3/{}/{bass}/One.vstpreset", ELECTRIC.vendor),
        ] {
            // The real thing is moved out of the stage, into the directory the test owns, and
            // a link put in its place, so that a checker following links would find everything
            // in order and pass.
            let work = Owned::fresh("link")?;
            let root = work.root();
            stage(&root)?;
            let kept = work.path().join("kept");
            let path = root.join(&link_at);
            fs::rename(&path, &kept)?;
            std::os::unix::fs::symlink(&kept, &path)?;
            refused(&root, "symbolic link");
            // The same link left dangling.
            remove(&kept)?;
            refused(&root, "symbolic link");
        }
        // The stage itself reached through a link, by each spelling of its name.
        let work = Owned::fresh("linked")?;
        let root = work.root();
        stage(&root)?;
        let link = work.path().join("link");
        std::os::unix::fs::symlink(&root, &link)?;
        for spelled in [link.clone(), link.join(""), link.join(".")] {
            refused(&spelled, "symbolic link");
        }
        // And the clean control again, unchanged by any of that.
        check(&root, &ELECTRIC)?;
        Ok(())
    }
}
