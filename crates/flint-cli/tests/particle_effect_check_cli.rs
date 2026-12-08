//! `flint check` loads the particle effect files a project ships (#1724),
//! found while building Murmuration: three `*.particles.toml` that failed at
//! run time (`size = 0.06`, #1723) passed `checked 1 scene and 18 files: no
//! problems`, and their exhibits drew nothing.
//!
//! - A broken effect a scene can see is a `bad-effect` on the file, saying
//!   what the loader said, once however many scenes see it.
//! - A `particle_effect` naming it is a `missing-asset` at the entity, with
//!   the search; one naming a good effect says nothing.
//! - A folder's check loads the effect files no scene sees too; a scene's
//!   check loads the ones it sees.
//! - Mended, the project passes.
//!
//! The engine's own schemas, so the test follows the real `particle_effect`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// Two lanterns and an ember: the ember is good, the lantern's effect is
/// Murmuration's mistake.
const GARDEN: &str = r#"[scene]
name = "Garden"

[entities.north_lantern.transform]
position = [0.0, 0.0, 0.0]

[entities.north_lantern.particle_effect]
effect = "lantern"

[entities.south_lantern.transform]
position = [0.0, 0.0, 4.0]

[entities.south_lantern.particle_effect]
effect = "lantern"

[entities.ember.transform]
position = [2.0, 0.0, 0.0]

[entities.ember.particle_effect]
effect = "ember"
"#;

/// The pool sees the same lantern file from the same folder.
const POOL: &str = r#"[scene]
name = "Pool"

[entities.float.transform]
position = [0.0, 0.0, 0.0]

[entities.float.particle_effect]
effect = "lantern"
"#;

const EMBER: &str = r#"name = "ember"

[[emitters]]
name = "glow"
emission_rate = 12.0
lifetime = [0.5, 1.0]
size = { start = [0.06, 0.06], end = [0.0, 0.0] }
"#;

/// `size` a word: the whole file refused. Murmuration's own mistake was a
/// scalar `size = 0.06`, which #1723 made a size, so it no longer breaks.
const LANTERN_BROKEN: &str = r#"name = "lantern"

[[emitters]]
name = "flame"
emission_rate = 20.0
lifetime = [0.5, 1.0]
size = "small"
"#;

const LANTERN: &str = r#"name = "lantern"

[[emitters]]
name = "flame"
emission_rate = 20.0
lifetime = [0.5, 1.0]
size = [0.06, 0.06]
"#;

/// A file no scene sees (no `particles/` folder of a scene holds it).
const DRAFT_BROKEN: &str = "name = \"draft\"\n\n[[emitters]]\nname = \"a\"\nemision_rate = 4.0\n";

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("particle_effect_check_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .canonicalize()
        .unwrap();
    let schemas = schemas.to_string_lossy().replace('\\', "/");
    let schemas = schemas.trim_start_matches("//?/");
    let manifest = format!("[project]\nid = \"garden\"\nschemas = ['{schemas}']\n");
    for (path, text) in [("flint.toml", manifest.as_str())].iter().chain(files) {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    dir
}

fn broken(name: &str) -> PathBuf {
    project(
        name,
        &[
            ("scenes/garden.scene.toml", GARDEN),
            ("scenes/pool.scene.toml", POOL),
            ("scenes/particles/ember.particles.toml", EMBER),
            ("scenes/particles/lantern.particles.toml", LANTERN_BROKEN),
            ("drafts/draft.particles.toml", DRAFT_BROKEN),
        ],
    )
}

fn flint(dir: &Path, args: &[&str]) -> Output {
    Command::new(FLINT)
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run flint")
}

fn json(o: &Output) -> serde_json::Value {
    let text = String::from_utf8_lossy(&o.stdout);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("not one JSON document ({e}):\n{text}"))
}

fn diagnostics(doc: &serde_json::Value) -> Vec<serde_json::Value> {
    doc["diagnostics"].as_array().unwrap().clone()
}

/// (file, message) of every `bad-effect`.
fn bad_effects(doc: &serde_json::Value) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = diagnostics(doc)
        .iter()
        .filter(|d| d["code"] == "bad-effect")
        .map(|d| {
            let s = |key: &str| d[key].as_str().unwrap_or("").to_string();
            (s("file"), s("message"))
        })
        .collect();
    found.sort();
    found
}

/// (entity, file) of every `missing-asset` at a `particle_effect.effect`.
fn effect_misses(doc: &serde_json::Value) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = diagnostics(doc)
        .iter()
        .filter(|d| {
            d["code"] == "missing-asset"
                && d["component"] == "particle_effect"
                && d["field"] == "effect"
        })
        .map(|d| {
            let s = |key: &str| d[key].as_str().unwrap_or("").to_string();
            (s("entity"), s("file"))
        })
        .collect();
    found.sort();
    found
}

