//! A package the project's `[packages]` leaves out, in the player (#1528):
//! its load summary words a left-out component as `flint check` does, and
//! a build that has the package runs none of it.
//!
//! The game is in a `MemorySource`, with the engine at `engine/` as a game
//! carries it, and this tree's own package manifests and living schemas, so
//! the list resolves as it does on disk.

use crate::player_app::scene_entry::SceneEntry;
use crate::player_app::PlayerApp;
use flint_core::vfs::{self, MemorySource};
use std::sync::{Arc, Mutex};

/// Every package of this tree, by name, with its manifest.
pub(in crate::player_app) const MANIFESTS: &[(&str, &str)] = &[
    ("ai", include_str!("../../../../packages/ai/package.toml")),
    (
        "audio",
        include_str!("../../../../packages/audio/package.toml"),
    ),
    (
        "debug-hud",
        include_str!("../../../../packages/debug-hud/package.toml"),
    ),
    (
        "engine",
        include_str!("../../../../packages/engine/package.toml"),
    ),
    (
        "grass",
        include_str!("../../../../packages/grass/package.toml"),
    ),
    (
        "living",
        include_str!("../../../../packages/living/package.toml"),
    ),
    (
        "music",
        include_str!("../../../../packages/music/package.toml"),
    ),
    (
        "ocean",
        include_str!("../../../../packages/ocean/package.toml"),
    ),
    (
        "particles",
        include_str!("../../../../packages/particles/package.toml"),
    ),
    (
        "pencil",
        include_str!("../../../../packages/pencil/package.toml"),
    ),
    (
        "procgen",
        include_str!("../../../../packages/procgen/package.toml"),
    ),
    (
        "rhythm",
        include_str!("../../../../packages/rhythm/package.toml"),
    ),
    (
        "terrain",
        include_str!("../../../../packages/terrain/package.toml"),
    ),
];

/// A grove of two props, the scene's `[living]` table and a script that
/// writes down whether it may call the `living` module.
const GROVE: &str = r#"
[scene]
name = "Grove"

[living]
stagger = "per_branch"

[entities.oak]
[entities.oak.transform]
position = [0, 0, 0]
[entities.oak.living_prop]
lineage_seed = 7

[entities.birch]
[entities.birch.transform]
position = [3, 0, 0]
[entities.birch.living_prop]
lineage_seed = 8

[entities.keeper]
[entities.keeper.script]
source = "keeper.rhai"
"#;

const KEEPER: &str = r#"
fn on_init() {
    persist_set("living", module_enabled("living"));
}
"#;

/// The game, listing `packages` under `[packages]`.
fn game(packages: &str) -> Arc<MemorySource> {
    let mut files = MemorySource::new();
    files.insert("game/engine/crates/flint-core/Cargo.toml", "");
    files.insert(
        "game/engine/schemas/components/transform.toml",
        include_str!("../../../../schemas/components/transform.toml"),
    );
    files.insert(
        "game/engine/schemas/components/script.toml",
        include_str!("../../../../schemas/components/script.toml"),
    );
    for (name, manifest) in MANIFESTS {
        files.insert(
            format!("game/engine/packages/{name}/package.toml"),
            *manifest,
        );
    }
    files.insert(
        "game/engine/packages/living/schemas/components/living_prop.toml",
        include_str!("../../../../packages/living/schemas/components/living_prop.toml"),
    );
    files.insert(
        "game/engine/packages/living/schemas/scene/living.toml",
        include_str!("../../../../packages/living/schemas/scene/living.toml"),
    );
    files.insert(
        "game/flint.toml",
        format!("[project]\nschemas = [\"engine/schemas\"]\n\n[packages]\n{packages}"),
    );
    files.insert(
        "game/engine/packages/terrain/schemas/components/terrain.toml",
        include_str!("../../../../packages/terrain/schemas/components/terrain.toml"),
    );
    files.insert(
        "game/engine/packages/ocean/schemas/components/ocean.toml",
        include_str!("../../../../packages/ocean/schemas/components/ocean.toml"),
    );
    files.insert(
        "game/engine/packages/music/schemas/components/music_session.toml",
        include_str!("../../../../packages/music/schemas/components/music_session.toml"),
    );
    files.insert("game/music/probe.suite.toml", SUITE);
    files.insert("game/music/pad.wav", stem());
    files.insert(BAND_SCENE, BAND);
    files.insert("game/scenes/grove.scene.toml", GROVE);
    files.insert(SEA_SCENE, SEA);
    files.insert("game/scenes/grassy.scene.toml", GRASSY);
    files.insert(LANTERNS_SCENE, LANTERNS);
    files.insert("game/scripts/sketcher.rhai", SKETCHER);
    files.insert("game/scripts/keeper.rhai", KEEPER);
    Arc::new(files)
}

