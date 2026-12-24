//! `PlayerApp`'s fields, grouped by what they belong to (#724, ADR 0117
//! step 1): what the host asked for at launch, what the current scene's file
//! says, what scripts asked of this frame's post-processing, living props and
//! wooze, the HUD, and so on. Each group is one field of `PlayerApp`, so a
//! feature's state is in one place and the struct reads as a list of parts.
//!
//! Moving a field into a group changes no behaviour: every value starts as it
//! did, and every read and write is the same one through the group.

use super::input_config::{InputConfigPaths, PendingRebind};
use super::{camera_cut, expression_feed, fonts, hitch, hitch_watch, perf};
use super::{egui_input, render_scale, text_halo, world_text};
use flint_asset::HeldAssets;
use flint_core::project::Project;
use flint_runtime::{InputConfig, SaveDebounce};
use flint_script::context::DrawItem;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// When the player makes a scene's made assets (`LaunchOptions::procgen_mode`):
/// the kernel's [`MakeMode`](flint_package::assets::MakeMode), under the name
/// games set it by. A run without the procgen package makes none either way.
pub use flint_package::assets::MakeMode as ProcGenMode;

/// What the host asked for before the event loop started: the command line's
/// One post or style key a run lays over every post config it makes
/// (#2315): `flint playtest --set post.<key>=v` and `--set <style>.<key>=v`,
/// checked by the CLI as `flint render --set` checks them.
#[derive(Debug, Clone, PartialEq)]
pub enum PostSet {
    /// A `[post_process]` key and its value, written with
    /// `PostProcessConfig::param_mut(key).set(value)`.
    Post { key: String, value: toml::Value },
    /// A style key as a `--style` word, `<style>:<key>=<value>`, written
    /// with `StyleSpec::apply_settings`: the style stays on or off as it was.
    Style(String),
}

impl PostSet {
    /// Write it into `config`; a style word is read against `styles`, the
    /// scene's user styles included.
    pub fn apply(
        &self,
        config: &mut flint_render::PostProcessConfig,
        styles: &flint_render::stylize::StyleRegistry,
    ) -> Result<(), String> {
        match self {
            PostSet::Post { key, value } => config
                .param_mut(key)
                .ok_or_else(|| format!("post.{key} is no [post_process] key"))?
                .set(value)
                .map_err(|e| format!("post.{key}: {e}")),
            PostSet::Style(word) => {
                flint_render::stylize::StyleSpec::parse(word, styles)?
                    .apply_settings(config, styles);
                Ok(())
            }
        }
    }
}

