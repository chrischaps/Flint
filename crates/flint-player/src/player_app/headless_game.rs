//! The game with no window (#8, #725): what `flint render` steps, so a
//! capture at a game time shows what the player shows at it.
//!
//! A [`HeadlessGame`] is a [`GameCore`] and a capture's part in its frame.
//! A step is [`game_core::step`], the player's own frame order, run with a
//! capture as its host ([`CaptureFrame`]): the same stages and subsystems
//! (every scene subsystem the player's files build, from the same generated
//! list, and an expression timeline), the same scripts, and their commands
//! through the same dispatcher. What differs is
//! the host's: the clock is the caller's fixed step, there is no window, no
//! sound and no physics, and animation (`--anim-time`) and particles step on
//! fixed steps of their own.
//!
//! It is deterministic: `random()` is a seeded sequence
//! ([`ScriptSystem::make_deterministic`](flint_script::ScriptSystem::make_deterministic)),
//! scripts run in the order of their entities' names, there is no input,
//! and living props make every pose a step asks for at once, off the frame
//! budget. Same scene, same timeline, same pixels.
//!
//! What a capture can't do is [`PRESENTATION_ONLY`], refused before the
//! dispatcher sees it; a test holds every command to being done headless
//! or on that list. Of those, sound and the window's pointer and touch have
//! nothing to show and are dropped quietly; the rest is named once in
//! [`HeadlessGame::notes`], so a review of the capture knows what it isn't
//! showing. So is a scene subsystem that is the window's alone
//! ([`Subsystem::presentation_only`](super::subsystem::Subsystem::presentation_only)).

use std::collections::BTreeSet;

use flint_core::project::Project;
use flint_core::quality::QualitySettings;
use flint_ecs::FlintWorld;
use flint_render::{Camera, FrameInputs, PostProcessConfig, SceneRenderer};
use flint_runtime::{InputState, RuntimeSystem};
use flint_script::context::ScriptCommand;
use flint_script::{PostProcessOverrides, ScriptHost};

use super::expression_feed::{ExpressionFeed, ExpressionSubsystem, ExpressionTimeline};
use super::game_core::{self, FrameHost, GameCore, Lent};
use super::style_commands::SceneStyles;
use super::subsystem::{FrameCtx, SceneCtx};
use super::SceneSettings;

/// The seed of `random()` in a headless run. One fixed value, so that every
/// render of a scene draws the same numbers.
pub const SCRIPT_SEED: u64 = 0x5EED_0F08;

/// A command a headless capture doesn't do, and why.
#[derive(Debug, Clone, Copy)]
pub struct Skipped {
    /// The script function, as [`ScriptHost::unsupported`] names it.
    pub command: &'static str,
    /// Why a capture can't. `None`: nothing in a picture shows it, so it is
    /// dropped without a note.
    pub why: Option<&'static str>,
}

const fn quiet(command: &'static str) -> Skipped {
    Skipped { command, why: None }
}

const fn noted(command: &'static str, why: &'static str) -> Skipped {
    Skipped {
        command,
        why: Some(why),
    }
}