/// A scene whose script asks for one of pencil's looks (#2017).
const LANTERNS: &str = r#"
[scene]
name = "Lanterns"

[entities.sketcher]
[entities.sketcher.script]
source = "sketcher.rhai"
"#;

const LANTERNS_SCENE: &str = "game/scenes/lanterns.scene.toml";

const SKETCHER: &str = r#"
fn on_init() {
    set_look("graphite");
}
"#;

/// A hill whose terrain turns its grass on (#1896): the grass's keys
/// (`[provides] fields = ["terrain.grass.*"]`) on the terrain package's
/// component.
const GRASSY: &str = r#"
[scene]
name = "Hill"

[entities.hill]
[entities.hill.terrain]
width = 64.0
depth = 64.0
"grass.enabled" = true
"grass.density" = 8.0
"#;

const SCENE: &str = "game/scenes/grove.scene.toml";

/// The player brought up as `prepare` brings it: the one schema resolver,
/// the scene loaded with its registry, then the first scene entered.
fn play() -> PlayerApp {
    play_scene(SCENE)
}

/// [`play`] of another scene of the game.
fn play_scene(scene: &str) -> PlayerApp {
    let flags: &[&str] = &[];
    let (registry, dirs) =
        flint_schema::SchemaRegistry::resolve(Some(scene.as_ref()), flags).expect("schemas");
    let (world, file) = flint_scene::load_scene(scene, &registry).expect("the scene loads");
    let mut app = PlayerApp::new(world, scene.into(), false, None, None);
    app.apply_scene_settings(&file);
    app.set_schemas(registry, dirs);
    app.core.clock.frame_step = Some(0.25);
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    app.tick();
    app
}

/// What `run` logged at warn and above, each line without decoration.
fn warned<T>(run: impl FnOnce() -> T) -> (T, String) {
    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let log = Captured::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .with_level(false)
        .finish();
    let out = tracing::subscriber::with_default(subscriber, run);
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    (out, text)
}

/// What the keeper's script wrote down: `module_enabled("living")`.
fn living_enabled(app: &PlayerApp) -> Option<bool> {
    app.core.store.get("living").and_then(|v| v.as_bool())
}

/// The ticket's first box: the load summary of a scene with living props in
/// a project that lists no `living` says `unlisted-package` with the line
/// to add, once for both props, and never `unknown-component`.
#[test]
fn a_left_out_packages_component_is_unlisted_in_the_load_summary() {
    vfs::scoped(game(""), || {
        let (_app, log) = warned(play);
        let summary: Vec<&str> = log
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("[living] "))
            // The machine's, not the scene's: a CI runner has no sound card
            // (and, the audio package's manifest being in the game, says
            // so twice)
            .filter(|l| !l.starts_with("No audio device available"))
            .filter(|l| !l.starts_with("No sound yet"))
            .collect();
        assert_eq!(
            summary,
            [
                "game/scenes/grove.scene.toml: 1 error (the full list: flint validate \
                 game/scenes/grove.scene.toml)",
                "error[unlisted-package] entity 'birch' component 'living_prop': the component \
                 `living_prop` is the `living` package's, and [packages] doesn't list it (1 \
                 other entity too) (add `living = \"*\"` under [packages] in game/flint.toml)",
            ],
            "{log}"
        );
        assert!(!log.contains("unknown-component"), "{log}");
    });
}

/// The ticket's second box: there, `module_enabled("living")` is false, no
/// living subsystem runs, and one line names `[packages]` and what stands
/// still.
#[test]
fn a_build_with_living_runs_none_of_it_where_the_project_leaves_it_out() {
    // The living package's: a launcher without it has none to run
    if !crate::packages::registry().has("living") {
        return;
    }
    vfs::scoped(game(""), || {
        let (app, log) = warned(play);
        assert_eq!(living_enabled(&app), Some(false));
        assert!(!app.core.subsystems.names().contains(&"living"));
        assert!(!app.core.script.enabled_modules().contains(&"living"));
        assert!(
            flint_living::player::subsystem::props(&app.core.resources).is_empty(),
            "no prop grows"
        );
        let lines: Vec<&str> = log
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("[living] "))
            .collect();
        assert_eq!(
            lines,
            [
                "[living] [packages] in flint.toml leaves out `living`: the scene's living props, \
              [living] stand still (add `living = \"*\"` under [packages] in game/flint.toml)"
            ],
            "{log}"
        );
    });
}

