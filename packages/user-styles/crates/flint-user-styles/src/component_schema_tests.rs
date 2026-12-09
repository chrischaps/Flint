//! A user style's component schema (#556), made by the kernel's
//! `component_schema` from what this package loads (moved from the
//! kernel's `component_schema.rs`, #1929).

use crate::*;
use flint_core::diagnostic::codes;
use flint_ecs::FlintWorld;
use flint_render::stylize::component_schema::{
    add_component_schemas, component_schema, user_style_component_warnings,
};
use flint_schema::{ComponentSchema, FieldSchema, FieldType, SchemaRegistry};
use std::collections::HashMap;

/// A user style's descriptor as a `.shader.toml` gives it.
fn hologram() -> StyleRegistry {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "flint-style-schema-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    #[allow(clippy::disallowed_methods)] // writes a test style
    {
        std::fs::create_dir_all(dir.join("styles")).unwrap();
        std::fs::write(
            dir.join("styles/holo556.shader.toml"),
            r#"version = 1
name = "holo556"
stage = "display"
shader = "holo556.wgsl"
inputs = ["mask"]

[params.glow]
default = 0.8
min = 0.0
max = 2.0

[params.lines]
default = 3.0
min = 0.2
max = 12.0

[params.tint_r]
default = 1.0
min = 0.0
max = 1.0
[params.tint_g]
default = 1.0
min = 0.0
max = 1.0
[params.tint_b]
default = 1.0
min = 0.0
max = 1.0

[options.pattern]
kind = "choice"
default = "lines"
choices = ["lines", "dots"]
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("styles/holo556.wgsl"),
            "fn style(p: StylePixel) -> vec4<f32> {\n    return p.color;\n}\n",
        )
        .unwrap();
    }
    let (styles, messages) =
        with_source(StyleRegistry::new()).for_scene(&AssetScope::for_dir(&dir));
    assert!(messages.is_empty(), "{messages:?}");
    assert!(styles.is_user_style("holo556"));
    styles
}

fn holo(styles: &StyleRegistry) -> ComponentSchema {
    component_schema(styles.iter().find(|d| d.name == "holo556").unwrap()).unwrap()
}

#[test]
fn a_user_styles_schema_has_its_params_options_and_the_per_entity_fields() {
    let styles = hologram();
    let schema = holo(&styles);
    assert_eq!(schema.name, "holo556_style");
    let mut names = schema.field_names();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "blend",
            "blend_source",
            "enabled",
            "glow",
            "lines",
            "pattern",
            "tint",
            "tint_b",
            "tint_g",
            "tint_r"
        ]
    );
    let glow = schema.get_field("glow").unwrap();
    assert_eq!(
        (glow.field_type.clone(), glow.min, glow.max),
        (FieldType::F32, Some(0.0), Some(2.0))
    );
    // The decimal the style wrote, not 0.2f32 widened
    assert_eq!(schema.get_field("lines").unwrap().min, Some(0.2));
    assert_eq!(
        schema.get_field("tint").unwrap().field_type,
        FieldType::Vec3
    );
    assert_eq!(
        schema.get_field("pattern").unwrap().field_type,
        FieldType::Enum {
            values: vec!["lines".into(), "dots".into()]
        }
    );
    assert!(
        schema.fields.values().all(|f| f.default.is_none()),
        "no default hides the scene's table"
    );
}

#[test]
fn every_mistake_is_named_and_a_good_table_says_nothing() {
    let styles = hologram();
    let schema = holo(&styles);
    let table: toml::Value = toml::from_str(
        r#"
        glwo = 2
        glow = "bright"
        lines = 90
        pattern = "plaid"
        tint = [2.0, 0.5, 0.5]
        blend = 0.5
        "#,
    )
    .unwrap();
    let mut found: Vec<(String, String)> = flint_schema::validate_component(&schema, &table)
        .into_iter()
        .map(|d| (d.code.to_string(), d.field.unwrap_or_default()))
        .collect();
    found.sort();
    let want = [
        (codes::BAD_ENUM_VALUE, "pattern"),
        (codes::BAD_TYPE, "glow"),
        (codes::OUT_OF_RANGE, "lines"),
        (codes::OUT_OF_RANGE, "tint[0]"),
        (codes::UNKNOWN_FIELD, "glwo"),
    ];
    let mut want: Vec<(String, String)> = want
        .iter()
        .map(|(c, f)| (c.to_string(), f.to_string()))
        .collect();
    want.sort();
    assert_eq!(found, want);

    let fine: toml::Value = toml::from_str(
        "glow = 2\nlines = 0.2\ntint_r = 0.5\ntint = [1, 0.5, 0]\npattern = \"dots\"\n\
         enabled = true\nblend = 1\nblend_source = \"tear\"",
    )
    .unwrap();
    let said = flint_schema::validate_component(&schema, &fine);
    assert!(said.is_empty(), "{said:#?}");
}

#[test]
fn an_open_schema_is_replaced_and_a_written_one_kept() {
    let styles = hologram();
    let mut registry = SchemaRegistry::new();
    registry.register_component(ComponentSchema {
        name: "holo556_style".into(),
        description: Some("open".into()),
        fields: HashMap::new(),
        panel: None,
        retired: Default::default(),
    });
    let added = add_component_schemas(&styles, &mut registry);
    assert!(added.contains(&"holo556_style".to_string()), "{added:?}");
    // The built-ins have no component since #1982 (each family's is its
    // package's), so the user style's is the one made
    assert_eq!(added, ["holo556_style"], "{added:?}");
    assert!(!registry.get_component("holo556_style").unwrap().is_open());

    let mut fields = HashMap::new();
    fields.insert("glow".to_string(), FieldSchema::of(FieldType::F64));
    let written = ComponentSchema {
        name: "holo556_style".into(),
        description: None,
        fields,
        panel: None,
        retired: Default::default(),
    };
    registry.register_component(written.clone());
    let added = add_component_schemas(&styles, &mut registry);
    assert!(!added.contains(&"holo556_style".to_string()));
    assert_eq!(registry.get_component("holo556_style"), Some(&written));
}

#[test]
fn an_entitys_misspelt_field_is_warned_by_name() {
    let styles = hologram();
    let mut world = FlintWorld::new();
    let barrel = world.spawn("barrel").unwrap();
    let table: toml::Value = toml::from_str("glwo = 2\nglow = 9").unwrap();
    world.set_component(barrel, "holo556_style", table).unwrap();
    let crate_ = world.spawn("crate").unwrap();
    let fine: toml::Value = toml::from_str("glow = 1").unwrap();
    world.set_component(crate_, "holo556_style", fine).unwrap();

    let lines = user_style_component_warnings(&world, &styles, &[], None);
    assert_eq!(lines.len(), 2, "{lines:#?}");
    assert!(
        lines.iter().any(|l| l
            .starts_with("warning[unknown-field] entity 'barrel' holo556_style.glwo:")
            && l.contains("glow")),
        "names the field and the nearest one: {lines:#?}"
    );
    assert!(
        lines.iter().any(|l| l
            .starts_with("error[out-of-range] entity 'barrel' holo556_style.glow:")
            && l.contains("clamped")),
        "{lines:#?}"
    );
    // A hot reload of another style says nothing of this one
    let other = ["inkline".to_string()];
    assert!(user_style_component_warnings(&world, &styles, &[], Some(&other)).is_empty());
    // What the project allows is dropped
    let allow = [flint_core::diagnostic::Allow::parse("unknown-field:holo556_style").unwrap()];
    assert_eq!(
        user_style_component_warnings(&world, &styles, &allow, None).len(),
        1
    );
}
