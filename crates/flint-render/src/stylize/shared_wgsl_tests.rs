//! #1256's done-when, held: the styles' hash and value noise are
//! `noise.wgsl`'s, and the style mask and slot table are read only by
//! `mask_read.wgsl` and `mask_slot.wgsl`, which the built-in styles and the
//! user prelude (`custom/compose.rs`) include. Read from disk, so a new copy
//! in any file under `stylize/` is seen.

use std::path::Path;

/// Every `.wgsl` and `.rs` file under `src/stylize`, by file name and text.
#[allow(clippy::disallowed_methods)] // a test reading the crate's own source tree
fn stylize_files() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("stylize");
    let mut out = Vec::new();
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "wgsl" || e == "rs") {
                let name = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    out
}

fn wgsl_files() -> Vec<(String, String)> {
    stylize_files()
        .into_iter()
        .filter(|(name, _)| name.ends_with(".wgsl"))
        .collect()
}

/// The WGSL functions a file declares, with the text of each up to the next.
fn functions(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("fn ") {
            let name = rest.split('(').next().unwrap_or("").trim().to_string();
            out.push((name, String::new()));
        } else if let Some((_, body)) = out.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    out
}

/// Functions that are named for noise but aren't a hash or value noise of
/// their own, and why.
const NOT_COPIES: &[(&str, &str, &str)] = &[(
    "reveal.wgsl",
    "ragged_noise",
    "the reveal's edge is the tear's noise (../tear_mask.wgsl's fbm), the frame's, not a style's",
)];

#[test]
fn every_style_hashes_and_boils_with_the_one_noise() {
    let shared = [
        "fn flint_pcg(",
        "fn flint_unit(",
        "fn flint_hash1(",
        "fn flint_hash3(",
        "fn flint_vnoise(",
        "fn flint_hash(",
    ];
    let files = wgsl_files();
    for decl in shared {
        let found: Vec<&str> = files
            .iter()
            .filter(|(_, t)| t.lines().any(|l| l.trim_start().starts_with(decl)))
            .map(|(n, _)| n.as_str())
            .collect();
        assert_eq!(
            found,
            ["noise.wgsl"],
            "`{decl}` should be declared once, in noise.wgsl"
        );
    }
    for (file, text) in &files {
        if file == "noise.wgsl" {
            continue;
        }
        // A sin() hash reads differently GPU to GPU
        assert!(
            !text.contains("43758.5453"),
            "{file} hashes with sin(); use noise.wgsl's flint_hash1"
        );
        for (name, body) in functions(text) {
            let lower = name.to_lowercase();
            if !(lower.contains("hash") || lower.contains("noise") || lower.contains("pcg")) {
                continue;
            }
            if NOT_COPIES.iter().any(|(f, n, _)| f == file && *n == name) {
                continue;
            }
            // A style may name the shared noise under its own seed (watercolor's
            // `vnoise`): its body calls the shared one
            assert!(
                body.contains("flint_vnoise(") || body.contains("flint_hash"),
                "{file}: `fn {name}` is a hash or noise of its own; use noise.wgsl's \
                 (or add it to NOT_COPIES with the reason it keeps its own)"
            );
        }
    }
}

#[test]
fn the_mask_and_its_slots_are_read_in_one_place() {
    for (file, text) in stylize_files() {
        if file == "shared_wgsl_tests.rs" {
            continue;
        }
        if file != "mask_read.wgsl" {
            assert!(
                !text.contains("textureLoad(flint_mask_texture"),
                "{file} reads the style mask itself; use mask_read.wgsl's flint_mask_load / flint_mask_id"
            );
        }
        if file != "mask_slot.wgsl" {
            assert!(
                !text.contains("arrayLength(&flint_slots)"),
                "{file} reads the slot table itself; use mask_slot.wgsl's flint_slot"
            );
        }
        if !file.ends_with(".wgsl") {
            continue;
        }
        // Every mask a style binds is declared under the one name the
        // readers use
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with("//") || !t.contains("texture_2d<u32>") {
                continue;
            }
            let Some(var) = t.split("var ").nth(1) else {
                continue;
            };
            let name = var.split(':').next().unwrap().trim();
            assert!(
                !name.contains("mask") || name == "flint_mask_texture",
                "{file}: the style mask is bound as `{name}`; declare it `flint_mask_texture` and include mask_read.wgsl"
            );
        }
    }
}

