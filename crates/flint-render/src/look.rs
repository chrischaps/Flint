//! Looks (#279, #356): named post-processing presets laid over a scene.
//!
//! A look is a `styles/<name>.look.toml`, beside the `*.styleguide.toml`
//! generation guides: a `[look]` table that says what it is and what to tune,
//! and a `[post_process]` block in exactly the scene format. Blocks merge key
//! by key (tables merge, everything else replaces), so a look changes only
//! what it names.
//!
//! Two ways in, which differ only in who wins a key both name:
//!
//! - a scene's `[post_process] look = "graphite"` lays the look *under* the
//!   scene's own keys ([`resolve`]), so a scene can take a look and adjust it;
//! - `flint render --look graphite` lays it *over* the scene's block
//!   ([`Look::apply`]), so a look can be tried on any scene as it is.
//!
//! The player and viewer resolve a scene's look on load; F4's Look picker
//! and Rhai's `set_look` re-resolve the same authored keys with another.
//! Every read goes through `flint_core::vfs`, so a game bundle's looks work
//! on the web; the engine's own looks are compiled in.

use flint_core::project::{shown, AssetKind, AssetScope, OrderChange, Project};
use flint_core::vfs;
use flint_scene::PostProcessDef;
use std::path::{Path, PathBuf};

/// The looks style packages brought (ADR 0143 decision 4, #1915), each
/// once by name: a host adds the package list's at launch
/// ([`add_package_look`]), so a look goes with its family's package. The
/// kernel compiles in none (#1917): its list went with #1982's last look
/// (packages/<p>/styles/<name>.look.toml, `Registry::look`), and
/// `scripts/package-names-check.py` fails an `include_str!` of a
/// `.look.toml` in any kernel crate.
static PACKAGE_LOOKS: std::sync::RwLock<Vec<PackageLook>> = std::sync::RwLock::new(Vec::new());

/// A look a style package brought: whose it is, its name and its text.
#[derive(Clone, Copy)]
struct PackageLook {
    package: &'static str,
    name: &'static str,
    text: &'static str,
}

/// The packages whose looks a project leaves out (its `[packages]`,
/// [`leave_out_package_looks`], #2017), by the project: its root and its
/// list as written. Their looks stay registered but a scope in that
/// project doesn't find them, and asking for one names its package. Kept
/// by project, not for the process, since what a list leaves out is the
/// list's alone: two projects in one process (`flint goldens`' cases, a
/// test binary's games) each see their own.
type LeftOut = (PathBuf, flint_core::package::PackageList, Vec<String>);
static LEFT_OUT: std::sync::RwLock<Vec<LeftOut>> = std::sync::RwLock::new(Vec::new());

/// Looks this build has none of, each with its package and why
/// ([`note_missing_look`], #2017): a package compiled out of the build.
static MISSING: std::sync::RwLock<Vec<(String, String, String)>> =
    std::sync::RwLock::new(Vec::new());

/// Add package `package`'s look (`Registry::look`), from the run's launch:
/// found by name before any file is searched. The same name again keeps
/// the first.
pub fn add_package_look(package: &'static str, name: &'static str, text: &'static str) {
    let mut looks = PACKAGE_LOOKS.write().unwrap_or_else(|e| e.into_inner());
    if !looks.iter().any(|l| l.name == name) {
        looks.push(PackageLook {
            package,
            name,
            text,
        });
    }
}

/// Leave out of `project`'s look search the looks of each package
/// `left_out` names (its `[packages]` leaving it out, #2017), as
/// `StyleRegistry::leave_out_packages` does their styles: a scope in that
/// project no longer finds one by name, and a scene's `look`, `--look` or
/// `set_look` naming it hears whose it is. A host calls it where it reads
/// the list against the manifests (`InUse`), with the looks already added
/// ([`add_package_look`]). A project with no `[packages]` leaves nothing
/// out, and is never asked about.
pub fn leave_out_package_looks(project: &Project, left_out: impl Fn(&str) -> bool) {
    let Some(list) = &project.packages else {
        return;
    };
    // The packages of the looks this build has, and of those it was built
    // without ([`note_missing_look`]): a list that leaves a package out is
    // the reason to give, whether or not the build has the package
    let mut packages: Vec<String> = PACKAGE_LOOKS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|l| l.package.to_string())
        .collect();
    packages.extend(
        MISSING
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(_, package, _)| package.clone()),
    );
    let mut gone: Vec<String> = Vec::new();
    for package in packages {
        if left_out(&package) && !gone.contains(&package) {
            gone.push(package);
        }
    }
    let mut record = LEFT_OUT.write().unwrap_or_else(|e| e.into_inner());
    record.retain(|(root, l, _)| !(*root == project.root && l == list));
    if !gone.is_empty() {
        record.push((project.root.clone(), list.clone(), gone));
    }
}

/// The packages whose looks `project` leaves out
/// ([`leave_out_package_looks`]), none for a project nobody said of.
fn left_out_of(project: &Project) -> Vec<String> {
    let Some(list) = &project.packages else {
        return Vec::new();
    };
    LEFT_OUT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(root, l, _)| *root == project.root && l == list)
        .map(|(_, _, gone)| gone.clone())
        .unwrap_or_default()
}

/// Note that look `name` is package `package`'s and this build has none
/// of it, `why` (`this build has none of it`, #2017): asking for it says
/// so ([`missing_look`]). A look the build has, or one noted already, is
/// passed over.
pub fn note_missing_look(name: &str, package: &str, why: &str) {
    let found = PACKAGE_LOOKS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|l| l.name == name);
    let mut missing = MISSING.write().unwrap_or_else(|e| e.into_inner());
    if found || missing.iter().any(|(n, _, _)| n == name) {
        return;
    }
    missing.push((name.to_string(), package.to_string(), why.to_string()));
}

