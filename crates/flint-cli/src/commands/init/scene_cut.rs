//! A template's scene for a flint built without some standard packages
//! (#2227).
//!
//! `flint init` sets `<name> = false` for each standard package its flint
//! lacks (#2189). A scene that still uses one is refused by `flint check`
//! (`unlisted-package`), and listing the package again is refused too
//! (`unbuilt-package`), so the template's scene is written without what
//! those packages provide:
//!
//! - an entity whose archetype is one of theirs, whole, with the comment
//!   over it (the walk's `player` is first-person's);
//! - a component of theirs, on any other entity (`rigidbody` and
//!   `collider` are physics');
//! - a top-level table of theirs (`[physics]`).
//!
//! The cut works on the template's lines, so every comment it doesn't take
//! with an entity stays, and a note under the scene's opening comment says
//! what went. A flint with every standard package cuts nothing.

use flint_core::package::{Kind, Package};

/// One thing the scene was written without, and whose it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Dropped {
    pub package: String,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum What {
    /// An entity, whole, for its archetype.
    Entity { name: String, archetype: String },
    /// One component of an entity that stays.
    Component { entity: String, component: String },
    /// A top-level table.
    Table(String),
}

impl Dropped {
    /// For `--json`.
    pub fn json(&self) -> serde_json::Value {
        match &self.what {
            What::Entity { name, archetype } => serde_json::json!({
                "package": self.package, "entity": name, "archetype": archetype,
            }),
            What::Component { entity, component } => serde_json::json!({
                "package": self.package, "entity": entity, "component": component,
            }),
            What::Table(table) => serde_json::json!({
                "package": self.package, "scene_table": table,
            }),
        }
    }
}

/// A table header's path: `[entities.box.collider]` is
/// `["entities", "box", "collider"]`. `None` for any other line, and for an
/// array of tables (`[[...]]`), which no template scene writes.
fn header(line: &str) -> Option<Vec<String>> {
    let inner = line.trim().strip_prefix('[')?;
    if inner.starts_with('[') {
        return None;
    }
    // A comment after the header
    let inner = inner.split_once(']')?.0;
    Some(
        inner
            .split('.')
            .map(|part| part.trim().trim_matches('"').to_string())
            .collect(),
    )
}

/// Whether a line holds nothing a parser reads: blank, or a comment.
fn is_aside(line: &str) -> bool {
    let line = line.trim();
    line.is_empty() || line.starts_with('#')
}

/// `text`, a scene, without what the packages `off` provide, and what it
/// lost, in the scene's order. With nothing to lose, or a scene that
/// doesn't parse, `text` as it is.
pub(super) fn cut(text: &str, off: &[&Package]) -> (String, Vec<Dropped>) {
    let unchanged = || (text.to_string(), Vec::new());
    if off.is_empty() {
        return unchanged();
    }
    let Ok(doc) = text.parse::<toml::Table>() else {
        return unchanged();
    };
    let owner = |kind: Kind, item: &str| {
        off.iter()
            .find(|p| p.provides.lists(kind, item))
            .map(|p| p.name.clone())
    };
    let entities = doc.get("entities").and_then(|e| e.as_table());
    // An entity goes whole when its archetype is one of theirs
    let archetype_owner = |entity: &str| {
        let archetype = entities?.get(entity)?.get("archetype")?.as_str()?;
        Some((archetype.to_string(), owner(Kind::Archetype, archetype)?))
    };

    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let headers: Vec<(usize, Vec<String>)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| Some((i, header(line)?)))
        .collect();
    let mut keep = vec![true; lines.len()];
    let mut dropped = Vec::new();
    // Where the last block kept or dropped ends its own lines: a comment
    // after it belongs to what follows
    let mut content_end = headers.first().map_or(0, |(i, _)| *i);
    for (n, (start, path)) in headers.iter().enumerate() {
        let end = headers.get(n + 1).map_or(lines.len(), |(i, _)| *i);
        let own_end = (*start..end)
            .rev()
            .find(|&i| !is_aside(lines[i]))
            .map_or(*start + 1, |i| i + 1);
        let segments: Vec<&str> = path.iter().map(String::as_str).collect();
        let (gone, lead_in) = match segments.as_slice() {
            ["entities", entity] => match archetype_owner(entity) {
                Some((archetype, package)) => {
                    dropped.push(Dropped {
                        package,
                        what: What::Entity {
                            name: entity.to_string(),
                            archetype,
                        },
                    });
                    (true, true)
                }
                None => (false, false),
            },
            ["entities", entity, component, ..] => {
                if archetype_owner(entity).is_some() {
                    (true, true)
                } else if let Some(package) = owner(Kind::Component, component) {
                    // A deeper table (`[entities.x.collider.shape]`) goes
                    // with its component, which is said once
                    if segments.len() == 3 {
                        dropped.push(Dropped {
                            package,
                            what: What::Component {
                                entity: entity.to_string(),
                                component: component.to_string(),
                            },
                        });
                    }
                    (true, false)
                } else {
                    (false, false)
                }
            }
            [table, ..] if *table != "entities" && *table != "scene" => {
                match owner(Kind::SceneTable, table) {
                    Some(package) => {
                        if segments.len() == 1 {
                            dropped.push(Dropped {
                                package,
                                what: What::Table(table.to_string()),
                            });
                        }
                        (true, false)
                    }
                    None => (false, false),
                }
            }
            _ => (false, false),
        };
        if gone {
            // The comment over a whole entity says what it is, and the
            // blank lines between its tables part only them, so they go with
            // it (everything from the last block's own lines is blank or a
            // comment); the blank lines and comment after it stay for what
            // follows
            let from = if lead_in { content_end } else { *start };
            keep[from..own_end].iter_mut().for_each(|k| *k = false);
        }
        content_end = own_end;
    }
    if dropped.is_empty() {
        return unchanged();
    }

    // The note goes under the opening comment
    let opening = lines
        .iter()
        .take_while(|l| l.trim().starts_with('#'))
        .count();
    let mut out = String::with_capacity(text.len());
    for (i, line) in lines.iter().enumerate() {
        if i == opening {
            out.push_str(&note(&dropped));
        }
        if keep[i] {
            out.push_str(line);
        }
    }
    (out, dropped)
}