/// One palette matcher (#320; the frame's since #1916, ADR 0143 decision
/// 1, which made the palette style's `ascii_and_palette_compile_one_matcher`
/// this): the prelude's `PALETTE` piece is `palette.wgsl` (ASCII's glyph
/// shader holds it once and whole, its package's test), and no file in the kernel or any
/// package declares its `pal_pick`, which a palette reader composes
/// instead (the palette-style package's own test holds its shader to it).
#[test]
fn the_palette_matcher_is_written_once() {
    use crate::palette::PALETTE_WGSL;
    let piece = super::prelude::PALETTE;
    assert!(std::ptr::eq(piece.text, PALETTE_WGSL));
    assert_eq!(piece.file, "../palette.wgsl");
    // ASCII's glyph shader holds it once and whole: the ascii package's
    // test since #1982 (`the_glyph_shader_holds_the_palette_matcher_once`)
    let mut files = wgsl_files();
    files.extend(package_wgsl_files());
    assert!(
        files
            .iter()
            .any(|(name, _)| name.starts_with("packages/palette-style/")),
        "the palette-style package's shader is read"
    );
    for (file, text) in &files {
        for (name, _) in functions(text) {
            assert!(
                !functions(PALETTE_WGSL).iter().any(|(n, _)| *n == name),
                "{file}: `fn {name}` is the frame's palette matcher's (src/palette.wgsl); \
                 compose `stylize::prelude::PALETTE` rather than copy it"
            );
        }
    }
}

/// The user prelude is the same text, not a copy that could drift.
#[test]
fn the_user_prelude_includes_the_shared_chunks() {
    let compose = include_str!("custom/compose.rs");
    for chunk in [
        "include_str!(\"../noise.wgsl\")",
        "include_str!(\"../mask_read.wgsl\")",
        "include_str!(\"../mask_slot.wgsl\")",
    ] {
        assert!(compose.contains(chunk), "custom/compose.rs should {chunk}");
    }
}

/// Every `.wgsl` under a package crate's `src/` (`packages/*/crates/*/src`),
/// by its path from the repository's root: where a style that left the
/// kernel keeps its shaders (#1915), and a render feature its own.
#[allow(clippy::disallowed_methods)] // a test reading the tree's own source
fn package_wgsl_files() -> Vec<(String, String)> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut out = Vec::new();
    let Ok(packages) = std::fs::read_dir(repo.join("packages")) else {
        return out;
    };
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    for package in packages.flatten() {
        if let Ok(crates) = std::fs::read_dir(package.path().join("crates")) {
            dirs.extend(crates.flatten().map(|c| c.path().join("src")));
        }
    }
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "wgsl") {
                let name = path
                    .strip_prefix(&repo)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    out
}

/// The functions a file declares that are no entry point (`@vertex`,
/// `@fragment` or `@compute` on the line before): what a piece gives the
/// shader it is composed into. A piece's entry points (the blit's
/// `vs_main` / `fs_main`) are every pass's own names, not the piece's.
fn helpers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut entry = false;
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("fn ") {
            if !entry {
                out.push(rest.split('(').next().unwrap_or("").trim().to_string());
            }
        }
        if !t.is_empty() {
            entry = ["@vertex", "@fragment", "@compute"]
                .iter()
                .any(|a| t.starts_with(a));
        }
    }
    out
}

