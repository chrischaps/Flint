//! `flint playtest <scene>` (#714): play a scene headless on a fixed clock,
//! with an input script and the scripts' own `test_*` calls, and say
//! whether it passed: one report, the same bytes run to run, exit 1 on a
//! failure.
//!
//! ```bash
//! flint playtest flint-examples/phase4_runtime.scene.toml \
//!     --input-script flint-examples/playtests/phase4_runtime.input --exit-after 6
//! flint playtest scenes/level1.scene.toml --test-script playtests/coins.rhai --timeout 30
//! flint playtest scenes/level1.scene.toml --timeout 30 --report out.json
//! flint playtest scenes/level1.scene.toml --strict --dump player --json
//! flint playtest scenes/level1.scene.toml --render --screenshot out/t2.png --screenshot-at 2
//! flint playtest scenes/level1.scene.toml --set player.health.current_hp=1 \
//!     --input-script playtests/last_hit.input
//! flint playtest scenes/show.scene.toml --render --expression-timeline shots/06.timeline.json //!     --screenshot out/06.png --screenshot-at 9
//! ```
//!
//! The run is `flint_player::playtest` (the player's frames with no window,
//! GPU or sound device); this command adds the terminal's text, the
//! `--report` file and, under `--strict`, `flint check`'s findings on the
//! scene before it plays, which catch what a run with no renderer can't
//! (a model that isn't there). `--render` (#1191) draws every frame
//! offscreen through the player's renderer and HUD, so models load and
//! `--screenshot` and an input script's `screenshot` and `frame` lines see
//! what was drawn.
//!
//! `--set KEY=VALUE` (#2315) stages the run as `flint render --set` stages
//! a picture, with the same keys, parser and checks
//! ([`super::render_post::parse_set`]): `<entity>.<component>.<field>=v`
//! is written into the first scene's world after it loads and settles,
//! before its subsystems are built or a script's `on_init` runs
//! ([`stage`]); `post.<key>=v` and `<style>.<key>=v` are laid over every
//! post config the run makes, which a `--render` run draws.

use crate::check::{self, Checks, Subject};
use crate::output::{self, say};
use anyhow::{Context, Result};
use flint_player::{PlaytestFailure, PlaytestOptions, PlaytestReport};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct PlaytestArgs {
    /// The scene to play
    pub scene: String,

    #[command(flatten)]
    pub fed: FedArgs,

    /// Game seconds a frame
    #[arg(long, default_value_t = flint_player::PLAYTEST_STEP, value_name = "S")]
    pub frame_step: f64,

    /// `random()`'s seed (default: the player's stepped-run seed)
    #[arg(long)]
    pub seed: Option<u64>,

    /// End at this game time, passing if nothing failed (default 10 when
    /// neither this nor --timeout is given; then a --test-script that calls
    /// test_pass() makes that end a timeout, a failure)
    #[arg(long, value_name = "SECONDS")]
    pub exit_after: Option<f64>,

    /// Fail at this game time: the run should have ended itself by then
    /// with test_pass(), test_fail() or quit_game()
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<f64>,

    /// A warning while the scene loads fails the run, and so does any
    /// error or warning `flint check` finds in the scene first
    #[arg(long)]
    pub strict: bool,

    /// Start from this save file, loaded as the player loads a save (its
    /// version, `on_persist_migrate`, a file that doesn't parse); the run
    /// still writes nothing, and the file is left as it is
    #[arg(long, value_name = "FILE")]
    pub save_from: Option<PathBuf>,

    /// Put this entity's components at the end in the report (repeatable)
    #[arg(long, value_name = "ENTITY", action = clap::ArgAction::Append)]
    pub dump: Vec<String>,

    /// Write the JSON report to this file as well
    #[arg(long, value_name = "FILE")]
    pub report: Option<PathBuf>,

    /// Put wall-clock times in the report (two runs then differ)
    #[arg(long)]
    pub timings: bool,

    /// The screen in pixels (with --render, the frame's size). Scripts see
    /// it in points: these over --pixels-per-point, one pixel a point unless
    /// that, --points-wide / --points-high or the project's `[project.ui]`
    /// says otherwise
    #[arg(long, default_value_t = 1280)]
    pub width: u32,
    #[arg(long, default_value_t = 720)]
    pub height: u32,

    #[command(flatten)]
    pub drawn: DrawnArgs,

    /// Schema directories, later ones overriding earlier (repeatable).
    /// Without it: the project's flint.toml `schemas`, else discovery
    #[arg(long, action = clap::ArgAction::Append)]
    pub schemas: Vec<String>,
}

