//! #2185's done-when, with the real binary, in a `flint init` game shaped
//! like FlintKart: a kart prefab placed by `[prefabs.player]`, a component
//! of the game's own, a HUD script that loads its UI document.
//!
//! - `describe --files` lists the scene and the prefab, and `player_body`
//!   shows a `collider` owned by `physics`, written in the prefab, placed
//!   by `[prefabs.player]`.
//! - Every component, table and function a file names is an entry of the
//!   engine part of the document, or marked the game's own.
//! - The script's `load_ui("ui/race.ui.toml")` is in its `reaches[]`.
//! - A component of a left-out package, and a collider with no rigidbody,
//!   carry `flint check`'s words.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("describe_files_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn flint(dir: &Path, args: &[&str]) -> Output {
    Command::new(FLINT)
        .args(args)
        .current_dir(dir)
        .output()
        .expect("flint runs")
}

fn said(o: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn json(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", said(o)))
}

fn write(game: &Path, file: &str, text: &str) {
    let path = game.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const PREFAB: &str = "[prefab]\nname = \"kart\"\n\n\
[entities.body]\n\n\
[entities.body.transform]\nposition = [0, 0, 0]\n\n\
[entities.body.rigidbody]\nbody_type = \"dynamic\"\n\n\
[entities.body.collider]\nshape = \"box\"\nsize = [1.0, 0.5, 2.0]\n\n\
[entities.body.kart_state]\nspeed = 0.0\n\n\
[entities.wheel]\nparent = \"body\"\n\n\
[entities.wheel.transform]\nposition = [0.5, 0, 1]\n";

const SCENE: &str = "[scene]\nname = \"track\"\n\n\
[entities.crate]\n\n\
[entities.crate.transform]\nposition = [3, 0, 0]\n\n\
[entities.crate.collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n\n\
[entities.race]\n\n\
[entities.race.script]\nsource = \"race.rhai\"\n\n\
[prefabs.player]\ntemplate = \"kart\"\nprefix = \"player\"\n\n\
[prefabs.player.overrides.body.kart_state]\nspeed = 2.0\n";

/// A walk game with a kart prefab, a track scene placing it, a component
/// of its own and a script that loads a UI document.
fn game(name: &str) -> PathBuf {
    let dir = scratch(name);
    let o = flint(&dir, &["init", "game"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    write(&game, "prefabs/kart.prefab.toml", PREFAB);
    write(&game, "scenes/track.scene.toml", SCENE);
    write(
        &game,
        "schemas/components/kart_state.toml",
        "[component.kart_state]\ndescription = \"the kart's own\"\n\n\
         [component.kart_state.fields]\nspeed = { type = \"f32\", default = 0.0 }\n",
    );
    write(
        &game,
        "scripts/race.rhai",
        "fn on_init() {\n    let hud = load_ui(\"ui/race.ui.toml\");\n}\n",
    );
    write(
        &game,
        "ui/race.ui.toml",
        "[ui]\nstyle = \"race.style.toml\"\n\n[elements.lap]\ntype = \"text\"\ntext = \"Lap 1\"\n",
    );
    write(&game, "ui/race.style.toml", "[styles]\n");
    game
}

fn file<'a>(doc: &'a Value, path: &str) -> &'a Value {
    doc["project"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
        .unwrap_or_else(|| panic!("no {path} in files[]"))
}

fn entity<'a>(file: &'a Value, name: &str) -> &'a Value {
    file["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {}", file["path"]))
}

fn component<'a>(entity: &'a Value, name: &str) -> &'a Value {
    entity["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no {name} on {}", entity["name"]))
}