/// The same game listing `living`: the subsystem and its module are back,
/// and nothing is called unlisted.
#[test]
fn listing_living_brings_it_back() {
    // The living package's: a launcher without it has none to run
    if !crate::packages::registry().has("living") {
        return;
    }
    vfs::scoped(game("living = \"*\"\n"), || {
        let (app, log) = warned(play);
        assert_eq!(living_enabled(&app), Some(true));
        assert!(app.core.subsystems.names().contains(&"living"));
        assert!(!log.contains("unlisted-package"), "{log}");
        assert!(!log.contains("leaves out"), "{log}");
    });
}

const GRASSY_SCENE: &str = "game/scenes/grassy.scene.toml";

/// #1896: a terrain that turns its grass on, in a project that writes
/// `grass = false`, hears it twice, as a left-out component does: the load
/// summary's `unlisted-package` (once for the family of keys), and the
/// grass's own line that its grass grows nowhere, each with the line to
/// delete.
#[test]
fn a_terrains_grass_left_out_is_said_at_the_load_and_by_the_grass() {
    vfs::scoped(game("grass = false\n"), || {
        let (_app, log) = warned(|| play_scene(GRASSY_SCENE));
        let unlisted: Vec<&str> = log
            .lines()
            .map(str::trim)
            .filter(|l| l.contains("unlisted-package"))
            .collect();
        assert_eq!(
            unlisted,
            [
                "error[unlisted-package] entity 'hill' terrain.grass.density: the field \
                 `terrain.grass.*` is the `grass` package's, and [packages] doesn't list it \
                 (remove `grass = false` from [packages] in game/flint.toml)"
            ],
            "{log}"
        );
        // The grass's line, where the run has the package to say it
        if crate::packages::registry().has("grass") {
            let said: Vec<&str> = log
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with("[grass] "))
                .collect();
            assert_eq!(
                said,
                [
                    "[grass] [packages] in flint.toml leaves out `grass`: the scene's \
                     terrain.grass.* grow no grass (remove `grass = false` from [packages] in \
                     game/flint.toml)"
                ],
                "{log}"
            );
        }
    });
}

/// The same hill with grass in: nothing is said of it.
#[test]
fn a_terrains_grass_listed_is_not_said() {
    vfs::scoped(game(""), || {
        let (_app, log) = warned(|| play_scene(GRASSY_SCENE));
        assert!(!log.contains("unlisted-package"), "{log}");
        assert!(!log.contains("[grass]"), "{log}");
    });
}

/// With no `[packages]` table every package is in, as before the key.
#[test]
fn no_packages_table_leaves_nothing_out() {
    // The living package's: a launcher without it has none to run
    if !crate::packages::registry().has("living") {
        return;
    }
    let mut files = (*game("")).clone();
    files.insert(
        "game/flint.toml",
        "[project]\nschemas = [\"engine/schemas\"]\n",
    );
    vfs::scoped(Arc::new(files), || {
        let (app, log) = warned(play);
        assert_eq!(living_enabled(&app), Some(true));
        assert!(!log.contains("unlisted-package"), "{log}");
    });
}

/// A band whose session has a chart (#1634): rhythm's `music_session.chart`
/// on music's component. The chart file isn't there: nothing here reads it
/// before a sound device starts the session.
const BAND: &str = r#"
[scene]
name = "Band"

[entities.band.music_session]
manifest = "music/probe.suite.toml"
chart = "music/probe.chart.toml"
"#;

const BAND_SCENE: &str = "game/scenes/band.scene.toml";

/// A one-bus suite at 8 kHz, its stem [`stem`].
const SUITE: &str = r#"
schema_version = 0
[suite]
id = "probe"
title = "Probe"
[audio]
sample_rate = 8000
[[tempo]]
sample = 0
bpm = 120.0
time_signature = [4, 4]
[[sections]]
name = "a"
start_sample = 0
[buses.pad]
file = "music/pad.wav"
"#;

/// Two seconds of quiet tone, 32-bit float stereo at 8 kHz.
fn stem() -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 8000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
    for _ in 0..2 * 8000 * 2 {
        writer.write_sample(0.1f32).unwrap();
    }
    writer.finalize().unwrap();
    bytes.into_inner()
}

/// Whether the run's launcher has music and rhythm both: a charted session
/// is judged only there.
fn judges_charts() -> bool {
    let registry = crate::packages::registry();
    registry.has("music") && registry.has("rhythm")
}