/// flags (`flint-player`, `flint play`), the web page's query, an Android dev
/// profile. Set once, before `run_app`; nothing in a scene changes them.
pub struct LaunchOptions {
    /// Open fullscreen.
    pub fullscreen: bool,
    /// Initial window size in physical pixels (`--width`/`--height`).
    /// Ignored on Android, where the surface is the screen.
    pub window_size: (u32, u32),
    /// Where the window opens, its frame, whether it stays on top and whether
    /// it takes the keyboard (`--position`, `--borderless`, `--always-on-top`,
    /// `--no-activate`; #611). Its width and height are ignored here: the
    /// size is `window_size`.
    pub window_options: crate::WindowArgs,
    /// MSAA sample count for the scene renderer (1 = off, 4 = on; ADR 0058).
    /// Set from the --msaa CLI flag before the window/renderer exist.
    pub msaa_sample_count: u32,
    /// Parts of the frame skipped or drawn N times, by label (#1317:
    /// `--skip-pass`, `--repeat-pass`, the page's `?skip_pass=` and
    /// `?repeat_pass=`), handed to the renderer when it is made. `None`
    /// draws every part once.
    pub pass_knobs: Option<flint_render::PassKnobs>,
    /// The present mode (`--vsync`, #1149); `None` is `FLINT_VSYNC`'s,
    /// else vsync. Read when the window opens.
    pub vsync: Option<flint_render::Vsync>,
    /// Frames the CPU may queue ahead of the display, 1 to 3
    /// (`--frame-latency`); `None` is `FLINT_FRAME_LATENCY`'s, else 2.
    pub frame_latency: Option<u32>,
    /// HDR output (`--hdr-output`, #1356); `None` is `FLINT_HDR_OUTPUT`'s,
    /// else off. Read when the window opens.
    pub hdr_output: Option<flint_render::HdrWish>,
    /// Pace the game clock to the monitor's refresh under vsync
    /// (`--no-pacing` is `Some(false)`); `None` is `FLINT_PACING`'s, else on.
    pub pacing: Option<bool>,
    /// When scene procgen assets are made (#32): during load, or behind
    /// placeholders on the frame-budgeted queue (`--procgen-defer`).
    pub procgen_mode: ProcGenMode,
    /// The scene's render scale: a ceiling (fixed, and capped by pixel
    /// ratio) and whether to step under it to hold the frame rate (#122).
    /// The desktop's default draws at the surface; a page's caps DPR 1.5.
    pub render_scale: render_scale::RenderScaleSetting,
    /// Keep procgen outputs on disk between runs (#181), in the project's
    /// `.flint/procgen-cache/` (or `FLINT_PROCGEN_CACHE=<dir>`; `=0` turns
    /// it off). On by default natively; off for a bundle, whose files are
    /// not on the disk, and always off on the web.
    pub procgen_disk_cache: bool,
    /// Whether `scene_path` names a file on the disk the player may write
    /// (#364: the style editors' Commit to scene). On natively; off for a
    /// bundle and on the web.
    pub scene_file_writable: bool,
    /// `key=value,...` quality settings applied over `msaa_sample_count`,
    /// `render_scale` and the `FLINT_SHADOW*` switches at startup
    /// (FlintKart#55): `--quality`, the page's `?quality=`, an Android dev
    /// profile's `[quality]`. Scripts change them later with `set_quality`.
    pub quality_overrides: String,
    /// `--pixels-per-point` (#435): the scale point-sized things are drawn
    /// at (ASCII cells, egui, the HUD) instead of the window's scale factor,
    /// so a capture looks the same on any display. `None` follows the window.
    pub pixels_per_point: Option<f32>,
    /// `--points-wide` / `--points-high` (#2113): the HUD laid out this many
    /// points across and down whatever the window, its scale worked out
    /// again each frame from the window's size. Over the project's
    /// `[project.ui]`, under `pixels_per_point`
    /// ([`PlayerApp::pinned_pixels_per_point`](super::PlayerApp)).
    pub points: Option<flint_core::project::UiPoints>,
    /// `--safe-area L,T,R,B` (#660): stand-in safe-area insets in points,
    /// for trying a notch-aware HUD on a desktop. `None` reads the page's
    /// (zeros natively).
    pub safe_area: Option<[f32; 4]>,
    /// `--touch-device` (#660): report a touch-first device to scripts
    /// (`is_touch_device()`) on a desktop. A phone page and Android are one
    /// anyway.
    pub touch_device: bool,
    /// Game time, in seconds, at which the clock stops (it steps by zero
    /// from then on, and scripts keep running on a still world). With
    /// `clock.frame_step` it holds a page on an exact moment for a
    /// screenshot (#102, the web's `?hold_at=`); `--screenshot-at` is the
    /// desktop's way.
    pub hold_at: Option<f64>,
    /// `--prewarm SECS` (#1760, the web's `?prewarm=`): the first scene
    /// opens already this many game seconds in, over its `[scene] prewarm`
    /// (0 turns the scene's off). `scene_prewarm.rs`.
    pub prewarm: Option<f64>,
    /// `--debug-mode` (#1770, the web's `?debug_mode=`): a shading mode,
    /// handed to the renderer when it is made, or a package's debug view,
    /// shown from the first frame (`ShownViews`; the F3 panel turns it off).
    pub debug_mode: Option<flint_package::debug_view::DebugChoice>,
    /// `--look` (#435): a look (a name or a `.look.toml` path) merged over
    /// every scene's `[post_process]` as it loads, as `flint render --look`
    /// does. Found again at each load, after that scene's user styles.
    pub look: Option<String>,
    /// `--style name[:key=value,...]` words (#328), written over every
    /// scene's `[post_process]` at load, after each transition and after a
    /// user style's hot reload, so they keep winning. See
    /// [`PlayerApp::scene_post_config`](super::PlayerApp::scene_post_config).
    pub style_specs: Vec<String>,
    /// `flint playtest --set`'s post and style keys (#2315), laid over
    /// every post config the player makes (a scene's, a look's), before
    /// `style_specs`, as `flint render --set` is laid before `--style`.
    pub post_sets: Vec<PostSet>,
    /// `--style-time`: hold the post time styles (and the ocean, grain and
    /// render modes, which share it) see at this many seconds.
    pub style_time: Option<f32>,
    /// `--motion-hold`: the whole-frame motion on twos rate (#405), written
    /// over every scene's `[post_process] motion_hold` at load.
    pub motion_hold: Option<f32>,
    /// `--save-dir`: keep this run's saves in this folder
    /// (`<dir>/<slot>.toml`) and read no other (#726).
    pub save_dir: Option<std::path::PathBuf>,
    /// Where a script's `save_screenshot` and the `screenshot` action keep
    /// their pictures (#2349), over every other rule
    /// (`PlayerApp::pictures_dir`): a playtest's `--pictures-dir`, a test's
    /// folder. `None`: the player's pictures folder.
    pub pictures_dir: Option<std::path::PathBuf>,
    /// State from outside the process for scripts' `expression()` and
    /// `on_expression` (`--expression-timeline`, `--expression-listen`;
    /// Flint#518). `None` when neither was given.
    pub expression_feed: Option<expression_feed::ExpressionFeed>,
    /// `--strict-scripts` (#693): a run with any script error, at load or
    /// run time, fails (`PlayerApp::run_failure`), so a headless run of a
    /// broken game can't exit 0.
    pub strict_scripts: bool,
    /// Keep the `persist_*` store in memory only: read no save and write
    /// none (#714: a playtest starts from no save, and leaves none). Its
    /// slots are kept in memory too (`persist::MemorySaves`), so a script
    /// can switch slots and `persist_save()` in a playtest.
    pub saves_in_memory: bool,
    /// With `saves_in_memory`, the default slot begins as this text, read
    /// from a file once before the run (#1193: `flint playtest
    /// --save-from`), and goes through the same load as a real save:
    /// versions, migration, a corrupt file. The file is never written.
    pub save_seed: Option<flint_runtime::SaveText>,
    /// `--load-report` or `--perf` (#1092): record each transition's and
    /// chunk's load and say its table (the start-up's is begun before the
    /// app exists, by whoever builds it).
    pub load_report: bool,
    /// The screen scripts see, in points, when there is no window (#714:
    /// a playtest's `screen_width()` is its `--width`, not egui's
    /// placeholder). `None` keeps egui's.
    pub headless_screen: Option<(f32, f32)>,
    /// `flint playtest --test-script` (#1192): Rhai files, each attached
    /// to an entity the player spawns in every scene it enters (`playtest`,
    /// then `playtest_2` ...), loaded beside the scene's own scripts.
    pub test_scripts: Vec<std::path::PathBuf>,
    /// `--sound-out FILE` (#2067): the stepped run's mix, kept from its
    /// first sample and written there as a WAV at the exit.
    pub sound_out: Option<std::path::PathBuf>,
    /// `--inspect-listen` (#713): the loopback socket that answers queries
    /// about the live world, handed to its subsystem at the start.
    #[cfg(not(target_arch = "wasm32"))]
    pub inspect: Option<super::inspect::InspectListener>,
    /// `--dump-world` (#713): the world written to a file at game times,
    /// handed to its subsystem at the start; `run_failure` asks it whether
    /// every time came.
    #[cfg(not(target_arch = "wasm32"))]
    pub world_dump: Option<super::world_dump::WorldDump>,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            fullscreen: false,
            window_size: (1280, 720),
            window_options: crate::WindowArgs::default(),
            msaa_sample_count: 1,
            pass_knobs: None,
            vsync: None,
            frame_latency: None,
            hdr_output: None,
            pacing: None,
            procgen_mode: ProcGenMode::Immediate,
            render_scale: Default::default(),
            procgen_disk_cache: cfg!(not(target_arch = "wasm32")),
            scene_file_writable: cfg!(not(target_arch = "wasm32")),
            quality_overrides: String::new(),
            pixels_per_point: None,
            points: None,
            safe_area: None,
            touch_device: false,
            hold_at: None,
            prewarm: None,
            debug_mode: None,
            look: None,
            style_specs: Vec::new(),
            post_sets: Vec::new(),
            style_time: None,
            motion_hold: None,
            save_dir: None,
            pictures_dir: None,
            expression_feed: None,
            strict_scripts: false,
            saves_in_memory: false,
            save_seed: None,
            load_report: false,
            headless_screen: None,
            test_scripts: Vec::new(),
            sound_out: None,
            #[cfg(not(target_arch = "wasm32"))]
            inspect: None,
            #[cfg(not(target_arch = "wasm32"))]
            world_dump: None,
        }
    }
}

