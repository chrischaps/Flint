//! The package's component schema against its descriptor (#1980): what the
//! kernel's `built_in_style_schemas_carry_their_params_ranges` and
//! `the_asset_fields_name_the_built_ins_their_loaders_take` held for
//! `pencil_style` while it was a built-in (#492, #1063). The loader,
//! `flint check` and `flint validate` say a value's range from the schema
//! file, so a new param with a component field needs its range there too.

#![allow(clippy::disallowed_methods)] // reads the engine's schema files from the checkout

use flint_core::project::AssetKind;
use flint_pencil::{COMPONENT, STYLE};
use flint_render::style_mask::{BLEND_FIELD, BLEND_RANGE};
use flint_render::stylize::images::NO_IMAGE;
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

/// Its paper and stroke strip are `Papers` and `Strokes` assets whose one
/// built-in is the style's no-file name, so `flint validate` passes `none`
/// and calls `nnoe` missing.
#[test]
fn the_image_fields_name_the_no_file_image() {
    let registry = registry();
    for (field, kind) in [
        ("paper_image", AssetKind::Papers),
        ("stroke_image", AssetKind::Strokes),
    ] {
        let schema = registry
            .get_component(COMPONENT)
            .and_then(|c| c.get_field(field))
            .unwrap_or_else(|| panic!("pencil_style.{field}"));
        let FieldType::Asset {
            kinds, builtins, ..
        } = &schema.field_type
        else {
            panic!("pencil_style.{field} is no asset field");
        };
        assert_eq!(kinds.as_slice(), &[kind], "{field}");
        assert_eq!(builtins, &[NO_IMAGE], "{field}");
        let option = STYLE
            .options
            .iter()
            .find(|o| o.name == field)
            .unwrap_or_else(|| panic!("the {field} option"));
        assert_eq!(option.default, NO_IMAGE, "{field}");
    }
}
