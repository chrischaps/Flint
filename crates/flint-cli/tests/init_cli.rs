//! #707's done-when, proved with the real binary: `flint init` into a
//! scratch directory, then the commands it prints.
//!
//! - `flint init x`, then the commands it prints, renders a lit frame, with
//!   no edits and no `--schemas` (every template). `flint play` opens a
//!   window, so here its scene is resolved the way it resolves it and the
//!   scripts are stepped headless; the window itself is run by hand.
//! - The agent file names only paths and commands that exist (every
//!   template, every `--engine` mode).
//! - No engine schema is copied into the game.
//! - `--engine subtree` and `none` say what they don't do, and nothing is
//!   overwritten or deleted.

use flint_core::project::Project;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");
const TEMPLATES: [&str; 3] = ["walk", "blank", "2d"];
const SCENE: &str = "scenes/main.scene.toml";

/// The engine checkout: what `--engine path` names by default.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// An empty directory for one test to make projects in.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("init_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn flint(dir: &Path, args: &[&str]) -> Output {
    Command::new(FLINT)
        .args(args)
        .current_dir(dir)
        .env_remove("WGPU_ADAPTER_NAME")
        .output()
        .expect("flint runs")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "failed:\n{}\n{}", stdout(o), stderr(o));
    stdout(o)
}

/// `flint init game <more>` in `dir`: the project's directory and what
/// the command printed.
fn init(dir: &Path, more: &[&str]) -> (PathBuf, String) {
    let mut args = vec!["init", "game"];
    args.extend_from_slice(more);
    let said = ok(&flint(dir, &args));
    (dir.join("game"), said)
}

/// A command line split as a shell would: spaces, and double quotes.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// The commands under "Next steps:" in what `flint init` printed.
fn next_steps(said: &str) -> Vec<String> {
    let after = said.split("Next steps:").nth(1).expect("a Next steps list");
    after
        .lines()
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .map(|l| l.trim().to_string())
        .collect()
}

/// Whether a failed render failed for want of a GPU (then the test is
/// skipped, or fails where one is required).
fn no_gpu(o: &Output) -> bool {
    if !o.status.success() && stderr(o).contains("headless render context") {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return true;
    }
    false
}

/// A PNG's mean luma, and the widest spread (standard deviation) of its
/// red, green and blue, each 0..1. A frame of one colour has no spread in
/// any channel.
fn luma(png: &Path) -> (f64, f64) {
    let img = image::open(png).expect("a PNG").to_rgb8();
    let n = (img.width() * img.height()) as f64;
    let mut mean = [0.0f64; 3];
    for px in img.pixels() {
        for c in 0..3 {
            mean[c] += px[c] as f64 / n;
        }
    }
    let mut var = [0.0f64; 3];
    for px in img.pixels() {
        for c in 0..3 {
            var[c] += (px[c] as f64 - mean[c]).powi(2) / n;
        }
    }
    let luma = 0.2126 * mean[0] + 0.7152 * mean[1] + 0.0722 * mean[2];
    let spread = var.iter().fold(0.0f64, |a, v| a.max(v.sqrt()));
    (luma / 255.0, spread / 255.0)
}

/// Runs a printed or documented `flint ...` line in `dir`. `play` and
/// `edit` open windows, so they only have to parse. `None`: no GPU.
fn run_line(dir: &Path, line: &str) -> Option<()> {
    let words = words(line);
    assert_eq!(words[0], "flint", "{line}");
    let args: Vec<&str> = words[1..].iter().map(String::as_str).collect();
    assert!(
        !args.contains(&"--schemas"),
        "a project with a manifest needs no --schemas: {line}"
    );
    if matches!(args[0], "play" | "edit") {
        ok(&flint(dir, &[args[0], "--help"]));
        return Some(());
    }
    let o = flint(dir, &args);
    if args[0] == "render" && no_gpu(&o) {
        return None;
    }
    assert!(
        o.status.success(),
        "`{line}` failed in {}:\n{}\n{}",
        dir.display(),
        stdout(&o),
        stderr(&o)
    );
    Some(())
}

// ── The pre-flight (#687): what init writes has nothing wrong with it ──

/// Every template passes `flint check` as written: no error and no
/// warning, for the project and for its scene alone. The check reads the
/// scene, its script, its input config and the manifest.
#[test]
fn each_template_passes_flint_check() {
    for template in TEMPLATES {
        let dir = scratch(&format!("check_{template}"));
        let (game, _) = init(&dir, &["--template", template]);
        for args in [vec!["check", "--json"], vec!["check", SCENE, "--json"]] {
            let o = flint(&game, &args);
            let out = stdout(&o);
            assert!(
                o.status.success(),
                "{template} {args:?}:\n{out}{}",
                stderr(&o)
            );
            let doc: serde_json::Value = serde_json::from_str(&out).expect("one JSON document");
            assert_eq!(doc["valid"], true, "{template}: {out}");
            assert_eq!(
                doc["diagnostics"].as_array().map(Vec::len),
                Some(0),
                "{template} {args:?}: {out}"
            );
            assert_eq!(doc["scenes"].as_array().map(Vec::len), Some(1), "{out}");
            assert!(
                doc["files"].as_u64().unwrap() >= 2,
                "scene and script: {out}"
            );
        }
        // The pause menu is checked as load_ui reads it (#1228): a class
        // its style file lacks is a `bad-ui`, and mending it passes again
        let menu = game.join("ui/pause.ui.toml");
        let text = std::fs::read_to_string(&menu).unwrap();
        let broken = text.replacen("class = \"button\"", "class = \"buton\"", 1);
        assert_ne!(broken, text, "{template}: the menu has a button class");
        std::fs::write(&menu, broken).unwrap();
        let o = flint(&game, &["check"]);
        assert_eq!(o.status.code(), Some(1), "{template}: {}", stdout(&o));
        assert!(stdout(&o).contains("error[bad-ui]"), "{}", stdout(&o));
        assert!(stdout(&o).contains("buton"), "{}", stdout(&o));
        std::fs::write(&menu, text).unwrap();
        ok(&flint(&game, &["check"]));

        // ...and it is not passing by looking at nothing: break the scene
        let scene = game.join(SCENE);
        let text = std::fs::read_to_string(&scene).unwrap();
        std::fs::write(&scene, text.replace("hud.rhai", "hdu.rhai")).unwrap();
        let o = flint(&game, &["check"]);
        assert_eq!(o.status.code(), Some(1), "{template}: {}", stdout(&o));
        assert!(
            stdout(&o).contains("error[missing-asset]"),
            "{}",
            stdout(&o)
        );
        assert!(stdout(&o).contains("scripts/hdu.rhai"), "{}", stdout(&o));
    }
}