/// Every field, so two launches can be compared whole (#1142's test: a
/// page's query and the desktop's flags launch the same). The sockets and
/// feeds say only whether one was given. The pattern names every field, so
/// a new one doesn't compile until it is listed here too.
impl std::fmt::Debug for LaunchOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            fullscreen,
            window_size,
            window_options,
            msaa_sample_count,
            pass_knobs,
            vsync,
            frame_latency,
            hdr_output,
            pacing,
            procgen_mode,
            render_scale,
            procgen_disk_cache,
            scene_file_writable,
            quality_overrides,
            pixels_per_point,
            points,
            safe_area,
            touch_device,
            hold_at,
            prewarm,
            debug_mode,
            look,
            style_specs,
            post_sets,
            style_time,
            motion_hold,
            save_dir,
            pictures_dir,
            expression_feed,
            strict_scripts,
            saves_in_memory,
            save_seed,
            load_report,
            headless_screen,
            test_scripts,
            sound_out,
            #[cfg(not(target_arch = "wasm32"))]
            inspect,
            #[cfg(not(target_arch = "wasm32"))]
            world_dump,
        } = self;
        let mut s = f.debug_struct("LaunchOptions");
        s.field("fullscreen", fullscreen)
            .field("window_size", window_size)
            .field("window_options", window_options)
            .field("msaa_sample_count", msaa_sample_count)
            .field("pass_knobs", pass_knobs)
            .field("vsync", vsync)
            .field("frame_latency", frame_latency)
            .field("hdr_output", hdr_output)
            .field("pacing", pacing)
            .field("procgen_mode", procgen_mode)
            .field("render_scale", render_scale)
            .field("procgen_disk_cache", procgen_disk_cache)
            .field("scene_file_writable", scene_file_writable)
            .field("quality_overrides", quality_overrides)
            .field("pixels_per_point", pixels_per_point)
            .field("points", points)
            .field("safe_area", safe_area)
            .field("touch_device", touch_device)
            .field("hold_at", hold_at)
            .field("prewarm", prewarm)
            .field("debug_mode", debug_mode)
            .field("look", look)
            .field("style_specs", style_specs)
            .field("post_sets", post_sets)
            .field("style_time", style_time)
            .field("motion_hold", motion_hold)
            .field("save_dir", save_dir)
            .field("pictures_dir", pictures_dir)
            .field("expression_feed", &expression_feed.is_some())
            .field("strict_scripts", strict_scripts)
            .field("saves_in_memory", saves_in_memory)
            .field("save_seed", save_seed)
            .field("load_report", load_report)
            .field("headless_screen", headless_screen)
            .field("test_scripts", test_scripts)
            .field("sound_out", sound_out);
        #[cfg(not(target_arch = "wasm32"))]
        s.field("inspect", &inspect.is_some())
            .field("world_dump", &world_dump.is_some());
        s.finish()
    }
}

