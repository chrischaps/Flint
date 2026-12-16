//! Flint Player — standalone game player library
//!
//! This crate provides the `PlayerApp` application handler
//! for running Flint scenes with physics and first-person controls.

pub mod capture_args;
pub mod extension;
pub mod hitch_args;
// `--load-report` (#1092)
pub mod load_args;
// Everything the player says, through tracing, as text or JSON lines (#716)
pub mod logging;
// Whether this build has a project's packages, and `flint build`'s
// set-aside binaries (#1335)
pub mod packages;
// `--skip-pass` / `--repeat-pass` (#1317)
pub mod pass_knob_args;
// `--points-wide N --points-high N`: the HUD's layout for a run (#2113)
pub mod points_args;
pub mod present_args;
// `--perf-report FILE` (#1093)
pub mod perf_report_args;
// What a launch's options mean, whichever host read them (#1142)
pub mod play_options;
mod player_app;
// The desktop launch, shared by `flint play` and `flint-player` (#705)
pub mod player_args;
// The engine a binary was built from, the project a run is in (#1290)
pub mod provenance;
// `--record DIR --record-fps N` (#583)
pub mod record_args;
// The scope recorder's flags (#1097)
pub mod trace_args;
pub mod user_files;
/// The web page (#2197): what every web launcher runs after registering
/// its packages.
#[cfg(target_arch = "wasm32")]
pub mod web_host;
pub mod window_args;

pub use capture_args::FrameCaptureArgs;
// The sound an extension plays (ADR 0084) is the audio package's since
// #1619: `flint_audio::player::{audio, ExtensionAudio, SoundOptions}`
pub use extension::{ExtensionCtx, ExtensionGpu, KeyInput, MeshOptions, PlayerExtension, Stage};
pub use flint_core::quality::{GpuInfo, QualitySettings, QualityValue};
pub use flint_geometry::ray_mesh::{RayHit, RayMesh, RayScene};
pub use flint_render::GroundFog;
// A water body's mesh (ADR 0094): flint-geometry's plain data since #1741,
// which the ocean package draws; here at its old paths for a release
pub use flint_geometry::water_body::{
    river_points, RiverPoint, WaterBodyLook, WaterBodyMesh, WaterVertex,
};
pub use flint_script::{Projector, ScreenPoint, View};
// The ground: flint-geometry's plain data (#1615, #1623), which the terrain
// package and a game's own ground both make
pub use flint_geometry::{ground::GroundField, heightmap::Heightmap};
pub use hitch_args::{HitchArgs, HitchClass, HitchGate};
pub use load_args::LoadReportArgs;
pub use pass_knob_args::PassKnobArgs;
pub use perf_report_args::PerfReportArgs;
pub use play_options::{parse_tilt, PlayOptions, Query};
#[cfg(not(target_arch = "wasm32"))]
pub use player_app::expression_feed::ExpressionListener;
pub use player_app::expression_feed::{ExpressionFeed, ExpressionTimeline, TimedState};
pub use player_app::fonts::project_font_definitions;
pub use player_app::frame_rate::FrameRateSetting;
pub use player_app::headless_game::{
    apply_look, CaptureStart, HeadlessGame, LookRequest, ScriptLook, Skipped, PRESENTATION_ONLY,
    SCRIPT_SEED,
};
#[cfg(not(target_arch = "wasm32"))]
pub use player_app::headless_hud::HeadlessHud;
pub use player_app::input_checks::CheckOutcome;
pub use player_app::input_script::{Applied, InputScript, PointerEvent, ScriptEvent};
#[cfg(not(target_arch = "wasm32"))]
pub use player_app::inspect::InspectListener;
/// The perf readout's phases, and the phase each stage is counted in (#2260)
pub use player_app::perf::{Phase, STAGE_PHASES};
/// A host's store for the player's pictures (#2352): Android's media store
pub use player_app::pictures::{write_picture, PictureStore, StoreAsk, StoredPicture};
pub use player_app::playtest::{
    run as playtest, Ended as PlaytestEnded, Failure as PlaytestFailure, PlaytestOptions,
    PlaytestReport, SaveReport as PlaytestSave, StageWorld, DEFAULT_STEP as PLAYTEST_STEP,
};
pub use player_app::playtest_warnings::warning_layer as playtest_warning_layer;
pub use player_app::render_scale::{RenderScaleSetting, WEB_DPR_CAP};
pub use player_app::scene_loading::{load_user_styles, post_process_config_from_def};
pub use player_app::script_commands::apply_camera_overrides;
pub use player_app::style_commands::{
    reset_post_style, set_post_style, set_post_style_param, Easing, SceneStyles, StyleApplied,
    StyleTweens, TweenStep, LOOK_FADED, POST_STYLE_CHANGED, POST_STYLE_TWEEN_DONE, STYLE_CHANGED,
    STYLE_TWEEN_DONE,
};
pub use player_app::trace::TraceSetup;
#[cfg(target_arch = "wasm32")]
pub use player_app::web_pacing::coarse_pointer as web_coarse_pointer;
#[cfg(target_arch = "wasm32")]
pub use player_app::web_page::begin as web_begin;
#[cfg(target_arch = "wasm32")]
pub use player_app::web_startup::when_first_frames_shown as web_when_first_frames_shown;
#[cfg(target_arch = "wasm32")]
pub use player_app::web_startup::WEB_CANVAS_ID;
#[cfg(not(target_arch = "wasm32"))]
pub use player_app::world_dump::WorldDump;
pub use player_app::ProcGenMode;
pub use player_app::StatsView;
pub use player_app::{CaptureConfig, GameCore, LaunchOptions, PlayerApp, PostSet, SceneSettings};
pub use player_args::{launch, launch_bundle, PlayerArgs, PlayerCli, Prepared};
pub use points_args::PointsArgs;
pub use present_args::PresentArgs;
#[cfg(not(target_arch = "wasm32"))]
pub use provenance::git_state;
pub use provenance::Provenance;
pub use record_args::RecordArgs;
pub use trace_args::TraceArgs;
pub use window_args::WindowArgs;

/// Settle a scene file just loaded from `path`, as every host does before
/// anything reads it (#686, #1558): each package of the run checks and
/// fills in its own tables (living's `[living]` and `[wooze]`, a preset
/// named laid in, `Registry::settle_scene`). An error refuses the scene.
pub fn settle_scene(
    scene: &mut flint_scene::SceneFile,
    path: &std::path::Path,
) -> flint_core::Result<()> {
    packages::registry().settle(scene, path)
}

/// A script system with the player's whole API: flint-script's core and
/// the modules the run's packages registered (`living`, `wooze`, `debug`,
/// `conducted`; #698, #1552), declared and not yet enabled. A host enables
/// a module where the subsystem that owns it runs (`GameCore` does, for the
/// player and `flint render --scripts`); `flint script api` and `flint
/// script check` list and check against this one.
pub fn script_system() -> flint_script::ScriptSystem {
    let mut system = flint_script::ScriptSystem::new();
    let registry = packages::registry();
    for module in registry.modules() {
        system.declare_module(module);
    }
    // The views `show_debug_view` names (#1859)
    if let Some(views) = registry.debug_views() {
        system.set_debug_views(views.names());
    }
    system
}
