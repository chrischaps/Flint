//! One launch for the desktop player (#705): the flags `flint play` and
//! `flint-player` share, and the steps that turn them into a running
//! `PlayerApp`. Each binary flattens [`PlayerArgs`] and calls [`launch`]
//! (`flint-player` through [`PlayerCli`], which adds `--bundle`), so a flag
//! added here reaches both and a scene plays the same under either.
//!
//! The flags the web player (`web_host.rs`, from its page's query) and
//! Android (`flint-android`, from its profile) offer too are read into a
//! [`PlayOptions`](crate::PlayOptions) ([`PlayerArgs::options`]), as theirs
//! are, and set on the app by the one `PlayOptions::apply` (#1142); what
//! else the hosts share is `PlayerApp::apply_scene_settings`.

use crate::PlayerApp;
use anyhow::{Context, Result};
use flint_core::bundle::Bundle;
use flint_core::frame_notes::NoteKind;
use flint_core::load_report::{self, LoadKind, Stage};
use flint_core::vfs;
use flint_scene::load_scene;
use flint_schema::SchemaRegistry;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use winit::event_loop::{ControlFlow, EventLoop};

/// Every flag of the desktop player but `--bundle`: `flint play` flattens
/// it whole, and `flint-player` flattens it beside `--bundle`
/// ([`PlayerCli`]), so the two take the same flags with the same help.
#[derive(clap::Args, Clone, Debug)]
pub struct PlayerArgs {
    /// Path to scene file. Without it: the project's default scene,
    /// flint.toml's `[project] scene`
    #[arg(default_value = "")]
    pub scene: String,

    /// Schema directories, later ones overriding earlier (repeatable).
    /// Without it: the project's flint.toml `schemas`, else schemas/ in the
    /// working directory, beside the scene and one level up
    #[arg(long, action = clap::ArgAction::Append)]
    pub schemas: Vec<String>,

    /// Launch in fullscreen mode
    #[arg(long)]
    pub fullscreen: bool,

    /// Optional input config overlay path
    #[arg(long)]
    pub input_config: Option<String>,

    // `--music-volume`, `--sfx-volume` and `--mute` are the audio package's
    // flags since #1619 (`flint_audio::player::VolumeArgs`)
    /// MSAA sample count for the scene passes: 1 (off) or 4 (ADR 0058)
    #[arg(long, default_value_t = 1)]
    pub msaa: u32,

    /// Don't generate procgen assets during load: show placeholders (a
    /// magenta box or texel) and swap each real asset in as the
    /// frame-budgeted queue makes it (#32)
    #[arg(long)]
    pub procgen_defer: bool,

    /// Draw the 3D scene at this fraction of the window's pixels on each
    /// side (0.25-1), upscaled under a full-resolution HUD; `auto` steps
    /// down to hold 60 fps and back up when it can (#122)
    #[arg(long, value_name = "SCALE|auto")]
    pub render_scale: Option<String>,

    /// Quality settings as `key=value,...`, applied over --msaa and
    /// --render-scale (FlintKart#55). Keys: render_scale, render_scale_auto,
    /// msaa, shadows, shadow_resolution, shadow_cascades, shadow_distance,
    /// post_process, bloom, ssao, ssao_samples, fog, volumetric, lod_scale,
    /// draw_distance_scale. Scripts change them while running with
    /// set_quality()
    #[arg(long, value_name = "KEY=VALUE,...")]
    pub quality: Option<String>,

    /// On-screen touch controls from the input config's `[touch_controls]`
    /// block (#133): `auto` shows them once a finger touches, `always`
    /// shows them and lets the mouse's left button drive them, `never`
    #[arg(long, value_name = "auto|always|never", default_value = "auto")]
    pub touch_controls: String,

    /// Stand-in safe-area insets in points, `left,top,right,bottom` (#660):
    /// what a notch or home bar would cover, for trying a HUD that reads
    /// `safe_area()` on a desktop. The touch controls keep inside them too
    #[arg(long, value_name = "L,T,R,B")]
    pub safe_area: Option<String>,

    /// Report a touch-first device to scripts (`is_touch_device()`, #660),
    /// as a phone's page or Android does from the first frame
    #[arg(long)]
    pub touch_device: bool,

    /// Stand in for a phone's tilt (#2404): the device reads `roll` degrees
    /// turned clockwise and `pitch` degrees with its top tipped away, from
    /// its rest, so an action bound to `tilt` reads it on a desktop. A
    /// script's `tilt_recenter()` makes it the rest
    #[arg(long, value_name = "ROLL,PITCH", allow_hyphen_values = true)]
    pub tilt: Option<String>,