/// What the current scene's file says about how it is drawn and run, taken
/// by `apply_scene_settings` and replaced whole at each transition: a block
/// the scene doesn't author is the default here, never the last scene's.
pub struct SceneSettings {
    /// `[environment] skybox`, a path found beside the scene and above it.
    pub skybox_path: Option<String>,
    /// Scene-authored hemisphere ambient (sky, ground); None = renderer default
    pub ambient: Option<([f32; 3], [f32; 3])>,
    /// Scene-authored diffuse terminator wrap; None = 0 = legacy shading
    pub diffuse_wrap: Option<f32>,
    /// The scene's `[environment] shadows` and `default_lights` (#627),
    /// true when it doesn't say.
    pub shadows: bool,
    pub default_lights: bool,
    pub oren_nayar: Option<f32>,
    pub sheen: Option<([f32; 3], f32)>,
    /// Scene-level camera configuration (`[camera]`)
    pub camera: Option<flint_scene::CameraDef>,
    /// Scene-level post-processing (`[post_process]`), with the look it names
    /// and `--look` laid in
    pub post_process: Option<flint_scene::PostProcessDef>,
    /// The current scene's top-level tables as its file wrote them (#686):
    /// the engine's (`[camera]`, `[post_process]`, ...) and any a game added
    /// (`[weather]`). What `ExtensionCtx::scene_table` reads. A host that
    /// builds the app itself sets it from `SceneFile::scene_tables`, as
    /// `apply_scene_settings` does; a scene transition replaces it.
    pub tables: toml::Table,
    /// `[scene] preload_audio` — false skips the blanket audio/ preload
    /// (silent scenes start instantly); audio_source + session stems
    /// unaffected. Set from the scene file before startup, like msaa.
    pub preload_audio: bool,
    /// `[scene] input_config`: the scene's own input config, over the
    /// project's.
    pub input_config: Option<String>,
    /// `[scene] prewarm` (#1760): game seconds the scene has run when its
    /// first frame is drawn (`scene_prewarm.rs`). `--prewarm` stands in for
    /// it on the first scene.
    pub prewarm: Option<f64>,
}

impl Default for SceneSettings {
    fn default() -> Self {
        Self {
            skybox_path: None,
            ambient: None,
            diffuse_wrap: None,
            shadows: true,
            default_lights: true,
            oren_nayar: None,
            sheen: None,
            camera: None,
            post_process: None,
            tables: toml::Table::new(),
            preload_audio: true,
            input_config: None,
            prewarm: None,
        }
    }
}

