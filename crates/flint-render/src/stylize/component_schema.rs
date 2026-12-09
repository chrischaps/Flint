//! The schema of a per-entity style's component, made from its descriptor
//! (#556).
//!
//! A built-in style's component (`ascii_style`) has a schema file in
//! `schemas/components/`, so the scene loader holds an entity's settings to
//! it. A user style loads at run time from a `.shader.toml`, and its
//! `<name>_style` component had no schema, or an open one that checks
//! nothing: `hologram_style { glwo = 2 }` or `glow = "bright"` was dropped
//! by [`read_overrides`](crate::style_mask::read_overrides) without a word.
//! [`component_schema`] is that schema, made from what the style declares:
//!
//! - each parameter an `f32` with the parameter's range, each channel of a
//!   colour (`tint_r`) too, and the colour itself (`tint`) a `vec3` with
//!   the channels' range;
//! - each option an `enum` of its choices (an image option's are the files
//!   it offers);
//! - `enabled` (`bool`), `blend` (`f32`, 0..1) and `blend_source` (`own` or
//!   `tear`), which every per-entity style takes.
//!
//! No field has a default, as in `ascii_style.toml`: the loader writes a
//! schema default into the component, and that would hide the scene's
//! `[post_process.styles.<name>]` setting.
//!
//! Two places use it. A host that checks a scene before it loads
//! (`flint check`, `flint validate`) registers each one into its
//! [`SchemaRegistry`] with [`add_component_schemas`], so the scene's
//! diagnostics name the field with the code a built-in's would get. A host
//! that draws has already loaded the scene by the time it knows the user
//! styles, so [`SceneRenderer::bind_scene`](crate::SceneRenderer::bind_scene)
//! warns with [`user_style_component_warnings`], in the same words.

use super::{StyleDescriptor, StyleRegistry};
use crate::style_mask::{BLEND_FIELD, BLEND_RANGE, BLEND_SOURCES, BLEND_SOURCE_FIELD};
use flint_core::diagnostic::Diagnostic;
use flint_ecs::FlintWorld;
use flint_schema::{ComponentSchema, FieldSchema, FieldType, SchemaRegistry};
use std::collections::HashMap;

/// The field every per-entity style takes that keeps an entity out of it.
pub const ENABLED_FIELD: &str = "enabled";

