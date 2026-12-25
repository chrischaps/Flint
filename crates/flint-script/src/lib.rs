//! Flint Script — Rhai scripting system
//!
//! Integrates the Rhai scripting engine into the Flint game loop:
//! - `ScriptEngine` — compiles and runs .rhai scripts, manages per-entity state
//! - `ScriptSync` — discovers entities with `script` component, handles hot-reload
//! - `ScriptSystem` — implements `RuntimeSystem` for game loop integration
//!
//! Scripts can read/write ECS data, respond to collisions/triggers/input,
//! control animation and audio, and hot-reload while the game is running.
// Unit tests read their files off the disk and assert on TOML as written;
// the lib build still holds the rules (#761)
#![cfg_attr(test, allow(clippy::disallowed_methods))]
// Everything the crate says goes through `tracing`, so `RUST_LOG` can
// quiet it and stdout stays the caller's (`flint render --report json`,
// #703, #1010); unit tests may still print their measurements
#![cfg_attr(not(test), deny(clippy::print_stdout, clippy::print_stderr))]

pub mod api;
#[cfg(feature = "check")]
pub mod check;
pub mod context;
pub mod draw2d;
pub mod engine;
pub mod errors;
pub mod fn_times;
pub mod host;
#[cfg(test)]
mod layout_tests;
pub mod module;
pub mod module_resolver;
pub mod prefabs;
pub mod projector;
pub mod random;
#[cfg(not(target_arch = "wasm32"))]
mod reload_worker;
pub mod rig;
pub mod style_reader;
pub mod sync;
pub mod testing;
pub mod ui;

pub use context::MusicClock;
pub use context::StateScope;
pub use context::{CameraOverrides, FrameRequests, PostProcessOverrides, SceneEnvironment};
pub use context::{DrawCommand, DrawItem};
use context::{InputSnapshot, ScriptCommand};
pub use engine::output::FnTime;
use engine::ScriptEngine;
pub use errors::{ScriptError, ScriptErrors};
use flint_core::{EntityId, Result};
use flint_ecs::FlintWorld;
use flint_runtime::{GameEvent, InputState, RuntimeSystem};
pub use host::ScriptHost;
pub use module::{ModuleCommand, ScriptModule};
pub use projector::{GroundField, Projector, ScreenPoint, View};
pub use style_reader::{EntityStyle, StyleReader};
use sync::ScriptSync;

/// Top-level scripting system integrating engine, sync, and the game loop
pub struct ScriptSystem {
    pub(crate) engine: ScriptEngine,
    pub(crate) sync: ScriptSync,
    pending_events: Vec<GameEvent>,
    /// Expression states from outside the process, waiting for the next
    /// `update` (Flint#518). Not cleared by a scene change: they describe the
    /// world outside the game.
    pending_expressions: std::collections::VecDeque<rhai::Map>,
    /// The optional features' modules declared so far (#698).
    declared_modules: std::collections::HashSet<&'static str>,
}

/// The most expression states held for scripts that aren't running (a paused
/// state, a long load). Past this the oldest go first: each state is a whole
/// snapshot, so the latest is the one that matters.
pub const MAX_PENDING_EXPRESSIONS: usize = 256;

impl ScriptSystem {
    /// Time every script callback from now on, for a perf readout (#703:
    /// `on_update` alone before).
    pub fn set_timing(&mut self, on: bool) {
        self.engine.set_timing(on);
    }

    /// Whether [`set_timing`](Self::set_timing) is on.
    pub fn timing(&self) -> bool {
        self.engine.timing()
    }

    /// What the scripts took since the last take, ms: each callback under
    /// `<source>:<callback>` (`scripts/hud.rhai:on_draw_ui`), and the script
    /// system's own steps in brackets (`[hot reload]`, `[load]`), less the
    /// callbacks they ran. Empty unless [`set_timing`](Self::set_timing) is
    /// on. A host takes them after each batch of calls, so each lands in
    /// the frame it was spent in.
    pub fn take_times(&mut self) -> Vec<(String, f32)> {
        self.engine.take_times()
    }

    /// What each callback's functions took since the last take (#1100):
    /// the engine functions it called (`raycast()`, every overload one
    /// record) and its script's own (`scripts/hud.rhai:draw_bar()`), each
    /// with its calls, total and worst ms, under the callback's
    /// `<source>:<callback>` label. Empty unless timing is on. Take it with
    /// [`take_times`](Self::take_times).
    pub fn take_function_times(&mut self) -> Vec<FnTime> {
        self.engine.take_function_times()
    }

    /// Every script error of the run (#693): each failure counted once per
    /// file, callback, line and message, load and compile errors included,
    /// kept through scene changes. `errors().on_screen()` is what the
    /// player's card shows, `errors().summary()` what a run prints at its
    /// end.
    pub fn errors(&self) -> &ScriptErrors {
        self.engine.errors()
    }

    /// Count an error a host found about a script outside any callback (a
    /// playtest's `--test-script` that has no entity to go on, #1192).
    pub fn record_error(&mut self, failure: errors::Failure) {
        self.engine.record_error(failure);
    }

    /// What the scripts' `test_*` calls said so far (#714): assertions by
    /// place, the first `test_pass` / `test_fail`, and `test_log`'s values.
    /// A copy: the record lives in the script context.
    pub fn test_record(&self) -> testing::TestRecord {
        crate::lock_or_recover(&self.engine.ctx).test.clone()
    }

    /// Whether a script has called `test_pass()` or `test_fail()`, without
    /// copying the record: a playtest asks every frame.
    pub fn test_decided(&self) -> bool {
        crate::lock_or_recover(&self.engine.ctx)
            .test
            .verdict
            .is_some()
    }

    /// The hot reloads since the `n`th of the run, each its script's
    /// entity, and the count to ask with next (#2080). A reload replaces a
    /// script's code and runs its new top level; what the old state held
    /// it may hold no longer.
    pub fn reloads_since(&self, n: usize) -> (&[flint_core::EntityId], usize) {
        self.engine.reloads_since(n)
    }

    /// Whether the top-level state of the script on `entity` holds the
    /// integer `value`, in a variable or inside its arrays and maps: the
    /// audio package asks it of a sound's handle after a hot reload (#2080).
    pub fn state_holds_int(&self, entity: flint_core::EntityId, value: i64) -> bool {
        self.engine.state_holds_int(entity, value)
    }

    /// Whether the script on `entity` may call the function `name`: a call
    /// or the name as a string anywhere in it, function bodies and closures
    /// included (its AST, so a comment doesn't count; an `import` doesn't
    /// either). False for an entity with no script loaded. A playtest asks
    /// whether a `--test-script` calls `test_pass()` (#1663). Once a load.
    pub fn may_call(&self, entity: flint_core::EntityId, name: &str) -> bool {
        self.engine
            .scripts
            .get(&entity)
            .is_some_and(|script| engine::instance::may_call(&script.ast, name, false))
    }

