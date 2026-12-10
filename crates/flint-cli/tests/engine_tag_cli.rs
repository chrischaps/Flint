//! #2176's done-when, with the real binary: a game whose `flint.toml`
//! names `[engine] tag` builds on that release of the engine, checked out
//! in the user cache, with no `engine/` of its own (ADR 0145 section 11).
//!
//! The engine repository is a throwaway `file://` one made in the test,
//! holding what `flint build --dry-run` and `flint check` read of an engine
//! (the workspace's and launchers' `Cargo.toml`, every `package.toml` and
//! schema), with annotated `engine-v<api>` tags in the release workflow's
//! form. Each run keeps its mirror and checkouts in a cache of its own
//! (`FLINT_PACKAGE_CACHE`), so nothing reaches GitHub. Games are in the
//! system temp folder, outside the engine.
//!
//! What isn't run here: the real `cargo build` in the checkout (a whole
//! engine). That was run by hand for #2176's PR: a game on a tag of this
//! tree built and played.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("flint-engine-tag-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn said(o: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args([
            "-c",
            "user.name=flint-test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "core.autocrlf=false",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(o.status.success(), "git {args:?}: {}", said(&o));
}

fn url_of(dir: &Path) -> String {
    let p = dir.to_string_lossy().replace('\\', "/");
    format!("file:///{}", p.trim_start_matches('/'))
}

fn copy(from: &Path, to: &Path) {
    if from.is_dir() {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            copy(&entry.path(), &to.join(entry.file_name()));
        }
    } else if from.is_file() {
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(from, to).unwrap();
    }
}

/// The kernel's `api` in this tree.
fn api() -> semver::Version {
    let text = std::fs::read_to_string(repo().join("packages/engine/package.toml")).unwrap();
    let t: toml::Table = text.parse().unwrap();
    semver::Version::parse(t["package"]["api"].as_str().unwrap()).unwrap()
}

/// A next minor of `v`, the next breaking release below 1.0.
fn next_minor(v: &semver::Version) -> semver::Version {
    semver::Version::new(v.major, v.minor + 1, 0)
}

/// The engine repository at `dir`: what an engine checkout is to the plan
/// and the schema resolver, its kernel at `api`, tagged `engine-v<api>`.
fn engine_remote(dir: &Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    let root = repo();
    for file in [
        "Cargo.toml",
        "crates/flint-core/Cargo.toml",
        "crates/flint-player/Cargo.toml",
        "crates/flint-cli/Cargo.toml",
    ] {
        copy(&root.join(file), &dir.join(file));
    }
    copy(&root.join("schemas"), &dir.join("schemas"));
    // The script modules a game imports from the engine (#2245)
    copy(&root.join("scripts/lib"), &dir.join("scripts/lib"));
    for entry in std::fs::read_dir(root.join("packages")).unwrap() {
        let pkg = entry.unwrap().path();
        let name = pkg.file_name().unwrap();
        let to = dir.join("packages").join(name);
        copy(&pkg.join("package.toml"), &to.join("package.toml"));
        copy(&pkg.join("schemas"), &to.join("schemas"));
    }
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "uploadpack.allowFilter", "true"]);
    git(dir, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "the engine"]);
    tag_engine(dir, &api(), "the kernel as this tree has it");
    url_of(dir)
}

