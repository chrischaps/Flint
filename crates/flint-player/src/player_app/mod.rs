//! Player application implementing winit ApplicationHandler
//!
//! Runs the game loop with physics, input, and first-person camera.

#[cfg(test)]
mod alloc_count;
#[cfg(test)]
mod asset_search_tests;
#[cfg(not(target_arch = "wasm32"))]
mod background_thread;
mod camera_cut;
mod captured_sprites;
#[cfg(test)]
mod catalog_root_tests;
#[cfg(test)]
mod collider_mesh_tests;
#[cfg(test)]
mod made_collider_mesh_tests;
// A spec's asset in a project whose `[packages]` leaves procgen out (#1578)
#[cfg(test)]
mod made_left_out_tests;
#[cfg(test)]
mod render_features_tests;
// A sequence cue on a flipbook's frame reaches its script (#1620)
#[cfg(test)]
mod flipbook_cue_tests;
// A property clip's events and a flipbook frame's reach the script (#1656)
#[cfg(test)]
mod animation_event_tests;
// The load summary and controls line a scene says when it comes up (#716)
#[cfg(test)]
mod capture_gate_tests;
#[cfg(test)]
mod character_input_tests;
#[cfg(test)]
mod component_panel_tests;
mod console;
#[cfg(test)]
mod debug_key_tests;
mod debug_keys;
pub(crate) use debug_keys::player_keys;
mod debug_panels;
mod egui_input;
#[cfg(test)]
mod event_bus_tests;
mod events;
pub mod expression_feed;
mod expression_panel;
#[cfg(test)]
mod extension_hooks_tests;
#[cfg(test)]
mod extension_tests;
#[cfg(test)]
mod first_frame_volume_tests;
pub mod fonts;
mod frame;
pub(crate) mod frame_capture;
#[cfg(test)]
mod frame_capture_tests;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod frame_grab;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod frame_grab_tests;
mod frame_history;
#[cfg(test)]
mod frame_notes_tests;
pub mod frame_rate;
pub mod game_core;
pub mod headless_game;
#[cfg(not(target_arch = "wasm32"))]
pub mod headless_hud;
// A HUD sprite past egui's default texture side, painted headless (#1838)
#[cfg(test)]
mod headless_hud_tests;
mod hitch;
#[cfg(test)]
mod hitch_log_tests;
mod hitch_watch;
#[cfg(test)]
mod hold_tests;
mod hud_render;
mod init;
// Text at a size that moves: the size ladder (#2191)
pub mod input_checks;
mod input_config;
mod input_probe;
pub mod input_script;
#[cfg(not(target_arch = "wasm32"))]
pub mod inspect;
mod key_note;
mod late_models;
#[cfg(test)]
mod late_models_tests;
#[cfg(test)]
mod measure_on_init_tests;
#[cfg(test)]
mod points_layout_tests;
#[cfg(test)]
mod text_ladder_tests;
// The living package's tests that bring a scene up in the player (#1558)
#[cfg(test)]
mod living_tests;
#[cfg(test)]
mod load_report_tests;
mod os_pacing;
// When a load report begins and ends, and what it says (#1092)
#[cfg(test)]
mod debug_view_script_tests;
mod load_timing;
#[cfg(test)]
mod look_read_tests;
#[cfg(not(target_arch = "wasm32"))]
mod loopback;
pub(crate) mod missing_features;
#[cfg(test)]
mod mute_tests;
pub(crate) mod offscreen;
mod pacing;
pub(crate) mod perf;
mod perf_report;
mod persist;
pub(crate) mod pictures;
pub mod playtest;
pub mod playtest_warnings;
#[cfg(test)]
mod procgen_extension_tests;
// The debug panels' opacity between runs (#2300)
mod panel_opacity;
mod quality;
// A rebind captures a whole stick for an axis2d action (#1828)
#[cfg(test)]
mod rebind_capture_tests;
pub mod render_scale;
mod sampler_marks;
mod scene_entry;
#[cfg(test)]
mod scene_entry_tests;
pub(crate) mod scene_loading;
mod scene_prewarm;
#[cfg(test)]
mod scene_prewarm_tests;
mod schemas;
#[cfg(test)]
mod scope_coverage_tests;
#[cfg(test)]
mod script_bus_tests;
pub mod script_commands;
#[cfg(test)]
mod script_duck_tests;
#[cfg(test)]
mod script_meter_tests;
#[cfg(test)]
mod script_sound_tests;
#[cfg(test)]
mod script_source_meter_tests;
#[cfg(not(target_arch = "wasm32"))]
mod sound_out;
// The stage-to-phase table held to the frame (#2260)
#[cfg(test)]
mod stage_phase_tests;
mod state;
mod stats_view;
pub mod style_commands;
pub(crate) mod subsystem;
#[cfg(test)]
mod subsystem_name_tests;
#[cfg(test)]
mod subsystem_tests;
#[cfg(test)]
mod subsystem_timing_tests;
mod text_halo;
#[cfg(test)]
mod touch_controls_tests;
mod touch_overlay;
pub(crate) mod trace;
#[cfg(test)]
mod trace_tests;
mod transition;
#[cfg(test)]
mod transition_tests;
#[cfg(test)]
mod trigger_sound_tests;
mod user_audio;
#[cfg(test)]
mod user_audio_tests;
#[cfg(test)]
mod vfs_tests;
#[cfg(target_arch = "wasm32")]
pub mod web_pacing;
#[cfg(target_arch = "wasm32")]
pub mod web_page;
#[cfg(target_arch = "wasm32")]
mod web_perf;
#[cfg(target_arch = "wasm32")]
pub(crate) mod web_pictures;
#[cfg(target_arch = "wasm32")]
pub mod web_startup;
#[cfg(target_arch = "wasm32")]
mod web_tilt;
#[cfg(not(target_arch = "wasm32"))]
pub mod world_dump;
mod world_text;

