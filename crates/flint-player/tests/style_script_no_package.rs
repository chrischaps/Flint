//! The `style` and `style_field` script modules are the kernel's (#1917,
//! ADR 0143): they name styles through the registry, and flint-script
//! reaches them through `StyleReader`, so they work in a game whose
//! `[packages]` lets no style package in. Here the registry is the one a
//! host draws with for such a game (`packages::base_styles` under a package
//! list holding the kernel alone): the frame's two views, and a game's own
//! style (the kernel's toy, `style_swatch::GLYPH`, as `PlayerExtension::styles`
//! would register one). A script sets, tunes, reads back and clears that
//! style on an entity, asks for a built-in family's style and hears which
//! package has it, and draws the style field.

use flint_core::package::{InUse, Packages};
use flint_ecs::FlintWorld;
use flint_player::{SceneStyles, StyleApplied, StyleTweens};
use flint_render::stylize::StyleRegistry;
use flint_render::{style_swatch, PostProcessConfig};
use flint_script::engine::ScriptEngine;
use flint_script::ScriptHost;
use std::collections::BTreeSet;
use std::sync::Arc;

/// The base registry of a game whose `[packages]` holds the kernel alone,
/// with the game's own style after it.
fn kernel_and_a_game_style() -> StyleRegistry {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages");
    let mut left_out = Packages::read(folder.as_ref()).packages;
    left_out.retain(|p| p.name != "engine");
    let kernel_only = InUse {
        manifest: "flint.toml".into(),
        on: BTreeSet::from(["engine".to_string()]),
        left_out,
        off: BTreeSet::new(),
    };
    let mut styles = flint_player::packages::base_styles(Some(&kernel_only));
    assert_eq!(
        styles.names(),
        ["mask_view", "edges_view"],
        "with no style package in, the registry holds the frame's two views alone"
    );
    styles
        .register(&style_swatch::GLYPH)
        .expect("the swatch's name is free");
    styles
}

/// The style commands as the player's host does them, over `styles`.
struct Host<'a> {
    world: &'a mut FlintWorld,
    styles: &'a StyleRegistry,
    tweens: StyleTweens,
    out: Vec<StyleApplied>,
}

impl ScriptHost for Host<'_> {
    fn set_entity_style(&mut self, entity: flint_core::EntityId, style: String) {
        let r = self
            .tweens
            .set_entity_style(self.world, self.styles, entity, &style);
        self.out.push(r);
    }
    fn set_style_param(&mut self, entity: flint_core::EntityId, param: String, value: toml::Value) {
        let r = self
            .tweens
            .set_style_param(self.world, self.styles, entity, &param, value);
        self.out.push(r);
    }
    fn clear_entity_style(&mut self, entity: flint_core::EntityId) {
        let r = self
            .tweens
            .clear_entity_style(self.world, self.styles, entity);
        self.out.push(r);
    }
}

/// One frame: scripts' updates, then their commands through the one
/// dispatcher. The failures the commands logged.
fn frame(engine: &mut ScriptEngine, world: &mut FlintWorld, styles: &StyleRegistry) -> Vec<String> {
    engine.call_updates(world);
    let commands = engine.drain_commands();
    let mut host = Host {
        world,
        styles,
        tweens: StyleTweens::default(),
        out: Vec::new(),
    };
    flint_script::host::apply_all(&mut host, commands);
    host.out
        .into_iter()
        .filter_map(|applied| match applied {
            StyleApplied::Failed(f) => Some(f),
            _ => None,
        })
        .collect()
}

// Frame 0 styles the barrel in the game's style, asks for ASCII (a
// built-in family's, whose package is left out) on the bench, and draws a
// disc of the style field; frame 1 reads the barrel back and tunes it;
// frame 2 clears it.
const STORY: &str = r##"
fn on_update() {
    let me = self_entity();
    let n = get_field(me, "story", "frame");
    let barrel = get_entity("barrel");
    if n == 0 {
        set_entity_style(barrel, "glyph_swatch");
        set_style_param(barrel, "cell", 12);
        set_entity_style(get_entity("bench"), "ascii");
        field_disc(100.0, 80.0, 40.0, 8.0);
    } else if n == 1 {
        set_field(me, "story", "style", get_entity_style(barrel));
        set_field(me, "story", "cell", get_style_param(barrel, "cell"));
        set_style_param(barrel, "glow", 0.5);
    } else if n == 2 {
        clear_entity_style(barrel);
    }
    set_field(me, "story", "frame", n + 1);
}
"##;

#[test]
#[allow(clippy::disallowed_methods)] // a test asserts on the TOML exactly as written
fn the_style_modules_work_with_no_style_package() {
    let styles = kernel_and_a_game_style();
    let mut world = FlintWorld::new();
    let barrel = world.spawn("barrel").unwrap();
    let bench = world.spawn("bench").unwrap();
    let director = world.spawn("director").unwrap();
    let mut story = toml::Table::new();
    story.insert("frame".into(), toml::Value::Integer(0));
    world
        .set_component(director, "story", story.into())
        .unwrap();

    let mut engine = ScriptEngine::new();
    engine.set_style_reader(Arc::new(SceneStyles::new(
        PostProcessConfig::default(),
        styles.clone(),
    )));
    let ast = engine.compile(STORY).unwrap();
    engine.add_script(director, ast, "director.rhai".into());
    engine.call_inits(&mut world);

    // Frame 0: the game's style is set; ASCII is refused, naming its package
    let failures = frame(&mut engine, &mut world, &styles);
    let swatch = world
        .get_component(barrel, style_swatch::GLYPH_COMPONENT)
        .expect("the game's style is set through the `style` module");
    assert_eq!(swatch.get("cell").and_then(|v| v.as_float()), Some(12.0));
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("the `ascii` package's style")
            && failures[0].contains("[packages] in flint.toml leaves it out"),
        "a built-in family's style names its package: {failures:?}"
    );
    assert!(world.get_component(bench, "ascii_style").is_none());
    let field = engine.drain_style_field();
    assert_eq!(
        field.shapes().len(),
        1,
        "the `style_field` module drew its disc"
    );

    // Frame 1: the reader answers from the registry, with no package in
    let failures = frame(&mut engine, &mut world, &styles);
    assert!(failures.is_empty(), "{failures:?}");
    let read = |world: &FlintWorld, key: &str| {
        world
            .get_component(director, "story")
            .and_then(|s| s.get(key).cloned())
            .unwrap_or_else(|| panic!("story.{key} unset"))
    };
    assert_eq!(read(&world, "style").as_str(), Some("glyph_swatch"));
    assert_eq!(read(&world, "cell").as_float(), Some(12.0));
    let swatch = world
        .get_component(barrel, style_swatch::GLYPH_COMPONENT)
        .unwrap();
    assert_eq!(swatch.get("glow").and_then(|v| v.as_float()), Some(0.5));
    assert!(
        engine.drain_style_field().shapes().is_empty(),
        "a frame that draws no shape has no field"
    );

    // Frame 2: cleared
    let failures = frame(&mut engine, &mut world, &styles);
    assert!(failures.is_empty(), "{failures:?}");
    assert!(world
        .get_component(barrel, style_swatch::GLYPH_COMPONENT)
        .is_none());
}