/// The schema of `d`'s component, or `None` for a whole-frame style (one
/// with no component).
pub fn component_schema(d: &StyleDescriptor) -> Option<ComponentSchema> {
    let component = d.component?;
    let mut fields = HashMap::new();
    let ranged = |field_type: FieldType, min: f32, max: f32, description: String| FieldSchema {
        min: Some(bound(min)),
        max: Some(bound(max)),
        description: Some(description),
        ..FieldSchema::of(field_type)
    };
    for p in d.params.iter() {
        let description = match d.color_of(p.name) {
            Some(color) => format!(
                "One channel of `{}` ({}), 0..1 display value",
                color.base,
                d.label_for(color.base)
            ),
            None => described(d, p.name),
        };
        fields.insert(
            p.name.to_string(),
            ranged(
                FieldType::F32,
                p.min,
                p.max,
                clamped(description, p.min, p.max),
            ),
        );
    }
    for color in d.colors() {
        // The channels' widest range: the schema has one range for a vec3
        let min = color
            .channels
            .iter()
            .map(|c| c.min)
            .fold(f32::MAX, f32::min);
        let max = color
            .channels
            .iter()
            .map(|c| c.max)
            .fold(f32::MIN, f32::max);
        let description = format!(
            "{}: [r, g, b], 0..1 display values; sets `{0}_r`, `{0}_g` and `{0}_b`",
            color.base
        );
        let description = format!("{} ({description})", d.label_for(color.base));
        fields.insert(
            color.base.to_string(),
            ranged(FieldType::Vec3, min, max, description),
        );
    }
    for o in d.options.iter() {
        let mut field = FieldSchema::of(FieldType::Enum {
            values: o.choices.iter().map(|c| c.to_string()).collect(),
        });
        if o.choices.is_empty() || o.discover.is_some() {
            // Any text: what the style finds at run time is its own to judge
            field = FieldSchema::of(FieldType::String);
        }
        field.description = Some(described(d, o.name));
        fields.insert(o.name.to_string(), field);
    }
    fields.insert(
        ENABLED_FIELD.to_string(),
        FieldSchema {
            description: Some(format!(
                "false keeps this entity and its subtree out of {}",
                d.label
            )),
            ..FieldSchema::of(FieldType::Bool)
        },
    );
    fields.insert(
        BLEND_FIELD.to_string(),
        ranged(
            FieldType::F32,
            BLEND_RANGE.min,
            BLEND_RANGE.max,
            format!(
                "How much of {} this entity (and its subtree) is drawn with: 0 its own \
                 shading, 1 the style (the default when left out)",
                d.label
            ),
        ),
    );
    fields.insert(
        BLEND_SOURCE_FIELD.to_string(),
        FieldSchema {
            description: Some(
                "What the blend follows: own (the default), or the reality tear at each pixel"
                    .to_string(),
            ),
            ..FieldSchema::of(FieldType::Enum {
                values: BLEND_SOURCES.iter().map(|s| s.to_string()).collect(),
            })
        },
    );
    Some(ComponentSchema {
        name: component.to_string(),
        description: Some(format!(
            "Per-entity settings of the style '{}' ({}), made from its declared params and \
             options when it loaded (#556). Every field is optional: one left out comes from \
             the scene's [post_process.styles.{}] table, then the style's default",
            d.name, d.label, d.name
        )),
        fields,
        panel: None,
        retired: Default::default(),
    })
}

/// Register the component schema of each style in `styles` that has a
/// component into `registry`, where the registry has none for it or only
/// an open one (`[component.hologram_style]` with no fields, which names it
/// and checks nothing). A schema a project wrote with its own fields is
/// kept: the author said what the component takes. The names registered,
/// in registry order.
pub fn add_component_schemas(styles: &StyleRegistry, registry: &mut SchemaRegistry) -> Vec<String> {
    let mut added = Vec::new();
    for d in styles.iter() {
        let Some(component) = d.component else {
            continue;
        };
        if registry
            .get_component(component)
            .is_some_and(|s| !s.is_open())
        {
            continue;
        }
        if let Some(schema) = component_schema(d) {
            registry.register_component(schema);
            added.push(component.to_string());
        }
    }
    added
}

/// What is wrong with each entity's user-style component (`hologram_style`)
/// against [`component_schema`]: one diagnostic a field, by entity name,
/// each naming the entity, the component and the field, as the scene
/// loader says it of a built-in's (`warning[unknown-field] entity 'barrel'
/// hologram_style.glwo: ...`). A field past its range is drawn clamped into
/// it, and the hint says so.
///
/// A built-in or a game's style is the schema files' to check, so only
/// user styles are looked at; `only`, when given, narrows them to those
/// names (what a hot reload replaced).
pub fn user_style_component_problems(
    world: &FlintWorld,
    styles: &StyleRegistry,
    only: Option<&[String]>,
) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    for d in styles.iter() {
        if !styles.is_user_style(d.name) || only.is_some_and(|o| !o.iter().any(|n| n == d.name)) {
            continue;
        }
        let Some(schema) = component_schema(d) else {
            found.extend(unmasked_style_components(world, d));
            continue;
        };
        let mut lines: Vec<(String, Diagnostic)> = Vec::new();
        for &id in world.entities_with_component(&schema.name) {
            let Some(data) = world.get_component(id, &schema.name) else {
                continue;
            };
            let name = world.get_name(id).unwrap_or("?").to_string();
            for mut problem in flint_schema::validate_component(&schema, data) {
                if problem.code == flint_core::diagnostic::codes::OUT_OF_RANGE {
                    problem.hint = Some(format!(
                        "the user style '{}' draws it clamped into its range",
                        d.name
                    ));
                }
                lines.push((name.clone(), problem.entity(name.clone())));
            }
        }
        lines.sort_by(|a, b| a.0.cmp(&b.0));
        found.extend(lines.into_iter().map(|(_, d)| d));
    }
    found
}