/// #1334: every template writes an explicit `[packages]`, the packages
/// its scenes and scripts use are in it (a standard one by being on unless
/// set to false), and the project is checked and its schemas and script API
/// built with that list: no feature package's components or modules.
#[test]
fn each_template_builds_with_the_packages_it_lists() {
    for template in TEMPLATES {
        let dir = scratch(&format!("packages_{template}"));
        let (game, _) = init(&dir, &["--template", template]);
        let manifest: toml::Table = std::fs::read_to_string(game.join("flint.toml"))
            .unwrap()
            .parse()
            .unwrap();
        let listed = manifest
            .get("packages")
            .and_then(|p| p.as_table())
            .unwrap_or_else(|| panic!("{template}: no [packages] in flint.toml"));

        let used = ok(&flint(&game, &["package", "used", "--json"]));
        let used: serde_json::Value = serde_json::from_str(&used).unwrap();
        for p in used["packages"].as_array().unwrap() {
            let name = p["name"].as_str().unwrap();
            assert!(
                listed.contains_key(name) || p["tier"] == "standard",
                "{template}: uses `{name}`, which its [packages] doesn't list: {used:#}"
            );
            assert_eq!(p["set_to_false"], false, "{template}: {used:#}");
        }

        let check = ok(&flint(&game, &["check", "--json"]));
        let check: serde_json::Value = serde_json::from_str(&check).unwrap();
        assert_eq!(check["valid"], true, "{template}: {check:#}");
        let schemas = ok(&flint(&game, &["schema", "--list"]));
        assert!(schemas.contains("transform"), "{template}: {schemas}");
        for feature in ["living_prop", "shallow_wooze", "music_session"] {
            assert!(!schemas.contains(feature), "{template}: {schemas}");
        }
        let api = ok(&flint(&game, &["script", "api", "--json"]));
        let api: serde_json::Value = serde_json::from_str(&api).unwrap();
        for f in api["functions"].as_array().unwrap() {
            let module = f["module"].as_str().unwrap_or("");
            assert!(
                !["living", "wooze", "debug", "conducted"].contains(&module),
                "{template}: {f}"
            );
        }
    }
}

/// #2194: the start scene of every template packs alone, its pause menu's
/// layout and the style file the layout names with it. The style file was
/// left out, so the pack's check refused the menu it had just packed.
#[test]
fn each_templates_scene_packs_alone_with_its_pause_menu() {
    for template in TEMPLATES {
        let dir = scratch(&format!("bundle_{template}"));
        let (game, _) = init(&dir, &["--template", template]);
        let said = ok(&flint(&game, &["bundle", SCENE, "--dry-run", "--list"]));
        for file in ["ui/pause.ui.toml", "ui/pause.style.toml"] {
            assert!(
                said.contains(file),
                "{template}: {file} not packed:\n{said}"
            );
        }
    }
}

/// #1335: every template's project names a build with its own packages.
/// `flint build --dry-run` finds the engine it names, prints a cargo
/// command with `--no-default-features`, leaves out every feature package
/// (no template lists one) and builds nothing.
#[test]
fn each_template_has_a_build_of_only_its_packages() {
    for template in TEMPLATES {
        let dir = scratch(&format!("build_{template}"));
        let (game, _) = init(&dir, &["--template", template]);
        let text = ok(&flint(&game, &["build", "--dry-run"]));
        let commands: Vec<&str> = text.lines().filter(|l| l.starts_with("cargo ")).collect();
        assert_eq!(commands.len(), 1, "{template}: {text}");
        let line = commands[0];
        assert!(line.starts_with("cargo build "), "{template}: {line}");
        assert!(
            line.contains(" --no-default-features "),
            "{template}: {line}"
        );
        for left_out in ["living", "music", "/ai"] {
            assert!(!line.contains(left_out), "{template}: {left_out} in {line}");
        }
        // The standard packages stay in
        assert!(line.contains("flint-player/procgen"), "{template}: {line}");
        assert!(
            line.contains("flint-player/debug-hud"),
            "{template}: {line}"
        );

        let doc: serde_json::Value =
            serde_json::from_str(&ok(&flint(&game, &["build", "--dry-run", "--json"]))).unwrap();
        assert_eq!(
            doc["engine_from"], "the engine its schemas come from",
            "{doc:#}"
        );
        assert_eq!(doc["dry_run"], true);
        assert!(doc.get("built").is_none(), "{template}: {doc:#}");
    }
}

// ── Box 1: the printed commands render a lit frame and reach play ───

#[test]
fn each_template_runs_the_commands_it_prints() {
    for template in TEMPLATES {
        let dir = scratch(&format!("printed_{template}"));
        let (game, said) = init(&dir, &["--template", template]);
        assert!(!said.contains("--schemas"), "{said}");
        assert!(!said.contains("serve"), "the legacy alias is gone: {said}");

        // The steps, as printed, from the directory they say to be in
        let steps = next_steps(&said);
        assert_eq!(steps[0], "cd game", "{said}");
        assert!(steps.contains(&"flint check".to_string()), "{said}");
        assert!(steps.contains(&"flint play".to_string()), "{said}");
        let mut rendered = true;
        for step in &steps[1..] {
            assert!(step.starts_with("flint "), "{template}: {step}");
            rendered &= run_line(&game, step).is_some();
        }

        // `flint play`, as far as a test can take it: the scene it opens
        // with no argument is the one init wrote
        let project = Project::discover(&game).unwrap();
        assert_eq!(project.id.as_deref(), Some("game"));
        assert_eq!(project.default_scene().unwrap(), game.join(SCENE));
        assert!(game.join(project.input.as_ref().unwrap()).is_file());

        // The other commands the loop leans on, with no flags
        let entities = ok(&flint(&game, &["query", "entities", "--scene", SCENE]));
        assert!(entities.contains("hud_controller"), "{entities}");
        ok(&flint(&game, &["schema", "transform"]));
        // The kernel's archetype: `player` is first-person's, which the 2d
        // template leaves out (#1624)
        ok(&flint(&game, &["schema", "character"]));
        let where_ = ok(&flint(
            &game,
            &["asset", "where", "scripts", "hud.rhai", "--scene", SCENE],
        ));
        assert!(where_.contains("scripts/hud.rhai"), "{where_}");
        let packed = ok(&flint(&game, &["bundle", ".", "--dry-run"]));
        assert!(packed.contains("game.flintpack"), "{packed}");
        assert!(packed.contains("engine/schemas"), "{packed}");

        if !rendered {
            continue;
        }
        // The printed render wrote its file. Then a lit frame: the same
        // scene without the editor grid (whose lines alone spread a frame's
        // colours), not black and not flat. The old scaffold's room and
        // door measured a spread of 0.029 here; these measure 0.076 and up.
        assert!(game.join("renders/main.png").is_file(), "{template}");
        let plain = [
            "render",
            SCENE,
            "--output",
            "renders/plain.png",
            "--no-grid",
            "--width",
            "640",
            "--height",
            "360",
        ];
        ok(&flint(&game, &plain));
        let (mean, spread) = luma(&game.join("renders/plain.png"));
        assert!(mean > 0.08, "{template}: a dark frame, mean luma {mean:.3}");
        assert!(
            spread > 0.05,
            "{template}: a flat frame, spread {spread:.3}"
        );

        // The scripts run: half a second of on_update, with no error
        let o = flint(
            &game,
            &[
                "render",
                SCENE,
                "--output",
                "renders/stepped.png",
                "--width",
                "320",
                "--height",
                "180",
                "--scripts",
                "--time",
                "0.5",
            ],
        );
        let said = format!("{}{}", ok(&o), stderr(&o));
        assert!(said.contains("hud_controller"), "{template}: {said}");
        assert!(!said.contains(" error "), "{template}: {said}");

        // The pause menu, drawn as play draws it (#1228): the frame dims
        // under the veil and the focused Resume button is an ember bar
        let menu = |out: &str, more: &[&str]| {
            let mut args = vec![
                "render",
                SCENE,
                "--output",
                out,
                "--width",
                "960",
                "--height",
                "540",
                "--no-grid",
                "--scripts",
                "--time",
                "0.2",
                "--strict-scripts",
            ];
            args.extend_from_slice(more);
            ok(&flint(&game, &args));
            ember_pixels(&game.join(out))
        };
        let playing = menu("renders/playing.png", &[]);
        let paused = menu("renders/paused.png", &["--ui-show", "pause_menu"]);
        assert!(
            paused.0 > 6_000 && paused.0 > playing.0 * 4 + 1_000,
            "{template}: ember pixels {} paused, {} playing",
            paused.0,
            playing.0
        );
        assert!(
            paused.1 < playing.1 * 0.8,
            "{template}: the veil dims the frame, luma {:.3} paused against {:.3}",
            paused.1,
            playing.1
        );
        // Another button focused: the ember bar moves down to Quit
        let quit = menu(
            "renders/quit.png",
            &["--ui-show", "pause_menu", "--ui-focus", "quit"],
        );
        assert!(
            quit.2 > paused.2 + 60.0,
            "{template}: {} then {}",
            paused.2,
            quit.2
        );
    }
}

