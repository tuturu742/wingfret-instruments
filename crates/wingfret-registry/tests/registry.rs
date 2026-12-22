use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use wingfret_registry::{PACKAGED, PLANNED};

fn check_component(name: &str) {
    assert!(!name.is_empty() && name == name.trim() && !name.ends_with('.'), "{name:?}");
    assert!(name.bytes().all(|c| c.is_ascii_alphanumeric() || b" ._-".contains(&c)), "{name:?}");
}

#[test]
fn packaged_and_reserved_identities_are_disjoint() {
    let mut packages = HashSet::new();
    let mut bundles = HashSet::new();
    let mut names = HashSet::new();
    let mut clap = HashSet::new();
    let mut vst3 = HashSet::new();
    let mut dirs = HashSet::new();
    for b in PACKAGED.iter().chain(PLANNED) {
        check_component(b.name);
        check_component(b.vendor);
        assert!(packages.insert(b.package.to_ascii_lowercase()), "{}", b.package);
        assert!(bundles.insert(b.name.to_ascii_lowercase()), "{}", b.name);
        assert!(!b.classes.is_empty());
        for c in b.classes {
            check_component(c.name);
            check_component(c.preset_dir);
            assert!(names.insert(c.name.to_ascii_lowercase()), "{}", c.name);
            assert!(c.clap_id.starts_with("io.github.wingfret."));
            assert!(clap.insert(c.clap_id.to_ascii_lowercase()), "{}", c.clap_id);
            assert!(vst3.insert(c.vst3_id), "{}", c.name);
            assert!(c.state_version > 0);
            // CLAP has no vendor directory, so uniqueness here also covers VST3.
            assert!(dirs.insert(c.preset_dir.to_ascii_lowercase()), "{}", c.preset_dir);
        }
    }
}

#[test]
fn bundler_and_workspace_plugins_match_packaged_bundles() {
    let config: toml::Table = include_str!("../../../bundler.toml").parse().unwrap();
    let configured: BTreeMap<_, _> =
        config.iter().map(|(pkg, table)| (pkg.as_str(), table["name"].as_str().unwrap())).collect();
    let expected: BTreeMap<_, _> = PACKAGED.iter().map(|b| (b.package, b.name)).collect();
    assert_eq!(configured, expected);

    let mut plugins = HashSet::new();
    for entry in Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().read_dir().unwrap() {
        let path = entry.unwrap().path().join("Cargo.toml");
        if !path.is_file() {
            continue;
        }
        let manifest: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
        let types = manifest
            .get("lib")
            .and_then(|lib| lib.get("crate-type"))
            .and_then(toml::Value::as_array);
        if types.is_some_and(|ts| ts.iter().any(|t| t.as_str() == Some("cdylib"))) {
            plugins.insert(manifest["package"]["name"].as_str().unwrap().to_owned());
        }
    }
    assert_eq!(plugins, PACKAGED.iter().map(|b| b.package.to_owned()).collect());
}
