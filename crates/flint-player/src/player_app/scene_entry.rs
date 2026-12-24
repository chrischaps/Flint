//! The one scene bring-up (#723). Startup and every scene transition bring
//! the current scene up through [`PlayerApp::enter_scene`], so what the
//! first scene gets, the tenth gets too.
//!
//! The scene's settings were taken from its file by `apply_scene_settings`
//! first. Each subsystem here is set from them as a whole: a block the
//! scene doesn't author means the defaults (no skybox, the renderer's
//! default post-processing, the project's input config, a fresh camera),
//! never what the last scene left. What tears the last scene down is
//! `teardown_current_scene` in `transition.rs`.

use super::scene_loading::{build_model_load_config, load_scripts_from_world};
use super::PlayerApp;
use anyhow::Result;
use flint_core::frame_notes::{self, NoteKind};
use flint_core::load_report::{self, Stage};
use flint_core::vfs;
use flint_package::surfaces::{SurfaceMesh, Surfaces};
use flint_render::model_loader;
use flint_render::{Camera, SceneRenderer};
use flint_runtime::RuntimeSystem;

/// How the scene is reached. The bring-up is the same; these say what
/// happens once per run and what only a scene change has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SceneEntry {
    /// The first scene: the window, renderer and egui were just made. The
    /// text measurer is installed and the save file read, once.
    Start,
    /// A transition: the last scene was torn down. Scripts hear
    /// `on_scene_enter` after their `on_init`.
    Transition,
}

impl PlayerApp {
    /// Bring the current scene (`self.core.world`, `self.core.scene_path` and the
    /// settings `apply_scene_settings` took) up: input bindings, camera,
    /// fonts, the renderer's share (models, lights, skybox, post-processing,
    /// terrain), the debug panels, then physics, audio,
    /// animation, the subsystems (the particles package first) and scripts,
    /// in that order.
    ///
    /// An error is a startup failure (physics would not initialize); at a
    /// transition the same failure is logged and the scene plays on.
    pub(super) fn enter_scene(&mut self, entry: SceneEntry) -> Result<()> {
        flint_core::scope!("enter_scene");
        // Which project the scene is in, before anything is searched for
        self.refresh_project();
        // ...and which packages its `[packages]` lets in, as its schema
        // directories were named: a left-out one's props, panels,
        // subsystems and modules stay out of this scene (#1528)
        self.core.packages = self.schema_dirs.packages.clone();

        // The scene's `[scene] input_config`, else the project's, under the
        // player's own rebinds and the CLI's
        self.configure_input_bindings()
            .unwrap_or_else(|e| tracing::warn!("Input config load error: {e:#}"));

        // A fresh camera, then the scene's `[camera]` over it
        self.reset_camera();

        // Project fonts may differ when the scene lives in another project
        load_report::timed(Stage::Hud, String::new, || {
            self.refresh_project_fonts();
            if entry == SceneEntry::Start {
                self.install_text_measurer();
            }
        });

        // What a package reads of the scene before the renderer expands a
        // model of several nodes and its parent loses its `model`: physics'
        // mesh colliders (#729, #1617)
        self.read_scene_for_packages(None);
        // The surfaces the renderer builds below (splines, terrains), for
        // the physics package's builder; none the last scene's
        self.core.resources.insert(Surfaces::default());

        self.stage_scene_in_renderer();
        // Every look the scene can see, read once (#2032): F4's picker
        // takes the list and `list_looks()` its names, so the two agree and
        // a load report's `looks` row counts one read. Read afresh at each
        // entry, so a look file added since the last scene is in both.
        let looks = self.scene_looks();
        let look_names = looks.iter().map(|look| look.name.clone()).collect();
        // The run's debug HUD makes the scene's panels (#1559): the HUD's
        // time in a load report, like the fonts' (#1520: unnamed, they were
        // 3-13 ms of a transition's 30, and the report's test went red)
        load_report::timed(Stage::Hud, String::new, || {
            self.create_scene_debug_panels(looks);
        });
        self.apply_camera_tuning();

        if entry == SceneEntry::Start {
            // The saved store (where: persist.rs) before any script's
            // on_init, so persist_get sees last session's values. After the
            // input config, whose game_id names the save folder of a game
            // with no `[project] id`. A transition keeps the store.
            self.load_persistent_store();
            // The player's own bus volumes (#1217), before the scene's
            // sounds load and its scripts start, so the first note and
            // on_init both have them. Placed by the same id as the saves.
            self.load_user_audio();
            // The debug panels' opacity, as the last run left it (#2300)
            self.load_panel_opacity();
        }

        self.start_scene_systems(entry, look_names)?;
        // The subsystems this scene uses, each told it is up
        self.subsystems_enter_scene();
        // A `[debug_keys]` name nothing has, or two actions on one key (#717)
        self.say_debug_key_config();
        // One line for what loaded and what went wrong (the line above's
        // warnings included), and one for the controls this scene binds (#716)
        self.say_loaded();
        self.say_controls();
        // A scene whose scripts capture sprites gets the copy's pass now,
        // not on the frame of its first capture (#2354)
        self.prepare_sprite_captures();
        // A scene that opens already running (#1760): its prewarm's frames,
        // inside the bring-up, so a load report counts them as the load's
        self.prewarm_scene(entry);
        // The load report's bring-up ends here; the first frame is next (#1092)
        self.load_brought_up();

        // On Android the cursor always counts as captured, so touch input
        // flows without a click-to-capture gate; elsewhere a player who
        // looks with the mouse captures it.
        #[cfg(target_os = "android")]
        {
            self.focus.cursor_captured = true;
        }
        #[cfg(not(target_os = "android"))]
        if self.core.player_view().mouse_look && !self.focus.cursor_captured {
            self.capture_cursor();
        }
        Ok(())
    }