/// The packages `dropped` names, in its order, each once.
pub(super) fn packages(dropped: &[Dropped]) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for d in dropped {
        if !names.contains(&d.package.as_str()) {
            names.push(&d.package);
        }
    }
    names
}

/// `a`, `a and b`, `a, b and c`.
pub(super) fn list<S: AsRef<str>>(items: &[S]) -> String {
    match items {
        [] => String::new(),
        [one] => one.as_ref().to_string(),
        [rest @ .., last] => format!(
            "{} and {}",
            rest.iter()
                .map(AsRef::as_ref)
                .collect::<Vec<_>>()
                .join(", "),
            last.as_ref()
        ),
    }
}

/// What one package's share of `dropped` was, in a line:
/// `` `rigidbody` and `collider` on ground and box ``.
pub(super) fn said(dropped: &[Dropped], package: &str) -> String {
    let mine: Vec<&What> = dropped
        .iter()
        .filter(|d| d.package == package)
        .map(|d| &d.what)
        .collect();
    let mut parts = Vec::new();
    for what in &mine {
        if let What::Entity { name, archetype } = what {
            parts.push(format!("the entity {name} (archetype `{archetype}`)"));
        }
    }
    // Entities that lost the same components, together
    let mut groups: Vec<(Vec<&str>, Vec<&str>)> = Vec::new();
    let mut entities: Vec<&str> = Vec::new();
    for what in &mine {
        if let What::Component { entity, .. } = what {
            if !entities.contains(&entity.as_str()) {
                entities.push(entity);
            }
        }
    }
    for entity in entities {
        let components: Vec<&str> = mine
            .iter()
            .filter_map(|w| match w {
                What::Component {
                    entity: e,
                    component,
                } if e == entity => Some(component.as_str()),
                _ => None,
            })
            .collect();
        match groups.iter_mut().find(|(c, _)| *c == components) {
            Some((_, on)) => on.push(entity),
            None => groups.push((components, vec![entity])),
        }
    }
    for (components, on) in groups {
        let components: Vec<String> = components.iter().map(|c| format!("`{c}`")).collect();
        parts.push(format!("{} on {}", list(&components), list(&on)));
    }
    for what in &mine {
        if let What::Table(table) = what {
            parts.push(format!("the `[{table}]` table"));
        }
    }
    parts.join("; ")
}

