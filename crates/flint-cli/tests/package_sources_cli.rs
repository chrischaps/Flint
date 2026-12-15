//! #2171's done-when, with the real binary: a `[packages]` line names a git
//! repository's tag or a folder, and `flint build` fetches it, picks the
//! release, writes it out for this engine and plans it into the game's
//! launcher (ADR 0145 sections 4 to 7 and 9).
//!
//! The repository is a throwaway `file://` one of the toy fixture's
//! releases, made in the test: three releases that meet `^0.1`-era engines,
//! one that needs a kernel this engine isn't, and a pre-release. Every run
//! keeps its git mirrors in a cache of its own (`FLINT_PACKAGE_CACHE`), and
//! every game is in the system temp folder: one under the engine's folder is
//! refused (the engine-folder rule), which a test here holds too.
//!
//! Dry runs only: a real build of a fetched package is
//! `a_fetched_package_builds_and_plays`, `--ignored`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// A folder of the test's own outside the engine's.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("flint-sources-{}", std::process::id()))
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
        ])
        .args([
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

/// The kernel's `api` on disk and the caret on it (`^0.1`), as a game
/// package's `engine` is written: never a number in the test (#2151).
fn engine_range() -> String {
    let text = std::fs::read_to_string(repo().join("packages/engine/package.toml")).unwrap();
    let t: toml::Table = text.parse().unwrap();
    let api = t["package"]["api"].as_str().unwrap();
    let v = semver::Version::parse(api).unwrap();
    if v.major > 0 {
        format!("^{}", v.major)
    } else {
        format!("^0.{}", v.minor)
    }
}

/// The toy fixture with `version` and `engine` set in its manifest.
fn toy_at(into: &Path, version: &str, engine: &str) {
    copy_dir(&repo().join("tests/fixtures/packages/toy"), into);
    let file = into.join("package.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text
        .replace("version = \"0.1.0\"", &format!("version = \"{version}\""))
        .lines()
        .map(|l| {
            if l.starts_with("engine = ") {
                format!("engine = \"{engine}\"")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains(&format!("version = \"{version}\"")), "{text}");
    std::fs::write(&file, text + "\n").unwrap();
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = entry.file_name();
        if name == "target" || name == ".git" {
            continue;
        }
        if path.is_dir() {
            copy_dir(&path, &to.join(&name));
        } else {
            std::fs::copy(&path, to.join(&name)).unwrap();
        }
    }
}

/// A repository of toy releases, each an annotated `toy-v<version>` tag
/// whose message opens with the manifest head (#2117's form), and its
/// `file://` URL. Returns the newest release that needs another engine.
fn toy_remote(dir: &Path) -> String {
    let fits = engine_range();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "uploadpack.allowFilter", "true"]);
    for (version, engine) in [
        ("0.1.0", fits.as_str()),
        ("0.2.0", fits.as_str()),
        ("0.3.0", "^9.0"),
        ("0.4.0-rc.1", fits.as_str()),
    ] {
        let pkg = dir.join("packages/toy");
        let _ = std::fs::remove_dir_all(&pkg);
        toy_at(&pkg, version, engine);
        // A file a release changes, so each commit's files differ
        std::fs::write(pkg.join("RELEASE"), format!("{version}\n")).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", &format!("toy {version}")]);
        let message = format!(
            "[package]\nname = \"toy\"\nversion = \"{version}\"\nengine = \"{engine}\"\n\n\
             [requires]\nphysics = \"*\"\n\nNotes:\n- toy {version}\n"
        );
        let file = dir.join(".git").join("TAG_MSG");
        std::fs::write(&file, message).unwrap();
        let file = file.to_string_lossy().into_owned();
        git(
            dir,
            &[
                "tag",
                "-a",
                &format!("toy-v{version}"),
                "-F",
                &file,
                "--cleanup=verbatim",
            ],
        );
    }
    // Not releases: a light tag and one whose message states another version
    git(dir, &["tag", "toy-v0.9.0"]);
    git(
        dir,
        &[
            "tag",
            "-a",
            "toy-v0.8.0",
            "-m",
            "[package]\nname = \"toy\"\nversion = \"0.7.0\"",
        ],
    );
    url_of(dir)
}

fn url_of(dir: &Path) -> String {
    let p = dir.to_string_lossy().replace('\\', "/");
    format!("file:///{}", p.trim_start_matches('/'))
}

/// A `flint init` blank game in `dir`, its `[packages]` holding `lines`.
fn game(dir: &Path, lines: &str) -> PathBuf {
    let o = Command::new(FLINT)
        .args(["init", "game", "--template", "blank"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    set_packages(&game, lines);
    game
}

fn set_packages(game: &Path, lines: &str) {
    let file = game.join("flint.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let at = text.find("[packages]").expect("init writes [packages]");
    std::fs::write(&file, format!("{}[packages]\n{lines}\n", &text[..at])).unwrap();
}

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

fn plan(game: &Path, cache: &Path, more: &[&str]) -> (Output, serde_json::Value) {
    let mut args = vec!["--json", "build", "--dry-run"];
    args.extend_from_slice(more);
    let o = flint(game, cache, &args);
    let doc = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", said(&o)));
    (o, doc)
}

fn lines(doc: &serde_json::Value) -> String {
    doc["source_lines"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|l| l.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// The done-when's first box: a `git` line with a range takes the newest
/// release that meets it and this engine, says what it passed over, writes
/// the package out with nothing inherited and plans it into the launcher;
/// the engine's `Cargo.lock` is as it was.
#[test]
fn a_git_line_takes_the_newest_release_for_this_engine() {
    let dir = scratch("git_line");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = game(
        &dir,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}"),
    );
    let lock = std::fs::read(repo().join("Cargo.lock")).unwrap();

    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    let fetched = &doc["sources"][0];
    assert_eq!(fetched["name"], "toy");
    assert_eq!(fetched["version"], "0.2.0", "{doc:#}");
    assert_eq!(fetched["tag"], "toy-v0.2.0");
    let cargo_version = fetched["cargo_version"].as_str().unwrap();
    assert!(cargo_version.starts_with("0.2.0+g"), "{cargo_version}");
    assert_eq!(cargo_version.len(), "0.2.0+g".len() + 12);
    let said_lines = lines(&doc);
    assert!(said_lines.contains("toy 0.2.0 from"), "{said_lines}");
    assert!(
        said_lines.contains("0.3.0 is newer and needs engine ^9.0"),
        "{said_lines}"
    );
    assert!(
        said_lines.contains("0.4.0-rc.1 is a pre-release"),
        "{said_lines}"
    );
    assert_eq!(
        doc["launcher"]["game_packages"],
        serde_json::json!(["toy"]),
        "{doc:#}"
    );
    let toy = doc["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "toy")
        .expect("toy is in the plan");
    assert_eq!(toy["source"].as_str(), Some(url.as_str()));

    // Written out for this engine: nothing inherited, every Flint crate a path
    let written = game.join(".flint/packages/toy-0.2.0");
    let manifest = std::fs::read_to_string(written.join("crates/flint-toy/Cargo.toml")).unwrap();
    assert!(!manifest.contains("workspace"), "{manifest}");
    let t: toml::Table = manifest.parse().unwrap();
    assert_eq!(t["package"]["version"].as_str(), Some(cargo_version));
    let core = t["dependencies"]["flint-core"]["path"].as_str().unwrap();
    assert!(Path::new(core).join("Cargo.toml").is_file(), "{core}");
    assert!(written.join("crates/flint-toy/Cargo.toml.orig").is_file());
    assert_eq!(
        std::fs::read_to_string(written.join("RELEASE")).unwrap(),
        "0.2.0\n"
    );
    let record = std::fs::read_to_string(game.join(".flint/packages/sources.toml")).unwrap();
    assert!(record.contains("toy-v0.2.0"), "{record}");

    // Every reader of the game's packages sees the fetched one
    let o = flint(&game, &cache, &["--json", "package", "list"]);
    assert!(o.status.success(), "{}", said(&o));
    let list: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let row = list["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "toy")
        .expect("package list names toy");
    assert_eq!(row["version"], "0.2.0");
    assert_eq!(row["source"].as_str(), Some(url.as_str()));

    // A second run fetches nothing and writes the same files
    let before = std::fs::metadata(written.join("crates/flint-toy/src/lib.rs"))
        .unwrap()
        .modified()
        .unwrap();
    let (o, again) = plan(&game, &cache, &["--offline"]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(again["sources"], doc["sources"]);
    let after = std::fs::metadata(written.join("crates/flint-toy/src/lib.rs"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(before, after, "an unchanged file is never written again");

    assert_eq!(std::fs::read(repo().join("Cargo.lock")).unwrap(), lock);

    // A tag pins one release; a range nothing meets names every release
    set_packages(
        &game,
        &format!("toy = {{ version = \"*\", git = \"{url}\", tag = \"toy-v0.1.0\" }}"),
    );
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["sources"][0]["version"], "0.1.0");
    assert!(
        !game.join(".flint/packages/toy-0.2.0").exists(),
        "the old copy goes"
    );

    set_packages(
        &game,
        &format!("toy = {{ version = \"^0.5\", git = \"{url}\" }}"),
    );
    let (o, _) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let text = said(&o);
    assert!(
        text.contains("no release in") && text.contains("0.3.0 (engine ^9.0)"),
        "{text}"
    );

    // The line gone, so is everything written
    set_packages(&game, "");
    let (o, _) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert!(!game.join(".flint/packages/sources.toml").exists());
    assert!(!game.join(".flint/packages/toy-0.1.0").exists());
}

/// `--offline` with no mirror is an error naming the source; nothing fetched.
#[test]
fn offline_with_no_mirror_names_the_source() {
    let dir = scratch("offline");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = game(
        &dir,
        &format!("toy = {{ version = \"^0.1\", git = \"{url}\" }}"),
    );
    let (o, doc) = plan(&game, &cache, &["--offline"]);
    assert!(!o.status.success());
    let message = doc["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_string()
        + &said(&o);
    assert!(
        message.contains("--offline") && message.contains(&url),
        "{message}"
    );
    assert!(!cache.exists() || std::fs::read_dir(&cache).unwrap().next().is_none());
}

/// A `path` line takes the folder from `flint.toml`'s; a copy at the
/// carried version with other files is refused naming both folders; and a
/// carried package that requires the replaced one is written out again.
#[test]
fn a_path_line_replaces_the_carried_package_and_its_dependents() {
    let dir = scratch("path_line");
    let physics = repo().join("packages/physics");
    let text = std::fs::read_to_string(physics.join("package.toml")).unwrap();
    let t: toml::Table = text.parse().unwrap();
    let carried = t["package"]["version"].as_str().unwrap().to_string();
    let mut bumped = semver::Version::parse(&carried).unwrap();
    bumped.patch += 1;
    let bumped = bumped.to_string();

    // The same version with another file: refused, both folders named
    let same = dir.join("physics-same");
    copy_dir(&physics, &same);
    std::fs::write(same.join("EXTRA"), "a file the engine's copy lacks\n").unwrap();
    let cache = dir.join("cache");
    let game = game(
        &dir,
        "physics = { version = \"*\", path = \"../physics-same\" }",
    );
    let (o, _) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let text = said(&o);
    assert!(
        text.contains("in two folders") && text.contains("physics-same"),
        "{text}"
    );

    // Bumped: taken, and first-person (which requires physics) comes too
    let local = dir.join("physics-local");
    copy_dir(&physics, &local);
    let manifest = local.join("package.toml");
    let m = std::fs::read_to_string(&manifest).unwrap().replacen(
        &format!("version = \"{carried}\""),
        &format!("version = \"{bumped}\""),
        1,
    );
    std::fs::write(&manifest, m).unwrap();
    set_packages(
        &game,
        "physics = { version = \"*\", path = \"../physics-local\" }",
    );
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    let sources = doc["sources"].as_array().unwrap();
    let row = |name: &str| sources.iter().find(|s| s["name"] == name).cloned();
    let physics_row = row("physics").expect("physics is sourced");
    assert_eq!(physics_row["version"].as_str(), Some(bumped.as_str()));
    assert!(physics_row["cargo_version"]
        .as_str()
        .unwrap()
        .contains("+p"));
    let fp =
        row("first-person").unwrap_or_else(|| panic!("first-person written out again: {doc:#}"));
    assert!(fp["cargo_version"].as_str().unwrap().contains("+e"), "{fp}");
    let written = game.join(".flint/packages").join(
        fp["folder"]
            .as_str()
            .unwrap()
            .rsplit(['/', '\\'])
            .next()
            .unwrap(),
    );
    let fp_crate = std::fs::read_dir(written.join("crates"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let fp_manifest = std::fs::read_to_string(fp_crate.join("Cargo.toml")).unwrap();
    assert!(
        fp_manifest.contains(&format!("physics-{bumped}")),
        "{fp_manifest}"
    );
    assert!(
        lines(&doc).contains("written out again from the engine"),
        "{}",
        lines(&doc)
    );
}

/// A game's own package whose crate inherits from a workspace is refused
/// before cargo, naming the file and line (section 9, real case 1).
#[test]
fn a_game_package_crate_that_inherits_is_refused_naming_the_line() {
    let dir = scratch("inherits");
    let cache = dir.join("cache");
    let game = game(&dir, "toy = \"*\"");
    copy_dir(
        &repo().join("tests/fixtures/packages/toy"),
        &game.join("packages/toy"),
    );
    let file = game.join("packages/toy/package.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace("tier = \"feature\"", "tier = \"game\"");
    // A game package has no launcher feature (ADR 0137)
    let text: String = text
        .lines()
        .filter(|l| l.trim() != "[build]" && !l.starts_with("features = "))
        .map(|l| format!("{l}\n"))
        .collect();
    let text = text
        .lines()
        .map(|l| {
            if l.starts_with("engine = ") {
                format!("engine = \"{}\"", engine_range())
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&file, text).unwrap();
    let (o, _) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let text = said(&o);
    assert!(
        text.contains("Cargo.toml:3") && text.contains("version.workspace = true"),
        "{text}"
    );
}

/// A game inside the engine's folder with a source line is refused: cargo
/// would make what is written out members of the engine's workspace.
#[test]
fn a_game_inside_the_engine_folder_is_refused() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("package_sources_inside");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let local = dir.join("toy-local");
    toy_at(&local, "0.1.0", &engine_range());
    let cache = dir.join("cache");
    let game = game(&dir, "toy = { version = \"*\", path = \"../toy-local\" }");
    let (o, _) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let text = said(&o);
    assert!(text.contains("inside the engine's folder"), "{text}");
}

/// A stand-in web player in `dir`: a page, a wasm, and a `player.json`
/// whose `built_in` is `built_in` (none: no `player.json`, a stock page).
fn stand_in_player(dir: &Path, built_in: Option<serde_json::Value>) -> PathBuf {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html>").unwrap();
    std::fs::write(dir.join("player_bg.wasm"), [0u8, 97, 115, 109]).unwrap();
    if let Some(built_in) = built_in {
        let facts = serde_json::json!({
            "format": "flint-web-player",
            "packages": ["engine", "physics", "toy"],
            "every_package": true,
            "lacks": [],
            "features": [],
            "built_in": built_in,
        });
        std::fs::write(dir.join("player.json"), facts.to_string()).unwrap();
    }
    dir.to_path_buf()
}

/// #2197's plan: `flint build --web` of a game taking `toy` from a git
/// repository fetches and writes it out as the desktop build does, then
/// plans the game's web launcher (`launch/<id>.web/`) with toy's player
/// part alone, trunk run there with flint-player's features in its
/// manifest, and names toy by version and source (`built_in`). The dry run
/// writes nothing into the engine. `flint export web` then holds a player
/// to the game's toy: a stock page and one with another toy are refused,
/// naming both, and one built with it is taken, the folder's `games.json`
/// recording what the game took.
#[test]
fn the_web_build_takes_a_sourced_package_into_a_launcher_of_the_games() {
    let status = engine_status();
    let dir = scratch("web_launcher");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = game(
        &dir,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}"),
    );

    let (o, doc) = plan(&game, &cache, &["--web"]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["web"], true);
    assert_eq!(
        doc["built_in"],
        serde_json::json!([{ "name": "toy", "version": "0.2.0", "source": url }]),
        "{doc:#}"
    );
    assert!(lines(&doc).contains("toy 0.2.0 from"), "{doc:#}");
    let launcher = &doc["launcher"];
    assert_eq!(launcher["crate"], "flint-web-launch-game", "{doc:#}");
    assert!(
        launcher["dir"]
            .as_str()
            .unwrap()
            .ends_with("launch/game.web"),
        "{doc:#}"
    );
    let crates = launcher["crates"].as_array().unwrap();
    assert_eq!(crates.len(), 1, "{doc:#}");
    assert_eq!(crates[0]["name"], "flint-toy");
    assert_eq!(crates[0]["package"], "toy");
    assert_eq!(crates[0]["features"], serde_json::json!(["player"]));
    assert!(
        crates[0]["path"]
            .as_str()
            .unwrap()
            .replace('\\', "/")
            .ends_with(".flint/packages/toy-0.2.0/crates/flint-toy"),
        "{doc:#}"
    );
    let argv: Vec<&str> = doc["argv"][0]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert!(!argv.contains(&"--no-default-features"), "{argv:?}");
    assert!(
        doc["dir"].as_str().unwrap().ends_with("launch/game.web"),
        "trunk runs in the launcher: {doc:#}"
    );
    assert!(doc["packages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "toy"));
    assert!(game
        .join(".flint/packages/toy-0.2.0/package.toml")
        .is_file());
    assert!(
        game.join("flint.lock").is_file(),
        "the lock, as the desktop build writes it"
    );
    assert_eq!(engine_status(), status, "the engine's tree is as it was");

    // A stock page holds no toy; another toy is another toy
    let out = dir.join("site");
    let export = |player: &Path| {
        flint(
            &game,
            &cache,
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
        )
    };
    let o = export(&stand_in_player(&dir.join("stock"), None));
    assert!(!o.status.success(), "{}", said(&o));
    let why = said(&o);
    assert!(
        why.contains(&format!("takes toy 0.2.0 from {url}, and it holds none")),
        "{why}"
    );
    assert!(!out.join("games.json").exists());
    let older = serde_json::json!([{ "name": "toy", "version": "0.1.0", "source": url }]);
    let o = export(&stand_in_player(&dir.join("older"), Some(older)));
    assert!(!o.status.success(), "{}", said(&o));
    assert!(
        said(&o).contains(&format!("and it holds toy 0.1.0 from {url}")),
        "{}",
        said(&o)
    );

    // The player built with it is taken, and the folder says what it took
    let built = doc["built_in"].clone();
    let o = export(&stand_in_player(&dir.join("built"), Some(built.clone())));
    assert!(o.status.success(), "{}", said(&o));
    let answer: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(answer["player_built_in"], built, "{answer:#}");
    let facts: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("player.json")).unwrap()).unwrap();
    assert_eq!(facts["built_in"], built);
    let listing: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("games.json")).unwrap()).unwrap();
    assert_eq!(listing["games"][0]["built_in"], built, "{listing:#}");
    assert_eq!(engine_status(), status, "the engine's tree is as it was");
}

/// The real build (#2171's last box): the toy game with `toy` from a git
/// repository builds into a flint and a player that have the toy (its
/// command answers, its playtest passes), a second build compiles nothing
/// of it again, and the engine's `Cargo.lock` is as it was. Its own
/// `CARGO_TARGET_DIR`, since a build here would replace the `flint` the
/// other tests run: a cold debug build, minutes.
#[test]
#[ignore]
fn a_fetched_package_builds_and_plays() {
    let dir = scratch("real_build");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    // Kept outside the scratch folder, so a failed run's build is reused
    let target = std::env::temp_dir().join("flint-sources-real-build-target");
    let game = dir.join("toy-game");
    copy_dir(&repo().join("tests/fixtures/packages/toy-game"), &game);
    let schemas = repo().join("schemas").to_string_lossy().replace('\\', "/");
    let manifest = std::fs::read_to_string(game.join("flint.toml"))
        .unwrap()
        .replace("../../../../schemas", &schemas);
    std::fs::write(
        game.join("flint.toml"),
        format!("{manifest}\n[packages]\ntoy = {{ version = \"*\", git = \"{url}\" }}\n"),
    )
    .unwrap();
    let lock = std::fs::read(repo().join("Cargo.lock")).unwrap();
    let build = || {
        let o = Command::new(FLINT)
            .args(["build"])
            .current_dir(&game)
            .env("CARGO_TARGET_DIR", &target)
            .env("FLINT_PACKAGE_CACHE", &cache)
            .env_remove("FLINT_PACKAGE_SOURCE")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", said(&o));
        said(&o)
    };
    let first = build();
    assert!(first.contains("Compiling flint-toy v0.2.0+g"), "{first}");
    assert!(first.contains("toy 0.2.0 from"), "{first}");
    assert_eq!(
        std::fs::read(repo().join("Cargo.lock")).unwrap(),
        lock,
        "the lock as it was"
    );
    let again = build();
    assert!(!again.contains("Compiling flint-toy"), "{again}");

    // The game's own flint, in its folder of the profile's (#2216)
    let built = target
        .join("debug/flint-games/toy-game")
        .join(format!("flint{}", std::env::consts::EXE_SUFFIX));
    let scene = game.join("scenes/spring.scene.toml");
    let scene = scene.to_string_lossy().into_owned();
    let run = |args: &[&str]| {
        let o = Command::new(&built)
            .args(args)
            .current_dir(&game)
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}: {}", said(&o));
        serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap()
    };
    let springs = run(&["--json", "toy", "springs", &scene]);
    assert_eq!(springs["springs"][0]["entity"], "bob", "{springs}");
    let swing = game
        .join("playtests/swing.rhai")
        .to_string_lossy()
        .into_owned();
    let report = run(&[
        "--json",
        "playtest",
        &scene,
        "--test-script",
        &swing,
        "--timeout",
        "10",
    ]);
    assert_eq!(report["passed"], true, "{report:#}");
    assert_eq!(report["log"]["springs"], 1, "{report:#}");
    let listed = run(&["--json", "package", "list", "--built"]);
    let toy = listed["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "toy")
        .expect("the built flint lists toy");
    assert_eq!(listed["built"], true, "{listed}");
    assert_eq!(toy["version"], "0.2.0", "{toy}");
    assert_eq!(toy["source"].as_str(), Some(url.as_str()), "{toy}");
    let _ = std::fs::remove_dir_all(&target);
}

/// #2197's done-when, for real: the toy game with `toy` from a git
/// repository builds `--web` (trunk, in the game's web launcher), the
/// launcher parked out of the workspace after and the engine's `Cargo.lock`
/// as it was, and `flint export web` of it writes a `player.json` naming
/// toy's version and source, and a `games.json` entry saying the game took
/// it. A release wasm build: minutes, and a few GB in the engine's target.
/// That the page plays the spring is seen in a browser (the PR says how).
#[test]
#[ignore]
fn a_fetched_package_builds_for_the_web() {
    let status = engine_status();
    let dir = scratch("real_web");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = dir.join("toy-game");
    copy_dir(&repo().join("tests/fixtures/packages/toy-game"), &game);
    let schemas = repo().join("schemas").to_string_lossy().replace('\\', "/");
    let manifest = std::fs::read_to_string(game.join("flint.toml"))
        .unwrap()
        .replace("../../../../schemas", &schemas);
    std::fs::write(
        game.join("flint.toml"),
        format!("{manifest}\n[packages]\ntoy = {{ version = \"*\", git = \"{url}\" }}\n"),
    )
    .unwrap();
    let lock = std::fs::read(repo().join("Cargo.lock")).unwrap();

    let o = flint(&game, &cache, &["--json", "build", "--web"]);
    assert!(o.status.success(), "{}", said(&o));
    let doc: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["built"], true, "{doc:#}");
    let dist = repo().join(doc["dist"].as_str().unwrap());
    let dist = if dist.is_dir() {
        dist
    } else {
        Path::new(doc["dist"].as_str().unwrap()).to_path_buf()
    };
    let facts: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dist.join("player.json")).unwrap()).unwrap();
    let toy = serde_json::json!([{ "name": "toy", "version": "0.2.0", "source": url }]);
    assert_eq!(facts["built_in"], toy, "{facts:#}");
    let page = std::fs::read_to_string(dist.join("index.html")).unwrap();
    assert!(page.contains("flint-web-toy-game"), "the launcher's wasm");
    assert!(dist.join("flint_audio_worklet.wasm").is_file());
    assert_eq!(
        std::fs::read(repo().join("Cargo.lock")).unwrap(),
        lock,
        "the lock as it was"
    );
    assert!(!repo().join("launch/toy-game.web").exists(), "parked");
    assert_eq!(engine_status(), status, "the engine's tree is as it was");

    let site = dir.join("site");
    let o = flint(
        &game,
        &cache,
        &[
            "--json",
            "export",
            "web",
            ".",
            "--out",
            site.to_str().unwrap(),
        ],
    );
    assert!(o.status.success(), "{}", said(&o));
    let facts: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(site.join("player.json")).unwrap()).unwrap();
    assert_eq!(facts["built_in"], toy, "{facts:#}");
    let listing: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(site.join("games.json")).unwrap()).unwrap();
    assert_eq!(listing["games"][0]["built_in"], toy, "{listing:#}");
    assert!(site.join("games/toy-game").is_dir());
}

/// The engine checkout's `git status`, to hold it unchanged by a case.
fn engine_status() -> String {
    let o = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=all"])
        .current_dir(repo())
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// With `.flint/packages/` gone, `flint check` names `flint build` and
/// fetches nothing (a fresh cache stays absent); the engine's tree is as
/// it was.
#[test]
fn check_without_the_fetched_folder_names_flint_build() {
    let status = engine_status();
    let dir = scratch("check_unfetched");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = game(
        &dir,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}"),
    );
    let (o, _) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    std::fs::remove_dir_all(game.join(".flint/packages")).unwrap();
    let empty = dir.join("empty-cache");
    let o = flint(&game, &empty, &["check"]);
    assert!(!o.status.success(), "{}", said(&o));
    let text = said(&o);
    assert!(
        text.contains("flint build") && text.contains("toy"),
        "{text}"
    );
    assert!(!empty.exists(), "check made no mirror: it fetched nothing");
    assert_eq!(engine_status(), status, "the engine's tree as it was");
}

/// A tag whose commit's manifest states another name or version, and a pin
/// the line's range doesn't allow, are refused before any build, naming
/// both.
#[test]
fn a_tag_whose_manifest_disagrees_is_refused_naming_both() {
    let dir = scratch("disagrees");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    // toy-v0.5.0 says 0.5.0 in its message; its commit's manifest, 0.4.9
    let pkg = remote.join("packages/toy");
    let _ = std::fs::remove_dir_all(&pkg);
    toy_at(&pkg, "0.4.9", &engine_range());
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "toy 0.4.9 tagged 0.5.0"]);
    let head = format!(
        "[package]\nname = \"toy\"\nversion = \"0.5.0\"\nengine = \"{}\"\n",
        engine_range()
    );
    git(&remote, &["tag", "-a", "toy-v0.5.0", "-m", &head]);
    // boy-v0.4.9: a release of `boy` whose folder holds toy's manifest
    std::fs::rename(remote.join("packages/toy"), remote.join("packages/boy")).unwrap();
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "toy under boy's name"]);
    let head = format!(
        "[package]\nname = \"boy\"\nversion = \"0.4.9\"\nengine = \"{}\"\n",
        engine_range()
    );
    git(&remote, &["tag", "-a", "boy-v0.4.9", "-m", &head]);
    let cache = dir.join("cache");

    let game = game(
        &dir,
        &format!("toy = {{ version = \"*\", git = \"{url}\", tag = \"toy-v0.5.0\" }}"),
    );
    let (o, _) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let text = said(&o);
    assert!(
        text.contains("toy-v0.5.0") && text.contains("0.5.0") && text.contains("0.4.9"),
        "{text}"
    );

    set_packages(
        &game,
        &format!("boy = {{ version = \"*\", git = \"{url}\", tag = \"boy-v0.4.9\" }}"),
    );
    let (o, _) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let text = said(&o);
    assert!(text.contains("`boy`") && text.contains("`toy`"), "{text}");

    set_packages(
        &game,
        &format!("toy = {{ version = \"^0.2\", git = \"{url}\", tag = \"toy-v0.1.0\" }}"),
    );
    let (o, _) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let text = said(&o);
    assert!(
        text.contains("\"^0.2\"") && text.contains("0.1.0"),
        "{text}"
    );
}

// ── flint.lock (#2172) ───────────────────────────────────────────────

fn lock_text(game: &Path) -> Vec<u8> {
    std::fs::read(game.join("flint.lock")).expect("flint build wrote flint.lock")
}

fn lock_toml(game: &Path) -> toml::Table {
    String::from_utf8(lock_text(game)).unwrap().parse().unwrap()
}

/// Everything a failed run said: its error document and its stderr.
fn refusal(o: &Output, doc: &serde_json::Value) -> String {
    assert!(!o.status.success(), "{}", said(o));
    format!(
        "{}\n{}",
        doc["error"]["message"].as_str().unwrap_or(""),
        said(o)
    )
}

/// The commit a tag of `dir` names.
fn tag_commit(dir: &Path, tag: &str) -> String {
    let o = Command::new("git")
        .args(["rev-parse", &format!("{tag}^{{commit}}")])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A copy of the engine's physics package one patch past the carried
/// version, at `into`; returns that version.
fn physics_bumped(into: &Path) -> String {
    copy_dir(&repo().join("packages/physics"), into);
    let file = into.join("package.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let t: toml::Table = text.parse().unwrap();
    let v = t["package"]["version"].as_str().unwrap().to_string();
    let mut b = semver::Version::parse(&v).unwrap();
    b.patch += 1;
    std::fs::write(
        &file,
        text.replacen(
            &format!("version = \"{v}\""),
            &format!("version = \"{b}\""),
            1,
        ),
    )
    .unwrap();
    b.to_string()
}

/// The done-when's first box: two builds of an unchanged project leave
/// `flint.lock` byte-identical (CI runs this on Linux too). The lock holds
/// a git package (source, tag, commit, files), a path package (its folder
/// as written, files) and the carried ones (a version each), sorted, LF.
#[test]
fn two_builds_of_an_unchanged_project_leave_the_lock_byte_identical() {
    let dir = scratch("lock_identical");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = game(
        &dir,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}"),
    );
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["lock"]["written"], true, "{doc:#}");
    let first = lock_text(&game);
    assert!(!first.contains(&b'\r'), "LF on every platform");
    let t = lock_toml(&game);
    let toy = t["packages"]["toy"].as_table().unwrap();
    assert_eq!(toy["version"].as_str(), Some("0.2.0"));
    assert_eq!(toy["source"].as_str(), Some(url.as_str()));
    assert_eq!(toy["tag"].as_str(), Some("toy-v0.2.0"));
    assert_eq!(
        toy["commit"].as_str(),
        Some(tag_commit(&remote, "toy-v0.2.0").as_str())
    );
    assert!(toy["files"].as_str().unwrap().starts_with("sha256:"));
    let physics = t["packages"]["physics"].as_table().unwrap();
    assert_eq!(physics["source"].as_str(), Some("engine"));
    assert_eq!(physics.len(), 2, "a carried package is its version alone");
    assert!(t["engine"]["api"].is_str());

    let modified = std::fs::metadata(game.join("flint.lock"))
        .unwrap()
        .modified()
        .unwrap();
    let (o, again) = plan(&game, &cache, &["--offline"]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(again["lock"]["written"], false, "{again:#}");
    assert_eq!(lock_text(&game), first, "byte-identical");
    let after = std::fs::metadata(game.join("flint.lock"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(modified, after, "a no-op build writes nothing");
    let (o, _) = plan(&game, &cache, &["--locked"]);
    assert!(o.status.success(), "{}", said(&o));

    // A path package too: its folder as written, and the tables sorted
    let bumped = physics_bumped(&dir.join("physics-copy"));
    set_packages(
        &game,
        &format!(
            "toy = {{ version = \"*\", git = \"{url}\" }}\n\
             physics = {{ version = \"*\", path = \"../physics-copy\" }}"
        ),
    );
    let (o, doc) = plan(&game, &cache, &["--offline"]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["lock"]["written"], true);
    let text = String::from_utf8(lock_text(&game)).unwrap();
    let t: toml::Table = text.parse().unwrap();
    let p = t["packages"]["physics"].as_table().unwrap();
    assert_eq!(p["source"].as_str(), Some("path"));
    assert_eq!(p["path"].as_str(), Some("../physics-copy"));
    assert_eq!(p["version"].as_str(), Some(bumped.as_str()));
    assert!(p["files"].as_str().unwrap().starts_with("sha256:"));
    let names: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("[packages.")?.strip_suffix(']'))
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "{text}");
    let written = lock_text(&game);
    let (o, _) = plan(&game, &cache, &["--offline"]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(lock_text(&game), written);
}

/// The done-when's second box: with the tag moved on the remote, `flint
/// build --locked` fails naming the package and both commits, and a plain
/// `flint build` still builds the locked commit, saying the tag moved.
/// The lock also keeps a release the line still admits over a newer one.
#[test]
fn a_moved_tag_fails_locked_and_a_plain_build_keeps_the_locked_commit() {
    let dir = scratch("lock_moved_tag");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = game(
        &dir,
        &format!("toy = {{ version = \"*\", git = \"{url}\", tag = \"toy-v0.1.0\" }}"),
    );
    let (o, _) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));

    // The pin gone, the line still admits the locked 0.1.0: kept, not 0.2.0
    set_packages(
        &game,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}"),
    );
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["sources"][0]["version"], "0.1.0", "{doc:#}");
    assert_eq!(doc["lock"]["written"], false, "{doc:#}");

    // A range the lock misses: --locked refuses, a build takes the newest
    set_packages(
        &game,
        &format!("toy = {{ version = \"^0.2\", git = \"{url}\" }}"),
    );
    let (o, doc) = plan(&game, &cache, &["--locked"]);
    let text = refusal(&o, &doc);
    assert!(
        text.contains("toy: flint.lock names 0.1.0") && text.contains("0.2.0"),
        "{text}"
    );
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["sources"][0]["version"], "0.2.0");
    let a = tag_commit(&remote, "toy-v0.2.0");
    let locked = lock_text(&game);

    // The tag moved on the remote: a new commit, toy-v0.2.0 forced onto it
    std::fs::write(remote.join("packages/toy/RELEASE"), "0.2.0, again\n").unwrap();
    git(&remote, &["commit", "-q", "-am", "toy 0.2.0 retagged"]);
    let message = format!(
        "[package]\nname = \"toy\"\nversion = \"0.2.0\"\nengine = \"{}\"\n",
        engine_range()
    );
    git(&remote, &["tag", "-f", "-a", "toy-v0.2.0", "-m", &message]);
    let b = tag_commit(&remote, "toy-v0.2.0");
    assert_ne!(a, b);

    let (o, doc) = plan(&game, &cache, &["--locked"]);
    let text = refusal(&o, &doc);
    assert!(
        text.contains("toy") && text.contains(&a) && text.contains(&b),
        "names the package and both commits: {text}"
    );
    assert_eq!(lock_text(&game), locked, "--locked writes nothing");

    // The mirror knows the moved tag now; a plain build builds the lock's
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["sources"][0]["commit"].as_str(), Some(a.as_str()));
    let said_lines = lines(&doc);
    assert!(said_lines.contains("now names commit"), "{said_lines}");
    assert_eq!(
        std::fs::read_to_string(game.join(".flint/packages/toy-0.2.0/RELEASE")).unwrap(),
        "0.2.0\n",
        "the locked commit's files"
    );
    assert_eq!(lock_text(&game), locked, "the lock as it was");
}