/// What scripts asked of this frame's post-processing, drained from their
/// requests each frame and stamped over the renderer's config before it
/// draws (`set_post`, `set_render_mode`).
#[derive(Default)]
pub(super) struct PostOverrides {
    /// The `[post_process]` keys scripts set (`set_post`, #853).
    pub(super) script: flint_script::PostProcessOverrides,
    /// The deprecated `set_render_mode` (#746): this frame's mode and mix,
    /// and the params, held from the last `set_render_mode_params`.
    pub(super) render_mode: Option<(u32, f32)>,
    pub(super) mode_params: Option<[f32; 4]>,
    pub(super) held_mode_params: [f32; 4],
    /// What the mode overwrote, put back the frame the script stops asking
    /// (a dead or hot-reloaded script must never freeze a tear over the
    /// world), and the mode it drew, lent to the render features
    /// (`flint_render::render_mode`: the ocean package tints its sea by it).
    pub(super) mode_shim: flint_render::render_mode::RenderModeShim,
    /// Rendering & Effects panel's "freeze script post overrides" switch
    /// (ADR 0053): while true the per-frame script/ladder override stamp is
    /// skipped so panel edits to contended post fields stick. Cached from
    /// the panel each frame (one-frame toggle lag, imperceptible).
    pub(super) debug_freeze: bool,
}

impl PostOverrides {
    /// Take this frame's requests from what scripts asked (the commands are
    /// in by now), replacing last frame's whole.
    pub(super) fn take_from(&mut self, requests: &mut flint_script::FrameRequests) {
        self.script = std::mem::take(&mut requests.post);
        self.render_mode = requests.render_mode.take();
        self.mode_params = requests.mode_params.take();
        if let Some(params) = self.mode_params {
            self.held_mode_params = params;
        }
    }

    /// Whether anything is to be stamped this frame: a value asked for, or
    /// a tear to end.
    pub(super) fn any(&self) -> bool {
        !self.script.is_empty()
            || self.render_mode.is_some()
            || self.mode_params.is_some()
            || self.mode_shim.active()
    }

    /// Write what was asked over `config`. A render mode is transient,
    /// unlike the sticky values: when no script asks for one this frame, a
    /// tear that was on is switched off.
    pub(super) fn stamp(&mut self, config: &mut flint_render::PostProcessConfig) {
        super::headless_game::stamp_post(config, &self.script);
        // The deprecated render mode (#746): transient, unlike the sticky
        // overrides above
        let mode = self
            .render_mode
            .map(|(mode, mix)| flint_render::render_mode::RenderMode {
                mode,
                mix,
                params: self.held_mode_params,
            });
        self.mode_shim.stamp(config, mode);
    }

    /// The render mode drawn last, if any: lent to the frame's render
    /// features (the ocean package's sea takes blood and the underside
    /// from it, #1741).
    pub(super) fn shown_mode(&self) -> Option<&flint_render::render_mode::RenderMode> {
        self.mode_shim.shown()
    }
}