#[test]
fn a_prefab_made_collider_is_physics_written_in_the_prefab_and_placed_by_its_instance() {
    let game = game("kart");
    let o = flint(&game, &["--json", "describe", "--files"]);
    assert!(o.status.success(), "{}", said(&o));
    let doc = json(&o);
    let project = &doc["project"];
    assert_eq!(project["id"], "game");
    assert!(project["counts"]["scene"].as_u64().unwrap() >= 2);
    assert_eq!(project["counts"]["prefab"], 1);
    assert_eq!(file(&doc, "flint.toml")["kind"], "manifest");
    assert_eq!(
        file(&doc, "schemas/components/kart_state.toml")["kind"],
        "schema"
    );
    assert_eq!(file(&doc, "ui/race.ui.toml")["kind"], "ui");

    let track = file(&doc, "scenes/track.scene.toml");
    assert_eq!(track["kind"], "scene");
    let body = entity(track, "player_body");
    assert_eq!(body["prefab"]["instance"], "player");
    assert_eq!(body["prefab"]["template"], "kart");
    assert_eq!(body["prefab"]["entity"], "body");
    assert_eq!(body["prefab"]["file"], "prefabs/kart.prefab.toml");
    let collider = component(body, "collider");
    assert_eq!(collider["package"], "physics");
    assert_eq!(collider["own"], false);
    assert_eq!(
        collider["written"],
        serde_json::json!([{ "by": "template", "file": "prefabs/kart.prefab.toml", "line": 12 }])
    );
    assert!(
        collider.get("values").is_none(),
        "--files carries no values"
    );
    // The override is written in the scene, after the template
    let kart = component(body, "kart_state");
    assert_eq!(kart["own"], true);
    assert_eq!(kart["package"], Value::Null);
    assert_eq!(kart["schema"], "schemas/components/kart_state.toml");
    let written: Vec<(&str, &str)> = kart["written"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["by"].as_str().unwrap(), w["file"].as_str().unwrap()))
        .collect();
    assert_eq!(
        written,
        [
            ("template", "prefabs/kart.prefab.toml"),
            ("override", "scenes/track.scene.toml")
        ]
    );
    assert_eq!(entity(track, "player_wheel")["parent"], "player_body");
    // The prefab placed and the script attached
    let reaches = track["reaches"].as_array().unwrap();
    assert!(reaches.iter().any(|r| r["kind"] == "prefab"
        && r["by"] == "prefabs.player"
        && r["path"] == "prefabs/kart.prefab.toml"));
    assert!(reaches.iter().any(|r| r["kind"] == "script"
        && r["name"] == "race.rhai"
        && r["path"] == "scripts/race.rhai"));
    // The prefab file is described as itself, its own entity names
    let prefab = file(&doc, "prefabs/kart.prefab.toml");
    assert_eq!(
        component(entity(prefab, "body"), "collider")["package"],
        "physics"
    );

    // The script's UI document
    let race = file(&doc, "scripts/race.rhai");
    assert!(
        race["reaches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "ui"
                && r["name"] == "ui/race.ui.toml"
                && r["path"] == "ui/race.ui.toml"
                && r["line"] == 2),
        "{:#}",
        race["reaches"]
    );
    assert!(race["calls"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "load_ui" && c["module"] == "ui" && c["package"] == "engine"));

    assert_eq!(unresolved(&doc), Vec::<String>::new());
}

/// Each component, archetype, table and function a file names, against
/// the engine part: an entry of `packages[]` that lists it, of
/// `script_modules[]` and `script_api[]`, or the game's own.
fn unresolved(doc: &Value) -> Vec<String> {
    let lists = |section: &str, key: &str| -> BTreeSet<String> {
        doc[section]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e[key].as_str().map(str::to_string))
            .collect()
    };
    let modules = lists("script_modules", "name");
    let functions = lists("script_api", "name");
    let provides = |package: &str, list: &str, item: &str| {
        doc["packages"].as_array().unwrap().iter().any(|p| {
            p["name"] == package
                && p[list]
                    .as_array()
                    .is_some_and(|l| l.iter().any(|i| i == item))
        })
    };
    let mut out = Vec::new();
    let owned = |what: &str, v: &Value, list: &str, out: &mut Vec<String>| {
        let name = v["name"].as_str().unwrap_or("?");
        match v["package"].as_str() {
            _ if v["format"] == true => {}
            Some(p) if provides(p, list, name) => {}
            Some(p) => out.push(format!("{what} {name}: `{p}` doesn't list it")),
            None if v["own"] == true => {}
            None => out.push(format!("{what} {name}: no owner and not the game's own")),
        }
    };
    for f in doc["project"]["files"].as_array().unwrap() {
        let path = f["path"].as_str().unwrap();
        for t in f["tables"].as_array().into_iter().flatten() {
            owned(&format!("{path}: table"), t, "scene_tables", &mut out);
        }
        for e in f["entities"].as_array().into_iter().flatten() {
            if !e["archetype"].is_null() {
                owned(
                    &format!("{path}: archetype"),
                    &e["archetype"],
                    "archetypes",
                    &mut out,
                );
            }
            for c in e["components"].as_array().into_iter().flatten() {
                owned(&format!("{path}: component"), c, "components", &mut out);
            }
        }
        for c in f["calls"].as_array().into_iter().flatten() {
            let (name, module) = (c["name"].as_str().unwrap(), c["module"].as_str().unwrap());
            if !functions.contains(name) {
                out.push(format!("{path}: call {name}: not in script_api[]"));
            }
            if !modules.contains(module) {
                out.push(format!("{path}: call {name}: no module {module}"));
            }
            if !c["package"]
                .as_str()
                .is_some_and(|p| provides(p, "script_modules", module))
            {
                out.push(format!(
                    "{path}: call {name}: {} doesn't list {module}",
                    c["package"]
                ));
            }
        }
    }
    out
}

