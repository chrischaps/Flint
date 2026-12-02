//! What a game's dependency tree brings back (#1600).
//!
//! `game_of` reads the game crate's own dependency on a launcher. Cargo
//! turns a crate's features on for everything one build links, so a crate
//! further down (a `game-ui` library of the game's taking flint-player with
//! its defaults) builds every package back in whatever the game's own line
//! says. So once a game is planned, its tree is resolved as its run would
//! build it, `cargo tree -p <game> -e normal,features --no-default-features
//! --features <the run's>`, and each node is kept with who turns it on. A
//! launcher feature of a left-out package or option, or a crate of a
//! left-out package, is refused naming the crate whose line brings it and
//! the path from the game. Only a plan that leaves something out asks, and
//! the answer costs about half a second (cargo resolves the whole tree).

use super::{project, Features, Game};
#[cfg(test)]
use super::{CLI, PLAYER};
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the plan leaves out, by the names the tree spells.
pub(super) struct LeftOut<'a> {
    /// Each launcher's crate name with its Cargo.toml and the plan's
    /// features for it.
    pub launchers: [(&'static str, &'a toml::Table, &'a Features); 2],
    /// Every package's launcher feature, with its package.
    pub feature_package: BTreeMap<String, String>,
    /// Each crate of a left-out package, with its package.
    pub crates: BTreeMap<String, String>,
    /// The engine workspace: a crate there is the engine's. Only a crate
    /// outside it is named for depending on a left-out crate, since the
    /// tree draws an engine crate's optional dependency the same however
    /// it was turned on (flint-grass's `flint-wooze`, by its `living`), and
    /// the launchers' features that turn those on are checked themselves.
    pub engine: &'a Path,
}

impl LeftOut<'_> {
    /// Whether the plan leaves anything out the tree could bring back.
    pub fn any(&self) -> bool {
        !self.crates.is_empty()
            || self
                .launchers
                .iter()
                .any(|(_, toml, f)| !f.without.is_empty() || !self.off_features(toml, f).is_empty())
    }

    /// A launcher's features of packages the plan leaves out.
    fn off_features(&self, toml: &toml::Table, plan: &Features) -> BTreeSet<String> {
        self.feature_package
            .keys()
            .filter(|f| super::has_feature(toml, f) && !plan.packages.contains(*f))
            .cloned()
            .collect()
    }

    fn is_launcher(&self, krate: &str) -> bool {
        self.launchers.iter().any(|(k, _, _)| *k == krate)
    }

    /// Whether `krate` is a launcher or one of the engine's crates.
    fn is_engine(&self, krate: &str, tree: &Tree) -> bool {
        let spelled = |p: &Path| {
            let s = p.to_string_lossy().replace('\\', "/");
            let s = s.trim_end_matches('/').to_string();
            if cfg!(windows) {
                s.to_lowercase()
            } else {
                s
            }
        };
        let engine = format!("{}/", spelled(self.engine));
        self.is_launcher(krate)
            || tree
                .manifest(krate)
                .is_some_and(|m| spelled(&m).starts_with(&engine))
    }
}

/// Refuse `game` when its resolved tree brings back what `left` leaves out.
pub(super) fn check(root: &Path, game: &Game, left: &LeftOut, target: Option<&str>) -> Result<()> {
    let tree = Tree::parse(&resolve(root, game, target)?);
    let found = brought_back(&tree, left);
    if found.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = found.iter().map(|b| b.message(game, &tree)).collect();
    bail!("{}", lines.join("\n"))
}