/// The commands a headless capture leaves to the player: sound, the window's
/// pointer and touch, the clock, files, the A/B view, other scenes, quitting
/// and physics. Every other command is applied headless; a test
/// (`headless_host_tests.rs`) fails on a command that is neither.
pub const PRESENTATION_ONLY: &[Skipped] = &[
    quiet("play_sound"),
    quiet("play_sound_at"),
    quiet("play_sound_on"),
    quiet("set_sound_position"),
    quiet("stop_sound"),
    quiet("stop_sounds"),
    quiet("stop_sound_group"),
    quiet("set_sound_volume"),
    quiet("set_sound_pitch"),
    quiet("set_bus_volume"),
    quiet("set_user_bus_volume"),
    quiet("set_bus_lowpass"),
    quiet("set_bus_reverb"),
    quiet("set_bus_echo"),
    quiet("set_audio_lowpass"),
    quiet("play_audio"),
    quiet("stop_audio"),
    quiet("set_touch_controls"),
    quiet("tilt_recenter"),
    quiet("set_cursor_captured"),
    quiet("rumble"),
    // A capture builds what it draws before it draws it: no frame to keep
    // from stopping
    quiet("prepare_look"),
    // A capture loads no models after the scene's: nothing to read ahead
    quiet("preload_prefab"),
    noted(
        "set_time_scale",
        "the capture's clock is its own fixed step",
    ),
    noted(
        "set_camera_cut_detection",
        "a capture has no camera-cut detection to switch",
    ),
    noted(
        "show_debug_view",
        "a still draws a package's view with --debug-mode <view>",
    ),
    noted("save_living_preset", "a capture writes no files"),
    noted("commit_living", "a capture writes no files"),
    noted("compare_living", "the A/B view is the player's window"),
    noted("flip_living", "the A/B view is the player's window"),
    noted("split_living", "the A/B view is the player's window"),
    noted(
        "stop_comparing_living",
        "the A/B view is the player's window",
    ),
    noted("load_scene", "a capture draws the one scene it loaded"),
    noted("reload_scene", "a capture draws the one scene it loaded"),
    noted("load_chunk", "a capture draws the scene as it loaded"),
    noted("unload_chunk", "a capture draws the scene as it loaded"),
    noted("quit_game", "a capture ends at its last frame"),
    noted(
        "save_screenshot",
        "a capture's picture is its --output; the player keeps the player's",
    ),
    noted(
        "capture_to_sprite",
        "a capture draws one frame; a sprite is the next frame's",
    ),
    noted("forget_sprite", "a capture keeps no captured sprites"),
    noted("set_velocity_2d", "physics doesn't step in a capture"),
    noted("set_velocity", "physics doesn't step in a capture"),
    noted("set_angular_velocity", "physics doesn't step in a capture"),
    noted("apply_impulse", "physics doesn't step in a capture"),
    noted("apply_force", "physics doesn't step in a capture"),
    noted("apply_torque_impulse", "physics doesn't step in a capture"),
    noted("apply_torque", "physics doesn't step in a capture"),
    noted("set_gravity", "physics doesn't step in a capture"),
];

/// What a capture asks of its scene's subsystems (#1252), handed to each
/// file's `for_scene` as [`SceneCtx::capture`]: a builder that builds
/// otherwise in a capture reads it, and one that doesn't never looks. A
/// package's own capture inputs (living's wooze field) go in the
/// [`resources`](HeadlessGame::resources_mut) before, which its render
/// part puts there (#1558).
#[derive(Debug, Default)]
pub struct CaptureStart {
    /// A capture of a moment, which draws shallow wooze.
    pub moment: bool,
    /// Whether the scene's scripts run: the music and the declared fields
    /// are only the scripts' to read, and are built only for them.
    pub scripts: bool,
}

/// What the scripts have asked of the picture so far.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptLook {
    /// The `[post_process]` keys scripts set (`set_post`, #853), fog
    /// colour among them.
    pub post: PostProcessOverrides,
    /// The render mode of the last step: shown only while asked for.
    pub render_mode: Option<(u32, f32)>,
    pub mode_params: Option<[f32; 4]>,
}

/// One scene's game, stepped on a clock someone else keeps.
pub struct HeadlessGame {
    /// The subsystems' own files reach it for what a capture reads of them
    /// (the grove's blends, the wooze field's clock).
    pub(super) core: GameCore,
    /// What the scene's file says, as the subsystems' builders read it: its
    /// tables (the rest is the player's window and stays the default).
    scene: SceneSettings,
    /// Nobody presses anything in a capture.
    input: InputState,
    screen: (f32, f32),
    /// The scene's post-processing as it loaded, for `reset_post_style`.
    authored: PostProcessConfig,
    /// `--anim-time` (#307), stepped where the player's animation is: the
    /// animation package's (`flint_animation::player::HeadlessAnimation`),
    /// which the command makes (#1620).
    animation: Option<Box<dyn flint_package::CapturePose>>,
    /// What the scripts asked for and didn't get, once each.
    notes: BTreeSet<String>,
    /// The commands of [`PRESENTATION_ONLY`] the scripts asked for.
    skipped: BTreeSet<&'static str>,
    /// Post-processing as the scripts last left it. The renderer's config is
    /// sticky in the player, so only the last write of each value matters.
    look: ScriptLook,
    /// Every `set_look` / `clear_look` since the stage last asked, in the
    /// order asked: a fade starts from the look an earlier one left (#1157).
    look_requests: Vec<LookRequest>,
    /// What a debug key would say (#367): nobody presses one in a capture.
    key_note: super::key_note::KeyNote,
    /// What scripts are told the capture draws at (`--pixels-per-point`).
    pixels_per_point: f32,
    /// The last step's HUD (#731): what `on_draw_ui` drew and the UI
    /// documents, for a capture to paint ([`HeadlessHud`](super::headless_hud::HeadlessHud)).
    hud: Vec<flint_script::context::DrawItem>,
    /// The last step's screen field (#859), for the capture's frame inputs.
    style_field: flint_core::style_field::StyleField,
}