/// Why look `name` isn't found by name from `scope`, when its project
/// leaves its package out ([`leave_out_package_looks`]) or this build
/// lacks it ([`note_missing_look`]): `the `pencil` package's look, and
/// [packages] in flint.toml leaves it out`. The look's counterpart of
/// `StyleRegistry::missing`.
pub fn missing_look(name: &str, scope: &AssetScope) -> Option<String> {
    let left_out = left_out_of(&scope.project);
    let held = PACKAGE_LOOKS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|l| l.name == name)
        .map(|l| (l.package.to_string(), None));
    let (package, why) = held.or_else(|| {
        MISSING
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, package, why)| (package.clone(), Some(why.clone())))
    })?;
    if left_out.contains(&package) {
        return Some(format!(
            "the `{package}` package's look, and [packages] in flint.toml leaves it out"
        ));
    }
    why.map(|why| format!("the `{package}` package's look, and {why}"))
}

/// Every compiled-in look: the style packages', in the order they came.
fn builtins() -> Vec<(&'static str, &'static str)> {
    PACKAGE_LOOKS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|l| (l.name, l.text))
        .collect()
}

/// The compiled-in looks `scope` finds by name: [`builtins`] less those of
/// a package its project leaves out (#2017).
fn builtins_in(scope: &AssetScope) -> Vec<(&'static str, &'static str)> {
    let left_out = left_out_of(&scope.project);
    PACKAGE_LOOKS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|l| !left_out.iter().any(|p| p == l.package))
        .map(|l| (l.name, l.text))
        .collect()
}

/// The names of the looks compiled in, the style packages' after the
/// engine's.
pub fn builtin_names() -> impl Iterator<Item = &'static str> {
    builtins().into_iter().map(|(name, _)| name)
}

/// A look as written.
#[derive(Debug, Clone)]
pub struct Look {
    pub name: String,
    pub description: String,
    /// Sweeps worth trying first, in `flint render --sweep` syntax.
    pub tune: Vec<String>,
    /// Advice for whoever tunes it (an agent, mostly).
    pub notes: String,
    /// Where it came from: a path, or `built-in`.
    pub source: String,
    /// The `[post_process]` block to merge.
    pub post_process: toml::Table,
}

impl Look {
    /// Parse a look's text; `name` is used when `[look] name` is absent.
    pub fn parse(name: &str, text: &str, source: &str) -> Result<Self, String> {
        let at = format!("look '{name}' ({source})");
        let mut root: toml::Table = toml::from_str(text).map_err(|e| format!("{at}: {e}"))?;
        let meta = match root.remove("look") {
            Some(toml::Value::Table(t)) => t,
            Some(_) => return Err(format!("{at}: [look] must be a table")),
            None => toml::Table::new(),
        };
        let post_process = match root.remove("post_process") {
            Some(toml::Value::Table(t)) => t,
            Some(_) => return Err(format!("{at}: [post_process] must be a table")),
            None => return Err(format!("{at} has no [post_process] block")),
        };
        if let Some(key) = root.keys().next() {
            return Err(format!(
                "{at}: unknown top-level table [{key}] (a look has [look] and [post_process])"
            ));
        }
        if post_process.contains_key("look") {
            return Err(format!("{at}: a look can't name another look"));
        }
        let text_of = |key: &str| {
            meta.get(key)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let tune = meta
            .get("tune")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let look = Self {
            name: meta
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(name)
                .to_string(),
            description: text_of("description"),
            notes: text_of("notes"),
            tune,
            source: source.to_string(),
            post_process,
        };
        // Catch a misspelt field or style now, not as a silent default later.
        look.apply(None)
            .map_err(|e| format!("look '{}' ({source}): {e}", look.name))?;
        Ok(look)
    }

    /// The scene's `[post_process]` with this look merged over it (what
    /// `flint render --look` does).
    pub fn apply(&self, scene: Option<&PostProcessDef>) -> Result<PostProcessDef, String> {
        overlay(scene, &self.post_process)
    }

    /// Whether the look is one of the engine's compiled-in ones.
    pub fn is_builtin(&self) -> bool {
        self.source == "built-in"
    }

    /// What `seen` says of this look's tables for styles that aren't built
    /// in (#1272): a style none of them holds, or a key or value the style
    /// doesn't take. A look carries no registry (#742), so [`Look::parse`]
    /// judges only the built-ins' tables; the rest are judged here against
    /// the registries of the scenes that can take the look: a scene's own,
    /// or each folder of a project (`flint check`). The first registry
    /// holding a style judges its table.
    pub fn style_warnings(&self, seen: &[&crate::stylize::StyleRegistry]) -> Vec<String> {
        // Parsing laid it once already, so this can't fail on a parsed look
        let Ok(def) = self.apply(None) else {
            return Vec::new();
        };
        let mut warnings = Vec::new();
        for (name, table) in def.style_tables() {
            if crate::stylize::is_builtin(&name) {
                continue;
            }
            let Some(judge) = seen.iter().find(|styles| styles.find(&name).is_some()) else {
                let known: std::collections::BTreeSet<&str> =
                    seen.iter().flat_map(|styles| styles.names()).collect();
                let near = flint_core::diagnostic::did_you_mean(&name, known.iter().copied())
                    .map(|hint| format!("; {hint}"))
                    .unwrap_or_default();
                warnings.push(format!(
                    "unknown style '{name}' in [post_process.styles]: not built in, and no \
                     styles/ folder a scene taking the look can see has it{near}"
                ));
                continue;
            };
            let one = std::collections::BTreeMap::from([(name, table)]);
            warnings.extend(crate::stylize::StyleSettings::from_tables(&one, judge).1);
        }
        warnings
    }
}

/// `base` with `over` merged into it, checked by deserializing the result.
/// Keys `PostProcessDef` doesn't have are refused, so a typo can't vanish.
pub fn overlay(
    base: Option<&PostProcessDef>,
    over: &toml::Table,
) -> Result<PostProcessDef, String> {
    lay(base, over, Keys::Look)
}

/// Whose keys [`lay`] puts down.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keys {
    /// A look file's (or a sweep's): each mistake is refused, so a typo
    /// in a look can't vanish into a default.
    Look,
    /// A scene's authored `[post_process]`, laid back over a look
    /// ([`resolve`]). The loader has already read these and warned about
    /// each mistake (`warning[unknown-field]`, `post-range`, a style
    /// table's), so they are laid as the loader drew them: an unknown key
    /// is left out, a value past its range and a style table's warning
    /// stand. Refusing them here made every look fail in play on a key
    /// the scene had been warned about and drawn without (#896).
    Scene,
}