/// A PNG's pixels near the pause menu's ember (1.0, 0.58, 0.24): how many,
/// the frame's mean luma (0..1), and the ember pixels' mean row.
fn ember_pixels(png: &Path) -> (u32, f64, f64) {
    let img = image::open(png).expect("a PNG").to_rgb8();
    let (mut count, mut rows, mut luma) = (0u32, 0f64, 0f64);
    for (_, y, px) in img.enumerate_pixels() {
        let [r, g, b] = px.0.map(f64::from);
        luma += (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
        if (r - 255.0).abs() < 14.0 && (g - 148.0).abs() < 22.0 && (b - 61.0).abs() < 26.0 {
            count += 1;
            rows += y as f64;
        }
    }
    let n = (img.width() * img.height()) as f64;
    (
        count,
        luma / n,
        if count > 0 { rows / count as f64 } else { 0.0 },
    )
}

/// What the scene has to hold to be "a lit, playable scene": read from the
/// file, so a template edit that drops one fails here with its name.
#[test]
fn each_scene_has_a_camera_a_typed_light_or_sprites_and_a_hud() {
    for template in TEMPLATES {
        let dir = scratch(&format!("scene_{template}"));
        let (game, _) = init(&dir, &["--template", template]);
        let scene: toml::Table = std::fs::read_to_string(game.join(SCENE))
            .unwrap()
            .parse()
            .unwrap();
        assert!(scene.contains_key("camera"), "{template}: no [camera]");
        let entities = scene["entities"].as_table().unwrap();
        let has = |entity: &toml::Value, component: &str| entity.get(component).is_some();

        let hud = &entities["hud_controller"];
        assert_eq!(hud["script"]["source"].as_str(), Some("hud.rhai"));
        assert!(game.join("scripts/hud.rhai").is_file());
        for (name, entity) in entities {
            assert_ne!(
                entity.get("archetype").and_then(|a| a.as_str()),
                Some("furniture"),
                "{template}: {name}"
            );
            if let Some(script) = entity.get("script") {
                let source = script["source"].as_str().unwrap();
                assert!(game.join("scripts").join(source).is_file(), "{source}");
            }
        }

        if template == "2d" {
            assert_eq!(scene["camera"]["projection"].as_str(), Some("orthographic"));
            assert!(entities.values().filter(|e| has(e, "sprite")).count() > 2);
            continue;
        }
        // A light is a `light` table with a `type`; a `directional_light`
        // table is read by nothing
        let lights: Vec<_> = entities.values().filter(|e| has(e, "light")).collect();
        assert!(!lights.is_empty(), "{template}: no light");
        for light in lights {
            assert!(light["light"].get("type").is_some(), "{template}");
        }
        assert!(entities.values().all(|e| !has(e, "directional_light")));
        assert!(has(&entities["ground"], "collider"), "{template}");

        if template == "walk" {
            // A character starts facing +Z: what there is to see lies there
            let player = &entities["player"];
            assert!(has(player, "character_controller"));
            let z = |e: &toml::Value| e["transform"]["position"][2].as_float().unwrap();
            let player_z = z(player);
            for (name, entity) in entities {
                if name.starts_with("stone") || name == "plinth" {
                    assert!(z(entity) > player_z, "{name} is behind the player");
                }
            }
        }
    }
}

// ── Box 2: the agent file names only what exists ────────────────────

/// A Markdown file's inline code spans (outside fences), its fenced
/// lines, and all of its text.
struct Guide {
    spans: Vec<String>,
    fenced: Vec<String>,
    text: String,
}

fn guide(file: &Path) -> Guide {
    let text = std::fs::read_to_string(file).unwrap();
    let mut spans = Vec::new();
    let mut fenced = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            fenced.push(line.trim().to_string());
            continue;
        }
        for (i, part) in line.split('`').enumerate() {
            if i % 2 == 1 {
                spans.push(part.to_string());
            }
        }
    }
    assert!(!in_fence, "{}: an unclosed fence", file.display());
    Guide {
        spans,
        fenced,
        text,
    }
}

/// Whether a code span is a path: one word, with a slash or a file
/// extension, and none of the marks of a pattern, a flag or a key.
fn is_path(span: &str) -> bool {
    let plain = !span.contains(|c: char| c.is_whitespace() || "<>*=\"()[]{},".contains(c));
    let file = [".toml", ".rhai", ".md", ".rs", ".png"]
        .iter()
        .any(|ext| span.ends_with(ext));
    plain && !span.starts_with('-') && (span.contains('/') || file)
}

