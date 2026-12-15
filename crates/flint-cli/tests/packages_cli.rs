//! #1334's done-when, with the real binary: `[packages]` in a project made
//! by `flint init` decides which packages' schemas and script modules it
//! has, and a scene or script that uses a package it leaves out names the
//! line to add.
//!
//! - A scene with a `living_prop` in a project that lists no `living`
//!   fails `flint check` with exit 1 and a hint holding `living = "*"`.
//! - There, `flint schema` lists no `living_prop` and `flint script api`
//!   no `living` module.
//! - `flint package used` on the Woozy Grove reports `living` and
//!   `procgen`, and `--write` lists them.
//! - With no `[packages]` key, everything is as before.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("packages_cli")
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

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn said(o: &Output) -> String {
    format!(
        "{}\n{}",
        stdout(o),
        String::from_utf8_lossy(&o.stderr).into_owned()
    )
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_str(&stdout(o)).unwrap_or_else(|e| panic!("{e}: {}", said(o)))
}

/// A `flint init` walk project with a grove scene of one living prop, and
/// a script that tunes it.
fn game(name: &str) -> PathBuf {
    let dir = scratch(name);
    let o = flint(&dir, &["init", "game"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    std::fs::write(
        game.join("scenes/grove.scene.toml"),
        "[scene]\nname = \"grove\"\n\n[entities.oak.transform]\nposition = [0.0, 0.0, 0.0]\n\n\
         [entities.oak.living_prop]\nlineage_seed = 3\n",
    )
    .unwrap();
    std::fs::write(
        game.join("scripts/tune.rhai"),
        "fn on_update() {\n    remove_wooze_zone(\"storm\");\n}\n",
    )
    .unwrap();
    game
}

fn set_packages(game: &Path, lines: &str) {
    let file = game.join("flint.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let at = text.find("[packages]").expect("init writes [packages]");
    std::fs::write(&file, format!("{}[packages]\n{lines}", &text[..at])).unwrap();
}

fn remove_packages(game: &Path) {
    let file = game.join("flint.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let at = text.find("[packages]").unwrap();
    std::fs::write(&file, &text[..at]).unwrap();
}

/// Every diagnostic of a `flint check --json` with `code`.
fn with_code<'a>(doc: &'a serde_json::Value, code: &str) -> Vec<&'a serde_json::Value> {
    doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == code)
        .collect()
}

#[test]
fn a_scene_using_an_unlisted_package_names_the_line_to_add() {
    let game = game("unlisted");
    // init's list names no feature package
    let o = flint(&game, &["check", "scenes/grove.scene.toml"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    let text = stdout(&o);
    assert!(text.contains("error[unlisted-package]"), "{text}");
    assert!(text.contains("living = \"*\""), "{text}");

    let o = flint(&game, &["check", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    let doc = json(&o);
    let unlisted = with_code(&doc, "unlisted-package");
    let prop = unlisted
        .iter()
        .find(|d| d["component"] == "living_prop")
        .unwrap_or_else(|| panic!("{doc:#}"));
    assert_eq!(prop["entity"], "oak");
    assert_eq!(prop["file"], "scenes/grove.scene.toml");
    assert_eq!(prop["severity"], "error");
    assert!(prop["hint"]
        .as_str()
        .unwrap()
        .starts_with("add `living = \"*\"` under [packages] in "));
    // The script's call of a living-package function, at its line
    let call = unlisted
        .iter()
        .find(|d| d["file"] == "scripts/tune.rhai")
        .unwrap_or_else(|| panic!("{doc:#}"));
    assert_eq!(call["line"], 2);
    assert!(call["message"]
        .as_str()
        .unwrap()
        .contains("`remove_wooze_zone`"));
    let o = flint(&game, &["script", "check", "scripts/tune.rhai"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    assert!(stdout(&o).contains("unlisted-package"), "{}", said(&o));

    // Listing it: the prop and the call are the package's again
    set_packages(&game, "living = \"*\"\n");
    let doc = json(&flint(&game, &["check", "--json"]));
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");
    assert!(with_code(&doc, "unknown-component").is_empty(), "{doc:#}");
}

#[test]
fn a_left_out_package_has_no_schemas_and_no_script_module() {
    let game = game("left_out");
    let components = |game: &Path| -> Vec<String> {
        let doc = json(&flint(game, &["schema", "--list", "--json"]));
        doc["components"]
            .as_array()
            .unwrap_or_else(|| panic!("{doc:#}"))
            .iter()
            .map(|c| {
                c.as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| c["name"].as_str().unwrap().to_string())
            })
            .collect()
    };
    let modules = |game: &Path| -> Vec<String> {
        let doc = json(&flint(game, &["script", "api", "--json"]));
        let mut out: Vec<String> = doc["functions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["module"].as_str().map(str::to_string))
            .collect();
        out.dedup();
        out
    };

    let listed = components(&game);
    assert!(!listed.iter().any(|c| c == "living_prop"), "{listed:?}");
    assert!(!listed.iter().any(|c| c == "music_session"), "{listed:?}");
    assert!(listed.iter().any(|c| c == "transform"), "{listed:?}");
    let api = modules(&game);
    assert!(
        !api.iter().any(|m| m == "living" || m == "wooze"),
        "{api:?}"
    );
    let doc = json(&flint(&game, &["script", "api", "--json"]));
    let left_out: Vec<&str> = doc["left_out"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["package"].as_str().unwrap())
        .collect();
    assert!(left_out.contains(&"living"), "{doc}");
    let text = stdout(&flint(&game, &["script", "api"]));
    assert!(
        text.contains("[packages] leaves their packages out"),
        "{text}"
    );

    // Listed, they are back
    set_packages(&game, "living = \"*\"\n");
    assert!(components(&game).iter().any(|c| c == "living_prop"));
    assert!(modules(&game).iter().any(|m| m == "living"));
    assert!(!components(&game).iter().any(|c| c == "music_session"));

    // No key at all: every package, as before #1334
    remove_packages(&game);
    let all = components(&game);
    assert!(all.iter().any(|c| c == "living_prop"), "{all:?}");
    assert!(all.iter().any(|c| c == "music_session"), "{all:?}");
    let doc = json(&flint(
        &game,
        &["check", "scenes/grove.scene.toml", "--json"],
    ));
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");
}

#[test]
fn a_mistake_in_the_list_is_named_with_the_nearest_package() {
    let game = game("mistake");
    set_packages(&game, "livng = \"*\"\n");
    let o = flint(&game, &["check", "--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    let doc = json(&o);
    let bad = with_code(&doc, "bad-manifest");
    assert_eq!(bad.len(), 1, "{doc:#}");
    assert_eq!(bad[0]["field"], "packages.livng");
    assert_eq!(bad[0]["hint"], "did you mean `living`?");
    // The scene's warning is the error's knock-on, and says so (#2147):
    // never the hint to pass --schemas, which `[project] schemas` makes
    // wrong here
    let none = with_code(&doc, "no-schemas");
    assert!(!none.is_empty(), "{doc:#}");
    for d in none {
        let message = d["message"].as_str().unwrap();
        assert!(
            message.contains("flint.toml's [packages] doesn't resolve"),
            "{message}"
        );
        let hint = d["hint"].as_str().unwrap();
        assert!(
            hint.contains("bad-manifest") && !hint.contains("--schemas"),
            "{hint}"
        );
    }
    // Every command that reads schemas stops on it, saying the line
    let o = flint(&game, &["schema", "--list"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(said(&o).contains("packages.livng"), "{}", said(&o));

    set_packages(&game, "living = true\n");
    let o = flint(&game, &["check"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(said(&o).contains("not `true`"), "{}", said(&o));
}

/// The Woozy Grove's frozen copy, in a project of its own.
fn grove(name: &str) -> PathBuf {
    let dir = scratch(name);
    let o = flint(&dir, &["init", "game", "--template", "blank"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    let from = repo().join("tests/fixtures/scenes/woozy_grove");
    let to = game.join("scenes/woozy_grove");
    std::fs::create_dir_all(to.join("specs")).unwrap();
    std::fs::copy(
        from.join("woozy_grove.scene.toml"),
        to.join("woozy_grove.scene.toml"),
    )
    .unwrap();
    for spec in std::fs::read_dir(from.join("specs")).unwrap() {
        let spec = spec.unwrap().path();
        std::fs::copy(&spec, to.join("specs").join(spec.file_name().unwrap())).unwrap();
    }
    game
}

#[test]
fn package_used_on_the_woozy_grove_reports_living_and_procgen() {
    let game = grove("used");
    let o = flint(&game, &["package", "used", "--json"]);
    assert!(o.status.success(), "{}", said(&o));
    let doc = json(&o);
    let names: Vec<&str> = doc["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    // Its bodies are the physics package's (#1617), its walker
    // first-person's (#1618), its ink contour's (#1955), its paint
    // Kuwahara's (#1957)
    assert_eq!(
        names,
        [
            "contour",
            "first-person",
            "kuwahara",
            "physics",
            "procgen",
            "living"
        ],
        "{doc:#}"
    );
    assert_eq!(
        doc["lines"],
        serde_json::json!([
            "contour = \"*\"",
            "first-person = \"*\"",
            "kuwahara = \"*\"",
            "physics = \"*\"",
            "procgen = \"*\"",
            "living = \"*\""
        ])
    );
    let text = stdout(&flint(&game, &["package", "used"]));
    assert!(
        text.contains("components living_prop, shallow_wooze in scenes/woozy_grove/"),
        "{text}"
    );
    assert!(text.contains("required by living"), "{text}");
    assert!(text.contains("living = \"*\""), "{text}");

    // Unlisted, the grove fails the check; `--write` lists what it uses
    let o = flint(
        &game,
        &["check", "scenes/woozy_grove/woozy_grove.scene.toml"],
    );
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    assert!(stdout(&o).contains("unlisted-package"), "{}", said(&o));
    let o = flint(&game, &["package", "used", "--write"]);
    assert!(o.status.success(), "{}", said(&o));
    let manifest = std::fs::read_to_string(game.join("flint.toml")).unwrap();
    assert!(
        manifest.contains(
            "[packages]\ncontour = \"*\"\nfirst-person = \"*\"\nkuwahara = \"*\"\nphysics = \"*\"\nprocgen = \"*\"\nliving = \"*\"\n"
        ),
        "{manifest}"
    );
    // init's comment above the table is kept
    assert!(
        manifest.contains("flint package used --write"),
        "{manifest}"
    );
    let doc = json(&flint(
        &game,
        &[
            "check",
            "scenes/woozy_grove/woozy_grove.scene.toml",
            "--json",
        ],
    ));
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");
}

/// #1578's render box: `flint render` of the Woozy Grove in a project with
/// `procgen = false` makes nothing from a spec (no `[procgen]` load line, no
/// grown prop) and builds no living subsystem, as the player does: each
/// prop is drawn as a still model and living's left-out line is said once.
/// Before, a capture had no `[packages]` and grew the whole grove.
#[test]
fn render_of_a_project_that_leaves_procgen_out_makes_no_spec_asset() {
    let game = grove("render_off");
    set_packages(&game, "procgen = false\n");
    let o = flint(
        &game,
        &[
            "render",
            "scenes/woozy_grove/woozy_grove.scene.toml",
            "-o",
            "grove.png",
            "--width",
            "160",
            "--height",
            "90",
            "--report",
            "json",
        ],
    );
    let stderr = String::from_utf8_lossy(&o.stderr);
    if !o.status.success() && stderr.contains("headless render context") {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    }
    assert!(o.status.success(), "{}", said(&o));
    assert!(
        !stderr.lines().any(|l| l.contains("[procgen] ")),
        "no spec is made: {stderr}"
    );
    let left_out: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("[living] [packages] in flint.toml leaves out `living`"))
        .collect();
    assert_eq!(left_out.len(), 1, "{stderr}");
    let doc = json(&o);
    let still = doc["still_props"].as_array().expect("still_props");
    assert_eq!(still.len(), 38, "every prop stands still: {doc:#}");
}

/// #1801's done-when: the stock `flint` makes render features and the view
/// composer only for the packages a project lets in. A `flint init --template
/// 2d` project leaves `panels` out, so its scene with a `[panels]` page draws
/// as one view, byte for byte the scene without the table, in a still and in
/// a moment of a run; the same project with panels listed draws the page.
#[test]
fn a_project_that_leaves_panels_out_draws_its_page_as_one_view() {
    let dir = scratch("panels_out");
    let o = flint(&dir, &["init", "flat", "--template", "2d"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("flat");
    let manifest = std::fs::read_to_string(game.join("flint.toml")).unwrap();
    assert!(manifest.contains("panels = false"), "{manifest}");
    let main = std::fs::read_to_string(game.join("scenes/main.scene.toml")).unwrap();
    std::fs::write(
        game.join("scenes/paged.scene.toml"),
        format!(
            "{main}\n[panels]\ngutter = 12\n\n\
             [panels.panel.left]\nrect = [0.0, 0.0, 0.5, 1.0]\n\n\
             [panels.panel.right]\nrect = [0.5, 0.0, 0.5, 1.0]\n"
        ),
    )
    .unwrap();

    // `flint check` and the picture agree: the table is the left-out package's
    let doc = json(&flint(
        &game,
        &["check", "scenes/paged.scene.toml", "--json"],
    ));
    assert!(
        with_code(&doc, "unlisted-package")
            .iter()
            .any(|d| d["table"] == "panels"),
        "{doc:#}"
    );

    let draw = |scene: &str, out: &str, extra: &[&str]| -> Option<Vec<u8>> {
        let mut args = vec![
            "render", scene, "-o", out, "--width", "160", "--height", "90",
        ];
        args.extend(extra);
        let o = flint(&game, &args);
        let stderr = String::from_utf8_lossy(&o.stderr);
        if !o.status.success() && stderr.contains("headless render context") {
            flint_render::gpu_select::skip_without_gpu("no GPU adapter");
            return None;
        }
        assert!(o.status.success(), "{}", said(&o));
        Some(std::fs::read(game.join(out)).unwrap())
    };
    for (name, extra) in [("still", &[][..]), ("moment", &["--time", "0.5"][..])] {
        let Some(plain) = draw("scenes/main.scene.toml", &format!("{name}-main.png"), extra) else {
            return;
        };
        let paged = draw(
            "scenes/paged.scene.toml",
            &format!("{name}-paged.png"),
            extra,
        )
        .unwrap();
        assert!(
            plain == paged,
            "{name}: a left-out panels package draws no page"
        );
    }

    // Listed, the same table lays the frame out as a page
    let listed = manifest.replace("panels = false", "panels = \"*\"");
    std::fs::write(game.join("flint.toml"), listed).unwrap();
    let plain = draw("scenes/main.scene.toml", "listed-main.png", &[]).unwrap();
    let paged = draw("scenes/paged.scene.toml", "listed-paged.png", &[]).unwrap();
    assert!(plain != paged, "with panels listed the page is drawn");
}

/// #1536's done-when: on a project whose files name no procgen spec, `flint
/// package used` names `procgen = false` as a line to add, never
/// `debug-hud`, and `--write` writes no `= false` line.
#[test]
fn package_used_names_procgen_to_leave_out_where_no_file_names_a_spec() {
    let dir = scratch("leave_out");
    let o = flint(&dir, &["init", "game", "--template", "blank"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");

    let o = flint(&game, &["package", "used", "--json"]);
    assert!(o.status.success(), "{}", said(&o));
    let doc = json(&o);
    // Its ground is a body: physics is the one package used (#1617)
    assert_eq!(
        doc["lines"],
        serde_json::json!(["physics = \"*\""]),
        "{doc:#}"
    );
    // The blank template animates nothing (#1620), has no emitters (#1622),
    // poses nothing (#1621) and has no terrain (#1623), player (#1618) or
    // sprite (#1665), so animation, first-person, flipbook, particles, rig,
    // sprite and terrain are named
    assert_eq!(
        doc["leave_out"],
        serde_json::json!([
            { "name": "animation", "line": "animation = false" },
            { "name": "ascii", "line": "ascii = false" },
            { "name": "audio", "line": "audio = false" },
            { "name": "contour", "line": "contour = false" },
            { "name": "display-bloom", "line": "display-bloom = false" },
            { "name": "first-person", "line": "first-person = false" },
            { "name": "flipbook", "line": "flipbook = false" },
            { "name": "grass", "line": "grass = false" },
            { "name": "invert", "line": "invert = false" },
            { "name": "kuwahara", "line": "kuwahara = false" },
            { "name": "ocean", "line": "ocean = false" },
            { "name": "palette-style", "line": "palette-style = false" },
            { "name": "panels", "line": "panels = false" },
            { "name": "particles", "line": "particles = false" },
            { "name": "pencil", "line": "pencil = false" },
            { "name": "procgen", "line": "procgen = false" },
            { "name": "reality", "line": "reality = false" },
            { "name": "rig", "line": "rig = false" },
            { "name": "sprite", "line": "sprite = false" },
            { "name": "terrain", "line": "terrain = false" },
            { "name": "user-styles", "line": "user-styles = false" },
            { "name": "watercolor", "line": "watercolor = false" }
        ]),
        "{doc:#}"
    );

    let text = stdout(&flint(&game, &["package", "used"]));
    assert!(
        text.contains(
            "[packages]\nphysics = \"*\"\nanimation = false   # nothing scanned uses it\n"
        ) && text.contains("\nprocgen = false   # nothing scanned uses it\n"),
        "{text}"
    );
    assert!(!text.contains("debug-hud"), "{text}");

    // `--write` names the line and leaves it out of the file
    let o = flint(&game, &["package", "used", "--write"]);
    assert!(o.status.success(), "{}", said(&o));
    assert!(
        stdout(&o).contains("not written, under [packages]:\nanimation = false"),
        "{}",
        said(&o)
    );
    let manifest = std::fs::read_to_string(game.join("flint.toml")).unwrap();
    assert!(!manifest.contains("procgen = false"), "{manifest}");

    // Added by hand, the line is kept and nothing more is named
    set_packages(
        &game,
        "procgen = false\nanimation = false\nflipbook = false\nparticles = false\n\
         rig = false\nterrain = false\ngrass = false\nfirst-person = false\naudio = false\n\
         panels = false\nocean = false\nsprite = false\ninvert = false\npalette-style = false\ncontour = false\nkuwahara = false\ndisplay-bloom = false\nreality = false\nwatercolor = false\npencil = false\nascii = false\nuser-styles = false\n",
    );
    let doc = json(&flint(&game, &["package", "used", "--json"]));
    assert_eq!(doc["leave_out"], serde_json::json!([]), "{doc:#}");
    let o = flint(&game, &["build", "--dry-run"]);
    assert!(o.status.success(), "{}", said(&o));
    assert!(
        stdout(&o).contains(
            "left out  animation, ascii, audio, contour, display-bloom, first-person, flipbook, grass, invert, kuwahara, ocean, palette-style, panels, \
             particles, pencil, procgen, reality, rig, sprite, terrain, user-styles, watercolor, ai, cave, flight, living, music, rig-2d, trail, vehicle"
        ),
        "{}",
        said(&o)
    );
}

/// #1335's first done-when: in a project listing only `procgen`, `flint
/// build --dry-run` prints a cargo command with `--no-default-features`
/// and none of `living` or `music`, and builds nothing.
#[test]
fn build_dry_run_for_procgen_alone_leaves_the_feature_packages_out() {
    let game = game("build_procgen");
    set_packages(&game, "procgen = \"*\"\n");
    let o = flint(&game, &["build", "--dry-run"]);
    assert!(o.status.success(), "{}", said(&o));
    let text = stdout(&o);
    let commands: Vec<&str> = text.lines().filter(|l| l.starts_with("cargo ")).collect();
    assert_eq!(commands.len(), 1, "{text}");
    let line = commands[0];
    assert!(
        line.starts_with("cargo build -p flint-player -p flint-cli"),
        "{line}"
    );
    assert!(line.contains(" --no-default-features "), "{line}");
    assert!(line.contains("flint-player/procgen"), "{line}");
    for left_out in ["living", "music"] {
        assert!(!line.contains(left_out), "{left_out}: {line}");
    }
    assert!(
        text.contains("left out  ai, cave, flight, living, music, rig-2d"),
        "{text}"
    );
    assert!(text.contains("--dry-run built nothing"), "{text}");

    let doc = json(&flint(&game, &["build", "--dry-run", "--json"]));
    assert_eq!(doc["dry_run"], true);
    assert_eq!(doc["commands"][0], line);
    let packages: Vec<&str> = doc["features"]["flint-player"]["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert_eq!(
        packages,
        [
            "animation",
            "ascii",
            "audio",
            "contour",
            "debug-hud",
            "display-bloom",
            "first-person",
            "flipbook",
            "grass",
            "invert",
            "kuwahara",
            "ocean",
            "palette-style",
            "panels",
            "particles",
            "pencil",
            "physics",
            "procgen",
            "reality",
            "rig",
            "sprite",
            "terrain",
            "user-styles",
            "watercolor"
        ],
        "{doc:#}"
    );
    // The launcher (#1552): the kernel, then the packages with a part in
    // the player (debug-hud, animation, flipbook, panels, particles, rig,
    // sprite and terrain are standard: in unless set false)
    assert_eq!(
        doc["launcher"]["packages"],
        serde_json::json!([
            "engine",
            "animation",
            "ascii",
            "audio",
            "contour",
            "debug-hud",
            "display-bloom",
            "first-person",
            "flipbook",
            "grass",
            "invert",
            "kuwahara",
            "ocean",
            "palette-style",
            "panels",
            "particles",
            "pencil",
            "physics",
            "procgen",
            "reality",
            "rig",
            "sprite",
            "terrain",
            "user-styles",
            "watercolor"
        ]),
        "{doc:#}"
    );
    for bin in ["flint-player", "flint"] {
        let path = doc["binaries"][bin].as_str().unwrap();
        assert!(path.contains("/debug/"), "{bin}: {path}");
    }
}

/// #1537: `flint build --web --dry-run` in a project that leaves procgen out
/// (Float's and Kandinski's list) prints one trunk command in the site's
/// profile with only the listed packages' player features, names what the
/// player lacks, lands in a folder of its own, and builds nothing; with no
/// list it is every package in `web-player`.
#[test]
fn build_web_dry_run_builds_the_web_player_from_the_list() {
    let game = game("build_web");
    set_packages(&game, "procgen = false\n");
    let o = flint(&game, &["build", "--web", "--dry-run"]);
    assert!(o.status.success(), "{}", said(&o));
    let text = stdout(&o);
    let commands: Vec<&str> = text.lines().filter(|l| l.starts_with("trunk ")).collect();
    assert_eq!(commands.len(), 1, "{text}");
    let line = commands[0];
    assert!(
        line.starts_with(
            "trunk build --release --cargo-profile web-release --no-default-features --features "
        ),
        "{line}"
    );
    let features = line
        .split(" --features ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap();
    let features: Vec<&str> = features.split(',').collect();
    for out in ["procgen", "living", "music"] {
        assert!(!features.contains(&out), "{out}: {line}");
    }
    for kept in ["physics", "debug-hud", "frame-history", "sound"] {
        assert!(features.contains(&kept), "{kept}: {line}");
    }
    assert!(
        text.contains("left out  procgen, ai, cave, flight, living, music, rig-2d, trail, vehicle"),
        "{text}"
    );
    assert!(text.contains("--dry-run built nothing"), "{text}");
    assert!(!text.contains("cargo build"), "no desktop build: {text}");

    let doc = json(&flint(&game, &["build", "--web", "--dry-run", "--json"]));
    assert_eq!(doc["web"], true);
    assert_eq!(doc["dry_run"], true);
    assert_eq!(doc["commands"][0], line);
    assert_eq!(doc["every_package"], false);
    let lacks: Vec<&str> = doc["lacks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        lacks,
        ["procgen", "cave", "flight", "living", "music", "rig-2d", "trail", "vehicle"],
        "ai has no part in the player, so the player never lacks it"
    );
    let dist = doc["dist"].as_str().unwrap();
    assert!(dist.contains("/web-player-"), "{dist}");

    // The same list twice is the same folder; no list is the plain one
    let again = json(&flint(&game, &["build", "--web", "--dry-run", "--json"]));
    assert_eq!(again["dist"], doc["dist"]);
    remove_packages(&game);
    let every = json(&flint(&game, &["build", "--web", "--dry-run", "--json"]));
    assert_eq!(every["every_package"], true, "{every}");
    assert!(
        every["dist"].as_str().unwrap().ends_with("/web-player"),
        "{every}"
    );
}

/// #1552's done-when: a project that lists only `procgen` (its standard
/// package set false) is planned a player whose launcher holds only that
/// package, after the kernel, and the plan says so in its text and JSON.
#[test]
fn build_dry_run_names_a_launcher_holding_only_the_listed_package() {
    let game = game("build_launcher");
    set_packages(
        &game,
        "procgen = \"*\"\ndebug-hud = false\nanimation = false\nflipbook = false\n\
         particles = false\nphysics = false\nrig = false\nterrain = false\ngrass = false\n\
         first-person = false\naudio = false\npanels = false\nocean = false\nsprite = false\n\
         invert = false\npalette-style = false\ncontour = false\nkuwahara = false\ndisplay-bloom = false\nreality = false\nwatercolor = false\npencil = false\nascii = false\nuser-styles = false\n",
    );
    let o = flint(&game, &["build", "--dry-run"]);
    assert!(o.status.success(), "{}", said(&o));
    let text = stdout(&o);
    assert!(
        text.contains(
            "launcher  flint-player, its stock list from these features: engine, procgen\n"
        ),
        "{text}"
    );
    let doc = json(&flint(&game, &["build", "--dry-run", "--json"]));
    assert_eq!(doc["launcher"]["binary"], "flint-player", "{doc:#}");
    assert_eq!(
        doc["launcher"]["packages"],
        serde_json::json!(["engine", "procgen"]),
        "{doc:#}"
    );
    let line = doc["commands"][0].as_str().unwrap();
    assert!(line.contains("flint-player/procgen"), "{line}");
    assert!(!line.contains("debug-hud"), "{line}");
}

/// #1623's done-when: in a project with `terrain = false`, a scene with a
/// terrain and a script that asks its height are each `unlisted-package`
/// naming `terrain`, and the build it plans leaves the terrain package out
/// of both launchers, so neither links `flint-terrain` (the CI headless
/// job's `cargo tree` holds the crate side).
#[test]
fn a_project_that_leaves_terrain_out_names_it_and_builds_without_it() {
    let game = game("terrain_out");
    std::fs::write(
        game.join("scenes/hills.scene.toml"),
        "[scene]\nname = \"hills\"\n\n[entities.ground]\narchetype = \"terrain\"\n\n\
         [entities.ground.transform]\nposition = [0.0, 0.0, 0.0]\n\n\
         [entities.ground.terrain]\nheightmap = \"hills.png\"\n\n\
         [entities.walker.script]\nsource = \"walk.rhai\"\n",
    )
    .unwrap();
    std::fs::write(
        game.join("scripts/walk.rhai"),
        "fn on_update() {\n    let y = terrain_height(1.0, 2.0);\n}\n",
    )
    .unwrap();
    set_packages(&game, "living = \"*\"\nterrain = false\n");

    let o = flint(&game, &["check", "--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    let doc = json(&o);
    let unlisted = with_code(&doc, "unlisted-package");
    let ground = unlisted
        .iter()
        .find(|d| d["component"] == "terrain")
        .unwrap_or_else(|| panic!("{doc:#}"));
    assert_eq!(ground["entity"], "ground");
    assert_eq!(ground["file"], "scenes/hills.scene.toml");
    assert!(
        ground["hint"]
            .as_str()
            .unwrap()
            .starts_with("remove `terrain = false` from [packages] in "),
        "{ground:#}"
    );
    let call = unlisted
        .iter()
        .find(|d| d["file"] == "scripts/walk.rhai")
        .unwrap_or_else(|| panic!("{doc:#}"));
    assert!(
        call["message"]
            .as_str()
            .unwrap()
            .contains("`terrain_height`"),
        "{call:#}"
    );

    // Its build: neither launcher has the package's feature
    let doc = json(&flint(&game, &["build", "--dry-run", "--json"]));
    for launcher in ["flint-player", "flint-cli"] {
        let packages: Vec<&str> = doc["features"][launcher]["packages"]
            .as_array()
            .unwrap_or_else(|| panic!("{launcher}: {doc:#}"))
            .iter()
            .map(|f| f.as_str().unwrap())
            .collect();
        assert!(!packages.contains(&"terrain"), "{launcher}: {doc:#}");
    }
    let line = doc["commands"][0].as_str().unwrap();
    assert!(!line.contains("terrain"), "{line}");

    // Listing it again: the terrain and the call are the package's
    set_packages(&game, "living = \"*\"\n");
    let doc = json(&flint(&game, &["check", "--json"]));
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");
    assert!(with_code(&doc, "unknown-component").is_empty(), "{doc:#}");
}

/// #1863's done-when: a terrain's `grass.*` keys and its recipe's
/// `[grass]` are the grass package's. With it, `flint check` holds the
/// recipe's table to the package's fields (a typo is named with the near
/// spelling, a wrong type is an error) and knows the component's keys;
/// with `grass = false`, the terrain's schema has no `grass.*` field, a key
/// written is the left-out package's (`unlisted-package`, #1896) and nothing
/// else, and the recipe's table is said to grow nothing, where both used to
/// pass in silence and draw nothing.
#[test]
fn a_terrains_grass_keys_are_the_grass_packages() {
    let game = game("grass_out");
    std::fs::write(
        game.join("scenes/land.terrain.toml"),
        "[meta]\nname = \"land\"\n[seed]\nvalue = 3\n\
         [geometry]\nwidth = 40.0\ndepth = 40.0\nheight_scale = 4.0\nresolution = 9\n\
         [grass]\nenabled = true\ndensty = 3.0\nblade_height = \"tall\"\n\
         [[height_layers]]\nop = \"noise\"\noctaves = 2\n",
    )
    .unwrap();
    std::fs::write(
        game.join("scenes/land.scene.toml"),
        "[scene]\nname = \"land\"\n\n[entities.ground]\narchetype = \"terrain\"\n\n\
         [entities.ground.transform]\nposition = [0.0, 0.0, 0.0]\n\n\
         [entities.ground.terrain]\nspec = \"land.terrain.toml\"\n\"grass.density\" = 4.0\n",
    )
    .unwrap();
    let on_terrain = |doc: &serde_json::Value, code: &str| -> Vec<serde_json::Value> {
        with_code(doc, code)
            .into_iter()
            .filter(|d| d["field"].as_str().is_some_and(|f| f.starts_with("grass")))
            .cloned()
            .collect()
    };

    // With the grass package: the recipe's mistakes, and nothing about the
    // component's key, which the package's part declares
    let doc = json(&flint(&game, &["check", "--json"]));
    let unknown = on_terrain(&doc, "unknown-field");
    assert_eq!(unknown.len(), 1, "{doc:#}");
    assert!(
        unknown[0]["file"]
            .as_str()
            .unwrap()
            .ends_with("land.terrain.toml"),
        "{doc:#}"
    );
    assert!(
        unknown[0]["message"]
            .as_str()
            .unwrap()
            .contains("[grass] densty"),
        "{doc:#}"
    );
    assert!(
        unknown[0]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("density"),
        "{doc:#}"
    );
    let typed = on_terrain(&doc, "bad-type");
    assert_eq!(typed.len(), 1, "{doc:#}");
    assert_eq!(typed[0]["field"], "grass.blade_height", "{doc:#}");
    assert!(
        !said(&flint(&game, &["check"])).contains("grows nothing"),
        "the grass package is in"
    );

    // Without it: the component's key is the left-out package's (#1896's
    // `unlisted-package`, naming the line to change), in no schema, and not
    // said again as an `unknown-field`; the table grows nothing
    set_packages(&game, "grass = false\n");
    let doc = json(&flint(&game, &["check", "--json"]));
    let unlisted = on_terrain(&doc, "unlisted-package");
    let density = unlisted
        .iter()
        .find(|d| d["field"] == "grass.density")
        .unwrap_or_else(|| panic!("{doc:#}"));
    assert_eq!(density["component"], "terrain", "{doc:#}");
    assert_eq!(density["entity"], "ground", "{doc:#}");
    assert!(on_terrain(&doc, "unknown-field").is_empty(), "{doc:#}");
    let schema = json(&flint(&game, &["schema", "terrain", "--format", "json"]));
    assert!(
        !schema.to_string().contains("grass.density"),
        "with grass left out, the terrain declares no grass field: {schema:#}"
    );
    let grows = with_code(&doc, "bad-terrain-spec")
        .into_iter()
        .filter(|d| d["message"].as_str().unwrap().contains("grows nothing"))
        .count();
    assert_eq!(grows, 1, "{doc:#}");
    assert!(on_terrain(&doc, "bad-type").is_empty(), "{doc:#}");
}

/// The default build has every package, so a project listing `living`
/// is never told to build: the error is for a binary that lacks one.
#[test]
fn the_default_flint_has_every_package_a_project_lists() {
    let game = game("build_default");
    set_packages(&game, "living = \"*\"\nmusic = \"*\"\n");
    let doc = json(&flint(&game, &["check", "--json"]));
    assert!(with_code(&doc, "unbuilt-package").is_empty(), "{doc:#}");
}

/// A `flint init` blank project with one scene of two `music_session`s,
/// each the table `session` (#1581).
fn music_game(name: &str, session: &str) -> PathBuf {
    let dir = scratch(name);
    let o = flint(&dir, &["init", "game", "--template", "blank"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    std::fs::write(
        game.join("scenes/main.scene.toml"),
        format!(
            "[scene]\nname = \"song\"\n\n[entities.music.music_session]\n{session}\n\n\
             [entities.band.music_session]\n{session}\n"
        ),
    )
    .unwrap();
    // The files CHARTED names, so the scene's only finding is what a test
    // plants (their contents are the music and rhythm packages' to judge)
    std::fs::create_dir_all(game.join("music")).unwrap();
    for file in ["tempo_change.suite.toml", "tempo_change.chart.toml"] {
        std::fs::write(game.join("music").join(file), "").unwrap();
    }
    game
}

const CHARTED: &str = "manifest = \"music/tempo_change.suite.toml\"\n\
                       chart = \"music/tempo_change.chart.toml\"";

/// The packages `flint package used --json` names, in order.
fn used_names(doc: &serde_json::Value) -> Vec<String> {
    doc["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect()
}

/// Where the rhythm package lives (#2175): the kernel's `[outside]`.
const RHYTHM_LINE: &str =
    "rhythm = { version = \"^0.1\", git = \"https://github.com/chrischaps/flint-rhythm\" }";

/// A `music_session` that sets `chart` writes a field the rhythm package
/// reads (#1581), and rhythm left the engine (#2175): its schema marks the
/// field `package = "rhythm"`, so the scan names rhythm with the field as
/// its use and where it lives, and its line is the source line, never
/// `"*"` (#2223). A session with no chart names music alone.
#[test]
fn package_used_names_rhythm_and_its_source_line_for_a_music_session_with_a_chart() {
    let game = music_game("used_chart", CHARTED);
    let doc = json(&flint(&game, &["package", "used", "--json"]));
    // It plays on the audio package's mixer, which comes with it (#1619)
    assert_eq!(used_names(&doc), ["audio", "music", "rhythm"], "{doc:#}");
    assert_eq!(
        doc["lines"],
        serde_json::json!(["audio = \"*\"", "music = \"*\"", RHYTHM_LINE])
    );
    let rhythm = &doc["packages"][2];
    assert_eq!(
        rhythm["uses"],
        serde_json::json!([{
            "file": "scenes/main.scene.toml",
            "kind": "field",
            "item": "music_session.chart",
        }]),
        "{rhythm:#}"
    );
    assert_eq!(
        rhythm["outside"],
        serde_json::json!({
            "git": "https://github.com/chrischaps/flint-rhythm",
            "version": "^0.1",
        })
    );
    assert!(rhythm["tier"].is_null(), "{rhythm:#}");
    assert!(doc["packages"][1]["outside"].is_null(), "{doc:#}");
    let text = stdout(&flint(&game, &["package", "used"]));
    assert!(text.contains(RHYTHM_LINE), "{text}");
    assert!(
        text.contains("not in this engine: it lives at https://github.com/chrischaps/flint-rhythm"),
        "{text}"
    );

    let plain = music_game(
        "used_no_chart",
        "manifest = \"music/tempo_change.suite.toml\"",
    );
    let doc = json(&flint(&plain, &["package", "used", "--json"]));
    assert_eq!(used_names(&doc), ["audio", "music"], "{doc:#}");
}

/// #2223's done-when: in a game with a charted session and only `music`
/// listed, `--write` writes rhythm's source line, after which `flint check`
/// names no unlisted package; a `rhythm = "*"` line already there (one
/// `bad-manifest`, #2175) is replaced by it, its comment kept.
#[test]
fn package_used_write_writes_rhythms_source_line() {
    let game = music_game("used_write_chart", CHARTED);
    set_packages(&game, "music = \"*\"\n");
    let o = flint(&game, &["package", "used", "--write"]);
    assert!(o.status.success(), "{}", said(&o));
    let toml = std::fs::read_to_string(game.join("flint.toml")).unwrap();
    assert!(toml.contains(&format!("\n{RHYTHM_LINE}\n")), "{toml}");
    assert!(!toml.contains("rhythm = \"*\""), "{toml}");
    let doc = json(&flint(&game, &["check", "--json"]));
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");
    // What is left is the fetch, which `flint build` does
    let fetch: Vec<_> = with_code(&doc, "bad-manifest")
        .into_iter()
        .filter(|d| d["field"] == "packages.rhythm")
        .collect();
    assert_eq!(fetch.len(), 1, "{doc:#}");
    assert!(
        fetch[0]["message"]
            .as_str()
            .unwrap()
            .contains("flint build"),
        "{doc:#}"
    );

    set_packages(&game, "music = \"*\"\nrhythm = \"*\"   # the chart's\n");
    let o = flint(&game, &["--json", "package", "used", "--write"]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(json(&o)["replaced"], serde_json::json!(["rhythm"]));
    let toml = std::fs::read_to_string(game.join("flint.toml")).unwrap();
    assert!(
        toml.contains(&format!("{RHYTHM_LINE}   # the chart's")),
        "{toml}"
    );
    assert!(!toml.contains("rhythm = \"*\""), "{toml}");
    let text = stdout(&flint(&game, &["package", "used", "--write"]));
    assert!(!text.contains("replaced"), "{text}");
}

/// #2175's done-when: an engine-only flint given a chart scene names the
/// package that reads it and where it lives, once for the file, with the
/// source line to add, whether or not the game has a `[packages]` list;
/// a session with no chart says nothing of it.
#[test]
fn check_names_rhythm_and_where_it_lives_for_a_chart() {
    let game = music_game("check_chart", CHARTED);
    for list in [Some("music = \"*\"\n"), None] {
        match list {
            Some(lines) => set_packages(&game, lines),
            None => remove_packages(&game),
        }
        let o = flint(&game, &["check", "scenes/main.scene.toml", "--json"]);
        assert_eq!(o.status.code(), Some(1), "{list:?}: {}", said(&o));
        let doc = json(&o);
        let unlisted = with_code(&doc, "unlisted-package");
        assert_eq!(unlisted.len(), 1, "{list:?}: {doc:#}");
        let chart = unlisted[0];
        assert_eq!(chart["entity"], "band", "{chart:#}");
        assert_eq!(chart["component"], "music_session");
        assert_eq!(chart["field"], "chart");
        assert_eq!(
            chart["message"],
            "the field `music_session.chart` is read by the `rhythm` package, which this \
             engine doesn't carry: it lives at https://github.com/chrischaps/flint-rhythm \
             (1 other entity too)"
        );
        let hint = chart["hint"].as_str().unwrap();
        assert!(
            hint.starts_with(&format!("add `{RHYTHM_LINE}` under [packages] in ")),
            "{hint}"
        );
        assert!(hint.ends_with("then run `flint build`"), "{hint}");
    }
    let text = stdout(&flint(&game, &["check", "scenes/main.scene.toml"]));
    assert!(text.contains("error[unlisted-package]"), "{text}");
    assert!(text.contains(RHYTHM_LINE), "{text}");

    // `flint validate` says it too, from the same pass
    let o = flint(
        &game,
        &["validate", "scenes/main.scene.toml", "--format", "json"],
    );
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    assert!(stdout(&o).contains("`music_session.chart`"), "{}", said(&o));

    let plain = music_game(
        "check_no_chart",
        "manifest = \"music/tempo_change.suite.toml\"",
    );
    set_packages(&plain, "music = \"*\"\n");
    let doc = json(&flint(
        &plain,
        &["check", "scenes/main.scene.toml", "--json"],
    ));
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");
}

/// #2175's done-when: a game listing `rhythm = "*"` asks the engine for a
/// package it doesn't carry, and hears one error whose hint is the line
/// to write, from `flint check` and from `flint build`.
#[test]
fn rhythm_star_is_one_error_whose_hint_is_the_line_to_write() {
    let game = music_game("rhythm_star", CHARTED);
    set_packages(&game, "music = \"*\"\nrhythm = \"*\"\n");
    let o = flint(&game, &["check", "--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    let doc = json(&o);
    let errors: Vec<&serde_json::Value> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{doc:#}");
    assert_eq!(errors[0]["field"], "packages.rhythm", "{doc:#}");
    assert!(
        errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("https://github.com/chrischaps/flint-rhythm"),
        "{doc:#}"
    );
    assert_eq!(
        errors[0]["hint"],
        format!("write `{RHYTHM_LINE}` in its place, then run `flint build`"),
        "{doc:#}"
    );

    let o = flint(&game, &["build", "--dry-run", "--json"]);
    assert!(!o.status.success(), "{}", said(&o));
    let all = format!("{}{}", stdout(&o), said(&o));
    assert!(all.contains(RHYTHM_LINE), "{all}");
}

/// A `flint init` blank project with one scene of two terrains, each
/// writing `terrain` (#1896).
fn terrain_game(name: &str, terrain: &str) -> PathBuf {
    let dir = scratch(name);
    let o = flint(&dir, &["init", "game", "--template", "blank"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    std::fs::write(
        game.join("scenes/grassy.scene.toml"),
        format!(
            "[scene]\nname = \"hill\"\n\n[entities.hill.terrain]\n{terrain}\n\n\
             [entities.dale.terrain]\n{terrain}\n"
        ),
    )
    .unwrap();
    game
}

const GRASSY: &str = "width = 64.0\ndepth = 64.0\n\"grass.enabled\" = true\n\
                      \"grass.density\" = 8.0\n\"grass.max_distance\" = 40.0";

/// #1896: a terrain's `grass.*` keys are the grass's (`[provides] fields =
/// ["terrain.grass.*"]`), so the scan names grass with the family as one
/// use, and with `grass = false` `flint check` says so once a file, with
/// the line to delete; with grass in, or a terrain with no grass key, it
/// says nothing of it.
#[test]
fn a_terrains_grass_is_a_use_of_grass_that_check_and_used_both_see() {
    let game = terrain_game("grass_used", GRASSY);
    let doc = json(&flint(&game, &["package", "used", "--json"]));
    let names = used_names(&doc);
    assert!(names.contains(&"grass".to_string()), "{doc:#}");
    let grass = doc["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "grass")
        .unwrap();
    assert_eq!(
        grass["uses"],
        serde_json::json!([{
            "file": "scenes/grassy.scene.toml",
            "kind": "field",
            "item": "terrain.grass.*",
        }]),
        "{doc:#}"
    );
    let text = stdout(&flint(&game, &["package", "used"]));
    assert!(
        text.contains("field terrain.grass.* in scenes/grassy.scene.toml"),
        "{text}"
    );

    set_packages(&game, "grass = false\n");
    let o = flint(&game, &["check", "scenes/grassy.scene.toml", "--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    let doc = json(&o);
    let unlisted = with_code(&doc, "unlisted-package");
    assert_eq!(unlisted.len(), 1, "{doc:#}");
    let grass = unlisted[0];
    assert_eq!(grass["entity"], "dale", "{grass:#}");
    assert_eq!(grass["component"], "terrain");
    assert_eq!(grass["field"], "grass.density");
    assert_eq!(
        grass["message"],
        "the field `terrain.grass.*` is the `grass` package's, and [packages] doesn't list it \
         (1 other entity too)"
    );
    assert!(
        grass["hint"]
            .as_str()
            .unwrap()
            .starts_with("remove `grass = false` from [packages] in "),
        "{grass:#}"
    );
    // A folder's check too, the issue's first miss
    let doc = json(&flint(&game, &["check", "--json"]));
    assert_eq!(with_code(&doc, "unlisted-package").len(), 1, "{doc:#}");

    set_packages(&game, "");
    let doc = json(&flint(
        &game,
        &["check", "scenes/grassy.scene.toml", "--json"],
    ));
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");

    let bare = terrain_game("grass_unused", "width = 64.0\ndepth = 64.0");
    let doc = json(&flint(&bare, &["package", "used", "--json"]));
    assert!(!used_names(&doc).contains(&"grass".to_string()), "{doc:#}");
    set_packages(&bare, "grass = false\n");
    let doc = json(&flint(
        &bare,
        &["check", "scenes/grassy.scene.toml", "--json"],
    ));
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");
}

/// #2018's steps: a 2d game with every style package in, whose script asks
/// for a style and a look by name and uses nothing else of them. `package
/// used` counts both as uses (it advised `ascii = false` before), and once
/// `ascii = false` is written `flint check` says so at the call.
#[test]
fn a_style_and_a_look_a_script_names_are_uses_and_leaving_one_out_is_checked() {
    let dir = scratch("script_styles");
    let o = flint(&dir, &["init", "game", "--template", "2d"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    let file = game.join("flint.toml");
    let all_in: String = std::fs::read_to_string(&file)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("pencil = false") && !l.starts_with("ascii = false"))
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(&file, &all_in).unwrap();
    std::fs::write(
        game.join("scripts/styled.rhai"),
        "fn on_init() {\n    set_entity_style(self_entity(), \"ascii\");\n    \
         set_look(\"graphite\");\n}\n",
    )
    .unwrap();

    let doc = json(&flint(&game, &["package", "used", "--json"]));
    let names = used_names(&doc);
    assert!(names.contains(&"ascii".to_string()), "{doc:#}");
    assert!(names.contains(&"pencil".to_string()), "{doc:#}");
    let leave_out: Vec<&str> = doc["leave_out"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    assert!(!leave_out.contains(&"ascii"), "{doc:#}");
    assert!(!leave_out.contains(&"pencil"), "{doc:#}");
    let text = stdout(&flint(&game, &["package", "used"]));
    assert!(
        text.contains("style set_entity_style(\"ascii\") in scripts/styled.rhai"),
        "{text}"
    );
    assert!(
        text.contains("look set_look(\"graphite\") in scripts/styled.rhai"),
        "{text}"
    );
    assert!(!text.contains("ascii = false"), "{text}");

    // All in, the check is clean
    let o = flint(&game, &["check", "--json"]);
    assert!(o.status.success(), "{}", said(&o));

    // Leaving each out is named at its call, with the line to take out
    for (package, line, what) in [
        ("ascii", 2, "style `ascii`"),
        ("pencil", 3, "look `graphite`"),
    ] {
        std::fs::write(
            &file,
            all_in.replace("[packages]\n", &format!("[packages]\n{package} = false\n")),
        )
        .unwrap();
        let o = flint(&game, &["check", "--json"]);
        assert_eq!(o.status.code(), Some(1), "{}", said(&o));
        let doc = json(&o);
        let unlisted = with_code(&doc, "unlisted-package");
        assert_eq!(unlisted.len(), 1, "{doc:#}");
        let d = unlisted[0];
        assert_eq!(d["file"], "scripts/styled.rhai");
        assert_eq!(d["line"], line);
        let message = d["message"].as_str().unwrap();
        assert!(message.contains(what), "{message}");
        assert!(
            message.contains(&format!("the `{package}` package's")),
            "{message}"
        );
        assert!(
            d["hint"]
                .as_str()
                .unwrap()
                .starts_with(&format!("remove `{package} = false` from [packages]")),
            "{doc:#}"
        );
    }
}

/// #1688's first box: the scene pass's rules about physics' and
/// first-person's components are those packages' own schemas'. In a stock
/// project `flint check` says `second-player` on the second controller and
/// `needs-component` on a collider with no body; with `first-person =
/// false` the controllers are `unlisted-package` and nothing else, and with
/// physics left out too the collider is the same.
#[test]
fn a_packages_scene_rules_run_while_it_is_on_and_not_once_left_out() {
    let game = game("scene_rules");
    std::fs::write(
        game.join("scenes/two.scene.toml"),
        "[scene]\nname = \"two\"\n\n\
         [entities.ann.transform]\nposition = [0.0, 1.0, 0.0]\n\
         [entities.ann.character_controller]\n\n\
         [entities.bob.transform]\nposition = [2.0, 1.0, 0.0]\n\
         [entities.bob.character_controller]\n\n\
         [entities.ghost.transform]\nposition = [4.0, 1.0, 0.0]\n\
         [entities.ghost.collider]\n",
    )
    .unwrap();
    let check = |game: &Path| json(&flint(game, &["check", "--json", "scenes/two.scene.toml"]));
    let on = |d: &serde_json::Value, code: &str| -> Vec<String> {
        with_code(d, code)
            .iter()
            .map(|d| format!("{} {}", d["entity"], d["component"]))
            .collect()
    };

    set_packages(&game, "");
    let doc = check(&game);
    assert_eq!(
        on(&doc, "second-player"),
        [r#""bob" "character_controller""#],
        "{doc:#}"
    );
    let second = with_code(&doc, "second-player")[0];
    assert!(
        second["message"]
            .as_str()
            .unwrap()
            .starts_with("`ann` is the player"),
        "{second:#}"
    );
    assert_eq!(
        on(&doc, "needs-component"),
        [r#""ghost" "collider""#],
        "{doc:#}"
    );
    assert!(with_code(&doc, "unlisted-package").is_empty(), "{doc:#}");

    set_packages(&game, "first-person = false\n");
    let doc = check(&game);
    assert!(with_code(&doc, "second-player").is_empty(), "{doc:#}");
    let unlisted = on(&doc, "unlisted-package");
    assert!(
        unlisted
            .iter()
            .any(|d| d.ends_with(r#""character_controller""#)),
        "{doc:#}"
    );
    assert_eq!(
        on(&doc, "needs-component"),
        [r#""ghost" "collider""#],
        "{doc:#}"
    );

    set_packages(&game, "first-person = false\nphysics = false\n");
    let doc = check(&game);
    assert!(with_code(&doc, "second-player").is_empty(), "{doc:#}");
    assert!(with_code(&doc, "needs-component").is_empty(), "{doc:#}");
    let unlisted = on(&doc, "unlisted-package");
    assert!(
        unlisted.iter().any(|d| d.ends_with(r#""collider""#)),
        "{doc:#}"
    );
}

/// #2116's done-when: a `[packages]` requirement the package's version on
/// disk doesn't meet stops `flint check` and `flint build --dry-run`, naming
/// the line, both numbers and `flint.toml`; `"*"` and the version's own
/// caret pass. A game package whose `engine` range the kernel's `api` is
/// outside is named by `flint check` too, as `flint build` refuses it.
#[test]
fn a_range_the_versions_on_disk_miss_is_refused_naming_both_numbers() {
    // The numbers on disk are this checkout's manifests', which a release
    // moves: read, never written here (#2151)
    let read = |name: &str| {
        flint_core::package::read(&repo().join(format!("packages/{name}/package.toml")))
            .unwrap_or_else(|e| panic!("{name}'s manifest: {e:?}"))
    };
    let vehicle = read("vehicle").version;
    let api = read("engine").api.expect("the kernel's api");
    let caret = flint_core::package::caret(&vehicle);
    // A caret past `v`'s breaking number, which `v` is outside
    let beyond = |v: &str| {
        let n: Vec<u64> = v.split('.').take(2).map(|n| n.parse().unwrap()).collect();
        if n[0] == 0 {
            format!("^0.{}", n[1] + 1)
        } else {
            format!("^{}", n[0] + 1)
        }
    };
    let (missed, ahead) = (beyond(&vehicle), beyond(&api));
    let game = game("ranges");
    std::fs::remove_file(game.join("scenes/grove.scene.toml")).unwrap();
    std::fs::remove_file(game.join("scripts/tune.rhai")).unwrap();
    set_packages(&game, &format!("vehicle = \"{missed}\"\n"));
    let o = flint(&game, &["check", "--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    let doc = json(&o);
    let errors: Vec<&serde_json::Value> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{doc:#}");
    let bad = errors[0];
    assert_eq!(bad["code"], "bad-manifest");
    assert_eq!(bad["field"], "packages.vehicle");
    assert!(
        bad["file"].as_str().unwrap().ends_with("flint.toml"),
        "{bad}"
    );
    let message = bad["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("`vehicle = \"{missed}\"`"))
            && message.contains(&format!("`vehicle` is {vehicle}")),
        "{message}"
    );
    assert_eq!(
        bad["hint"],
        format!(
            "write `vehicle = \"{caret}\"` (the version on disk) or `vehicle = \"*\"`; or run \
             `flint build`, which fetches one the line admits from the engine repository's \
             release tags (ADR 0145 section 5)"
        )
    );
    // `flint build` looks the range up in the default source (#2171): here
    // a local repository with no release, never the network
    let source = game.join("no-releases");
    std::fs::create_dir_all(&source).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
    ] {
        let o = Command::new("git")
            .args(args)
            .current_dir(&source)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", said(&o));
    }
    let url = format!(
        "file:///{}",
        source
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    let o = Command::new(FLINT)
        .args(["build", "--dry-run"])
        .current_dir(&game)
        .env("FLINT_PACKAGE_SOURCE", &url)
        .env("FLINT_PACKAGE_CACHE", game.join("cache"))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    assert!(
        said(&o).contains(&format!("`vehicle = \"{missed}\"`")),
        "{}",
        said(&o)
    );

    for passes in [
        format!("vehicle = \"{caret}\"\n"),
        "vehicle = \"*\"\n".into(),
    ] {
        set_packages(&game, &passes);
        let o = flint(&game, &["check"]);
        assert!(o.status.success(), "{passes}: {}", said(&o));
    }

    // A game's own package asking for an engine API this one isn't
    let mine = game.join("packages/mine");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(
        mine.join("package.toml"),
        format!(
            "[package]\nname = \"mine\"\nversion = \"0.1.0\"\ntier = \"game\"\n\
             summary = \"A package from a newer engine\"\nengine = \"{ahead}\"\n"
        ),
    )
    .unwrap();
    let o = flint(&game, &["check", "--json"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    let doc = json(&o);
    let bad = with_code(&doc, "bad-package");
    assert_eq!(bad.len(), 1, "{doc:#}");
    assert_eq!(bad[0]["field"], "package.engine");
    let message = bad[0]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("`engine = \"{ahead}\"`"))
            && message.contains(&format!("`api` is {api}")),
        "{message}"
    );
}

/// #1885's done-when: a skinned model (the frozen fixtures' YBot) in a game
/// with `rig = false` draws nothing, so `flint check` fails naming the model
/// and the line to delete; with rig listed, or the line gone, it passes. A
/// box beside it has no skins and is never named. The bundle's check reads
/// the packed model through the vfs and refuses it too.
#[test]
fn a_skinned_model_in_a_game_that_leaves_the_rig_out_names_rig() {
    let dir = scratch("skinned_without_rig");
    let o = flint(&dir, &["init", "game"]);
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    let models = game.join("models");
    std::fs::create_dir_all(&models).unwrap();
    for model in ["YBotWithIdle.glb", "Box.glb"] {
        std::fs::copy(
            repo().join("tests/fixtures/scenes/models").join(model),
            models.join(model),
        )
        .unwrap();
    }
    let entity = |name: &str, asset: &str| {
        format!(
            "[entities.{name}.transform]\nposition = [0.0, 0.0, 0.0]\n\n\
             [entities.{name}.model]\nasset = \"{asset}\"\n\n"
        )
    };
    std::fs::write(
        game.join("scenes/hero.scene.toml"),
        format!(
            "[scene]\nname = \"hero\"\n\n{}{}{}",
            entity("hero", "YBotWithIdle"),
            entity("twin", "YBotWithIdle"),
            entity("crate", "Box"),
        ),
    )
    .unwrap();
    let scene = "scenes/hero.scene.toml";

    set_packages(&game, "rig = false\n");
    let o = flint(&game, &["check", scene]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    let text = stdout(&o);
    assert!(text.contains("error[unlisted-package]"), "{text}");
    assert!(text.contains("YBotWithIdle.glb"), "{text}");
    assert!(text.contains("remove `rig = false`"), "{text}");

    let doc = json(&flint(&game, &["check", scene, "--json"]));
    let unlisted = with_code(&doc, "unlisted-package");
    assert_eq!(unlisted.len(), 1, "one error a model: {doc:#}");
    let d = unlisted[0];
    assert_eq!(d["severity"], "error");
    assert_eq!(d["file"], scene);
    assert_eq!(d["entity"], "hero");
    assert_eq!(d["component"], "model");
    assert_eq!(d["field"], "asset");
    let message = d["message"].as_str().unwrap();
    assert!(
        message.contains("models/YBotWithIdle.glb")
            && message.contains("has skins")
            && message.contains("`rig` package")
            && message.contains("`rig = false` leaves it out")
            && message.contains("also named by 'twin'"),
        "{message}"
    );
    assert!(
        d["hint"]
            .as_str()
            .unwrap()
            .starts_with("remove `rig = false` from [packages] in "),
        "{d:#}"
    );
    assert!(!message.contains("Box"), "{message}");

    // `flint validate` and the bundle's check are the same pass
    let o = flint(&game, &["validate", scene]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    assert!(said(&o).contains("unlisted-package"), "{}", said(&o));
    let o = flint(&game, &["bundle", scene]);
    assert!(!o.status.success(), "{}", said(&o));
    assert!(said(&o).contains("unlisted-package"), "{}", said(&o));
    assert!(said(&o).contains("YBotWithIdle.glb"), "{}", said(&o));

    // Listed, or the line gone: the rig draws it, and the check passes
    set_packages(&game, "rig = \"*\"\n");
    let o = flint(&game, &["check", scene]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    remove_packages(&game);
    let o = flint(&game, &["check", scene]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
}