/// What the run is fed besides the scene, apart so the args struct stays
/// small (#990).
#[derive(clap::Args)]
pub struct FedArgs {
    /// A timed input script: keys, pads, the pointer, and `expect` / `wait`
    /// lines that check the game (the format: flint-player's
    /// `--input-script`)
    #[arg(long, value_name = "FILE")]
    pub input_script: Option<String>,

    /// The playtest's own Rhai checks (repeatable): each is attached to an
    /// entity the run spawns in every scene (`playtest`, `playtest_2` ...),
    /// with the whole script API and `test_*`, and ships with nothing
    #[arg(long, value_name = "FILE", action = clap::ArgAction::Append)]
    pub test_script: Vec<PathBuf>,

    /// Feed the scripts' `on_expression` from this timeline on the run's
    /// game clock (the format: flint-player's `--expression-timeline`)
    #[arg(long, value_name = "FILE")]
    pub expression_timeline: Option<String>,

    /// The device leaned from the start (#2404), as flint-player's --tilt:
    /// `roll,pitch` degrees from its rest. An input script's `tilt` lines
    /// lean it after
    #[arg(long, value_name = "ROLL,PITCH", allow_hyphen_values = true,
          value_parser = flint_player::parse_tilt)]
    pub tilt: Option<(f32, f32)>,

    /// Start the run staged (repeatable), as `flint render --set` stages a
    /// picture: <entity>.<component>.<field>=v written into the scene's
    /// world before any script's on_init, post.<key>=v (`flint render
    /// --list-effects`) and <style>.<key>=v (`--list-styles`) over its post
    /// processing
    #[arg(long, value_name = "KEY=VALUE", value_parser = super::render_post::parse_set,
          action = clap::ArgAction::Append)]
    pub set: Vec<super::render_post::Set>,
}

/// `--set`'s keys as the run takes them (#2315): the entity fields as one
/// [`flint_player::StageWorld`], laid in the order given and checked
/// against the world and the schemas as `flint render`'s are; the post and
/// style keys as [`flint_player::PostSet`]s. A post value past what its
/// effect is tuned for is said here once, and still drawn.
fn stage(
    sets: &[super::render_post::Set],
) -> (Option<flint_player::StageWorld>, Vec<flint_player::PostSet>) {
    use super::render_post::SetKey;
    let mut fields = Vec::new();
    let mut post = Vec::new();
    for set in sets {
        match &set.key {
            SetKey::Entity(field) => fields.push((field.clone(), set.value.clone(), set.at())),
            SetKey::Post(key) => {
                let value = super::sweep::parse_value(&set.value);
                if let Some(range) =
                    flint_schema::post_effects::param(key).and_then(|p| p.range_error(&value))
                {
                    output::progress!("warning: {}: {range} (it still draws)", set.at());
                }
                post.push(flint_player::PostSet::Post {
                    key: key.to_string(),
                    value,
                });
            }
            SetKey::Style { .. } => post.push(flint_player::PostSet::Style(
                set.style_word().expect("a style key"),
            )),
        }
    }
    let world = (!fields.is_empty()).then(|| {
        flint_player::StageWorld(std::sync::Arc::new(move |world, registry| {
            for (field, value, at) in &fields {
                field
                    .lay(world, registry, value)
                    .map_err(|e| anyhow::anyhow!("{at}: {e}"))?;
            }
            Ok(())
        }))
    });
    (world, post)
}

/// What a rendered playtest draws (#1191), apart so the args struct stays
/// small (#990).
#[derive(clap::Args)]
pub struct DrawnArgs {
    /// Draw every frame offscreen, with no window: models load, the HUD is
    /// painted, and screenshots and `frame` checks see what was drawn
    #[arg(long)]
    pub render: bool,

    /// Write the frame at --screenshot-at as a PNG here (needs --render);
    /// with --screenshot-every, numbered frames from it
    #[arg(long, value_name = "FILE")]
    pub screenshot: Option<PathBuf>,

    /// The game time of the --screenshot frame
    #[arg(long, default_value_t = 0.0, value_name = "SECONDS")]
    pub screenshot_at: f64,

