//! The goldens' lists (#1745): the kernel's, and each package's own.
//!
//! The kernel's list is [`KERNEL_LIST`]. A package's cases, their goldens
//! and the scenes only they load live in its folder,
//! `packages/<name>/goldens/<name>.goldens.toml`, whose `[suite] package`
//! names it. `flint goldens` with no manifest runs every list of the
//! engine it is in ([`engine_lists`]), and a list whose package this build
//! lacks is skipped, saying so.
//!
//! Where a case belongs is read from its files, by the rule `flint package
//! used` reads a project by ([`case_uses`]): the components, archetypes,
//! scene tables, script modules and specs its scene and everything the
//! scene names reach, each mapped to its owner by the package manifests.
//! [`misplaced`] holds a list to it: the kernel's list may reach no
//! package, and a package's reaches its own package and only what that
//! one requires, and the packages its `[suite] with` names (#1811: the
//! user styles' cases over a grass meadow with a skinned YBot are
//! `user-styles-with-grass-rig.goldens.toml`, with `with = ["grass",
//! "rig"]`), which a build must have too to run it. So a case
//! that would draw a package's feature can't sit in the list a build
//! without that feature runs. A model's parts count as uses too: a glTF
//! with skins is the rig's (`[provides] model_parts`).

use super::package::used::{scan, Found};
use flint_core::package::{Packages, Tier};
use flint_core::project::{shown, AssetKind, AssetScope};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The kernel's list, from the engine's root.
pub const KERNEL_LIST: &str = "crates/flint-cli/tests/golden/stylize.goldens.toml";

/// The folder of a package's own list: `packages/<name>/goldens/`.
pub const PACKAGE_GOLDENS: &str = "goldens";

/// The engine checkout `dir` is in, or the `engine/` subtree of the game
/// it is in: the nearest folder up from `dir` holding [`KERNEL_LIST`].
pub fn engine_root_from(dir: &Path) -> Option<PathBuf> {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    dir.ancestors().find_map(|d| {
        [d.to_path_buf(), d.join("engine")]
            .into_iter()
            .find(|c| c.join(KERNEL_LIST).is_file())
    })
}

/// Every list of the engine at `root`: the kernel's, then each package's
/// (`packages/*/goldens/*.goldens.toml`), by package name.
pub fn engine_lists(root: &Path) -> Vec<PathBuf> {
    let mut lists = vec![root.join(KERNEL_LIST)];
    let mut packaged: Vec<PathBuf> =
        std::fs::read_dir(root.join(flint_core::package::PACKAGES_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join(PACKAGE_GOLDENS))
            .filter(|d| d.is_dir())
            .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(".goldens.toml"))
            .collect();
    packaged.sort();
    lists.extend(packaged);
    lists
}

/// The package manifests a suite whose cases run from `root` is held to:
/// the engine's, when `root` is an engine checkout (its own lists, the
/// kernel's and its packages'). `None` for a game's suite, which no rule
/// sorts: its cases may use what its game lists, and a `[suite] package`
/// there only skips them in a build without it.
pub fn packages_for(root: &Path) -> Option<Packages> {
    if !root.join(KERNEL_LIST).is_file() {
        return None;
    }
    let packages = Packages::read(&root.join(flint_core::package::PACKAGES_DIR));
    (!packages.packages.is_empty()).then_some(packages)
}

/// The kinds a string in a case's files may name a file by, beyond a path:
/// what holds entities, effects, scripts or specs, so what it uses.
const NAMED_KINDS: &[AssetKind] = &[
    AssetKind::Prefabs,
    AssetKind::Particles,
    AssetKind::Scripts,
    AssetKind::Specs,
    AssetKind::WoozePresets,
    // A style a scene names (`style_mask { style = "hologram" }`): a user
    // style's file, the user-styles package's (#1929)
    AssetKind::Styles,
];