/// The kernel at `v`: its `api` set, every package's `engine` range moved
/// to admit it (as a kernel release re-releases them), committed and
/// tagged `engine-v<v>` with `notes`.
fn engine_release(dir: &Path, v: &semver::Version, notes: &str) {
    let caret = if v.major > 0 {
        format!("^{}", v.major)
    } else {
        format!("^0.{}", v.minor)
    };
    for entry in std::fs::read_dir(dir.join("packages")).unwrap() {
        let pkg = entry.unwrap().path();
        let file = pkg.join("package.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let kernel = pkg.file_name().unwrap() == "engine";
        let out: String = text
            .split_inclusive('\n')
            .map(|l| {
                let ending = &l[l.trim_end_matches(['\r', '\n']).len()..];
                if kernel && l.starts_with("api = ") {
                    format!("api = \"{v}\"{ending}")
                } else if !kernel && l.starts_with("engine = ") {
                    format!("engine = \"{caret}\"{ending}")
                } else {
                    l.to_string()
                }
            })
            .collect();
        std::fs::write(&file, out).unwrap();
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", &format!("engine {v}")]);
    tag_engine(dir, v, notes);
}

fn tag_engine(dir: &Path, v: &semver::Version, notes: &str) {
    let file = dir.join(".git").join("TAG_MSG");
    std::fs::write(
        &file,
        format!(
            "[package]\nname = \"engine\"\nversion = \"{v}\"\napi = \"{v}\"\n\nNotes:\n- {notes}\n"
        ),
    )
    .unwrap();
    let file = file.to_string_lossy().into_owned();
    git(
        dir,
        &[
            "tag",
            "-a",
            "-f",
            &format!("engine-v{v}"),
            "-F",
            &file,
            "--cleanup=verbatim",
        ],
    );
}

/// A `flint init` game in `dir` on `engine-v<api>` of `url`: no `engine/`,
/// its schemas `engine/schemas` then its own.
fn game_on_tag(dir: &Path, url: &str, v: &semver::Version) -> PathBuf {
    let o = Command::new(FLINT)
        .args(["init", "game", "--template", "blank", "--engine", "none"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    let file = game.join("flint.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace(
        "schemas = [\"schemas\"]",
        "schemas = [\"engine/schemas\", \"schemas\"]",
    );
    assert!(text.contains("engine/schemas"), "{text}");
    let at = text.find("[packages]").expect("init writes [packages]");
    let text = format!(
        "{}[engine]\ntag = \"engine-v{v}\"\ngit = \"{url}\"\n\n{}",
        &text[..at],
        &text[at..]
    );
    std::fs::write(&file, text).unwrap();
    game
}

/// `flint <args>` in `game`, its mirrors and engines in `cache`.
fn flint(game: &Path, cache: &Path, args: &[&str]) -> Output {
    Command::new(FLINT)
        .args(args)
        .current_dir(game)
        .env("FLINT_PACKAGE_CACHE", cache)
        .env_remove("FLINT_PACKAGE_SOURCE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("flint runs")
}

fn ok_json(game: &Path, cache: &Path, args: &[&str]) -> serde_json::Value {
    let mut words = vec!["--json"];
    words.extend_from_slice(args);
    let o = flint(game, cache, &words);
    assert!(o.status.success(), "flint {args:?}: {}", said(&o));
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", said(&o)))
}

fn lock_engine(game: &Path) -> toml::Table {
    let text = std::fs::read_to_string(game.join("flint.lock")).unwrap();
    let t: toml::Table = text.parse().unwrap();
    t["engine"].as_table().unwrap().clone()
}

/// Every file of `dir` but `.flint/` (per machine), by path, with its bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel == ".flint" {
                continue;
            }
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The first box, as far as a test goes without compiling an engine: a
/// game with no `engine/` and `[engine] tag` naming a throwaway remote's
/// tag is refused by `flint check` until `flint build` has checked the tag
/// out, then plans its build in that checkout (in the cache, not the
/// game), records it, locks the engine's url, tag and commit, and checks
/// clean through the checkout's schemas.
#[test]
fn a_game_on_an_engine_tag_builds_in_a_cached_checkout() {
    let dir = scratch("builds");
    let url = engine_remote(&dir.join("remote"));
    let cache = dir.join("cache");
    let v = api();
    let game = game_on_tag(&dir, &url, &v);
    assert!(!game.join("engine").exists());

    // Before a build: no checkout, and the check says what to run
    let o = flint(&game, &cache, &["check", "."]);
    assert!(!o.status.success(), "{}", said(&o));
    assert!(said(&o).contains("run `flint build`"), "{}", said(&o));

    let plan = ok_json(&game, &cache, &["build", "--dry-run"]);
    let engine = PathBuf::from(plan["engine"].as_str().expect("the plan names its engine"));
    let engines = cache.join("engines");
    assert!(
        engine.starts_with(&engines)
            || engine
                .to_string_lossy()
                .replace('\\', "/")
                .starts_with(&engines.to_string_lossy().replace('\\', "/")),
        "{} under {}",
        engine.display(),
        engines.display()
    );
    assert!(
        engine.ends_with(format!("engine-v{v}")),
        "{}",
        engine.display()
    );
    assert!(engine.join("packages/engine/package.toml").is_file());
    assert!(
        !game.join("engine").exists(),
        "nothing is written into the game's engine/"
    );

    let record = std::fs::read_to_string(game.join(".flint/engine.toml")).unwrap();
    let record: toml::Table = record.parse().unwrap();
    assert_eq!(
        record["tag"].as_str(),
        Some(format!("engine-v{v}").as_str())
    );
    assert_eq!(record["source"].as_str(), Some(url.as_str()));

    let locked = lock_engine(&game);
    assert_eq!(locked["source"].as_str(), Some(url.as_str()), "{locked:?}");
    assert_eq!(
        locked["tag"].as_str(),
        Some(format!("engine-v{v}").as_str())
    );
    assert_eq!(locked["api"].as_str(), Some(v.to_string().as_str()));
    assert_eq!(locked["commit"].as_str(), record["commit"].as_str());

    // Read through the checkout now
    let o = flint(&game, &cache, &["check", "."]);
    assert!(o.status.success(), "{}", said(&o));

    // A second build fetches nothing, even offline
    let again = ok_json(
        &game,
        &cache,
        &["build", "--dry-run", "--offline", "--locked"],
    );
    assert_eq!(again["engine"], plan["engine"]);

    // A bundle packs the release's schemas, not those of the tree the
    // running flint was built from
    let o = flint(&game, &cache, &["bundle", "."]);
    assert!(o.status.success(), "{}", said(&o));
    let words = said(&o);
    assert!(
        words.contains(&format!("engine/schemas from engine-v{v}")),
        "{words}"
    );
    let shown = engine.to_string_lossy().replace('\\', "/");
    assert!(words.contains(&shown), "the checkout's schemas: {words}");
}

/// #2245: a tagged game imports the engine's script modules from the
/// checkout, as a subtree game does from `engine/`. Its `hud.rhai` does
/// `import "menu"` with no `scripts/lib/menu.rhai` of its own (a subtree
/// game's template has none): `flint check` finds the engine's, a playtest
/// runs it with no script error, and `flint bundle` packs it at
/// `engine/scripts/lib/menu.rhai`, the checkout's bytes, where the bundled
/// game's search looks.
#[test]
fn a_tagged_game_imports_a_module_the_engine_ships() {
    let dir = scratch("imports");
    let url = engine_remote(&dir.join("remote"));
    let cache = dir.join("cache");
    let v = api();
    let game = game_on_tag(&dir, &url, &v);
    let own = game.join("scripts/lib/menu.rhai");
    std::fs::remove_file(&own).unwrap();
    let hud = std::fs::read_to_string(game.join("scripts/hud.rhai")).unwrap();
    assert!(hud.contains("import \"menu\""), "{hud}");

    let plan = ok_json(&game, &cache, &["build", "--dry-run"]);
    let engine = PathBuf::from(plan["engine"].as_str().unwrap());
    let shipped = engine.join("scripts/lib/menu.rhai");
    assert!(shipped.is_file(), "the release ships the module");

    // The search reaches the checkout: no missing-module
    let o = flint(&game, &cache, &["check", "."]);
    assert!(o.status.success(), "{}", said(&o));
    let o = flint(
        &game,
        &cache,
        &[
            "asset",
            "where",
            "scripts",
            "lib/menu.rhai",
            "--scene",
            "scenes/main.scene.toml",
        ],
    );
    assert!(o.status.success(), "{}", said(&o));
    let shown = shipped.to_string_lossy().replace('\\', "/");
    assert!(
        said(&o).contains(&shown),
        "found in the checkout: {}",
        said(&o)
    );

    // Played: the import loads
    let report = ok_json(
        &game,
        &cache,
        &["playtest", "scenes/main.scene.toml", "--exit-after", "0.5"],
    );
    assert_eq!(report["passed"], true, "{report}");
    assert_eq!(
        report["script_errors"].as_array().map(Vec::len),
        Some(0),
        "{report}"
    );

    // Bundled: the module is packed where the bundle's search looks
    // (`--list`'s lines: bytes, part, bundle path)
    let o = flint(&game, &cache, &["bundle", ".", "--dry-run", "--list"]);
    assert!(o.status.success(), "{}", said(&o));
    let listed = said(&o);
    let line = listed
        .lines()
        .find(|l| l.trim_end().ends_with(" engine/scripts/lib/menu.rhai"))
        .unwrap_or_else(|| panic!("the engine's module is packed: {listed}"));
    let bytes: u64 = line.split_whitespace().next().unwrap().parse().unwrap();
    assert_eq!(bytes, std::fs::metadata(&shipped).unwrap().len(), "{line}");
}

/// A bundle of a tagged game with no checkout yet is refused, naming
/// `flint build`, rather than packing another engine's schemas.
#[test]
fn a_bundle_before_the_build_names_flint_build() {
    let dir = scratch("bundle");
    let url = engine_remote(&dir.join("remote"));
    let cache = dir.join("cache");
    let game = game_on_tag(&dir, &url, &api());
    let o = flint(&game, &cache, &["bundle", "."]);
    assert!(!o.status.success(), "{}", said(&o));
    assert!(said(&o).contains("run `flint build`"), "{}", said(&o));
    assert!(!game.join("dist").exists());
}

/// The second box: `flint package update engine@^<next>` moves `[engine]
/// tag` and the lock, and no other file of the game; each release's notes
/// between are said. A plain `update engine` stays inside the caret on the
/// tag now, naming the newer release past it.
#[test]
fn update_engine_moves_the_tag_and_the_lock_and_no_other_file() {
    let dir = scratch("update");
    let remote = dir.join("remote");
    let url = engine_remote(&remote);
    let cache = dir.join("cache");
    let v = api();
    let game = game_on_tag(&dir, &url, &v);
    ok_json(&game, &cache, &["build", "--dry-run"]);

    let next = next_minor(&v);
    engine_release(&remote, &next, "renames camera.fov to camera.fov_degrees");
    let before = files(&game);

    // Inside the caret: nothing moves, and the newer release is named
    let stay = ok_json(&game, &cache, &["package", "update", "engine"]);
    assert_eq!(stay["written"], false, "{stay:#}");
    let words = stay["said"].to_string();
    assert!(words.contains(&format!("{next} is newer")), "{words}");
    assert_eq!(files(&game), before);

    let caret = if next.major > 0 {
        format!("^{}", next.major)
    } else {
        format!("^0.{}", next.minor)
    };
    let moved = ok_json(
        &game,
        &cache,
        &["package", "update", &format!("engine@{caret}")],
    );
    assert_eq!(moved["written"], true, "{moved:#}");
    let words = moved["said"].to_string();
    assert!(
        words.contains("camera.fov_degrees"),
        "the notes between are said: {words}"
    );

    let after = files(&game);
    let changed: Vec<&String> = after
        .keys()
        .chain(before.keys())
        .filter(|k| after.get(*k) != before.get(*k))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(
        changed,
        ["flint.lock", "flint.toml"],
        "only the tag and the lock move"
    );
    let toml_before = String::from_utf8_lossy(&before["flint.toml"]).into_owned();
    let toml_after = String::from_utf8_lossy(&after["flint.toml"]).into_owned();
    assert_eq!(
        toml_after,
        toml_before.replace(&format!("engine-v{v}\""), &format!("engine-v{next}\"")),
        "one line of flint.toml moves"
    );
    let locked = lock_engine(&game);
    assert_eq!(
        locked["tag"].as_str(),
        Some(format!("engine-v{next}").as_str())
    );
    assert_eq!(locked["api"].as_str(), Some(next.to_string().as_str()));

    // The checkout of the new tag is the one the next build uses
    let plan = ok_json(&game, &cache, &["build", "--dry-run", "--locked"]);
    assert!(
        plan["engine"]
            .as_str()
            .unwrap()
            .ends_with(&format!("engine-v{next}")),
        "{}",
        plan["engine"]
    );
}

/// The third box: a game with an `engine/` subtree and an `[engine]` table
/// is refused, naming both.
#[test]
fn a_subtree_and_a_tag_are_refused_naming_both() {
    let dir = scratch("both");
    let url = url_of(&dir.join("remote"));
    let cache = dir.join("cache");
    let game = game_on_tag(&dir, &url, &api());
    let subtree = game.join("engine");
    std::fs::create_dir_all(subtree.join("crates/flint-core")).unwrap();
    std::fs::write(subtree.join("crates/flint-core/Cargo.toml"), "").unwrap();
    for args in [&["build", "--dry-run"][..], &["check", "."]] {
        let o = flint(&game, &cache, args);
        assert!(!o.status.success(), "{args:?}: {}", said(&o));
        let words = said(&o);
        assert!(words.contains(&format!("engine-v{}", api())), "{words}");
        assert!(words.contains("subtree"), "{words}");
        assert!(words.contains("keep one"), "{words}");
    }
    assert!(!cache.exists(), "nothing was fetched");
}

/// A tag moved on the remote under the lock: a plain build keeps the
/// lock's commit, and `--locked` refuses, naming both commits.
#[test]
fn a_tag_moved_under_the_lock_is_refused_by_locked() {
    let dir = scratch("moved");
    let remote = dir.join("remote");
    let url = engine_remote(&remote);
    let cache = dir.join("cache");
    let v = api();
    let game = game_on_tag(&dir, &url, &v);
    ok_json(&game, &cache, &["build", "--dry-run"]);
    let was = lock_engine(&game)["commit"].as_str().unwrap().to_string();

    std::fs::write(remote.join("MOVED"), "the tag moves\n").unwrap();
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "moved"]);
    tag_engine(&remote, &v, "the same api, another commit");

    let o = flint(&game, &cache, &["build", "--dry-run", "--locked"]);
    assert!(!o.status.success(), "{}", said(&o));
    let words = said(&o);
    assert!(words.contains("--locked"), "{words}");
    assert!(words.contains(&was), "{words}");

    let kept = ok_json(&game, &cache, &["build", "--dry-run"]);
    assert!(kept["engine"].is_string());
    assert_eq!(lock_engine(&game)["commit"].as_str(), Some(was.as_str()));
}
