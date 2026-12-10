//! #2173's done-when, with the real binary: `flint package add`, `remove`,
//! `update`, `outdated` and `info` edit a game's `[packages]`, keeping every
//! other byte of `flint.toml`, and write `flint.lock` through the plan
//! `flint build --dry-run` makes (ADR 0145 sections 5, 7, 8, 10, 11, 14).
//!
//! Every source is a throwaway `file://` repository made in the test, with
//! annotated `<name>-v<version>` tags whose messages are #2117's form, and
//! every run keeps its mirrors in a cache of its own (`FLINT_PACKAGE_CACHE`);
//! `FLINT_PACKAGE_SOURCE` points the default source at one, so nothing
//! reaches GitHub. Games are in the system temp folder, outside the engine.
//!
//! What isn't run here: a real `flint build` (each story's last step is the
//! dry run, which writes the same lock a build writes; the real build of a
//! fetched package is `package_sources_cli::a_fetched_package_builds_and_plays`).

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
        .join(format!("flint-package-commands-{}", std::process::id()))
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

/// A manifest's `[package] version`.
fn version_of(package: &str) -> String {
    let text = std::fs::read_to_string(repo().join("packages").join(package).join("package.toml"))
        .unwrap();
    let t: toml::Table = text.parse().unwrap();
    t["package"]["version"].as_str().unwrap().to_string()
}

/// The kernel's `api`, and the caret on it a package's `engine` is written
/// with (`^0.1`): never a number in the test (#2151).
fn api() -> String {
    let text = std::fs::read_to_string(repo().join("packages/engine/package.toml")).unwrap();
    let t: toml::Table = text.parse().unwrap();
    t["package"]["api"].as_str().unwrap().to_string()
}

fn engine_range() -> String {
    let v = semver::Version::parse(&api()).unwrap();
    if v.major > 0 {
        format!("^{}", v.major)
    } else {
        format!("^0.{}", v.minor)
    }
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

fn url_of(dir: &Path) -> String {
    let p = dir.to_string_lossy().replace('\\', "/");
    format!("file:///{}", p.trim_start_matches('/'))
}

/// One release in a source repository.
struct Rel<'a> {
    name: &'a str,
    version: &'a str,
    engine: &'a str,
    requires: &'a [(&'a str, &'a str)],
    recommends: &'a [(&'a str, &'a str)],
    notes: &'a str,
}

fn toml_pairs(table: &str, pairs: &[(&str, &str)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let mut out = format!("\n\n[{table}]");
    for (k, v) in pairs {
        out.push_str(&format!("\n{k} = {v:?}"));
    }
    out
}

/// A source repository at `dir`, `main` checked out, uploads filtered.
fn remote(dir: &Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "uploadpack.allowFilter", "true"]);
    url_of(dir)
}

/// `from`'s package folder committed at `packages/<name>/` with the
/// release's version, engine, requires and recommends in its manifest, and
/// tagged `<name>-v<version>` with #2117's message.
fn release(dir: &Path, from: &Path, rel: &Rel) {
    let pkg = dir.join("packages").join(rel.name);
    let _ = std::fs::remove_dir_all(&pkg);
    copy_dir(from, &pkg);
    let file = pkg.join("package.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut t: toml::Table = text.parse().unwrap();
    let p = t["package"].as_table_mut().unwrap();
    p.insert("version".into(), rel.version.into());
    p.insert("engine".into(), rel.engine.into());
    let pairs = |pairs: &[(&str, &str)]| -> toml::Value {
        toml::Value::Table(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), toml::Value::from(*v)))
                .collect(),
        )
    };
    t.remove("requires");
    t.remove("recommends");
    if !rel.requires.is_empty() {
        t.insert("requires".into(), pairs(rel.requires));
    }
    if !rel.recommends.is_empty() {
        t.insert("recommends".into(), pairs(rel.recommends));
    }
    std::fs::write(&file, toml::to_string(&t).unwrap()).unwrap();
    std::fs::write(pkg.join("RELEASE"), format!("{}\n", rel.version)).unwrap();
    git(dir, &["add", "-A"]);
    git(
        dir,
        &[
            "commit",
            "-q",
            "-m",
            &format!("{} {}", rel.name, rel.version),
        ],
    );
    let message = format!(
        "[package]\nname = \"{}\"\nversion = \"{}\"\nengine = \"{}\"{}{}\n\nNotes:\n{}\n",
        rel.name,
        rel.version,
        rel.engine,
        toml_pairs("requires", rel.requires),
        toml_pairs("recommends", rel.recommends),
        rel.notes
    );
    tag(dir, &format!("{}-v{}", rel.name, rel.version), &message);
}