/// `text` in lines of at most `width`, the first after `first`, the rest
/// after `rest`.
pub(super) fn wrapped(first: &str, rest: &str, text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = first.to_string();
    let mut empty = true;
    for word in text.split(' ') {
        if !empty && line.len() + 1 + word.len() > width {
            out.push(line);
            line = rest.to_string();
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(word);
        empty = false;
    }
    out.push(line);
    out
}

/// The comment the scene opens with after a cut.
fn note(dropped: &[Dropped]) -> String {
    let names = packages(dropped);
    let (them, its, provides) = match names.len() {
        1 => ("it", "its", "it provides"),
        _ => ("them", "their", "they provide"),
    };
    let mut lines = vec!["#".to_string()];
    lines.extend(wrapped(
        "# ",
        "# ",
        &format!(
            "The flint that wrote this project was built without {}, so \
             flint.toml leaves {them} out and `flint init` wrote this scene \
             without what {provides}:",
            list(&names),
        ),
        78,
    ));
    // The name, its colon and a space at least
    let pad = names.iter().map(|n| n.len()).max().unwrap_or(0) + 2;
    for name in &names {
        let first = format!("#   {:<pad$}", format!("{name}:"));
        let rest = format!("#   {:pad$}", "");
        lines.extend(wrapped(&first, &rest, &said(dropped, name), 78));
    }
    lines.extend(wrapped(
        "# ",
        "# ",
        &format!(
            "Comments below may still name {them}. To have {them} back, delete \
             {its} lines in flint.toml, run `flint build`, and add these again: \
             `flint init` with the flint it builds writes the whole scene."
        ),
        78,
    ));
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(text: &str) -> Package {
        flint_core::package::parse(text, std::path::Path::new("package.toml")).unwrap()
    }

    fn physics() -> Package {
        package(
            "[package]\nname = \"physics\"\nversion = \"0.1.0\"\ntier = \"standard\"\n\
             summary = \"s\"\nengine = \"^0.1\"\n\n[provides]\n\
             components = [\"collider\", \"rigidbody\"]\nscene_tables = [\"physics\"]\n",
        )
    }

    fn walker() -> Package {
        package(
            "[package]\nname = \"first-person\"\nversion = \"0.1.0\"\ntier = \"standard\"\n\
             summary = \"s\"\nengine = \"^0.1\"\n\n[provides]\n\
             components = [\"character_controller\"]\narchetypes = [\"player\"]\n",
        )
    }

    const SCENE: &str = "\
# A scene.
# Its second line.

[scene]
name = \"x\"

[physics]
gravity = [0.0, -9.8, 0.0]

[entities.sun]
[entities.sun.light]
type = \"directional\"


# ---- Player ----

[entities.player]
archetype = \"player\"

[entities.player.character_controller]
move_speed = 5.0


# A box, made solid
[entities.box]
[entities.box.bounds]
min = [0.0, 0.0, 0.0]
[entities.box.rigidbody]
body_type = \"static\"
[entities.box.collider]
shape = \"box\"

[entities.wall]
[entities.wall.rigidbody]
body_type = \"static\"
[entities.wall.collider]
shape = \"box\"
";

    #[test]
    fn nothing_off_cuts_nothing() {
        assert_eq!(cut(SCENE, &[]), (SCENE.to_string(), Vec::new()));
        let other = package(
            "[package]\nname = \"ocean\"\nversion = \"0.1.0\"\ntier = \"standard\"\n\
             summary = \"s\"\nengine = \"^0.1\"\n\n[provides]\ncomponents = [\"water\"]\n",
        );
        assert_eq!(cut(SCENE, &[&other]), (SCENE.to_string(), Vec::new()));
    }

    #[test]
    fn what_a_package_provides_goes_and_its_comment_with_an_entity() {
        let (physics, walker) = (physics(), walker());
        let (text, dropped) = cut(SCENE, &[&physics, &walker]);
        let doc: toml::Table = text.parse().unwrap();
        assert!(doc.get("physics").is_none());
        let entities = doc["entities"].as_table().unwrap();
        assert!(entities.get("player").is_none());
        assert!(entities["box"].get("rigidbody").is_none());
        assert!(entities["box"].get("collider").is_none());
        assert!(entities["box"].get("bounds").is_some());
        assert!(entities.get("wall").is_some());
        assert!(!text.contains("Player ----"), "{text}");
        assert!(
            text.contains("# A box, made solid\n[entities.box]"),
            "{text}"
        );
        assert!(
            text.contains("type = \"directional\"\n\n\n# A box"),
            "{text}"
        );
        assert_eq!(packages(&dropped), ["physics", "first-person"]);
        assert_eq!(
            said(&dropped, "physics"),
            "`rigidbody` and `collider` on box and wall; the `[physics]` table"
        );
        assert_eq!(
            said(&dropped, "first-person"),
            "the entity player (archetype `player`)"
        );
        // The note follows the opening comment, and every line of it is one
        assert!(text.starts_with("# A scene.\n# Its second line.\n#\n# The flint"));
        let note: Vec<&str> = text.lines().take_while(|l| l.starts_with('#')).collect();
        assert!(note.iter().all(|l| l.len() <= 78), "{note:#?}");
        assert!(note
            .iter()
            .any(|l| l.starts_with("#   physics:      `rigidbody`")));
    }
}