    /// Turn on a registered style over the scene's post-processing, as
    /// `flint render --style` does (#328): `name[:key=value,...]`, e.g.
    /// `ascii`, `ascii:cell=12,ramp=blocks`, `pencil:spacing=5`,
    /// `ascii:off`. Repeatable; a later word wins. Written over every
    /// scene's `[post_process]` again after each transition, so it survives
    /// them. `--style help` lists every style and its keys
    #[arg(long = "style", value_name = "NAME[:KEY=VALUE,...]", value_parser = parse_style_word)]
    pub styles: Vec<String>,

    /// Hold the post time animated styles see (and the ocean, grain and
    /// render modes, which share it) at this many seconds
    #[arg(long, value_name = "SECONDS")]
    pub style_time: Option<f32>,

    /// Motion on twos for the whole frame (#405): every entity's drawn
    /// position and pose change only this many times a second, as does the
    /// post time styles read (12 = on twos at 24 fps; 0 = off). Over every
    /// scene's `[post_process] motion_hold`, kept through transitions
    #[arg(long, value_name = "RATE")]
    pub motion_hold: Option<f32>,

    /// GPU adapter to use (case-insensitive substring of the adapter name,
    /// e.g. "NVIDIA"). Overrides WGPU_ADAPTER_NAME; default prefers the
    /// high-performance adapter. Use --list-gpus to see names.
    #[arg(long)]
    pub gpu: Option<String>,

    /// List available GPU adapters and exit
    #[arg(long)]
    pub list_gpus: bool,

    /// Print the debug keys (#717) and exit: each key, its action and
    /// owner, what it does and when it is live, after the scene's input
    /// layers (their `[debug_keys]` rebinds, and keys the game binds,
    /// which go to the game). F1 shows the same in a running game
    #[arg(long)]
    pub list_keys: bool,

    /// With --list-keys: the table as JSON. Not a flag here (#1184): each
    /// binary sets it from its own `--json`, `flint-player`'s from
    /// `PlayerCli::json` and `flint play`'s from flint's global one, which
    /// a flag of the same name flattened in would take from it
    #[arg(skip)]
    pub json: bool,

    /// `--vsync off|mailbox|fifo`, `--frame-latency 1..3` and
    /// `--no-pacing`: how frames reach the display (#1149), over
    /// FLINT_VSYNC, FLINT_FRAME_LATENCY and FLINT_PACING
    #[command(flatten)]
    pub present: crate::PresentArgs,

    /// `--width`/`--height`, `--position`, `--borderless`, `--always-on-top`
    /// and `--no-activate`: the window's size and place, its frame, whether
    /// it stays on top and whether it takes the keyboard (#611)
    #[command(flatten)]
    pub window: crate::WindowArgs,

    /// Write a PNG of the presented frame (scene + HUD) to this path.
    /// With --screenshot-every the path becomes a numbered base name
    /// (hud.png -> hud_0001.png, hud_0002.png, ...).
    #[arg(long, value_name = "PATH")]
    pub screenshot: Option<String>,

    /// Game time in seconds at which to take the screenshot (first frame
    /// whose elapsed time reaches this value). Default 0 = first frame.
    #[arg(long, default_value_t = 0.0, value_name = "SECS")]
    pub screenshot_at: f64,

    /// Keep capturing every N seconds after --screenshot-at until exit,
    /// writing numbered files next to --screenshot
    #[arg(long, value_name = "SECS")]
    pub screenshot_every: Option<f64>,

    /// Exit the player once game time reaches this many seconds
    #[arg(long, value_name = "SECS")]
    pub exit_after: Option<f64>,

    /// Advance the game exactly this many seconds per frame, whatever the
    /// wall time. With `--screenshot-every` equal to it, every frame is
    /// written: smooth offline video however slow the capture runs.
    #[arg(long, value_name = "SECS")]
    pub frame_step: Option<f64>,

    /// Open the first scene already this many game seconds in: scripts,
    /// physics and particles run them, silently, before the first frame,
    /// over the scene's `[scene] prewarm` (0 turns it off). The run's own
    /// times (--exit-after, --screenshot-at, an input script) count from
    /// the first frame
    #[arg(long, value_name = "SECS", value_parser = parse_prewarm)]
    pub prewarm: Option<f64>,

    /// Seed scripts' `random()` and `random_range()`: one sequence, the same
    /// every run (#635). `--frame-step` seeds them too, with the seed
    /// `flint render --scripts` uses, unless this names another; without
    /// either they draw from the wall clock
    #[arg(long, value_name = "N")]
    pub seed: Option<u64>,

