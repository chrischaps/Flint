//! What the scene pass says of a component's use, in its own schema (#1688).
//!
//! A component's schema may hold a `[component.<name>.scene]` table: the
//! rules `flint_scene::diagnose` runs on a scene while the component is
//! loaded, in the words of the package that owns it. The kernel's pass
//! knows the three kinds of rule and no component: physics' `collider`
//! says it needs a `rigidbody`, and which fields name collision layers;
//! first-person's `character_controller` says one entity a scene reads it.
//! A package left out of a game's `[packages]` brings no schemas, so its
//! rules run exactly when it is on.
//!
//! ```toml
//! [component.collider.scene]
//! # Each value names one of the project's collision layers
//! layers = ["layer", "mask"]
//!
//! # `needs-component` on an entity with a collider and no rigidbody,
//! # unless it has a terrain or a spline mesh
//! [[component.collider.scene.needs]]
//! component = "rigidbody"
//! unless = ["terrain", "spline_mesh"]
//! message = "a collider with no rigidbody collides with nothing"
//! hint = "add a `rigidbody` to the entity, or remove the collider"
//!
//! # The first entity by name with one is the one read; each other is told
//! [component.character_controller.scene.one]
//! code = "second-player"
//! message = "`{first}` is the player, so this one's controller is never read"
//! hint = "take it off `{entity}`, or off `{first}`"
//! ```
//!
//! A component counts on an entity when the entity writes it or its
//! archetype lists it. A rule's words are the owner's; `{first}` and
//! `{entity}` in a `one` rule's message and hint are the entity read and the
//! one told. A key the table doesn't hold, or a code `codes::ALL` doesn't
//! list, refuses the file, naming it.

use flint_core::diagnostic::codes;
use serde::Deserialize;

/// A component's `[component.<name>.scene]` table.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneRules {
    /// Components the entity needs beside this one, each said as
    /// `needs-component` when it has none of them.
    #[serde(default)]
    pub needs: Vec<NeedsRule>,
    /// One entity a scene reads this component: the first by name.
    #[serde(default)]
    pub one: Option<OneRule>,
    /// The fields whose value names a collision layer (a string field) or
    /// whose entries each do (an array): `default` or one of the project's
    /// `[project.physics] layers`, else `bad-enum-value` in the words
    /// `flint_core::collision_layers::unknown_layer` gives.
    #[serde(default)]
    pub layers: Vec<String>,
}

/// `needs-component` (a warning): the entity has this rule's component and
/// not [`component`](Self::component), nor any of [`unless`](Self::unless).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsRule {
    /// The component it needs.
    pub component: String,
    /// Components that stand in for it: with one of these, nothing is said.
    #[serde(default)]
    pub unless: Vec<String>,
    pub message: String,
    #[serde(default)]
    pub hint: Option<String>,
}

/// Said on each entity after the first by name that has the component, at
/// the code's listed severity.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OneRule {
    /// One of `codes::ALL`.
    pub code: String,
    /// `{first}` is the entity read, `{entity}` the one told.
    pub message: String,
    #[serde(default)]
    pub hint: Option<String>,
}

impl SceneRules {
    /// Whether the table says nothing.
    pub fn is_empty(&self) -> bool {
        self.needs.is_empty() && self.one.is_none() && self.layers.is_empty()
    }

    /// An extension's rules on top of the declaring layer's: its needs and
    /// layers added, its `one` in place of the earlier one.
    pub fn extend(&mut self, other: SceneRules) {
        self.needs.extend(other.needs);
        if other.one.is_some() {
            self.one = other.one;
        }
        for field in other.layers {
            if !self.layers.contains(&field) {
                self.layers.push(field);
            }
        }
    }

    /// What is wrong with the rules of `component`, for the loader to
    /// refuse: a `one` code no code list holds.
    pub fn problem(&self, component: &str) -> Option<String> {
        let code = &self.one.as_ref()?.code;
        listed_code(code).is_none().then(|| {
            let near =
                flint_core::diagnostic::did_you_mean(code, codes::ALL.iter().map(|(c, _, _)| *c));
            format!(
                "[component.{component}.scene.one] names the code `{code}`, which is no \
                 diagnostic code{}",
                near.map(|n| format!(" ({n})")).unwrap_or_default()
            )
        })
    }
}

impl OneRule {
    /// The code as `codes::ALL` spells it, and its severity.
    pub fn listed(&self) -> Option<(&'static str, flint_core::diagnostic::Severity)> {
        listed_code(&self.code)
    }
}

fn listed_code(code: &str) -> Option<(&'static str, flint_core::diagnostic::Severity)> {
    codes::ALL
        .iter()
        .find(|(c, _, _)| *c == code)
        .map(|&(c, severity, _)| (c, severity))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> Result<SceneRules, toml::de::Error> {
        toml::from_str(text)
    }

    #[test]
    fn a_table_reads_its_three_kinds() {
        let read = rules(
            r#"
            layers = ["layer", "mask"]
            [[needs]]
            component = "body"
            unless = ["ground"]
            message = "no body"
            [one]
            code = "second-player"
            message = "`{first}` is read"
            "#,
        )
        .unwrap();
        assert_eq!(read.layers, ["layer", "mask"]);
        assert_eq!(read.needs[0].unless, ["ground"]);
        assert_eq!(
            read.one.as_ref().unwrap().listed().unwrap().0,
            codes::SECOND_PLAYER
        );
        assert_eq!(read.problem("thing"), None);
    }

    #[test]
    fn a_misspelt_key_or_an_unknown_code_is_refused() {
        let typo = rules("[[needs]]\ncomponnet = \"body\"\nmessage = \"m\"").unwrap_err();
        assert!(typo.to_string().contains("componnet"), "{typo}");
        let unknown = rules("[one]\ncode = \"second-playr\"\nmessage = \"m\"").unwrap();
        let said = unknown.problem("thing").unwrap();
        assert!(said.contains("`second-playr`"), "{said}");
        assert!(said.contains("second-player"), "the nearest code: {said}");
    }

    #[test]
    fn an_extension_adds_needs_and_layers_and_replaces_one() {
        let mut base = rules(
            "layers = [\"layer\"]\n[[needs]]\ncomponent = \"a\"\nmessage = \"m\"\n\
             [one]\ncode = \"second-player\"\nmessage = \"old\"",
        )
        .unwrap();
        base.extend(
            rules(
                "layers = [\"layer\", \"mask\"]\n[[needs]]\ncomponent = \"b\"\nmessage = \"m\"\n\
                 [one]\ncode = \"second-player\"\nmessage = \"new\"",
            )
            .unwrap(),
        );
        assert_eq!(base.layers, ["layer", "mask"]);
        assert_eq!(base.needs.len(), 2);
        assert_eq!(base.one.unwrap().message, "new");
    }
}