#[cfg(target_os = "android")]
use events::AndroidGamepadTracker;
use flint_render::{Camera, RenderContext, SceneRenderer};
use flint_runtime::pad::Gilrs;
use flint_runtime::InputState;
pub use game_core::GameCore;
pub use scene_prewarm::MAX_PREWARM;
pub use state::{LaunchOptions, PostSet, ProcGenMode, SceneSettings};
pub use stats_view::StatsView;
use std::collections::HashMap;
use std::sync::Arc;
use transition::TransitionPhase;
use winit::window::Window;

/// Live-tunable camera settings applied to the render camera at scene load
/// and edited through the F3 Camera panel (see flint-debug-ui camera_panel).
/// A game's own controllers get their panels from their schemas (#744).
const CAMERA_TUNING_COMPONENT: &str = "camera_tuning";

/// Frame-capture settings for the player (`--screenshot` family of flags).
///
/// Times are compared against `GameClock::total_time`, so they are game
/// seconds since the first tick, not wall-clock seconds since launch.
#[derive(Debug, Clone, Default)]
pub struct CaptureConfig {
    /// Output path. Base name for numbered files when `every` is set
    /// (`hud.png` -> `hud_0001.png`, `hud_0002.png`, ...).
    pub path: Option<std::path::PathBuf>,
    /// Game time (s) at which to take the single screenshot. Default 0 =
    /// first frame.
    pub at: f64,
    /// Interval (s) between repeated screenshots; None = single shot.
    pub every: Option<f64>,
    /// Game time (s) at which the player exits on its own.
    pub exit_after: Option<f64>,
    /// Timed input played into `InputState` (`--input-script`).
    pub input_script: Option<input_script::InputScript>,
    /// Open the F2 stats overlay on the first frame (`--stats`), in the
    /// form `stats_view` names. F2 still steps it on and closes it.
    pub show_stats: bool,
    /// What `show_stats` opens: the full overlay (the default, and what
    /// `Off` means here) or the graph alone (`--stats=graph`, #1078).
    pub stats_view: StatsView,
    /// Internal: the first capture has been written.
    pub(crate) taken: bool,
    /// Internal: number of numbered frames written so far.
    pub(crate) sequence: u32,
    /// Internal: files actually on disk, and attempts that failed, with the
    /// last failure's reason (#639: a run that asks for a shot writes it or
    /// says why it didn't).
    pub(crate) written: u32,
    pub(crate) failed: u32,
    pub(crate) last_failure: Option<String>,
    /// Internal: the last game time a frame reached the capture point,
    /// so a missing shot can say how far the run got.
    pub(crate) last_frame_time: Option<f64>,
    /// Internal: game time of the next scheduled interval capture.
    pub(crate) next_due: f64,
    /// Internal: frames presented and game time accumulated after the first
    /// `PERF_SKIP_SECS`, reported on `--exit-after` as an average frame time.
    pub(crate) perf_frames: u32,
    pub(crate) perf_time: f64,
    /// Internal: render stats summed over the same frames, reported beside
    /// the frame time.
    pub(crate) perf_draws: u64,
    pub(crate) perf_entity_draws: u64,
    pub(crate) perf_culled: u64,
    /// Of those, set aside by level of detail / draw distance (#56)
    pub(crate) perf_lod_culled: u64,
    pub(crate) perf_triangles: u64,
    pub(crate) perf_shadow_triangles: u64,
    /// GPU frame times summed over frames that had one (ADR 0108)
    pub(crate) perf_gpu_ms: f64,
    pub(crate) perf_gpu_frames: u64,
    /// The GPU objects and writes the renderer counted over the same
    /// frames, and how many of them created any (#1091)
    pub(crate) perf_gpu_calls: flint_render::gpu_counts::GpuCalls,
    pub(crate) perf_gpu_creating: u64,
    /// The same frames' dt and present-to-present times, reported as a
    /// spread so uneven pacing shows at an even mean.
    pub(crate) perf_pacing: pacing::Pacing,
    /// Screenshots an input script's `screenshot <file>` lines asked for
    /// (#1191), each with the game time its line played at: written from
    /// the next frame drawn, the window's or a rendered playtest's.
    pub(crate) scripted: Vec<(std::path::PathBuf, f64)>,
    /// Scripted screenshots that didn't reach the disk, each with why.
    pub(crate) scripted_failures: Vec<String>,
    /// Every screenshot written, in order: a playtest's report lists them.
    pub(crate) shots: Vec<ShotWritten>,
}