    /// The camera a scene starts with: the defaults at the window's aspect,
    /// with the scene's `[camera]` over them. A scene with no `[camera]`
    /// does not inherit an orthographic camera or a field of view from the
    /// last one.
    fn reset_camera(&mut self) {
        let aspect = self.camera.aspect;
        self.camera = Camera::new();
        self.camera.aspect = aspect;
        self.camera.fov = 70.0; // Slightly wider FOV for first-person
        self.apply_camera_def();
    }

    /// Run [`stage_scene`](Self::stage_scene) on the renderer, when there
    /// is one (a headless test has none). The renderer and its context are
    /// taken off `self` for the call and put back.
    fn stage_scene_in_renderer(&mut self) {
        // What spawns from here on is late, and its models load on their
        // own (#1107); what the staging spawns is the scene's
        self.late_models.enter_scene(&self.core.world);
        let context = self.render_context.take();
        let mut renderer = self.scene_renderer.take();
        let gpu = context.as_ref().map(|c| (&c.device, &c.queue));
        let gpu = gpu.or(self.windowless_gpu().map(|g| (&g.device, &g.queue)));
        match (renderer.as_mut(), gpu) {
            (Some(renderer), Some((device, queue))) => self.stage_scene(renderer, device, queue),
            _ => {
                // Nothing is drawn, but the scene is still stood on (#1343):
                // the ground its packages would have bound, made with no GPU
                // and its scatter's trunks (#1825), which the reader spawns
                let scope = self.kept_asset_scope();
                let ground = crate::packages::registry().read_ground(
                    self.core.packages.as_ref(),
                    &mut flint_package::bind::GroundCtx {
                        world: &mut self.core.world,
                        scope: &scope,
                        // The scene's camera (#1889): the tiles near it
                        focus: Some(self.camera.position.to_array()),
                    },
                );
                self.core.keep_scene_ground(ground);
                // ...on the meshes swept along its splines (#1651): the
                // triangles the renderer would draw, swept with no GPU, and
                // the paths' `spline_data` the script spline functions read
                let splines = flint_geometry::scene_sweep::sweep_scene_splines(
                    &self.core.scene_path,
                    &self.core.project,
                    &mut self.core.world,
                    None,
                );
                self.keep_spline_surfaces(splines.colliders());
                // ...and on its made meshes (#1769): the triangles its
                // `mesh` and `convex` colliders name, made with no GPU
                let config = build_model_load_config(
                    &self.core.project,
                    &self.core.scene_path,
                    &self.core.world,
                    self.assets.of(&self.core.project),
                );
                self.core.make_collider_meshes(&config, None);
            }
        }
        self.render_context = context;
        self.scene_renderer = renderer;
        self.late_models.skip_to(&self.core.world);
    }

    /// Each swept spline mesh's collider a surface for the physics
    /// package's builder (#1617), drawn or not (#1651).
    fn keep_spline_surfaces(
        &mut self,
        colliders: Vec<flint_geometry::scene_sweep::SplineCollider>,
    ) {
        let surfaces = self.core.resources.get_or_insert_with(Surfaces::default);
        for c in colliders {
            surfaces.meshes.push(SurfaceMesh {
                entity: c.entity,
                vertices: c.vertices,
                triangles: c.triangles,
                solid: c.solid,
                friction: c.friction,
                restitution: c.restitution,
            });
        }
    }

