//! The package's component schema against its descriptor (#1982): what the
//! kernel's `built_in_style_schemas_carry_their_params_ranges` and
//! `the_asset_fields_name_the_built_ins_their_loaders_take` held for
//! `ascii_style` while it was a built-in (#492, #1063). The loader,
//! `flint check` and `flint validate` say a value's range from the schema
//! file, so a new param with a component field needs its range there too.

#![allow(clippy::disallowed_methods)] // reads the engine's schema files from the checkout

use flint_ascii::{COMPONENT, STYLE};
use flint_core::project::AssetKind;
use flint_render::style_mask::{BLEND_FIELD, BLEND_RANGE};
use flint_schema::{FieldType, SchemaRegistry};
use std::path::Path;

fn registry() -> SchemaRegistry {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut registry =
        SchemaRegistry::load_from_directory(here.join("../../../../schemas")).unwrap();
    registry.load_directory(here.join("../../schemas")).unwrap();
    registry
}

#[test]
fn the_component_schema_carries_the_params_ranges() {
    let registry = registry();
    assert_eq!(STYLE.component, Some(COMPONENT));
    let schema = registry
        .get_component(COMPONENT)
        .expect("the package's watercolor_style schema");
    let range = |field: &str| {
        let f = schema.fields.get(field)?;
        Some((f.min.map(|m| m as f32), f.max.map(|m| m as f32)))
    };
    let mut fields = 0;
    for p in STYLE
        .params
        .iter()
        .filter(|p| STYLE.color_of(p.name).is_none())
    {
        if let Some(range) = range(p.name) {
            assert_eq!(range, (Some(p.min), Some(p.max)), "{COMPONENT}.{}", p.name);
            fields += 1;
        }
    }
    assert!(fields > 0, "{COMPONENT} has a field for a parameter");
    for color in STYLE.colors() {
        let [r, g, b] = color.channels;
        assert!(
            (r.min, r.max) == (g.min, g.max) && (g.min, g.max) == (b.min, b.max),
            "{}'s channels share one range",
            color.base
        );
        if let Some(range) = range(color.base) {
            assert_eq!(
                range,
                (Some(r.min), Some(r.max)),
                "{COMPONENT}.{}",
                color.base
            );
        }
    }
    let blend = (Some(BLEND_RANGE.min), Some(BLEND_RANGE.max));
    assert_eq!(range(BLEND_FIELD), Some(blend), "{COMPONENT}.blend");
}

/// Its palette is a `Palettes` asset whose built-ins are the engine's
/// palettes, and its font a `GlyphSets` asset whose built-in is the
/// built-in glyph set: names the loaders take with no file (#1063), so
/// `flint validate` passes `amber` and `builtin` and calls `ambr` missing.
#[test]
fn the_asset_fields_name_the_built_ins_their_loaders_take() {
    let registry = registry();
    let glyphs = [flint_render::glyph_atlas::BUILTIN_SET];
    let fields: [(&str, &[AssetKind], &[&str]); 2] = [
        (
            "palette",
            &[AssetKind::Palettes],
            flint_render::palette::BUILTIN_PALETTES,
        ),
        ("font", &[AssetKind::GlyphSets], &glyphs),
    ];
    for (field, want_kinds, want_builtins) in fields {
        let schema = registry
            .get_component(COMPONENT)
            .and_then(|c| c.get_field(field))
            .unwrap_or_else(|| panic!("ascii_style.{field}"));
        let FieldType::Asset {
            kinds, builtins, ..
        } = &schema.field_type
        else {
            panic!("ascii_style.{field} is no asset field");
        };
        assert_eq!(kinds.as_slice(), want_kinds, "{field}");
        assert_eq!(builtins, want_builtins, "{field}");
    }
}