/// A screenshot on disk: where, at what game time, and its size.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShotWritten {
    pub path: std::path::PathBuf,
    pub at: f64,
    pub width: u32,
    pub height: u32,
}

/// Frames a single screenshot is retried on after a failed read-back or
/// save before the run gives up on it (#639).
pub(crate) const CAPTURE_RETRIES: u32 = 30;

/// Game seconds ignored by the `--exit-after` frame-time report (loading,
/// shader warm-up, first-frame texture uploads).
pub(crate) const PERF_SKIP_SECS: f64 = 2.0;

impl CaptureConfig {
    /// Whether this run is a capture: it shoots, stops on its own or plays
    /// an input script. A capture hears its script alone: real keys, the
    /// mouse, the wheel and real pads are dropped before egui or the game
    /// sees them, so a stray scroll over its window can't move its shot
    /// (ADR 0110's amendment).
    pub fn is_capture(&self) -> bool {
        self.path.is_some() || self.exit_after.is_some() || self.input_script.is_some()
    }

    /// Every input-script `screenshot` line that left no file (#1191), each
    /// with why: its write failed, or no frame was drawn after it.
    pub(crate) fn scripted_missing(&self) -> Vec<String> {
        let mut out = self.scripted_failures.clone();
        for (path, at) in &self.scripted {
            out.push(format!(
                "screenshot {} (asked at t={at:.3} s) was never written: no frame was drawn after it",
                path.display()
            ));
        }
        out
    }