/// An `engine-v<api>` tag on the source's head, as the release workflow
/// writes the kernel's (its `api`, no `engine` range).
fn engine_release(dir: &Path, api: &str) {
    std::fs::write(dir.join("ENGINE"), format!("{api}\n")).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", &format!("engine {api}")]);
    let message = format!(
        "[package]\nname = \"engine\"\nversion = \"{api}\"\napi = \"{api}\"\n\nNotes:\n- the kernel at {api}: breaks the 0.x API\n"
    );
    tag(dir, &format!("engine-v{api}"), &message);
}

fn tag(dir: &Path, name: &str, message: &str) {
    let file = dir.join(".git").join("TAG_MSG");
    std::fs::write(&file, message).unwrap();
    let file = file.to_string_lossy().into_owned();
    git(dir, &["tag", "-a", name, "-F", &file, "--cleanup=verbatim"]);
}

/// The toy fixture, its `[requires]` taken out for a release that has none.
fn toy_folder(into: &Path) -> PathBuf {
    let dir = into.join("toy-src");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&repo().join("tests/fixtures/packages/toy"), &dir);
    dir
}

/// A `flint init` game in `dir` from `template`.
fn init(dir: &Path, template: &str) -> PathBuf {
    let o = Command::new(FLINT)
        .args(["init", "game", "--template", template])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", said(&o));
    dir.join("game")
}