fn lay(
    base: Option<&PostProcessDef>,
    over: &toml::Table,
    keys: Keys,
) -> Result<PostProcessDef, String> {
    let mut table = match base {
        Some(def) => toml::Table::try_from(def)
            .map_err(|e| format!("serializing the scene's [post_process]: {e}"))?,
        None => toml::Table::new(),
    };
    // Both sides in the style-table spelling first (#298), so a look's
    // `[styles.kuwahara] radius` overrides a scene's `kuwahara_radius`
    // and the other way round
    flint_scene::fold_legacy_style_keys(&mut table);
    let mut over = over.clone();
    flint_scene::fold_legacy_style_keys(&mut over);
    let unknown = PostProcessDef::unknown_fields(&over);
    match keys {
        Keys::Scene => {
            for (key, _) in unknown {
                over.remove(&key);
            }
        }
        Keys::Look => {
            if let Some((key, near)) = unknown.into_iter().next() {
                return Err(format!(
                    "[post_process] has no field '{key}'{}",
                    did_you_mean(near)
                ));
            }
            // A built-in effect's value past what it is tuned for is
            // refused, as a style value in a look is (#355, #741); a
            // scene's only warns
            if let Some(first) = flint_schema::post_effects::range_warnings(&over)
                .into_iter()
                .next()
            {
                return Err(format!("[post_process] {first}"));
            }
        }
    }
    merge(&mut table, &over);
    let def: PostProcessDef = toml::Value::Table(table)
        .try_into()
        .map_err(|e| format!("[post_process]: {e}"))?;
    if keys == Keys::Scene {
        // The look under these keys was checked whole when it was read
        // (`found.apply(None)`); what the scene adds the loader judged
        return Ok(def);
    }
    // A built-in style's table is checked as a scene's is. A look carries
    // no registry: a table naming a game's or a user style is read, and
    // warned about, against the registry of the scene it is laid on (#742);
    // `flint check` judges it against its project's (`Look::style_warnings`,
    // #1272)
    let builtin: std::collections::BTreeMap<String, toml::Table> = def
        .styles
        .iter()
        .filter(|(name, _)| crate::stylize::is_builtin(name))
        .map(|(name, table)| (name.clone(), table.clone()))
        .collect();
    let (_, warnings) =
        crate::stylize::StyleSettings::from_tables(&builtin, &crate::stylize::StyleRegistry::new());
    if let Some(first) = warnings.into_iter().next() {
        return Err(first);
    }
    Ok(def)
}

/// ", did you mean 'x'?" when a known name is close
/// ([`PostProcessDef::closest_field`], shared with the scene loader's
/// warning, #354).
pub fn did_you_mean(near: Option<String>) -> String {
    near.map(|k| format!(", did you mean '{k}'?"))
        .unwrap_or_default()
}

