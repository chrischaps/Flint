//! `flint playtest` (#714): the player's own frames with no window, no GPU
//! and no sound, stepped on a fixed clock until the run says how it went.
//!
//! It is the player, not a capture: a [`PlayerApp`] brought up as
//! `flint-player` brings one up (the scene's schemas through the one
//! resolver, its settings, `enter_scene`), then ticked frame by frame, so
//! physics, the character controller, scripts, animation, particles,
//! transitions and the input script all run as they do in play. What it
//! leaves out is presentation: the window, the renderer and the sound
//! device. A model is not loaded (nothing draws it); a sound is (a missing
//! file still warns). Saves stay in memory: a playtest starts from no save
//! file, or from the one `save_from` names (#1193), and writes none. Hot
//! reload is off, and `random()` is seeded.
//!
//! The run ends at the first of: a script's `test_pass()` or `test_fail()`,
//! `quit_game()`, a failed scene transition, `exit_after` (the end of a
//! run that passes if nothing failed) or `timeout` (the end of a run that
//! was meant to end itself first, a failure). With neither given the run
//! ends at [`DEFAULT_EXIT_AFTER`]: an `exit_after`, unless a test script
//! may call `test_pass()`, when it is a `timeout` (#1663): that script
//! decides the run, so reaching the end without its verdict fails. It fails on a failed
//! assertion, `test_fail`, an input-script `expect` or `wait` that didn't
//! hold, any script error, a failed transition, a timeout, and under
//! `strict` any warning while the scene loaded. The [`PlaytestReport`] is
//! the same bytes for the same run: everything in it is on game time, and
//! the wall clock only with `timings`.
//!
//! A run can be staged (#2315), as `flint render --set` stages a picture:
//! `stage` writes into the first scene's world after it loads and settles,
//! before anything binds it or a script's `on_init` runs, and `post_sets`
//! are laid over every post config the run makes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use flint_core::sound::SoundReport;
use serde::Serialize;
use serde_json::Value;

use super::input_checks::CheckOutcome;
use super::playtest_warnings::{self as warnings, Phase, Warning};
use super::scene_entry::SceneEntry;
use super::{PlayerApp, PostSet};

/// What a run writes into the first scene's world before it starts
/// (#2315): `flint playtest --set <entity>.<component>.<field>=v`, which the
/// CLI checks against the world and the component's schema as `flint render
/// --set` does. An error is the run's start failure.
#[derive(Clone)]
#[allow(clippy::type_complexity)]
pub struct StageWorld(
    pub  std::sync::Arc<
        dyn Fn(&mut flint_ecs::FlintWorld, &flint_schema::SchemaRegistry) -> anyhow::Result<()>
            + Send
            + Sync,
    >,
);

impl std::fmt::Debug for StageWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StageWorld(..)")
    }
}

/// The step when none is given: the player's fixed physics step.
pub const DEFAULT_STEP: f64 = 1.0 / 60.0;
/// How long a run lasts when it says neither `exit_after` nor `timeout`:
/// its `exit_after`, or its `timeout` when a test script may call
/// `test_pass()` ([`EndRule`]).
pub const DEFAULT_EXIT_AFTER: f64 = 10.0;

/// When a run ends, from `exit_after`, `timeout` and its test scripts.
#[derive(Debug, Clone, PartialEq)]
struct EndRule {
    exit_after: Option<f64>,
    timeout: Option<f64>,
    /// The test scripts that may call `test_pass()`, as shown, when the
    /// run gave neither time: the default end is then a timeout (#1663).
    awaits_verdict: Vec<String>,
}

impl EndRule {
    /// `exit_after` and `timeout` as given; with neither, the default end,
    /// a timeout when `awaits_verdict` names a script.
    fn of(options: &PlaytestOptions, awaits_verdict: Vec<String>) -> Self {
        match (options.exit_after, options.timeout) {
            (None, None) if !awaits_verdict.is_empty() => Self {
                exit_after: None,
                timeout: Some(DEFAULT_EXIT_AFTER),
                awaits_verdict,
            },
            (None, None) => Self {
                exit_after: Some(DEFAULT_EXIT_AFTER),
                timeout: None,
                awaits_verdict: Vec::new(),
            },
            (exit_after, timeout) => Self {
                exit_after,
                timeout,
                awaits_verdict: Vec::new(),
            },
        }
    }

    /// The timeout failure's words.
    fn timeout_message(&self, now: f64) -> String {
        let at = self.timeout.unwrap_or(now);
        if self.awaits_verdict.is_empty() {
            format!(
                "the run did not end itself (test_pass(), test_fail() or quit_game()) by {at} s"
            )
        } else {
            format!(
                "no verdict by the default end, {at} s: {} calls test_pass(), so the run waits for it; \
                 give --timeout for longer, or --exit-after to pass at the end without one",
                self.awaits_verdict.join(", ")
            )
        }
    }
}