impl HeadlessGame {
    /// The styles the capture draws with (#742), the registry its scene's
    /// `[post_process]` was read against: what scripts' style commands
    /// name. Set it before [`start_scripts`](Self::start_scripts).
    pub fn set_styles(&mut self, styles: flint_render::stylize::StyleRegistry) {
        self.core.styles = styles;
    }

    /// The scene's water and ambient as its `[environment]` says them
    /// (#2317), for its scripts' `get_water()` and `get_ambient()`: the
    /// renderer is bound with the same. Before
    /// [`start_scripts`](Self::start_scripts).
    pub fn set_scene_environment(&mut self, env: Option<&flint_scene::EnvironmentDef>) {
        self.core.script.set_scene_environment(env);
    }

    /// The game of `world`, the scene at `scene_path` in `project`, with
    /// nothing started.
    pub fn new(world: FlintWorld, scene_path: &str, project: Project) -> Self {
        let mut core = GameCore::new(world, scene_path.to_string(), project);
        core.script.make_deterministic(SCRIPT_SEED);
        Self {
            core,
            scene: SceneSettings::default(),
            input: InputState::new(),
            screen: (1.0, 1.0),
            authored: PostProcessConfig::default(),
            animation: None,
            notes: BTreeSet::new(),
            skipped: BTreeSet::new(),
            look: ScriptLook::default(),
            look_requests: Vec::new(),
            key_note: Default::default(),
            pixels_per_point: 1.0,
            hud: Vec::new(),
            style_field: Default::default(),
        }
    }

    /// The packages the project's `[packages]` lets in (#1528, #1578), as
    /// the scene's schema registry was read under them
    /// (`SchemaRegistry::packages`): a package it leaves out makes no asset
    /// and builds no subsystem in the capture, as in the player. Set it
    /// before [`make_assets`](Self::make_assets) and
    /// [`start_subsystems`](Self::start_subsystems). `None`, the default:
    /// every package this build has is in.
    pub fn set_packages(&mut self, packages: Option<flint_core::package::InUse>) {
        self.core.packages = packages;
    }

    /// The registry the scene was made with: a prefab a script spawns
    /// (`spawn_prefab`, #2347) takes its archetype and schema defaults from
    /// it, as the scene's own entities did. Set it before
    /// [`start_scripts`](Self::start_scripts); without it a spawned
    /// prefab's entities hold only what their files write.
    pub fn set_schemas(&mut self, schemas: std::sync::Arc<flint_schema::SchemaRegistry>) {
        self.core.script.set_schemas(schemas);
    }

    /// What the last step's HUD draws: `on_draw_ui`'s draw calls, then the
    /// UI documents, in points. Empty before the first step.
    pub fn hud(&self) -> &[flint_script::context::DrawItem] {
        &self.hud
    }

    /// Lay text out for scripts and UI documents as the capture's HUD
    /// painter draws it ([`HeadlessHud::measurer`](super::headless_hud::HeadlessHud::measurer)).
    pub fn set_text_measurer(&mut self, measurer: flint_script::context::TextMeasurer) {
        self.core.script.set_text_measurer(Some(measurer));
    }

    /// The loaded UI documents (#731), to show an element or give one focus
    /// before a capture, as a player's input would.
    pub fn with_ui<R>(&mut self, f: impl FnOnce(&mut flint_script::ui::UiSystem) -> R) -> R {
        self.core.script.with_ui(f)
    }

    pub fn world(&self) -> &FlintWorld {
        &self.core.world
    }

    pub fn world_mut(&mut self) -> &mut FlintWorld {
        &mut self.core.world
    }