    /// Play every scene under a look (#279, #435): a built-in
    /// (ascii_noir, matrix, ink_wash, graphite, watercolor), a
    /// `styles/<name>.look.toml` beside the scene, or a path. Merged over the
    /// scene's `[post_process]` as `flint render --look` does
    #[arg(long, value_name = "NAME|PATH")]
    pub look: Option<String>,

    /// Draw a debug view from the first frame, as `flint render
    /// --debug-mode` does (#1770): a shading mode (wireframe, normals,
    /// depth, ...) or a package's view (physics: every collider, joint and
    /// contact; audio: each placed sound's reach and the one-shots), which
    /// its F3 panel turns off and on. A word it doesn't know lists every
    /// name
    #[arg(long, value_name = "NAME")]
    pub debug_mode: Option<String>,

    /// Draw point-sized things (ASCII cells, egui panels, the HUD) at this
    /// many pixels a point instead of the window's scale factor, so a
    /// capture is the same on any display (#435). 2 at 3840x2160 lays a
    /// 4K frame out as 1920x1080 points
    #[arg(long, value_name = "SCALE")]
    pub pixels_per_point: Option<f32>,

    /// `--points-wide N` and `--points-high N`: the HUD laid out N points
    /// across (and down) whatever the window, over flint.toml's
    /// `[project.ui]` (#2113)
    #[command(flatten)]
    pub points: crate::PointsArgs,

    /// Play timed key, gamepad and mouse input from a file (see
    /// `player_app/input_script.rs` for the format)
    #[arg(long, value_name = "FILE")]
    pub input_script: Option<String>,

    /// Play expression states from a JSON timeline on the game clock:
    /// `{"events": [{..., "t": secs}, ...]}`. Scripts read the latest with
    /// `expression()` and hear each in `on_expression(state)` (Flint#518)
    #[arg(long, value_name = "FILE")]
    pub expression_timeline: Option<String>,

    /// Take expression states as newline-delimited JSON objects over TCP at
    /// this loopback address (e.g. 127.0.0.1:7777). Off unless given; only
    /// 127.0.0.1 or ::1 can listen (Flint#518). It opens once the first frame
    /// is presented, and says so in one `listen` log line: a client that
    /// connects is heard from the next frame on (Flint#584)
    #[arg(long, value_name = "IP:PORT")]
    pub expression_listen: Option<String>,

    /// Answer questions about the live world at this loopback address
    /// (e.g. 127.0.0.1:7878), a line of JSON for each line asked: `flint
    /// query --attach ADDR "entities where ..."` and `flint entity show NAME
    /// --attach ADDR` ask it (#713). Off unless given; only 127.0.0.1 or ::1
    #[arg(long, value_name = "IP:PORT")]
    pub inspect_listen: Option<String>,

    /// Write the world as JSON to this file: each entity `--dump-query`
    /// picks, with its components' values, at each `--dump-world-at` time
    /// (#713). The run fails if a time never comes
    #[arg(long, value_name = "FILE")]
    pub dump_world: Option<PathBuf>,