    /// A --screenshot every this many game seconds from --screenshot-at
    #[arg(long, value_name = "SECONDS")]
    pub screenshot_every: Option<f64>,

    /// Where a script's save_screenshot and the screenshot key keep their
    /// pictures (needs --render); default flint-playtest-pictures in the
    /// temp folder
    #[arg(long, value_name = "DIR")]
    pub pictures_dir: Option<PathBuf>,

    /// Pixels a point (#2100), as flint-player's flag: scripts see
    /// --width / SCALE points across, and the HUD, egui and point-sized
    /// styles draw at this scale. Screenshots, `frame` checks and an input
    /// script's pointer stay in pixels (default: the project's `[project.ui]`
    /// layout, else 1)
    #[arg(long, value_name = "SCALE", conflicts_with_all = ["points_wide", "points_high"])]
    pub pixels_per_point: Option<f32>,

    /// The screen's width in points, as a shot list's `points_wide` and
    /// flint.toml's `[project.ui] points_wide` say it: --pixels-per-point
    /// is --width / N
    #[arg(long, value_name = "N")]
    pub points_wide: Option<f32>,

    /// The screen's height in points (#2113): --pixels-per-point is
    /// --height / N, or with --points-wide the smaller of the two, so the
    /// layout fits
    #[arg(long, value_name = "N")]
    pub points_high: Option<f32>,
}

impl DrawnArgs {
    /// Pixels a point from `--pixels-per-point`, or `--points-wide` /
    /// `--points-high` over the frame's `width` x `height` in pixels.
    /// `None` when no flag says: the project's `[project.ui]`, else 1.
    pub fn pixels_per_point(&self, width: u32, height: u32) -> Result<Option<f32>> {
        for (flag, side) in [
            ("--points-wide", self.points_wide),
            ("--points-high", self.points_high),
        ] {
            if let Some(n) = side.filter(|n| !(n.is_finite() && *n > 0.0)) {
                anyhow::bail!("{flag} must be over 0 (got {n})");
            }
        }
        let layout = flint_core::project::UiPoints::new(self.points_wide, self.points_high);
        let ppp = match (self.pixels_per_point, layout) {
            (_, Some(ui)) => ui.pixels_per_point(width as f32, height as f32),
            (Some(ppp), None) => ppp,
            (None, None) => return Ok(None),
        };
        if !(ppp.is_finite() && ppp > 0.0) {
            anyhow::bail!("--pixels-per-point must be over 0 (got {ppp})");
        }
        Ok(Some(ppp))
    }
}

/// `flint check` on the scene, under `--strict`: its findings, and a
/// failure for each error or warning.
fn preflight(args: &PlaytestArgs, report: &mut PlaytestReport) -> Result<serde_json::Value> {
    let mut subject = Subject::scene(Path::new(&args.scene), &args.schemas);
    subject.strict = true;
    subject.script_api = Some(check::scripts::ScriptApiArgs::default().api()?);
    let mut found = check::run(&subject, Checks::ALL);
    // The playtest's own scripts (#1192), held to the script API as the
    // scene's are, importing from where the scene's would. One that isn't
    // there is the run's start failure already.
    let scene = Path::new(&args.scene);
    let project = flint_core::project::Project::for_scene(scene);
    let scene_dir = scene
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let test_scripts = args
        .fed
        .test_script
        .iter()
        .filter(|path| path.is_file())
        .map(|path| {
            flint_script::check::ScriptFile::in_scene(path.clone(), project.clone(), scene_dir)
        })
        .collect();
    if let Some(api) = &subject.script_api {
        let (diagnostics, read) = check::scripts::check(api, test_scripts);
        found.diagnostics.extend(diagnostics);
        found.scripts.extend(read);
    }
    for d in &found.diagnostics {
        report.failures.push(PlaytestFailure::new(
            "preflight",
            format!("{}[{}]: {}", d.severity, d.code, d.message),
            d.file
                .as_ref()
                .map(|f| f.to_string_lossy().replace('\\', "/")),
            d.line,
        ));
    }
    report.passed = report.failures.is_empty();
    Ok(check::report::json(&found))
}