/// The done-when's fifth box: a `path` package's file edited without a
/// bump makes `flint build --locked` fail naming the package and both
/// hashes; `flint check` warns; a plain build writes the new hash.
#[test]
fn a_path_package_edited_without_a_bump_fails_locked_naming_both_hashes() {
    let dir = scratch("lock_path_edit");
    let local = dir.join("physics-local");
    physics_bumped(&local);
    let cache = dir.join("cache");
    let game = game(
        &dir,
        "physics = { version = \"*\", path = \"../physics-local\" }",
    );
    let (o, _) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    let was = lock_toml(&game)["packages"]["physics"]["files"]
        .as_str()
        .unwrap()
        .to_string();

    std::fs::write(local.join("NOTES"), "an edit with no bump\n").unwrap();
    let o = flint(&game, &cache, &["--json", "check"]);
    let report: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let stale: Vec<&serde_json::Value> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "stale-lock")
        .collect();
    assert_eq!(stale.len(), 1, "{report:#}");
    assert_eq!(stale[0]["severity"], "warning");
    assert!(stale[0]["message"].as_str().unwrap().contains(&was));

    let (o, doc) = plan(&game, &cache, &["--locked"]);
    let text = refusal(&o, &doc);
    let is = text
        .split(", now ")
        .nth(1)
        .and_then(|t| t.split_whitespace().next())
        .unwrap_or_default()
        .to_string();
    assert!(
        text.contains("physics") && text.contains(&was) && is.starts_with("sha256:") && is != was,
        "names the package and both hashes: {text}"
    );
    assert!(text.contains("without a version bump"), "{text}");

    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["lock"]["written"], true);
    assert_eq!(
        lock_toml(&game)["packages"]["physics"]["files"].as_str(),
        Some(is.as_str())
    );
    let o = flint(&game, &cache, &["--json", "check"]);
    assert!(!String::from_utf8_lossy(&o.stdout).contains("stale-lock"));
}

