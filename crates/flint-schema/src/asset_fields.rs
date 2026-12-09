//! The component fields a registry's schemas type `asset`, by the kinds
//! each names (#1852).
//!
//! The kernel loads what a scene names by asking these, never by a
//! component's name: the textures are every field whose kinds include
//! `textures` (`material.texture`, the sprite package's `sprite.texture`,
//! rig-2d's `sprite_mesh.texture`), the bitmap fonts every field whose kinds
//! include `fonts` (the sprite package's `ui_text.font`). A package's new
//! field is loaded with its scene by saying so in its schema, with no change
//! to the kernel. A world remembers the set its scene was loaded under
//! (`FlintWorld::asset_fields`), so every reader of a world asks the same
//! list.
//!
//! Only a component's own fields are listed, not a field nested in a table
//! or an array: what the readers read with `world.view(id, c).opt_str(f)`.

use crate::{FieldType, SchemaRegistry};
use flint_core::project::AssetKind;

/// One field a schema types `asset`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetField {
    pub component: String,
    pub field: String,
    /// The kinds its value may name, as the schema lists them.
    pub kinds: Vec<AssetKind>,
    /// A sibling `bool` that, when true, means the field names no asset
    /// (`model.asset` with `runtime = true`).
    pub unless: Option<String>,
}

/// Every [`AssetField`] of a registry, by component then field name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssetFields {
    fields: Vec<AssetField>,
}

impl AssetFields {
    /// The fields of `registry`'s component schemas typed `asset`.
    pub fn of(registry: &SchemaRegistry) -> Self {
        let mut fields = Vec::new();
        for schema in registry.components() {
            let mut names: Vec<&String> = schema.fields.keys().collect();
            names.sort_unstable();
            for name in names {
                if let FieldType::Asset { kinds, unless, .. } = &schema.fields[name].field_type {
                    fields.push(AssetField {
                        component: schema.name.clone(),
                        field: name.clone(),
                        kinds: kinds.clone(),
                        unless: unless.clone(),
                    });
                }
            }
        }
        Self { fields }
    }

    /// The fields whose kinds include `kind`, by component then field.
    pub fn of_kind(&self, kind: AssetKind) -> impl Iterator<Item = &AssetField> {
        self.fields.iter().filter(move |f| f.kinds.contains(&kind))
    }

    /// Every field, by component then field.
    pub fn iter(&self) -> impl Iterator<Item = &AssetField> {
        self.fields.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> SchemaRegistry {
        let mut registry = SchemaRegistry::new();
        for text in [
            r#"
[component.material.fields]
texture = { type = "asset", kind = ["textures", "specs"] }
roughness = { type = "f32", default = 0.7 }
"#,
            r#"
[component.sprite.fields]
texture = { type = "asset", kind = ["textures", "specs"], default = "" }
"#,
            r#"
[component.ui_text.fields]
font = { type = "asset", kind = ["glyph-sets", "fonts"], builtins = ["builtin"], default = "" }
"#,
            r#"
[component.ascii_style.fields]
font = { type = "asset", kind = "glyph-sets", builtins = ["builtin"] }
"#,
            r#"
[component.model.fields]
asset = { type = "asset", kind = ["models", "specs"], unless = "runtime" }
runtime = { type = "bool", default = false }
"#,
        ] {
            registry.load_component_string(text).unwrap();
        }
        registry
    }

    fn named(fields: &AssetFields, kind: AssetKind) -> Vec<String> {
        fields
            .of_kind(kind)
            .map(|f| format!("{}.{}", f.component, f.field))
            .collect()
    }

    #[test]
    fn the_textures_are_every_field_whose_kinds_include_them() {
        let fields = AssetFields::of(&registry());
        assert_eq!(
            named(&fields, AssetKind::Textures),
            ["material.texture", "sprite.texture"]
        );
    }

    #[test]
    fn the_bitmap_fonts_are_ui_texts_and_not_a_styles_glyph_set() {
        let fields = AssetFields::of(&registry());
        assert_eq!(named(&fields, AssetKind::Fonts), ["ui_text.font"]);
        assert_eq!(
            named(&fields, AssetKind::GlyphSets),
            ["ascii_style.font", "ui_text.font"]
        );
    }

    #[test]
    fn a_field_keeps_its_unless() {
        let fields = AssetFields::of(&registry());
        let model = fields.of_kind(AssetKind::Models).next().unwrap();
        assert_eq!(model.unless.as_deref(), Some("runtime"));
    }
}