/// The HUD: egui, the script-driven 2D draw commands and world text, and
/// the fonts and pictures they draw with.
pub(super) struct Hud {
    pub(super) egui_ctx: egui::Context,
    pub(super) egui_winit: Option<egui_winit::State>,
    pub(super) egui_renderer: Option<egui_wgpu::Renderer>,
    /// Which held keys and buttons belong to egui (game egui layer, ADR 0073).
    pub(super) egui_input: egui_input::EguiInputGate,
    /// Set after the first egui pass: `Context::fonts()` panics before then,
    /// so the script `measure_text` closure falls back to an estimate until
    /// this flips. The fonts' install makes that pass (`build_fonts`,
    /// #2237), so scripts never see the estimate.
    pub(super) egui_fonts_ready: Arc<std::sync::atomic::AtomicBool>,
    /// The texture updates of a pass no frame drew (`build_fonts`): the
    /// font atlas, uploaded with the next frame's.
    pub(super) pending_textures: PendingTextures,
    /// Script-driven 2D draw commands
    pub(super) draw_commands: Vec<DrawItem>,
    /// Depth-tested world text queued this frame (ADR 0104), laid out in
    /// the egui pass and drawn before the HUD.
    pub(super) world_texts: Vec<flint_core::world_text::WorldText>,
    /// Depth-tested world lines the scripts drew this frame (ADR 0083),
    /// handed to the renderer with the frame's inputs (#739).
    pub(super) world_lines: Vec<flint_core::world_line::WorldLine>,
    /// The screen field the scripts filled this frame (#859), handed to
    /// the renderer with the frame's inputs: what a style with
    /// `blend_source = "field"` follows.
    pub(super) style_field: flint_core::style_field::StyleField,
    pub(super) world_text_pipeline: Option<world_text::WorldTextPipeline>,
    pub(super) textures: HashMap<String, egui::TextureHandle>,
    /// Sprites scripts captured from the frame (#2354): the player's, kept
    /// across scenes, drawn before a file of the same name.
    pub(super) captured: super::captured_sprites::CapturedSprites,
    /// Family names registered from `<project>/fonts/` (file stems + manifest
    /// aliases). The HUD renderer falls back to the default font for names
    /// outside this set.
    pub(super) fonts: HashSet<String>,
    /// Unknown font names already warned about (one warn per name).
    pub(super) fonts_warned: HashSet<String>,
    /// UI sprites already warned about as missing or unreadable, by scene
    /// folder and name: a draw command asks for its sprite every frame.
    pub(super) sprites_warned: HashSet<String>,
    /// Wide-stroke and glow pictures for HUD and world text (#626).
    pub(super) text_halos: text_halo::TextHalos,
    /// The font files and manifest the current font set was read from;
    /// read again on a scene change only when the new scene sees others.
    pub(super) fonts_root: fonts::ProjectFonts,
    /// Whether egui has been given the fonts at least once. Until then
    /// `refresh_project_fonts` always installs them.
    pub(super) fonts_installed: bool,
    /// What a debug key with nothing to act on said (#367), shown for a
    /// moment at the top of the window.
    pub(super) key_note: super::key_note::KeyNote,
    /// The F1 card of the run's debug keys is showing (#717).
    pub(super) key_table_open: bool,
    /// egui's zoom holds a pinned scale (`PlayerApp::pin_egui_scale`,
    /// #2113), so it is given back when nothing pins one any more.
    pub(super) zoom_pinned: bool,
    /// egui's pixels a point before a picture's HUD pass (#2353), which
    /// runs before the window's in the frame and leaves egui at its own
    /// scale: the window's pass lays its world text out at this.
    pub(super) points_before_picture: Option<f32>,
    /// The run's debug HUD (#1559): what the debug-hud package registered
    /// (`flint_package::hud`), made once a run with the run's panels.
    /// `None` without the package: no panels, no F3, F4 or graph.
    pub(super) debug: Option<Box<dyn flint_package::DebugHud>>,
}

impl Default for Hud {
    fn default() -> Self {
        Self {
            egui_ctx: egui::Context::default(),
            egui_winit: None,
            egui_renderer: None,
            egui_input: Default::default(),
            egui_fonts_ready: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_textures: Default::default(),
            draw_commands: Vec::new(),
            world_texts: Vec::new(),
            world_lines: Vec::new(),
            style_field: Default::default(),
            world_text_pipeline: None,
            textures: HashMap::new(),
            captured: Default::default(),
            fonts: HashSet::new(),
            fonts_warned: HashSet::new(),
            sprites_warned: HashSet::new(),
            text_halos: Default::default(),
            fonts_root: Default::default(),
            fonts_installed: false,
            key_note: Default::default(),
            key_table_open: false,
            zoom_pinned: false,
            points_before_picture: None,
            debug: None,
        }
    }
}

/// egui texture updates waiting for a frame to upload them (#2237). A run
/// that never draws one (a playtest without `--render`) drops them unused:
/// egui asserts on an unhandled delta (#944), so they are cleared first.
#[derive(Default)]
pub(super) struct PendingTextures(pub(super) egui::TexturesDelta);

impl PendingTextures {
    /// These, then `newer`: the delta a frame uploads.
    pub(super) fn take_before(&mut self, newer: egui::TexturesDelta) -> egui::TexturesDelta {
        let mut delta = std::mem::take(&mut self.0);
        delta.append(newer);
        delta
    }
}

impl Drop for PendingTextures {
    fn drop(&mut self) {
        self.0.clear();
    }
}

