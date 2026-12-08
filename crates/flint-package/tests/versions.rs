//! The engine API version is `flint-package`'s Cargo version, and a
//! package's crates carry the kernel's version, not their own (#2116).
//!
//! ADR 0137: the Package API's "version is the engine API version", which
//! the kernel's manifest states as `api`. ADR 0145 section 1: a package's
//! version is its `package.toml`'s alone, so its crates stay
//! `version.workspace = true` and a package release changes nothing outside
//! its folder (no crate's Cargo version moves, so neither does
//! `Cargo.lock`). A kernel release moves `api` and `[workspace.package]
//! version` together; either edited alone fails here.

#![allow(clippy::disallowed_methods)] // a test: reads the repository's manifests off the disk

use flint_core::package::{Packages, Tier};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn packages() -> Packages {
    let read = Packages::read(&repo().join("packages"));
    assert!(!read.failed(), "{:#?}", read.problems);
    read
}

#[test]
fn the_kernels_api_is_flint_packages_version() {
    // Not `packages()`: an `api` edited alone also puts it outside every
    // package's `engine` range, which is a problem of the read; the number
    // is still there, and this test's message is the one to see
    let read = Packages::read(&repo().join("packages"));
    let kernel = read
        .packages
        .iter()
        .find(|p| p.tier == Tier::Kernel)
        .expect("a kernel manifest");
    let api = kernel.api.as_deref().expect("the kernel states `api`");
    assert_eq!(
        api,
        env!("CARGO_PKG_VERSION"),
        "{} says `api = \"{api}\"`, and flint-package is {} (Cargo.toml's \
         [workspace.package] version): the engine API version is the Package API's \
         version (ADR 0137), so a kernel release moves both together",
        kernel.file.display(),
        env!("CARGO_PKG_VERSION"),
    );
}

/// Where a package's crate is: under its package's `crates/`, else (the
/// kernel's) under the root's.
fn crate_dir(package_dir: &Path, name: &str) -> Option<PathBuf> {
    [
        package_dir.join("crates").join(name),
        repo().join("crates").join(name),
    ]
    .into_iter()
    .find(|d| d.join("Cargo.toml").is_file())
}

#[test]
fn every_package_crate_takes_the_workspace_version() {
    let read = packages();
    let mut checked = 0;
    let mut wrong = Vec::new();
    for p in &read.packages {
        for name in &p.provides.crates {
            let dir = crate_dir(p.dir(), name)
                .unwrap_or_else(|| panic!("{}: no folder for its crate `{name}`", p.name));
            let file = dir.join("Cargo.toml");
            let text = std::fs::read_to_string(&file).unwrap();
            let doc: toml::Table = text.parse().unwrap();
            let version = doc.get("package").and_then(|t| t.get("version")).cloned();
            let inherits = version
                .as_ref()
                .and_then(|v| v.as_table())
                .and_then(|t| t.get("workspace"))
                .and_then(|w| w.as_bool())
                == Some(true);
            if !inherits {
                wrong.push(format!(
                    "{} (package `{}`): version is {}",
                    file.display(),
                    p.name,
                    version.map_or("missing".to_string(), |v| v.to_string())
                ));
            }
            checked += 1;
        }
    }
    assert!(
        checked > 50,
        "only {checked} crates found: is the walk right?"
    );
    assert!(
        wrong.is_empty(),
        "a package's version is its package.toml's alone (ADR 0145 section 1), so its \
         crates are `version.workspace = true`:\n  {}",
        wrong.join("\n  ")
    );
}