/// What to play and how.
#[derive(Debug, Clone)]
pub struct PlaytestOptions {
    /// The scene, as a path.
    pub scene: String,
    /// `--schemas` (the whole list); empty: the scene's project's.
    pub schemas: Vec<String>,
    /// An input script's path.
    pub input_script: Option<String>,
    /// The device leaned from the start, `(roll, pitch)` degrees (#2404),
    /// as `--tilt` leans it; an input script's `tilt` lines lean it after.
    pub tilt: Option<(f32, f32)>,
    /// The playtest's own Rhai checks (#1192), each attached to an entity
    /// it spawns in every scene (`playtest`, `playtest_2` ...): the whole
    /// script API and the `test_*` functions, with nothing in the scene.
    pub test_scripts: Vec<PathBuf>,
    /// An expression timeline (#1776): its states reach the scripts'
    /// `on_expression` at their game times, as `flint-player
    /// --expression-timeline` plays them, on the playtest's stepped clock.
    pub expression_timeline: Option<String>,
    /// Game seconds a frame.
    pub frame_step: f64,
    /// `random()`'s seed; `None` is the player's stepped-run seed.
    pub seed: Option<u64>,
    /// End here, passing if nothing failed.
    pub exit_after: Option<f64>,
    /// End here as a failure: the run should have ended itself by then
    /// (`test_pass()`, `quit_game()`).
    pub timeout: Option<f64>,
    /// A warning while the scene loads fails the run.
    pub strict: bool,
    /// Entities whose components the report holds at the end, by name.
    pub dump: Vec<String>,
    /// Put wall-clock times in the report (then no two runs are alike).
    pub timings: bool,
    /// The screen in pixels: a rendered run's frame. Scripts see it in
    /// points, `screen / pixels_per_point`.
    pub screen: (f32, f32),
    /// Pixels a point (#2100), as `flint-player --pixels-per-point` and a
    /// shot list's `points_wide` set it: the HUD, egui and point-sized
    /// styles (ASCII cells) draw at this scale. `None` (the default) is the
    /// project's `[project.ui]` layout over `screen` (#2113), else a point
    /// a pixel.
    pub pixels_per_point: Option<f32>,
    /// Draw every frame offscreen (#1191): models load, the HUD is painted,
    /// and screenshots and `frame` checks see what was drawn.
    pub render: bool,
    /// Write the frame at `screenshot_at` (or every `screenshot_every`
    /// from it, numbered) as a PNG here; needs `render`.
    pub screenshot: Option<PathBuf>,
    pub screenshot_at: f64,
    pub screenshot_every: Option<f64>,
    /// Where a script's `save_screenshot` and the `screenshot` action keep
    /// their pictures (#2349); `None` is `flint-playtest-pictures` under the
    /// temp folder, never the player's own pictures folder.
    pub pictures_dir: Option<PathBuf>,
    /// Start from this save file (#1193): its text is the default slot's,
    /// loaded as the player loads a save (its version, the scripts'
    /// `on_persist_migrate`, a file that doesn't parse), and the file is
    /// never written.
    pub save_from: Option<PathBuf>,
    /// Written into the first scene's world before it starts (#2315):
    /// after its load and the packages' settle, before the scene enters,
    /// so its subsystems are built from it and `on_init` reads it. A
    /// transition's scene is as its file says.
    pub stage: Option<StageWorld>,
    /// Post and style keys laid over every post config the run makes
    /// (#2315), as [`LaunchOptions::post_sets`](super::LaunchOptions::post_sets).
    pub post_sets: Vec<PostSet>,
}

impl PlaytestOptions {
    pub fn new(scene: impl Into<String>) -> Self {
        Self {
            scene: scene.into(),
            schemas: Vec::new(),
            input_script: None,
            tilt: None,
            test_scripts: Vec::new(),
            expression_timeline: None,
            frame_step: DEFAULT_STEP,
            seed: None,
            exit_after: None,
            timeout: None,
            strict: false,
            dump: Vec::new(),
            timings: false,
            screen: (1280.0, 720.0),
            pixels_per_point: None,
            render: false,
            screenshot: None,
            screenshot_at: 0.0,
            screenshot_every: None,
            pictures_dir: None,
            save_from: None,
            stage: None,
            post_sets: Vec::new(),
        }
    }
}

/// How the run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// It reached `exit_after`.
    ExitAfter,
    /// A script called `test_pass()`.
    TestPass,
    /// A script called `test_fail()`.
    TestFail,
    /// A script called `quit_game()`.
    QuitGame,
    /// It reached `timeout` without ending itself.
    Timeout,
    /// A scene transition failed.
    SceneFailed,
    /// The scene didn't start.
    StartFailed,
}