    /// The input script's screenshots due on this frame: every one asked
    /// for since the last frame drawn.
    pub(crate) fn take_scripted(&mut self) -> Vec<std::path::PathBuf> {
        std::mem::take(&mut self.scripted)
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    /// A single shot is due (its time reached) but not yet on disk, and
    /// still has retries left: `--exit-after` waits for it (#639).
    pub(crate) fn shot_pending(&self, now: f64) -> bool {
        self.path.is_some()
            && self.every.is_none()
            && self.written == 0
            && self.failed <= CAPTURE_RETRIES
            && now + 1e-6 >= self.at
    }

    /// Record a capture that didn't reach the disk. A single shot is tried
    /// again on the next frame until `CAPTURE_RETRIES` run out; a sequence's
    /// frame is lost, and the run will fail for it.
    pub(crate) fn note_failure(&mut self, reason: String) {
        self.failed += 1;
        self.last_failure = Some(reason);
        if self.every.is_none() && self.failed <= CAPTURE_RETRIES {
            self.taken = false;
        }
    }

    /// Why a run that asked for screenshots didn't get them all, if it
    /// didn't: none written, or (in a sequence) any frame lost.
    pub fn missing(&self) -> Option<String> {
        // An input script's `screenshot` lines (#1191): one that failed,
        // or was asked for after the last frame drawn
        if let Some(why) = self.scripted_missing().into_iter().next() {
            return Some(why);
        }
        self.flag_missing()
    }

    /// [`missing`](Self::missing) for `--screenshot` alone.
    pub(crate) fn flag_missing(&self) -> Option<String> {
        let path = self.path.as_ref()?;
        let why = || match (&self.last_failure, self.last_frame_time) {
            (Some(reason), _) => reason.clone(),
            (None, None) => "no frame was drawn".to_string(),
            (None, Some(t)) => format!(
                "the run ended at t={t:.3}s, before --screenshot-at {:.3}",
                self.at
            ),
        };
        if self.written == 0 {
            return Some(format!(
                "--screenshot {} was never written: {}",
                path.display(),
                why()
            ));
        }
        if self.every.is_some() && self.failed > 0 {
            return Some(format!(
                "--screenshot-every lost {} of {} frames of {}: {}",
                self.failed,
                self.failed + self.written,
                path.display(),
                why()
            ));
        }
        None
    }

    /// Build a capture schedule. `every <= 0` means single-shot.
    pub fn new(
        path: Option<std::path::PathBuf>,
        at: f64,
        every: Option<f64>,
        exit_after: Option<f64>,
    ) -> Self {
        Self {
            path,
            at,
            every: every.filter(|s| *s > 0.0),
            exit_after,
            ..Default::default()
        }
    }
}

pub struct PlayerApp {
    /// The game with no window (ADR 0117 decision 4): the world, its clock,
    /// scripts, physics, animation, particles, states and the subsystems,
    /// and the frame order (`game_core::step`). The sound is its resource
    /// (the audio package's, #1619), dropped after the subsystems, so
    /// whatever one holds of the audio engine goes before the engine.
    pub core: GameCore,
    pub input: InputState,

    /// What the host asked for before the event loop started (the command
    /// line, the page's query, a dev profile).
    pub launch: LaunchOptions,
    /// What the current scene's file says, replaced whole at a transition.
    pub scene: SceneSettings,

    // Rendering
    window: Option<Arc<Window>>,
    render_context: Option<RenderContext>,
    scene_renderer: Option<SceneRenderer>,
    /// Which of the run's render features and view composer the renderer
    /// was made with (#1801): those the first scene's `[packages]` lets in,
    /// swapped at a transition into a project whose list differs
    /// (`fit_render_features`). `None`: a renderer the player didn't make
    /// (a test's), whose features are left as they are.
    render_features: Option<flint_package::render::Made>,
    camera: Camera,
    /// Camera cuts, style tweens, the style reader and F4's look
    style: state::StyleState,
    /// The quality settings in force and the render scale's steps
    quality: state::QualityState,
    /// Which refreshes the web player draws (#140, `?fps=`); `None` draws
    /// every one, as the desktop always does. See `set_frame_rate`.
    frame_pacer: Option<frame_rate::FramePacer>,

    /// What the model loader made of the scene's models (skeletons, clips),
    /// kept from the renderer's share of the entry until the scene's
    /// subsystems are built (`SceneCtx::models`, #1620)
    scene_models: Option<flint_render::model_loader::ModelLoadResult>,

    /// egui, the scripts' 2D draw commands and world text, and their fonts
    hud: state::Hud,

    // Asset catalog (optional, for content-addressed asset resolution)
    assets: state::AssetSources,

    /// The window's focus, the cursor and the keys held
    focus: state::Focus,

    /// The post-processing scripts asked for this frame, stamped over the
    /// renderer's config before it draws
    post: state::PostOverrides,