    /// Game times in seconds for `--dump-world`, repeatable or comma
    /// separated (`--dump-world-at 1,2.5`); each is taken on the first frame
    /// at or after it. Default: `--exit-after`'s time, else the first frame
    #[arg(
        long,
        value_name = "SECS",
        value_delimiter = ',',
        requires = "dump_world"
    )]
    pub dump_world_at: Vec<f64>,

    /// Which entities `--dump-world` writes, in `flint query`'s grammar
    /// (`entities where archetype == 'player'`). Default: all of them
    #[arg(
        long,
        value_name = "QUERY",
        default_value = "entities",
        requires = "dump_world"
    )]
    pub dump_query: String,

    /// Open the rendering stats overlay (F2) from the first frame, so a
    /// capture shows it: `--stats` the whole of it (the frame-time graph,
    /// its hitch counters and the rendering stats), `--stats=graph` the
    /// graph and counters alone, in a corner
    #[arg(
        long,
        value_enum,
        value_name = "VIEW",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "full"
    )]
    pub stats: Option<crate::StatsView>,

    /// Print a perf line every 10 s: frame p50/p99, each phase's CPU time
    /// and each pass's GPU time, as the web page's `?perf=1` copies it
    #[arg(long)]
    pub perf: bool,

    /// Don't watch the game's files for changes (#633): scripts, UI
    /// documents, user styles, glyph sets and palettes load once and never
    /// reload, and nothing polls the disk. For captures and shipped builds
    #[arg(long)]
    pub no_hot_reload: bool,

    /// Keep this run's save data in DIR, as DIR/<slot>.toml, and read no
    /// other save (#726). Without it: the OS user directory,
    /// <config>/<game id>/saves/, or the project's save/ for a game with
    /// no id
    #[arg(long, value_name = "DIR")]
    pub save_dir: Option<PathBuf>,

    /// Exit non-zero when any script failed, to load, to compile or at run
    /// time (#693), so a headless --exit-after run of a broken game fails.
    /// Every error is counted either way, and --exit-after prints them
    #[arg(long)]
    pub strict_scripts: bool,

    /// `--hitch-log FILE` (a JSON line for every hitch), `--max-hitches N`,
    /// `--max-hitches-startup N` and `--max-hitches-of CLASS` (exit
    /// non-zero past them) (#1079)
    #[command(flatten)]
    pub hitches: crate::HitchArgs,

    /// `--perf-report FILE`: the `--exit-after` report as JSON, for
    /// `scripts/perf-compare.py` (#1093)
    #[command(flatten)]
    pub perf_report: crate::PerfReportArgs,

    /// `--capture-frame-at SECS` (repeatable), `--capture-on-hitch[=N]`
    /// (past the start; `--capture-on-hitch-startup` for the first 2 s too,
    /// #1207) and `--capture-dir DIR`: frames for the frame debugger, as
    /// `.flintframe` folders (#1086). Shift+F2 captures one too
    #[command(flatten)]
    pub frame_captures: crate::FrameCaptureArgs,

    /// `--record DIR` and `--record-fps N`: the window's frames as shown,
    /// written while the game plays without slowing it (#583)
    #[command(flatten)]
    pub record: crate::RecordArgs,

    /// `--trace FILE` (the engine's scopes, written at exit),
    /// `--trace-seconds SECS` (how far back; 0 the whole session) and
    /// `--trace-on-hitch[=N]`: Chrome trace-event JSON for Perfetto
    /// (#1097). Shift+F3 saves one mid-play
    #[command(flatten)]
    pub trace: crate::TraceArgs,

    /// `--load-report`: where each load's time went, a table a load
    /// (#1092). --perf prints it too
    #[command(flatten)]
    pub loads: crate::LoadReportArgs,

    /// `--skip-pass LABEL` and `--repeat-pass LABEL:N`: cost a part of the
    /// frame on any GPU by taking it away or drawing it N times (#1317)
    #[command(flatten)]
    pub pass_knobs: crate::PassKnobArgs,

    /// `--log-format text|json` and `--quiet`: how and how much the player
    /// says, which its binary's `main` hands `logging::init` (#716)
    #[command(flatten)]
    pub log: crate::logging::LogArgs,

    /// The packages' own flags (`Registry::player_args`, #1585: living's
    /// `--compare` and `--split`), which the launchers add to the command
    /// line from the run's registry ([`crate::packages::player_flags`]) and
    /// read back here ([`crate::packages::read_player_flags`]); `prepare`
    /// puts them in the run's resources. Empty from a plain `parse`.
    #[arg(skip)]
    pub packages: flint_package::PackageFlags,
}

/// `flint-player`'s command line: [`PlayerArgs`] and `--bundle`, the one
/// flag `flint play` hasn't (a bundle is what a shipped game plays).
#[derive(clap::Parser, Clone, Debug)]
#[command(name = "flint-player")]
#[command(about = "Flint game player - run scenes with physics and first-person controls")]
#[command(after_help = flint_core::env::help_section(&flint_core::env::PLAYER_GROUPS))]
pub struct PlayerCli {
    /// Play a game bundle made by `flint bundle` (#98) instead of the disk.
    /// Every read goes to its files; the scene is the bundle's start scene,
    /// or a path inside the bundle when one is named. Its late bundles
    /// (audio) beside it are added a second after start, the way the web
    /// player adds them
    #[arg(long, value_name = "FILE")]
    pub bundle: Option<PathBuf>,

    /// With --list-keys: the table as JSON
    #[arg(long, requires = "list_keys")]
    pub json: bool,

    #[command(flatten)]
    pub args: PlayerArgs,
}

impl PlayerCli {
    /// The process's command line, with the run's packages' flags
    /// (living's `--compare`), as `flint-player`'s `main` parses it. A
    /// mistake, `--help` and `--version` print and exit, as `parse` does.
    pub fn parse_launched() -> Self {
        use clap::{CommandFactory, FromArgMatches};
        let mut command = crate::packages::player_flags(Self::command());
        let matches = command.get_matches_mut();
        let read = Self::from_arg_matches(&matches).and_then(|mut cli| {
            cli.args.packages = crate::packages::read_player_flags(&matches)?;
            Ok(cli)
        });
        read.unwrap_or_else(|e| e.format(&mut command).exit())
    }