    /// Whether any loaded script may call the function `name` (as
    /// [`Self::may_call`] asks of one): the player builds what a function
    /// needs at the scene's entry instead of on its first call (#2354:
    /// `capture_to_sprite`'s pass). A module a script imports isn't read.
    /// Once a load, never a frame.
    pub fn any_may_call(&self, name: &str) -> bool {
        self.engine
            .scripts
            .values()
            .any(|script| engine::instance::may_call(&script.ast, name, false))
    }

    /// Which of the actions `names` the loaded scripts read: an action a
    /// script spells as a string literal (`is_action_pressed("move_left")`,
    /// `if action == "jump"` in `on_action`), read from its AST so a comment
    /// doesn't count, and `interact` when a script defines `on_interact`.
    /// The player's controls line lists these (#716). Once a load, never a
    /// frame.
    pub fn actions_read<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let scripts = &self.engine.scripts;
        names
            .into_iter()
            .filter(|name| {
                scripts.values().any(|script| {
                    engine::instance::names_string(&script.ast, name)
                        || (*name == "interact"
                            && script.defines(flint_core::callbacks::Callback::Interact))
                })
            })
            .collect()
    }

    pub fn new() -> Self {
        Self {
            engine: ScriptEngine::new(),
            sync: ScriptSync::new(),
            pending_events: Vec::new(),
            pending_expressions: std::collections::VecDeque::new(),
            declared_modules: std::collections::HashSet::new(),
        }
    }

    /// Queue an expression state from outside the process (Flint#518). The
    /// next `update` makes it what `expression()` returns and calls
    /// `on_expression(state)` on every script that defines it, before any
    /// `on_update`, so a state queued this frame is seen this frame.
    pub fn queue_expression(&mut self, state: rhai::Map) {
        if self.pending_expressions.len() >= MAX_PENDING_EXPRESSIONS {
            self.pending_expressions.pop_front();
            tracing::warn!(
                "expression: more than {MAX_PENDING_EXPRESSIONS} states waiting for scripts; dropped the oldest"
            );
        }
        self.pending_expressions.push_back(state);
    }

    /// Make the game clock the only clock scripts have, and their randomness a
    /// seeded sequence, for runs that must come out the same every time
    /// (`flint render --scripts`, #8). `random()` and `random_range(a, b)` draw
    /// from one SplitMix64 started at `seed`, shared by every script in the
    /// order they run; Rhai's `timestamp()`, which reads the wall clock, fails
    /// and says to use `total_time()`. The player keeps the clock, and
    /// seeds only `random()` ([`Self::seed_random`]).
    pub fn make_deterministic(&mut self, seed: u64) {
        self.seed_random(seed);
        #[cfg(not(target_arch = "wasm32"))]
        let declared = self.engine.api_registry().declares("timestamp", 0);
        #[cfg(target_arch = "wasm32")]
        let declared = false;
        if !declared {
            api::forbid_wall_clock(&mut self.script_api());
        }
    }

    /// Restart `random()` and `random_range(a, b)` at `seed`: one
    /// SplitMix64 sequence shared by every script in the order they call it.
    /// Without this it starts from the wall clock, once, when the engine is
    /// made (#580). The player's `--seed` (and `--frame-step`, #635), `flint
    /// render --scripts` and a script's own `seed_random(n)` all come here,
    /// so the same seed gives the same numbers. The sequence lives as long as
    /// the engine, through scene changes.
    pub fn seed_random(&mut self, seed: u64) {
        self.engine.random.seed(seed);
    }

    /// The expression state scripts see now (`expression()`): the last one
    /// delivered, or an empty map before any.
    pub fn expression(&self) -> rhai::Map {
        crate::lock_or_recover(&self.engine.ctx).expression.clone()
    }

    /// Clear all script state for a scene transition.
    /// Preserves the Rhai Engine and registered API functions.
    pub fn clear(&mut self) {
        self.engine.clear();
        self.sync.clear();
        self.pending_events.clear();
    }

    /// Provide input and timing context for the current frame.
    /// Called by PlayerApp before update().
    pub fn provide_context(
        &mut self,
        input: &InputState,
        events: &[GameEvent],
        total_time: f64,
        delta_time: f64,
    ) {
        // Snapshot input state
        // Lowest id first, so `touch_id(i)` is the same finger frame to frame
        let mut touches: Vec<(i64, f64, f64)> = input
            .active_touches()
            .values()
            .map(|t| (t.id as i64, t.position.0, t.position.1))
            .collect();
        touches.sort_unstable_by_key(|t| t.0);
        let touch_just_started: Vec<(i64, f64, f64)> = input
            .touches_just_started_set()
            .iter()
            .filter_map(|id| input.touch_position(*id).map(|(x, y)| (*id as i64, x, y)))
            .collect();
        let touch_just_ended: Vec<i64> = input
            .touches_just_ended_set()
            .iter()
            .map(|id| *id as i64)
            .collect();
        let touch_taps: Vec<(f64, f64)> = input.touch_taps().to_vec();
        let touch_swipes: Vec<(String, f64, f64)> = input
            .touch_swipes()
            .iter()
            .map(|(dir, x, y)| (format!("{dir:?}").to_lowercase(), *x, *y))
            .collect();

        let snapshot = InputSnapshot {
            actions_pressed: snapshot_actions(input, true),
            actions_just_pressed: snapshot_actions(input, false),
            actions_just_released: snapshot_actions_released(input),
            action_values: snapshot_action_values(input),
            action_vec2s: snapshot_action_vec2s(input),
            any_just_pressed: input.any_just_pressed(),
            last_device: input.last_device().as_str().to_string(),
            gamepad_connected: input.gamepad_connected(),
            touch_controls_visible: input.touch_controls_visible(),
            touch_device: input.touch_device(),
            tilt_available: input.tilt_available(),
            tilt: {
                let (roll, pitch) = input.tilt_angles();
                (roll as f64, pitch as f64)
            },
            safe_area: input.touch_controls().insets().map(f64::from),
            mouse_delta: input.raw_mouse_delta(),
            mouse_wheel: {
                let (x, y) = input.mouse_wheel_delta();
                (x as f64, y as f64)
            },
            mouse_buttons_down: (0..3_u32)
                .filter(|b| input.is_mouse_button_down(*b))
                .map(|b| b as i64)
                .collect(),
            mouse_buttons_just_pressed: (0..3_u32)
                .filter(|b| input.is_mouse_button_just_pressed(*b))
                .map(|b| b as i64)
                .collect(),
            mouse_buttons_just_released: (0..3_u32)
                .filter(|b| input.is_mouse_button_just_released(*b))
                .map(|b| b as i64)
                .collect(),
            touches,
            touch_just_started,
            touch_just_ended,
            touch_taps,
            touch_swipes,
            text_edits: input.text_edits().to_vec(),
        };

        self.engine
            .provide_context(snapshot, delta_time, total_time);
        self.pending_events = events.to_vec();
    }

    /// Create an RAII guard that sets the state machine, the persistent
    /// store and the run's resources (a package's module reads its state
    /// there, physics' rays among them, #1617) for the duration of a scope.
    /// All three are cleared on Drop.
    pub fn state_scope(
        &mut self,
        sm: &mut flint_runtime::GameStateMachine,
        store: &mut flint_runtime::PersistentStore,
        resources: &flint_core::resources::Resources,
    ) -> StateScope {
        StateScope::new(&self.engine.ctx, sm, store, resources)
    }

    /// Set transition state for script access
    pub fn set_transition_state(&mut self, progress: f64, phase: &str) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.transition_progress = progress;
        c.transition_phase = phase.to_string();
    }

    /// Set the current scene's path and the project it belongs to, for
    /// script access: `load_ui` and `load_data` paths are from the
    /// project's root (ADR 0114).
    pub fn set_current_scene(&mut self, path: &str, project: &flint_core::project::Project) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        // Called every frame: nothing is copied while the scene stays
        if c.current_scene_path != path {
            c.current_scene_path = path.to_string();
        }
        if c.project.as_ref() != Some(project) {
            c.project = Some(project.clone());
        }
    }

    /// The schemas the scene was loaded with, for `spawn_prefab` to lay
    /// each archetype's and component's defaults from, as the load did
    /// (#2347). A host hands them over at each scene's entry.
    pub fn set_schemas(&mut self, schemas: std::sync::Arc<flint_schema::SchemaRegistry>) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        if !c
            .schemas
            .as_ref()
            .is_some_and(|held| std::sync::Arc::ptr_eq(held, &schemas))
        {
            c.schemas = Some(schemas);
        }
    }

    /// Who the game is played as (`PlayerView::player`, ADR 0138, #1614):
    /// what `on_interact` and `find_nearest_interactable` measure from.
    /// `None`: no player, and neither finds anything.
    pub fn set_player(&mut self, player: Option<flint_core::EntityId>) {
        crate::lock_or_recover(&self.engine.ctx).player = player;
    }

    /// What scripts said of the player (`set_player`, `set_mouse_look`;
    /// #1667) since this was last called, for the host to write into its
    /// `PlayerView`: after the scene's `on_init`, before the cursor and the
    /// controls line read the view, and around each update.
    pub fn take_player_request(&mut self) -> context::PlayerRequest {
        std::mem::take(&mut crate::lock_or_recover(&self.engine.ctx).player_request)
    }

    /// Set camera position and direction for weapon aiming
    pub fn set_camera(&mut self, position: [f32; 3], direction: [f32; 3]) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.camera_position = position;
        c.camera_direction = direction;
    }

    /// Camera view-projection (column-major) for world-space debug drawing
    /// (`draw_line_3d`, `world_to_screen`). Pass the matrix the frame renders with.
    pub fn set_camera_view_proj(&mut self, view_proj: [[f32; 4]; 4]) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.camera_view_proj = view_proj;
    }

    /// A cloneable handle on the camera `world_to_screen` uses, for native
    /// functions a game registers (ADR 0087). Inside a script call it's
    /// the camera this frame renders with; see [`Projector`].
    pub fn projector(&self) -> Projector {
        Projector::new(self.engine.ctx.clone())
    }

    /// The meshes drawn as ray targets (ADR 0105), which `raycast_meshes`,
    /// `screen_to_mesh` and [`Projector::ray_scene`] cast against. The host
    /// hands over the renderer's after each update, so scripts see where the
    /// last frame drew them.
    pub fn set_ray_scene(&mut self, scene: std::sync::Arc<flint_geometry::ray_mesh::RayScene>) {
        crate::lock_or_recover(&self.engine.ctx).ray_scene = scene;
    }

    /// What scripts' `get_entity_style` and `get_style_param` ask (#372);
    /// see [`StyleReader`].
    pub fn set_style_reader(&mut self, reader: std::sync::Arc<dyn StyleReader>) {
        self.engine.set_style_reader(reader);
    }

    /// Everything scripts asked of the host since the last drain, for
    /// [`host::apply_all`]: the commands they queued, in order, then this
    /// frame's requests (`SetCamera`, `SetPostProcess`, `SetTimeScale`,
    /// `SetQuality`...), one each, for what was asked (#697). The host
    /// carries out a `SetQuality` between frames and hands back what it
    /// applied with [`set_quality_state`](Self::set_quality_state), and a
    /// `SetLodScales` with [`set_lod_state`](Self::set_lod_state).
    pub fn drain_commands(&mut self) -> Vec<ScriptCommand> {
        self.engine.drain_commands()
    }

    /// The module commands marked [`ModuleCommand::before_steps`] since the
    /// last drain (#1648), in the order they were asked, for the host to
    /// hand over before the frame's fixed steps; every other command waits
    /// for [`drain_commands`](Self::drain_commands).
    pub fn drain_before_steps(&mut self) -> Vec<ScriptCommand> {
        self.engine.drain_before_steps()
    }

    /// The scene's water and ambient as its `[environment]` says them
    /// (#2317), for `get_water()` and `get_ambient()`: a host calls it at
    /// each scene's entry, before its scripts start.
    pub fn set_scene_environment(&mut self, env: Option<&flint_scene::EnvironmentDef>) {
        crate::lock_or_recover(&self.engine.ctx).environment = SceneEnvironment::of(env);
    }

    /// The quality settings in force, for `get_quality()`.
    pub fn set_quality_state(&mut self, quality: flint_core::quality::QualitySettings) {
        crate::lock_or_recover(&self.engine.ctx).quality = quality;
    }

    /// The look the scene draws with now, for `get_look()` (#497): `None`
    /// for the scene's own keys alone. A host calls it whenever the look
    /// changes (a script's `set_look`, F4, a transition), so a read sees
    /// the look as the script finds it.
    pub fn set_current_look(&mut self, look: Option<&str>) {
        let look = look.unwrap_or("");
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        if c.look != look {
            c.look = look.to_string();
        }
    }

    /// Every look the scene can see, by name, for `list_looks()` (#497):
    /// the host's `flint_render::look::list_in` of the scene, at its entry.
    pub fn set_looks(&mut self, names: Vec<String>) {
        crate::lock_or_recover(&self.engine.ctx).looks = names;
    }

    /// What the GPU is, for `gpu_info()`.
    pub fn set_gpu_info(&mut self, info: flint_core::quality::GpuInfo) {
        crate::lock_or_recover(&self.engine.ctx).gpu_info = info;
    }

    /// Set screen dimensions for UI draw functions
    pub fn set_screen_size(&mut self, w: f32, h: f32) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.screen_width = w;
        c.screen_height = h;
    }

    /// Set the cursor position in logical points (the `screen_width` space)
    /// for `mouse_x()` / `mouse_y()`. The host divides the physical cursor
    /// position by its pixels-per-point before calling this.
    pub fn set_mouse_position(&mut self, x: f32, y: f32) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.mouse_pos_logical = (x, y);
    }

    /// Whether the cursor is captured now, for `is_cursor_captured()`
    /// (ADR 0110).
    pub fn set_cursor_captured(&mut self, captured: bool) {
        crate::lock_or_recover(&self.engine.ctx).cursor_captured = captured;
    }

    /// Whether `is_cursor_captured()` reads true (ADR 0110).
    pub fn cursor_captured(&self) -> bool {
        crate::lock_or_recover(&self.engine.ctx).cursor_captured
    }

    /// Sync loaded chunk IDs so scripts can query `is_chunk_loaded`
    pub fn set_loaded_chunk_ids(&mut self, ids: std::collections::HashSet<String>) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.loaded_chunk_ids = ids;
    }

    /// Declare a module an optional feature owns (#698): its functions,
    /// listed under its name, run only while it is enabled
    /// ([`ScriptSystem::set_enabled_modules`]) and are a script error
    /// saying so anywhere else. Declaring one twice declares it once.
    pub fn declare_module(&mut self, module: &dyn ScriptModule) {
        let gate = module::Gate {
            module: module.name(),
            enabled_when: module.enabled_when(),
        };
        if !self.declared_modules.insert(gate.module) {
            return;
        }
        let mut api = self.script_api();
        let mut m = api.gated_module(gate);
        module.declare(&mut m);
    }

    /// The modules a host's subsystems for this scene own, which may run
    /// now (#698); every other declared module's functions are "not
    /// enabled". A host sets it when its subsystems change, before the
    /// scene's scripts load.
    pub fn set_enabled_modules(&mut self, modules: Vec<&'static str>) {
        crate::lock_or_recover(&self.engine.ctx).enabled_modules = modules;
    }

    /// What [`ScriptSystem::set_enabled_modules`] set.
    pub fn enabled_modules(&self) -> Vec<&'static str> {
        crate::lock_or_recover(&self.engine.ctx)
            .enabled_modules
            .clone()
    }

    /// The packages' debug views this run has (#1859): the names
    /// `show_debug_view` and `debug_view_shown` take, and list when given
    /// another. The player sets its registry's once; never set, a script
    /// names no view.
    pub fn set_debug_views(&mut self, views: Vec<flint_core::debug_view::ViewName>) {
        crate::lock_or_recover(&self.engine.ctx).debug_views = views;
    }

    /// Hand a module's functions their state for this frame (a rhythm
    /// session's snapshot): one value of each type, which a function reads
    /// with `call.ctx().module_state.get_mut::<T>()`. Persistent until set
    /// again; never set, it is `T::default()`.
    pub fn set_module_state<T: std::any::Any + Send>(&mut self, value: T) {
        crate::lock_or_recover(&self.engine.ctx)
            .module_state
            .set(value);
    }

    /// Change a module's state in place (#1705): what a host refreshes every
    /// frame (a package's clocks) keeps its allocations, where
    /// [`set_module_state`](Self::set_module_state) would make a new value.
    /// Never set, `f` gets `T::default()`.
    pub fn with_module_state<T: std::any::Any + Send + Default, R>(
        &mut self,
        f: impl FnOnce(&mut T) -> R,
    ) -> R {
        f(crate::lock_or_recover(&self.engine.ctx)
            .module_state
            .get_mut::<T>())
    }

    /// Where the scene's music is this frame, for `music_beat()`,
    /// `music_bar()` and `music_section()` (#745). Persistent: the host's
    /// music subsystem sets it every frame and [`MusicClock::default`]
    /// when the music goes.
    pub fn set_music(&mut self, music: MusicClock) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.music = music;
    }

    /// Load the script a `script.source` names for a specific entity (for
    /// chunk loading), searched for from `from_dir`, the chunk's own
    /// directory, by the project's one rule (`AssetKind::Scripts`), and
    /// followed by hot reload. The entity must already have a `script`
    /// component in the ECS. `Err` is the not-found text, every path tried;
    /// nothing is loaded then.
    pub fn load_script_named(
        &mut self,
        entity_id: flint_core::EntityId,
        source: &str,
        from_dir: &std::path::Path,
    ) -> std::result::Result<std::path::PathBuf, String> {
        let script_path = self.sync.locate_for(entity_id, source, from_dir)?;
        self.load_script_for_entity(entity_id, &script_path);
        Ok(script_path)
    }

    /// Load a script file for a specific entity, from the path given.
    /// The entity must already have a `script` component in the ECS.
    pub fn load_script_for_entity(
        &mut self,
        entity_id: flint_core::EntityId,
        script_path: &std::path::Path,
    ) {
        let _note =
            flint_core::frame_notes::begin(flint_core::frame_notes::NoteKind::ScriptLoad, || {
                flint_core::project::shown(script_path)
            });
        match self.engine.compile_file(script_path) {
            Ok(ast) => {
                let source = script_path
                    .file_name()
                    .and_then(|f| f.to_str())
                    .unwrap_or("unknown.rhai")
                    .to_string();
                tracing::info!(target: "script", "Loaded (chunk): {:?} → {}", entity_id, source);
                let file = errors::shown_file(script_path);
                self.engine
                    .add_named_script(entity_id, ast, source, "", Some(&file));
                self.sync.discovered.insert(entity_id);
            }
            Err(e) => {
                let file = errors::shown_file(script_path);
                let entity = format!("entity {}", entity_id.raw());
                self.engine
                    .record_error(errors::Failure::compile(&file, &entity, &e));
            }
        }
    }

    /// Attach the script at `script_path` (as given, not searched for) to
    /// `entity_id`, named `entity_name` in its errors and test records: a
    /// host's own script beside the scene's, such as `flint playtest
    /// --test-script`'s (#1192). The entity is marked found either way, so
    /// a `script` component it carries is never searched for by name; a
    /// file that doesn't read or compile is the script's `load` or
    /// `compile` error. Its top level and `on_init` run with the scene's
    /// at the next `initialize`. Not followed by hot reload.
    pub fn attach_script_file(
        &mut self,
        entity_id: flint_core::EntityId,
        entity_name: &str,
        script_path: &std::path::Path,
    ) {
        self.sync.discovered.insert(entity_id);
        let file = errors::shown_file(script_path);
        if !flint_core::vfs::exists(script_path) {
            self.engine.record_error(errors::Failure::load(
                &file,
                entity_name,
                &format!("no script file at {file}"),
            ));
            return;
        }
        match self.engine.compile_file(script_path) {
            Ok(ast) => {
                tracing::debug!(target: "load", kind = "script", "[script] Loaded: {entity_name} → {file}");
                self.engine.add_named_script(
                    entity_id,
                    ast,
                    file.clone(),
                    entity_name,
                    Some(&file),
                );
            }
            Err(e) => {
                self.engine
                    .record_error(errors::Failure::compile(&file, entity_name, &e));
            }
        }
    }

    /// Initialize scripts for specific entities (call on_init).
    pub fn initialize_entities(
        &mut self,
        world: &mut FlintWorld,
        entity_ids: &[flint_core::EntityId],
    ) {
        self.engine.call_inits_for(world, entity_ids);
    }

    /// Remove script state for an entity (for chunk unloading).
    pub fn remove_entity(&mut self, entity_id: flint_core::EntityId) {
        self.engine.scripts.remove(&entity_id);
        self.sync.discovered.remove(&entity_id);
    }

    /// Call on_draw_ui() for all scripts
    pub fn call_draw_uis(&mut self, world: &mut FlintWorld) {
        self.engine.call_draw_uis(world);
    }

    /// Drain draw commands produced by scripts this frame (each stamped
    /// with the clip rect active when it was issued)
    pub fn drain_draw_commands(&mut self) -> Vec<DrawItem> {
        self.engine.drain_draw_commands()
    }

    /// Drain the depth-tested world lines (`draw_world_line`, ADR 0083)
    /// scripts queued this frame, for `SceneRenderer::set_world_lines`
    pub fn drain_world_lines(&mut self) -> Vec<flint_core::world_line::WorldLine> {
        self.engine.drain_world_lines()
    }

    /// Take the screen field (`field_disc` / `field_ring` / `field_cone`,
    /// #859) scripts filled this frame, for the renderer's
    /// `FrameInputs::style_field`. Take it once a frame, after the last
    /// callback that can draw it (`on_draw_ui`).
    pub fn drain_style_field(&mut self) -> flint_core::style_field::StyleField {
        self.engine.drain_style_field()
    }

    /// Drain the depth-tested world text (`draw_world_text`, ADR 0104)
    /// scripts queued this frame, for the host to lay out and draw
    pub fn drain_world_texts(&mut self) -> Vec<flint_core::world_text::WorldText> {
        self.engine.drain_world_texts()
    }

    /// The data-driven UI documents (#731), for a host to show an element or
    /// move focus as input would (`flint render --ui-show`, `--ui-focus`).
    pub fn with_ui<R>(&mut self, f: impl FnOnce(&mut crate::ui::UiSystem) -> R) -> R {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        f(&mut c.ui_system)
    }

    /// Generate draw commands from the data-driven UI system, each clipped
    /// to the scrolling lists it is inside (#1229)
    pub fn generate_ui_draw_commands(&mut self, screen_w: f32, screen_h: f32) -> Vec<DrawItem> {
        flint_core::scope!("script::ui_layout");
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.ui_system.generate_draw_commands(screen_w, screen_h)
    }

    /// Call `on_animation_end(clip)` on each entity's script, for each
    /// `(entity, clip)` one-shot that ended (the animation package's, of
    /// any kind of clip; ADR 0139 section 8)
    pub fn call_animation_ends(&mut self, world: &mut FlintWorld, ends: &[(EntityId, String)]) {
        self.engine.call_animation_ends(world, ends);
    }

    /// Call `on_animation_event(clip, event)` on each entity's script, for
    /// each `(entity, clip, event)` a playing clip passed (the animation
    /// package's, of any kind of clip; #1656)
    pub fn call_animation_events(
        &mut self,
        world: &mut FlintWorld,
        events: &[(EntityId, String, String)],
    ) {
        self.engine.call_animation_events(world, events);
    }

    /// Call `on_sequence_cue(sequence, cue)` on each entity's script, for
    /// each `(entity, sequence, cue)` an animation sequence passed
    pub fn call_sequence_cues(
        &mut self,
        world: &mut FlintWorld,
        cues: &[(EntityId, String, String)],
    ) {
        self.engine.call_sequence_cues(world, cues);
    }

    /// Call on_scene_exit() for all scripts that define it
    pub fn call_scene_exits(&mut self, world: &mut FlintWorld) {
        self.engine.call_scene_exits(world);
    }

    /// Call on_scene_enter() for all scripts that define it
    pub fn call_scene_enters(&mut self, world: &mut FlintWorld) {
        self.engine.call_scene_enters(world);
    }

    /// Whether any loaded script may call `complete_transition()`: one that
    /// names it, or imports a module (#362). When none can, nothing will
    /// end a transition's Exiting or Entering phase, so the player moves on
    /// by itself.
    pub fn can_complete_transition(&self) -> bool {
        self.engine.can_complete_transition()
    }

    /// Tell scripts the renderer's distance scales in force (#56), for
    /// `get_lod_scale()` and `get_draw_distance_scale()`.
    pub fn set_lod_state(&mut self, lod_scale: f32, draw_distance_scale: f32) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        c.lod_scale = lod_scale;
        c.draw_distance_scale = draw_distance_scale;
    }

    /// Point the script system at the scripts the scene at `scene_path` can
    /// see in `project` (`AssetKind::Scripts`: `scripts/` beside the scene,
    /// in each directory above it up to the project root, then in the
    /// engine). Also points `import` at `scripts/lib/` in the same places
    /// and starts watching them.
    pub fn load_scripts_from_scene(
        &mut self,
        scene_path: &str,
        project: &flint_core::project::Project,
    ) {
        sync::load_scripts_from_scene(scene_path, project, &mut self.sync);
        if let Some(base) = self.sync.module_base() {
            self.engine.set_module_search(base);
        }
    }

    /// The Rhai engine, for a host that registers its own native functions
    /// (flint-player's `PlayerExtension::register_script_api`). Flint's API
    /// is already registered; a later registration with the same name and
    /// parameter types replaces it. The engine survives `clear()`, so
    /// registrations last across scene transitions. With rhai's `sync`
    /// feature, registered closures must be `Send + Sync`.
    pub fn rhai_engine_mut(&mut self) -> &mut rhai::Engine {
        self.engine.rhai_engine_mut()
    }

    /// `f` with the engine and `world` lent to its calls, as a callback
    /// batch lends it: what a package's tests evaluate its module's
    /// functions under (physics' rays, #1617). Pair it with
    /// [`state_scope`](Self::state_scope) for the run's resources.
    #[doc(hidden)]
    pub fn with_world<R>(
        &mut self,
        world: &mut FlintWorld,
        f: impl FnOnce(&rhai::Engine) -> R,
    ) -> R {
        let _world = context::WorldScope::new(&self.engine.ctx, world);
        f(self.engine.rhai_engine())
    }

    /// Declare functions through the builder (ADR 0116): registered like
    /// [`Self::rhai_engine_mut`]'s, and listed with a doc and named
    /// parameters by [`Self::api_listing`] and `flint script api`.
    pub fn script_api(&mut self) -> api::ScriptApi<'_> {
        self.engine.script_api()
    }

    /// The whole script API as it is registered now: what the builder
    /// declared (Flint's and any extension's), what was registered on the
    /// engine directly, and the callbacks. A game binary with extensions
    /// prints its own listing from this (`flint script api` prints the
    /// engine's). The undeclared part needs flint-script's `metadata`
    /// feature (Rhai's); without it `undeclared_listed` is false.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn api_listing(&self) -> api::registry::ApiListing {
        let registry = self.engine.api_registry();
        #[cfg(feature = "metadata")]
        let (undeclared, undeclared_listed) = {
            let mut fns: Vec<api::registry::UndeclaredFn> = self
                .engine
                .rhai_engine()
                .gen_fn_signatures(false)
                .iter()
                .filter_map(|sig| api::registry::parse_signature(sig))
                .filter(|f| !registry.declares(&f.name, f.params.len()))
                // The function-timing wrappers' own (#1100), no script's to call
                .filter(|f| f.name != fn_times::ENTER)
                .collect();
            fns.sort_by(|a, b| (&a.name, a.params.len()).cmp(&(&b.name, b.params.len())));
            fns.dedup_by(|a, b| a.signature == b.signature);
            (fns, true)
        };
        #[cfg(not(feature = "metadata"))]
        let (undeclared, undeclared_listed) = (Vec::new(), false);
        api::registry::ApiListing {
            declared: registry.entries().to_vec(),
            undeclared,
            undeclared_listed,
            callbacks: api::registry::CALLBACKS.to_vec(),
            gates: registry.gates().to_vec(),
        }
    }

    /// Install (or clear) the host's real text measurer used by
    /// `measure_text` / `measure_text_ex`.
    pub fn set_text_measurer(&mut self, f: Option<context::TextMeasurer>) {
        let mut c = crate::lock_or_recover(&self.engine.ctx);
        // UI documents lay their labels out with it too (#731)
        c.ui_system.set_measurer(f.clone());
        c.text_measurer = f;
    }
}

