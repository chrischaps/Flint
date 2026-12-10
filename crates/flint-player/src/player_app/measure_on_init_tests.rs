//! #2237: `measure_text` from the first scene's `on_init` (and its first
//! `on_update`) answers the width the HUD draws, as `flint render --scripts`
//! does, not the 0.6 em a character it guessed until egui's first pass.
//!
//! The project is a `MemorySource`; no window, no GPU: what `flint playtest`
//! without `--render` is, the case the issue's doc line asks about.

use super::fonts::{default_definitions, install_fonts, text_measurer};
use super::scene_entry::SceneEntry;
use super::PlayerApp;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use std::sync::Arc;

/// The issue's two calls: ten letters in the fixed pitch, and a 67-character
/// line in the default face, both at 11 pt.
const LINE: &str = "flint-viz lays its package summaries out once, wrapped in on_init.";

const MEASURER: &str = r#"
let updates = 0;
fn on_init() {
    persist_set("init_mono", measure_text("abcdefghij", 11.0, #{font: "monospace"}).width);
    persist_set("init_line", measure_text(LINE, 11.0).width);
}
fn on_update() {
    if updates == 0 {
        persist_set("update_line", measure_text(LINE, 11.0).width);
    }
    updates += 1;
}
"#;

const SCENE: &str = r#"[scene]
name = "Measure"

[entities.hud.script]
source = "measure.rhai"
"#;

fn game() -> MemorySource {
    let mut files = MemorySource::new();
    files.insert("game/flint.toml", "");
    files.insert("game/scenes/measure.scene.toml", SCENE);
    files.insert(
        "game/scripts/measure.rhai",
        MEASURER.replace("LINE", &format!("{LINE:?}")),
    );
    files
}

fn started() -> PlayerApp {
    let path = "game/scenes/measure.scene.toml";
    let registry = flint_schema::SchemaRegistry::new();
    let (world, file) = flint_scene::load_scene(path, &registry).expect("the scene loads");
    let mut app = PlayerApp::new(world, path.into(), false, None, None);
    app.apply_scene_settings(&file);
    app.set_schemas(
        registry,
        SchemaDirs {
            dirs: Vec::new(),
            source: SchemaSource::Flags,
            dropped: Vec::new(),
            packages: None,
        },
    );
    app.core.clock.frame_step = Some(1.0 / 60.0);
    app.launch.saves_in_memory = true;
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    app
}

fn stored(app: &PlayerApp, key: &str) -> f32 {
    let v = app
        .core
        .store
        .get(key)
        .unwrap_or_else(|| panic!("{key} kept"));
    flint_core::toml_util::toml_f32(v).unwrap_or_else(|| panic!("{key} is {v:?}"))
}

/// What a context whose fonts were built before any script asks: the
/// headless HUD's, which `flint render --scripts` measures with.
fn built_measure(text: &str, font: Option<&str>) -> f32 {
    let ctx = egui::Context::default();
    install_fonts(&ctx, default_definitions());
    let _ = flint_debug_ui::run_headless_frame(
        &ctx,
        super::offscreen::raw_input([64, 64], 1.0),
        |_| {},
    );
    text_measurer(ctx, None)(text, 11.0, font, 0.0).0
}

#[test]
fn measure_text_in_on_init_is_the_drawn_width() {
    vfs::scoped(Arc::new(game()), || {
        let mut app = started();
        app.tick();

        let mono = built_measure("abcdefghij", Some("monospace"));
        let line = built_measure(LINE, None);
        // The guess these replaced: 0.6 em a character
        assert!((mono - 66.0).abs() > 0.05, "a laid-out width, not 66.0");
        assert!(line < 0.8 * 0.6 * 11.0 * LINE.len() as f32, "{line}");

        for (key, want) in [
            ("init_mono", mono),
            ("init_line", line),
            ("update_line", line),
        ] {
            let got = stored(&app, key);
            assert!(
                (got - want).abs() < 1e-3,
                "{key}: {got}, where the built fonts measure {want}"
            );
        }
    });
}

/// The atlas the install's pass made waits for the first frame, ahead of
/// that frame's own updates; a run that draws none (this one) drops it
/// with the app, quietly (egui asserts on a delta dropped unhandled, #944).
#[test]
fn the_installs_atlas_goes_up_with_the_first_frame() {
    vfs::scoped(Arc::new(game()), || {
        let mut app = started();
        let atlas = egui::TextureId::default();
        assert!(
            app.hud.pending_textures.0.set.contains_key(&atlas),
            "the font atlas is held for the first frame"
        );
        let mut delta = app.hud.pending_textures.take_before(Default::default());
        assert!(delta.set.contains_key(&atlas), "and handed to it");
        assert!(app.hud.pending_textures.0.is_empty());
        delta.clear();
        app.build_fonts(); // held again, and dropped with the app
    });
}