/// `cargo tree` of the game's run, one node a line with its depth.
fn resolve(root: &Path, game: &Game, target: Option<&str>) -> Result<String> {
    let mut args: Vec<String> = ["tree", "-p", &game.package, "-e", "normal,features"]
        .map(String::from)
        .to_vec();
    args.extend(
        [
            "--prefix",
            "depth",
            "--format",
            "{p}",
            "--no-default-features",
        ]
        .map(String::from),
    );
    if !game.features.is_empty() {
        args.push("--features".into());
        args.push(game.features.join(","));
    }
    if let Some(t) = target {
        args.push("--target".into());
        args.push(t.into());
    }
    let run = |frozen: bool| {
        let mut cargo = Command::new(super::cargo());
        if frozen {
            cargo.arg("--frozen");
        }
        cargo
            .args(&args)
            .current_dir(root)
            .output()
            .with_context(|| format!("running cargo tree in {}", project::shown(root)))
    };
    // From the lock as it is, with no network, first: a plain resolve of a
    // game whose lock cargo wrote itself took 1.3 s here against 0.4 s
    // frozen, the same tree. Only a lock that is missing or stale is
    // resolved again, and written, as the build would write it
    let mut out = run(true)?;
    if !out.status.success() {
        out = run(false)?;
    }
    if !out.status.success() {
        bail!(
            "{}: its dependency tree doesn't resolve, so `flint build` can't tell whether a \
             crate in it brings a left-out package back (cargo tree says: {})",
            project::shown(&game.manifest),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A resolved tree: each node (`name vX (path)`, or `name feature "f"`)
/// with the nodes that turn it on, in the order cargo printed them.
#[derive(Debug, Default)]
struct Tree {
    parents: BTreeMap<String, Vec<String>>,
    order: Vec<String>,
}

impl Tree {
    /// `cargo tree --prefix depth --format {p}`'s lines. A node shown again
    /// (`(*)`) adds the edge; its own were listed where it was first.
    fn parse(text: &str) -> Tree {
        let mut tree = Tree::default();
        let mut stack: Vec<String> = Vec::new();
        for line in text.lines() {
            let digits = line.bytes().take_while(u8::is_ascii_digit).count();
            let Ok(depth) = line[..digits].parse::<usize>() else {
                continue;
            };
            let key = node_key(&line[digits..]);
            stack.truncate(depth);
            let parents = tree.parents.entry(key.clone()).or_insert_with(|| {
                tree.order.push(key.clone());
                Vec::new()
            });
            if let Some(p) = stack.last() {
                if !parents.contains(p) {
                    parents.push(p.clone());
                }
            }
            stack.push(key);
        }
        tree
    }

    /// The shortest path from a root (a node nothing turns on: the game)
    /// to `node`, root first.
    fn path_to(&self, node: &str) -> Vec<String> {
        let mut next: BTreeMap<&str, &str> = BTreeMap::new();
        let mut queue = VecDeque::from([node]);
        let mut seen = BTreeSet::from([node]);
        let mut root = node;
        while let Some(n) = queue.pop_front() {
            let parents = self.parents.get(n).map(Vec::as_slice).unwrap_or_default();
            if parents.is_empty() {
                root = n;
                break;
            }
            for p in parents {
                if seen.insert(p) {
                    next.insert(p, n);
                    queue.push_back(p);
                }
            }
        }
        let mut path = vec![root.to_string()];
        let mut at = root;
        while let Some(n) = next.get(at) {
            path.push(n.to_string());
            at = n;
        }
        path
    }

    /// The manifest of the crate a node is of, from its package node's
    /// `(path)`.
    fn manifest(&self, krate: &str) -> Option<PathBuf> {
        self.order.iter().find_map(|k| {
            let Node::Package(name) = Node::of(k) else {
                return None;
            };
            let dir = k.rsplit_once(" (")?.1.strip_suffix(')')?;
            (name == krate && (dir.contains('/') || dir.contains('\\')))
                .then(|| PathBuf::from(dir).join("Cargo.toml"))
        })
    }
}

/// A line's node, without cargo's `(*)` and `(command-line)` marks.
fn node_key(text: &str) -> String {
    let mut s = text.trim_end();
    loop {
        if let Some(t) = s.strip_suffix(" (*)") {
            s = t;
        } else if let Some(t) = s.strip_suffix(" (command-line)") {
            s = t;
        } else {
            return s.to_string();
        }
    }
}

/// A node by what it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Node<'a> {
    Package(&'a str),
    Feature(&'a str, &'a str),
}

impl<'a> Node<'a> {
    fn of(key: &'a str) -> Node<'a> {
        if let Some((krate, f)) = key.split_once(" feature \"") {
            return Node::Feature(krate, f.trim_end_matches('"'));
        }
        Node::Package(key.split(' ').next().unwrap_or(key))
    }

    fn krate(self) -> &'a str {
        match self {
            Node::Package(k) | Node::Feature(k, _) => k,
        }
    }

    fn shown(self) -> String {
        match self {
            Node::Package(k) => k.to_string(),
            Node::Feature(k, f) => format!("{k}/{f}"),
        }
    }
}

/// One crate's line that brings things back: the edge from its node into
/// the launchers (or into a left-out crate), and what comes back through it.
#[derive(Debug)]
struct BroughtBack {
    /// The node of the crate whose line it is, and the node it turns on.
    from: String,
    to: String,
    /// The path from the game to the first thing it brings back.
    path: Vec<String>,
    packages: BTreeSet<String>,
    options: BTreeSet<String>,
}

/// Each line in the tree that brings back what `left` leaves out, the
/// crate's line first found first.
fn brought_back(tree: &Tree, left: &LeftOut) -> Vec<BroughtBack> {
    let mut found: Vec<BroughtBack> = Vec::new();
    let mut add =
        |path: Vec<String>, from: usize, package: Option<String>, option: Option<String>| {
            let (a, b) = (path[from].clone(), path[from + 1].clone());
            let i = match found.iter().position(|f| f.from == a && f.to == b) {
                Some(i) => i,
                None => {
                    found.push(BroughtBack {
                        from: a,
                        to: b,
                        path: path.clone(),
                        packages: BTreeSet::new(),
                        options: BTreeSet::new(),
                    });
                    found.len() - 1
                }
            };
            found[i].packages.extend(package);
            found[i].options.extend(option);
        };
    for key in &tree.order {
        let node = Node::of(key);
        // A launcher's feature: a left-out package's, or a left-out option
        if let Node::Feature(krate, f) = node {
            if let Some((_, toml, plan)) = left.launchers.iter().find(|(k, _, _)| *k == krate) {
                let package = left
                    .off_features(toml, plan)
                    .contains(f)
                    .then(|| left.feature_package[f].clone());
                let option = plan.without.iter().any(|o| o == f).then(|| f.to_string());
                if package.is_none() && option.is_none() {
                    continue;
                }
                let path = tree.path_to(key);
                // The last step from outside the launchers into them
                let Some(cross) = path.windows(2).rposition(|w| {
                    !left.is_launcher(Node::of(&w[0]).krate())
                        && left.is_launcher(Node::of(&w[1]).krate())
                }) else {
                    continue;
                };
                add(path, cross, package, option);
                continue;
            }
        }
        // A left-out package's crate that a crate outside the engine
        // depends on (or turns a feature of on)
        let Some(package) = left.crates.get(node.krate()) else {
            continue;
        };
        for p in tree.parents.get(key).into_iter().flatten() {
            let by = Node::of(p).krate();
            if by == node.krate() || left.crates.contains_key(by) || left.is_engine(by, tree) {
                continue;
            }
            let mut path = tree.path_to(p);
            path.push(key.clone());
            let from = path.len() - 2;
            add(path, from, Some(package.clone()), None);
        }
    }
    found
}

impl BroughtBack {
    fn message(&self, game: &Game, tree: &Tree) -> String {
        let (from, to) = (Node::of(&self.from), Node::of(&self.to));
        let krate = from.krate();
        let file = tree
            .manifest(krate)
            .map(|m| project::shown(&m))
            .unwrap_or_else(|| format!("the crate `{krate}`"));
        let dep = to.krate();
        let (cause, fix) = match (from, to) {
            (Node::Package(_), Node::Feature(_, "default")) => (
                format!("its `{dep}` dependency takes the crate's default features"),
                "Add `default-features = false` to that dependency (on the \
                 `[workspace.dependencies]` entry when it says `workspace = true`)"
                    .to_string(),
            ),
            (Node::Package(_), Node::Feature(_, f)) => (
                format!("its `{dep}` dependency pins `features = [\"{f}\"]`"),
                format!("Take `{f}` out of that list"),
            ),
            (Node::Package(_), Node::Package(_)) => (
                format!("it depends on `{dep}`"),
                "Take that dependency out".to_string(),
            ),
            (Node::Feature(_, g), _) => (
                format!("its feature `{g}` turns on `{}`", to.shown()),
                format!("Take `{}` out of `{g}`, or keep `{g}` off", to.shown()),
            ),
        };
        let mut back = Vec::new();
        if !self.packages.is_empty() {
            let what = if self.packages.len() == 1 {
                "a package"
            } else {
                "packages"
            };
            back.push(format!(
                "{} ({what} flint.toml leaves out)",
                shown_list(&self.packages)
            ));
        }
        if !self.options.is_empty() {
            let what = if self.options.len() == 1 {
                "a build option"
            } else {
                "build options"
            };
            back.push(format!(
                "{} ({what} this build leaves out)",
                shown_list(&self.options)
            ));
        }
        let list = if self.packages.is_empty() {
            String::new()
        } else {
            format!(", or list {} in flint.toml", shown_list(&self.packages))
        };
        format!(
            "{file}: `{krate}` is in `{game}`'s tree ({path}), and {cause}, which builds {back} \
             back in. Cargo turns a crate's features on for everything one build links, so \
             `{game}`'s own `default-features = false` doesn't keep them out. {fix}{list}: \
             `flint build` turns on what flint.toml lists",
            game = game.package,
            path = shown_path(&self.path),
            back = back.join(" and "),
        )
    }
}

/// Names in backticks: `a`, `a` and `b`, `a`, `b` and `c`.
fn shown_list(names: &BTreeSet<String>) -> String {
    let names: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.join(""),
    }
}

/// A path as `game -> game-ui -> flint-player/default -> ...`, leaving out
/// the step that is only a crate's own default (`game-ui/default` before
/// `game-ui`).
fn shown_path(path: &[String]) -> String {
    let nodes: Vec<Node> = path.iter().map(|k| Node::of(k)).collect();
    let mut words = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        if let (Node::Feature(k, "default"), Some(Node::Package(next))) = (n, nodes.get(i + 1)) {
            if k == next {
                continue;
            }
        }
        words.push(n.shown());
    }
    words.join(" -> ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape `cargo tree -e normal,features --prefix depth` prints for
    /// a game whose `game-ui` takes flint-player's defaults.
    const TREE: &str = "\
0scratch-game v0.1.0 (C:\\g)
1flint-player v0.1.0 (C:\\e\\crates\\flint-player)
2flint-living v0.1.0 (C:\\e\\packages\\living\\crates\\flint-living)
2flint-procgen v0.1.0 (C:\\e\\packages\\procgen\\crates\\flint-procgen)
2flint-grass v0.1.0 (C:\\e\\packages\\grass\\crates\\flint-grass)
3flint-living v0.1.0 (C:\\e\\packages\\living\\crates\\flint-living) (*)
1game-ui feature \"default\"
2game-ui v0.1.0 (C:\\g\\game-ui)
3flint-player feature \"default\"
4flint-player v0.1.0 (C:\\e\\crates\\flint-player) (*)
4flint-player feature \"packages\"
5flint-player v0.1.0 (C:\\e\\crates\\flint-player) (*)
5flint-player feature \"living\"
6flint-player v0.1.0 (C:\\e\\crates\\flint-player) (*)
6flint-player feature \"procgen\" (command-line)
7flint-player v0.1.0 (C:\\e\\crates\\flint-player) (*)
6flint-living feature \"player\"
7flint-living v0.1.0 (C:\\e\\packages\\living\\crates\\flint-living) (*)
4flint-player feature \"sound\"
5flint-player v0.1.0 (C:\\e\\crates\\flint-player) (*)
";

    fn player_toml() -> toml::Table {
        "[features]\ndefault = [\"packages\", \"sound\"]\npackages = [\"living\", \"procgen\"]\n\
         living = [\"procgen\", \"dep:flint-living\"]\nprocgen = []\nsound = []\n"
            .parse()
            .unwrap()
    }

    fn game() -> Game {
        Game {
            package: "scratch-game".into(),
            manifest: PathBuf::from("C:\\g\\Cargo.toml"),
            bins: vec!["scratch-game".into()],
            launchers: vec![(PLAYER, PLAYER.into())],
            features: vec!["flint-player/procgen".into()],
            packages: Vec::new(),
        }
    }

    fn left<'a>(toml: &'a toml::Table, player: &'a Features, none: &'a Features) -> LeftOut<'a> {
        LeftOut {
            launchers: [(PLAYER, toml, player), (CLI, toml, none)],
            feature_package: [("living", "living"), ("procgen", "procgen")]
                .map(|(f, p)| (f.to_string(), p.to_string()))
                .into(),
            crates: [("flint-living".to_string(), "living".to_string())].into(),
            engine: Path::new("C:\\e"),
        }
    }

    #[test]
    fn a_library_taking_the_players_defaults_is_named_with_its_path() {
        let toml = player_toml();
        let player = Features {
            packages: vec!["procgen".into()],
            options: vec![],
            without: vec!["sound".into()],
        };
        let none = Features::default();
        let tree = Tree::parse(TREE);
        let found = brought_back(&tree, &left(&toml, &player, &none));
        assert_eq!(found.len(), 1, "{found:#?}");
        let f = &found[0];
        assert_eq!(f.packages, BTreeSet::from(["living".to_string()]));
        assert_eq!(f.options, BTreeSet::from(["sound".to_string()]));
        let m = f.message(&game(), &tree);
        assert!(
            m.contains("game-ui")
                && m.contains("Cargo.toml: `game-ui` is in `scratch-game`'s tree"),
            "{m}"
        );
        assert!(
            m.contains("(scratch-game -> game-ui -> flint-player/default -> flint-player/packages -> flint-player/living)"),
            "{m}"
        );
        assert!(
            m.contains("its `flint-player` dependency takes the crate's default features"),
            "{m}"
        );
        assert!(
            m.contains("`living` (a package flint.toml leaves out)"),
            "{m}"
        );
        assert!(
            m.contains("`sound` (a build option this build leaves out)"),
            "{m}"
        );
        assert!(m.contains("or list `living` in flint.toml"), "{m}");
    }

    /// The launcher's own edge to a crate of a package it turns on is no
    /// culprit: the feature that did is named instead, once.
    #[test]
    fn a_left_out_crate_under_the_launcher_alone_is_its_feature() {
        let toml = player_toml();
        let player = Features {
            packages: vec!["procgen".into()],
            ..Features::default()
        };
        let none = Features::default();
        let found = brought_back(&Tree::parse(TREE), &left(&toml, &player, &none));
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(found[0].to.contains("feature \"default\""), "{found:#?}");
    }

    #[test]
    fn a_crate_of_the_games_depending_on_a_left_out_crate_is_named() {
        let text = "\
0scratch-game v0.1.0 (C:\\g)
1flint-player v0.1.0 (C:\\e\\crates\\flint-player)
1trees v0.1.0 (C:\\g\\trees)
2flint-living v0.1.0 (C:\\e\\packages\\living\\crates\\flint-living)
";
        let toml = player_toml();
        let player = Features {
            packages: vec!["procgen".into(), "living".into()],
            ..Features::default()
        };
        let none = Features::default();
        let mut l = left(&toml, &player, &none);
        l.feature_package.clear();
        let tree = Tree::parse(text);
        let found = brought_back(&tree, &l);
        assert_eq!(found.len(), 1, "{found:#?}");
        let m = found[0].message(&game(), &tree);
        assert!(m.contains("it depends on `flint-living`"), "{m}");
        assert!(m.contains("(scratch-game -> trees -> flint-living)"), "{m}");
    }

    #[test]
    fn a_tree_with_nothing_left_out_in_it_passes() {
        let text = "\
0scratch-game v0.1.0 (C:\\g)
1flint-player v0.1.0 (C:\\e\\crates\\flint-player)
2flint-procgen v0.1.0 (C:\\e\\packages\\procgen\\crates\\flint-procgen)
1flint-player feature \"procgen\" (command-line)
2flint-player v0.1.0 (C:\\e\\crates\\flint-player) (*)
";
        let toml = player_toml();
        let player = Features {
            packages: vec!["procgen".into()],
            ..Features::default()
        };
        let none = Features::default();
        assert!(brought_back(&Tree::parse(text), &left(&toml, &player, &none)).is_empty());
    }
}