fn summary(report: &PlaytestReport) -> String {
    let mut out = format!(
        "{} {}: ended by {} at {:.3} s, {} frames\n",
        if report.passed { "PASS" } else { "FAIL" },
        report.scene,
        serde_json::to_value(report.ended)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        report.game_time,
        report.frames
    );
    let held = report.checks.iter().filter(|c| c.passed).count();
    let failed_places = report.assertions.iter().filter(|a| a.failed > 0).count();
    out.push_str(&format!(
        "  checks {held} of {} held; assertions {} places, {failed_places} failed; script errors {}; warnings {} at load, {} while running{}\n",
        report.checks.len(),
        report.assertions.len(),
        report.script_errors.len(),
        report.warnings.at_load,
        report.warnings.while_running,
        if report.warnings.counted { "" } else { " (not counted)" }
    ));
    if let Some(drawn) = &report.render {
        // The points scripts saw, when they aren't the pixels (#2100)
        let points = if drawn.pixels_per_point == 1.0 {
            String::new()
        } else {
            let ppp = drawn.pixels_per_point as f64;
            format!(
                " ({}x{} points at {} pixels a point)",
                trim(drawn.width as f64 / ppp),
                trim(drawn.height as f64 / ppp),
                trim(ppp)
            )
        };
        out.push_str(&format!(
            "  drew {} frames at {}x{}{points}, {} draw calls; {} screenshot{}\n",
            drawn.frames,
            drawn.width,
            drawn.height,
            drawn.draw_calls,
            report.screenshots.len(),
            if report.screenshots.len() == 1 {
                ""
            } else {
                "s"
            }
        ));
    }
    if let Some(save) = &report.save {
        let found = if save.loaded == "read" {
            format!(
                "read {} keys at version {} (the game's {}), at {} by the end",
                save.keys, save.version, save.game_version, save.version_at_end
            )
        } else {
            "corrupt, so the store began empty".to_string()
        };
        out.push_str(&format!(
            "  from save {}: {found}; the file {}\n",
            save.file,
            if save.untouched {
                "is untouched"
            } else {
                "changed"
            }
        ));
    }
    // The subsystems' exit lines after its own, as `--exit-after` says
    // them (#2385): the audio package's `[sound]` lines among them
    for line in report.subsystems.values().flatten() {
        out.push_str(&format!("  {line}\n"));
    }
    for line in report.failure_lines() {
        out.push_str(&format!("  {line}\n"));
    }
    out
}

/// A number as short as it reads: `1280`, `1.5`, `853.333`.
fn trim(v: f64) -> String {
    let text = format!("{v:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn run(args: PlaytestArgs) -> Result<()> {
    let mut options = PlaytestOptions::new(args.scene.clone());
    options.schemas = args.schemas.clone();
    options.input_script = args.fed.input_script.clone();
    options.test_scripts = args.fed.test_script.clone();
    options.expression_timeline = args.fed.expression_timeline.clone();
    options.tilt = args.fed.tilt;
    options.frame_step = args.frame_step;
    options.seed = args.seed;
    options.exit_after = args.exit_after;
    options.timeout = args.timeout;
    options.strict = args.strict;
    options.dump = args.dump.clone();
    options.timings = args.timings;
    options.screen = (args.width as f32, args.height as f32);
    options.pixels_per_point = args.drawn.pixels_per_point(args.width, args.height)?;
    options.render = args.drawn.render;
    options.screenshot = args.drawn.screenshot.clone();
    options.screenshot_at = args.drawn.screenshot_at;
    options.screenshot_every = args.drawn.screenshot_every;
    options.pictures_dir = args.drawn.pictures_dir.clone();
    options.save_from = args.save_from.clone();
    (options.stage, options.post_sets) = stage(&args.fed.set);

    output::progress!("playtest: {}", args.scene);
    let mut report = flint_player::playtest(&options);
    let mut document = serde_json::to_value(&report)?;
    if args.strict {
        let found = preflight(&args, &mut report)?;
        document = serde_json::to_value(&report)?;
        document["preflight"] = found;
    }
    let text = serde_json::to_string_pretty(&document)?;
    if let Some(path) = &args.report {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("--report: cannot create {}", parent.display()))?;
        }
        std::fs::write(path, format!("{text}\n"))
            .with_context(|| format!("--report: cannot write {}", path.display()))?;
    }
    if output::json() {
        output::document_text(&text);
    } else {
        say!("{}", summary(&report).trim_end());
        if let Some(path) = &args.report {
            say!("  report: {}", flint_core::project::shown(path));
        }
    }
    if report.passed {
        Ok(())
    } else {
        Err(output::failed())
    }
}