    /// Game seconds so far.
    pub fn clock(&self) -> f64 {
        self.core.clock.total_time
    }

    /// The look the capture draws with before any script asks for another
    /// (#497): the scene's own, the `--look` over it, or a `look=` sweep's
    /// column. Scripts' `get_look()` reads it, from `on_init` on, so call it
    /// before [`start_scripts`](Self::start_scripts).
    pub fn set_scene_look(&mut self, look: Option<&str>) {
        self.core.script.set_current_look(look);
    }

    /// The scene's project and folder, which its looks are searched from.
    fn asset_scope(&self) -> flint_core::project::AssetScope {
        let scene = std::path::Path::new(&self.core.scene_path);
        let dir = scene.parent().filter(|p| !p.as_os_str().is_empty());
        flint_core::project::AssetScope::new(
            self.core.project.clone(),
            dir.unwrap_or_else(|| std::path::Path::new(".")),
        )
    }

    /// Make the scene's made assets as the player does at load (#1557),
    /// before the model loader, every one at once (procgen's specs, and
    /// with the living package every living prop's lineage built and ring
    /// full, from the scene's `[living]` in `tables`, the scene file's
    /// top-level tables as settled). A run with no asset maker makes
    /// nothing, and every name is a file; so does one whose makers'
    /// packages [`set_packages`](Self::set_packages) leaves out (#1578).
    pub fn make_assets(
        &mut self,
        tables: &toml::Table,
        renderer: &mut flint_render::SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        config: &flint_render::model_loader::ModelLoadConfig,
    ) {
        self.core.make_scene_assets(
            flint_package::assets::Gpu {
                renderer,
                device,
                queue,
            },
            tables,
            config,
            flint_package::assets::MakeMode::Immediate,
            false,
        );
    }

    /// The ground the capture's bind made (#1623: the terrain package's
    /// scene binder hands it back), kept as the player keeps it (#1731), so
    /// the terrain's subsystem gives the scripts the ground and
    /// `terrain_height` reads what the player reads. Call it before
    /// [`start_subsystems`](Self::start_subsystems), which builds them.
    pub fn keep_scene_ground(&mut self, ground: Option<flint_geometry::ground::SceneGround>) {
        self.core.keep_scene_ground(ground);
    }

    /// The run's resources (ADR 0137 decision 2): what a package's render
    /// part reads and leaves for its subsystem (living's props, the
    /// capture's wooze field, #1558).
    pub fn resources_mut(&mut self) -> &mut flint_package::Resources {
        &mut self.core.resources
    }