/// Its `[packages]` table replaced by `lines`.
fn set_packages(game: &Path, lines: &str) {
    let file = game.join("flint.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let at = text.find("[packages]").expect("init writes [packages]");
    std::fs::write(&file, format!("{}[packages]\n{lines}\n", &text[..at])).unwrap();
}

/// `flint <args>` in `game`, its mirrors in `cache`, the default source
/// `source` (none: unset).
fn flint(game: &Path, cache: &Path, source: Option<&str>, args: &[&str]) -> Output {
    let mut c = Command::new(FLINT);
    c.args(args)
        .current_dir(game)
        .env("FLINT_PACKAGE_CACHE", cache)
        .env("GIT_TERMINAL_PROMPT", "0");
    match source {
        Some(s) => c.env("FLINT_PACKAGE_SOURCE", s),
        None => c.env_remove("FLINT_PACKAGE_SOURCE"),
    };
    c.output().expect("flint runs")
}

/// `flint --json <args>`, its document and the run.
fn doc(
    game: &Path,
    cache: &Path,
    source: Option<&str>,
    args: &[&str],
) -> (Output, serde_json::Value) {
    let mut words = vec!["--json"];
    words.extend_from_slice(args);
    let o = flint(game, cache, source, &words);
    let d = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", said(&o)));
    (o, d)
}

fn ok(game: &Path, cache: &Path, source: Option<&str>, args: &[&str]) -> serde_json::Value {
    let (o, d) = doc(game, cache, source, args);
    assert!(o.status.success(), "flint {args:?}: {}", said(&o));
    d
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn lock(game: &Path) -> toml::Table {
    read(&game.join("flint.lock")).parse().unwrap()
}

/// `text` less the line that starts `start`, and that line.
fn without_line<'t>(text: &'t str, start: &str) -> (String, Option<&'t str>) {
    let mut gone = None;
    let kept: String = text
        .split_inclusive('\n')
        .filter(|l| {
            let hit = l.starts_with(start);
            if hit {
                gone = Some(*l);
            }
            !hit
        })
        .collect();
    (kept, gone)
}

fn row<'d>(outdated: &'d serde_json::Value, name: &str) -> &'d serde_json::Value {
    outdated["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap_or_else(|| panic!("no row for {name}: {outdated:#}"))
}

/// The done-when's first box: in a `flint init` project `add living`
/// writes `living` as a range on the version it resolved, every other byte
/// kept, and `remove physics` writes `physics = false`. The second: `remove
/// sprite` refuses while flipbook (in the build) requires it, naming it.
#[test]
fn add_writes_a_range_on_what_resolved_and_remove_leaves_out() {
    let dir = scratch("add_remove");
    let game = init(&dir, "blank");
    let cache = dir.join("cache");
    let file = game.join("flint.toml");
    let before = read(&file);

    let added = ok(&game, &cache, None, &["package", "add", "living"]);
    let living = version_of("living");
    assert_eq!(
        added["line"],
        format!("living = \"^{living}\""),
        "{added:#}"
    );
    assert_eq!(added["version"].as_str(), Some(living.as_str()));
    assert_eq!(added["next"], "flint build");
    let after = read(&file);
    let (kept, line) = without_line(&after, "living = ");
    assert_eq!(kept, before, "every other byte kept");
    assert!(line.is_some_and(|l| l.trim_end() == format!("living = \"^{living}\"")));
    assert_eq!(
        lock(&game)["packages"]["living"]["version"].as_str(),
        Some(living.as_str())
    );
    // Listed already: refused, naming update
    let (o, again) = doc(&game, &cache, None, &["package", "add", "living"]);
    assert!(!o.status.success());
    assert!(
        again["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("flint package update living"),
        "{again:#}"
    );

    let removed = ok(&game, &cache, None, &["package", "remove", "physics"]);
    assert_eq!(removed["line"], "physics = false", "{removed:#}");
    let text = read(&file);
    assert!(text.contains("\nphysics = false"), "{text}");
    // first-person requires physics and isn't listed: it goes out too
    assert!(text.contains("\nfirst-person = false"), "{text}");
    assert!(
        removed["said"]
            .to_string()
            .contains("leaves out first-person"),
        "{removed:#}"
    );
    assert!(lock(&game)["packages"].get("physics").is_none());
    // A feature package's line goes
    ok(&game, &cache, None, &["package", "remove", "living"]);
    let t: toml::Table = read(&file).parse().unwrap();
    assert!(t["packages"].get("living").is_none(), "{t:?}");

    // flipbook, listed, requires sprite
    std::fs::write(&file, read(&file) + "flipbook = \"*\"\n").unwrap();
    let held = read(&file);
    let (o, refused) = doc(&game, &cache, None, &["package", "remove", "sprite"]);
    assert!(!o.status.success());
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("flipbook requires `sprite`") && message.contains("lists it"),
        "{message}"
    );
    assert_eq!(read(&file), held, "a refusal edits nothing");
}

/// Story 3, and the done-when's fourth box's second half: the 2d template
/// writes sprite as a range on the carried version, and `add particles`
/// deletes `particles = false`, keeping every other byte; the build then
/// takes particles in.
#[test]
fn the_2d_template_writes_sprite_as_a_range_and_add_particles_deletes_its_false() {
    let dir = scratch("story3");
    let game = init(&dir, "2d");
    let cache = dir.join("cache");
    let file = game.join("flint.toml");
    let before = read(&file);
    let t: toml::Table = before.parse().unwrap();
    let sprite = version_of("sprite");
    assert_eq!(
        t["packages"]["sprite"].as_str(),
        Some(format!("^{sprite}").as_str())
    );
    assert_eq!(t["packages"]["particles"].as_bool(), Some(false));

    let added = ok(&game, &cache, None, &["package", "add", "particles"]);
    let after = read(&file);
    let (kept, gone) = without_line(&before, "particles = false");
    assert!(gone.is_some());
    assert_eq!(after, kept, "only the `particles = false` line went");
    assert_eq!(added["line"], serde_json::Value::Null);
    assert_eq!(added["was"], "particles = false");
    let planned = ok(&game, &cache, None, &["build", "--dry-run"]);
    let included: Vec<&str> = planned["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert!(included.contains(&"particles"), "{planned:#}");
    assert!(
        planned["commands"][0]
            .as_str()
            .unwrap()
            .contains("flint-player/particles"),
        "{planned:#}"
    );
    assert_eq!(
        planned["lock"]["written"], false,
        "add wrote the lock already"
    );
}

/// The done-when's third box: against a throwaway remote with a newer tag,
/// `outdated --json` lists it, and `update` moves the lock and leaves
/// flint.toml as it was.
#[test]
fn outdated_lists_a_newer_tag_and_update_moves_the_lock_alone() {
    let dir = scratch("outdated");
    let source = dir.join("remote");
    let url = remote(&source);
    let toy = toy_folder(&dir);
    let fits = engine_range();
    let rel = |version: &'static str| Rel {
        name: "toy",
        version,
        engine: &fits,
        requires: &[("physics", "*")],
        recommends: &[],
        notes: "- toy",
    };
    release(&source, &toy, &rel("0.1.0"));
    let cache = dir.join("cache");
    let game = init(&dir, "blank");
    set_packages(
        &game,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}"),
    );
    ok(&game, &cache, None, &["build", "--dry-run"]);
    assert_eq!(
        lock(&game)["packages"]["toy"]["version"].as_str(),
        Some("0.1.0")
    );

    release(&source, &toy, &rel("0.2.0"));
    let toml_before = read(&game.join("flint.toml"));
    let outdated = ok(&game, &cache, None, &["package", "outdated"]);
    let toy_row = row(&outdated, "toy");
    assert_eq!(toy_row["version"], "0.1.0", "{toy_row:#}");
    assert_eq!(toy_row["outdated"], true);
    assert_eq!(toy_row["newest"]["version"], "0.2.0");
    assert_eq!(toy_row["command"], "flint package update toy");
    assert_eq!(read(&game.join("flint.toml")), toml_before);

    let updated = ok(&game, &cache, None, &["package", "update"]);
    assert_eq!(updated["written"], false, "{updated:#}");
    assert_eq!(updated["lock"]["written"], true);
    assert_eq!(
        read(&game.join("flint.toml")),
        toml_before,
        "flint.toml as it was"
    );
    assert_eq!(
        lock(&game)["packages"]["toy"]["version"].as_str(),
        Some("0.2.0")
    );
    assert_eq!(
        lock(&game)["packages"]["toy"]["tag"].as_str(),
        Some("toy-v0.2.0")
    );
    // Offline, a source with no mirror is said, the rest compared
    let offline = ok(
        &game,
        &dir.join("empty-cache"),
        None,
        &["package", "outdated", "--offline"],
    );
    assert!(row(&offline, "toy")["error"]
        .as_str()
        .unwrap()
        .contains("--offline"));
}

/// Story 1: a fresh 2d game whose default source holds a newer sprite
/// release the kernel admits. `outdated` names it, `update sprite` writes
/// the range on it and fetches it (sprite's recommendations printed), and
/// the build's plan then leaves `flint.lock` naming that release.
#[test]
fn story_1_a_new_2d_game_takes_the_newest_sprite() {
    let dir = scratch("story1");
    let source = dir.join("remote");
    let url = remote(&source);
    let carried = version_of("sprite");
    let mut next = semver::Version::parse(&carried).unwrap();
    next.patch += 1;
    let next = next.to_string();
    let fits = engine_range();
    release(
        &source,
        &repo().join("packages/sprite"),
        &Rel {
            name: "sprite",
            version: &next,
            engine: &fits,
            requires: &[],
            recommends: &[
                ("flipbook", "sprite sheets played as clips"),
                ("rig-2d", "skinned 2D characters"),
            ],
            notes: "- sprite: a fix",
        },
    );
    let cache = dir.join("cache");
    let game = init(&dir, "2d");
    let src = Some(url.as_str());

    let outdated = ok(&game, &cache, src, &["package", "outdated"]);
    let sprite = row(&outdated, "sprite");
    assert_eq!(
        sprite["version"].as_str(),
        Some(carried.as_str()),
        "{sprite:#}"
    );
    assert_eq!(sprite["how"], "carried");
    assert_eq!(sprite["newest"]["version"].as_str(), Some(next.as_str()));
    let o = flint(&game, &cache, src, &["package", "outdated"]);
    let text = said(&o);
    assert!(
        text.contains(&format!("{next} newest for engine")),
        "{text}"
    );

    let (o, updated) = doc(&game, &cache, src, &["package", "update", "sprite"]);
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(
        updated["line"],
        format!("sprite = \"^{next}\""),
        "{updated:#}"
    );
    assert_eq!(updated["version"].as_str(), Some(next.as_str()));
    assert_eq!(updated["source"].as_str(), Some(url.as_str()));
    let recommended: Vec<&str> = updated["recommends"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    // flipbook is a standard package, in already; rig-2d isn't listed
    assert_eq!(recommended, ["rig-2d"], "{updated:#}");
    let o = flint(&game, &cache, src, &["package", "update", "sprite"]);
    assert!(
        said(&o).contains("is the newest release its line admits"),
        "{}",
        said(&o)
    );

    let planned = ok(&game, &cache, src, &["build", "--dry-run"]);
    assert_eq!(planned["lock"]["written"], false, "{planned:#}");
    let locked = &lock(&game)["packages"]["sprite"];
    assert_eq!(locked["version"].as_str(), Some(next.as_str()));
    assert_eq!(locked["source"].as_str(), Some(url.as_str()));
    assert_eq!(
        locked["tag"].as_str(),
        Some(format!("sprite-v{next}").as_str())
    );
}

/// #2246: a release that needs an *older* kernel than the game's is refused
/// naming the newest release this engine takes, never an engine move (a
/// downgrade); one that needs a newer kernel no `engine-v*` tag admits yet
/// is refused in a sentence of its own, not "To take it: and ...". Neither
/// refusal edits flint.toml, and `outdated` offers no move for either.
#[test]
fn a_release_for_an_older_or_untagged_kernel_is_refused_in_words() {
    let dir = scratch("older_kernel");
    let source = dir.join("remote");
    let url = remote(&source);
    let toy = toy_folder(&dir);
    let api = api();
    // Below this kernel whatever its number
    let older = format!("<{api}");
    let fits = engine_range();
    for (version, engine) in [
        ("0.1.0", older.as_str()),
        ("0.2.0", fits.as_str()),
        ("0.3.0", "^9.0"),
    ] {
        release(
            &source,
            &toy,
            &Rel {
                name: "toy",
                version,
                engine,
                requires: &[],
                recommends: &[],
                notes: "- a toy",
            },
        );
    }
    let cache = dir.join("cache");
    let src = Some(url.as_str());
    let game = init(&dir, "blank");
    let file = game.join("flint.toml");
    let held = read(&file);

    let (o, refused) = doc(&game, &cache, src, &["package", "add", "toy@=0.1.0"]);
    assert!(!o.status.success());
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert_eq!(
        message,
        format!(
            "refused: toy 0.1.0 needs engine {older} (older than this game's {api}); the newest \
             release for this engine is 0.2.0"
        ),
    );
    assert_eq!(read(&file), held, "a refusal edits nothing");

    // The source has no `engine-v9` tag
    let (o, refused) = doc(&game, &cache, src, &["package", "add", "toy@^0.3"]);
    assert!(!o.status.success());
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("toy 0.3.0 needs engine ^9.0"), "{message}");
    assert!(
        message.ends_with(&format!(
            ". {url} has no `engine-v*` release tag that ^9.0 admits yet"
        )),
        "{message}"
    );
    assert!(!message.contains(": and "), "{message}");
    assert_eq!(read(&file), held, "a refusal edits nothing");

    // Taken at 0.2.0: the newer one is named, with no engine tag to move to,
    // and the older one never
    set_packages(
        &game,
        &format!("toy = {{ version = \"*\", git = \"{url}\" }}"),
    );
    ok(&game, &cache, src, &["build", "--dry-run"]);
    assert_eq!(
        lock(&game)["packages"]["toy"]["version"].as_str(),
        Some("0.2.0")
    );
    let outdated = ok(&game, &cache, src, &["package", "outdated"]);
    let toy_row = row(&outdated, "toy");
    assert_eq!(toy_row["newer"]["version"], "0.3.0", "{toy_row:#}");
    assert!(toy_row["newer"]["engine_tag"].is_null(), "{toy_row:#}");
}

/// The game's `engine/` as a link to this engine checkout: a subtree, as
/// `flint build` finds one, without copying the engine.
fn link_engine(game: &Path) -> PathBuf {
    let link = game.join("engine");
    #[cfg(windows)]
    {
        let o = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(repo())
            .output()
            .unwrap();
        assert!(o.status.success(), "mklink: {}", said(&o));
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo(), &link).unwrap();
    link
}

/// The link taken away, never what it names.
fn unlink_engine(link: &Path) {
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    std::fs::remove_file(link).unwrap();
}

/// Story 2: a game locked to an older toy. `outdated` names the newer
/// release, `info toy` shows which release added a script function, and
/// `update toy` moves the lock, brings the package the new release
/// requires (deleting `physics = false`) and names the one it recommends.
/// `update toy@^0.3`, which needs a newer kernel, is refused, printing the
/// `git subtree pull` line for the engine tag that admits it.
#[test]
fn story_2_six_months_on_a_newer_toy() {
    let dir = scratch("story2");
    let source = dir.join("remote");
    let url = remote(&source);
    let toy = toy_folder(&dir);
    let fits = engine_range();
    release(
        &source,
        &toy,
        &Rel {
            name: "toy",
            version: "0.1.0",
            engine: &fits,
            requires: &[],
            recommends: &[],
            notes: "- the first toy",
        },
    );
    let cache = dir.join("cache");
    let src = Some(url.as_str());
    let game = init(&dir, "blank");
    let link = link_engine(&game);
    let result = std::panic::catch_unwind(|| {
        set_packages(
            &game,
            &format!(
                "physics = false\nfirst-person = false\ntoy = {{ version = \"*\", git = \"{url}\" }}"
            ),
        );
        let planned = ok(&game, &cache, src, &["build", "--dry-run"]);
        assert!(planned["lock"]["file"]
            .as_str()
            .unwrap()
            .ends_with("flint.lock"));
        assert_eq!(lock(&game)["engine"]["source"].as_str(), Some("subtree"));
        assert_eq!(
            lock(&game)["packages"]["toy"]["version"].as_str(),
            Some("0.1.0")
        );

        // Six months on
        release(
            &source,
            &toy,
            &Rel {
                name: "toy",
                version: "0.2.0",
                engine: &fits,
                requires: &[("physics", "*")],
                recommends: &[("living", "props that hold and glide beside the springs")],
                notes: "- adds toy_pull(), a spring's pull this step",
            },
        );
        release(
            &source,
            &toy,
            &Rel {
                name: "toy",
                version: "0.3.0",
                engine: "^9.0",
                requires: &[("physics", "*")],
                recommends: &[],
                notes: "- toy for the 9.0 kernel",
            },
        );
        engine_release(&source, "9.0.0");

        let outdated = ok(&game, &cache, src, &["package", "outdated"]);
        let toy_row = row(&outdated, "toy");
        assert_eq!(toy_row["how"], "locked", "{toy_row:#}");
        assert_eq!(toy_row["newest"]["version"], "0.2.0");
        assert_eq!(toy_row["newer"]["version"], "0.3.0");
        assert_eq!(toy_row["newer"]["engine_tag"], "engine-v9.0.0");
        let engine_row = row(&outdated, "engine");
        assert_eq!(engine_row["newest"]["version"], "9.0.0");
        assert_eq!(engine_row["how"], "subtree");

        let info = ok(&game, &cache, src, &["package", "info", "toy"]);
        let added = info["releases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r["notes"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("toy_pull()")
            })
            .unwrap_or_else(|| panic!("a release's notes name toy_pull(): {info:#}"));
        assert_eq!(added["version"], "0.2.0");
        assert_eq!(added["admits_this_engine"], true);
        let o = flint(&game, &cache, src, &["package", "info", "toy"]);
        assert!(said(&o).contains("adds toy_pull()"), "{}", said(&o));
        let engine = ok(&game, &cache, src, &["package", "info", "engine"]);
        assert_eq!(engine["releases"][0]["tag"], "engine-v9.0.0", "{engine:#}");

        let (o, updated) = doc(&game, &cache, src, &["package", "update", "toy"]);
        assert!(o.status.success(), "{}", said(&o));
        assert_eq!(updated["version"], "0.2.0", "{updated:#}");
        let text = read(&game.join("flint.toml"));
        assert!(!text.contains("physics = false"), "{text}");
        assert!(text.contains("first-person = false"), "{text}");
        let said_lines = updated["said"].to_string();
        assert!(said_lines.contains("brings physics"), "{said_lines}");
        assert!(
            said_lines.contains("0.3.0 is newer and needs engine ^9.0"),
            "{said_lines}"
        );
        assert_eq!(updated["recommends"][0]["name"], "living", "{updated:#}");
        assert_eq!(
            lock(&game)["packages"]["toy"]["version"].as_str(),
            Some("0.2.0")
        );
        assert!(lock(&game)["packages"].get("physics").is_some());

        let held = read(&game.join("flint.toml"));
        let (o, refused) = doc(&game, &cache, src, &["package", "update", "toy@^0.3"]);
        assert!(!o.status.success());
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("toy 0.3.0 needs engine ^9.0"), "{message}");
        assert!(
            message.contains(&format!(
                "git subtree pull --prefix engine {url} engine-v9.0.0 --squash"
            )),
            "{message}"
        );
        assert_eq!(
            read(&game.join("flint.toml")),
            held,
            "a refusal edits nothing"
        );
    });
    unlink_engine(&link);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}