/// The F2 stats overlay, the frame history and the perf readout.
pub(super) struct Stats {
    /// What the F2 overlay shows (#1078): nothing, all of it, or the
    /// frame-time graph alone
    pub(super) view: super::StatsView,
    /// What the last HUD pass drew: a view drawn for the first frame since
    /// it changed leaves a note of what it cost (#1129)
    pub(super) drawn_view: super::StatsView,
    /// The frame-time graph's buffers, kept across frames (the debug HUD
    /// draws them, and keeps the widget's ceiling)
    pub(super) graph: super::stats_view::StatsGraph,
    pub(super) frame_times: std::collections::VecDeque<f64>,
    /// The player turned the renderer's GPU timing on for the overlay
    /// (ADR 0108), so it turns it off again when the overlay closes
    pub(super) gpu_timing: bool,
    /// The frame recorder: the frame history (#1076, the last
    /// `HISTORY_FRAMES` frames, recorded always where the build has
    /// `frame-history`), which the perf readout (`--perf`, `?perf=1`,
    /// #120) sums up when it is on (`perf.readout`).
    pub(super) perf: perf::PerfRecorder,
    /// What counts as a hitch, and the hitches so far (#1076), judged as
    /// each frame's clock comes in.
    pub(super) hitches: hitch::HitchDetector,
    /// What the run keeps of them (#1079): the hitch log, the exit
    /// report's counts and the `--max-hitches` gate.
    pub(super) watch: hitch_watch::HitchWatch,
    /// The renderer's GPU-call reading at the last perf readout (#1091):
    /// the next readout's window is the difference.
    pub(super) gpu_calls_then: Option<perf::GpuCallsReading>,
    /// The last frame F2 saw create GPU objects: its game time and what it
    /// made, so a one-frame creation stays readable on the overlay.
    pub(super) last_gpu_objects: Option<(f64, flint_render::gpu_counts::GpuCalls)>,
    /// Every load's report so far, the start-up first (#1092)
    pub(super) loads: Vec<flint_core::load_report::LoadReport>,
    /// The start-up's wait from `run_app` to the first `resumed`, timed
    /// as the window's (#1092)
    pub(super) awaiting_window: Option<flint_core::load_report::Span>,
    /// `--perf-report FILE` (#1093): where the exit report's JSON goes and
    /// the run's phase and script totals it is built from.
    pub(super) report: Option<super::perf_report::ReportTo>,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            view: super::StatsView::Off,
            drawn_view: super::StatsView::Off,
            graph: Default::default(),
            frame_times: Default::default(),
            gpu_timing: false,
            // `frame-history`, and `FLINT_FRAME_HISTORY` over it
            perf: perf::PerfRecorder::recording_always(super::frame_history::always_on_from_env()),
            // `FLINT_HITCH_FACTOR` / `FLINT_HITCH_FLOOR_MS`, read once.
            hitches: hitch::HitchDetector::new(hitch::HitchThresholds::from_env()),
            watch: Default::default(),
            gpu_calls_then: None,
            last_gpu_objects: None,
            loads: Vec::new(),
            awaiting_window: None,
            report: None,
        }
    }
}

/// When the `persist_*` store (the game core's) is written (see
/// `persist.rs`).
pub(super) struct Saves {
    /// When to write the save file after a change.
    pub(super) debounce: SaveDebounce,
    /// The last save failure logged, so one that lasts is said once.
    pub(super) error: Option<String>,
    /// The OS user directory saves and input rebinds go under
    /// (`user_files::config_dir`), a field so a test can name another.
    pub(crate) user_config_dir: Option<std::path::PathBuf>,
    /// What the run's first load found (a playtest's report says it).
    pub(super) loaded: Option<flint_runtime::Loaded>,
    /// The player's own bus volumes' file and its write (#1217).
    pub(super) audio: super::user_audio::UserAudio,
    /// The debug panels' opacity's file and its write (#2300).
    pub(super) panel_opacity: super::panel_opacity::PanelOpacity,
}

impl Default for Saves {
    fn default() -> Self {
        Self {
            debounce: SaveDebounce::default(),
            error: None,
            user_config_dir: crate::user_files::config_dir(),
            loaded: None,
            audio: Default::default(),
            panel_opacity: Default::default(),
        }
    }
}

/// How the run is to end, and why it fails if it does.
#[derive(Default)]
pub(super) struct Outcome {
    /// Set once `--exit-after` elapses; the redraw handler exits the loop.
    pub(super) exit_requested: bool,
    /// Why `initialize` failed, kept so the binary can exit non-zero (#639).
    pub(super) init_error: Option<String>,
    /// The first scene a transition could not enter, with the path it was
    /// read from and why (#723). The scene playing then is kept, and the run
    /// exits non-zero when it ends.
    pub(super) scene_failure: Option<String>,
    /// Why `--sound-out`'s file wasn't written at the exit (#2067).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) sound_out_failure: Option<String>,
}

/// What the styles keep between frames.
#[derive(Default)]
pub(super) struct StyleState {
    /// Resets style history when the camera cuts (#343)
    pub(super) camera_cut: camera_cut::CameraCutDetector,
    /// A look F4's picker chose this frame (#356; `Some(None)`: none) and
    /// the seconds to fade to it over (#496; 0 cuts), laid under the
    /// scene's keys at the start of the next render.
    pub(super) pending_look: Option<(Option<String>, f64)>,
    /// A cross-fade to a look in progress (#496), laid each render at the
    /// game time since it was asked; dropped at its end, a cut, or a
    /// scene's teardown.
    pub(super) look_fade: Option<LookFadeState>,
    /// The scene's `preload_looks` as read at its entry (#1159), by name,
    /// so a cut to one reads no file. Replaced at each scene's entry.
    pub(super) preloaded_looks: std::collections::HashMap<String, flint_render::look::Look>,
}