    /// The capture's subsystems, resources and world, for a package's CLI
    /// side to find its own subsystem in (#1558).
    pub fn capture_game(&self) -> flint_package::CaptureGame<'_> {
        flint_package::CaptureGame {
            subsystems: self.core.subsystems.as_slice(),
            resources: &self.core.resources,
            world: &self.core.world,
        }
    }

    /// [`capture_game`](Self::capture_game), to change.
    pub fn capture_game_mut(&mut self) -> flint_package::CaptureGameMut<'_> {
        flint_package::CaptureGameMut {
            subsystems: self.core.subsystems.as_mut_slice(),
            resources: &mut self.core.resources,
        }
    }

    /// Build the scene's subsystems as the player does at its entry (#1252):
    /// every file in `player_app/subsystems/`, from the same generated list,
    /// each only if the scene uses it, with the modules they own enabled.
    /// `tables` are the scene file's top-level tables as written
    /// (`SceneFile::scene_tables`); `start` what the capture asks of them.
    /// A subsystem that is the window's alone is left out and named once in
    /// [`notes`](Self::notes). Call it once, before the models load (a grove
    /// is posed by its first frame) and before
    /// [`start_scripts`](Self::start_scripts), whose `on_init` may call the
    /// modules.
    pub fn start_subsystems(&mut self, tables: toml::Table, start: CaptureStart) {
        self.scene.tables = tables;
        let core = &mut self.core;
        let capture = flint_package::Capture {
            moment: start.moment,
            scripts: start.scripts,
        };
        let built = super::subsystem::build_for_scene(&mut SceneCtx {
            world: &mut core.world,
            scene_path: &core.scene_path,
            tables: &self.scene.tables,
            project: &core.project,
            styles: &core.styles,
            post: self.scene.post_process.as_ref(),
            script: &mut core.script,
            renderer: None,
            gpu: None,
            pads: None,
            capture: Some(&capture),
            packages: core.packages.as_ref(),
            model_config: None,
            // A capture's animation is its own (`CapturePose`, #307)
            models: None,
            resources: &mut core.resources,
            // A capture loads no sounds
            preload_audio: false,
            registry: crate::packages::registry(),
        });
        let mut left_out = Vec::new();
        for subsystem in built {
            match subsystem.presentation_only() {
                Some(why) => left_out.push(format!(
                    "{}: a headless capture doesn't run this subsystem ({why})",
                    subsystem.name()
                )),
                None => core.subsystems.push(subsystem),
            }
        }
        // The modules the capture's subsystems own (#698), as the player
        // enables them before its scripts load
        core.enable_script_modules();
        for line in left_out {
            self.note(&line);
        }
    }

    /// Load the scene's scripts, found in its project as the player finds
    /// them, and run their `on_init`, as the player does once its models
    /// are loaded, with the subsystems [`start_subsystems`](Self::start_subsystems)
    /// built (the scene's music on the game clock for their `music_beat()`);
    /// and feed `timeline` to their `expression()`. With neither
    /// (no `--scripts`), the scene's scripts stay unloaded. `screen` is the
    /// capture's size, for `screen_width()` and the like; `post` the
    /// post-processing it draws with, for `on_init`'s style reads (each
    /// frame then reads the renderer's), and the scene's own, for
    /// `reset_post_style`.
    pub fn start_scripts(
        &mut self,
        scripts: bool,
        timeline: Option<ExpressionTimeline>,
        screen: (f32, f32),
        post: &PostProcessConfig,
    ) {
        self.screen = screen;
        self.authored = post.clone();
        let core = &mut self.core;
        // Who the scene is played as, for `on_interact` and
        // `find_nearest_interactable` (ADR 0138, #1614): what a controller's
        // builder said at `start_subsystems` (physics' finds its player by
        // its rule alone in a capture, which steps no physics: no eye, no
        // mouse look, #1617)
        let player = core.player_view().player;
        core.script.set_player(player);
        core.script
            .set_style_reader(std::sync::Arc::new(SceneStyles::new(
                post.clone(),
                core.styles.clone(),
            )));
        if let Some(timeline) = timeline {
            // The run's, as the player's feed is
            core.subsystems
                .push(Box::new(ExpressionSubsystem::new(ExpressionFeed {
                    timeline: Some(timeline),
                    ..Default::default()
                })));
        }
        if !scripts {
            return;
        }
        // The modules the capture's subsystems own (#698), the timeline's
        // among them, as the player enables them before its scripts load
        core.enable_script_modules();
        // The looks the scene can see, for list_looks() (#497), as the
        // player lists them at the scene's entry
        let looks = flint_render::look::list_in(&self.asset_scope())
            .into_iter()
            .map(|look| look.name)
            .collect();
        let core = &mut self.core;
        core.script.set_looks(looks);
        core.script
            .load_scripts_from_scene(&core.scene_path, &core.project);
        core.script
            .set_current_scene(&core.scene_path, &core.project);
        core.script.set_screen_size(screen.0, screen.1);
        {
            let _scope =
                core.script
                    .state_scope(&mut core.state_machine, &mut core.store, &core.resources);
            if let Err(e) = core.script.initialize(&mut core.world) {
                tracing::warn!("Script init failed: {e:?}");
            }
        }
        // As at the player's entry: a script's `set_player` (#1667)
        core.settle_player();
    }

    /// The particles the scripts' commands reach, to load and step: the
    /// particles package's system, through the kernel's point (#1622);
    /// `None` in a run without the package. Until
    /// [`Self::set_particles_drawn`], what scripts emit is dropped with a note.
    pub fn particles(&self) -> Option<&dyn flint_package::particles::ParticleSource> {
        let point = crate::packages::registry().point::<flint_package::particles::Particles>()?;
        (point.of)(&self.core.resources)
    }

    pub fn particles_mut(&mut self) -> Option<&mut dyn flint_package::particles::ParticleSource> {
        super::frame::particles_mut(&mut self.core.resources)
    }

    /// The world and the particles, to step them on.
    pub fn world_and_particles(
        &mut self,
    ) -> (
        &mut FlintWorld,
        Option<&mut dyn flint_package::particles::ParticleSource>,
    ) {
        (
            &mut self.core.world,
            super::frame::particles_mut(&mut self.core.resources),
        )
    }

    /// Whether the capture draws particles, so its scripts' particle calls
    /// reach them (the package's subsystem drops them, saying so, until then).
    pub fn set_particles_drawn(&mut self, drawn: bool) {
        if let Some(point) =
            crate::packages::registry().point::<flint_package::particles::Particles>()
        {
            (point.set_drawn)(&mut self.core.resources, drawn);
        }
    }

    /// `--anim-time`'s animation, stepped with the game, after its scripts.
    pub fn set_animation(&mut self, animation: Option<Box<dyn flint_package::CapturePose>>) {
        self.animation = animation;
    }

    /// The capture's animation, as the command made it (it reads its own
    /// type back through [`flint_package::CapturePose::as_any`]).
    pub fn animation(&self) -> Option<&dyn flint_package::CapturePose> {
        self.animation.as_deref()
    }

    /// One frame of the game, `dt` game seconds after the last, in the
    /// player's frame order, against `camera` (where the scripts move it)
    /// and `renderer` with its device (`None`: a test with no GPU).
    pub fn step(
        &mut self,
        dt: f64,
        camera: &mut Camera,
        renderer: Option<&mut SceneRenderer>,
        gpu: Option<(&wgpu::Device, &wgpu::Queue)>,
    ) {
        self.core.clock.advance_by(dt);
        let mut frame = CaptureFrame {
            game: self,
            camera,
            renderer,
            gpu,
        };
        game_core::step(&mut frame);
    }

    /// `commands` as if the scripts had just asked for them (tests).
    #[cfg(test)]
    pub(crate) fn dispatch_for_test(&mut self, commands: Vec<ScriptCommand>) {
        let mut camera = Camera::new();
        let mut frame = CaptureFrame {
            game: self,
            camera: &mut camera,
            renderer: None,
            gpu: None,
        };
        game_core::dispatch_commands(&mut frame, commands);
    }

    /// The game's share of a capture's renderer inputs (#739), as the
    /// player's subsystems give theirs: the shading boil's drawing where
    /// the field's clock stands for a viewer at `camera` (#214), shallow
    /// wooze's drift in a capture of a moment (#215), and woozy grass's
    /// clock and comb (#252), and the screen field the last step's scripts
    /// filled (#859). What the game has none of is left as it is.
    pub fn frame_inputs<'s>(&'s self, camera: &Camera, boil_on: u32, inputs: &mut FrameInputs<'s>) {
        let frame = FrameCtx { camera, boil_on };
        self.core.subsystems.frame_inputs(&frame, inputs);
        // The screen field the last step's scripts filled (#859)
        inputs.style_field = self.style_field.shapes();
    }

    /// The physical pixels per logical point scripts are told the capture
    /// draws at (`--pixels-per-point`; 1 by default).
    pub fn set_pixels_per_point(&mut self, pixels_per_point: f32) {
        self.pixels_per_point = pixels_per_point;
    }

    /// The looks the scripts asked for since the last call (a `name` of
    /// `None`: none), oldest first, each to lay under the scene's keys or to
    /// fade to from the game time it was asked at (#496). A capture lays
    /// them all in order (#1157): a fade asked after a cut starts from the
    /// cut's look, not from what the last capture drew.
    pub fn take_look_requests(&mut self) -> Vec<LookRequest> {
        std::mem::take(&mut self.look_requests)
    }

    /// Post-processing and fog as the scripts have left them, and the last
    /// step's render mode.
    pub fn look(&self) -> ScriptLook {
        self.look.clone()
    }

    /// What the scripts asked for that a headless capture doesn't do, once each.
    pub fn notes(&self) -> Vec<String> {
        self.notes.iter().cloned().collect()
    }

    /// The commands of [`PRESENTATION_ONLY`] the scripts asked for, by name.
    pub fn skipped(&self) -> Vec<&'static str> {
        self.skipped.iter().copied().collect()
    }

    /// The expression state scripts see now.
    pub fn expression(&self) -> rhai::Map {
        self.core.script.expression()
    }

    /// Every script error so far, counted (#693): what `flint render`
    /// reports and `--strict-scripts` fails on.
    pub fn script_errors(&self) -> &flint_script::ScriptErrors {
        self.core.script.errors()
    }

    fn note(&mut self, what: &str) {
        if self.notes.insert(what.to_string()) {
            tracing::warn!("{what}");
        }
    }
}