/// Merge `over` into `base`: tables recurse, everything else replaces.
pub fn merge(base: &mut toml::Table, over: &toml::Table) {
    for (key, value) in over {
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

/// A scene's `[post_process]` with `look` laid under its own keys (#356).
///
/// `def` is the block as loaded (its [`PostProcessDef::authored`] keys are
/// what wins), or one an earlier `resolve` returned: the result keeps the
/// authored keys, so resolving it again with another look starts from the
/// scene, not from the last look. `look = None` (or `""`) is the scene's
/// keys alone. A block built in code has no authored record, and then the
/// look goes over it, as `--look` does.
///
/// Pass `def.look.as_deref()` for the look the scene names.
pub fn resolve(
    def: &PostProcessDef,
    look: Option<&str>,
    scene_path: impl AsRef<Path>,
) -> Result<PostProcessDef, String> {
    // No look to find, no project to find either
    if look.is_none_or(|name| name.trim().is_empty()) {
        return resolve_with(def, None, &mut |_| unreachable!("no look is named"));
    }
    resolve_in(def, look, &AssetScope::for_scene(scene_path.as_ref()))
}

/// [`resolve`] for a host that holds the scene's project: the look is
/// searched for from `scope`.
pub fn resolve_in(
    def: &PostProcessDef,
    look: Option<&str>,
    scope: &AssetScope,
) -> Result<PostProcessDef, String> {
    resolve_with(def, look, &mut |name| find_in(name, scope))
}

/// [`resolve_in`], with a look in `read` (by the name asked) taken from
/// there instead of searched for and read again (#1159): the player keeps
/// a scene's `preload_looks` as read at its entry, so the cut to one asks
/// nothing of the disk (that search stalled a cut 68 ms, measured). A
/// name `read` doesn't hold is found as `resolve_in` finds it.
pub fn resolve_read(
    def: &PostProcessDef,
    look: Option<&str>,
    scope: &AssetScope,
    read: &std::collections::HashMap<String, Look>,
) -> Result<PostProcessDef, String> {
    resolve_with(def, look, &mut |name| match read.get(name) {
        Some(found) => Ok(found.clone()),
        None => find_in(name, scope),
    })
}

fn resolve_with(
    def: &PostProcessDef,
    look: Option<&str>,
    find: &mut dyn FnMut(&str) -> Result<Look, String>,
) -> Result<PostProcessDef, String> {
    let authored = def.authored.as_ref().map(|t| {
        let mut t = t.clone();
        t.remove("look");
        t
    });
    let look = look.filter(|name| !name.trim().is_empty());
    let mut out = match (look, &authored) {
        (None, Some(keys)) => lay(None, keys, Keys::Scene)?,
        (None, None) => def.clone(),
        (Some(name), Some(keys)) => {
            let found = find(name)?;
            // `find` read the look whole (`Look::parse`), refusing its own
            // mistakes and naming it; only the scene's keys go on leniently
            lay(Some(&found.apply(None)?), keys, Keys::Scene)?
        }
        (Some(name), None) => {
            let found = find(name)?;
            let mut base = def.clone();
            base.look = None;
            found.apply(Some(&base))?
        }
    };
    out.look = look.map(str::to_string);
    out.authored = def.authored.clone();
    Ok(out)
}

/// [`resolve`] with the look the scene names, or the block as it is (and a
/// warning) when that look can't be found or doesn't fit: a scene still
/// plays without its look.
pub fn resolve_scene(def: &PostProcessDef, scene_path: impl AsRef<Path>) -> PostProcessDef {
    if def.look.is_none() {
        return def.clone();
    }
    let scene_path = scene_path.as_ref();
    resolve_scene_in(def, scene_path, &AssetScope::for_scene(scene_path))
}

/// [`resolve_scene`] for a host that holds the scene's project.
pub fn resolve_scene_in(
    def: &PostProcessDef,
    scene_path: &Path,
    scope: &AssetScope,
) -> PostProcessDef {
    let Some(name) = def.look.as_deref() else {
        return def.clone();
    };
    match resolve_in(def, Some(name), scope) {
        Ok(out) => out,
        Err(e) => {
            tracing::warn!(
                "{}: [post_process] look = \"{name}\": {e} (drawn without it)",
                scene_path.display()
            );
            let mut out = resolve_in(def, None, scope).unwrap_or_else(|_| def.clone());
            out.look = None;
            out
        }
    }
}

/// Find a look by name or path for the scene at `scene_path`, in its
/// project. See [`find_in`].
pub fn find(name_or_path: &str, scene_path: impl AsRef<Path>) -> Result<Look, String> {
    find_in(name_or_path, &AssetScope::for_scene(scene_path.as_ref()))
}

/// Find a look by name or path, by the project's one asset search from
/// `scope` (ADR 0114; [`AssetKind::Looks`]): `styles/<name>.look.toml`, or
/// the name as a path, in the scene's directory, each directory above it up
/// to the project root, then the mounted engine. A file the search finds
/// wins over a built-in look of the same name; the built-ins come after.
/// A path ending `.toml` that is not a `.look.toml` is a file named by a
/// path of its own ([`AssetKind::Files`]), searched the same way.
pub fn find_in(name_or_path: &str, scope: &AssetScope) -> Result<Look, String> {
    let by_path = name_or_path.ends_with(".toml") && !name_or_path.ends_with(LOOK_SUFFIX);
    let answer = if by_path {
        let mut answer = scope.explain(AssetKind::Files, name_or_path);
        // TEMPORARY, with the resolver's order-change warning (#765): such
        // a path was read from the working directory and nowhere else
        let as_written = PathBuf::from(name_or_path);
        answer.order_change = (vfs::is_file(&as_written)
            && answer.found.as_deref() != Some(as_written.as_path()))
        .then(|| OrderChange {
            kind: AssetKind::Looks,
            name: name_or_path.to_string(),
            old: as_written,
            new: answer.found.clone(),
        });
        answer
    } else {
        scope.explain(AssetKind::Looks, name_or_path)
    };
    if let Some(change) = &answer.order_change {
        change.log();
    }
    if let Some(path) = &answer.found {
        let text = vfs::read_to_string(path)
            .map_err(|e| format!("reading look {}: {e}", path.display()))?;
        return Look::parse(&file_stem(path), &text, &shown(path));
    }
    if let Some((name, text)) = builtins_in(scope)
        .into_iter()
        .find(|(n, _)| *n == name_or_path)
    {
        return Look::parse(name, text, "built-in");
    }
    let names: Vec<String> = list_in(scope).into_iter().map(|l| l.name).collect();
    // A left-out package's look says whose it is (#2017), as an unknown
    // style does (`StyleRegistry::missing_clause`), not that it's a typo
    let (whose, files) = match missing_look(name_or_path, scope) {
        Some(why) => (format!(" ({why})"), "No file of that name either"),
        None => (String::new(), "Not built in, and no file"),
    };
    // A game that leaves every style package out knows no look at all
    let known = if names.is_empty() {
        "no look is known here".to_string()
    } else {
        format!(
            "known: {} (`flint render --look help` describes them)",
            names.join(", ")
        )
    };
    let mut message = format!("unknown look '{name_or_path}'{whose}; {known}. {files}. Tried:");
    for path in &answer.tried {
        message.push_str("\n  ");
        message.push_str(&shown(path));
    }
    Err(message)
}

/// How a look file's name ends.
const LOOK_SUFFIX: &str = ".look.toml";

fn file_stem(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.strip_suffix(".look.toml")
        .or_else(|| name.strip_suffix(".toml"))
        .unwrap_or(&name)
        .to_string()
}

/// Every look reachable from `scene_path`: the files in its folders, then
/// the built-ins they don't shadow, sorted by name; and a message for each
/// file that doesn't parse (and is skipped).
pub fn list_checked(scene_path: impl AsRef<Path>) -> (Vec<Look>, Vec<String>) {
    list_checked_in(&AssetScope::for_scene(scene_path.as_ref()))
}

/// [`list_checked`] from `scope`: every look file the project's search
/// sees ([`Project::list`](flint_core::project::Project::list): a nearer
/// file hides a farther one of its name), then the built-ins no file
/// shadows.
pub fn list_checked_in(scope: &AssetScope) -> (Vec<Look>, Vec<String>) {
    // Every look read and parsed: a load report's own row (#1576), which
    // a scene's entry pays twice (list_looks() and F4's picker)
    let _span = flint_core::load_report::span(flint_core::load_report::Stage::Looks, String::new);
    let mut looks: Vec<Look> = Vec::new();
    let mut skipped = Vec::new();
    for listed in scope.list(AssetKind::Looks) {
        let path = listed.path;
        match vfs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| Look::parse(&listed.name, &t, &shown(&path)))
        {
            Ok(look) => looks.push(look),
            Err(e) => skipped.push(format!("skipping {}: {e}", shown(&path))),
        }
    }
    for (name, text) in builtins_in(scope) {
        if !looks.iter().any(|l| l.name == name) {
            if let Ok(look) = Look::parse(name, text, "built-in") {
                looks.push(look);
            }
        }
    }
    looks.sort_by(|a, b| a.name.cmp(&b.name));
    (looks, skipped)
}

/// [`list_checked`], logging the skipped files.
pub fn list(scene_path: impl AsRef<Path>) -> Vec<Look> {
    list_in(&AssetScope::for_scene(scene_path.as_ref()))
}

/// [`list_checked_in`], logging the skipped files.
pub fn list_in(scope: &AssetScope) -> Vec<Look> {
    let (looks, skipped) = list_checked_in(scope);
    for message in skipped {
        tracing::warn!("{message}");
    }
    looks
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_core::vfs::MemorySource;
    use std::sync::Arc;

    #[test]
    #[allow(clippy::disallowed_methods)] // a test reads its own files off the disk
    fn the_engine_ships_no_look_of_its_own() {
        // Every look is its family's package's (#1982, #1917): a look file
        // in the engine's styles/ would be one no package brings, which a
        // game repo (or the web) can't find.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../styles");
        let on_disk: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(".look.toml"))
            .map(|p| file_stem(&p))
            .collect();
        assert_eq!(on_disk, Vec::<String>::new(), "a look goes in its package");
    }

    /// #1159: a look already read is laid from what was read, and the
    /// search isn't asked: here there is no file to find.
    #[test]
    fn a_look_already_read_is_not_searched_for_again() {
        package_looks();
        let mut files = MemorySource::new();
        files.insert("game/flint.toml", "");
        flint_core::vfs::scoped(Arc::new(files), || {
            let scope = AssetScope::for_scene(Path::new("game/scenes/a.scene.toml"));
            let def =
                PostProcessDef::from_authored(toml::from_str("exposure = 2.5").unwrap()).unwrap();
            assert!(resolve_in(&def, Some("dusk"), &scope).is_err(), "no file");
            let dusk = Look::parse(
                "dusk",
                "[post_process]\nexposure = 0.5\nbloom_intensity = 0.4",
                "read at the scene's entry",
            )
            .unwrap();
            let read = std::collections::HashMap::from([("dusk".to_string(), dusk)]);
            let laid = resolve_read(&def, Some("dusk"), &scope, &read).unwrap();
            assert_eq!(laid.exposure, 2.5, "the scene's own key over the look");
            assert_eq!(laid.bloom_intensity, 0.4, "the look's");
            assert_eq!(laid.look.as_deref(), Some("dusk"));
            // A name it doesn't hold is found as resolve_in finds it
            let built_in = resolve_read(&def, Some("swatch_wash"), &scope, &read).unwrap();
            let searched = resolve_in(&def, Some("swatch_wash"), &scope).unwrap();
            assert_eq!(format!("{built_in:?}"), format!("{searched:?}"));
        });
    }

    #[test]
    fn a_look_changes_only_what_it_names() {
        let scene: PostProcessDef =
            toml::from_str("exposure = 2.5\nbloom_intensity = 0.3").unwrap();
        let look = Look::parse(
            "t",
            "[post_process]\nbloom_intensity = 0.1\n[post_process.styles.invert]\nenabled = true",
            "test",
        )
        .unwrap();
        let merged = look.apply(Some(&scene)).unwrap();
        assert_eq!(merged.exposure, 2.5, "the scene's exposure survives");
        assert_eq!(merged.bloom_intensity, 0.1, "the look's bloom wins");
        assert!(merged.styles.contains_key("invert"));
    }

    #[test]
    fn style_tables_merge_key_by_key() {
        let scene: PostProcessDef =
            toml::from_str("[styles.ascii]\nenabled = true\ncell = 12\nramp = \"blocks\"").unwrap();
        let over: toml::Table = toml::from_str("[styles.ascii]\ncolor = \"mono\"").unwrap();
        let merged = overlay(Some(&scene), &over).unwrap();
        let ascii = &merged.styles["ascii"];
        assert_eq!(ascii["cell"].as_integer(), Some(12));
        assert_eq!(ascii["color"].as_str(), Some("mono"));
    }

    #[test]
    fn a_misspelt_field_is_refused_with_a_hint() {
        let err = Look::parse("t", "[post_process]\nbloom_intensty = 0.1", "test").unwrap_err();
        assert!(err.contains("bloom_intensity"), "{err}");
    }

    /// A look carries no registry (#742): a style it names that isn't
    /// built in may be a user or game style of the scene it is laid on, so
    /// the look reads, and the scene's registry says what it doesn't hold.
    /// A built-in style's table is still checked when the look is read.
    #[test]
    fn a_style_the_engine_lacks_is_the_scenes_to_judge() {
        let look = Look::parse(
            "t",
            "[post_process.styles.watercolour]\nenabled = true",
            "test",
        )
        .unwrap();
        let def = look.apply(None).unwrap();
        let styles = crate::style_swatch::registry();
        let tables = def.style_tables();
        let (_, warnings) = crate::stylize::StyleSettings::from_tables(&tables, &styles);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("unknown style 'watercolour'")),
            "{warnings:?}"
        );
        // A built-in's (the frame's own `mask_view`, the one left with
        // params since #1982) is checked at parse
        let err =
            Look::parse("t", "[post_process.styles.mask_view]\noutline = 40", "test").unwrap_err();
        assert!(err.contains("outline=40"), "{err}");
    }

    /// #1272: what a registry says of a look's tables for styles that
    /// aren't built in. One that holds no such style names it, with the
    /// nearest it does hold; the built-ins' tables were judged at parse.
    #[test]
    fn a_looks_user_style_tables_are_judged_against_the_registries_given() {
        let look = Look::parse(
            "t",
            "[post_process.styles.style_swach]\nenabled = true\n\
             [post_process.styles.style_swatch]\nenabled = true",
            "test",
        )
        .unwrap();
        let styles = crate::style_swatch::registry();
        let warnings = look.style_warnings(&[&styles]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("unknown style 'style_swach'")
                && warnings[0].contains("did you mean `style_swatch`?"),
            "{warnings:?}"
        );
        // No registry at all: both named (the swatch is no built-in)
        assert_eq!(look.style_warnings(&[]).len(), 2);
        // A look naming built-ins alone has nothing to say
        let plain = Look::parse(
            "p",
            "[post_process.styles.glyph_swatch]\nenabled = true",
            "test",
        )
        .unwrap();
        assert!(plain.style_warnings(&[&styles]).is_empty());
    }

    #[test]
    fn a_look_cannot_name_a_look() {
        let err = Look::parse("t", "[post_process]\nlook = \"matrix\"", "test").unwrap_err();
        assert!(err.contains("another look"), "{err}");
    }

    /// Two looks a style package would ship, over the kernel's test style
    /// (`style_swatch`), for the tests that need a compiled-in look that
    /// isn't ASCII's: pencil's `graphite` and `charcoal` stood here until
    /// #1980 made them the pencil package's. Registered as a package's
    /// look is (`add_package_look`), so they are built-ins to the search.
    const SWATCH_WASH: &str = "[post_process]\nexposure = 0.9\n\
        [post_process.styles.style_swatch]\namount = 0.3\ntrail = 0.2\nmode = \"add\"\n";
    const SWATCH_GLAZE: &str =
        "[post_process]\nbloom_intensity = 0.2\n[post_process.styles.style_swatch]\namount = 0.7\n";

    fn package_looks() {
        add_package_look("style_swatch", "swatch_wash", SWATCH_WASH);
        add_package_look("style_swatch", "swatch_glaze", SWATCH_GLAZE);
    }

    /// #2017: a look whose package the project leaves out, or this build
    /// lacks, isn't found by name, and asking for it says whose it is
    /// rather than reading as a typo or a missing file. What a project
    /// leaves out is its own: another project in the process (and one
    /// with no `[packages]`) still finds the look.
    #[test]
    fn a_left_out_packages_look_names_its_package() {
        // The kernel's swatch looks are what "known" lists: registered
        // here, so the words hold run alone as in any order (#2028)
        package_looks();
        add_package_look("swatch-sketch", "swatch_smudge", SWATCH_GLAZE);
        let mut files = MemorySource::new();
        files.insert("plain/flint.toml", "");
        files.insert("sketchy/flint.toml", "[packages]\nswatch-sketch = false\n");
        flint_core::vfs::scoped(Arc::new(files), || {
            let plain = AssetScope::for_scene(Path::new("plain/scenes/a.scene.toml"));
            let sketchy = AssetScope::for_scene(Path::new("sketchy/scenes/a.scene.toml"));
            assert!(sketchy.project.packages.is_some(), "the list reads");
            assert!(
                find_in("swatch_smudge", &sketchy).is_ok(),
                "until a host says"
            );

            leave_out_package_looks(&sketchy.project, |p| p == "swatch-sketch");
            let e = find_in("swatch_smudge", &sketchy).unwrap_err();
            assert!(
                e.starts_with(
                    "unknown look 'swatch_smudge' (the `swatch-sketch` package's look, and \
                     [packages] in flint.toml leaves it out); known: "
                ),
                "{e}"
            );
            assert!(e.contains("No file of that name either. Tried:"), "{e}");
            assert!(!e.contains("Not built in"), "{e}");
            assert!(
                !list_in(&sketchy).iter().any(|l| l.name == "swatch_smudge"),
                "a left-out look isn't listed (F4, `--look help`, scripts' list)"
            );
            assert!(
                find_in("swatch_smudge", &plain).is_ok(),
                "another project's"
            );
            assert!(list_in(&plain).iter().any(|l| l.name == "swatch_smudge"));
            // A project with no list is never asked about
            leave_out_package_looks(&plain.project, |_| true);
            assert!(find_in("swatch_smudge", &plain).is_ok(), "no [packages]");

            leave_out_package_looks(&sketchy.project, |_| false);
            assert!(
                find_in("swatch_smudge", &sketchy).is_ok(),
                "back when let in"
            );

            // A package the build compiled out: only its manifest knows the look
            note_missing_look(
                "swatch_charcoal",
                "swatch-sketch",
                "this build has none of it (`flint build` makes one that does)",
            );
            let e = find_in("swatch_charcoal", &plain).unwrap_err();
            assert!(
                e.contains(
                    "(the `swatch-sketch` package's look, and this build has none of it \
                     (`flint build` makes one that does)); known: "
                ),
                "{e}"
            );
            // Built without it and left out by the list too: the list is
            // what the game can change, so it is what is said
            leave_out_package_looks(&sketchy.project, |p| p == "swatch-sketch");
            let e = find_in("swatch_charcoal", &sketchy).unwrap_err();
            assert!(
                e.contains("look, and [packages] in flint.toml leaves it out)"),
                "{e}"
            );
            leave_out_package_looks(&sketchy.project, |_| false);
            // A look the build has is never noted missing
            note_missing_look("swatch_smudge", "swatch-sketch", "gone");
            assert_eq!(missing_look("swatch_smudge", &plain), None);

            // A plain misspelling keeps the old words
            let e = find_in("swatch_smuge", &plain).unwrap_err();
            assert!(e.contains("Not built in, and no file. Tried:"), "{e}");

            // A project that leaves every style package out knows no look,
            // and says so rather than listing nothing
            leave_out_package_looks(&sketchy.project, |_| true);
            let e = find_in("swatch_smudge", &sketchy).unwrap_err();
            assert!(
                e.contains("leaves it out); no look is known here. No file"),
                "{e}"
            );
            leave_out_package_looks(&sketchy.project, |_| false);
        });
    }

    fn authored(text: &str) -> PostProcessDef {
        PostProcessDef::from_authored(toml::from_str(text).unwrap()).unwrap()
    }

    /// Done when #356: a scene naming a look draws what `--look` draws
    /// when the scene says nothing else.
    #[test]
    fn a_scene_look_alone_is_the_cli_look() {
        package_looks();
        let scene = authored("look = \"swatch_wash\"");
        let resolved = resolve(&scene, scene.look.as_deref(), "levels/a.scene.toml").unwrap();
        let cli = find("swatch_wash", "levels/a.scene.toml")
            .unwrap()
            .apply(Some(&authored("")))
            .unwrap();
        assert_eq!(
            toml::Table::try_from(&resolved).unwrap().remove("styles"),
            toml::Table::try_from(&cli).unwrap().remove("styles")
        );
        assert_eq!(resolved.exposure, cli.exposure);
        assert_eq!(resolved.look.as_deref(), Some("swatch_wash"));
    }

    #[test]
    fn a_scene_look_goes_under_the_scenes_keys() {
        package_looks();
        // The wash sets the swatch's table; the scene keeps its own amount
        // and its own exposure
        let scene =
            authored("look = \"swatch_wash\"\nexposure = 1.7\n[styles.style_swatch]\namount = 0.9");
        let out = resolve(&scene, scene.look.as_deref(), "x.scene.toml").unwrap();
        assert_eq!(out.exposure, 1.7);
        let swatch = &out.styles["style_swatch"];
        assert_eq!(
            flint_core::toml_util::toml_f64(&swatch["amount"]),
            Some(0.9),
            "the scene's key wins"
        );
        let look = find("swatch_wash", "x.scene.toml").unwrap();
        let look_swatch = look.post_process["styles"]["style_swatch"]
            .as_table()
            .unwrap();
        assert!(look_swatch.len() > 1, "the look sets more than the scene");
        for key in look_swatch.keys().filter(|k| *k != "amount") {
            assert_eq!(
                swatch.get(key),
                look_swatch.get(key),
                "the look's {key} stays"
            );
        }
    }

    #[test]
    fn resolving_again_starts_from_the_scene() {
        package_looks();
        // (the glaze: ASCII's `matrix` stood here until #1982)
        let scene = authored("look = \"swatch_glaze\"\nexposure = 1.2");
        let matrix = resolve(&scene, Some("swatch_glaze"), "x.scene.toml").unwrap();
        // (a package's look: pencil's graphite stood here until #1980)
        let ink = resolve(&matrix, Some("swatch_wash"), "x.scene.toml").unwrap();
        let ink_direct = resolve(&scene, Some("swatch_wash"), "x.scene.toml").unwrap();
        assert_eq!(
            toml::Table::try_from(&ink).unwrap(),
            toml::Table::try_from(&ink_direct).unwrap(),
            "the glaze leaves nothing behind"
        );
        let none = resolve(&ink, None, "x.scene.toml").unwrap();
        assert!(none.styles.is_empty(), "no look: the scene's keys alone");
        assert_eq!(none.exposure, 1.2);
        assert_eq!(none.look, None);
    }

    /// Done when #896: Float's scenes carried `enabled = true` and
    /// `vignette = 0.18`, neither a field. The loader warns and ignores
    /// them; laying the scene's keys back over a look (what `set_look` and
    /// F4's Look picker do in play) left them out too, rather than failing
    /// every look on the first.
    #[test]
    fn a_scenes_unknown_key_doesnt_stop_a_look() {
        package_looks();
        let scene = authored("enabled = true\nvignette = 0.18\nexposure = 1.3");
        for look in [Some("swatch_wash"), Some("swatch_glaze"), None] {
            let out =
                resolve(&scene, look, "x.scene.toml").unwrap_or_else(|e| panic!("{look:?}: {e}"));
            assert_eq!(out.exposure, 1.3, "{look:?}: the scene's own key stays");
            assert_eq!(out.look.as_deref(), look);
            assert_eq!(
                out.authored, scene.authored,
                "the authored record is kept whole, so the next look starts from the scene"
            );
        }
        let graphite = resolve(&scene, Some("swatch_wash"), "x.scene.toml").unwrap();
        assert!(
            graphite.styles.contains_key("style_swatch"),
            "the look is drawn"
        );
        // The scene's look, as the player and `flint render` read it
        let named = authored("look = \"swatch_wash\"\nenabled = true");
        assert_eq!(
            resolve_scene(&named, "x.scene.toml").look.as_deref(),
            Some("swatch_wash")
        );
    }

    /// A scene's value past its tuned range only warns at load (#741), so
    /// it doesn't stop a look either; it is drawn as the scene asked.
    #[test]
    fn a_scenes_out_of_range_value_doesnt_stop_a_look() {
        package_looks();
        let scene = authored("bloom_intensity = 3.0");
        let out = resolve(&scene, Some("swatch_wash"), "x.scene.toml").unwrap();
        assert_eq!(out.bloom_intensity, 3.0);
    }

    /// The other half of #896: a look file's own mistake is still refused,
    /// naming the look, whether a scene's keys go over it or not.
    #[test]
    fn a_look_files_misspelt_key_is_still_refused_naming_the_look() {
        let source: MemorySource = [
            (
                "game/styles/dusk.look.toml",
                b"[post_process]\nexposure = 0.6\nbloom_intensty = 0.2\n".to_vec(),
            ),
            ("game/a.scene.toml", b"[scene]\nname = \"a\"\n".to_vec()),
        ]
        .into_iter()
        .collect();
        vfs::scoped(Arc::new(source), || {
            let path = "game/a.scene.toml";
            for scene in [authored("enabled = true\nexposure = 1.3"), authored("")] {
                let err = resolve(&scene, Some("dusk"), path).unwrap_err();
                assert!(err.contains("look 'dusk'"), "names the look: {err}");
                assert!(err.contains("'bloom_intensty'"), "names the key: {err}");
                assert!(err.contains("did you mean 'bloom_intensity'"), "{err}");
            }
        });
        let ranged = Look::parse("t", "[post_process]\nbloom_intensity = 3.0", "test").unwrap_err();
        assert!(ranged.contains("look 't'"), "{ranged}");
    }

    #[test]
    fn an_unknown_scene_look_draws_without_it() {
        let scene = authored("look = \"nope\"\nexposure = 1.4");
        let out = resolve_scene(&scene, "x.scene.toml");
        assert_eq!(out.exposure, 1.4);
        assert_eq!(out.look, None);
        assert!(resolve(&scene, Some("nope"), "x.scene.toml")
            .unwrap_err()
            .contains("unknown look 'nope'"));
    }

    /// Looks are found through the vfs (the web's bundle), nearest
    /// folder first, and a file shadows a built-in of its name.
    #[test]
    #[allow(clippy::disallowed_methods)] // a test asserts on the TOML exactly as written
    fn looks_are_found_through_the_vfs() {
        package_looks();
        let source: MemorySource = [
            (
                "game/styles/dusk.look.toml",
                b"[look]\ndescription = \"d\"\n[post_process]\nexposure = 0.6\n".to_vec(),
            ),
            (
                "game/levels/styles/matrix.look.toml",
                b"[post_process]\nexposure = 3.0\n".to_vec(),
            ),
            (
                "game/levels/a.scene.toml",
                b"[scene]\nname = \"a\"\n".to_vec(),
            ),
        ]
        .into_iter()
        .collect();
        vfs::scoped(Arc::new(source), || {
            let scene = "game/levels/a.scene.toml";
            assert_eq!(
                find("dusk", scene).unwrap().post_process["exposure"].as_float(),
                Some(0.6)
            );
            let matrix = find("matrix", scene).unwrap();
            assert!(
                !matrix.is_builtin(),
                "the scene's file shadows the built-in"
            );
            let names: Vec<String> = list(scene).into_iter().map(|l| l.name).collect();
            assert!(names.contains(&"dusk".to_string()));
            assert!(names.contains(&"swatch_wash".to_string()), "built-ins too");
            assert_eq!(names.iter().filter(|n| *n == "matrix").count(), 1);
        });
    }

    /// ADR 0114: a scene two folders down finds the project's look and the
    /// mounted engine's; the nearest of a name wins, a file before a
    /// built-in; and a miss lists the paths tried.
    #[test]
    #[allow(clippy::disallowed_methods)] // a test asserts on the TOML exactly as written
    fn a_nested_scene_finds_the_projects_looks_by_the_one_rule() {
        package_looks();
        let look = |exposure: f32| format!("[post_process]\nexposure = {exposure}\n").into_bytes();
        let source: MemorySource = [
            ("game/flint.toml", Vec::new()),
            ("game/styles/dusk.look.toml", look(0.6)),
            ("game/styles/matrix.look.toml", look(3.0)),
            ("game/levels/act1/styles/dusk.look.toml", look(0.25)),
            ("game/levels/act1/cave/a.scene.toml", Vec::new()),
            ("game/levels/b.scene.toml", Vec::new()),
            ("game/engine/styles/stock.look.toml", look(1.5)),
            ("game/out/tuned.look.toml", look(2.25)),
            ("game/out/plain.toml", look(2.5)),
        ]
        .into_iter()
        .collect();
        vfs::scoped(Arc::new(source), || {
            let deep = "game/levels/act1/cave/a.scene.toml";
            let exposure = |name: &str, scene: &str| {
                find(name, scene).unwrap().post_process["exposure"].as_float()
            };
            // The nearest dusk from the cave; the project's from levels/
            assert_eq!(exposure("dusk", deep), Some(0.25));
            assert_eq!(exposure("dusk", "game/levels/b.scene.toml"), Some(0.6));
            // The project's file, three folders up, before the built-in
            let matrix = find("matrix", deep).unwrap();
            assert_eq!(matrix.source, "game/styles/matrix.look.toml");
            // The mounted engine's, last of the files
            assert_eq!(exposure("stock", deep), Some(1.5));
            // No file: the built-in
            assert!(find("swatch_wash", deep).unwrap().is_builtin());
            // A path, from each directory of the walk
            assert_eq!(exposure("out/tuned.look.toml", deep), Some(2.25));
            assert_eq!(exposure("out/plain.toml", deep), Some(2.5));
            assert_eq!(find("out/tuned.look.toml", deep).unwrap().name, "tuned");

            let names: Vec<String> = list(deep).into_iter().map(|l| l.name).collect();
            for name in ["dusk", "matrix", "stock", "swatch_wash"] {
                assert_eq!(names.iter().filter(|n| *n == name).count(), 1, "{name}");
            }

            let err = find("nope", deep).unwrap_err();
            assert!(err.starts_with("unknown look 'nope'; known: "), "{err}");
            let tried: Vec<&str> = err.lines().skip(1).map(str::trim).collect();
            assert_eq!(
                tried,
                [
                    "game/levels/act1/cave/styles/nope.look.toml",
                    "game/levels/act1/cave/nope.look.toml",
                    "game/levels/act1/styles/nope.look.toml",
                    "game/levels/act1/nope.look.toml",
                    "game/levels/styles/nope.look.toml",
                    "game/levels/nope.look.toml",
                    "game/styles/nope.look.toml",
                    "game/nope.look.toml",
                    "game/engine/styles/nope.look.toml",
                    "game/engine/nope.look.toml",
                ]
            );
        });
    }

    /// The working directory's `styles/` is no longer searched (ADR 0114):
    /// a look there, outside the scene's project, is not found.
    #[test]
    fn the_working_directorys_styles_are_not_searched() {
        let source: MemorySource = [
            ("game/flint.toml", Vec::new()),
            ("game/levels/a.scene.toml", Vec::new()),
            (
                "styles/dusk.look.toml",
                b"[post_process]\nexposure = 0.6\n".to_vec(),
            ),
        ]
        .into_iter()
        .collect();
        vfs::scoped(Arc::new(source), || {
            let scope = AssetScope::for_scene(Path::new("game/levels/a.scene.toml"));
            let err = find_in("dusk", &scope).unwrap_err();
            assert!(!err.contains("\n  styles/dusk.look.toml"), "{err}");
            // The one-release warning names the file the old search read
            let change = scope
                .explain(AssetKind::Looks, "dusk")
                .order_change
                .expect("the old search found it");
            assert_eq!(change.old, Path::new("styles/dusk.look.toml"));
            assert_eq!(change.new, None);
        });
    }
}