/// A function in a package that has a piece's name but is not a pasted
/// piece, and why: each a render feature's own noise, in a module that
/// composes no style piece (`stylize::prelude` is the style frame's; a
/// render feature composes `wgsl::`, ADR 0141 section 7). An entry that no
/// longer declares its name fails, so the list can't outlive what it
/// excuses.
const OWN_NAMES: &[(&str, &str, &str)] = &[
    (
        "packages/ocean/crates/flint-ocean/src/render/ocean_shader.wgsl",
        "hash2",
        "the ocean's foam noise, which the tear's was ported from (tear_mask.wgsl \
         says so): the same text, kept with the water rather than composing the \
         tear's mask into a render feature",
    ),
    (
        "packages/ocean/crates/flint-ocean/src/render/ocean_shader.wgsl",
        "value_noise",
        "the ocean's foam noise, as hash2",
    ),
    (
        "packages/ocean/crates/flint-ocean/src/render/ocean_shader.wgsl",
        "fbm",
        "the ocean's foam noise, as hash2",
    ),
    (
        "packages/grass/crates/flint-grass/src/render/grass_compute.wgsl",
        "value_noise",
        "the grass's patches: its own value noise over its own `hash21`, another \
         function under the tear's name",
    ),
    (
        "packages/grass/crates/flint-grass/src/render/grass_render.wgsl",
        "value_noise",
        "the grass's patches, as in grass_compute.wgsl",
    ),
];

/// #1939's "written once", over the packages too: every function of the
/// frame's public prelude (`stylize::prelude`) is declared in its piece
/// alone, never pasted into a built-in style or a package's shader, which
/// composes the piece instead (`kit::Wgsl::compose`). Every name is held,
/// not only the `flint_*` ones: the tear's `tear_mask_at`, `hash2`,
/// `value_noise` and `fbm`, the style images' `img_*`, the palette's
/// `pal_*`. A piece's entry points are not its names ([`helpers`]).
#[test]
fn the_frame_prelude_is_written_once_in_the_kernel_and_every_package() {
    let mut files = wgsl_files();
    files.extend(package_wgsl_files());
    assert!(
        files
            .iter()
            .any(|(name, _)| name.starts_with("packages/invert/")),
        "the invert package's shader is read"
    );
    let held: Vec<(&str, String)> = super::prelude::ALL
        .iter()
        .flat_map(|piece| helpers(piece.text).into_iter().map(|n| (piece.file, n)))
        .collect();
    // Each kind of name is held, so a piece that stops being read fails here
    for name in [
        "flint_luma",
        "tear_mask_at",
        "hash2",
        "fbm",
        "img_read",
        "pal_pick",
    ] {
        assert!(
            held.iter().any(|(_, n)| n == name),
            "`{name}` is no prelude piece's"
        );
    }
    assert!(!held.iter().any(|(_, n)| n == "fs_main" || n == "vs_main"));
    for (piece, name) in &held {
        for (file, text) in &files {
            // The piece's own file (a kernel `stylize/` file by its name;
            // the `../` pieces live outside what is read)
            if file == piece {
                continue;
            }
            if !functions(text).iter().any(|(n, _)| n == name) {
                continue;
            }
            if OWN_NAMES.iter().any(|(f, n, _)| f == file && n == name) {
                continue;
            }
            panic!(
                "{file}: `fn {name}` is the frame's ({piece}); compose `stylize::prelude` \
                 rather than copy it (or add it to OWN_NAMES with the reason it is \
                 another function)"
            );
        }
    }
    for (file, name, _) in OWN_NAMES {
        let declared = files
            .iter()
            .any(|(f, text)| f == file && functions(text).iter().any(|(n, _)| n == name));
        assert!(
            declared,
            "OWN_NAMES excuses `fn {name}` in {file}, which no longer declares it"
        );
        assert!(
            held.iter().any(|(_, n)| n == name),
            "OWN_NAMES excuses `{name}`, which is no prelude piece's"
        );
    }
}

/// [`helpers`] leaves out entry points, whatever their attributes' form.
#[test]
fn a_pieces_entry_points_are_not_its_names() {
    let text = "fn a() {}\n@vertex\nfn vs_main() {}\n\n@fragment\n\nfn fs_main() {}\n\
                @compute @workgroup_size(8)\nfn cs() {}\nfn b() {}\n";
    assert_eq!(helpers(text), ["a", "b"]);
}