    /// Play what the command line names, from a bundle or the disk.
    pub fn run(mut self) -> Result<()> {
        self.args.json = self.json;
        match self.bundle {
            Some(bundle) => launch_bundle(self.args, &bundle),
            None => launch(self.args),
        }
    }
}

/// A `--style` word whose syntax is checked at once. An unknown name gets
/// through: it may be a user style the scene's `styles/` registers (#274),
/// checked once those are loaded.
fn parse_style_word(s: &str) -> Result<String, String> {
    crate::play_options::check_style_word(s).map(|()| s.to_string())
}

/// Play a scene from the disk: the flags' early switches (`--list-gpus`,
/// `--gpu`, `--no-hot-reload`), then [`PlayerArgs::prepare`], then the
/// event loop. A failed start, a screenshot that never reached the disk, a
/// script error under `--strict-scripts` or a hitch gate exits non-zero.
pub fn launch(args: PlayerArgs) -> Result<()> {
    start(args, None)
}

/// [`launch`] with every read served from a game bundle (`flint bundle`):
/// its start scene and schema list fill in what the flags left out.
pub fn launch_bundle(args: PlayerArgs, bundle: &Path) -> Result<()> {
    start(args, Some(bundle))
}

/// A `PlayerApp` built from the flags and its scene, before its window:
/// what [`launch`] runs. A test reads it to see what either entry point
/// would play.
pub struct Prepared {
    pub app: PlayerApp,
    /// The bundle's files and its late bundles' paths, added a few
    /// seconds after start
    late_bundles: Option<(vfs::MemorySource, Vec<PathBuf>)>,
}

fn start(args: PlayerArgs, bundle: Option<&Path>) -> Result<()> {
    let began = web_time::Instant::now();
    if args.list_gpus {
        let adapters = flint_render::list_adapters();
        if adapters.is_empty() {
            tracing::warn!(target: "player", "No GPU adapters found: {}", flint_render::no_adapter_hint());
        }
        // The answer to --list-gpus: stdout, where a caller reads it
        for a in adapters {
            println!("{a}");
        }
        return Ok(());
    }
    flint_render::set_gpu_override(args.gpu.clone());
    if args.no_hot_reload {
        flint_core::file_watch::disable();
    }

    if args.list_keys {
        let json = args.json;
        let Prepared { mut app, .. } = args.prepare(bundle)?;
        let table = app.list_debug_keys();
        if json {
            println!("{}", serde_json::to_string_pretty(&table)?);
        } else {
            print!("{}", table.text());
        }
        return Ok(());
    }

    // The start-up's load report (#1092), from here to the first frame on
    // screen; its name is the scene's, once it is up
    if args.loads.wanted(args.perf) {
        flint_core::load_report::begin_at(LoadKind::Start, "", began);
    }
    let Prepared {
        mut app,
        late_bundles,
    } = args.prepare(bundle)?;

    // The controls are said from the scene's own bindings once they are
    // loaded (`PlayerApp::say_controls`, #716), not as a fixed banner here
    let event_loop = load_report::timed(Stage::Window, String::new, EventLoop::new)?;
    event_loop.set_control_flow(ControlFlow::Poll);
    if let Some((source, late)) = late_bundles {
        if !late.is_empty() {
            add_late_bundles_soon(source, late);
        }
    }

    app.awaiting_window();
    event_loop.run_app(&mut app)?;
    // DX12's compiled shaders on disk before the process ends (#1355): a
    // short run (`--exit-after`, a capture's take) exits soon after its
    // pipelines are built, while their files are still being written
    flint_render::dxil_cache::flush(std::time::Duration::from_secs(5));
    // A failed start or a screenshot that never reached the disk exits
    // non-zero, never as a clean run (#639), as does a script error under
    // --strict-scripts (#693) or a hitch gate (#1079).
    if let Some(failure) = app.run_failure() {
        anyhow::bail!(failure);
    }
    Ok(())
}