/// One reason the run failed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Failure {
    /// `assertion`, `test_fail`, `check`, `script_error`, `scene`,
    /// `timeout`, `start`, `load_warning`, `screenshot` or `save_from`; `preflight` for
    /// what `flint playtest --strict` adds from `flint check`.
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// The game time it happened at, when that's known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
}

impl Failure {
    /// A failure a host adds of its own (`flint playtest --strict`'s
    /// pre-flight findings).
    pub fn new(
        kind: &'static str,
        message: impl Into<String>,
        file: Option<String>,
        line: Option<usize>,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
            file,
            line,
            at: None,
        }
    }
}

/// A script's `test_pass()` or `test_fail()`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VerdictReport {
    pub passed: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    pub file: String,
    pub entity: String,
    pub line: Option<usize>,
    pub at: f64,
}

/// One `test_assert` place.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AssertionReport {
    pub file: String,
    pub entity: String,
    pub line: Option<usize>,
    pub message: String,
    pub passed: u64,
    pub failed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_failed_at: Option<f64>,
}

/// One script error, as `flint render --report json` lists them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScriptErrorReport {
    pub file: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub entity: String,
    pub callback: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    pub message: String,
    pub count: u64,
    pub first_frame: u64,
}

/// The engine's warnings, if they were counted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WarningsReport {
    /// False when the host installed no
    /// [`warning_layer`](super::playtest_warnings::warning_layer): nothing
    /// was counted.
    pub counted: bool,
    pub at_load: u64,
    pub while_running: u64,
    pub messages: Vec<Warning>,
}

/// The run's figures, on game time; the wall clock only with `timings`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PerfReport {
    pub frames: u64,
    pub frame_step: f64,
    pub game_time: f64,
    /// Fixed physics steps that ran.
    pub fixed_steps: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wall_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wall_ms_per_frame: Option<f64>,
}

/// What a rendered run drew (#1191), on game time: the target and the
/// draws summed over its frames.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RenderReport {
    /// The frame, in pixels.
    pub width: u32,
    pub height: u32,
    /// Pixels a point (#2100), left out at 1 so a report of a run at one
    /// pixel a point keeps its bytes.
    #[serde(skip_serializing_if = "one_pixel_a_point")]
    pub pixels_per_point: f32,
    /// Frames drawn: every frame the run stepped.
    pub frames: u64,
    /// The renderer's draw calls summed over the frames (the F2 overlay's
    /// `Draw calls`), and the draws the culls left out.
    pub draw_calls: u64,
    pub culled_draws: u64,
}

fn one_pixel_a_point(ppp: &f32) -> bool {
    *ppp == 1.0
}

/// A screenshot the run wrote.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScreenshotReport {
    /// As asked for, `/`-separated.
    pub file: String,
    /// The game time of the frame it holds.
    pub at: f64,
    pub width: u32,
    pub height: u32,
}

/// The save a run started from (`save_from`, #1193), and what the run left
/// of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SaveReport {
    /// The file, as given.
    pub file: String,
    /// What the load found: `read`, or `corrupt` (the text didn't parse,
    /// the store began empty and scripts see `persist_corrupt()`).
    pub loaded: &'static str,
    /// The keys read.
    pub keys: usize,
    /// The version the file was saved at (`[meta] version`, 0 with none).
    pub version: i64,
    /// The game's version (`[project] save_version`): a file below it is
    /// migrated by the scripts' `on_persist_migrate(from)`.
    pub game_version: i64,
    /// The data's version at the end: the game's once migrated.
    pub version_at_end: i64,
    /// Why it didn't parse, when it didn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The file holds the bytes it held before the run.
    pub untouched: bool,
}