/// A component of a package `[packages]` leaves out, and a schema's scene
/// rule, are flagged on the component in the words `flint check` prints.
#[test]
fn a_left_out_packages_component_and_a_broken_scene_rule_carry_flint_checks_words() {
    let game = game("flags");
    write(
        &game,
        "scenes/grove.scene.toml",
        "[scene]\nname = \"grove\"\n\n[entities.oak.transform]\nposition = [0.0, 0.0, 0.0]\n\n\
         [entities.oak.living_prop]\nlineage_seed = 3\n\n\
         [entities.birch.transform]\nposition = [2.0, 0.0, 0.0]\n\n\
         [entities.birch.living_prop]\nlineage_seed = 4\n",
    );
    let o = flint(&game, &["--json", "describe", "--files"]);
    assert!(o.status.success(), "{}", said(&o));
    let doc = json(&o);
    // `living` is a feature package the game doesn't list
    let left_out = doc["project"]["packages"]["left_out"].as_array().unwrap();
    assert!(left_out.iter().any(|p| p == "living"), "{left_out:?}");

    let checked = json(&flint(&game, &["--json", "check"]));
    let says = |entity: &str, component: &str| -> Vec<String> {
        checked["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["entity"] == entity && d["component"] == component)
            .map(|d| d["message"].as_str().unwrap().to_string())
            .collect()
    };
    let flags = |file_path: &str, e: &str, c: &str| -> Vec<(String, String)> {
        component(entity(file(&doc, file_path), e), c)["flags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["code"].as_str().unwrap().to_string(),
                    f["message"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };

    let living = flags("scenes/grove.scene.toml", "oak", "living_prop");
    assert!(
        living.iter().any(|(code, _)| code == "unlisted-package"),
        "{living:?}"
    );
    let check_living = says("birch", "living_prop");
    assert!(!check_living.is_empty(), "{checked:#}");
    for (_, message) in &living {
        assert!(
            check_living.contains(message),
            "{message} not in {check_living:?}"
        );
    }

    // `flint check` folds the two props into one line on the first by name
    // and names the other; each carries the flag (#2228)
    let folded: Vec<&Value> = checked["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "unlisted-package" && d["component"] == "living_prop")
        .collect();
    assert_eq!(folded.len(), 1, "{checked:#}");
    assert_eq!(folded[0]["entity"], "birch");
    assert_eq!(folded[0]["others"], serde_json::json!(["oak"]));
    let birch = flags("scenes/grove.scene.toml", "birch", "living_prop");
    assert_eq!(birch, living, "both props carry the one line");

    let crate_collider = flags("scenes/track.scene.toml", "crate", "collider");
    assert!(
        crate_collider
            .iter()
            .any(|(_, m)| m.contains("a collider with no rigidbody collides with nothing")),
        "{crate_collider:?}"
    );
    let check_crate = says("crate", "collider");
    for (_, message) in &crate_collider {
        assert!(
            check_crate.contains(message),
            "{message} not in {check_crate:?}"
        );
    }
    // The kart's collider has its rigidbody: no flag
    assert!(flags("scenes/track.scene.toml", "player_body", "collider").is_empty());
}

/// `--file` gives that file in full, with each component's values as the
/// loaded scene holds them (the override laid over the template), and the
/// others as path, kind and counts. A path that isn't the project's fails.
#[test]
fn one_file_in_full_has_the_loaded_values() {
    let game = game("one");
    let o = flint(
        &game,
        &["--json", "describe", "--file", "scenes/track.scene.toml"],
    );
    assert!(o.status.success(), "{}", said(&o));
    let doc = json(&o);
    let track = file(&doc, "scenes/track.scene.toml");
    let body = entity(track, "player_body");
    assert_eq!(component(body, "kart_state")["values"]["speed"], 2.0);
    assert_eq!(component(body, "collider")["values"]["shape"], "box");
    let prefab = file(&doc, "prefabs/kart.prefab.toml");
    assert!(prefab.get("entities").is_none());
    assert_eq!(prefab["counts"]["entities"], 2);

    // The text names each component's owner and where it is written
    let text = String::from_utf8_lossy(
        &flint(&game, &["describe", "--file", "scenes/track.scene.toml"]).stdout,
    )
    .into_owned();
    assert!(
        text.contains("player_body (from [prefabs.player])"),
        "{text}"
    );
    assert!(
        text.lines().any(|l| l.contains("collider")
            && l.contains("physics")
            && l.contains("prefabs/kart.prefab.toml:12")),
        "{text}"
    );

    let o = flint(&game, &["describe", "--file", "scenes/nowhere.scene.toml"]);
    assert!(!o.status.success());
    assert!(
        said(&o).contains("not a file of the project"),
        "{}",
        said(&o)
    );
}

/// #2214's done-when in small: `--files=map` lists every file `--files`
/// lists, with the same kind and counts, and no entities, calls or tables;
/// its `reaches[]` names each file once, with how many times, so two
/// instances of one prefab are one edge. `--file` still gives one in full.
#[test]
fn the_map_is_every_file_with_its_counts_and_the_files_it_reaches() {
    let game = game("map");
    // A second kart from the same template: one edge, two times
    let scene = format!("{SCENE}\n[prefabs.rival]\ntemplate = \"kart\"\nprefix = \"rival\"\n");
    write(&game, "scenes/track.scene.toml", &scene);

    let o = flint(&game, &["--json", "describe", "--files=map"]);
    assert!(o.status.success(), "{}", said(&o));
    let map = json(&o);
    let o = flint(&game, &["--json", "describe", "--files"]);
    assert!(o.status.success(), "{}", said(&o));
    let detail = json(&o);
    assert_eq!(map["project"]["form"], "map");
    assert_eq!(detail["project"]["form"], "detail");

    let files = |doc: &Value| doc["project"]["files"].as_array().unwrap().clone();
    assert_eq!(files(&map).len(), files(&detail).len());
    for (m, d) in files(&map).iter().zip(files(&detail).iter()) {
        assert_eq!(m["path"], d["path"]);
        assert_eq!(m["kind"], d["kind"]);
        assert_eq!(m["counts"], d["counts"], "{}", m["path"]);
        for key in ["entities", "tables", "calls", "declares", "flags"] {
            assert!(m.get(key).is_none(), "{} has {key}", m["path"]);
        }
        let keys: BTreeSet<&str> = m.as_object().unwrap().keys().map(String::as_str).collect();
        assert!(
            keys.is_subset(&BTreeSet::from(["path", "kind", "counts", "reaches"])),
            "{keys:?}"
        );
    }

    let track = file(&map, "scenes/track.scene.toml");
    assert_eq!(track["counts"]["entities"], 6, "{track:#}");
    let reaches = track["reaches"].as_array().unwrap();
    let karts: Vec<&Value> = reaches.iter().filter(|r| r["kind"] == "prefab").collect();
    assert_eq!(karts.len(), 1, "{reaches:#?}");
    assert_eq!(karts[0]["name"], "kart");
    assert_eq!(karts[0]["path"], "prefabs/kart.prefab.toml");
    assert_eq!(karts[0]["times"], 2);
    assert!(
        reaches
            .iter()
            .any(|r| r["kind"] == "script" && r["path"] == "scripts/race.rhai" && r["times"] == 1),
        "{reaches:#?}"
    );
    let hud = file(&map, "scripts/race.rhai");
    assert!(
        hud["reaches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "ui" && r["path"] == "ui/race.ui.toml"),
        "{hud:#}"
    );

    // Lighter than the detail, and `--file` still gives one file in full
    let size = |v: &Value| serde_json::to_string(v).unwrap().len();
    assert!(size(&map) < size(&detail));
    let o = flint(
        &game,
        &["--json", "describe", "--file", "scenes/track.scene.toml"],
    );
    let one = json(&o);
    assert_eq!(one["project"]["form"], "one");
    let body = entity(file(&one, "scenes/track.scene.toml"), "rival_body");
    assert_eq!(component(body, "collider")["values"]["shape"], "box");

    // `map` only with `=`: a bare word after `--files` is not its value
    let o = flint(&game, &["describe", "--files", "map"]);
    assert!(!o.status.success(), "{}", said(&o));
}