/// A capture's part in one frame of its game: the frame's camera and
/// renderer, lent for the step.
struct CaptureFrame<'a> {
    game: &'a mut HeadlessGame,
    camera: &'a mut Camera,
    renderer: Option<&'a mut SceneRenderer>,
    gpu: Option<(&'a wgpu::Device, &'a wgpu::Queue)>,
}

impl FrameHost for CaptureFrame<'_> {
    fn lend(&mut self) -> (&mut GameCore, Lent<'_>) {
        let game = &mut *self.game;
        let pixels_per_point = game.pixels_per_point;
        (
            &mut game.core,
            Lent {
                input: &mut game.input,
                camera: &mut *self.camera,
                renderer: self.renderer.as_deref_mut(),
                gpu: self.gpu,
                pixels_per_point,
                cursor_captured: false,
                scene_file_writable: false,
                note: &mut game.key_note,
                pads: None,
                quit: None,
            },
        )
    }

    fn core(&mut self) -> &mut GameCore {
        &mut self.game.core
    }

    fn capture(&self) -> bool {
        true
    }

    fn window_for_scripts(&mut self) {
        let game = &mut *self.game;
        game.core.script.set_transition_state(-1.0, "idle");
        game.core
            .script
            .set_screen_size(game.screen.0, game.screen.1);
    }

    fn refuses(&mut self, command: &ScriptCommand) -> bool {
        // A scale of 1 asks for nothing a capture lacks
        if let ScriptCommand::SetTimeScale { scale } = command {
            if *scale == 1.0 {
                return true;
            }
        }
        // The name from a table, never by carrying the command out (#1013)
        let Some(name) = flint_script::host::command_name(command) else {
            return false;
        };
        let game = &mut *self.game;
        let Some(skipped) = PRESENTATION_ONLY.iter().find(|s| s.command == name) else {
            return false;
        };
        game.skipped.insert(name);
        if let Some(why) = skipped.why {
            game.note(&format!("{name}: a headless capture doesn't do it ({why})"));
        }
        true
    }

    fn host_command(&mut self, command: ScriptCommand) {
        flint_script::host::apply(self, command);
    }

    fn script_ui_drawn(&mut self) {
        let game = &mut *self.game;
        // The HUD, as the player collects it: the draw calls, then the UI
        // documents (#731); the capture paints the last step's
        let mut hud = game.core.script.drain_draw_commands();
        let (w, h) = game.screen;
        hud.extend(game.core.script.generate_ui_draw_commands(w, h));
        game.hud = hud;
        // The style field (#859): the step's, as the player hands it over
        game.style_field = game.core.script.drain_style_field();
        if !game.core.script.drain_world_lines().is_empty() {
            game.note("draw_world_line: world lines aren't drawn in a headless capture");
        }
        if !game.core.script.drain_world_texts().is_empty() {
            game.note("world text isn't drawn in a headless capture");
        }
    }

    fn bones_posed(&mut self) {
        // --anim-time's animation and IK (#307), on the frame's clock
        let game = &mut *self.game;
        if let Some(posed) = &mut game.animation {
            posed.step(&mut game.core.world, game.core.clock.delta_time);
        }
    }

    fn sync(&mut self) {
        let game = &mut *self.game;
        // This step's post-processing requests over what earlier steps left
        // (a render mode lasts the step that asks)
        let requests = &mut game.core.script_requests;
        game.look.post.merge(std::mem::take(&mut requests.post));
        game.look.render_mode = requests.render_mode.take();
        if let Some(params) = requests.mode_params.take() {
            game.look.mode_params = Some(params);
        }
        // The distance levers, as the player's frame ends
        let lod = requests.lod_scale.take();
        let draw = requests.draw_distance_scale.take();
        if let Some(renderer) = self.renderer.as_deref_mut() {
            let mut s = renderer.lod_settings();
            if lod.is_some() || draw.is_some() {
                s.lod_scale = lod.unwrap_or(s.lod_scale);
                s.draw_distance_scale = draw.unwrap_or(s.draw_distance_scale);
                renderer.set_lod_settings(s);
                s = renderer.lod_settings();
                // The quality keys they are (#1149), for get_quality()
                game.core
                    .script
                    .set_quality_state(renderer.quality().clone());
            }
            game.core
                .script
                .set_lod_state(s.lod_scale, s.draw_distance_scale);
        }
    }
}

