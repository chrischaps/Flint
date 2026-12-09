//! Every `SceneRenderer` a host builds has the run's render features
//! (ADR 0141 section 11, #1736, #1785).
//!
//! A host is any crate but flint-render, which knows no package: the
//! player, the command line, the editors' host and the packages' own tools.
//! Each place outside a test that builds a renderer must make the features
//! from the package list where it builds it: `RenderFeatures::from_points`
//! or `with_own` (the CLI's points), or the registry's `render_features()`
//! (the player's), each given the project's `[packages]` (#1801). The
//! editors build theirs through
//! `flint_viewer::host::Gpu::scene_renderer`, which adds them for every
//! editor, so a call to it needs nothing. A new construction without them
//! fails here, naming its file and line.

#![allow(clippy::disallowed_methods)] // a test: walks the repository's sources off the disk

use std::path::{Path, PathBuf};

/// What a construction's neighbourhood names when it has the run's features.
const MAKES_THEM: [&str; 3] = [
    "RenderFeatures::from_points",
    "RenderFeatures::with_own",
    "render_features()",
];

/// How far after the call its `RendererConfig` may run.
const AFTER: usize = 30;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every `src/` directory of a crate but flint-render's.
fn host_sources() -> Vec<PathBuf> {
    let root = repo();
    let mut crates: Vec<PathBuf> = std::fs::read_dir(root.join("crates"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    for package in std::fs::read_dir(root.join("packages")).unwrap() {
        let dir = package.unwrap().path().join("crates");
        if dir.is_dir() {
            crates.extend(std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()));
        }
    }
    crates
        .into_iter()
        .filter(|c| c.file_name().is_some_and(|n| n != "flint-render"))
        .map(|c| c.join("src"))
        .filter(|src| src.is_dir())
        .collect()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            // A `tests/` module directory is a test's
            if name != "tests" {
                rust_files(&path, out);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            out.push(path);
        }
    }
}

/// `text`'s lines with each `#[cfg(test)]` module's body blanked, so a
/// test's renderer isn't held to the rule.
fn outside_tests(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let opens_test_mod = lines[i].trim() == "#[cfg(test)]"
            && lines
                .get(i + 1)
                .is_some_and(|l| l.trim_start().starts_with("mod ") && l.trim_end().ends_with('{'));
        if !opens_test_mod {
            out.push(lines[i].to_string());
            i += 1;
            continue;
        }
        let mut depth = 0i32;
        let mut j = i + 1;
        while j < lines.len() {
            depth += lines[j].matches('{').count() as i32 - lines[j].matches('}').count() as i32;
            out.push(String::new());
            j += 1;
            if depth <= 0 {
                break;
            }
        }
        out.push(String::new());
        i = j;
    }
    out
}

#[test]
fn every_renderer_a_host_builds_has_the_runs_features() {
    let mut files = Vec::new();
    for src in host_sources() {
        rust_files(&src, &mut files);
    }
    files.sort();
    let mut held = Vec::new();
    let mut without = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        if !text.contains("SceneRenderer::new") {
            continue;
        }
        let lines = outside_tests(&text);
        for (at, line) in lines.iter().enumerate() {
            if !(line.contains("SceneRenderer::new(")
                || line.contains("SceneRenderer::new_headless("))
            {
                continue;
            }
            // From the function the call is in to the end of its config
            let start = (0..=at)
                .rev()
                .find(|&k| lines[k].trim_start().contains("fn "))
                .unwrap_or(0);
            let end = (at + AFTER).min(lines.len());
            let near = lines[start..end].join("\n");
            let place = format!(
                "{}:{}",
                file.strip_prefix(repo()).unwrap_or(file).display(),
                at + 1
            )
            .replace('\\', "/");
            if MAKES_THEM.iter().any(|m| near.contains(m)) {
                held.push(place);
            } else {
                without.push(place);
            }
        }
    }
    println!(
        "renderers built with the run's features:\n  {}",
        held.join("\n  ")
    );
    assert!(
        without.is_empty(),
        "these build a SceneRenderer without the run's render features: make them with \
         `RenderFeatures::with_own(points, host, own)` (or `from_points`), or build through \
         `flint_viewer::host::Gpu::scene_renderer` (#1785):\n  {}",
        without.join("\n  ")
    );
    // The scan finds the hosts it is about: the player's window and
    // offscreen renderer, `flint render`'s still and stage, the editors'
    // host and living's strip
    for host in [
        "flint-player/src/player_app/init.rs",
        "flint-player/src/player_app/offscreen.rs",
        "flint-cli/src/commands/render_still.rs",
        "flint-cli/src/commands/render_stage.rs",
        "flint-viewer/src/host.rs",
        "flint-living/src/cli/strip.rs",
    ] {
        assert!(
            held.iter().any(|p| p.contains(host)),
            "the scan missed {host}: {held:?}"
        );
    }
}

/// The scan's test-module rule: a renderer in a `#[cfg(test)] mod` is a
/// test's, and one after it is held again.
#[test]
fn a_test_modules_renderer_is_left_out_of_the_scan() {
    let text = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        SceneRenderer::new(x);\n    }\n}\nfn b() { SceneRenderer::new(y); }\n";
    let lines = outside_tests(text);
    assert_eq!(lines.len(), text.lines().count());
    assert!(!lines[4].contains("SceneRenderer"));
    assert!(lines[7].contains("SceneRenderer::new(y)"));
}