/// Everything a playtest found, as `flint playtest` writes it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaytestReport {
    pub scene: String,
    pub passed: bool,
    pub ended: Ended,
    pub game_time: f64,
    pub frames: u64,
    /// Every reason it failed, in the order of the lists below.
    pub failures: Vec<Failure>,
    pub verdict: Option<VerdictReport>,
    pub assertions: Vec<AssertionReport>,
    /// The input script's `expect` and `wait` lines.
    pub checks: Vec<CheckOutcome>,
    pub script_errors: Vec<ScriptErrorReport>,
    pub warnings: WarningsReport,
    /// The test scripts whose verdict the run waited for (#1663): with
    /// neither `exit_after` nor `timeout` given, a test script that may
    /// call `test_pass()` makes the default end a timeout, and this names
    /// it. Empty (and left out) otherwise.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub awaits_verdict: Vec<String>,
    /// What scripts gave `test_log`, each key's last value.
    pub log: BTreeMap<String, Value>,
    /// The `persist_*` store at the end.
    pub persist: BTreeMap<String, Value>,
    /// The entities asked for by name, their components at the end; an
    /// entity that isn't there is `null`.
    pub entities: BTreeMap<String, Value>,
    pub perf: PerfReport,
    /// What became of the sounds asked for (#2076): a playtest has no
    /// mixer, so it counts the plays asked of it and names each sound and
    /// bus that isn't one. Left out when nothing was asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundReport>,
    /// Each subsystem's exit lines by its name (#2385), what
    /// `flint-player --exit-after` prints after its own: `"audio":
    /// ["[sound] ..."]`, a package's own. Said for a run that must repeat
    /// (`ReportCtx::repeatable`) unless `timings`. Left out when none says
    /// anything.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub subsystems: BTreeMap<String, Vec<String>>,
    /// What was drawn, with `render`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render: Option<RenderReport>,
    /// The screenshots written, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<ScreenshotReport>,
    /// The save the run started from, with `save_from`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save: Option<SaveReport>,
}

impl PlaytestReport {
    /// One line a failure, for a terminal.
    pub fn failure_lines(&self) -> Vec<String> {
        self.failures
            .iter()
            .map(|f| {
                let place = match (&f.file, f.line) {
                    (Some(file), Some(line)) => format!("{file}:{line}: "),
                    (Some(file), None) => format!("{file}: "),
                    _ => String::new(),
                };
                let at = f.at.map(|t| format!(" (t={t:.3} s)")).unwrap_or_default();
                format!("{}: {place}{}{at}", f.kind, f.message)
            })
            .collect()
    }
}

/// The report of a run that didn't start.
fn not_started(options: &PlaytestOptions, why: String) -> PlaytestReport {
    let messages = warnings::end();
    PlaytestReport {
        scene: options.scene.clone(),
        passed: false,
        ended: Ended::StartFailed,
        game_time: 0.0,
        frames: 0,
        failures: vec![Failure {
            kind: "start",
            message: why,
            file: None,
            line: None,
            at: None,
        }],
        verdict: None,
        assertions: Vec::new(),
        checks: Vec::new(),
        script_errors: Vec::new(),
        warnings: warnings_report(messages),
        awaits_verdict: Vec::new(),
        log: BTreeMap::new(),
        persist: BTreeMap::new(),
        entities: BTreeMap::new(),
        perf: PerfReport {
            frames: 0,
            frame_step: options.frame_step,
            game_time: 0.0,
            fixed_steps: 0,
            wall_ms: None,
            wall_ms_per_frame: None,
        },
        sound: None,
        subsystems: BTreeMap::new(),
        render: None,
        screenshots: Vec::new(),
        save: None,
    }
}

fn warnings_report(messages: Vec<Warning>) -> WarningsReport {
    WarningsReport {
        counted: warnings::counting(),
        at_load: messages.iter().map(|w| w.at_load).sum(),
        while_running: messages.iter().map(|w| w.while_running).sum(),
        messages,
    }
}