/// The presentation's commands in a capture (`game_core::for_the_host`):
/// those [`PRESENTATION_ONLY`] doesn't refuse.
impl ScriptHost for CaptureFrame<'_> {
    fn host_name(&self) -> &'static str {
        "a headless capture"
    }

    fn unsupported(&mut self, command: &'static str) {
        self.game.skipped.insert(command);
        self.game.note(&format!(
            "{command}: a script asked for it, and a headless capture doesn't do it"
        ));
    }

    fn fire_event(&mut self, _name: String, _data: toml::Value) {
        // transition_complete: a capture has no transition to end
    }

    fn set_look(&mut self, name: Option<String>, seconds: f64) {
        // A look the search can't find changes nothing, as in the player:
        // neither what get_look() reads (#497) nor the requests the capture
        // lays (a fade after it starts from the look before it)
        if let Some(n) = name.as_deref() {
            if let Err(e) = flint_render::look::find_in(n, &self.game.asset_scope()) {
                tracing::warn!("set_look: {e}");
                return;
            }
        }
        self.game.core.script.set_current_look(name.as_deref());
        self.game.look_requests.push(LookRequest {
            name,
            seconds,
            at: self.game.core.clock.total_time,
        });
    }

    fn set_quality(&mut self, settings: QualitySettings) {
        // The capture's size and scale are its flags', as the player keeps
        // the render scale its own to set
        let (Some(renderer), Some((device, _))) = (self.renderer.as_deref_mut(), self.gpu) else {
            return;
        };
        let q = QualitySettings {
            render_scale: renderer.render_scale(),
            ..settings.clamped()
        };
        let applied = renderer.set_quality(device, &q);
        self.game.core.script.set_quality_state(applied);
    }

    fn reset_post_style(&mut self, style: String) {
        let game = &mut *self.game;
        game_core::reset_post_style(
            &mut game.core,
            self.renderer.as_deref_mut(),
            &game.authored,
            &style,
        );
    }
}

