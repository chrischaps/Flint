//! `flint bundle <game>` of a game whose manifest names schema layers
//! outside its root (#1521), by the real binary. `showcase_game` is the
//! case that found it: `schemas = ["../schemas", "../schemas/examples",
//! "schemas"]`, the engine beside the game rather than under it, packed
//! with none of them listed and 82 unknown archetypes.
//!
//! The fixture game names the engine's schemas by an absolute path, as
//! `flint init --engine path` writes them, and two layers of its own beside
//! it by `..`, the inner one listed first: a layer inside another must land
//! inside that one's place in the bundle whatever order the list gives.
//! There is no `bundle.toml`, so the manifest's list is the bundle's.

use flint_core::bundle::Bundle;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn engine_schemas() -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    std::fs::canonicalize(dir)
        .unwrap()
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A folder holding `game/` and, beside it, `shared/` (archetype `crate`)
/// and `shared/rooms/` (archetype `hut`, built on `crate`'s component).
fn workspace(tag: &str, schemas: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("flint-bundle-game-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir,
        "shared/components/stack.toml",
        "[component.stack]\ndescription = \"How high it is stacked\"\n\n\
         [component.stack.fields]\nlayers = { type = \"i32\", default = 1 }\n",
    );
    write(
        &dir,
        "shared/archetypes/crate.toml",
        "[archetype.crate]\ndescription = \"A crate\"\ncomponents = [\"transform\", \"stack\"]\n",
    );
    write(
        &dir,
        "shared/rooms/archetypes/hut.toml",
        "[archetype.hut]\ndescription = \"A hut\"\ncomponents = [\"transform\", \"stack\"]\n",
    );
    write(
        &dir,
        "game/flint.toml",
        &format!(
            "[project]\nid = \"yard\"\nschemas = {schemas}\nscene = \"levels/yard.scene.toml\"\n"
        ),
    );
    write(&dir, "game/schemas/components/.gitkeep", "");
    write(
        &dir,
        "game/levels/yard.scene.toml",
        "[scene]\nname = \"Yard\"\n\n\
         [entities.walker]\narchetype = \"character\"\n\n\
         [entities.box]\narchetype = \"crate\"\n[entities.box.stack]\nlayers = 3\n\n\
         [entities.shed]\narchetype = \"hut\"\n",
    );
    dir
}

fn flint(dir: &Path, args: &[&str]) -> Output {
    Command::new(FLINT)
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run flint")
}

fn ok(o: &Output) -> String {
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success(),
        "flint failed\nstdout:\n{out}\nstderr:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    out
}

#[test]
fn a_game_naming_layers_outside_its_root_packs_and_lists_them_in_order() {
    let schemas = format!(
        "[\"{}\", \"../shared/rooms\", \"../shared\", \"schemas\"]",
        engine_schemas()
    );
    let dir = workspace("outside", &schemas);
    let said = ok(&flint(&dir.join("game"), &["bundle", "."]));
    // Each outside layer says where it went
    assert!(said.contains("packed at engine/schemas"), "{said}");
    assert!(
        said.contains("schemas ../shared packed at external/1"),
        "{said}"
    );

    let bundle =
        Bundle::parse(std::fs::read(dir.join("game/dist/yard.flintpack")).unwrap()).unwrap();
    let listed = &bundle.manifest.schemas;
    // The engine first, its packages after it (#1332), then the two layers
    // in the manifest's order, the inner one inside the outer's place, then
    // the game's own (empty, so not listed)
    assert_eq!(listed[0], "engine/schemas", "{listed:?}");
    let packages = &listed[1..listed.len() - 2];
    assert!(!packages.is_empty(), "{listed:?}");
    assert!(
        packages
            .iter()
            .all(|p| p.starts_with("engine/packages/") && p.ends_with("/schemas")),
        "{listed:?}"
    );
    assert_eq!(
        listed[listed.len() - 2..],
        ["external/1/rooms", "external/1"]
    );

    let files: Vec<&str> = bundle.files().map(|(p, _)| p).collect();
    for packed in [
        "engine/schemas/archetypes/character.toml",
        "external/1/components/stack.toml",
        "external/1/archetypes/crate.toml",
        "external/1/rooms/archetypes/hut.toml",
        "levels/yard.scene.toml",
    ] {
        assert!(files.contains(&packed), "{packed} not packed: {files:?}");
    }
    // Nothing is packed by its spelling on the disk
    assert!(!files.iter().any(|f| f.contains("..")), "{files:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_layer_outside_the_game_that_isnt_there_refuses_the_bundle() {
    let schemas = format!("[\"{}\", \"../nowhere\", \"schemas\"]", engine_schemas());
    let dir = workspace("missing", &schemas);
    let out = flint(&dir.join("game"), &["bundle", ".", "--dry-run"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    // The manifest reader may refuse it first; either way the layer is named
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("nowhere"), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The game that found it: the engine beside it, named `../schemas` and
/// `../schemas/examples`. Its bundle lists both, in that order, with the
/// engine's packages after the engine's, and its check passes (it reported
/// 82 unknown archetypes before).
#[test]
fn the_showcase_game_bundles_with_the_engine_and_examples_layers() {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = flint(&engine, &["--json", "bundle", "showcase_game", "--dry-run"]);
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    ok(&out);
    for said in [
        "schemas ../schemas packed at engine/schemas",
        "schemas ../schemas/examples packed at engine/schemas/examples",
    ] {
        assert!(stderr.contains(said), "{said}: {stderr}");
    }
    // The listed order, from the line the packer says
    let line = stderr
        .lines()
        .find(|l| l.starts_with("showcase_game: starts"))
        .unwrap_or_else(|| panic!("{stderr}"));
    let listed: Vec<&str> = line
        .split("; schemas ")
        .nth(1)
        .unwrap()
        .split(", ")
        .collect();
    assert_eq!(listed.first(), Some(&"engine/schemas"), "{line}");
    assert_eq!(
        listed[listed.len() - 2..],
        ["engine/schemas/examples", "schemas"],
        "{line}"
    );
    assert!(
        listed[1..listed.len() - 2]
            .iter()
            .all(|s| s.starts_with("engine/packages/")),
        "{line}"
    );
}