/// #1634's first box: a project that lists music and not rhythm plays the
/// charted session as music, judges nothing, and says once which line to
/// add, beside the load summary's `unlisted-package` (as `flint check`).
#[test]
fn a_chart_the_project_leaves_rhythm_out_of_plays_as_music() {
    if !judges_charts() {
        return;
    }
    vfs::scoped(game("music = \"*\"\n"), || {
        let (app, log) = warned(|| play_scene(BAND_SCENE));
        let names = app.core.subsystems.names();
        assert!(names.contains(&"music"), "{names:?} {log}");
        assert!(!names.contains(&"rhythm"), "{names:?} {log}");
        let said: Vec<&str> = log
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("[rhythm] "))
            .collect();
        assert_eq!(
            said,
            [
                "[rhythm] [packages] in flint.toml leaves out `rhythm`: the scene's \
                 music_session.chart isn't judged, and the suite plays as music (add `rhythm = \
                 \"*\"` under [packages] in game/flint.toml)"
            ],
            "{log}"
        );
        assert!(
            log.lines().any(|l| l.contains("error[unlisted-package]")
                && l.contains("`music_session.chart` is the `rhythm` package's")),
            "{log}"
        );
        // Not the build's line: this build has rhythm
        assert!(!log.contains("built without"), "{log}");
    });
}

/// #1634's second box: with rhythm listed the chart is judged, and nothing
/// is said of it.
#[test]
fn listing_rhythm_judges_the_chart() {
    if !judges_charts() {
        return;
    }
    vfs::scoped(game("music = \"*\"\nrhythm = \"*\"\n"), || {
        let (app, log) = warned(|| play_scene(BAND_SCENE));
        assert!(app.core.subsystems.names().contains(&"rhythm"), "{log}");
        assert!(!log.contains("[rhythm]"), "{log}");
        assert!(!log.contains("unlisted-package"), "{log}");
    });
}

/// ...and with no `[packages]` table, every package in, as before the key.
#[test]
fn with_no_packages_table_the_chart_is_judged() {
    if !judges_charts() {
        return;
    }
    let mut files = (*game("")).clone();
    files.insert(
        "game/flint.toml",
        "[project]\nschemas = [\"engine/schemas\"]\n",
    );
    vfs::scoped(Arc::new(files), || {
        let (app, log) = warned(|| play_scene(BAND_SCENE));
        assert!(app.core.subsystems.names().contains(&"rhythm"), "{log}");
        assert!(!log.contains("[rhythm]"), "{log}");
    });
}

/// A bay with a sea (#1837).
const SEA: &str = r#"
[scene]
name = "Bay"

[entities.sea.ocean]
amplitude = 0.8
"#;

const SEA_SCENE: &str = "game/scenes/bay.scene.toml";

/// Whether the scene's F3 panels hold the Ocean Debug panel.
fn has_ocean_panel(app: &PlayerApp) -> bool {
    app.debug_panels().iter().any(|p| p.name() == "Ocean Debug")
}

/// The Ocean Debug panel is the ocean package's (#1837): made at the
/// kernel's `ScenePanels` point for a scene with a sea, and none where
/// `[packages]` leaves the ocean out. (Its Save into the scene's file:
/// flint-ocean's `player::panel` tests.)
#[test]
fn the_ocean_debug_panel_comes_with_the_ocean_package_and_goes_without_it() {
    if crate::packages::lacks("debug-hud") || !crate::packages::registry().has("ocean") {
        return;
    }
    vfs::scoped(game(""), || {
        assert!(has_ocean_panel(&play_scene(SEA_SCENE)));
    });
    vfs::scoped(game("ocean = false\n"), || {
        let (app, _log) = warned(|| play_scene(SEA_SCENE));
        assert!(!has_ocean_panel(&app));
    });
}

/// #2017: a script's `set_look` of a look whose package `[packages]` leaves
/// out says which package it is, as `set_entity_style` does (#1917), not
/// that no file was found; listed (here by default, a standard package),
/// the look is drawn.
#[test]
fn set_look_of_a_left_out_packages_look_names_the_package() {
    if crate::packages::lacks("pencil") {
        return; // a launcher without pencil has no look of it to leave out
    }
    vfs::scoped(game("pencil = false\n"), || {
        let (app, log) = warned(|| play_scene(LANTERNS_SCENE));
        let line = log
            .lines()
            .find(|l| l.contains("set_look:"))
            .unwrap_or_else(|| panic!("no set_look line: {log}"));
        assert!(
            line.contains(
                "set_look: unknown look 'graphite' (the `pencil` package's look, and \
                 [packages] in flint.toml leaves it out); "
            ),
            "{line}"
        );
        assert!(
            line.contains("No file of that name either. Tried:"),
            "{line}"
        );
        assert!(!line.contains("Not built in, and no file"), "{line}");
        assert_eq!(app.current_look(), None, "drawn without it");
    });
    vfs::scoped(game(""), || {
        let (app, log) = warned(|| play_scene(LANTERNS_SCENE));
        assert!(!log.contains("set_look:"), "{log}");
        assert_eq!(app.current_look(), Some("graphite"));
    });
}