    /// Screenshot capture driven by `--screenshot` / `--screenshot-at` /
    /// `--screenshot-every` / `--exit-after`. Captures the presented frame
    /// (scene + egui HUD) right before `present()`.
    pub capture: CaptureConfig,
    /// Frame captures for the frame debugger (#1086): `--capture-frame-at`,
    /// `--capture-on-hitch`, the debug key and an input script's `capture`
    /// line, each a `.flintframe` folder (`frame_capture.rs`).
    pub(crate) frame_captures: frame_capture::FrameCaptures,
    /// The presented frame as a PNG (#583): a capture line on
    /// `--expression-listen`, and `--record` (`frame_grab.rs`). Never waited on.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) frame_grabs: frame_grab::FrameGrabs,
    /// The web's pictures (#2351): the same copy, offered as a download
    /// (`web_pictures.rs`).
    #[cfg(target_arch = "wasm32")]
    pub(crate) web_pictures: web_pictures::WebPictures,
    /// How the run ends, and why it failed if it did
    outcome: state::Outcome,
    /// A windowless device for the tests that take a scene through a
    /// transition with a real renderer (#723): `RenderContext` needs a
    /// surface, so tests hand the renderer's device and queue over here.
    #[cfg(test)]
    test_gpu: Option<&'static flint_render::HeadlessContext>,
    /// The windowless target a rendered playtest draws into (#1191): its
    /// device and colour and depth textures, which `render_offscreen`
    /// draws the frame and the HUD into as `render` draws the swapchain's.
    /// Lent from `offscreen::lend` for the run.
    offscreen: Option<&'static flint_render::HeadlessContext>,

    // Input config layering + remap persistence
    input_layers: state::InputLayers,

    // Optional gamepad backend
    gilrs: Option<Gilrs>,
    /// The frame's own read of the pads (#1847): on Windows the buttons and
    /// axes come from `XInputGetState` at the poll, not from gilrs's 10 ms
    /// thread, which keeps the connections. `None` elsewhere.
    frame_read: Option<flint_runtime::pad_read::FrameRead>,
    /// A script's `rumble()`s playing now, through `gilrs` (#748).
    pad_rumble: flint_runtime::PadRumble,
    /// A subsystem holds the pads (`subsystem::Pads::take`): the frame skips
    /// the player's polling until it gives them back.
    pads_lent: bool,

    // Where the persistent store saves, and when
    saves: state::Saves,

    // Scene transition lifecycle
    transition_phase: TransitionPhase,

    // Schema directories and where the list came from (ADR 0114), kept for
    // transitions and chunks
    schema_dirs: flint_core::project::SchemaDirs,
    // Whether the project's `[packages]` was already held to this binary
    // (`PlayerArgs::prepare` did, or a bundle, which never is): a game's own
    // binary that built the app itself is held at its first resume (#1532)
    pub(crate) packages_held: bool,
    // The registry itself, read once and kept (ADR 0115, #683): a chunk
    // uses it as it is, a transition re-reads only for other directories,
    // and a failed read keeps it
    schemas: schemas::HeldSchemas,

    /// The scene as the renderer binds it (#739): made when the scene's
    /// settings are read, which registers its user styles, and taken by
    /// `stage_scene`'s `bind_scene`.
    scene_binding: Option<flint_render::SceneBinding>,

    // Debug overlay panels (F3 toggle): the run's `DebugPanels` resource,
    // `core.resources` (`debug_panels_mut`, #1550)
    /// F3 Particles panel toggle: when false the sim still runs but nothing
    /// is uploaded to the renderer (ADR 0068).
    particles_render_enabled: bool,

    /// The F2 stats overlay and the perf readout
    stats: state::Stats,

    // Chunk streaming: chunk_id → spawned entity IDs
    loaded_chunks: HashMap<String, Vec<flint_core::EntityId>>,
    /// The models of entities spawned after their scene: a chunk's, a
    /// script's (#1107)
    late_models: late_models::LateModels,

    // Android gamepad tracking (maps winit DeviceId to InputState gamepad slots)
    #[cfg(target_os = "android")]
    android_gamepad: AndroidGamepadTracker,

    // Android JNI axis reader for trigger/right-stick values from GameActivity
    #[cfg(target_os = "android")]
    android_axis_reader: Option<fn() -> [f32; 4]>,

    /// Where the host keeps pictures in place of a folder (#2352,
    /// `set_picture_store`): Android's media store
    picture_store: Option<pictures::PictureStore>,

    /// Game-installed hooks (`add_extension`), in the order they were added.
    extensions: Vec<Box<dyn crate::extension::PlayerExtension>>,

    /// The device request in flight on the web (#99): `RenderContext::new`
    /// resolves into it, and startup finishes on the loop.
    #[cfg(target_arch = "wasm32")]
    pending_render: web_startup::RenderSlot,
    /// Wakes the event loop when the device arrives (`set_event_proxy`).
    #[cfg(target_arch = "wasm32")]
    event_proxy: Option<winit::event_loop::EventLoopProxy<()>>,
    /// The browser's pointer lock, followed each frame (#102).
    #[cfg(target_arch = "wasm32")]
    pointer_lock: web_page::PointerLock,
}