/// What an entity's `<name>_style` is when the user style `name` reads no
/// mask (no `inputs = ["mask"]`): a whole-frame style has no component, so
/// the table does nothing. One warning an entity, by name, worded the same
/// in `flint check` ([`unmasked_style_component`]) and a drawing host.
fn unmasked_style_components(world: &FlintWorld, d: &StyleDescriptor) -> Vec<Diagnostic> {
    let component = super::component_name(d.name);
    let Some(warning) = unmasked_style_component(d, &component) else {
        return Vec::new();
    };
    let mut names: Vec<&str> = world
        .entities_with_component(&component)
        .iter()
        .map(|&id| world.get_name(id).unwrap_or("?"))
        .collect();
    names.sort_unstable();
    names
        .into_iter()
        .map(|name| warning.clone().entity(name))
        .collect()
}

/// The warning for a `component` written on an entity when it is the
/// component name of `d`, a style that reads no mask (#1320). The loader
/// leaves a `<name>_style` to the user style a scene can see, and this is
/// what says the table does nothing.
pub fn unmasked_style_component(d: &StyleDescriptor, component: &str) -> Option<Diagnostic> {
    if d.component.is_some() || super::component_name(d.name) != component {
        return None;
    }
    Some(
        Diagnostic::warning(
            flint_core::diagnostic::codes::BAD_STYLE_SETTING,
            format!(
                "the user style '{}' reads no mask, so it is a whole-frame style and \
                 `{component}` on an entity does nothing",
                d.name
            ),
        )
        .component(component.to_string())
        .hint(format!(
            "to style entities with it, add \"mask\" to `inputs` in {}.shader.toml",
            d.name
        )),
    )
}

/// [`user_style_component_problems`] as the lines a drawing host logs
/// (`bind_scene`, a hot reload), less what the scene's project allows
/// (`[project.diagnostics] allow`, as a load drops it).
pub fn user_style_component_warnings(
    world: &FlintWorld,
    styles: &StyleRegistry,
    allow: &[flint_core::diagnostic::Allow],
    only: Option<&[String]>,
) -> Vec<String> {
    let mut found = user_style_component_problems(world, styles, only);
    flint_core::diagnostic::drop_allowed(&mut found, allow);
    found.iter().map(Diagnostic::one_line).collect()
}

/// A range's end as the schema holds it: the decimal the style wrote
/// (`0.2`), not the f32's exact value widened (`0.20000000298`), which a
/// scene's `0.2` would fall below.
fn bound(x: f32) -> f64 {
    x.to_string().parse().unwrap_or(x as f64)
}

/// A setting's label and help, as F4 shows them.
fn described(d: &StyleDescriptor, name: &str) -> String {
    let label = d.label_for(name);
    match d.help_for(name) {
        "" => label,
        help => format!("{label}: {help}"),
    }
}

/// `description`, saying what a value past `min..max` does.
fn clamped(description: String, min: f32, max: f32) -> String {
    format!("{description} ({min}..{max}; a value past it is drawn clamped into it)")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every built-in with a component gets a schema: a host whose schema
    /// list leaves the engine's out still checks them. (A user style's
    /// schema is held by the user-styles package's tests, #1929.)
    #[test]
    fn every_builtin_with_a_component_has_a_schema() {
        for d in crate::stylize::builtins() {
            assert_eq!(
                component_schema(d).is_some(),
                d.component.is_some(),
                "{}",
                d.name
            );
        }
    }
}