/// A crate over a floor, and a script that casts a ray down at the floor
/// (#1678).
const DROP: &str = r#"
[scene]
name = "Drop"

[entities.floor]
[entities.floor.transform]
position = [0, 0, 0]
[entities.floor.collider]
shape = "box"
size = [10.0, 1.0, 10.0]
[entities.floor.rigidbody]
body_type = "static"

[entities.crate]
[entities.crate.transform]
position = [0, 5, 0]
[entities.crate.collider]
shape = "box"
size = [1.0, 1.0, 1.0]
[entities.crate.rigidbody]
body_type = "dynamic"

[entities.caster]
[entities.caster.script]
source = "caster.rhai"
"#;

const DROP_SCENE: &str = "game/scenes/drop.scene.toml";

const CASTER: &str = r#"
fn on_update() {
    if !module_enabled("physics") {
        persist_set("cast", "no physics");
        return;
    }
    let hit = raycast(3.0, 10.0, 0.0, 0.0, -1.0, 0.0, 20.0);
    persist_set("cast", if hit == () { "missed" } else { "hit" });
}
"#;

/// [`game`] with [`DROP`]. Its components' schemas are in the engine's own
/// set, where they were before physics had a package, and `physics`'
/// manifest is there only when the engine knows the package.
fn drop_game(packages: &str, knows_physics: bool) -> Arc<MemorySource> {
    let mut files = (*game(packages)).clone();
    files.insert(
        "game/engine/schemas/components/collider.toml",
        include_str!("../../../../packages/physics/schemas/components/collider.toml"),
    );
    files.insert(
        "game/engine/schemas/components/rigidbody.toml",
        include_str!("../../../../packages/physics/schemas/components/rigidbody.toml"),
    );
    if knows_physics {
        files.insert(
            "game/engine/packages/physics/package.toml",
            include_str!("../../../../packages/physics/package.toml"),
        );
    }
    files.insert(DROP_SCENE, DROP);
    files.insert("game/scripts/caster.rhai", CASTER);
    Arc::new(files)
}

/// Play [`DROP`] for a little over two seconds: the crate's height at the
/// end, and what the script's ray found.
fn play_drop() -> (f32, Option<String>) {
    let mut app = play_scene(DROP_SCENE);
    for _ in 0..8 {
        app.tick();
    }
    let id = app.core.world.get_id("crate").expect("the crate");
    let y = app
        .core
        .world
        .view(id, flint_core::components::TRANSFORM)
        .vec3("position", [0.0; 3])[1];
    let cast = app.core.store.get("cast");
    (y, cast.and_then(|v| v.as_str().map(String::from)))
}

/// #1678: a project whose engine manifests predate a package (an older
/// subtree, played by a newer player) still runs it. Its `[packages]` could
/// not have named the package, so it doesn't leave it out.
#[test]
fn a_package_the_projects_manifests_do_not_know_runs() {
    // The physics package's: a launcher without it has none to run
    if !crate::packages::registry().has("physics") {
        return;
    }
    vfs::scoped(drop_game("procgen = false\n", false), || {
        let ((y, cast), log) = warned(play_drop);
        assert_eq!(cast.as_deref(), Some("hit"), "{log}");
        assert!(y < 2.0, "the crate fell to the floor, not {y}: {log}");
        assert!(!log.contains("leaves out `physics`"), "{log}");
    });
}

/// The same game with manifests that know physics and a list that leaves
/// it out: nothing falls, and the line says so.
#[test]
fn a_package_the_manifests_know_and_the_list_leaves_out_does_not_run() {
    if !crate::packages::registry().has("physics") {
        return;
    }
    vfs::scoped(drop_game("physics = false\n", true), || {
        let ((y, cast), log) = warned(play_drop);
        assert_eq!(cast.as_deref(), Some("no physics"), "{log}");
        assert_eq!(y, 5.0, "{log}");
        assert!(log.contains("leaves out `physics`"), "{log}");
    });
}