impl Default for ScriptSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeSystem for ScriptSystem {
    fn initialize(&mut self, world: &mut FlintWorld) -> Result<()> {
        // Discover scripts from world
        self.sync.discover_and_load(world, &mut self.engine);

        // Save data from an older version first (#726), so on_init reads
        // it migrated
        self.engine.migrate_persistent_store(world);

        // Call on_init() for all loaded scripts
        self.engine.call_inits(world);

        let count = self.engine.scripts.len();
        if count > 0 {
            tracing::debug!(target: "load", "Script system initialized ({} scripts)", count);
        }

        Ok(())
    }

    fn update(&mut self, world: &mut FlintWorld, _dt: f64) -> Result<()> {
        flint_core::scope!("script::update");
        // Errors say which frame they first happened in (#693)
        self.engine.errors.next_frame();
        // A perf readout times every callback (ScriptEngine::call), and
        // the steps below on their own (#703)

        // Check for hot-reloaded scripts
        let began = self.engine.step_began();
        {
            flint_core::scope!("script::hot_reload_poll");
            {
                flint_core::scope!("script::poll_scripts");
                self.sync.check_hot_reload(&mut self.engine, world);
            }

            // Check for edited .ui.toml / .style.toml / token files
            flint_core::scope!("script::poll_ui");
            crate::lock_or_recover(&self.engine.ctx)
                .ui_system
                .poll_reload();
        }
        self.engine.step_done("[hot reload]", began);

        // Discover any new script entities, and forget the scripts of
        // entities despawned since (a spawned prefab's, #2347)
        let began = self.engine.step_began();
        {
            flint_core::scope!("script::discover");
            self.sync.forget_despawned(world, &mut self.engine);
            self.sync.discover_and_load(world, &mut self.engine);
        }

        // Save data at an older version (a slot a script switched to last
        // frame, or one no earlier scene's scripts could migrate), before
        // anything else runs this frame (#726)
        self.engine.migrate_persistent_store(world);

        // Call on_init for newly added scripts
        self.engine.call_inits(world);
        self.engine.step_done("[load]", began);

        // Process events (collision, trigger, action callbacks)
        let events = std::mem::take(&mut self.pending_events);
        self.engine.process_events(&events, world);

        // Expression states from outside (Flint#518), so on_update sees them
        let states: Vec<rhai::Map> = self.pending_expressions.drain(..).collect();
        self.engine.deliver_expressions(world, states);

        // Call on_update() for all scripts
        self.engine.call_updates(world);

        Ok(())
    }
}