    /// Hand the renderer the render features and view composer of the
    /// packages the scene's `[packages]` lets in (#1801), when they aren't
    /// the ones it has: a transition into a project with another list. The
    /// first scene's were made with the renderer. A feature kept across the
    /// swap keeps its quality keys' values. A renderer the player didn't
    /// make (a test's) is left as it is.
    fn fit_render_features(&mut self, renderer: &mut SceneRenderer, device: &wgpu::Device) {
        let run = crate::packages::registry().render_features();
        let packages = self.core.packages.as_ref();
        let made = run.made_for(packages);
        if self.render_features.as_ref().is_none_or(|had| *had == made) {
            return;
        }
        renderer.set_features(
            device,
            run.make("player", packages),
            run.composer("player", packages),
        );
        self.render_features = Some(made);
        tracing::info!(
            target: "player",
            "render features for this scene's packages: {}{}",
            renderer.feature_names().collect::<Vec<_>>().join(", "),
            if renderer.has_view_composer() {
                " and the view composer"
            } else {
                ""
            }
        );
        // The settings keep each key the new set still has
        let mut features = renderer.quality().features.clone();
        for (key, value) in std::mem::take(&mut self.quality.settings.features) {
            if let Some(slot) = features.get_mut(&key) {
                *slot = value;
            }
        }
        let asked = flint_core::quality::QualitySettings {
            render_scale: renderer.render_scale(),
            features,
            ..self.quality.settings.clone()
        };
        self.quality.settings.features = renderer.set_quality(device, &asked).features;
        self.core
            .script
            .set_quality_state(self.quality.settings.clone());
    }

    /// The renderer's share of a scene: procgen and models, splines, the
    /// lighting levers, the skybox, post-processing and terrain, each set
    /// from the scene's settings.
    pub(super) fn stage_scene(
        &mut self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        // The render features of the packages this scene's project lets in,
        // before the bind binds them (#1801)
        self.fit_render_features(renderer, device);
        // The scene, bound (#739): its project and folder, which the
        // renderer's styles find palettes, glyph sets and papers from (ADR
        // 0114); no style history, bones or levers of the last scene; and
        // its terrain and grass; its archetypes' placeholder boxes, from the
        // registry its world was made with (#751)
        let schemas = self
            .schemas
            .held_or_read(&self.schema_dirs.dirs, self.schema_dirs.packages.as_ref());
        let binding = self
            .scene_binding
            .take()
            .unwrap_or_else(|| {
                flint_render::SceneBinding::over(self.kept_asset_scope(), &self.core.styles)
            })
            .with_archetypes(&schemas);
        let mut bound = renderer.bind_scene(device, queue, &self.core.world, &binding);
        // The packages' share of the bind (#1623): the terrain's chunks, and
        // what grows on the ground (the grass package's, #1742), which the renderer built in `bind_scene` until #1615, before
        // the models as it was, and the ground it hands back
        let ground = crate::packages::registry().bind_scene(
            self.core.packages.as_ref(),
            &mut flint_package::bind::BindCtx {
                gpu: flint_package::assets::Gpu {
                    renderer: &mut *renderer,
                    device,
                    queue,
                },
                world: &mut self.core.world,
                bound: &mut bound,
                // The scene's camera (#1889): the tiles near it
                focus: Some(self.camera.position.to_array()),
            },
        );
        // The core's registry is the scene's (#742), and a game style an
        // extension added since the binding was made is in it
        renderer.set_styles(self.core.styles.clone());

        let mut config = build_model_load_config(
            &self.core.project,
            &self.core.scene_path,
            &self.core.world,
            self.assets.of(&self.core.project),
        );
        super::scene_loading::say_makers_asked(&mut config, !self.core.asset_makers().is_empty());

        // The asset makers before the model loader: catalog > procgen >
        // file (#32). A run with none (#754, #1557) says what it won't make.
        self.core.make_scene_assets(
            flint_package::assets::Gpu {
                renderer: &mut *renderer,
                device,
                queue,
            },
            &self.scene.tables,
            &config,
            self.launch.procgen_mode,
            true,
        );

        let load_result = model_loader::load_models_from_world(
            &mut self.core.world,
            renderer,
            device,
            queue,
            &config,
        );
        self.late_models.remember_expanded(&load_result);
        // The skeletons and clips the models brought, for the scene's
        // subsystems' builders (the animation package's, #1620)
        self.scene_models = Some(load_result);

        // Meshes swept along the scene's splines (#750), each with its
        // collider unless it says `collider = false`
        let splines = flint_render::load_scene_splines(
            &self.core.scene_path,
            &mut self.core.world,
            renderer,
            device,
            queue,
        );
        self.keep_spline_surfaces(splines.colliders);
        // The scene's draws, read once its models and splines are in (#739:
        // the frame's own inputs replace these at its first sync)
        renderer.prepare(
            device,
            queue,
            &self.core.world,
            &flint_render::FrameInputs {
                time: self.core.clock.total_time,
                look_time: self.launch.style_time.map(f64::from),
                ..Default::default()
            },
        );

        // The scene's first frame has no past (`bind_scene` started styles'
        // history over, #277), and its first camera is no cut from the last
        // scene's
        self.style.camera_cut.forget();

        // Skybox: none unless the scene names one. A path found by the
        // project's one search (`AssetKind::Files`); a miss is warned about
        // with every path tried
        renderer.clear_skybox();
        if let Some(skybox_rel) = &self.scene.skybox_path {
            let scene_dir = self.scene_dir();
            let skybox_path = self
                .core
                .project
                .resolve(
                    flint_core::project::AssetKind::Files,
                    skybox_rel,
                    &scene_dir,
                )
                .unwrap_or_else(|not_found| {
                    tracing::warn!("skybox: {not_found}");
                    scene_dir.join(skybox_rel)
                });
            if vfs::exists(&skybox_path) {
                renderer.load_skybox(device, queue, &skybox_path);
            }
        }

        // Post-processing: the scene's `[post_process]` with --style over
        // it, or the defaults, replacing whatever was set (scripts' sticky
        // overrides included)
        renderer.set_post_process_config(self.scene_post_config());
        renderer.ensure_style_resources(device);
        renderer.ensure_fxaa_resources(device);
        // What a later frame would build on the frame it first shows:
        // the stage draws, `preload_looks`, `preload_styles` (#1159)
        self.preload_scene_styles(renderer, device);
        // The view composer's share of the scene (ADR 0141 section 13, the
        // panels package's [panels]), replacing the last scene's views
        renderer.bind_scene_views(
            &self.scene.tables,
            &self.core.scene_path,
            self.scene.post_process.as_ref(),
        );

        self.core.keep_scene_ground(ground);
    }