/// A look's cross-fade under way in the player (#496, #1157).
pub(super) struct LookFadeState {
    pub(super) fade: flint_render::look_fade::LookFade,
    /// The look it ends on, for `look_faded`.
    pub(super) look: Option<String>,
    /// The game time it was asked at (`clock.total_time`): a render at game
    /// time `t` lays it `t - at` seconds in, as a capture does.
    pub(super) at: f64,
}

impl LookFadeState {
    /// The fade `now - at` seconds in.
    pub(super) fn at_time(&self, now: f64) -> flint_render::look_fade::LookFade {
        self.fade.at((now - self.at) as f32)
    }
}

/// The input config's layers (built-in, game, user overrides, CLI) and a
/// rebind in progress.
pub(super) struct InputLayers {
    /// `--input-config`: the CLI's layer, over everything else
    pub(super) config_override: Option<String>,
    pub(super) config_paths: Option<InputConfigPaths>,
    pub(super) user_override: InputConfig,
    pub(super) pending_rebind: Option<PendingRebind>,
    /// The actions the game's layer and `--input-config` name: what the
    /// controls line lists (#716), with the player's rebinds on them. Empty
    /// when neither names any, and the built-ins are the game's controls.
    pub(super) named_actions: std::collections::BTreeSet<String>,
    /// The controls line last said, so a transition says it again only
    /// when the bindings changed
    pub(super) said_controls: Option<String>,
}

impl InputLayers {
    pub(super) fn new(config_override: Option<String>) -> Self {
        Self {
            config_override,
            config_paths: None,
            user_override: InputConfig {
                version: 1,
                game_id: String::new(),
                actions: Default::default(),
                touch_controls: None,
                debug_keys: None,
            },
            pending_rebind: None,
            named_actions: Default::default(),
            said_controls: None,
        }
    }
}

/// The window's keyboard focus, the cursor, and the keys held.
pub(super) struct Focus {
    pub(super) cursor_captured: bool,
    /// Whether the window has the keyboard focus; real pads are dropped
    /// and released while it doesn't (ADR 0110).
    pub(super) window_focused: bool,
    /// The `InputState` slots real pads (gilrs) have written, released when
    /// the window loses focus.
    pub(super) real_pad_slots: HashSet<u32>,
    /// The modifiers held now, real or scripted, for `PlayerExtension::on_key`.
    pub(super) key_modifiers: winit::keyboard::ModifiersState,
    /// Keys held whose press was a debug key (#717): their repeats and
    /// release don't reach the game either.
    pub(super) debug_keys_held: HashSet<winit::keyboard::KeyCode>,
}

impl Default for Focus {
    fn default() -> Self {
        Self {
            cursor_captured: false,
            window_focused: true,
            real_pad_slots: Default::default(),
            key_modifiers: Default::default(),
            debug_keys_held: Default::default(),
        }
    }
}

/// The quality settings in force (see `quality.rs`), the render scale's
/// steps under its ceiling, and a script's `set_quality` waiting for the
/// frame's end.
#[derive(Default)]
pub(super) struct QualityState {
    pub(super) settings: flint_render::QualitySettings,
    pub(super) dynamic_scale: render_scale::DynamicScale,
    /// A script's `set_quality`, applied between the frame's scripts and
    /// its draw (FlintKart#55).
    pub(super) script_request: Option<flint_core::quality::QualitySettings>,
}

/// The project's asset catalog and content store, for content-addressed
/// asset resolution (#1065): `<root>/assets` and `<root>/.flint/assets`,
/// the ones `flint validate` and `flint check` ask
/// ([`HeldAssets::of`]), wherever the player was started from. Read on
/// first use and kept for that project root and file source, so a
/// transition into another project, or the web's bundle installed after
/// the app was made, reads again.
#[derive(Default)]
pub(super) struct AssetSources {
    /// The root and `vfs::generation` read for, and what was found there
    /// (`None`: that project has no catalog).
    read: Option<(PathBuf, u64, Option<HeldAssets>)>,
}

impl AssetSources {
    /// `project`'s catalog and store, read now unless they are held.
    pub(super) fn of(&mut self, project: &Project) -> Option<&HeldAssets> {
        let generation = flint_core::vfs::generation();
        let held = matches!(&self.read,
            Some((root, read_at, _)) if *root == project.root && *read_at == generation);
        if !held {
            self.read = Some((project.root.clone(), generation, HeldAssets::of(project)));
        }
        self.read
            .as_ref()
            .and_then(|(_, _, assets)| assets.as_ref())
    }
}