/// Snapshot which actions are pressed/just-pressed from InputState.
/// Dynamically iterates all registered action names instead of a hard-coded list.
fn snapshot_actions(input: &InputState, pressed: bool) -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    for action in input.action_names() {
        let active = if pressed {
            input.is_action_pressed(&action)
        } else {
            input.is_action_just_pressed(&action)
        };
        if active {
            set.insert(action);
        }
    }
    set
}

fn snapshot_actions_released(input: &InputState) -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    for action in input.actions_just_released() {
        set.insert(action);
    }
    set
}

fn snapshot_action_values(input: &InputState) -> std::collections::HashMap<String, f64> {
    let mut map = std::collections::HashMap::new();
    for action in input.action_names() {
        let val = input.action_value(&action);
        if val.abs() > 0.001 {
            map.insert(action, val as f64);
        }
    }
    map
}

/// The `axis2d` actions pushed this frame (#1820).
fn snapshot_action_vec2s(input: &InputState) -> std::collections::HashMap<String, (f64, f64)> {
    input
        .config()
        .actions
        .iter()
        .filter(|(_, cfg)| cfg.kind == flint_runtime::ActionKind::Axis2d)
        .filter_map(|(name, _)| {
            let (x, y) = input.action_vec2(name);
            (x != 0.0 || y != 0.0).then(|| (name.clone(), (x as f64, y as f64)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_script_system_lifecycle() {
        let mut system = ScriptSystem::new();
        let mut world = FlintWorld::new();

        let result = system.initialize(&mut world);
        assert!(result.is_ok());

        let result = system.update(&mut world, 0.016);
        assert!(result.is_ok());
    }

    #[test]
    fn test_drain_commands_empty() {
        let system = ScriptSystem::new();
        let commands = system.engine.drain_commands();
        assert!(commands.is_empty());
    }

    #[test]
    fn host_registered_functions_reach_scripts_and_survive_clear() {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(Vec::<i64>::new()));
        let mut system = ScriptSystem::new();
        {
            let seen = seen.clone();
            let rhai = system.rhai_engine_mut();
            rhai.register_fn("host_answer", || 42_i64);
            rhai.register_fn("host_record", move |v: i64| seen.lock().unwrap().push(v));
            // Replaces Flint's own delta_time() for every script.
            rhai.register_fn("delta_time", || 7.0_f64);
        }

        let source =
            "fn on_update() { host_record(host_answer()); host_record(delta_time().to_int()); }";
        let mut world = FlintWorld::new();
        let id = world.spawn("host").unwrap();
        let ast = system.engine.compile(source).unwrap();
        system.engine.add_script(id, ast, "host.rhai".into());
        system.engine.call_updates(&mut world);
        assert_eq!(*seen.lock().unwrap(), [42, 7]);

        // A scene transition keeps the engine and its registrations.
        system.clear();
        let id = world.spawn("host2").unwrap();
        let ast = system.engine.compile(source).unwrap();
        system.engine.add_script(id, ast, "host.rhai".into());
        system.engine.call_updates(&mut world);
        assert_eq!(*seen.lock().unwrap(), [42, 7, 42, 7]);
    }

    /// A click read from the frame's `InputState`, as the player hands it
    /// over (#2188): `is_mouse_just_pressed` on the frame the button goes
    /// down, `is_mouse_just_released` on the frame it comes up, and each
    /// for that frame only: what a script needs to tell a click from a drag.
    #[test]
    fn a_mouse_button_is_just_pressed_then_just_released_for_one_frame_each() {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut system = ScriptSystem::new();
        {
            let seen = seen.clone();
            system
                .rhai_engine_mut()
                .register_fn("record", move |s: &str| seen.lock().unwrap().push(s.into()));
        }
        let source = r#"
            fn on_update() {
                record(`down ${is_mouse_pressed(0)} pressed ${is_mouse_just_pressed(0)} released ${is_mouse_just_released(0)} right ${is_mouse_just_released(1)}`);
            }
        "#;
        let mut world = FlintWorld::new();
        let id = world.spawn("clicker").unwrap();
        let ast = system.engine.compile(source).unwrap();
        system.engine.add_script(id, ast, "clicker.rhai".into());

        let mut input = InputState::new();
        let mut frame = |act: fn(&mut InputState)| {
            act(&mut input);
            system.provide_context(&input, &[], 0.0, 0.016);
            system.engine.call_updates(&mut world);
            input.end_frame();
        };
        frame(|i| i.process_mouse_button_down(0));
        frame(|_| {});
        frame(|i| i.process_mouse_button_up(0));
        frame(|_| {});

        assert_eq!(
            *seen.lock().unwrap(),
            [
                "down true pressed true released false right false",
                "down true pressed false released false right false",
                "down false pressed false released true right false",
                "down false pressed false released false right false",
            ]
        );
    }

    #[test]
    fn expression_states_reach_scripts_in_order_before_on_update() {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut system = ScriptSystem::new();
        {
            let seen = seen.clone();
            system
                .rhai_engine_mut()
                .register_fn("record", move |s: &str| seen.lock().unwrap().push(s.into()));
        }
        let source = r#"
            fn on_expression(state) {
                // expression() already says what this call is about
                record(`heard ${state.state} (now ${expression().state}) energy ${state.energy}`);
            }
            fn on_update() {
                let e = expression();
                record(if e.len() == 0 { "update: none" } else { `update: ${e.state}` });
            }
        "#;
        let mut world = FlintWorld::new();
        let id = world.spawn("listener").unwrap();
        let ast = system.engine.compile(source).unwrap();
        system.engine.add_script(id, ast, "listener.rhai".into());

        system.update(&mut world, 0.016).unwrap();
        let state = |name: &str, energy: f64| {
            let mut m = rhai::Map::new();
            m.insert("state".into(), name.into());
            m.insert("energy".into(), rhai::Dynamic::from_float(energy));
            m
        };
        system.queue_expression(state("thinking", 0.6));
        system.queue_expression(state("speaking", 0.5));
        system.update(&mut world, 0.016).unwrap();
        system.update(&mut world, 0.016).unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "update: none",
                "heard thinking (now thinking) energy 0.6",
                "heard speaking (now speaking) energy 0.5",
                "update: speaking",
                "update: speaking", // it holds until another arrives
            ]
        );

        // A scene change keeps the state: it's the world outside the game.
        system.clear();
        assert_eq!(
            system.expression()["state"].clone().into_string().unwrap(),
            "speaking"
        );
    }

    /// A system whose scripts can `record(s)` what they see, and what they saw.
    fn recording_system() -> (ScriptSystem, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut system = ScriptSystem::new();
        let into = seen.clone();
        system
            .rhai_engine_mut()
            .register_fn("record", move |s: &str| into.lock().unwrap().push(s.into()));
        (system, seen)
    }

    #[test]
    fn deterministic_random_is_the_same_sequence_every_run() {
        let source = r#"fn on_update() {
            record(`${random()} ${random_range(10.0, 20.0)}`);
        }"#;
        let run = |seed: u64| {
            let (mut system, seen) = recording_system();
            system.make_deterministic(seed);
            let mut world = FlintWorld::new();
            let id = world.spawn("dice").unwrap();
            let ast = system.engine.compile(source).unwrap();
            system.engine.add_script(id, ast, "dice.rhai".into());
            for _ in 0..4 {
                system.update(&mut world, 1.0 / 60.0).unwrap();
            }
            let out = seen.lock().unwrap().clone();
            out
        };
        let first = run(7);
        assert_eq!(first, run(7));
        assert_ne!(first, run(8));
        for line in &first {
            let mut parts = line.split(' ').map(|p| p.parse::<f64>().unwrap());
            let (unit, ranged) = (parts.next().unwrap(), parts.next().unwrap());
            assert!((0.0..1.0).contains(&unit), "{unit}");
            assert!((10.0..20.0).contains(&ranged), "{ranged}");
        }
        // Not stuck on one value.
        assert_ne!(first[0], first[1]);
    }

    #[test]
    fn seed_random_is_make_deterministics_sequence_and_keeps_the_clock() {
        // The player's --seed and flint render --scripts draw the same numbers
        let source = r#"fn on_update() {
            record(`${random()} ${random_range(-1.0, 1.0)}`);
            try { let t = timestamp(); record("clock"); }
            catch (e) { record("no clock"); }
        }"#;
        let run = |seeded_only: bool| {
            let (mut system, seen) = recording_system();
            if seeded_only {
                system.seed_random(0x5EED);
            } else {
                system.make_deterministic(0x5EED);
            }
            let mut world = FlintWorld::new();
            let id = world.spawn("dice").unwrap();
            let ast = system.engine.compile(source).unwrap();
            system.engine.add_script(id, ast, "dice.rhai".into());
            for _ in 0..3 {
                system.update(&mut world, 1.0 / 60.0).unwrap();
            }
            let out = seen.lock().unwrap().clone();
            out
        };
        let (player, render) = (run(true), run(false));
        let numbers = |lines: &[String]| -> Vec<String> {
            lines
                .iter()
                .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
                .cloned()
                .collect()
        };
        assert_eq!(numbers(&player), numbers(&render));
        assert_eq!(numbers(&player).len(), 3);
        // Only the render takes the wall clock away
        assert!(player.iter().any(|l| l == "clock"), "{player:?}");
        assert!(render.iter().any(|l| l == "no clock"), "{render:?}");
    }

    #[test]
    fn a_script_seeds_random_itself_and_draws_what_the_host_seed_draws() {
        // #580: seed_random(n) in Rhai is --seed n, mid-run as well as at start
        let run = |source: &str, host_seed: Option<u64>| {
            let (mut system, seen) = recording_system();
            if let Some(seed) = host_seed {
                system.seed_random(seed);
            }
            let mut world = FlintWorld::new();
            let id = world.spawn("dice").unwrap();
            let ast = system.engine.compile(source).unwrap();
            system.engine.add_script(id, ast, "dice.rhai".into());
            for _ in 0..3 {
                system.update(&mut world, 1.0 / 60.0).unwrap();
            }
            let out = seen.lock().unwrap().clone();
            out
        };
        let draw = r#"fn on_update() {
            record(`${random()} ${random()} ${random_range(5.0, 6.0)}`);
        }"#;
        let seeded_here = r#"
            fn on_init() { seed_random(1234); }
            fn on_update() {
                record(`${random()} ${random()} ${random_range(5.0, 6.0)}`);
            }"#;
        let by_host = run(draw, Some(1234));
        assert_eq!(run(seeded_here, None), by_host);
        // At the top of the script too: it runs once (#692), so the seed no
        // longer restarts the sequence before every callback
        let seeded_at_top = r#"
            seed_random(1234);
            fn on_update() {
                record(`${random()} ${random()} ${random_range(5.0, 6.0)}`);
            }"#;
        assert_eq!(run(seeded_at_top, None), by_host);
        assert_eq!(
            run(seeded_here, Some(99)),
            by_host,
            "the script's seed wins"
        );
        // Unseeded runs start from the clock: two engines differ, and no two
        // draws in a frame repeat
        let (a, b) = (run(draw, None), run(draw, None));
        assert_ne!(a, b);
        for line in a.iter().chain(&b) {
            let v: Vec<&str> = line.split(' ').collect();
            assert_ne!(v[0], v[1], "{line}");
        }
        // Negative seeds are a u64's bits
        let neg = run(
            r#"fn on_init() { seed_random(-1); } fn on_update() { record(`${random()}`); }"#,
            None,
        );
        let host = run(
            r#"fn on_update() { record(`${random()}`); }"#,
            Some(u64::MAX),
        );
        assert_eq!(neg, host);
    }

    #[test]
    fn a_setter_on_a_missing_entity_warns_once_per_script_and_function() {
        let source = r#"fn on_update() {
            let gone = get_entity("car_body");
            set_position(gone, 1.0, 2.0, 3.0);
            set_position(gone, 1.0, 2.0, 3.0);
            set_rotation_quat(gone, 0.0, 0.0, 0.0, 1.0);
            set_field(9999, "transform", "position", [0.0, 0.0, 0.0]);
            set_position(self_entity(), 4.0, 5.0, 6.0);
        }"#;
        let mut system = ScriptSystem::new();
        let mut world = FlintWorld::new();
        let id = world.spawn("driver").unwrap();
        world
            .set_field(
                id,
                "script",
                "source",
                toml::Value::String("driver.rhai".into()),
            )
            .unwrap();
        let ast = system.engine.compile(source).unwrap();
        system.engine.add_script(id, ast, "driver.rhai".into());
        for _ in 0..3 {
            system.update(&mut world, 1.0 / 60.0).unwrap();
        }
        let warned = lock_or_recover(&system.engine.ctx)
            .bad_target_warned
            .clone();
        let mut warned: Vec<_> = warned.into_iter().collect();
        warned.sort();
        let named = |f: &'static str| ("driver.rhai".to_string(), f);
        assert_eq!(
            warned,
            vec![
                named("set_field"),
                named("set_position"),
                named("set_rotation_quat")
            ]
        );
        // A real entity is still set, and doesn't warn
        let pos = world.get_transform(id).unwrap().position;
        assert_eq!((pos.x, pos.y, pos.z), (4.0, 5.0, 6.0));
    }

    #[test]
    fn deterministic_runs_have_no_wall_clock() {
        let (mut system, seen) = recording_system();
        system.make_deterministic(1);
        let source = r#"fn on_update() {
            try { let t = timestamp(); record("read the wall clock"); }
            catch (e) { record(`${e}`); }
        }"#;
        let mut world = FlintWorld::new();
        let id = world.spawn("clock").unwrap();
        let ast = system.engine.compile(source).unwrap();
        system.engine.add_script(id, ast, "clock.rhai".into());
        system.update(&mut world, 1.0 / 60.0).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].contains("total_time()"), "{}", seen[0]);
    }

    #[test]
    fn scripts_run_in_the_order_of_their_entities_names() {
        let (mut system, seen) = recording_system();
        let mut world = FlintWorld::new();
        // Spawned, so numbered, in the opposite order to their names.
        for name in ["c_last", "b_middle", "a_first"] {
            let id = world.spawn(name).unwrap();
            let source = format!(
                r#"fn on_update() {{ record("{name}"); }}
                   fn on_expression(state) {{ record("{name} heard"); }}"#
            );
            let ast = system.engine.compile(&source).unwrap();
            system.engine.add_script(id, ast, format!("{name}.rhai"));
            system.engine.name_script(id, name);
        }
        system.queue_expression(rhai::Map::new());
        system.update(&mut world, 1.0 / 60.0).unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "a_first heard",
                "b_middle heard",
                "c_last heard",
                "a_first",
                "b_middle",
                "c_last"
            ]
        );
    }

    #[test]
    fn expression_backlog_keeps_the_latest() {
        let mut system = ScriptSystem::new();
        for i in 0..(MAX_PENDING_EXPRESSIONS + 10) {
            let mut m = rhai::Map::new();
            m.insert("i".into(), (i as i64).into());
            system.queue_expression(m);
        }
        assert_eq!(system.pending_expressions.len(), MAX_PENDING_EXPRESSIONS);
        assert_eq!(system.pending_expressions[0]["i"].as_int().unwrap(), 10);
    }

    #[test]
    fn test_desaturation_override_round_trip() {
        let mut system = ScriptSystem::new();
        {
            let mut c = crate::lock_or_recover(&system.engine.ctx);
            c.requests.post.set("desaturate", &0.85.into()).unwrap();
        }
        let commands = system.drain_commands();
        assert!(
            matches!(
                commands.as_slice(),
                [ScriptCommand::SetPostProcess { post }] if post.f32("desaturate") == Some(0.85)
            ),
            "{commands:?}"
        );
        // Drain clears: a second drain asks for nothing
        assert!(system.drain_commands().is_empty());
    }
}

/// Lock a shared script-state mutex, recovering from poisoning instead of
/// propagating the panic (ADR 0039). The guarded values are always-valid
/// snapshots written whole each frame, so the last-written state is safe to
/// read after a writer panicked; propagating would turn one panic into a
/// panic on every later script call, contradicting the crate's
/// log-and-continue policy. Logs once per process.
pub(crate) fn lock_or_recover<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::error!(
                "script context mutex poisoned (a thread panicked holding it);                  recovering with the last-written snapshot (ADR 0039)"
            );
        }
        poisoned.into_inner()
    })
}