/// A script's `set_look` / `clear_look` in a capture (#356, #496).
#[derive(Debug, Clone, PartialEq)]
pub struct LookRequest {
    /// The look, `None` for the scene's keys alone.
    pub name: Option<String>,
    /// The cross-fade's length; 0 is a cut.
    pub seconds: f64,
    /// The game time the script asked at, which the fade runs from.
    pub at: f64,
}

/// Lay `look` over a post-process config, as the player's frame does with its
/// scripts' overrides. `shim` keeps what the deprecated render mode (#746)
/// overwrote, so one that has stopped being asked for is taken off, as the
/// player's is; a config replaced whole (a look) goes with `shim.forget()`.
pub fn apply_look(
    config: &mut PostProcessConfig,
    look: &ScriptLook,
    shim: &mut flint_render::render_mode::RenderModeShim,
) {
    stamp_post(config, &look.post);
    // The deprecated render mode: transient, unlike the sticky overrides
    // above (#746)
    let mode = look
        .render_mode
        .map(|(mode, mix)| flint_render::render_mode::RenderMode {
            mode,
            mix,
            params: look.mode_params.unwrap_or_default(),
        });
    shim.stamp(config, mode);
}

/// Write each `[post_process]` key scripts set over `config` (#853): the
/// player's frame and a headless capture both stamp through this. Every key
/// was checked against the effect descriptors when it was set, which the
/// config's fields are made from, so each lands.
pub fn stamp_post(config: &mut PostProcessConfig, post: &PostProcessOverrides) {
    for (key, value) in post.iter() {
        let landed = config.param_mut(key).is_some_and(|slot| slot.put(value));
        debug_assert!(landed, "set_post checked {key}={value}");
    }
}

// Every command is sampled, the living module's among them.
#[cfg(test)]
#[path = "headless_host_tests.rs"]
mod tests;