#[test]
fn a_folder_with_a_broken_effect_fails_naming_the_file_and_the_problem() {
    let dir = broken("folder");
    let o = flint(&dir, &["--json", "check"]);
    let doc = json(&o);
    assert_eq!(o.status.code(), Some(1), "{doc:#}");

    // Each broken file once, though two scenes see the lantern, and the
    // draft no scene sees as well
    let bad = bad_effects(&doc);
    let files: Vec<&str> = bad.iter().map(|(file, _)| file.as_str()).collect();
    assert_eq!(
        files,
        [
            "drafts/draft.particles.toml",
            "scenes/particles/lantern.particles.toml"
        ],
        "{doc:#}"
    );
    // The loader's own words, without the path in front of them
    let (_, lantern) = &bad[1];
    assert!(
        lantern.contains("did not match any variant") || lantern.contains("size"),
        "{lantern}"
    );
    assert!(!lantern.contains("lantern.particles.toml"), "{lantern}");
    assert!(bad[0].1.contains("emision_rate"), "{}", bad[0].1);

    // Every entity naming it, at the entity; the ember passes
    assert_eq!(
        effect_misses(&doc),
        [
            ("float".into(), "scenes/pool.scene.toml".into()),
            ("north_lantern".into(), "scenes/garden.scene.toml".into()),
            ("south_lantern".into(), "scenes/garden.scene.toml".into()),
        ],
        "{doc:#}"
    );
    let miss = diagnostics(&doc)
        .into_iter()
        .find(|d| d["entity"] == "north_lantern")
        .unwrap();
    assert_eq!(miss["severity"], "error");
    let message = miss["message"].as_str().unwrap();
    assert!(
        message.contains("scenes/particles/lantern.particles.toml, which does not load"),
        "{message}"
    );
    let tried: Vec<&str> = miss["tried"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert_eq!(
        tried.last(),
        Some(&"scenes/particles/lantern.particles.toml"),
        "{miss:#}"
    );
    assert!(
        !diagnostics(&doc).iter().any(|d| d["entity"] == "ember"),
        "{doc:#}"
    );
}

#[test]
fn the_text_names_the_file_and_the_problem() {
    let dir = broken("text");
    let o = flint(&dir, &["check"]);
    let text = String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n");
    assert_eq!(o.status.code(), Some(1), "{text}");
    assert!(
        text.contains("scenes/particles/lantern.particles.toml: 1 error"),
        "{text}"
    );
    assert!(text.contains("error[bad-effect]"), "{text}");
    assert!(
        text.contains("error[missing-asset] entity 'north_lantern' particle_effect.effect"),
        "{text}"
    );
}

#[test]
fn a_scenes_check_loads_the_effects_it_sees() {
    let dir = broken("scene");
    let o = flint(&dir, &["--json", "check", "scenes/garden.scene.toml"]);
    let doc = json(&o);
    assert_eq!(o.status.code(), Some(1), "{doc:#}");
    let bad = bad_effects(&doc);
    let files: Vec<&str> = bad.iter().map(|(file, _)| file.as_str()).collect();
    // The draft is no scene's to see
    assert_eq!(
        files,
        ["scenes/particles/lantern.particles.toml"],
        "{doc:#}"
    );
    assert_eq!(effect_misses(&doc).len(), 2, "{doc:#}");
}

#[test]
fn validate_names_the_entity_too() {
    let dir = broken("validate");
    let o = flint(
        &dir,
        &["validate", "scenes/pool.scene.toml", "--format", "json"],
    );
    let doc = json(&o);
    assert_eq!(o.status.code(), Some(1), "{doc:#}");
    assert_eq!(
        effect_misses(&doc),
        [("float".into(), "scenes/pool.scene.toml".into())],
        "{doc:#}"
    );
}

#[test]
fn mended_the_project_passes() {
    let dir = project(
        "mended",
        &[
            ("scenes/garden.scene.toml", GARDEN),
            ("scenes/pool.scene.toml", POOL),
            ("scenes/particles/ember.particles.toml", EMBER),
            ("scenes/particles/lantern.particles.toml", LANTERN),
        ],
    );
    let o = flint(&dir, &["--json", "check"]);
    let doc = json(&o);
    assert_eq!(o.status.code(), Some(0), "{doc:#}");
    assert!(bad_effects(&doc).is_empty(), "{doc:#}");
    assert!(effect_misses(&doc).is_empty(), "{doc:#}");
}

/// #1845: an effect that isn't TOML is said once, by the effects pass,
/// though the reference pass reads the file for the names in it too.
#[test]
fn an_effect_that_does_not_parse_is_one_bad_effect() {
    let dir = project(
        "unparsed",
        &[
            ("scenes/garden.scene.toml", GARDEN),
            ("scenes/particles/ember.particles.toml", EMBER),
            (
                "scenes/particles/lantern.particles.toml",
                "[emitters\nname = 1",
            ),
        ],
    );
    let doc = json(&flint(&dir, &["--json", "check"]));
    let on_lantern: Vec<String> = diagnostics(&doc)
        .iter()
        .filter(|d| d["file"] == "scenes/particles/lantern.particles.toml")
        .map(|d| d["code"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(on_lantern, ["bad-effect"], "{doc:#}");
}