/// Bring the scene up as `flint-player` would, with no window or sound.
pub(crate) fn start(options: &PlaytestOptions) -> anyhow::Result<PlayerApp> {
    if options.frame_step.is_nan() || options.frame_step <= 0.0 {
        anyhow::bail!("--frame-step must be over 0 (got {})", options.frame_step);
    }
    if let Some(ppp) = options.pixels_per_point {
        if !ppp.is_finite() || ppp <= 0.0 {
            anyhow::bail!("--pixels-per-point must be over 0 (got {ppp})");
        }
    }
    if options.screenshot.is_some() && !options.render {
        anyhow::bail!("--screenshot needs --render: a playtest without it draws no frame");
    }
    if let Some(every) = options.screenshot_every {
        if every.is_nan() || every <= 0.0 {
            anyhow::bail!("--screenshot-every must be over 0 (got {every})");
        }
    }
    // Cleaned, as `flint play` cleans it (#1703): `../x.scene.toml` from a
    // subfolder is the project's scene, seen from where it really is
    let scene = flint_core::project::clean_path(Path::new(&options.scene))
        .to_string_lossy()
        .into_owned();
    let scene_path = Path::new(&scene);
    // Only the packages this player has bring their schemas (#1529)
    let schema_dirs = crate::packages::built_schema_dirs(flint_core::project::schema_dirs(
        Some(scene_path),
        &options.schemas,
    )?);
    let mut registry = flint_schema::SchemaRegistry::load_from_directories(&schema_dirs.dirs)
        .context("Failed to load schemas")?;
    registry.set_packages(schema_dirs.packages.clone());
    crate::packages::mark_built_without(&mut registry);
    for script in &options.test_scripts {
        if !flint_core::vfs::exists(script) {
            anyhow::bail!(
                "--test-script: no file at {}",
                flint_core::project::shown(script)
            );
        }
    }
    let input_script = options
        .input_script
        .as_deref()
        .map(crate::InputScript::load)
        .transpose()?;
    // Read before the scene, as the player reads it, so a bad timeline
    // fails the start before anything loads. No socket: a playtest steps
    // as fast as it can, so nothing outside could time a state to it
    let expression_feed =
        crate::ExpressionFeed::open(options.expression_timeline.as_deref(), None)?;
    let save_seed = options
        .save_from
        .as_deref()
        .map(|file| {
            let text = flint_core::vfs::read_to_string(file)
                .with_context(|| format!("--save-from: cannot read {}", file.display()))?;
            anyhow::Ok(flint_runtime::SaveText {
                text,
                from: shown(file),
                old_place: false,
            })
        })
        .transpose()?;
    let (mut world, mut scene_file) = flint_scene::load_scene(&scene, &registry)
        .with_context(|| flint_scene::load_failed(&scene))?;
    crate::settle_scene(&mut scene_file, scene_path)
        .with_context(|| flint_scene::load_failed(scene_path))?;
    // Staged (#2315) where `flint render --set` lays its fields: loaded and
    // settled, nothing bound, no script started
    if let Some(stage) = &options.stage {
        (stage.0)(&mut world, &registry)?;
    }

    let scene_at = scene_path.to_path_buf();
    let mut app = PlayerApp::with_audio(
        world,
        scene,
        false,
        None,
        scene_file.scene.input_config.clone(),
        // A mixer with no device on the game clock (#2070): a script that
        // waits on a sound does here what it does in the game
        flint_package::sound::Output::Stepped,
    );
    // The run's scale: the one asked for, else the project's layout over
    // the frame (#2113), held for the run as a window's would be until it
    // is resized; neither is a point a pixel, as before either existed
    let ppp = options.pixels_per_point.or_else(|| {
        app.core
            .project
            .ui_points
            .map(|ui| ui.pixels_per_point(options.screen.0, options.screen.1))
    });
    let launch = &mut app.launch;
    launch.saves_in_memory = true;
    launch.save_seed = save_seed;
    // A playtest keeps its pictures out of the player's own folder (#2349)
    launch.pictures_dir = Some(
        options
            .pictures_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("flint-playtest-pictures")),
    );
    // The screen scripts see is in points; the frame stays its pixels
    launch.headless_screen = Some(screen_points(options.screen, ppp.unwrap_or(1.0)));
    launch.window_size = (options.screen.0 as u32, options.screen.1 as u32);
    // Held whatever it is: an asked-for 1 is not the project's layout
    launch.pixels_per_point = ppp;
    // An unattended run writes nothing beside the game
    launch.procgen_disk_cache = false;
    launch.scene_file_writable = false;
    // The scene's own `look` of a left-out package names it (#2017)
    crate::packages::leave_out_looks(&scene_at, &schema_dirs);
    app.launch.post_sets = options.post_sets.clone();
    app.apply_scene_settings(&scene_file);
    // A style key read against the scene's user styles, now registered,
    // as `flint render --set` reads one: a typo fails the start
    for set in &options.post_sets {
        if let PostSet::Style(word) = set {
            flint_render::stylize::StyleSpec::parse(word, &app.core.styles)
                .map_err(|e| anyhow::anyhow!("--set {}: {e}", word.replacen(':', ".", 1)))?;
        }
    }
    app.capture.input_script = input_script;
    if let Some((roll, pitch)) = options.tilt {
        app.input.set_tilt_angles(roll, pitch);
    }
    app.launch.test_scripts = options.test_scripts.clone();
    // The run's, as the player's: a subsystem from the first scene on
    app.launch.expression_feed = expression_feed;
    app.capture.path = options.screenshot.clone();
    app.capture.at = options.screenshot_at;
    app.capture.every = options.screenshot_every;
    app.step_frames(Some(options.frame_step), options.seed);
    app.set_schemas(registry, schema_dirs);
    // Every named event, for the input script's `event` lines
    app.core.event_log = Some(Vec::new());
    // A rendered run (#1191): a renderer on an offscreen target before the
    // scene enters, so its models, styles and fonts load onto it
    if options.render {
        let (w, h) = target_size(options);
        app.use_offscreen(super::offscreen::lend(w, h).context("--render")?);
    }
    if let Err(e) = app.enter_scene(SceneEntry::Start) {
        finish(app);
        return Err(e).context("the scene did not start");
    }
    Ok(app)
}

