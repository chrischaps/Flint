//! The renderer's features follow the scene's `[packages]` (#1801): the
//! player makes its renderer with the render features and view composer of
//! the packages the first scene's project lets in, and a transition into a
//! project whose list differs swaps them before the scene binds.
//!
//! Two games in one `MemorySource`, each with the engine at `engine/` and
//! this tree's package manifests: `open/` lists nothing (every package),
//! `flat/` leaves the panels package out.

use super::missing_features::left_out_tests::MANIFESTS;
use crate::player_app::scene_entry::SceneEntry;
use crate::player_app::PlayerApp;
use flint_core::vfs::{self, MemorySource};
use std::sync::Arc;

const OPEN: &str = "open/scenes/page.scene.toml";
const FLAT: &str = "flat/scenes/page.scene.toml";

/// A scene laid out as a two-panel page.
const PAGE: &str = r#"
[scene]
name = "Page"

[panels]
[panels.panel.left]
rect = [0.0, 0.0, 0.5, 1.0]
[panels.panel.right]
rect = [0.5, 0.0, 0.5, 1.0]

[entities.box.transform]
position = [0.0, 0.0, 0.0]
"#;

fn games() -> Arc<MemorySource> {
    let mut files = MemorySource::new();
    for (game, packages) in [("open", ""), ("flat", "\n[packages]\npanels = false\n")] {
        files.insert(format!("{game}/engine/crates/flint-core/Cargo.toml"), "");
        files.insert(
            format!("{game}/engine/schemas/components/transform.toml"),
            include_str!("../../../../schemas/components/transform.toml"),
        );
        files.insert(
            format!("{game}/engine/packages/panels/schemas/scene/panels.toml"),
            include_str!("../../../../packages/panels/schemas/scene/panels.toml"),
        );
        // The left-out tests' manifests, and the panels package's
        let panels = (
            "panels",
            include_str!("../../../../packages/panels/package.toml"),
        );
        for (name, manifest) in MANIFESTS.iter().chain([&panels]) {
            files.insert(
                format!("{game}/engine/packages/{name}/package.toml"),
                *manifest,
            );
        }
        files.insert(
            format!("{game}/flint.toml"),
            format!("[project]\nschemas = [\"engine/schemas\"]\n{packages}"),
        );
        files.insert(format!("{game}/scenes/page.scene.toml"), PAGE);
    }
    Arc::new(files)
}

/// `scene` started as `prepare` brings it up, drawn offscreen into `gpu`
/// on the renderer the player makes (`use_offscreen`).
fn started(gpu: &'static flint_render::HeadlessContext, scene: &str) -> PlayerApp {
    let flags: &[&str] = &[];
    let (registry, dirs) =
        flint_schema::SchemaRegistry::resolve(Some(scene.as_ref()), flags).expect("schemas");
    let (world, file) = flint_scene::load_scene(scene, &registry).expect("the scene loads");
    let mut app = PlayerApp::new(world, scene.into(), false, None, None);
    app.apply_scene_settings(&file);
    app.set_schemas(registry, dirs);
    app.core.clock.frame_step = Some(1.0 / 60.0);
    app.use_offscreen(gpu);
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    app
}

fn composes(app: &PlayerApp) -> bool {
    app.scene_renderer.as_ref().unwrap().has_view_composer()
}

#[test]
fn the_renderers_composer_follows_each_scenes_packages_across_a_transition() {
    if !crate::packages::registry().has("panels") {
        return;
    }
    let Some(gpu) = super::scene_entry_tests::gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    vfs::scoped(games(), || {
        // Made for the first scene's list, either way round
        assert!(
            !composes(&started(gpu, FLAT)),
            "panels = false: no composer"
        );
        let mut app = started(gpu, OPEN);
        assert!(composes(&app), "no list: every package's composer");

        // Into the project that leaves panels out, and back
        assert!(app.execute_scene_transition(FLAT));
        assert!(!composes(&app), "the transition dropped the composer");
        app.tick();
        assert!(app.execute_scene_transition(OPEN));
        assert!(composes(&app), "and the next one brought it back");
        app.tick();
    });
}