/// Every `flint <subcommand>` in a text: the word after each `flint `.
fn subcommands(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for (at, _) in text.match_indices("flint ") {
        let before = text[..at].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_' || c == '/') {
            continue;
        }
        let word: String = text[at + 6..]
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || *c == '-')
            .collect();
        if !word.is_empty() {
            found.insert(word);
        }
    }
    found
}

#[test]
fn the_agent_file_names_only_paths_and_commands_that_exist() {
    let repo = repo();
    let mut checked_paths = 0;
    let mut ran = 0;
    for template in TEMPLATES {
        for engine in ["path", "subtree", "none"] {
            let dir = scratch(&format!("guide_{template}_{engine}"));
            let (game, _) = init(&dir, &["--template", template, "--engine", engine]);
            for file in ["CLAUDE.md", "AGENTS.md"] {
                let guide = guide(&game.join(file));
                assert!(!guide.text.contains("{{"), "{file}: an unfilled key");
                assert!(!guide.text.contains("furniture` archetype on"), "{file}");
                // The commands that list what a script and a scene can name
                // are named, and no line says they are missing (#2190)
                for named in ["`flint script api`", "`flint schema --list`"] {
                    assert!(
                        file != "CLAUDE.md" || guide.text.contains(named),
                        "{template}/{engine} {file} doesn't name {named}"
                    );
                }
                let lower = guide.text.to_lowercase();
                for missing in ["no command lists", "no command that lists"] {
                    assert!(
                        !lower.contains(missing),
                        "{template}/{engine} {file} says {missing:?}"
                    );
                }

                // Paths: in the project, or (for `engine/...` in a subtree
                // project) in the engine that the subtree would bring
                for span in guide.spans.iter().filter(|s| is_path(s)) {
                    let path = span.trim_end_matches('/');
                    let there = if Path::new(path).is_absolute() {
                        Path::new(path).exists()
                    } else if game.join(path).exists() {
                        true
                    } else if engine == "subtree" {
                        match path.strip_prefix("engine") {
                            Some(rest) => repo.join(rest.trim_start_matches('/')).exists(),
                            None => false,
                        }
                    } else {
                        false
                    };
                    assert!(
                        there,
                        "{template}/{engine} {file} names `{span}`, which isn't there"
                    );
                    checked_paths += 1;
                }
                // A project with no engine names no engine path at all
                if engine == "none" {
                    assert!(
                        !guide.spans.iter().any(|s| s.starts_with("engine/")),
                        "{file}"
                    );
                }

                // Commands: every `flint <word>` is a subcommand
                for sub in subcommands(&guide.text) {
                    let o = flint(&game, &[&sub, "--help"]);
                    assert!(
                        o.status.success(),
                        "{template}/{engine} {file} names `flint {sub}`, which isn't a command:\n{}",
                        stderr(&o)
                    );
                }

                // And where the engine is there to answer, every `flint`
                // line in a code block works as written
                if engine == "path" {
                    for line in guide.fenced.iter().filter(|l| l.starts_with("flint ")) {
                        if run_line(&game, line).is_some() {
                            ran += 1;
                        }
                    }
                }
            }
        }
    }
    // The checks found something to check
    assert!(checked_paths > 60, "{checked_paths} paths");
    assert!(ran > 15, "{ran} commands");
}

#[test]
fn the_guides_checks_can_fail() {
    // The extractors, on text with known contents
    assert!(is_path("scenes/main.scene.toml"));
    assert!(is_path("flint.toml"));
    assert!(is_path("renders/"));
    assert!(!is_path("on_draw_ui"));
    assert!(!is_path("--width"));
    assert!(!is_path("[entities.<name>]"));
    assert!(!is_path("source = \"hud.rhai\""));
    let found =
        subcommands("Run `flint render x`, then flint play. The Flint engine; flint-engine.");
    assert_eq!(found.into_iter().collect::<Vec<_>>(), ["play", "render"]);
    assert_eq!(
        words("flint query \"entities where x == 1\" --scene s"),
        ["flint", "query", "entities where x == 1", "--scene", "s"]
    );
    // A command that doesn't exist is refused by the same call the test makes
    let dir = scratch("can_fail");
    assert!(!flint(&dir, &["serve-forever", "--help"]).status.success());
}

// ── Box 3: no engine schema is copied into the game ─────────────────

/// The names a schema directory defines: `components/*.toml` and
/// `archetypes/*.toml`, by the table each file declares.
fn schema_names(dir: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for (folder, table) in [("components", "component"), ("archetypes", "archetype")] {
        let Ok(files) = std::fs::read_dir(dir.join(folder)) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_none_or(|e| e != "toml") {
                continue;
            }
            let doc: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
            if let Some(declared) = doc.get(table).and_then(|t| t.as_table()) {
                names.extend(declared.keys().map(|k| format!("{table}.{k}")));
            }
        }
    }
    names
}

#[test]
fn no_engine_schema_is_copied_into_the_game() {
    let engine = schema_names(&repo().join("schemas"));
    assert!(engine.contains("component.transform") && engine.contains("archetype.character"));
    for template in TEMPLATES {
        for mode in ["path", "subtree", "none"] {
            let dir = scratch(&format!("schemas_{template}_{mode}"));
            let (game, _) = init(&dir, &["--template", template, "--engine", mode]);
            // The folders are there, and define nothing the engine does
            assert!(game.join("schemas/components").is_dir());
            assert!(game.join("schemas/archetypes").is_dir());
            let game_names = schema_names(&game.join("schemas"));
            let copied: Vec<_> = game_names.intersection(&engine).collect();
            assert!(copied.is_empty(), "{template}/{mode}: {copied:?}");
            // No engine directory is written either: it is named
            assert!(!game.join("engine").exists(), "{template}/{mode}");
            assert!(!game.join("schemas/constraints").exists());
        }
    }
}