    /// Physics, audio, animation, particles and scripts, in that order. The
    /// scene's music is a subsystem, started on this audio when the
    /// subsystems hear the scene loaded, before the scripts' first frame.
    fn start_scene_systems(&mut self, entry: SceneEntry, looks: Vec<String>) -> Result<()> {
        // Who the scene is played as starts over: a controller's builder
        // says it below (the first-person package's, #1618), before the
        // cursor and the controls line at the end of the entry and
        // `on_init`'s interactables read it (ADR 0138, #1614). The scene's
        // bodies are the physics package's builder's too. Each system's
        // start is a frame note (#1092): a transition's hitch names them,
        // and a load report times them
        self.core.enter_player_view();

        // The scene's sounds load as the audio package's subsystem is
        // built, below (#1619)

        // The animation's load is the animation package's builder now
        // (#1620), and the particles' (`particles/*.particles.toml` first, so
        // `particle_effect` components resolve on the first sync) the
        // particles package's (#1622), with the scene's subsystems below:
        // the project as it stands for them
        self.refresh_project();

        // The subsystems this scene uses, and the script modules they own
        // (#698), before the scripts that may call them load
        self.subsystems_build(entry);

        // Scripts: on_init with the state machine and the persistent store
        // in reach, then, at a transition, on_scene_enter
        load_scripts_from_world(
            &self.core.project,
            &self.core.scene_path,
            &mut self.core.script,
        );
        // A playtest's own checks (#1192), on entities of their own
        self.attach_test_scripts();
        self.core
            .script
            .set_current_scene(&self.core.scene_path, &self.core.project);
        // The registry the scene was made with, which a prefab a script
        // spawns is made with too (#2347)
        let schemas = self
            .schemas
            .held_or_read(&self.schema_dirs.dirs, self.schema_dirs.packages.as_ref());
        self.core.script.set_schemas(schemas);
        // The looks the scene can see (read once, above) and the one it
        // draws with, for on_init's list_looks() and get_look() (#497)
        self.publish_looks(looks);
        {
            let _init = frame_notes::begin(NoteKind::ScriptInit, String::new);
            let _state_scope = self.core.script.state_scope(
                &mut self.core.state_machine,
                &mut self.core.store,
                &self.core.resources,
            );
            self.core
                .script
                .initialize(&mut self.core.world)
                .unwrap_or_else(|e| tracing::warn!("Script init failed: {:?}", e));
            if entry == SceneEntry::Transition {
                self.core.script.call_scene_enters(&mut self.core.world);
            }
        }
        // A script's own controller said who its player is (#1667): the
        // cursor and the controls line, at the end of the entry, read it
        self.core.settle_player();
        Ok(())
    }
}