impl PlayerArgs {
    /// The flags' [`PlayOptions`](crate::PlayOptions): what they mean once
    /// read, the same struct the web's query and Android's profile build
    /// (#1142). A value that doesn't read is refused, naming its flag.
    pub fn options(&self) -> Result<crate::PlayOptions> {
        let mut options = crate::PlayOptions {
            msaa: self.msaa,
            styles: self.styles.clone(),
            look: self.look.clone(),
            style_time: self.style_time,
            motion_hold: self.motion_hold,
            touch_device: self.touch_device,
            pixels_per_point: self.pixels_per_point,
            points: self.points.layout()?,
            strict_scripts: self.strict_scripts,
            procgen_defer: self.procgen_defer,
            save_dir: self.save_dir.clone(),
            pass_knobs: self.pass_knobs.knobs()?,
            frame_step: self.frame_step,
            seed: self.seed,
            prewarm: self.prewarm,
            perf: self.perf.then_some(true),
            ..Default::default()
        };
        if let Some(value) = &self.render_scale {
            options
                .read_render_scale(crate::RenderScaleSetting::default(), value)
                .map_err(|e| anyhow::anyhow!("--render-scale {e}"))?;
        }
        if let Some(quality) = &self.quality {
            // Refuse a typo here rather than run with a setting silently dropped.
            options
                .read_quality(quality)
                .map_err(|e| anyhow::anyhow!("--quality: {e}"))?;
        }
        options
            .read_touch_controls(&self.touch_controls)
            .map_err(|e| anyhow::anyhow!("--touch-controls: {e}"))?;
        if let Some(word) = &self.debug_mode {
            options
                .read_debug_mode(word)
                .map_err(|e| anyhow::anyhow!("--debug-mode: {e}"))?;
        }
        options.safe_area = self.safe_area.as_deref().map(parse_safe_area).transpose()?;
        if let Some(tilt) = &self.tilt {
            options
                .read_tilt(tilt)
                .map_err(|e| anyhow::anyhow!("--tilt {e}"))?;
        }
        Ok(options)
    }