/// The done-when's third box: editing a requirement makes `flint check
/// --json` carry the new warning, and `flint build` clears it. A missing
/// lock is refused by `--locked`.
#[test]
fn a_requirement_edit_warns_in_check_and_build_clears_it() {
    let dir = scratch("lock_requirement");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = game(
        &dir,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}"),
    );
    let (o, doc) = plan(&game, &cache, &["--locked"]);
    let text = refusal(&o, &doc);
    assert!(text.contains("no flint.lock"), "{text}");
    assert!(!game.join("flint.lock").exists());
    let (o, _) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    let stale_of = |game: &Path| -> Vec<String> {
        let o = flint(game, &cache, &["--json", "check"]);
        let report: serde_json::Value =
            serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", said(&o)));
        report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["code"] == "stale-lock")
            .map(|d| d["message"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(stale_of(&game).is_empty());

    // A carried package set to false: the lock names it, the build doesn't
    set_packages(
        &game,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}\nparticles = false"),
    );
    let warned = stale_of(&game);
    assert!(
        warned.iter().any(|w| w.starts_with("particles:")),
        "{warned:?}"
    );
    // A git line's range the lock misses
    set_packages(
        &game,
        &format!("toy = {{ version = \"^0.1\", git = \"{url}\" }}\nparticles = false"),
    );
    let warned = stale_of(&game);
    assert!(warned.iter().any(|w| w.starts_with("toy:")), "{warned:?}");

    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    let changes = doc["lock"]["changes"].to_string();
    assert!(
        changes.contains("particles") && changes.contains("toy"),
        "{changes}"
    );
    assert!(stale_of(&game).is_empty(), "flint build clears it");
}