/// The files a case reads, from `root` with `/`: its scene, and every file
/// a string in it names, as a path (from the naming file's folder, the
/// scene's, as a prefab's `./models/..` is read at load, #1811, or from
/// `root`) or by the asset search's name for a prefab, effect, script,
/// spec or wooze preset (`template = "stylize_props"`), on through the
/// TOML files those are.
pub fn reached_files(root: &Path, scene: &str) -> Vec<String> {
    let scene_file = normal(&root.join(scene));
    let scope = AssetScope::for_scene(&scene_file);
    let scene_dir = scene_file.parent().unwrap_or(root).to_path_buf();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut queue = vec![scene_file];
    while let Some(file) = queue.pop() {
        if !file.is_file() || !seen.insert(file.clone()) {
            continue;
        }
        let toml = file.extension().is_some_and(|e| e == "toml");
        let Some(doc) = toml
            .then(|| std::fs::read_to_string(&file).ok())
            .flatten()
            .and_then(|t| t.parse::<toml::Table>().ok())
        else {
            continue;
        };
        let base = file.parent().unwrap_or(root).to_path_buf();
        strings(&toml::Value::Table(doc), &mut |s| {
            if s.is_empty() || s.contains('\n') || s.len() > 260 {
                return;
            }
            // A name the search finds a file by: a bare word (`stylize_props`),
            // or a script's file name. A path is followed as a path
            let bare = s
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            let kinds: &[AssetKind] = if bare {
                NAMED_KINDS
            } else if s.ends_with(".rhai") && !s.contains('/') {
                &[AssetKind::Scripts]
            } else {
                &[]
            };
            let named = kinds.iter().filter_map(|kind| found(&scope, *kind, s));
            let paths = [base.join(s), scene_dir.join(s), root.join(s)];
            for candidate in paths.into_iter().chain(named) {
                let candidate = normal(&candidate);
                if candidate.is_file() {
                    queue.push(candidate);
                }
            }
        });
    }
    let root = normal(root);
    seen.into_iter()
        .filter_map(|f| f.strip_prefix(&root).ok().map(shown))
        .collect()
}

/// What the asset search finds for `name`, an asset of `kind`, from
/// `scope`'s folder: asked once a run for each, as a list's cases share
/// their folders and names, and a named search reads every candidate file.
fn found(scope: &AssetScope, kind: AssetKind, name: &str) -> Option<PathBuf> {
    type Key = (String, String, PathBuf);
    static FOUND: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<Key, Option<PathBuf>>>,
    > = std::sync::OnceLock::new();
    let key = (
        format!("{kind:?}"),
        name.to_string(),
        scope.scene_dir.clone(),
    );
    let cache = FOUND.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return hit;
    }
    let hit = scope.explain(kind, name).found;
    if let Ok(mut c) = cache.lock() {
        c.insert(key, hit.clone());
    }
    hit
}