    /// Everything before the window: the bundle (if any), the scene (the
    /// project's default when none is named), its schemas through the one
    /// resolver (ADR 0114), its user styles and the `--style` and `--look`
    /// words checked against them, the scene loaded and settled, and a
    /// `PlayerApp` with every flag and the scene's settings applied
    /// (`apply_scene_settings`: lighting, shadows, user styles, post).
    /// Refuses a bad flag value here, before any window opens.
    pub fn prepare(mut self, bundle: Option<&Path>) -> Result<Prepared> {
        let late_bundles = match bundle {
            Some(path) => Some(open_bundle(path, &mut self)?),
            None => None,
        };
        let args = self;
        let from_bundle = bundle.is_some();

        let scene = resolve_scene(args.scene.clone())?;
        // Schemas, styles, the scene parsed and settled: the load's first
        // stage (#1092), a frame note no frame hears
        let read = flint_core::frame_notes::begin(NoteKind::SceneRead, || scene.clone());
        // The one resolver (ADR 0114): --schemas, else the manifest, else
        // discovery. A bundle settled its list when it was packed
        // (`args.schemas` holds it by now), plus what lies beside the scene.
        let scene_path = Path::new(&scene);
        // Only the packages this player has bring their schemas (#1529)
        let schema_dirs = if from_bundle {
            flint_core::project::host_schema_dirs(&args.schemas, Some(scene_path))
        } else {
            // Says which directory and who named it: nothing to add
            flint_core::project::schema_dirs(Some(scene_path), &args.schemas)?
        };
        let schema_dirs = crate::packages::built_schema_dirs(schema_dirs);
        let mut registry = SchemaRegistry::load_from_directories(&schema_dirs.dirs)
            .context("Failed to load schemas")?;
        registry.set_packages(schema_dirs.packages.clone());
        crate::packages::mark_built_without(&mut registry);
        // TEMPORARY, for one release (ADR 0114 decision 3, #765)
        for warning in schema_dirs.dropped_warnings() {
            tracing::warn!(target: "load", "{warning}");
        }
        // A package the project lists that this binary's launcher didn't
        // (#1335, #1552): its scenes would play without it, so stop and
        // name `flint build`
        if let Some(unbuilt) =
            crate::packages::unbuilt(&schema_dirs, &crate::packages::this_binary(), |m| {
                crate::packages::lacks(&m.name)
            })
        {
            return Err(unbuilt.into());
        }
        if schema_dirs.dirs.is_empty() {
            // The log is stderr: stdout is what a command answers with (#710)
            tracing::warn!(target: "load", "No schemas directories found");
        }

        // --style words and --look, checked once the scene's own styles
        // are registered (a user style is known only then, #274) so a typo
        // stops here. They are loaded again, harmlessly, with the scene.
        let styles = if !args.styles.is_empty() || args.look.is_some() {
            crate::load_user_styles(&scene)
        } else {
            crate::packages::base_styles(None)
        };
        flint_render::stylize::check_style_specs(&args.styles, &styles)
            .map_err(anyhow::Error::msg)?;
        // A look of a package `[packages]` leaves out is refused naming the
        // package (#2017): `--look` here, the scene's own `look` below
        crate::packages::leave_out_looks(Path::new(&scene), &schema_dirs);
        if let Some(name) = &args.look {
            let look = flint_render::look::find(name, &scene)
                .map_err(|e| anyhow::anyhow!("--look: {e}"))?;
            tracing::info!(target: "player", "Look: {} ({})", look.name, look.source);
        }
        // What the flags the web and Android share mean, each value read
        // and a bad one refused here (#1142)
        let options = args.options()?;
        let input_script = args
            .input_script
            .as_deref()
            .map(crate::InputScript::load)
            .transpose()?;
        // Expression sources before the scene, so a bad timeline or a taken
        // port fails before anything loads
        let expression_feed = crate::ExpressionFeed::open(
            args.expression_timeline.as_deref(),
            args.expression_listen.as_deref(),
        )?;
        // The live world's socket and file (#713), as early, for the same reason
        #[cfg(not(target_arch = "wasm32"))]
        let inspect = args
            .inspect_listen
            .as_deref()
            .map(crate::InspectListener::bind)
            .transpose()?;
        #[cfg(not(target_arch = "wasm32"))]
        let world_dump = match &args.dump_world {
            Some(path) => {
                let at = if args.dump_world_at.is_empty() {
                    vec![args.exit_after.unwrap_or(0.0)]
                } else {
                    args.dump_world_at.clone()
                };
                Some(crate::WorldDump::new(path.clone(), at, &args.dump_query)?)
            }
            None => None,
        };

        let (world, mut scene_file) =
            load_scene(&scene, &registry).with_context(|| flint_scene::load_failed(&scene))?;
        // The packages' tables settled: living's checked, and the preset
        // [wooze] names filled in (#686, #1558)
        crate::settle_scene(&mut scene_file, scene_path)
            .with_context(|| flint_scene::load_failed(scene_path))?;
        drop(read);
        // The scene's name and size are said with what it loaded, once it
        // is up (`enter_scene`'s summary). On stderr, so `--list-keys
        // --json`'s stdout is the table alone
        tracing::debug!(
            target: "load",
            "Parsed scene '{}': {} entities",
            scene_file.scene.name,
            world.entity_count()
        );

        // A stepped run mixes on the game clock with no device (#2067): its
        // sound keeps time with its frames, whatever the wall clock does, and
        // is the same every run (a filmed take's `--sound-out`). Nothing
        // reaches the speakers
        let output = match args.frame_step {
            Some(step) if step > 0.0 => flint_package::sound::Output::Stepped,
            _ => flint_package::sound::Output::Device,
        };
        let mut app = PlayerApp::with_audio(
            world,
            scene,
            args.fullscreen,
            args.input_config.clone(),
            scene_file.scene.input_config.clone(),
            output,
        );
        // Msaa, render scale, quality, styles, touch, frame step and seed,
        // perf...: what the web and Android set through the same call
        options.apply(&mut app);
        // What only the desktop has: a window, sockets and files
        let launch = &mut app.launch;
        // A bundle's files aren't on the disk: nothing to key a disk cache by.
        launch.procgen_disk_cache = !from_bundle;
        launch.scene_file_writable = !from_bundle;
        launch.window_size = args.window.size();
        launch.window_options = args.window.clone();
        // How the window presents (#1149): over FLINT_VSYNC and friends
        args.present.apply(launch);
        launch.expression_feed = expression_feed;
        #[cfg(not(target_arch = "wasm32"))]
        {
            launch.inspect = inspect;
            launch.world_dump = world_dump;
        }
        args.hitches.apply(&mut app)?;
        args.perf_report.apply(&mut app, args.exit_after)?;
        args.frame_captures.apply(&mut app)?;
        args.record.apply(&mut app)?;
        args.trace.apply(&mut app)?;
        args.loads.apply(&mut app, args.perf);
        // Skybox, ambient, shading levers, shadows, default lights, camera,
        // user styles and post from the scene file, as every host and
        // transition take them (#723)
        app.apply_scene_settings(&scene_file);

        app.capture = crate::CaptureConfig::new(
            args.screenshot.map(PathBuf::from),
            args.screenshot_at,
            args.screenshot_every,
            args.exit_after,
        );
        app.capture.input_script = input_script;
        if let Some(view) = args.stats {
            app.capture.show_stats = true;
            app.capture.stats_view = view;
        }
        // The packages' own flags (living's `--compare`, #1585), each by its
        // own type, for its builder to read when the first scene is built
        args.packages.put_in(&mut app.core.resources);

        // The game's buses (#730). The audio package's `--music-volume`,
        // `--sfx-volume` and `--mute` hold over them for the whole run from
        // when the first scene is built (#1619, #2071)
        app.refresh_project();

        // The registry and its directories, kept for transitions and chunks
        app.set_schemas(registry, schema_dirs);
        // Held to the build above (a bundle's list never is)
        app.packages_held = true;
        Ok(Prepared { app, late_bundles })
    }
}