/// A path as a report says it, the same on every platform.
fn shown(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// What became of the `save_from` file: what loading it found, the data's
/// version now, and whether the file still holds what it held.
fn save_report(app: &PlayerApp, options: &PlaytestOptions) -> Option<SaveReport> {
    let file = options.save_from.as_deref()?;
    let before = app.launch.save_seed.as_ref()?;
    let store = &app.core.store;
    let mut report = SaveReport {
        file: shown(file),
        loaded: "read",
        keys: 0,
        version: 0,
        game_version: store.game_version(),
        version_at_end: store.version(),
        error: None,
        untouched: flint_core::vfs::read_to_string(file).ok().as_deref()
            == Some(before.text.as_str()),
    };
    match &app.saves.loaded {
        Some(flint_runtime::Loaded::Read { keys, version, .. }) => {
            report.keys = *keys;
            report.version = *version;
        }
        Some(flint_runtime::Loaded::Corrupt(c)) => {
            report.loaded = "corrupt";
            report.error = Some(c.error.clone());
        }
        // A seed is always there to read
        _ => {}
    }
    Some(report)
}

/// The name of the entity the `n`th `--test-script` (from 0) is attached
/// to: `playtest`, then `playtest_2`, `playtest_3` ...
pub fn test_entity_name(n: usize) -> String {
    match n {
        0 => TEST_ENTITY.to_string(),
        n => format!("{TEST_ENTITY}_{}", n + 1),
    }
}

/// What the first `--test-script`'s entity is called.
pub const TEST_ENTITY: &str = "playtest";

impl PlayerApp {
    /// The `--test-script`s that may call `test_pass()` (#1663), as shown:
    /// a call or the name as a string anywhere in the file, read from the
    /// AST each attached script loaded with. Asked once, after the start.
    fn test_scripts_awaited(&self, options: &PlaytestOptions) -> Vec<String> {
        options
            .test_scripts
            .iter()
            .enumerate()
            .filter(|(n, _)| {
                self.core
                    .world
                    .get_id(&test_entity_name(*n))
                    .is_some_and(|id| self.core.script.may_call(id, "test_pass"))
            })
            .map(|(_, path)| flint_core::project::shown(path))
            .collect()
    }

    /// Spawn an entity for each of `launch.test_scripts` (#1192) and attach
    /// the script to it, as given (not searched for), after the scene's
    /// scripts are pointed at and before they initialize, so its top level
    /// and `on_init` run with theirs. Each scene the run enters gets them
    /// afresh (a transition drops the old world's): a script's variables
    /// start over there, its `test_*` records don't. The entity has a
    /// `script` component naming the file and nothing else; a scene that
    /// already has an entity of the name gets a `load` script error.
    pub(super) fn attach_test_scripts(&mut self) {
        for (n, path) in self.launch.test_scripts.clone().iter().enumerate() {
            let name = test_entity_name(n);
            let shown = flint_core::project::shown(path);
            let id = match self.core.world.spawn(name.clone()) {
                Ok(id) => id,
                Err(_) => {
                    self.core
                        .script
                        .record_error(flint_script::errors::Failure::load(
                            &shown,
                            &name,
                            &format!(
                                "--test-script: the scene already has an entity named `{name}`"
                            ),
                        ));
                    continue;
                }
            };
            let mut script = toml::map::Map::new();
            script.insert("source".into(), toml::Value::String(shown));
            let _ =
                self.core
                    .world
                    .set_component(id, flint_core::components::SCRIPT, script.into());
            self.core.script.attach_script_file(id, &name, path);
        }
    }
}

/// The screen scripts see, in points: the frame's pixels over the run's
/// pixels a point (#2100).
fn screen_points(screen: (f32, f32), ppp: f32) -> (f32, f32) {
    (screen.0 / ppp, screen.1 / ppp)
}

/// A rendered run's target in pixels: `screen`, whatever the scale.
fn target_size(options: &PlaytestOptions) -> (u32, u32) {
    (
        options.screen.0.round().max(1.0) as u32,
        options.screen.1.round().max(1.0) as u32,
    )
}

/// The run is over: its offscreen target, if it drew on one, goes back for
/// the next run once the player that drew into it is gone.
fn finish(app: PlayerApp) {
    // A picture asked for on the last frame hears why it was never taken
    #[cfg(not(target_arch = "wasm32"))]
    let app = {
        let mut app = app;
        app.finish_frame_grabs();
        app
    };
    let gpu = app.offscreen();
    drop(app);
    if let Some(gpu) = gpu {
        super::offscreen::give_back(gpu);
    }
}

/// Play `options.scene` headless until it ends, and say how it went.
/// A run that can't start (a frame step of 0, a scene that doesn't load)
/// is a report too, `ended: start_failed`.
pub fn run(options: &PlaytestOptions) -> PlaytestReport {
    // One playtest at a time counts warnings (tests run several)
    let _one = warnings::exclusive();
    // A script's file changing mid-run is not part of the run
    flint_core::file_watch::disable();
    warnings::begin(Phase::Load);
    let wall = web_time::Instant::now();
    let mut app = match start(options) {
        Ok(app) => app,
        Err(e) => return not_started(options, format!("{e:#}")),
    };
    warnings::set_phase(Phase::Run);

    let end = EndRule::of(options, app.test_scripts_awaited(options));
    let mut frames = 0u64;
    let mut fixed_steps = 0u64;
    let mut drawn = options.render.then(|| {
        let (width, height) = target_size(options);
        RenderReport {
            width,
            height,
            pixels_per_point: app.launch.pixels_per_point.unwrap_or(1.0),
            frames: 0,
            draw_calls: 0,
            culled_draws: 0,
        }
    });
    let ended = loop {
        // The run's clock (#1760): --exit-after and --timeout count from
        // the first frame, as a take's do
        let now = app.core.run_time();
        if let Some(t) = end.exit_after {
            if now + 1e-9 >= t {
                break Ended::ExitAfter;
            }
        }
        if let Some(t) = end.timeout {
            if now + 1e-9 >= t {
                break Ended::Timeout;
            }
        }
        app.tick();
        frames += 1;
        fixed_steps += app.core.fixed_steps as u64;
        if let Some(drawn) = &mut drawn {
            app.render_offscreen();
            drawn.frames += 1;
            if let Some(renderer) = &app.scene_renderer {
                let stats = renderer.collect_stats();
                drawn.draw_calls += stats.draw_calls as u64;
                drawn.culled_draws += stats.culled_draws as u64;
            }
        }
        if app.core.script.test_decided() {
            let passed = app
                .core
                .script
                .test_record()
                .verdict
                .is_some_and(|v| v.passed);
            break if passed {
                Ended::TestPass
            } else {
                Ended::TestFail
            };
        }
        if app.outcome.scene_failure.is_some() {
            break Ended::SceneFailed;
        }
        if app.outcome.exit_requested {
            break Ended::QuitGame;
        }
    };
    let now = app.core.run_time();
    if let Some(script) = &mut app.capture.input_script {
        script.finish(now);
    }
    let wall_ms = wall.elapsed().as_secs_f64() * 1000.0;
    let messages = warnings::end();
    let mut report = report(
        &app,
        options,
        &end,
        ended,
        frames,
        fixed_steps,
        messages,
        wall_ms,
    );
    report.render = drawn;
    report.save = save_report(&app, options);
    if let Some(save) = report.save.as_ref().filter(|s| !s.untouched) {
        report.failures.push(Failure::new(
            "save_from",
            "the save file the run started from changed during it".to_string(),
            Some(save.file.clone()),
            None,
        ));
        report.passed = false;
    }
    finish(app);
    report
}

#[allow(clippy::too_many_arguments)]
fn report(
    app: &PlayerApp,
    options: &PlaytestOptions,
    end: &EndRule,
    ended: Ended,
    frames: u64,
    fixed_steps: u64,
    messages: Vec<Warning>,
    wall_ms: f64,
) -> PlaytestReport {
    let now = app.core.clock.total_time;
    let record = app.core.script.test_record();
    let mut failures = Vec::new();

    for a in record.failed_assertions() {
        failures.push(Failure {
            kind: "assertion",
            message: format!(
                "{} (failed {} of {} times)",
                a.message,
                a.failed,
                a.failed + a.passed
            ),
            file: Some(a.file.clone()),
            line: a.line,
            at: a.first_failed_at,
        });
    }
    if let Some(v) = record.verdict.as_ref().filter(|v| !v.passed) {
        failures.push(Failure {
            kind: "test_fail",
            message: v.message.clone(),
            file: Some(v.file.clone()),
            line: v.line,
            at: Some(v.at),
        });
    }
    let checks: Vec<CheckOutcome> = app
        .capture
        .input_script
        .as_ref()
        .map(|s| s.outcomes().to_vec())
        .unwrap_or_default();
    for c in checks.iter().filter(|c| !c.passed) {
        failures.push(Failure {
            kind: "check",
            message: super::input_checks::describe(c),
            file: options.input_script.clone(),
            line: Some(c.line),
            at: Some(c.at),
        });
    }
    let errors = app.core.script.errors();
    let script_errors: Vec<ScriptErrorReport> = errors
        .all()
        .iter()
        .map(|e| ScriptErrorReport {
            file: e.file.clone(),
            line: e.line,
            column: e.column,
            entity: e.entity_name.clone(),
            callback: e.callback.clone(),
            function: e.function.clone(),
            message: e.message.clone(),
            count: e.count,
            first_frame: e.first_frame,
        })
        .collect();
    for e in &script_errors {
        failures.push(Failure {
            kind: "script_error",
            message: format!("{} in {}: {}", e.entity, e.callback, e.message),
            file: Some(e.file.clone()),
            line: e.line,
            at: None,
        });
    }
    if let Some(why) = &app.outcome.scene_failure {
        failures.push(Failure {
            kind: "scene",
            message: why.clone(),
            file: None,
            line: None,
            at: Some(now),
        });
    }
    if ended == Ended::Timeout {
        failures.push(Failure {
            kind: "timeout",
            message: end.timeout_message(now),
            file: None,
            line: None,
            at: Some(now),
        });
    }
    // The screenshots asked for that aren't on disk (#1191)
    for why in app
        .capture
        .scripted_missing()
        .into_iter()
        .chain(app.capture.flag_missing())
    {
        failures.push(Failure {
            kind: "screenshot",
            message: why,
            file: None,
            line: None,
            at: None,
        });
    }
    // A sound a script, source or trigger named that is nowhere (#2070):
    // in play a warning nobody hears, and the moment is silent. Reported
    // always, a failure under `strict`
    let sound = flint_package::sound::of(&app.core.resources)
        .map(|s| s.report())
        .filter(|s| !s.is_empty());
    if let Some(sound) = sound.as_ref().filter(|_| options.strict) {
        for (name, times) in &sound.unknown_sounds {
            failures.push(Failure {
                kind: "sound",
                message: format!(
                    "no sound '{name}' to play ({times} time{})",
                    if *times == 1 { "" } else { "s" }
                ),
                file: None,
                line: None,
                at: None,
            });
        }
    }
    if options.strict {
        for w in messages.iter().filter(|w| w.at_load > 0) {
            failures.push(Failure {
                kind: "load_warning",
                message: w.message.clone(),
                file: None,
                line: None,
                at: None,
            });
        }
    }

    let entities = options
        .dump
        .iter()
        .map(|name| {
            let value = app
                .core
                .world
                .get_id(name)
                .and_then(|id| app.core.world.get_components(id))
                .map(|c| {
                    let table: BTreeMap<&str, &toml::Value> = c
                        .component_names()
                        .into_iter()
                        .filter_map(|n| c.get(n).map(|v| (n, v)))
                        .collect();
                    serde_json::to_value(table).unwrap_or(Value::Null)
                })
                .unwrap_or(Value::Null);
            (name.clone(), value)
        })
        .collect();
    let persist = app
        .core
        .store
        .keys()
        .into_iter()
        .filter_map(|k| {
            let v = app.core.store.get(k)?;
            Some((
                k.to_string(),
                serde_json::to_value(v).unwrap_or(Value::Null),
            ))
        })
        .collect();

    // Two subsystems of one name (none of the stock ones) share its list
    let mut subsystems = BTreeMap::<String, Vec<String>>::new();
    for (name, lines) in app.subsystem_reports(!options.timings) {
        subsystems
            .entry(name.to_string())
            .or_default()
            .extend(lines);
    }

    PlaytestReport {
        scene: options.scene.clone(),
        passed: failures.is_empty(),
        ended,
        game_time: now,
        frames,
        failures,
        verdict: record.verdict.as_ref().map(|v| VerdictReport {
            passed: v.passed,
            message: v.message.clone(),
            file: v.file.clone(),
            entity: v.entity.clone(),
            line: v.line,
            at: v.at,
        }),
        assertions: record
            .assertions
            .iter()
            .map(|a| AssertionReport {
                file: a.file.clone(),
                entity: a.entity.clone(),
                line: a.line,
                message: a.message.clone(),
                passed: a.passed,
                failed: a.failed,
                first_failed_at: a.first_failed_at,
            })
            .collect(),
        checks,
        script_errors,
        warnings: warnings_report(messages),
        awaits_verdict: end.awaits_verdict.clone(),
        log: record.logged.clone(),
        persist,
        entities,
        perf: PerfReport {
            frames,
            frame_step: options.frame_step,
            game_time: now,
            fixed_steps,
            wall_ms: options.timings.then_some(wall_ms),
            wall_ms_per_frame: options.timings.then(|| wall_ms / (frames.max(1) as f64)),
        },
        render: None,
        save: None,
        sound,
        subsystems,
        screenshots: app
            .capture
            .shots
            .iter()
            .map(|s| ScreenshotReport {
                file: s.path.to_string_lossy().replace('\\', "/"),
                at: s.at,
                width: s.width,
                height: s.height,
            })
            .collect(),
    }
}