/// `path` with its `.` and `..` folded, so one file is one entry.
fn normal(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Every string in `value`, at any depth.
fn strings(value: &toml::Value, f: &mut impl FnMut(&str)) {
    match value {
        toml::Value::String(s) => f(s),
        toml::Value::Array(items) => items.iter().for_each(|v| strings(v, f)),
        toml::Value::Table(t) => t.values().for_each(|v| strings(v, f)),
        _ => {}
    }
}

/// What one case reaches of each package (the kernel left out): for each
/// package it uses itself, a line per use, `component \`terrain\` in
/// <file>`. A package only required by one it uses is not listed.
pub fn case_uses(root: &Path, scene: &str, packages: &Packages) -> BTreeMap<String, Vec<String>> {
    let files = reached_files(root, scene);
    let found: BTreeMap<String, Found> = scan(root, &files, packages);
    found
        .into_iter()
        .filter(|(_, f)| !f.uses.is_empty())
        .map(|(name, f)| {
            let lines = f
                .uses
                .iter()
                .map(|u| format!("{} `{}` in {}", u.kind, u.item, u.file))
                .collect();
            (name, lines)
        })
        .collect()
}

/// What a case's own words use (#1915): each `--style <name>` whose style a
/// package brings (its `[provides] fields` naming
/// `post_process.styles.<name>`), added to `uses` as a line
/// `` `--style invert` in the case's args ``. A case that draws invert by
/// its flag alone is the invert package's, as one whose scene has the table
/// is.
/// What a case's `--style <name>` uses when the name is a style file the
/// scene's search finds (#1929, `styles/broken.shader.toml`): the package
/// whose `[provides] specs` reads it, the user styles'.
pub fn style_file_uses(
    root: &Path,
    scene: &str,
    args: &[String],
    packages: &Packages,
    uses: &mut BTreeMap<String, Vec<String>>,
) {
    let scope = AssetScope::for_scene(&normal(&root.join(scene)));
    for pair in args.windows(2) {
        if pair[0] != "--style" {
            continue;
        }
        let name = pair[1].split(':').next().unwrap_or_default().trim();
        let Some(file) = found(&scope, AssetKind::Styles, name) else {
            continue;
        };
        let Some(owner) = packages
            .spec_owner(&shown(&file))
            .filter(|p| p.tier != Tier::Kernel)
        else {
            continue;
        };
        let line = format!("`--style {name}` in the case's args, a style file");
        let lines = uses.entry(owner.name.clone()).or_default();
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
}

pub fn arg_uses(args: &[String], packages: &Packages, uses: &mut BTreeMap<String, Vec<String>>) {
    // A `render` flag a package's manifest lists as its own (`[provides]
    // flags`, #1971: the deprecated `--render-mode`, which draws the reality
    // package's styles) is a use of that package, its value too when the
    // line names one
    for (i, arg) in args.iter().enumerate() {
        if !arg.starts_with("--") {
            continue;
        }
        let next = args.get(i + 1).map(String::as_str).unwrap_or_default();
        for p in &packages.packages {
            if p.tier == Tier::Kernel {
                continue;
            }
            let named = p.provides.flags.iter().any(|line| {
                flint_core::package::FlagLine::parse(line).is_some_and(|l| {
                    l.command == ["render"]
                        && l.flag == arg
                        && (l.value.is_none() || l.names_value(next))
                })
            });
            if named {
                let line = format!("`{arg}` in the case's args");
                let lines = uses.entry(p.name.clone()).or_default();
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
        }
    }
    for pair in args.windows(2) {
        // A look a package ships (`packages/<p>/styles/<name>.look.toml`,
        // registered with `Registry::look`, #1957) is a use of its package
        if pair[0] == "--look" {
            let name = pair[1].trim();
            let file = format!("{name}.look.toml");
            let owner = packages.packages.iter().find(|p| {
                p.tier != Tier::Kernel
                    && std::path::Path::new(&p.file)
                        .parent()
                        .is_some_and(|dir| dir.join("styles").join(&file).is_file())
            });
            if let Some(owner) = owner {
                let line = format!("`--look {name}` in the case's args");
                let lines = uses.entry(owner.name.clone()).or_default();
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
            continue;
        }
        if pair[0] != "--style" {
            continue;
        }
        let name = pair[1].split(':').next().unwrap_or_default().trim();
        let entry = format!("post_process.styles.{name}");
        let Some(owner) = packages.owner(flint_core::package::Kind::Field, &entry) else {
            continue;
        };
        if owner.tier == Tier::Kernel {
            continue;
        }
        let line = format!("`--style {name}` in the case's args");
        let lines = uses.entry(owner.name.clone()).or_default();
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
}

/// `package` and every package it requires, at any depth, the kernel left
/// out: what a build with `package` has.
pub fn with_requires(package: &str, packages: &Packages) -> BTreeSet<String> {
    let mut have = BTreeSet::new();
    let mut queue = vec![package.to_string()];
    while let Some(name) = queue.pop() {
        if !have.insert(name.clone()) {
            continue;
        }
        if let Some(p) = packages.get(&name) {
            queue.extend(
                p.requires
                    .keys()
                    .filter(|r| packages.get(r).is_none_or(|q| q.tier != Tier::Kernel))
                    .cloned(),
            );
        }
    }
    have
}

/// Why case `name`, in the list of `package` (`None`: the kernel's) whose
/// `[suite] with` names `with`, is in the wrong list, given what it `uses`
/// ([`case_uses`]): `None` when it is where it belongs.
pub fn misplaced(
    name: &str,
    package: Option<&str>,
    with: &[String],
    uses: &BTreeMap<String, Vec<String>>,
    packages: &Packages,
) -> Option<String> {
    let home = |p: &str| {
        format!(
            "{}/{p}/{PACKAGE_GOLDENS}/{p}.goldens.toml",
            flint_core::package::PACKAGES_DIR
        )
    };
    let said = |p: &str| uses[p].join("; ");
    match package {
        None => {
            // Its home: the package that brings most of what it uses
            // (`vehicle`, which requires `physics`, for a car on colliders)
            let p = uses.keys().max_by_key(|p| {
                let have = with_requires(p, packages);
                (
                    uses.keys().filter(|u| have.contains(*u)).count(),
                    std::cmp::Reverse(*p),
                )
            })?;
            Some(format!(
                "case '{name}' is in the kernel's list but uses the `{p}` package ({}), \
                 which a build without it can't draw: move the case, its golden and \
                 the scene only it loads to {}",
                said(p),
                home(p)
            ))
        }
        Some(own) => {
            let mut have = with_requires(own, packages);
            for w in with {
                have.extend(with_requires(w, packages));
            }
            if let Some(p) = uses.keys().find(|p| !have.contains(*p)) {
                return Some(format!(
                    "case '{name}' is in `{own}`'s list but uses the `{p}` package ({}), \
                     which `{own}` doesn't require: move it to {}, or to a list of \
                     `{own}`'s whose [suite] says `with = [\"{p}\"]`",
                    said(p),
                    home(p)
                ));
            }
            (!uses.contains_key(own)).then(|| {
                format!(
                    "case '{name}' is in `{own}`'s list but uses nothing of `{own}`: \
                     a build without it draws it too, so it is the kernel's ({KERNEL_LIST})"
                )
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway engine: a kernel and two packages, `glow` (a component,
    /// a scene table and a model's skins) and `halo`, which requires it.
    fn engine(dir: &Path) -> Packages {
        let write = |rel: &str, text: &str| {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "packages/engine/package.toml",
            "[package]\nname = \"engine\"\nversion = \"0.1.0\"\ntier = \"kernel\"\n\
             summary = \"k\"\napi = \"0.1.0\"\n\n[provides]\ncomponents = [\"transform\"]\n",
        );
        write(
            "packages/glow/package.toml",
            "[package]\nname = \"glow\"\nversion = \"0.1.0\"\ntier = \"standard\"\n\
             summary = \"g\"\nengine = \"^0.1\"\n\n[provides]\ncomponents = [\"glow_field\"]\n\
             scene_tables = [\"glow\"]\nmodel_parts = [\"skin\"]\n",
        );
        write(
            "packages/halo/package.toml",
            "[package]\nname = \"halo\"\nversion = \"0.1.0\"\ntier = \"feature\"\n\
             summary = \"h\"\nengine = \"^0.1\"\n\n[requires]\nglow = \"*\"\n\n\
             [provides]\ncomponents = [\"halo_ring\"]\n",
        );
        let packages = Packages::read(&dir.join("packages"));
        assert!(!packages.failed(), "{:?}", packages.problems);
        packages
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("flint-1745-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The check that holds the split (#1745): a case whose scene reaches a
    /// package's component, here through a prefab, can't be the kernel's,
    /// and the message names the package, the use and where it goes.
    #[test]
    fn a_kernel_case_that_draws_a_package_is_refused() {
        let dir = scratch("kernel");
        let packages = engine(&dir);
        std::fs::create_dir_all(dir.join("scenes/prefabs")).unwrap();
        std::fs::write(
            dir.join("scenes/prefabs/lamp.prefab.toml"),
            "[prefab]\nname = \"lamp\"\n\n[entities.bulb.glow_field]\nstrength = 2.0\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("scenes/lit.scene.toml"),
            "[scene]\nname = \"Lit\"\n\n[prefabs.lamp]\ntemplate = \"./prefabs/lamp.prefab.toml\"\n\n\
             [entities.box.transform]\nposition = [0, 0, 0]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("scenes/plain.scene.toml"),
            "[scene]\nname = \"Plain\"\n\n[entities.box.transform]\nposition = [0, 0, 0]\n",
        )
        .unwrap();

        let lit = case_uses(&dir, "scenes/lit.scene.toml", &packages);
        assert_eq!(lit.keys().collect::<Vec<_>>(), ["glow"], "{lit:?}");
        let why = misplaced("lit", None, &[], &lit, &packages).expect("refused");
        assert!(why.contains("kernel's list"), "{why}");
        assert!(why.contains("`glow`"), "{why}");
        assert!(
            why.contains("component `glow_field` in scenes/prefabs/lamp.prefab.toml"),
            "{why}"
        );
        assert!(
            why.contains("packages/glow/goldens/glow.goldens.toml"),
            "{why}"
        );

        // In glow's own list it is at home
        assert_eq!(misplaced("lit", Some("glow"), &[], &lit, &packages), None);
        // ...and in halo's, which requires glow, but uses nothing of halo
        let why = misplaced("lit", Some("halo"), &[], &lit, &packages).unwrap();
        assert!(why.contains("uses nothing of `halo`"), "{why}");

        // A scene of the kernel's alone is the kernel's, and no package's
        let plain = case_uses(&dir, "scenes/plain.scene.toml", &packages);
        assert!(plain.is_empty(), "{plain:?}");
        assert_eq!(misplaced("plain", None, &[], &plain, &packages), None);
        let why = misplaced("plain", Some("glow"), &[], &plain, &packages).unwrap();
        assert!(why.contains("it is the kernel's"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A GLB with `json` as its JSON chunk and no binary one.
    fn glb(json: &str) -> Vec<u8> {
        let mut chunk = json.as_bytes().to_vec();
        while !chunk.len().is_multiple_of(4) {
            chunk.push(b' ');
        }
        let mut out = b"glTF".to_vec();
        out.extend(2u32.to_le_bytes());
        out.extend((12 + 8 + chunk.len() as u32).to_le_bytes());
        out.extend((chunk.len() as u32).to_le_bytes());
        out.extend(0x4E4F_534Au32.to_le_bytes());
        out.extend(chunk);
        out
    }

    /// A skinned model is a use (#1811): a glTF with skins draws only with
    /// the package whose `model_parts` lists `skin` (the rig's), and the
    /// prefab names it from the scene's folder, as the loader reads it. The
    /// same model without skins is the kernel's.
    #[test]
    fn a_skinned_model_is_its_package_s_use() {
        let dir = scratch("skin");
        let packages = engine(&dir);
        std::fs::create_dir_all(dir.join("scenes/prefabs")).unwrap();
        std::fs::create_dir_all(dir.join("scenes/models")).unwrap();
        std::fs::write(
            dir.join("scenes/models/bot.glb"),
            glb(r#"{"asset":{"version":"2.0"},"skins":[{"joints":[0]}],"nodes":[{}]}"#),
        )
        .unwrap();
        std::fs::write(
            dir.join("scenes/models/crate.glb"),
            glb(r#"{"asset":{"version":"2.0"},"nodes":[{}]}"#),
        )
        .unwrap();
        for (name, model) in [("bot", "bot"), ("crate", "crate")] {
            std::fs::write(
                dir.join(format!("scenes/prefabs/{name}.prefab.toml")),
                format!(
                    "[prefab]\nname = \"{name}\"\n\n[entities.it.model]\nasset = \"./models/{model}.glb\"\n"
                ),
            )
            .unwrap();
            std::fs::write(
                dir.join(format!("scenes/{name}.scene.toml")),
                format!(
                    "[scene]\nname = \"{name}\"\n\n[prefabs.{name}]\ntemplate = \"./prefabs/{name}.prefab.toml\"\n"
                ),
            )
            .unwrap();
        }

        let bot = case_uses(&dir, "scenes/bot.scene.toml", &packages);
        assert_eq!(
            bot.get("glow").map(Vec::as_slice),
            Some(&["model part `skin` in scenes/models/bot.glb".to_string()][..]),
            "{bot:?}"
        );
        let why = misplaced("bot", None, &[], &bot, &packages).expect("refused");
        assert!(why.contains("`glow`"), "{why}");
        assert_eq!(misplaced("bot", Some("glow"), &[], &bot, &packages), None);
        let crate_uses = case_uses(&dir, "scenes/crate.scene.toml", &packages);
        assert!(crate_uses.is_empty(), "{crate_uses:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A list's `with` (#1811): a case of halo's list that also reaches a
    /// package halo doesn't require is refused, unless the list's `[suite]
    /// with` names that package.
    #[test]
    fn a_list_with_another_package_may_reach_it() {
        let dir = scratch("with");
        let packages = engine(&dir);
        std::fs::write(
            dir.join("ring.scene.toml"),
            "[scene]\nname = \"Ring\"\n\n[glow]\nbloom = 1.0\n\n[entities.r.halo_ring]\nradius = 1.0\n",
        )
        .unwrap();
        let uses = case_uses(&dir, "ring.scene.toml", &packages);
        // From glow's list halo isn't reached by requires...
        let why = misplaced("ring", Some("glow"), &[], &uses, &packages).unwrap();
        assert!(why.contains("with = [\"halo\"]"), "{why}");
        // ...but a glow list with halo holds it
        let with = ["halo".to_string()];
        assert_eq!(
            misplaced("ring", Some("glow"), &with, &uses, &packages),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A package's list may reach what its package requires, and nothing
    /// else: a scene table of glow in halo's list is fine, halo's ring in
    /// glow's list is not.
    #[test]
    fn a_package_case_may_reach_what_its_package_requires() {
        let dir = scratch("requires");
        let packages = engine(&dir);
        std::fs::write(
            dir.join("ring.scene.toml"),
            "[scene]\nname = \"Ring\"\n\n[glow]\nbloom = 1.0\n\n[entities.r.halo_ring]\nradius = 1.0\n",
        )
        .unwrap();
        let uses = case_uses(&dir, "ring.scene.toml", &packages);
        assert_eq!(uses.keys().collect::<Vec<_>>(), ["glow", "halo"]);
        assert_eq!(misplaced("ring", Some("halo"), &[], &uses, &packages), None);
        // From the kernel's list it is sent to halo, which brings glow
        let why = misplaced("ring", None, &[], &uses, &packages).unwrap();
        assert!(why.contains("packages/halo/goldens/"), "{why}");
        let why = misplaced("ring", Some("glow"), &[], &uses, &packages).unwrap();
        assert!(why.contains("doesn't require"), "{why}");
        assert!(why.contains("packages/halo/goldens/"), "{why}");
        assert_eq!(
            with_requires("halo", &packages),
            ["glow", "halo"].map(String::from).into()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real lists: every case of the kernel's and of each package's is
    /// in the list its files say (the runner refuses a run otherwise, so
    /// this is that refusal as a test, with no GPU).
    #[test]
    fn every_engine_case_is_in_the_list_its_files_say() {
        let root = engine_root_from(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let packages = packages_for(&root).expect("the engine's packages");
        let lists = engine_lists(&root);
        assert!(lists.len() > 1, "no package has a list: {lists:?}");
        let mut problems = Vec::new();
        for list in &lists {
            let text = std::fs::read_to_string(list).unwrap();
            let doc: toml::Table = text.parse().unwrap();
            let package = doc["suite"].get("package").and_then(|p| p.as_str());
            let with: Vec<String> = doc["suite"]
                .get("with")
                .and_then(|w| w.as_array())
                .map(|w| {
                    w.iter()
                        .filter_map(|p| p.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            for case in doc["case"].as_array().unwrap() {
                let name = case["name"].as_str().unwrap();
                let scene = case["scene"].as_str().unwrap();
                let mut uses = case_uses(&root, scene, &packages);
                let args: Vec<String> = case
                    .get("args")
                    .and_then(|a| a.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|w| w.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                arg_uses(&args, &packages, &mut uses);
                style_file_uses(&root, scene, &args, &packages, &mut uses);
                problems.extend(misplaced(name, package, &with, &uses, &packages));
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