/// The toy fixture as a game's own package in `game`'s `packages/toy/`:
/// `tier = "game"`, no `[build]`, its `[requires]` physics `requires`, and
/// its crate written as `flint init --package` writes one (nothing
/// inherited, the engine's crates by path), so `flint-physics` is a path
/// into this engine: Measured real case 2a of ADR 0145.
fn game_toy(game: &Path, requires: &str) -> PathBuf {
    let pkg = game.join("packages/toy");
    let _ = std::fs::remove_dir_all(&pkg);
    copy_dir(&repo().join("tests/fixtures/packages/toy"), &pkg);
    let file = pkg.join("package.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let text: String = text
        .lines()
        .filter(|l| l.trim() != "[build]" && !l.starts_with("features = "))
        .map(|l| {
            if l.starts_with("engine = ") {
                format!("engine = \"{}\"\n", engine_range())
            } else if l.starts_with("tier = ") {
                "tier = \"game\"\n".to_string()
            } else if l.starts_with("physics = ") {
                format!("physics = \"{requires}\"\n")
            } else {
                format!("{l}\n")
            }
        })
        .collect();
    std::fs::write(&file, text).unwrap();
    let engine = repo().to_string_lossy().replace('\\', "/");
    std::fs::write(
        pkg.join("crates/flint-toy/Cargo.toml"),
        format!(
            "[package]\nname = \"flint-toy\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             publish = false\n\n[features]\nplayer = [\"dep:flint-script\", \"dep:flint-physics\"]\n\
             cli = [\"dep:clap\", \"dep:anyhow\", \"dep:serde_json\"]\n\n[dependencies]\n\
             flint-package = {{ path = \"{engine}/crates/flint-package\" }}\n\
             flint-core = {{ path = \"{engine}/crates/flint-core\" }}\n\
             flint-script = {{ path = \"{engine}/crates/flint-script\", optional = true }}\n\
             flint-physics = {{ path = \"{engine}/packages/physics/crates/flint-physics\", \
             optional = true }}\n\
             toml = \"0.8\"\nclap = {{ version = \"4.5\", features = [\"derive\"], optional = true }}\n\
             anyhow = {{ version = \"1.0\", optional = true }}\n\
             serde_json = {{ version = \"1.0\", optional = true }}\n"
        ),
    )
    .unwrap();
    pkg
}

/// #2199's done-when, the dry run: a game's own package whose crate
/// depends on `flint-physics`, with `physics` from a `path` source a patch
/// past the carried one. Its crate is written out pointed at the sourced
/// copy and the launcher's line names that copy, so one player links one
/// `flint-physics`; every other reader keeps the package where it lies
/// (`flint package list`, the lock); a `[requires]` range the new version
/// misses is refused naming both.
#[test]
fn a_game_package_on_a_replaced_crate_is_pointed_at_the_copy() {
    let dir = scratch("game_dependent");
    let bumped = physics_bumped(&dir.join("physics-local"));
    let cache = dir.join("cache");
    let game = game(
        &dir,
        "physics = { version = \"*\", path = \"../physics-local\" }\ntoy = \"*\"",
    );
    game_toy(&game, "*");

    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    let said_lines = lines(&doc);
    assert!(
        said_lines.contains("toy 0.1.0 (the game's own) written out to")
            && said_lines.contains("depend on physics's"),
        "{said_lines}"
    );
    // The copy: its manifest and crates only, its physics line the source's
    let copy = game.join(".flint/packages/toy-0.1.0");
    assert!(copy.join("package.toml").is_file());
    assert!(!copy.join("schemas").exists(), "schemas are read in place");
    let written = std::fs::read_to_string(copy.join("crates/flint-toy/Cargo.toml")).unwrap();
    let t: toml::Table = written.parse().unwrap();
    let physics_path = t["dependencies"]["flint-physics"]["path"].as_str().unwrap();
    assert!(
        physics_path.ends_with(&format!(
            ".flint/packages/physics-{bumped}/crates/flint-physics"
        )),
        "{physics_path}"
    );
    assert!(written.contains("version = \"0.1.0+p"), "{written}");
    // The launcher's line names the copy, not the game's folder
    let toy_line = doc["launcher"]["crates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "flint-toy")
        .unwrap_or_else(|| panic!("{doc:#}"));
    assert!(
        toy_line["path"]
            .as_str()
            .unwrap()
            .ends_with(".flint/packages/toy-0.1.0/crates/flint-toy"),
        "{toy_line}"
    );
    // So does the web launcher's (#2197), so the page links one physics too
    let (o, web) = plan(&game, &cache, &["--web"]);
    assert!(o.status.success(), "{}", said(&o));
    let web_toy = web["launcher"]["crates"]
        .as_array()
        .unwrap_or_else(|| panic!("{web:#}"))
        .iter()
        .find(|c| c["name"] == "flint-toy")
        .unwrap_or_else(|| panic!("{web:#}"));
    assert!(
        web_toy["path"]
            .as_str()
            .unwrap()
            .replace('\\', "/")
            .ends_with(".flint/packages/toy-0.1.0/crates/flint-toy"),
        "{web_toy}"
    );
    // The record says what it is; nothing else reads the copy
    let record = std::fs::read_to_string(game.join(".flint/packages/sources.toml")).unwrap();
    assert!(record.contains("source = \"game\""), "{record}");
    let o = flint(&game, &cache, &["--json", "package", "list"]);
    assert!(o.status.success(), "{}", said(&o));
    let listed: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let toy = listed["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "toy")
        .unwrap_or_else(|| panic!("{listed:#}"));
    assert!(toy["source"].is_null(), "{toy}");
    let file = toy["file"].as_str().unwrap().replace('\\', "/");
    assert!(
        file.ends_with("packages/toy/package.toml") && !file.contains(".flint"),
        "{file}"
    );
    let lock = lock_toml(&game);
    assert_eq!(
        lock["packages"]["toy"]["source"].as_str(),
        Some("game"),
        "{lock:#?}"
    );
    // `flint check` reads the record and the game's folder without a
    // complaint: its one error is that this test's flint lacks the toy
    let o = flint(&game, &cache, &["--json", "check"]);
    let checked: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let codes: Vec<&str> = checked["diagnostics"]
        .as_array()
        .unwrap_or_else(|| panic!("{checked:#}"))
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(codes.iter().all(|c| *c == "unbuilt-package"), "{checked:#}");

    // A range the new physics misses: refused, both named
    let carried = {
        let mut v = semver::Version::parse(&bumped).unwrap();
        v.patch -= 1;
        v.to_string()
    };
    game_toy(&game, &format!("={carried}"));
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let text = refusal(&o, &doc);
    assert!(
        text.contains(&format!("requires physics \"={carried}\""))
            && text.contains(&format!("physics {bumped}")),
        "{text}"
    );
}

/// #2199's done-when, the real build: a 2d game (most standard packages
/// left out) with `physics` from a bumped `path` source and its own toy
/// package on `flint-physics` builds, and the player it links holds one
/// `flint-physics`, the source's: its dep-info names the copy's sources and
/// never the engine's. Its own `CARGO_TARGET_DIR`: a cold debug build.
#[test]
#[ignore]
fn a_game_package_on_a_replaced_crate_builds_linking_one_physics() {
    let dir = scratch("game_dependent_build");
    let bumped = physics_bumped(&dir.join("physics-local"));
    let cache = dir.join("cache");
    let target = std::env::temp_dir().join("flint-sources-game-dependent-target");
    let o = Command::new(FLINT)
        .args(["init", "game", "--template", "2d"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", said(&o));
    let game = dir.join("game");
    let text = std::fs::read_to_string(game.join("flint.toml")).unwrap();
    let at = text.find("[packages]").unwrap();
    let kept: String = text[at..]
        .lines()
        .skip(1)
        .filter(|l| !l.starts_with("physics ") && !l.starts_with("first-person "))
        .map(|l| format!("{l}\n"))
        .collect();
    set_packages(
        &game,
        &format!("{kept}physics = {{ version = \"*\", path = \"../physics-local\" }}\ntoy = \"*\""),
    );
    game_toy(&game, "*");

    let o = Command::new(FLINT)
        .args(["build"])
        .current_dir(&game)
        .env("CARGO_TARGET_DIR", &target)
        .env("FLINT_PACKAGE_CACHE", &cache)
        .env_remove("FLINT_PACKAGE_SOURCE")
        .output()
        .unwrap();
    let text = said(&o);
    assert!(o.status.success(), "{text}");
    assert!(
        text.contains(&format!("Compiling flint-physics v{bumped}+p")),
        "{text}"
    );
    assert!(text.contains("Compiling flint-toy v0.1.0+p"), "{text}");

    // What the player links, by its dep-info: one flint-physics, the copy.
    // The launcher's player, named for its crate (#2216)
    let deps = std::fs::read_to_string(target.join("debug/flint-launch-game-player.d"))
        .unwrap()
        .replace('\\', "/");
    let copy = format!("physics-{bumped}/crates/flint-physics/src/");
    let engine = format!(
        "{}/packages/physics/crates/flint-physics/src/",
        repo().to_string_lossy().replace('\\', "/")
    );
    assert!(deps.contains(&copy), "no {copy} in the player's dep-info");
    assert!(
        !deps.contains(&engine),
        "the player links the engine's flint-physics too: {engine}"
    );
    assert!(
        deps.contains("toy-0.1.0/crates/flint-toy/src/"),
        "the toy from its written copy"
    );

    // The built flint knows both: physics from the folder, the toy as the
    // game's. The game's own, in its folder of the profile's (#2216)
    let built = target
        .join("debug/flint-games/game")
        .join(format!("flint{}", std::env::consts::EXE_SUFFIX));
    let o = Command::new(&built)
        .args(["--json", "package", "list", "--built"])
        .current_dir(&game)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", said(&o));
    let listed: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let find = |name: &str| {
        listed["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name}: {listed:#}"))
    };
    assert_eq!(find("physics")["version"], bumped.as_str());
    assert!(find("toy")["source"].is_null());
    assert_eq!(listed["built"], true, "{listed:#}");
    let _ = std::fs::remove_dir_all(&target);
}

// ── #2198: a game's own binary and a package from a source ───────────

/// The toy game's own `flint` (#1532): the generated launcher's `flint.rs`,
/// with the toy's parts, from the game's own `[dependencies]` line.
const TOY_FLINT_MAIN: &str = "//! The toy game's own flint (#2198).\n\
fn main() -> std::process::ExitCode {\n    \
    flint_player::packages::launch_with(&[&flint_toy::player::PACKAGE]);\n    \
    flint_cli::run_with(flint_toy::cli::extensions())\n}\n";

/// This checkout as a path a game's Cargo.toml spells (no verbatim prefix).
fn engine_spelled() -> String {
    let engine = repo().to_string_lossy().replace('\\', "/");
    engine.trim_start_matches("//?/").to_string()
}

/// A root binary for `game`, `toy-flint`, on this tree's flint-player and
/// flint-cli, with `deps` under its [dependencies] and the engine's
/// versions in its lock, so it resolves offline.
fn root_binary(game: &Path, deps: &str, main: &str) {
    let engine = engine_spelled();
    std::fs::write(
        game.join("Cargo.toml"),
        format!(
            "[package]\nname = \"toy-flint\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [workspace]\n\n[dependencies]\n\
             flint-player = {{ path = \"{engine}/crates/flint-player\", default-features = false }}\n\
             flint-cli = {{ path = \"{engine}/crates/flint-cli\", default-features = false }}\n\
             {deps}\n[patch.crates-io]\n\
             egui-winit = {{ path = \"{engine}/vendor/egui-winit\" }}\n\
             mach-dxcompiler-rs = {{ path = \"{engine}/vendor/static-dxc\" }}\n"
        ),
    )
    .unwrap();
    std::fs::create_dir_all(game.join("src")).unwrap();
    std::fs::write(game.join("src/main.rs"), main).unwrap();
    std::fs::copy(repo().join("Cargo.lock"), game.join("Cargo.lock")).unwrap();
}

/// The toy-game fixture in `dir`, taking `toy` by `line`.
fn toy_game(dir: &Path, line: &str) -> PathBuf {
    let game = dir.join("toy-game");
    copy_dir(&repo().join("tests/fixtures/packages/toy-game"), &game);
    let schemas = repo().join("schemas").to_string_lossy().replace('\\', "/");
    let manifest = std::fs::read_to_string(game.join("flint.toml"))
        .unwrap()
        .replace("../../../../schemas", &schemas);
    std::fs::write(
        game.join("flint.toml"),
        format!("{manifest}\n[packages]\n{line}\n"),
    )
    .unwrap();
    game
}

const TOY_LINE_1: &str =
    "flint-toy = { path = \".flint/packages/toy-0.1.0/crates/flint-toy\", features = [\"player\", \"cli\"] }";
const TOY_LINE_2: &str =
    "flint-toy = { path = \".flint/packages/toy-0.2.0/crates/flint-toy\", features = [\"player\", \"cli\"] }";

/// #2198 in dry runs: a game's root binary links a sourced package's crate
/// through its own line, held to the folder the build writes it out to.
/// No line, a line on another copy and a line on the folder of a version
/// the game has moved on from are each refused before cargo builds, naming
/// the line to write; the written line plans the toy's parts into the
/// binary's run.
#[test]
fn a_games_own_binary_links_the_sourced_crate_or_is_told_the_line() {
    let dir = scratch("own_binary");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = toy_game(
        &dir,
        &format!("toy = {{ version = \"~0.1\", git = \"{url}\" }}"),
    );
    root_binary(&game, "", TOY_FLINT_MAIN);

    // No line: refused, naming the written-out folder
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let e = refusal(&o, &doc);
    assert!(
        e.contains(&format!("the build takes `toy` 0.1.0 from {url}"))
            && e.contains("doesn't depend on `flint-toy`")
            && e.contains(
                "Add `flint-toy = { path = \".flint/packages/toy-0.1.0/crates/flint-toy\", \
                 features = [\"player\"] }`"
            ),
        "{e}"
    );

    // The line written: the toy's two parts in the binary's run
    root_binary(&game, TOY_LINE_1, TOY_FLINT_MAIN);
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["games"][0]["game_packages"], serde_json::json!(["toy"]));
    let features: Vec<&str> = doc["games"][0]["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f.as_str())
        .collect();
    assert!(
        features.contains(&"flint-toy/player") && features.contains(&"flint-toy/cli"),
        "{features:?}"
    );

    // Another copy of the crate (a vendored one): refused, the line to write
    copy_dir(
        &game.join(".flint/packages/toy-0.1.0"),
        &game.join("vendor/toy"),
    );
    root_binary(
        &game,
        "flint-toy = { path = \"vendor/toy/crates/flint-toy\", features = [\"player\", \"cli\"] }",
        TOY_FLINT_MAIN,
    );
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let e = refusal(&o, &doc);
    assert!(
        e.contains("its `flint-toy` dependency is the crate at ")
            && e.contains("vendor/toy/crates/flint-toy")
            && e.contains("the binary would link that copy")
            && e.contains(&format!("Write `{TOY_LINE_1}` under [dependencies]")),
        "{e}"
    );

    // The game moves to 0.2: the 0.1.0 folder is gone, and the plan says
    // the new line in place of cargo's missing manifest
    root_binary(&game, TOY_LINE_1, TOY_FLINT_MAIN);
    let manifest = std::fs::read_to_string(game.join("flint.toml"))
        .unwrap()
        .replace("~0.1", "^0.2");
    std::fs::write(game.join("flint.toml"), manifest).unwrap();
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let e = refusal(&o, &doc);
    assert!(
        e.contains("the copy of toy-0.1.0 an earlier build wrote out and this one doesn't")
            && e.contains(&format!("the build takes `toy` 0.2.0 from {url} now"))
            && e.contains(".flint/packages/toy-0.2.0/crates/flint-toy"),
        "{e}"
    );
    root_binary(&game, TOY_LINE_2, TOY_FLINT_MAIN);
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(doc["games"][0]["game_packages"], serde_json::json!(["toy"]));
}

/// The scope's second half: a root binary on the crate the engine carries
/// of a package the list takes from a source (ocean from a folder,
/// bumped: nothing carried depends on it) is refused before cargo, naming the carried copy and the line.
#[test]
fn a_games_own_binary_on_the_carried_crate_of_a_sourced_package_is_refused() {
    let dir = scratch("own_binary_carried");
    let ocean = repo().join("packages/ocean");
    let text = std::fs::read_to_string(ocean.join("package.toml")).unwrap();
    let t: toml::Table = text.parse().unwrap();
    let carried = t["package"]["version"].as_str().unwrap().to_string();
    let mut bumped = semver::Version::parse(&carried).unwrap();
    bumped.patch += 1;
    let local = dir.join("ocean-local");
    copy_dir(&ocean, &local);
    let manifest = local.join("package.toml");
    let m = std::fs::read_to_string(&manifest).unwrap().replacen(
        &format!("version = \"{carried}\""),
        &format!("version = \"{bumped}\""),
        1,
    );
    std::fs::write(&manifest, m).unwrap();
    let cache = dir.join("cache");
    let game = game(
        &dir,
        "ocean = { version = \"*\", path = \"../ocean-local\" }",
    );
    let engine = engine_spelled();
    root_binary(
        &game,
        &format!("flint-ocean = {{ path = \"{engine}/packages/ocean/crates/flint-ocean\" }}"),
        "fn main() {}\n",
    );
    let (o, doc) = plan(&game, &cache, &[]);
    assert!(!o.status.success());
    let e = refusal(&o, &doc);
    assert!(
        e.contains("its `flint-ocean` dependency is the copy the engine carries")
            && e.contains(&format!("the build takes `ocean` {bumped} from path "))
            && e.contains(&format!(
                "Write `flint-ocean = {{ path = \".flint/packages/ocean-{bumped}/crates/flint-ocean\" }}`"
            )),
        "{e}"
    );
}

/// #2198's done-when, built for real into a target folder of its own: the
/// toy game's root binary, its own `flint` on the toy's written-out crate
/// from a `file://` remote, runs the toy's command and its playtest hears
/// the toy's script module. A cold debug build of flint and the player
/// twice (the engine's launcher, then the game's binary): minutes.
#[test]
#[ignore = "a real flint build into its own target folder"]
fn a_games_own_binary_runs_the_sourced_packages_module() {
    let dir = scratch("own_binary_build");
    let remote = dir.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let url = toy_remote(&remote);
    let cache = dir.join("cache");
    let game = toy_game(
        &dir,
        &format!("toy = {{ version = \"^0.2\", git = \"{url}\" }}"),
    );
    root_binary(&game, TOY_LINE_2, TOY_FLINT_MAIN);
    // Kept outside the scratch folder, so a failed run's build is reused
    let target = std::env::temp_dir().join("flint-sources-own-binary-target");
    let o = Command::new(FLINT)
        .args(["build"])
        .current_dir(&game)
        .env("CARGO_TARGET_DIR", &target)
        .env("FLINT_PACKAGE_CACHE", &cache)
        .env_remove("FLINT_PACKAGE_SOURCE")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", said(&o));
    let built = said(&o);
    assert!(built.contains("Compiling toy-flint"), "{built}");

    let exe = target
        .join("debug")
        .join(format!("toy-flint{}", std::env::consts::EXE_SUFFIX));
    let scene = game.join("scenes/spring.scene.toml");
    let scene = scene.to_string_lossy().into_owned();
    let run = |args: &[&str]| {
        let o = Command::new(&exe)
            .args(args)
            .current_dir(&game)
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}: {}", said(&o));
        serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap()
    };
    let springs = run(&["--json", "toy", "springs", &scene]);
    assert_eq!(springs["springs"][0]["entity"], "bob", "{springs}");
    let swing = game
        .join("playtests/swing.rhai")
        .to_string_lossy()
        .into_owned();
    let report = run(&[
        "--json",
        "playtest",
        &scene,
        "--test-script",
        &swing,
        "--timeout",
        "10",
    ]);
    assert_eq!(report["passed"], true, "{report:#}");
    assert_eq!(report["log"]["springs"], 1, "{report:#}");
    let _ = std::fs::remove_dir_all(&target);
}
