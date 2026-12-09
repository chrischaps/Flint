//! Which package owns each crate (ADR 0136): every
//! `packages/<name>/package.toml`'s `[provides] crates`, read beside the
//! Cargo.tomls `cargo_parser` walks. The kernel's crates are `engine`'s,
//! listed in `packages/engine/package.toml` like any other package's.

use std::collections::BTreeMap;
use std::path::Path;

/// Workspace members no package owns, and why: the same list as
/// `flint-cli`'s package completeness test (`NO_PACKAGE_CRATES` in
/// `commands/package/owners.rs`).
pub const NO_PACKAGE_CRATES: &[(&str, &str)] = &[(
    "flint-arch-analyzer",
    "repo tooling no game links (ADR 0136 decision 7)",
)];

/// A workspace member under `launch/`: a game's launcher `flint build`
/// writes (#1562), gitignored, the game's and not the engine's.
pub fn is_launcher(rel_path: &str) -> bool {
    rel_path.starts_with("launch/")
}

/// Crate name to the names of the packages that list it, from every
/// `packages/*/package.toml`. A crate two manifests list keeps both, so
/// the test below can name the clash.
pub fn crate_owners(workspace_root: &Path) -> Result<BTreeMap<String, Vec<String>>, String> {
    let dir = workspace_root.join("packages");
    let mut manifests: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path().join("package.toml"))
        .filter(|p| p.is_file())
        .collect();
    manifests.sort();

    let mut owners: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for manifest in manifests {
        let text = std::fs::read_to_string(&manifest)
            .map_err(|e| format!("{}: {e}", manifest.display()))?;
        let parsed: toml::Value = text
            .parse()
            .map_err(|e| format!("{}: {e}", manifest.display()))?;
        let name = parsed
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            .ok_or_else(|| format!("{}: no [package] name", manifest.display()))?;
        let crates = parsed
            .get("provides")
            .and_then(|p| p.get("crates"))
            .and_then(|c| c.as_array())
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str());
        for krate in crates {
            owners
                .entry(krate.to_string())
                .or_default()
                .push(name.to_string());
        }
    }
    Ok(owners)
}

/// The one package that owns `krate`, if exactly one does.
pub fn owner_of(owners: &BTreeMap<String, Vec<String>>, krate: &str) -> Option<String> {
    match owners.get(krate).map(Vec::as_slice) {
        Some([one]) => Some(one.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cargo_parser;

    fn workspace_root() -> std::path::PathBuf {
        // tools/arch-analyzer -> the repo root
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root")
    }

    #[test]
    fn a_package_crate_and_a_kernel_crate_have_their_owners() {
        let owners = crate_owners(&workspace_root()).unwrap();
        assert_eq!(
            owner_of(&owners, "flint-physics").as_deref(),
            Some("physics")
        );
        assert_eq!(owner_of(&owners, "flint-ecs").as_deref(), Some("engine"));
    }

    /// Every workspace crate belongs to exactly one package, but the
    /// tooling `NO_PACKAGE_CRATES` names, which belongs to none.
    #[test]
    fn every_workspace_crate_belongs_to_one_package() {
        let root = workspace_root();
        let owners = crate_owners(&root).unwrap();
        let mut problems = Vec::new();
        for dir in cargo_parser::find_crate_dirs(&root) {
            let (meta, _) = cargo_parser::parse_crate(&root, &dir);
            if is_launcher(&meta.path) {
                continue;
            }
            let listed = owners.get(&meta.name).map(Vec::as_slice).unwrap_or(&[]);
            let exempt = NO_PACKAGE_CRATES.iter().any(|(n, _)| *n == meta.name);
            match (listed, exempt) {
                ([_], false) | ([], true) => {}
                ([], false) => problems.push(format!(
                    "{} ({}) belongs to no package: add it to one packages/<name>/package.toml's [provides] crates",
                    meta.name, meta.path
                )),
                (_, true) => problems.push(format!(
                    "{} is listed as no package's crate, and {:?} provide it",
                    meta.name, listed
                )),
                (many, false) => problems.push(format!(
                    "{} is provided by more than one package: {many:?}",
                    meta.name
                )),
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn launchers_are_told_by_their_path() {
        assert!(is_launcher("launch/kart"));
        assert!(!is_launcher("packages/physics/crates/flint-physics"));
    }
}