// ── The engine modes, and what init refuses ─────────────────────────

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            copy_dir(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

#[test]
fn subtree_prints_the_git_commands_and_works_once_the_engine_is_there() {
    let dir = scratch("subtree");
    let (game, said) = init(&dir, &["--engine", "subtree"]);
    let manifest = std::fs::read_to_string(game.join("flint.toml")).unwrap();
    assert!(manifest.contains("schemas = [\"engine/schemas\", \"schemas\"]"));
    assert!(!game.join(".git").exists(), "init runs no git");

    // It says what to run, and that nothing loads before it
    let steps = next_steps(&said);
    assert!(
        steps.contains(&"git subtree add --prefix=engine flint-engine main --squash".to_string())
    );
    assert!(said.contains("schema directory"), "{said}");
    let before = flint(&game, &["validate", SCENE]);
    assert!(!before.status.success());
    let why = stderr(&before);
    assert!(why.contains("schema directory not found"), "{why}");
    assert!(why.contains("engine/schemas"), "{why}");

    // No copy of the menu helpers: the subtree brings the engine's
    assert!(!game.join("scripts/lib/menu.rhai").exists());
    let o = flint(&dir, &["init", "other"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let copy = std::fs::read_to_string(dir.join("other/scripts/lib/menu.rhai")).unwrap();
    let engines = std::fs::read_to_string(repo().join("scripts/lib/menu.rhai")).unwrap();
    assert!(
        copy.replace("\r\n", "\n")
            .ends_with(&engines.replace("\r\n", "\n")),
        "a path project's menu.rhai is the engine's, under a header"
    );

    // What the subtree brings, as far as the schemas and the script
    // modules: then the printed flint commands work, unedited
    copy_dir(&repo().join("schemas"), &game.join("engine/schemas"));
    copy_dir(
        &repo().join("scripts/lib"),
        &game.join("engine/scripts/lib"),
    );
    // And each package's manifest and schemas, which a subtree brings
    // beside the engine's: the walk's bodies are the physics package's
    // (#1617)
    for package in std::fs::read_dir(repo().join("packages")).unwrap() {
        let from = package.unwrap().path();
        let to = game.join("engine/packages").join(from.file_name().unwrap());
        std::fs::create_dir_all(&to).unwrap();
        std::fs::copy(from.join("package.toml"), to.join("package.toml")).unwrap();
        if from.join("schemas").is_dir() {
            copy_dir(&from.join("schemas"), &to.join("schemas"));
        }
    }
    for step in steps.iter().filter(|s| s.starts_with("flint ")) {
        let _ = run_line(&game, step);
    }
    // bundle.toml needs no mount: engine/schemas is in the game
    let bundle = std::fs::read_to_string(game.join("bundle.toml")).unwrap();
    assert!(!bundle.contains("[mount]"), "{bundle}");
    ok(&flint(&game, &["bundle", ".", "--dry-run"]));

    // #2358: a game whose menu document has another name bundles, though
    // an engine module names `ui/pause.ui.toml` in an example, as the menu
    // helper's header once did. The same name in the game's own script is
    // still refused.
    std::fs::rename(game.join("ui/pause.ui.toml"), game.join("ui/front.ui.toml")).unwrap();
    let hud = game.join("scripts/hud.rhai");
    let text = std::fs::read_to_string(&hud).unwrap();
    let (theirs, renamed) = (
        "load_ui(\"ui/pause.ui.toml\")",
        "load_ui(\"ui/front.ui.toml\")",
    );
    assert!(text.contains(theirs), "{text}");
    std::fs::write(&hud, text.replace(theirs, renamed)).unwrap();
    std::fs::write(
        game.join("engine/scripts/lib/example.rhai"),
        "//     load_ui(\"ui/pause.ui.toml\");\n",
    )
    .unwrap();
    ok(&flint(&game, &["bundle", ".", "--dry-run"]));
    std::fs::write(&hud, &text).unwrap();
    let o = flint(&game, &["bundle", ".", "--dry-run"]);
    let said = stdout(&o) + &stderr(&o);
    assert!(!o.status.success(), "{said}");
    assert!(
        said.contains("scripts/hud.rhai: 1 error") && said.contains("names `ui/pause.ui.toml`"),
        "{said}"
    );
    assert!(!said.contains("example.rhai"), "{said}");
}

#[test]
fn none_names_no_engine_and_says_what_that_costs() {
    let dir = scratch("none");
    let (game, said) = init(&dir, &["--engine", "none"]);
    let manifest = std::fs::read_to_string(game.join("flint.toml")).unwrap();
    assert!(manifest.contains("schemas = [\"schemas\"]"), "{manifest}");
    assert!(said.contains("Engine: none named"), "{said}");
    // It doesn't offer play: the player archetype resolves to nothing
    let steps = next_steps(&said);
    assert!(!steps.iter().any(|s| s.starts_with("flint play")), "{said}");
    for step in steps.iter().filter(|s| s.starts_with("flint ")) {
        let _ = run_line(&game, step);
    }
    // `flint check` says the one thing wrong, as a warning: no schema is
    // loaded. The built-in styles' components once made it look as if some
    // were, and every engine table an error (#1228). The pause menu's
    // module is the copy the project carries.
    let o = flint(&game, &["check", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("one JSON document");
    assert!(o.status.success(), "{}", stdout(&o));
    let codes: Vec<&str> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert_eq!(codes, ["no-schemas"], "{}", stdout(&o));
    assert!(game.join("scripts/lib/menu.rhai").is_file());

    // What it says is so: no engine component is known
    let o = flint(&game, &["schema", "transform"]);
    assert!(stdout(&o).contains("not found") || !o.status.success());
}

#[test]
fn path_names_a_checkout_and_refuses_what_isnt_one() {
    let dir = scratch("path");
    let repo = std::path::absolute(repo()).unwrap();
    let (game, said) = init(&dir, &["--engine-path", repo.to_str().unwrap()]);
    let manifest: toml::Table = std::fs::read_to_string(game.join("flint.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let schemas = manifest["project"]["schemas"].as_array().unwrap();
    assert_eq!(schemas.len(), 2);
    let engine = Path::new(schemas[0].as_str().unwrap());
    assert!(engine.is_absolute() && engine.join("components/transform.toml").is_file());
    assert!(!schemas[0].as_str().unwrap().contains('\\'), "{said}");
    assert_eq!(schemas[1].as_str(), Some("schemas"));

    // A directory that isn't a checkout, and a flag that doesn't apply
    let o = flint(&dir, &["init", "other", "--engine-path", "."]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("no Flint checkout"), "{}", stderr(&o));
    assert!(
        !dir.join("other").exists(),
        "nothing is written on a refusal"
    );
    let o = flint(
        &dir,
        &["init", "other", "--engine", "subtree", "--engine-path", "."],
    );
    assert!(!o.status.success());
    assert!(!dir.join("other").exists());
}

#[test]
fn a_directory_with_files_is_refused_and_force_overwrites_nothing() {
    let dir = scratch("force");
    let game = dir.join("game");
    std::fs::create_dir_all(game.join("scripts")).unwrap();
    std::fs::write(game.join("scripts/hud.rhai"), "// mine\n").unwrap();
    std::fs::write(game.join("notes.txt"), "keep me\n").unwrap();

    let o = flint(&dir, &["init", "game"]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("--force"), "{}", stderr(&o));
    assert!(
        !game.join("flint.toml").exists(),
        "nothing is written on a refusal"
    );

    let said = ok(&flint(&dir, &["init", "game", "--force"]));
    assert!(
        said.contains("scripts/hud.rhai") && said.contains("kept"),
        "{said}"
    );
    let read = |p: &str| std::fs::read_to_string(game.join(p)).unwrap();
    assert_eq!(read("scripts/hud.rhai"), "// mine\n");
    assert_eq!(read("notes.txt"), "keep me\n");
    assert!(game.join("flint.toml").is_file());
    assert!(game.join(SCENE).is_file());

    // An empty directory that already exists is fine, and so is `.`
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let said = ok(&flint(&empty, &["init", "."]));
    assert!(
        !next_steps(&said).iter().any(|s| s.starts_with("cd ")),
        "{said}"
    );
    let manifest = std::fs::read_to_string(empty.join("flint.toml")).unwrap();
    assert!(manifest.contains("id = \"empty\""), "{manifest}");

    // A name that would break the files it is written into
    let o = flint(&dir, &["init", "bad{name"]);
    assert!(!o.status.success());
    assert!(!dir.join("bad{name").exists());
}

// ── #1562: a package of the game's own ───────────────────────────────

/// A blank game with `flint init --package toy`, its box a spinner.
fn game_with_toy(dir: &Path) -> PathBuf {
    let (game, _) = init(dir, &["--template", "blank"]);
    let said = ok(&flint(&game, &["init", "--package", "toy"]));
    assert!(
        said.contains("added `toy = \"*\"` under [packages]"),
        "{said}"
    );
    let scene = game.join(SCENE);
    let text = std::fs::read_to_string(&scene).unwrap().replace(
        "[entities.box.rigidbody]",
        "[entities.box.toy_spin]\nspeed = 90.0\n[entities.box.rigidbody]",
    );
    std::fs::write(&scene, text).unwrap();
    game
}

fn json_of(dir: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::from_str(&stdout(&flint(dir, args))).expect("one JSON document")
}

#[test]
fn a_game_package_is_planned_into_a_launcher_and_named_when_unlisted() {
    let game = game_with_toy(&scratch("package_toy"));
    let toy = game.join("packages/toy");
    for file in ["package.toml", "schemas/components/toy_spin.toml"] {
        assert!(toy.join(file).is_file(), "{file}");
    }
    let plan = json_of(&game, &["--json", "build", "--dry-run"]);
    assert_eq!(
        plan["launcher"]["game_packages"],
        serde_json::json!(["toy"])
    );
    let argv: Vec<&str> = plan["argv"][0]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w.as_str())
        .collect();
    assert_eq!(argv[..4], ["cargo", "build", "-p", "flint-launch-game"]);

    // Unlisted, the scene's spinner names the line to add
    let manifest = game.join("flint.toml");
    let listed = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, listed.replace("toy = \"*\"\n", "")).unwrap();
    let check = json_of(&game, &["--json", "check", SCENE]);
    let named = check["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "unlisted-package")
        .unwrap_or_else(|| panic!("{check:#}"));
    assert_eq!(
        named["hint"],
        "add `toy = \"*\"` under [packages] in flint.toml"
    );

    // Its folder gone too, the stock launcher builds the game again
    std::fs::remove_dir_all(&toy).unwrap();
    let plan = json_of(&game, &["--json", "build", "--dry-run"]);
    assert_eq!(plan["launcher"]["crate"], "crates/flint-player", "{plan:#}");
}

/// #1608's done-when: `flint package list` and `used` name a game's own
/// package by tier `game`, and `used --write` adds its line back for the
/// scene that uses its component. Since #2197 the web takes a game package
/// with a player part in a web launcher of the game's: `flint export web`
/// refuses a `--player` that doesn't say it holds the package, before
/// anything is written, and takes one whose `player.json` does.
#[test]
fn a_game_package_is_listed_used_and_held_to_the_web_player() {
    let dir = scratch("package_toy_seen");
    let game = game_with_toy(&dir);

    let list = json_of(&game, &["--json", "package", "list"]);
    assert_eq!(list["game_dir"], "packages", "{list:#}");
    let toy = list["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "toy")
        .unwrap_or_else(|| panic!("toy is listed: {list:#}"));
    assert_eq!(toy["tier"], "game");
    assert_eq!(toy["file"], "packages/toy/package.toml");
    assert_eq!(toy["components"], serde_json::json!(["toy_spin"]));
    let text = ok(&flint(&game, &["package", "list"]));
    assert!(text.contains("\ntoy "), "{text}");
    assert!(
        text.contains(", 1 of them the game's own in packages\n"),
        "{text}"
    );

    let used = json_of(&game, &["--json", "package", "used"]);
    let toy = used["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "toy")
        .unwrap_or_else(|| panic!("toy is used: {used:#}"));
    assert_eq!(toy["tier"], "game");
    assert!(
        toy["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["kind"] == "component" && u["item"] == "toy_spin"),
        "{toy:#}"
    );
    let manifest = game.join("flint.toml");
    let listed = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, listed.replace("toy = \"*\"\n", "")).unwrap();
    let wrote = ok(&flint(&game, &["package", "used", "--write"]));
    let after = std::fs::read_to_string(&manifest).unwrap();
    assert!(after.contains("toy = \"*\""), "{wrote}\n{after}");

    // A player that would do for any engine package: its page and a wasm
    let player = dir.join("stand-in-player");
    std::fs::create_dir_all(&player).unwrap();
    std::fs::write(player.join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(player.join("player_bg.wasm"), [0u8, 97, 115, 109]).unwrap();
    let out = dir.join("site");
    let o = flint(
        &game,
        &[
            "export",
            "web",
            ".",
            "--player",
            player.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert!(!o.status.success(), "{}", stdout(&o));
    let said = stderr(&o);
    assert!(
        said.contains("takes toy 0.1.0 (the game's own), and it holds none"),
        "{said}"
    );
    assert!(!out.join("games.json").exists() && !out.join("index.html").exists());

    // A player built with it says so, and the export takes it
    std::fs::write(
        player.join("player.json"),
        r#"{"format": "flint-web-player", "packages": ["engine", "toy"], "every_package": true,
            "lacks": [], "features": [],
            "built_in": [{"name": "toy", "version": "0.1.0", "source": null}]}"#,
    )
    .unwrap();
    let o = flint(
        &game,
        &[
            "--json",
            "export",
            "web",
            ".",
            "--player",
            player.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let doc: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["built_in"][0]["name"], "toy", "{doc:#}");
    let listing: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("games.json")).unwrap()).unwrap();
    assert_eq!(
        listing["games"][0]["built_in"],
        serde_json::json!([{"name": "toy", "version": "0.1.0", "source": null}])
    );
}

/// #1641's done-when: the stock flint, built without the game's own `toy`,
/// names a script's call of `toy_spinners` as the package's with `flint
/// build` as the fix, never `--allow`; a function no package has keeps
/// `unknown-function` and its hint; and with `toy` left out of
/// [packages], the call names the line to add.
#[test]
fn a_flint_without_a_listed_package_names_its_script_function_and_the_build() {
    let game = game_with_toy(&scratch("package_toy_script"));
    std::fs::write(
        game.join("scripts/toy_probe.rhai"),
        "fn on_update() {
    let n = toy_spinners();
    let m = toy_spinnerz();
}
",
    )
    .unwrap();
    let on_probe = |check: &serde_json::Value| -> Vec<serde_json::Value> {
        check["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| {
                d["file"]
                    .as_str()
                    .is_some_and(|f| f.ends_with("toy_probe.rhai"))
            })
            .cloned()
            .collect()
    };

    let check = json_of(&game, &["--json", "check"]);
    let found = on_probe(&check);
    assert_eq!(found.len(), 2, "{check:#}");
    let (ours, typo) = (&found[0], &found[1]);
    assert_eq!(ours["code"], "unbuilt-package", "{check:#}");
    assert_eq!(ours["line"], 2, "{check:#}");
    let message = ours["message"].as_str().unwrap();
    assert!(
        message.contains("`toy_spinners`") && message.contains("`toy` package"),
        "{message}"
    );
    let hint = ours["hint"].as_str().unwrap();
    assert!(
        hint.contains("flint build") && !hint.contains("--allow"),
        "{hint}"
    );
    // The project's own line says the same of flint.toml, once
    assert!(
        check["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "unbuilt-package" && d["file"] == "flint.toml"),
        "{check:#}"
    );
    // A name no package has is today's unknown function, `--allow` and all
    assert_eq!(typo["code"], "unknown-function", "{check:#}");
    assert_eq!(typo["line"], 3, "{check:#}");
    let typo_hint = typo["hint"].as_str().unwrap();
    assert!(typo_hint.contains("--allow"), "{typo_hint}");

    // `flint script check` is the same pass
    let script = json_of(&game, &["--json", "script", "check"]);
    assert_eq!(
        on_probe(&script)[0]["code"],
        "unbuilt-package",
        "{script:#}"
    );

    // Left out of [packages], the call names the line to add
    let manifest = game.join("flint.toml");
    let listed = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        listed.replace(
            "toy = \"*\"
",
            "",
        ),
    )
    .unwrap();
    let check = json_of(&game, &["--json", "check"]);
    let found = on_probe(&check);
    assert_eq!(found[0]["code"], "unlisted-package", "{check:#}");
    assert_eq!(
        found[0]["hint"],
        "add `toy = \"*\"` under [packages] in flint.toml"
    );
    assert_eq!(found[1]["code"], "unknown-function", "{check:#}");
}

/// Removes the launcher a test's build wrote into the engine, whatever
/// the test did: a member naming a crate that is gone fails the workspace.
struct Launcher(PathBuf);

impl Drop for Launcher {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ── #1607: a game's own binary with a package of the game's own ──────

/// The scratch game's own binary (#1532): a `PlayerApp` around the scene
/// named on its command line, as `cave_game` embeds one, after handing the
/// kernel the toy package's part.
const GAME_MAIN: &str = r#"//! A game's own binary with the game's own `toy` package (#1607).
use anyhow::Context;
use winit::event_loop::{ControlFlow, EventLoop};

fn main() -> anyhow::Result<()> {
    flint_player::packages::launch_with(&[&toy_package::player::PACKAGE]);
    flint_player::logging::init(&flint_player::logging::LogArgs::default());
    let scene = std::env::args().nth(1).context("the scene to play")?;
    let path = std::path::Path::new(&scene);
    let (schemas, dirs) = flint_schema::SchemaRegistry::resolve(Some(path), &[] as &[&str])?;
    let (world, file) = flint_scene::load_scene(&scene, &schemas)?;
    let input = file.scene.input_config.clone();
    let mut player = flint_player::PlayerApp::new(world, scene.clone(), false, None, input);
    player.apply_scene_settings(&file);
    player.set_schemas(schemas, dirs);
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    event_loop.run_app(&mut player)?;
    if let Some(failure) = player.run_failure() {
        anyhow::bail!(failure);
    }
    Ok(())
}
"#;

/// A blank game whose root is a crate of its own on this tree's
/// flint-player (`spin-game`, its `main` [`GAME_MAIN`]), then `flint init
/// --package toy`, which gives that crate the package's.
fn game_binary_with_toy(dir: &Path) -> (PathBuf, String) {
    let (game, _) = init(dir, &["--template", "blank"]);
    let engine = repo().canonicalize().unwrap();
    let crates = engine.join("crates").to_string_lossy().replace('\\', "/");
    let crates = crates.trim_start_matches("//?/");
    let engine = engine.to_string_lossy().replace('\\', "/");
    let engine = engine.trim_start_matches("//?/");
    std::fs::write(
        game.join("Cargo.toml"),
        format!(
            "[package]\nname = \"spin-game\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [workspace]\n\n[dependencies]\n\
             flint-player = {{ path = \"{crates}/flint-player\", default-features = false }}\n\
             flint-scene = {{ path = \"{crates}/flint-scene\" }}\n\
             flint-schema = {{ path = \"{crates}/flint-schema\" }}\n\
             winit = \"0.30\"\nanyhow = \"1.0\"\n\n\
             [patch.crates-io]\n\
             egui-winit = {{ path = \"{engine}/vendor/egui-winit\" }}\n\
             mach-dxcompiler-rs = {{ path = \"{engine}/vendor/static-dxc\" }}\n"
        ),
    )
    .unwrap();
    std::fs::create_dir_all(game.join("src")).unwrap();
    std::fs::write(game.join("src/main.rs"), GAME_MAIN).unwrap();
    // The engine's versions, so the game's lock resolves what the engine builds
    std::fs::copy(repo().join("Cargo.lock"), game.join("Cargo.lock")).unwrap();
    let said = ok(&flint(&game, &["init", "--package", "toy"]));
    (game, said)
}

/// #1607 in a dry run: `flint init --package toy` gives the game's own
/// crate the package's and says the line its `main` hands over, and `flint
/// build` plans the binary's run with the package's player part, beside the
/// launcher that builds it into the stock pair.
#[test]
fn a_games_own_binary_is_planned_with_the_games_own_package() {
    let (game, said) = game_binary_with_toy(&scratch("package_game_binary"));
    assert!(
        said.contains("Cargo.toml: added `toy-package` under the game binary `spin-game`'s"),
        "{said}"
    );
    assert!(
        said.contains("flint_player::packages::launch_with(&[&toy_package::player::PACKAGE]);"),
        "{said}"
    );
    let cargo = std::fs::read_to_string(game.join("Cargo.toml")).unwrap();
    assert!(
        cargo.contains(
            "toy-package = { path = \"packages/toy/crates/toy-package\", features = [\"player\"] }"
        ),
        "{cargo}"
    );
    // A second run keeps the line it wrote
    let again = ok(&flint(&game, &["init", "--package", "toy", "--force"]));
    assert!(again.contains("already has `toy-package`"), "{again}");

    let plan = json_of(&game, &["--json", "build", "--dry-run"]);
    assert_eq!(
        plan["games"][0]["game_packages"],
        serde_json::json!(["toy"]),
        "{plan:#}"
    );
    let features: Vec<&str> = plan["games"][0]["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f.as_str())
        .collect();
    assert!(features.contains(&"toy-package/player"), "{features:?}");
    assert_eq!(
        plan["launcher"]["game_packages"],
        serde_json::json!(["toy"])
    );

    // Without the dependency, the plan names both lines to write
    std::fs::write(
        game.join("Cargo.toml"),
        cargo.replace(
            "toy-package = { path = \"packages/toy/crates/toy-package\", features = [\"player\"] }\n",
            "",
        ),
    )
    .unwrap();
    let o = flint(&game, &["build", "--dry-run"]);
    assert!(!o.status.success());
    let e = stderr(&o);
    assert!(e.contains("doesn't depend on `toy-package`"), "{e}");
    assert!(
        e.contains("launch_with(&[&toy_package::player::PACKAGE])"),
        "{e}"
    );
}

/// #1607's done-when, built for real into a target folder of its own: the
/// scratch game's own `PlayerApp` binary, with `flint init --package toy`,
/// plays a scene whose `toy_spin` turns. The box's script waits half a
/// second, then logs the package's spinner count and the box's turn and
/// quits; a binary without the package would refuse the list before its
/// window. Minutes, and a window; run it with `--ignored`.
#[test]
#[ignore = "a real flint build into its own target folder, and a window"]
fn a_games_own_binary_plays_the_games_own_package() {
    let (game, _) = game_binary_with_toy(&scratch("package_game_binary_build"));
    let _launcher = Launcher(repo().join("launch/game"));
    let scene = game.join(SCENE);
    let text = std::fs::read_to_string(&scene).unwrap().replace(
        "[entities.box.rigidbody]",
        "[entities.box.toy_spin]\nspeed = 90.0\n[entities.box.script]\nsource = \"spin.rhai\"\n\
         [entities.box.rigidbody]",
    );
    std::fs::write(&scene, text).unwrap();
    std::fs::write(
        game.join("scripts/spin.rhai"),
        "fn on_update() {\n    if total_time() > 0.5 {\n        \
         let r = get_rotation(self_entity());\n        \
         log_warn(`toy: ${toy_spinners()} spinner, turned ${r.y} degrees`);\n        \
         quit_game();\n    }\n}\n",
    )
    .unwrap();
    let target = scratch("package_game_binary_target");
    let o = Command::new(FLINT)
        .args(["build"])
        .current_dir(&game)
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .unwrap();
    ok(&o);
    let exe = format!("spin-game{}", std::env::consts::EXE_SUFFIX);
    let o = Command::new(target.join("debug").join(exe))
        .args([SCENE])
        .current_dir(&game)
        .output()
        .unwrap();
    let said = stderr(&o);
    assert!(o.status.success(), "{said}");
    let line = said
        .lines()
        .find(|l| l.contains("toy: "))
        .unwrap_or_else(|| panic!("no spinner line:\n{said}"));
    assert!(line.contains("toy: 1 spinner, turned "), "{line}");
    let turned: f64 = line
        .rsplit("turned ")
        .next()
        .and_then(|t| t.split_whitespace().next())
        .and_then(|d| d.parse().ok())
        .unwrap_or_else(|| panic!("{line}"));
    // From the scene's 30 degrees, at 90 a second, half a second in
    assert!(turned > 60.0, "{line}");
}

/// #1562's done-when, built for real into a target folder of its own (so
/// the `flint` the other tests run is never replaced): the game's flint
/// runs the package's command and checks the scene clean, its playtest
/// hears the package's script function, and with the folder and its line
/// deleted the game builds again. Between builds the launcher is parked
/// out of the engine (#1608), the lock as it was, and a second build with
/// nothing changed compiles nothing. Minutes; run it with `--ignored`.
#[test]
#[ignore = "a real flint build into its own target folder"]
fn a_game_package_builds_into_the_games_flint_and_player() {
    let game = game_with_toy(&scratch("package_build"));
    let _launcher = Launcher(repo().join("launch/game"));
    let scene = game.join(SCENE);
    let text = std::fs::read_to_string(&scene).unwrap().replace(
        "[entities.box.toy_spin]",
        "[entities.box.script]\nsource = \"spin.rhai\"\n[entities.box.toy_spin]",
    );
    std::fs::write(&scene, text).unwrap();
    std::fs::write(
        game.join("scripts/spin.rhai"),
        "fn on_update() {\n    if total_time() > 0.5 {\n        \
         test_assert(toy_spinners() == 1, \"one spinner\");\n        test_pass();\n    }\n}\n",
    )
    .unwrap();
    let target = scratch("package_build_target");
    let lock = repo().join("Cargo.lock");
    let lock_before = std::fs::read(&lock).unwrap();
    let build = || {
        let o = Command::new(FLINT)
            .args(["build"])
            .current_dir(&game)
            .env("CARGO_TARGET_DIR", &target)
            .output()
            .unwrap();
        ok(&o);
        stderr(&o)
    };
    let first = build();
    assert!(first.contains("Compiling flint-launch-game"), "{first}");
    // The engine as the build found it, the launcher waiting in the target
    assert!(
        !repo().join("launch/game").exists(),
        "the launcher is parked, not left in the workspace"
    );
    assert!(target.join("flint-launch/game/Cargo.toml").is_file());
    assert!(
        std::fs::read(&lock).unwrap() == lock_before,
        "the lock as it was"
    );
    let again = build();
    assert!(
        !again.contains("Compiling flint-launch-game"),
        "the parked launcher comes back compiled:
{again}"
    );
    // The game's own flint, beside no other game's (#2216)
    let exe = format!("flint{}", std::env::consts::EXE_SUFFIX);
    let kept = target.join("debug/flint-games/game");
    let built = kept.join(exe);
    let run = |args: &[&str]| {
        let o = Command::new(&built)
            .args(args)
            .current_dir(&game)
            .output()
            .unwrap();
        ok(&o)
    };
    assert!(run(&["toy", "spins", SCENE]).contains("box: 90 degrees a second"));
    run(&["check"]);
    assert!(run(&["playtest", SCENE]).starts_with("PASS"));

    let manifest = game.join("flint.toml");
    let listed = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, listed.replace("toy = \"*\"\n", "")).unwrap();
    std::fs::remove_dir_all(game.join("packages/toy")).unwrap();
    build();
    assert!(
        !repo().join("launch/game").exists(),
        "the old launcher is gone"
    );
    assert!(
        !target.join("flint-launch/game").exists(),
        "and its parked copy"
    );
    assert!(
        !kept.exists(),
        "and the game's own pair: the stock one is its"
    );
}