/// The scene named, or the project's default (ADR 0114) with a line
/// saying so, or an error that says what to pass.
fn resolve_scene(scene: String) -> Result<String> {
    if !scene.is_empty() {
        // `shots/../x.scene.toml` is `x.scene.toml`: everything that walks
        // up from the scene, or reads its folder's parent, sees where it
        // really is (#1703)
        let clean = flint_core::project::clean_path(Path::new(&scene));
        return Ok(clean.to_string_lossy().into_owned());
    }
    let project = flint_core::project::Project::current()?;
    let default = flint_core::project::shown(&project.default_scene()?);
    tracing::info!(
        target: "player",
        "Opening the project's default scene: {} (`[project] scene` in {})",
        default,
        flint_core::project::shown(&project.manifest_path())
    );
    Ok(default)
}

/// `--safe-area L,T,R,B`: four insets in points, none negative
fn parse_safe_area(spec: &str) -> Result<[f32; 4]> {
    let sides: Vec<f32> = spec
        .split(',')
        .map(|v| v.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| anyhow::anyhow!("--safe-area: four numbers, left,top,right,bottom"))?;
    let [l, t, r, b] = sides[..] else {
        anyhow::bail!("--safe-area: four numbers, left,top,right,bottom");
    };
    if sides.iter().any(|v| !v.is_finite() || *v < 0.0) {
        anyhow::bail!("--safe-area: insets are points, 0 or more");
    }
    Ok([l, t, r, b])
}

/// Serve every read from a bundle, its start scene and schemas filling in
/// what the command line left out. Returns its files and its late bundles'
/// paths.
fn open_bundle(path: &Path, args: &mut PlayerArgs) -> Result<(vfs::MemorySource, Vec<PathBuf>)> {
    #[allow(clippy::disallowed_methods)] // the bundle itself is on the disk
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let bundle = Bundle::parse(bytes).with_context(|| path.display().to_string())?;
    let manifest = &bundle.manifest;
    tracing::info!(
        target: "load",
        "Bundle {}: {} files, {:.2} MB",
        manifest.name,
        manifest.files.len(),
        bundle.len() as f64 / 1e6
    );
    if args.scene.is_empty() {
        args.scene = manifest
            .scene
            .clone()
            .context("the bundle names no scene; pass one")?;
    }
    let mut schemas = manifest.schemas.clone();
    schemas.extend(
        args.schemas
            .drain(..)
            .filter(|s| !manifest.schemas.contains(s)),
    );
    args.schemas = schemas;

    let dir = path.parent().unwrap_or(Path::new("."));
    let late = manifest.late.iter().map(|l| dir.join(&l.url)).collect();
    let source = bundle.to_memory_source();
    vfs::install(Arc::new(source.clone()));
    Ok((source, late))
}

/// Add the late bundles a few seconds in, the way the web player adds them
/// once it is running, so the desktop takes the same path: the vfs grows and
/// the player loads the audio that just arrived.
fn add_late_bundles_soon(mut source: vfs::MemorySource, paths: Vec<PathBuf>) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        for path in paths {
            #[allow(clippy::disallowed_methods)] // the bundle itself is on the disk
            let bytes = std::fs::read(&path).map_err(|e| e.to_string());
            match bytes.and_then(|b| Bundle::parse(b).map_err(|e| e.to_string())) {
                Ok(bundle) => {
                    tracing::info!(
                        target: "load",
                        "Late bundle {}: {} files, {:.2} MB",
                        bundle.manifest.part,
                        bundle.manifest.files.len(),
                        bundle.len() as f64 / 1e6
                    );
                    bundle.insert_into(&mut source);
                }
                Err(e) => tracing::warn!(target: "load", "Late bundle {}: {e}", path.display()),
            }
        }
        vfs::install(Arc::new(source));
    });
}

/// `--prewarm`'s seconds: 0 or more, at most a scene's longest prewarm.
fn parse_prewarm(s: &str) -> Result<f64, String> {
    let max = crate::player_app::MAX_PREWARM;
    match s.parse::<f64>() {
        Ok(v) if v.is_finite() && (0.0..=max).contains(&v) => Ok(v),
        _ => Err(format!("`{s}`: seconds from 0 to {max}")),
    }
}
