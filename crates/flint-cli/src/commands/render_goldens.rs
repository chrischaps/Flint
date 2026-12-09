//! `flint goldens <file>.goldens.toml` (#271, its own command since #327,
//! once `render-suite <file>.goldens.toml`): render a list of
//! scenes with `flint render`, each with its own flags, and compare every
//! image with a checked-in golden PNG. The suite fails when any case moves
//! past its tolerance, so a change to the stylize framework (or anything
//! under it) can't silently shift a look.
//!
//! ```toml
//! [suite]
//! name = "stylize"
//! root = "../../../.."            # cases run from here (scene paths are relative to it)
//! width = 640
//! height = 360
//! args = ["--schemas", "schemas"] # before every case's own
//!
//! [tolerance]                     # the defaults; a case may override any
//! level = 48                      # a pixel "differs" past this many levels (0-255, max channel)
//! share = 0.02                    # ...and the case fails when more than this share of pixels do
//! mean = 3.0                      # ...or when the mean difference passes this
//!
//! [[case]]
//! name = "ascii-full-pbr"
//! scene = "tests/fixtures/scenes/pbr_test.scene.toml"
//! golden = "ascii_pbr_test.png"   # beside the manifest; default "<name>.png"
//! args = ["--style", "ascii"]
//! text = "ascii_pbr_test.txt"     # optional (#317): the ASCII grid, compared exactly
//! text_cells = 0                  # ...or with at most this many cells different
//! ```
//!
//! A case with `matches` has no golden file (#417): it renders the scene a
//! second time with those flags in place of its own and must equal that
//! render, exactly unless it gives a tolerance. One adapter, one run, so
//! it holds on any GPU. With `error`, a user style's error must hold that
//! text afterwards (in this process, the render's `RenderHost::style_errors()`, which is
//! what `flint render` prints; with `--isolate`, the render's log):
//!
//! ```toml
//! [[case]]
//! name = "user-style-broken"
//! scene = "crates/flint-cli/tests/golden/fixtures/broken_style.scene.toml"
//! args = ["--no-grid", "--style", "broken"]
//! matches = ["--no-grid"]          # the same frame without the style
//! error = "broken.wgsl:9:9"
//! ```
//!
//! A case with `text` is a structural golden too: it renders with
//! `--ascii-text` and its character grid must match the checked-in one
//! cell for cell (the PNG stays the visual check). A miss writes
//! `<name>.text.diff` beside the render, each differing row shown as the
//! golden's line over the render's with a caret under each cell that moved.
//!
//! Each case's render, and a diff image when any pixel moved, land in
//! `--out-dir` (default: the system temp dir), with a `report.json` of
//! every case's numbers and an `index.html` contact sheet (#329): golden,
//! render and diff side by side for each case, failures first, with its
//! numbers against its tolerance. `--bless` writes the renders over the
//! goldens after a deliberate change, and the sheet then shows each one
//! against the golden it replaced: look at it before committing. Without
//! a GPU adapter every case is skipped and the suite passes, unless
//! `--require-gpu` or `FLINT_REQUIRE_GPU=1` (#314; CI's software-adapter
//! job sets the variable).
//!
//! Adapters differ (#314): a golden may have a variant per adapter beside
//! it, `<stem>.<key>.png`, where the key is [`adapter_key`]'s (`warp`,
//! `lavapipe`, else the backend: `vulkan`, `dx12`, `metal`, `gl`). A case
//! compares with its adapter's variant when there is one, else with the
//! plain golden. `--bless` rewrites whichever of the two the case compares
//! with; `--bless-variant` writes this adapter's variant. Each report
//! names the adapter, the golden compared and where a variant would go.
//!
//! Drift (#387): a case that passes but isn't byte-identical with its
//! golden (a pixel moved, or a grid cell) prints a `DRIFT` line, carries
//! `"drift": true` in `report.json`, and the run ends naming every such
//! case, or saying there are none. Drift inside the tolerance is how
//! stale goldens pile up: the next real change then has to be told apart
//! from it. `--bless-drifted` re-blesses only those cases (passing ones
//! that moved), for a deliberate catch-up commit; failures still fail.
//!
//! A case with `frames` is a sequence (#478): no golden file, but a budget.
//! It draws that many frames on one renderer, the camera moving by `orbit`
//! (degrees a second) or along `camera_path` (a `flint render
//! --camera-path` file, from the suite's root), `frame_dt` apart (default
//! 1/60 s), counting the ASCII style's glyph flips and A-B-A reversals
//! from its own grid (`flint render --flip-json`). It fails when the mean
//! reversals a frame pass `max_reversals`, or the mean flips pass
//! `max_flips` when it gives one. Its last frame is the render on the
//! contact sheet, beside a chart of every frame's counts:
//!
//! ```toml
//! [[case]]
//! name = "ascii-motion-tone"
//! scene = "tests/fixtures/scenes/ascii_motion.scene.toml"
//! args = ["--no-grid", "--style", "ascii:edges=0"]
//! frames = 60
//! orbit = 6.8755
//! max_reversals = 0.5
//! ```
//!
//! Every case runs in this process, on one GPU device (#329): it parses
//! the case's flags as `flint render` would and calls the same function.
//! `--isolate` spawns a `flint render` per case instead.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// `flint goldens <manifest>`: the manifest and the flags (#327). Its own
/// command, so `--help` lists only what a golden suite takes.
#[derive(clap::Args, Debug)]
#[command(after_help = "Manifest format: `flint goldens` in the book \
    (guides/headless-rendering.md#golden-suites).")]
pub struct GoldensArgs {
    /// The suites: each a `.goldens.toml` of cases, a scene and its
    /// `flint render` flags each, compared with a golden PNG beside the
    /// manifest. None: every list of the engine this is run in, the
    /// kernel's and each package's (`packages/<name>/goldens/`), skipping
    /// those of the packages this build lacks
    pub manifest: Vec<String>,

    #[command(flatten)]
    pub golden: GoldenArgs,
}

/// Run `flint goldens`.
pub fn run_command(args: GoldensArgs) -> Result<()> {
    let lists: Vec<PathBuf> = if args.manifest.is_empty() {
        let here = std::env::current_dir().context("finding the working directory")?;
        let engine = super::golden_lists::engine_root_from(&here).with_context(|| {
            format!(
                "no manifest given, and {} is in no engine checkout (no {} above it): \
                 name a .goldens.toml",
                here.display(),
                super::golden_lists::KERNEL_LIST
            )
        })?;
        super::golden_lists::engine_lists(&engine)
    } else {
        args.manifest.iter().map(PathBuf::from).collect()
    };
    run_lists(&lists, &args.golden)
}

/// The flags `flint goldens` takes.
#[derive(clap::Args, Debug, Default)]
// Flattened, these would number from 0 and put the global `--project`
// after `--bless`; from 1 they follow it, as every other command's flags do
#[command(next_display_order = 1)]
pub struct GoldenArgs {
    /// Write each render over its golden instead of comparing
    /// (this adapter's variant, when the case has one)
    #[arg(long)]
    pub bless: bool,

    /// Write each render as this adapter's variant of its golden,
    /// `<stem>.<adapter>.png`, for a case another adapter draws differently
    #[arg(long)]
    pub bless_variant: bool,

    /// Re-bless only the cases that pass but aren't byte-identical
    /// with their golden (#387), for a deliberate catch-up commit. Failing
    /// cases are left alone and still fail the run
    #[arg(long, conflicts_with_all = ["bless", "bless_variant"])]
    pub bless_drifted: bool,

    /// Run only this case. A name that is exactly a case's picks
    /// that case alone (`ascii-silhouette-cell` skips
    /// `ascii-silhouette-cell-object`); one that names no case picks every
    /// case whose name contains it (repeatable)
    #[arg(long = "case")]
    pub cases: Vec<String>,

    /// Each `--case` must be exactly a case's name: one that names
    /// none fails the run before anything renders, instead of picking the
    /// cases that contain it (#1954: for a CI step that names its cases)
    #[arg(long, requires = "cases")]
    pub exact: bool,

    /// Where renders, diffs and report.json go (default: a
    /// folder in the system temp dir)
    #[arg(long)]
    pub out_dir: Option<String>,

    /// Fail, rather than skip, when there is no GPU adapter
    #[arg(long)]
    pub require_gpu: bool,

    /// Run each case as its own `flint render` process. Slower
    /// (a GPU device, schemas and shaders a case) but a crash takes down
    /// only its case; by default every case runs in this process on one
    /// device, and a case that panics is run again in its own (#329)
    #[arg(long)]
    pub isolate: bool,

    /// Build every case's pipelines and upload its textures and meshes anew,
    /// as before #911 and #961, instead of keeping them for the next case on
    /// the device: for checking that the reuse changes no pixel, in one process
    #[arg(long)]
    pub fresh_pipelines: bool,

    /// Fail, rather than skip, when a list's package (`[suite] package`)
    /// is not in this build: for the build that has every package (#1745)
    #[arg(long)]
    pub require_packages: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    suite: Suite,
    #[serde(default)]
    tolerance: Tolerance,
    #[serde(rename = "case", default)]
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    name: String,
    /// Relative to the manifest's folder.
    #[serde(default)]
    root: Option<String>,
    #[serde(default = "default_width")]
    width: u32,
    #[serde(default = "default_height")]
    height: u32,
    #[serde(default)]
    args: Vec<String>,
    /// The package whose list this is (#1745): its cases run only in a
    /// build that has it. None: the kernel's, which every build runs.
    #[serde(default)]
    package: Option<String>,
    /// The other packages its cases draw, beyond `package` and what that
    /// requires (#1811: grass's cases with a skinned YBot, `["rig"]`): the
    /// list runs only in a build with each of them too.
    #[serde(default)]
    with: Vec<String>,
}

fn default_width() -> u32 {
    640
}

fn default_height() -> u32 {
    360
}

#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Tolerance {
    pub level: u8,
    pub share: f64,
    pub mean: f64,
}

impl Default for Tolerance {
    fn default() -> Self {
        // The ASCII golden's (#265): GPUs shade a little differently and a
        // cell on a ramp step's border can flip glyph; a broken grid, ramp
        // or colour mode moves far more than this.
        Self {
            level: 48,
            share: 0.02,
            mean: 3.0,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ToleranceOverride {
    level: Option<u8>,
    share: Option<f64>,
    mean: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    scene: String,
    #[serde(default)]
    golden: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    tolerance: ToleranceOverride,
    /// The ASCII grid's golden (#317), beside the manifest.
    #[serde(default)]
    text: Option<String>,
    /// How many of the grid's cells may differ from it (default 0).
    #[serde(default)]
    text_cells: usize,
    /// Compare with a second render of the scene made with these flags in
    /// place of `args`, not with a golden file (#417): "this frame must be
    /// the frame without X". Exact unless the case gives a tolerance.
    #[serde(default)]
    matches: Option<Vec<String>>,
    /// Text a user style's error must hold after the render (#417): what
    /// `flint render` prints as a warning, e.g. `"broken.wgsl:9:9"`.
    #[serde(default)]
    error: Option<String>,
    /// A sequence of this many frames on one renderer (#478), held to a
    /// shimmer budget instead of a golden.
    #[serde(default)]
    frames: Option<u32>,
    /// With `frames`: orbit the camera this many degrees a second.
    #[serde(default)]
    orbit: Option<f32>,
    /// With `frames`: a camera path file, from the suite's root.
    #[serde(default)]
    camera_path: Option<String>,
    /// With `frames`: seconds between frames (default 1/60).
    #[serde(default)]
    frame_dt: Option<f32>,
    /// With `frames`: the most A-B-A glyph reversals a frame may average.
    #[serde(default)]
    max_reversals: Option<f64>,
    /// With `frames`: the most glyph flips a frame may average (optional).
    #[serde(default)]
    max_flips: Option<f64>,
}

/// The `flint render` flags of a sequence case's run that its manifest
/// keys set, so a case can't give them twice.
const SEQUENCE_FLAGS: &[&str] = &[
    "--frames",
    "--orbit",
    "--camera-path",
    "--frame-dt",
    "--flip-stats",
    "--flip-json",
    "--no-images",
    "--last-frame",
];

impl Case {
    /// What a sequence case adds to `flint render`'s flags (#478): its
    /// frames, camera and frame step. Empty for any other case.
    fn sequence_flags(&self) -> Vec<String> {
        let Some(frames) = self.frames else {
            return Vec::new();
        };
        let mut flags = vec!["--frames".to_string(), frames.to_string()];
        if let Some(rate) = self.orbit {
            flags.extend(["--orbit".to_string(), rate.to_string()]);
        }
        if let Some(path) = &self.camera_path {
            flags.extend(["--camera-path".to_string(), path.clone()]);
        }
        if let Some(dt) = self.frame_dt {
            flags.extend(["--frame-dt".to_string(), dt.to_string()]);
        }
        flags
    }

    /// The keys that make sense together: a sequence case has a budget
    /// and no golden, and only a sequence case has the sequence keys.
    fn check(&self) -> Result<()> {
        let name = &self.name;
        if self.frames.is_none() {
            let stray = [
                ("orbit", self.orbit.is_some()),
                ("camera_path", self.camera_path.is_some()),
                ("frame_dt", self.frame_dt.is_some()),
                ("max_reversals", self.max_reversals.is_some()),
                ("max_flips", self.max_flips.is_some()),
            ];
            if let Some((key, _)) = stray.iter().find(|(_, set)| *set) {
                bail!("case '{name}': `{key}` is a sequence case's key; add `frames`");
            }
            return Ok(());
        }
        if self.max_reversals.is_none() {
            bail!(
                "case '{name}': a sequence case (`frames`) is held to a budget: \
                 give `max_reversals` (A-B-A glyph reversals a frame, the mean)"
            );
        }
        let goldens = [
            ("golden", self.golden.is_some()),
            ("text", self.text.is_some()),
            ("text_cells", self.text_cells > 0),
            ("matches", self.matches.is_some()),
            ("error", self.error.is_some()),
            (
                "tolerance",
                self.tolerance.level.is_some()
                    || self.tolerance.share.is_some()
                    || self.tolerance.mean.is_some(),
            ),
        ];
        if let Some((key, _)) = goldens.iter().find(|(_, set)| *set) {
            bail!(
                "case '{name}': a sequence case (`frames`) is held to its budget, \
                 not a golden: drop `{key}`"
            );
        }
        if self.orbit.is_some() && self.camera_path.is_some() {
            bail!("case '{name}': give `orbit` or `camera_path`, not both");
        }
        if let Some(flag) = self
            .args
            .iter()
            .find(|a| SEQUENCE_FLAGS.contains(&a.as_str()) || *a == "--output" || *a == "-o")
        {
            bail!(
                "case '{name}': {flag} in `args`; a sequence case's frames, camera and \
                 output come from its keys (`frames`, `orbit`, `camera_path`, `frame_dt`)"
            );
        }
        Ok(())
    }
}

/// How a sequence case's glyphs moved (#478), against its budget.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct SequenceReport {
    pub frames: u32,
    /// How the camera moved: `orbit 6.8755 deg/s`, `camera path <file>`
    /// or `still`.
    pub motion: String,
    pub frame_dt: f32,
    /// Cells in the ASCII grid.
    pub cells: u32,
    pub flips_per_frame: f64,
    pub reversals_per_frame: f64,
    pub max_reversals: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_flips: Option<f64>,
    /// Per frame from the second, as `--flip-json` writes them.
    pub flips: Vec<u32>,
    /// Per frame from the third.
    pub reversals: Vec<u32>,
}

impl SequenceReport {
    fn of(case: &Case, stats: super::frame_seq::FlipStats) -> Self {
        let motion = match (case.orbit, &case.camera_path) {
            (Some(rate), _) => format!("orbit {rate} deg/s"),
            (None, Some(path)) => format!("camera path {path}"),
            _ => "still".to_string(),
        };
        Self {
            frames: stats.frames,
            motion,
            frame_dt: case.frame_dt.unwrap_or(1.0 / 60.0),
            cells: stats.cells,
            flips_per_frame: stats.flips_per_frame,
            reversals_per_frame: stats.reversals_per_frame,
            max_reversals: case.max_reversals.unwrap_or(0.0),
            max_flips: case.max_flips,
            flips: stats.flips,
            reversals: stats.reversals,
        }
    }

    pub fn passes(&self) -> bool {
        self.reversals_per_frame <= self.max_reversals
            && self.max_flips.is_none_or(|m| self.flips_per_frame <= m)
    }
}

/// How a render's ASCII grid compares with its golden text (#317).
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct TextComparison {
    /// Cells whose character differs (a missing or extra cell counts).
    pub cells: usize,
    /// Rows holding any of them.
    pub rows: usize,
    pub size: [usize; 2],
    pub golden_size: [usize; 2],
}

/// Compare a grid with its golden, cell for cell, and write the rows that
/// differ: the golden's, the render's, and a caret under each moved cell.
pub fn compare_text(want: &str, got: &str) -> (TextComparison, String) {
    let w: Vec<Vec<char>> = want.lines().map(|l| l.chars().collect()).collect();
    let g: Vec<Vec<char>> = got.lines().map(|l| l.chars().collect()).collect();
    let size = |rows: &[Vec<char>]| [rows.first().map_or(0, Vec::len), rows.len()];
    let mut cmp = TextComparison {
        size: size(&g),
        golden_size: size(&w),
        ..Default::default()
    };
    let mut diff = String::new();
    for y in 0..w.len().max(g.len()) {
        let (a, b) = (
            w.get(y).map_or(&[][..], |r| &r[..]),
            g.get(y).map_or(&[][..], |r| &r[..]),
        );
        let marks: String = (0..a.len().max(b.len()))
            .map(|x| if a.get(x) == b.get(x) { ' ' } else { '^' })
            .collect();
        let moved = marks.matches('^').count();
        if moved > 0 {
            cmp.cells += moved;
            cmp.rows += 1;
            let line = |r: &[char]| r.iter().collect::<String>();
            diff.push_str(&format!(
                "row {y}: {moved} cell(s)\n  golden |{}|\n  render |{}|\n          {}\n",
                line(a),
                line(b),
                marks.trim_end()
            ));
        }
    }
    (cmp, diff)
}

/// How one render compares with its golden.
#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Comparison {
    /// Share of pixels whose largest channel difference passes the level.
    pub far_share: f64,
    /// Mean of every pixel's largest channel difference.
    pub mean: f64,
    /// The largest difference anywhere.
    pub max: u8,
    /// Pixels that differ at all.
    pub changed: usize,
}

impl Comparison {
    pub fn passes(&self, t: &Tolerance) -> bool {
        self.far_share <= t.share && self.mean <= t.mean
    }
}

/// Compare `got` with `want` (same size) and draw a diff: the golden
/// dimmed to a quarter, amber where a pixel moved, red past the level.
pub fn compare(
    want: &image::RgbaImage,
    got: &image::RgbaImage,
    level: u8,
) -> (Comparison, image::RgbaImage) {
    let (w, h) = want.dimensions();
    let mut diff = image::RgbaImage::new(w, h);
    let mut c = Comparison::default();
    let mut total = 0u64;
    let mut far = 0usize;
    for ((a, b), out) in want.pixels().zip(got.pixels()).zip(diff.pixels_mut()) {
        let d = (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap();
        total += d as u64;
        c.max = c.max.max(d);
        let grey = ((a[0] as u32 * 54 + a[1] as u32 * 183 + a[2] as u32 * 19) >> 10) as u8;
        *out = if d > level {
            far += 1;
            image::Rgba([255, 48, 48, 255])
        } else if d > 0 {
            let k = 96 + (d as u32 * 159 / level.max(1) as u32).min(159);
            image::Rgba([k as u8, (k * 3 / 4) as u8, 32, 255])
        } else {
            image::Rgba([grey, grey, grey, 255])
        };
        c.changed += (d > 0) as usize;
    }
    let pixels = (w * h).max(1) as f64;
    c.far_share = far as f64 / pixels;
    c.mean = total as f64 / pixels;
    (c, diff)
}

#[derive(Serialize)]
pub(crate) struct CaseReport {
    pub name: String,
    pub scene: String,
    pub args: Vec<String>,
    /// pass, fail, error, missing, blessed or skip.
    pub status: &'static str,
    /// Passed, but not byte-identical with its golden (#387): some pixel
    /// or grid cell moved inside the tolerance. A `--bless-drifted` blesses
    /// exactly these, and keeps the flag on the `blessed` report.
    pub drift: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Comparison>,
    pub tolerance: Tolerance,
    pub render: String,
    /// The golden this case compared with: the plain one or a variant.
    pub golden: String,
    /// Where this adapter's variant of the golden goes (#314), whether or
    /// not there is one: the path to copy a render to when blessing a
    /// variant by hand from another machine (a CI artifact).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<TextComparison>,
    /// A sequence case's counts against its budget (#478).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence: Option<SequenceReport>,
    /// The text golden's limit (`text_cells`).
    #[serde(skip)]
    pub text_cells: usize,
    /// The rows of `<name>.text.diff`, for the contact sheet.
    #[serde(skip)]
    pub text_diff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// How long the render took.
    pub ms: u128,
    /// The golden as it was before this run (a `--bless` writes over it),
    /// copied into the out dir for the contact sheet.
    #[serde(skip)]
    pub had_golden: bool,
    /// The package whose list the case is in (#1745); none: the kernel's.
    pub package: Option<String>,
}

impl CaseReport {
    /// Whether any pixel, or any cell of the grid, differs from the golden.
    pub fn moved(&self) -> bool {
        self.comparison.is_some_and(|c| c.changed > 0)
            || self.text.as_ref().is_some_and(|t| t.cells > 0)
    }
}

/// The key an adapter's golden variants carry (#314): `warp` for the
/// software DX12 adapter, `lavapipe` for Mesa's software Vulkan, else the
/// backend's name. Keyed by backend rather than by GPU: one card under
/// DX12 and Vulkan differs more than two cards under one backend.
pub fn adapter_key(info: &wgpu::AdapterInfo) -> String {
    let software = info.device_type == wgpu::DeviceType::Cpu
        || info.name.contains("Basic Render Driver")
        || info.name.to_lowercase().contains("llvmpipe");
    match info.backend {
        wgpu::Backend::Dx12 if software => "warp".into(),
        wgpu::Backend::Vulkan if software => "lavapipe".into(),
        b => format!("{b:?}").to_lowercase(),
    }
}

/// `<dir>/<stem>.<key>.<ext>`: the variant of `golden` (an image, or a
/// text golden's `.txt`) for adapter `key`.
fn variant_path(golden: &Path, key: &str) -> PathBuf {
    let stem = golden
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = golden
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "png".into());
    golden.with_file_name(format!("{stem}.{key}.{ext}"))
}

/// The parser `flint render`'s flags go through when a case runs in this
/// process: the same `RenderArgs` the subcommand takes.
#[derive(clap::Parser)]
#[command(name = "flint render")]
struct RenderCli {
    #[command(flatten)]
    args: super::render::RenderArgs,
}

/// How a case's render went.
enum Rendered {
    /// With the user styles' errors it raised: a spawned render's whole
    /// log, or in this process [`user_style_errors`] (the messages
    /// `flint render` prints as warnings).
    Done(String),
    NoGpu,
    Failed(String),
}

/// The run's pipeline line (#911): how many the cases built and how many
/// they took from an earlier case, and ASCII's glyph pipeline's own count,
/// which was one a case before.
fn pipeline_summary(kept: bool) -> String {
    let mut counts = flint_render::pipeline_cache::counts();
    // The models' and files' textures and the meshes' buffers ride the
    // same cache (#961), counted apart: uploads, not compiles
    let textures = counts
        .remove(flint_render::KEPT_TEXTURE_LABEL)
        .unwrap_or_default();
    let meshes = counts
        .remove(flint_render::KEPT_GEOMETRY_LABEL)
        .unwrap_or_default();
    let built: u64 = counts.values().map(|c| c.built).sum();
    let reused: u64 = counts.values().map(|c| c.reused).sum();
    let glyph = counts
        .get(ASCII_GLYPH_PIPELINE)
        .copied()
        .unwrap_or_default();
    format!(
        "pipelines: {built} built, {reused} reused from an earlier case{}; \
         ASCII glyph pipeline built {}, reused {}; \
         textures: {} uploaded, {} reused; mesh buffers: {} uploaded, {} reused",
        if kept { "" } else { " (--fresh-pipelines)" },
        glyph.built,
        glyph.reused,
        textures.built,
        textures.reused,
        meshes.built,
        meshes.reused
    )
}

/// The label of ASCII's glyph pipeline, the one the summary names.
const ASCII_GLYPH_PIPELINE: &str = "ASCII Pipeline";

/// Every user style's error the last render on `host` met, a line each, as
/// `flint render` warns of them: what an in-process case's `error` is
/// checked against. Each render has a registry of its own (#742).
fn user_style_errors(host: &super::render::RenderHost) -> String {
    host.style_errors()
        .into_iter()
        .map(|(_, e)| e + "\n")
        .collect()
}

/// `path` from the working directory where it lies under it, with `/`.
fn from_here(path: &Path) -> String {
    std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| path.to_path_buf())
        .display()
        .to_string()
        .replace('\\', "/")
}

/// Sets the working directory back when dropped.
struct CwdGuard(Option<PathBuf>);

impl Drop for CwdGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::env::set_current_dir(dir);
        }
    }
}

/// Whether a failed render's log is `RenderError::AdapterNotFound`. Only
/// that message: wgpu logs warnings that name adapters on every run here
/// ("Adapter is not Vulkan compliant, hiding adapter"), and matching the
/// word made any failing case read as "no GPU" and skip the rest (#329).
fn looks_like_no_gpu(log: &str) -> bool {
    log.contains("Failed to get adapter")
}

/// One case's `flint render` in a process of its own, run from `root`.
fn render_spawned(flint: &Path, root: &Path, argv: &[std::ffi::OsString]) -> Result<Rendered> {
    let output = Command::new(flint)
        .current_dir(root)
        .args(argv)
        .output()
        .with_context(|| format!("running {}", flint.display()))?;
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if output.status.success() {
        return Ok(Rendered::Done(log));
    }
    Ok(if looks_like_no_gpu(&log) {
        Rendered::NoGpu
    } else {
        Rendered::Failed(log)
    })
}

/// One case's `flint render` in this process, on `host`'s GPU (#329). The
/// working directory is already the suite's root. A panic drops the GPU
/// (a device that panicked mid-frame isn't one to trust) and reruns the
/// case in its own process, whose log says what went wrong.
fn render_in_process(
    host: &mut super::render::RenderHost,
    flint: &Path,
    root: &Path,
    argv: &[std::ffi::OsString],
) -> Result<Rendered> {
    use clap::Parser;
    let mut cli = match RenderCli::try_parse_from(
        std::iter::once(std::ffi::OsString::from("flint render")).chain(argv[1..].iter().cloned()),
    ) {
        Ok(cli) => cli,
        Err(e) => {
            let e = super::render_retired::explained(e, argv);
            return Ok(Rendered::Failed(e.to_string()));
        }
    };
    cli.args.command_line = argv[1..].to_vec();
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        super::render::run_in(cli.args, host)
    }));
    match ran {
        Ok(Ok(())) => Ok(Rendered::Done(user_style_errors(host))),
        Ok(Err(e)) => {
            let log = format!("{e:#}");
            Ok(if looks_like_no_gpu(&log) {
                Rendered::NoGpu
            } else {
                Rendered::Failed(log)
            })
        }
        Err(_) => {
            host.drop_device();
            crate::output::say!("  (panicked in this process; running the case again in its own)");
            match render_spawned(flint, root, argv)? {
                Rendered::Failed(log) => Ok(Rendered::Failed(format!(
                    "panicked in-process; in its own process:\n{log}"
                ))),
                other => Ok(other),
            }
        }
    }
}

/// One list as a run reads it (#1745): its manifest, the folder its goldens
/// are in, the root its cases run from, and whether this build has its
/// package.
struct List {
    path: PathBuf,
    manifest: Manifest,
    here: PathBuf,
    root: PathBuf,
    built: bool,
}

impl List {
    fn read(path: &Path) -> Result<List> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let manifest: Manifest =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let here = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        // Absolute, as in-process cases run with the suite's root as the
        // working directory
        let here = std::path::absolute(here).unwrap_or_else(|_| here.to_path_buf());
        let root = match &manifest.suite.root {
            Some(r) => here.join(r),
            None => PathBuf::from("."),
        };
        let root = std::path::absolute(&root).unwrap_or(root);
        // A list of a package this build lacks is skipped, saying so
        let built = manifest
            .suite
            .needs()
            .all(|p| flint_player::packages::registry().has(p));
        Ok(List {
            path: path.to_path_buf(),
            manifest,
            here,
            root,
            built,
        })
    }

    /// `the kernel's`, `` `<package>`'s `` or `` `<package>`'s with `rig` ``,
    /// for what a run prints.
    fn whose(&self) -> String {
        let with: String = self
            .manifest
            .suite
            .with
            .iter()
            .map(|w| format!(" with `{w}`"))
            .collect();
        match &self.manifest.suite.package {
            Some(p) => format!("`{p}`'s{with}"),
            None => "the kernel's".into(),
        }
    }

    /// The packages its cases need that this build lacks.
    fn lacking(&self) -> Vec<String> {
        self.manifest
            .suite
            .needs()
            .filter(|p| !flint_player::packages::registry().has(p))
            .map(String::from)
            .collect()
    }
}

impl Suite {
    /// The packages a build must have to run the list: its own, then its
    /// `with` (#1811).
    fn needs(&self) -> impl Iterator<Item = &str> {
        self.package
            .iter()
            .chain(self.with.iter())
            .map(String::as_str)
    }
}

/// What the `--case` filters pick of a run's case names.
#[derive(Debug, PartialEq)]
struct Picked<'a> {
    /// One a name: whether the run draws it.
    chosen: Vec<bool>,
    /// Each filter that names no case, with the names that contain it,
    /// which it picks instead (#388), so a run says so.
    by_word: Vec<(&'a str, Vec<&'a str>)>,
}

/// The `--case` filters against every case of the run (#388, #1954). A
/// filter that is exactly a case's name picks that case alone; one that
/// names none picks every case whose name contains it, unless `exact`,
/// when it is an error naming it. That is what keeps a case that moved to
/// another list from quietly running its neighbours in its place: CI's FXC
/// step named `invert` in the rig's list after it went to invert's, and
/// drew three ASCII reveals instead. No filters: every case.
fn pick_cases<'a>(names: &[&'a str], filters: &'a [String], exact: bool) -> Result<Picked<'a>> {
    if filters.is_empty() {
        return Ok(Picked {
            chosen: vec![true; names.len()],
            by_word: Vec::new(),
        });
    }
    let (named, words): (Vec<&str>, Vec<&str>) = filters
        .iter()
        .map(String::as_str)
        .partition(|f| names.contains(f));
    if exact && !words.is_empty() {
        let quoted = words
            .iter()
            .map(|w| format!("'{w}'"))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "--exact: no case is named {quoted}; a case that moved to another list runs \
             when that list is in the run (no manifest reads every list of the engine)"
        );
    }
    let by_word = words
        .iter()
        .map(|w| {
            (
                *w,
                names.iter().copied().filter(|n| n.contains(w)).collect(),
            )
        })
        .collect();
    let chosen = names
        .iter()
        .map(|n| named.contains(n) || words.iter().any(|w| n.contains(w)))
        .collect();
    Ok(Picked { chosen, by_word })
}

/// Run every case of `paths`' lists as one run (#1745): one device, one
/// out dir, one report and sheet. A case's name is unique across them. A
/// list whose package this build lacks has its cases skipped, each saying
/// why, and each case must sit in the list its files say
/// ([`super::golden_lists::misplaced`]).
pub fn run_lists(paths: &[PathBuf], args: &GoldenArgs) -> Result<()> {
    let started_suite = std::time::Instant::now();
    let lists = paths
        .iter()
        .map(|p| List::read(p))
        .collect::<Result<Vec<_>>>()?;
    let suite_name = match lists.as_slice() {
        [one] => one.manifest.suite.name.clone(),
        _ => "goldens".to_string(),
    };
    let manifest_shown = lists
        .iter()
        .map(|l| l.path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let out_dir = match &args.out_dir {
        Some(d) => PathBuf::from(d),
        None => std::env::temp_dir().join("flint-goldens").join(&suite_name),
    };
    let golden_copies = out_dir.join("golden");
    std::fs::create_dir_all(&golden_copies)
        .with_context(|| format!("creating {}", golden_copies.display()))?;
    // `flint render` runs from the suite's root; give it absolute outputs
    let out_dir = std::path::absolute(&out_dir).unwrap_or(out_dir);
    let golden_copies = out_dir.join("golden");

    let mut names = std::collections::HashMap::new();
    for list in &lists {
        for case in &list.manifest.cases {
            case.check()
                .with_context(|| format!("in {}", list.path.display()))?;
            if let Some(first) = names.insert(case.name.as_str(), &list.path) {
                bail!(
                    "case '{}' appears twice: in {} and {}",
                    case.name,
                    first.display(),
                    list.path.display()
                );
            }
        }
    }
    let all: Vec<(&List, &Case)> = lists
        .iter()
        .flat_map(|l| l.manifest.cases.iter().map(move |c| (l, c)))
        .collect();
    let all_names: Vec<&str> = all.iter().map(|(_, c)| c.name.as_str()).collect();
    let picked = pick_cases(&all_names, &args.cases, args.exact)
        .with_context(|| format!("in {manifest_shown}"))?;
    for (filter, by_word) in &picked.by_word {
        if by_word.is_empty() {
            crate::output::say!("--case '{filter}' names no case, and no name contains it");
        } else {
            crate::output::say!(
                "--case '{filter}' names no case: it picks the {} whose name contains it ({})",
                by_word.len(),
                by_word.join(", ")
            );
        }
    }
    let chosen: Vec<(&List, &Case)> = all
        .into_iter()
        .zip(&picked.chosen)
        .filter_map(|(lc, &on)| on.then_some(lc))
        .collect();
    if chosen.is_empty() {
        bail!("no cases to run in {manifest_shown}");
    }
    // Each case in the list its files say (#1745): the kernel's reaches no
    // package, a package's its own and what that requires
    let mut misplaced = Vec::new();
    let mut packages_by_root: std::collections::HashMap<
        &Path,
        Option<flint_core::package::Packages>,
    > = Default::default();
    for (list, case) in &chosen {
        let packages = packages_by_root
            .entry(list.root.as_path())
            .or_insert_with(|| super::golden_lists::packages_for(&list.root));
        let Some(packages) = packages else {
            continue;
        };
        let mut uses = super::golden_lists::case_uses(&list.root, &case.scene, packages);
        super::golden_lists::arg_uses(&case.args, packages, &mut uses);
        misplaced.extend(super::golden_lists::misplaced(
            &case.name,
            list.manifest.suite.package.as_deref(),
            &list.manifest.suite.with,
            &uses,
            packages,
        ));
    }
    if !misplaced.is_empty() {
        bail!(
            "{} case(s) in the wrong list:\n  {}",
            misplaced.len(),
            misplaced.join("\n  ")
        );
    }

    let flint = std::env::current_exe().context("finding the flint binary")?;
    crate::output::say!(
        "goldens '{}': {} case(s){}, {}, from {}",
        suite_name,
        chosen.len(),
        if args.bless || args.bless_variant {
            ", blessing"
        } else {
            ""
        },
        if args.isolate {
            "a process each"
        } else {
            "one process"
        },
        lists
            .iter()
            .map(|l| l.root.display().to_string())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ")
    );
    // What this build runs of each list, and what it skips and why (#1745)
    let mut skipped_packages: Vec<String> = Vec::new();
    let mut skipped_cases = 0;
    for list in &lists {
        let count = chosen
            .iter()
            .filter(|(l, _)| std::ptr::eq(*l, list))
            .count();
        if count == 0 {
            continue;
        }
        if list.built {
            crate::output::say!(
                "  list  {} ({count} case(s)): {}",
                list.whose(),
                from_here(&list.path)
            );
        } else {
            let lacking = list.lacking();
            crate::output::say!(
                "  skip  {} ({count} case(s)): this build has no {} (Cargo feature{} {})",
                list.whose(),
                lacking
                    .iter()
                    .map(|p| format!("`{p}` package"))
                    .collect::<Vec<_>>()
                    .join(" or "),
                if lacking.len() > 1 { "s" } else { "" },
                lacking
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            skipped_cases += count;
            for p in lacking {
                if !skipped_packages.contains(&p) {
                    skipped_packages.push(p);
                }
            }
        }
    }
    if args.require_packages && !skipped_packages.is_empty() {
        bail!(
            "--require-packages, and this build lacks {}: build with every package",
            skipped_packages
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    // The adapter the cases will draw on (in this process, or children that
    // inherit WGPU_BACKEND / WGPU_ADAPTER_NAME), so a report says what drew
    // it: the tolerance holds between adapters, not pixels (#314)
    let info = pollster::block_on(flint_render::gpu_select::request_adapter(
        &flint_render::gpu_select::instance(),
        None,
    ))
    .map(|a| a.get_info());
    // On DX12 it names the shader compiler too (#912)
    let adapter = info.as_ref().map(flint_render::gpu_select::adapter_line);
    let key = info.as_ref().map(adapter_key);
    crate::output::say!(
        "adapter: {}{}",
        adapter.as_deref().unwrap_or("none found"),
        key.as_deref()
            .map(|k| format!(", golden variants '*.{k}.png'"))
            .unwrap_or_default()
    );
    if args.bless_variant && key.is_none() {
        bail!("--bless-variant needs an adapter to name the variant after");
    }
    let blessing = args.bless || args.bless_variant;

    let mut host = super::render::RenderHost::default();
    // In one process the cases share their models' decodes and textures'
    // mip chains too: the files don't change during a run, and in a debug
    // build the two were most of a props case's time
    flint_import::memoize_imports(!args.isolate);
    flint_render::memoize_mip_chains(!args.isolate);
    // And their pipelines (#911): compiling them again was most of a
    // case's time. And their textures and mesh buffers (#961): on WARP
    // uploading a props scene's was most of the rest. Only what nothing writes is kept, so
    // no case sees another's state
    let keep_pipelines = !args.isolate && !args.fresh_pipelines;
    flint_render::pipeline_cache::set_enabled(keep_pipelines);
    flint_render::pipeline_cache::reset_counts();
    let _cwd = CwdGuard(if args.isolate {
        None
    } else {
        std::env::current_dir().ok()
    });
    let mut entered: Option<&Path> = None;

    let mut reports = Vec::new();
    let mut failed = 0usize;
    let mut no_gpu = false;
    for (list, case) in chosen {
        let manifest = &list.manifest;
        let here = &list.here;
        let root = &list.root;
        // In this process each case runs from its own list's root
        if !args.isolate && entered != Some(root.as_path()) {
            std::env::set_current_dir(root)
                .with_context(|| format!("entering {}", root.display()))?;
            entered = Some(root.as_path());
        }
        let width = case.width.unwrap_or(manifest.suite.width);
        let height = case.height.unwrap_or(manifest.suite.height);
        // A case that matches a second render of its own wants it exact:
        // one device, one process, the same scene (#417)
        let defaults = if case.matches.is_some() {
            Tolerance {
                level: 0,
                share: 0.0,
                mean: 0.0,
            }
        } else {
            manifest.tolerance
        };
        let tolerance = Tolerance {
            level: case.tolerance.level.unwrap_or(defaults.level),
            share: case.tolerance.share.unwrap_or(defaults.share),
            mean: case.tolerance.mean.unwrap_or(defaults.mean),
        };
        let reference = out_dir.join(format!("{}.reference.png", case.name));
        let sequence = case.frames.is_some();
        let plain = match &case.matches {
            // A sequence case has a budget, no golden (#478)
            _ if sequence => PathBuf::new(),
            Some(_) => reference.clone(),
            None => here.join(
                case.golden
                    .clone()
                    .unwrap_or_else(|| format!("{}.png", case.name)),
            ),
        };
        // This adapter's variant, when it has one, is the golden (#314).
        // A reference render is this adapter's already
        let variant = key
            .as_deref()
            .filter(|_| case.matches.is_none() && !sequence)
            .map(|k| variant_path(&plain, k));
        let golden = match &variant {
            Some(v) if args.bless_variant || v.exists() => v.clone(),
            _ => plain.clone(),
        };
        let render = out_dir.join(format!("{}.png", case.name));
        let mut report = CaseReport {
            name: case.name.clone(),
            scene: case.scene.clone(),
            args: case.args.clone(),
            status: "skip",
            drift: false,
            comparison: None,
            tolerance,
            render: render.display().to_string(),
            golden: golden.display().to_string(),
            variant: variant.as_ref().map(|v| v.display().to_string()),
            adapter: adapter.clone(),
            diff: None,
            text: None,
            sequence: None,
            text_cells: case.text_cells,
            text_diff: None,
            message: None,
            ms: 0,
            had_golden: false,
            package: manifest.suite.package.clone(),
        };
        if !list.built {
            report.message = Some(format!(
                "this build has no `{}` package",
                list.lacking().join("` or `")
            ));
            reports.push(report);
            continue;
        }
        if no_gpu {
            report.message = Some("no GPU adapter".into());
            reports.push(report);
            continue;
        }

        let _ = std::fs::remove_file(&render);
        let diff_path = out_dir.join(format!("{}.diff.png", case.name));
        let _ = std::fs::remove_file(&diff_path);
        let text_diff_path = out_dir.join(format!("{}.text.diff", case.name));
        let _ = std::fs::remove_file(&text_diff_path);
        let golden_copy = golden_copies.join(format!("{}.png", case.name));
        let _ = std::fs::remove_file(&golden_copy);
        // A text golden has adapter variants too (#314): a glyph that flips
        // on WARP moves its cell, as it moves pixels
        let text_golden = case.text.as_ref().map(|t| {
            let plain = here.join(t);
            match key.as_deref().map(|k| variant_path(&plain, k)) {
                Some(v) if args.bless_variant || v.exists() => v,
                _ => plain,
            }
        });
        let text_render = out_dir.join(format!("{}.txt", case.name));
        let _ = std::fs::remove_file(&text_render);

        let _ = std::fs::remove_file(&reference);
        let flips_json = out_dir.join(format!("{}.flips.json", case.name));
        let _ = std::fs::remove_file(&flips_json);
        let argv_for = |flags: &[String], output: &Path, text: bool| {
            let mut argv: Vec<std::ffi::OsString> =
                vec!["render".into(), case.scene.clone().into()];
            argv.extend(
                [
                    "--width".to_string(),
                    width.to_string(),
                    "--height".to_string(),
                    height.to_string(),
                ]
                .into_iter()
                .chain(manifest.suite.args.iter().cloned())
                .chain(flags.iter().cloned())
                .map(Into::into),
            );
            if text {
                argv.push("--ascii-text".into());
                argv.push(text_render.clone().into_os_string());
            }
            // A sequence (#478): its frames and camera, the counts as JSON,
            // and its last frame as the render
            if sequence {
                argv.extend(case.sequence_flags().into_iter().map(Into::into));
                argv.push("--flip-json".into());
                argv.push(flips_json.clone().into_os_string());
                argv.push("--last-frame".into());
            }
            argv.push("--output".into());
            argv.push(output.as_os_str().to_owned());
            argv
        };
        let argv = argv_for(&case.args, &render, text_golden.is_some());

        let started = std::time::Instant::now();
        let mut draw = |argv: &[std::ffi::OsString]| {
            if args.isolate {
                render_spawned(&flint, root, argv)
            } else {
                render_in_process(&mut host, &flint, root, argv)
            }
        };
        let mut rendered = draw(&argv)?;
        // The reference the case must match: its scene again, with the
        // case's `matches` flags in place of its own
        if let (Rendered::Done(_), Some(flags)) = (&rendered, &case.matches) {
            if let bad @ (Rendered::NoGpu | Rendered::Failed(_)) =
                draw(&argv_for(flags, &reference, false))?
            {
                rendered = match bad {
                    Rendered::Failed(log) => {
                        Rendered::Failed(format!("the reference render failed:\n{log}"))
                    }
                    other => other,
                };
            }
        }
        let ms = started.elapsed().as_millis();
        report.ms = ms;
        match rendered {
            Rendered::Done(log) => {
                // A user style's error the case expects (#417)
                if let Some(want) = &case.error {
                    if !log.contains(want.as_str()) {
                        failed += 1;
                        crate::output::say!(
                            "  FAIL  {:<28} no user style error holding '{want}'; errors:\n{log}",
                            case.name
                        );
                        report.status = "fail";
                        report.message = Some(format!(
                            "expected a user style error holding '{want}', got:\n{log}"
                        ));
                        reports.push(report);
                        continue;
                    }
                }
            }
            Rendered::NoGpu => {
                no_gpu = true;
                crate::output::say!("  SKIP  {:<28} no GPU adapter", case.name);
                report.message = Some("no GPU adapter".into());
                reports.push(report);
                continue;
            }
            Rendered::Failed(log) => {
                failed += 1;
                crate::output::say!("  FAIL  {:<28} flint render failed:\n{log}", case.name);
                report.status = "error";
                report.message = Some(log);
                reports.push(report);
                continue;
            }
        }
        // A sequence case is its counts against its budget (#478)
        if sequence {
            let stats: super::frame_seq::FlipStats = serde_json::from_str(
                &std::fs::read_to_string(&flips_json)
                    .with_context(|| format!("reading {}", flips_json.display()))?,
            )
            .with_context(|| format!("parsing {}", flips_json.display()))?;
            let seq = SequenceReport::of(case, stats);
            let pass = seq.passes();
            let flips_limit = seq
                .max_flips
                .map(|m| format!(" (limit {m:.1})"))
                .unwrap_or_default();
            crate::output::say!(
                "  {}  {:<28} {:.2} reversals/frame (limit {:.2}), {:.1} flips/frame{}, \
                 {} frames, {}, {} ms",
                if pass { "PASS" } else { "FAIL" },
                case.name,
                seq.reversals_per_frame,
                seq.max_reversals,
                seq.flips_per_frame,
                flips_limit,
                seq.frames,
                seq.motion,
                ms
            );
            if !pass {
                report.message = Some(format!(
                    "over its shimmer budget: {:.2} reversals a frame (limit {:.2}), \
                     {:.1} flips a frame{flips_limit}",
                    seq.reversals_per_frame, seq.max_reversals, seq.flips_per_frame,
                ));
            }
            report.status = if pass { "pass" } else { "fail" };
            report.sequence = Some(seq);
            failed += (!pass) as usize;
            reports.push(report);
            continue;
        }
        let got = image::open(&render)
            .with_context(|| format!("reading {}", render.display()))?
            .to_rgba8();

        let got_text = match &text_golden {
            Some(_) => Some(
                std::fs::read_to_string(&text_render)
                    .with_context(|| format!("reading {}", text_render.display()))?,
            ),
            None => None,
        };

        // The golden as it stands, compared before any --bless writes over
        // it: what a bless changes is what its reviewer has to look at
        // (A --bless-variant with no variant yet shows the plain golden)
        let shown = if golden.exists() { &golden } else { &plain };
        let want = image::open(shown).map(|img| img.to_rgba8());
        if let Ok(want) = &want {
            report.had_golden = want.save(&golden_copy).is_ok();
        }
        let mut pass;
        match &want {
            Err(e) => {
                pass = false;
                report.status = "missing";
                report.message = Some(format!("no golden: {e}"));
            }
            Ok(want) if want.dimensions() != got.dimensions() => {
                pass = false;
                report.status = "fail";
                report.message = Some(format!(
                    "size {:?} differs from the golden's {:?}",
                    got.dimensions(),
                    want.dimensions()
                ));
            }
            Ok(want) => {
                let (cmp, diff) = compare(want, &got, tolerance.level);
                pass = cmp.passes(&tolerance);
                if !pass || cmp.changed > 0 {
                    diff.save(&diff_path).ok();
                    report.diff = Some(diff_path.display().to_string());
                }
                report.comparison = Some(cmp);
            }
        }
        // The structural golden (#317): the grid, cell for cell
        if let (Some(path), Some(got_text)) = (&text_golden, &got_text) {
            let want_text = std::fs::read_to_string(path)
                .or_else(|_| std::fs::read_to_string(here.join(case.text.as_deref().unwrap_or(""))))
                .unwrap_or_default();
            let (tc, text_diff) = compare_text(&want_text, got_text);
            let text_pass = tc.size == tc.golden_size && tc.cells <= case.text_cells;
            if !blessing {
                crate::output::say!(
                    "  {}  {:<28} text {}x{}: {} cell(s) in {} row(s) differ (limit {})",
                    if text_pass { "PASS" } else { "FAIL" },
                    case.name,
                    tc.size[0],
                    tc.size[1],
                    tc.cells,
                    tc.rows,
                    case.text_cells
                );
            }
            if tc.cells > 0 {
                std::fs::write(&text_diff_path, &text_diff).ok();
                report.text_diff = Some(text_diff);
            }
            if !text_pass && report.message.is_none() {
                report.message = Some(format!(
                    "text: {} cell(s) differ from {}",
                    tc.cells,
                    path.display()
                ));
            }
            pass &= text_pass;
            report.text = Some(tc);
        }

        // Inside the tolerance but not the golden's bytes (#387). A case
        // matching its own reference has no golden to go stale, so no drift
        report.drift = pass && report.moved() && case.matches.is_none();
        // A case matching its own reference has no golden to bless: it is
        // compared as ever, and a bless doesn't fail on it
        if (blessing || (args.bless_drifted && report.drift)) && case.matches.is_none() {
            if let Some(parent) = golden.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            save_golden(&got, &golden).with_context(|| format!("writing {}", golden.display()))?;
            if let (Some(path), Some(text)) = (&text_golden, &got_text) {
                std::fs::write(path, text)
                    .with_context(|| format!("writing {}", path.display()))?;
                crate::output::say!("  BLESS {:<28} -> {}", case.name, path.display());
            }
            let moved = match &report.comparison {
                Some(c) if c.changed == 0 => "unchanged".to_string(),
                Some(c) => format!(
                    "{} pixel(s) moved, {:.2}% past {}",
                    c.changed,
                    c.far_share * 100.0,
                    tolerance.level
                ),
                None => "new".to_string(),
            };
            crate::output::say!(
                "  BLESS {:<28} -> {} ({moved}, {ms} ms)",
                case.name,
                golden.display()
            );
            report.status = "blessed";
            reports.push(report);
            continue;
        }

        match (&report.comparison, report.status) {
            (Some(cmp), _) => crate::output::say!(
                "  {}  {:<28} {:>6.2}% past {} (limit {:.2}%), mean {:.2} (limit {:.2}), max {}, {} ms{}",
                if pass { "PASS" } else { "FAIL" },
                case.name,
                cmp.far_share * 100.0,
                tolerance.level,
                tolerance.share * 100.0,
                cmp.mean,
                tolerance.mean,
                cmp.max,
                ms,
                if case.matches.is_some() {
                    ", against its reference render"
                } else if golden != plain {
                    ", against its variant"
                } else {
                    ""
                }
            ),
            (None, "missing") => crate::output::say!(
                "  FAIL  {:<28} no golden at {}; --bless makes it",
                case.name,
                golden.display()
            ),
            (None, _) => crate::output::say!(
                "  FAIL  {:<28} {}",
                case.name,
                report.message.as_deref().unwrap_or("")
            ),
        }
        if report.drift {
            let text = report
                .text
                .as_ref()
                .filter(|t| t.cells > 0)
                .map(|t| format!(", {} grid cell(s)", t.cells))
                .unwrap_or_default();
            let pixels = report
                .comparison
                .map(|c| format!("{} pixel(s) moved (max {})", c.changed, c.max))
                .unwrap_or_default();
            crate::output::say!(
                "  DRIFT {:<28} {pixels}{text}: inside the tolerance, not byte-identical",
                case.name
            );
        }
        if report.status == "skip" {
            report.status = if pass { "pass" } else { "fail" };
        }
        failed += (!pass) as usize;
        reports.push(report);
    }
    drop(_cwd);
    flint_import::memoize_imports(false);
    flint_render::memoize_mip_chains(false);

    // The drift tally (#387): zero, or the cases that have it
    let drifted: Vec<&str> = reports
        .iter()
        .filter(|r| r.drift && r.status == "pass")
        .map(|r| r.name.as_str())
        .collect();
    let rebless: Vec<&str> = reports
        .iter()
        .filter(|r| r.drift && r.status == "blessed")
        .map(|r| r.name.as_str())
        .collect();
    let compared = reports.iter().filter(|r| r.comparison.is_some()).count();
    if args.bless_drifted {
        crate::output::say!(
            "re-blessed {} drifted case(s){}",
            rebless.len(),
            if rebless.is_empty() {
                String::new()
            } else {
                format!(": {}", rebless.join(", "))
            }
        );
    } else if !blessing && compared > 0 {
        if drifted.is_empty() {
            crate::output::say!(
                "drift: none, every passing case is byte-identical with its golden"
            );
        } else {
            crate::output::say!(
                "drift: {} passing case(s) not byte-identical with their golden: {}
                   (--bless-drifted re-blesses only those, for a catch-up commit)",
                drifted.len(),
                drifted.join(", ")
            );
        }
    }

    let seconds = started_suite.elapsed().as_secs_f64();
    let report_path = out_dir.join("report.json");
    std::fs::write(&report_path, serde_json::to_string_pretty(&reports)?)
        .with_context(|| format!("writing {}", report_path.display()))?;
    let sheet = super::golden_sheet::Sheet {
        suite: &suite_name,
        manifest: &manifest_shown,
        bless: blessing || args.bless_drifted,
        isolate: args.isolate,
        seconds,
        no_gpu,
    };
    let sheet_path = out_dir.join("index.html");
    std::fs::write(&sheet_path, super::golden_sheet::html(&sheet, &reports))
        .with_context(|| format!("writing {}", sheet_path.display()))?;
    crate::output::say!(
        "{} case(s) in {seconds:.1} s ({}); contact sheet: {}",
        reports.len(),
        if args.isolate {
            "a process each".to_string()
        } else {
            format!("one process, {} GPU device(s)", host.devices_made)
        },
        sheet_path.display()
    );
    if !args.isolate {
        crate::output::say!("{}", pipeline_summary(keep_pipelines));
    }
    flint_render::pipeline_cache::set_enabled(false);
    // The document is report.json's cases with the run around them; a
    // failing suite prints it before the error that exits 1
    crate::output::when_json(|| {
        let shown = |p: &Path| p.display().to_string().replace('\\', "/");
        let lists: Vec<_> = lists
            .iter()
            .map(|l| {
                serde_json::json!({
                    "manifest": shown(&l.path),
                    "package": l.manifest.suite.package,
                    "with": l.manifest.suite.with,
                    "built": l.built,
                })
            })
            .collect();
        serde_json::json!({
            "suite": suite_name,
            "manifest": manifest_shown.replace('\\', "/"),
            "lists": lists,
            "skipped_packages": skipped_packages,
            "valid": failed == 0 || blessing,
            "failed": failed,
            "drifted": drifted,
            "no_gpu": no_gpu,
            "seconds": seconds,
            "report": shown(&report_path),
            "sheet": shown(&sheet_path),
            "cases": serde_json::to_value(&reports).unwrap_or_default(),
        })
    });

    if !skipped_packages.is_empty() {
        crate::output::say!(
            "skipped {skipped_cases} case(s) of the packages this build lacks: {}",
            skipped_packages.join(", ")
        );
    }
    if failed > 0 && !blessing {
        bail!("{failed} case(s) failed against their goldens");
    }
    if no_gpu {
        if args.require_gpu || flint_render::gpu_select::gpu_required() {
            bail!(
                "no GPU adapter, and --require-gpu (or FLINT_REQUIRE_GPU); adapters: {:?}",
                flint_render::list_adapters()
            );
        }
        crate::output::say!(
            "no GPU adapter: skipped (--require-gpu or FLINT_REQUIRE_GPU=1 fails instead)"
        );
    }
    Ok(())
}

/// A golden as `--bless` writes it (#1918): RGB when every pixel is opaque,
/// as a render's are, at the encoder's best compression. A golden is read
/// back `to_rgba8()`, so this is the render pixel for pixel, in fewer bytes
/// than `RgbaImage::save` wrote (fast zlib, an alpha of 255 everywhere):
/// measured at #1918, 18 to 71% of them by case (`ascii-full-dither` 157.7
/// to 28.3 KB), within about 1% of `pack_book_images.py --goldens`, which
/// packed all the goldens to 58% of them (29.41 to 17.14 MB). Every byte
/// here is in every game's `engine/` (ADR 0122), and `scripts/size-check.py`
/// refuses a golden PNG that still carries alpha.
fn save_golden(img: &image::RgbaImage, path: &Path) -> Result<()> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    let (w, h) = img.dimensions();
    let raw = img.as_raw();
    let opaque = raw.chunks_exact(4).all(|p| p[3] == 255);
    let rgb;
    let (bytes, colour) = if opaque {
        rgb = image::DynamicImage::ImageRgba8(img.clone()).into_rgb8();
        (rgb.as_raw().as_slice(), ExtendedColorType::Rgb8)
    } else {
        (raw.as_slice(), ExtendedColorType::Rgba8)
    };
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Best, FilterType::Adaptive)
        .write_image(bytes, w, h, colour)?;
    std::fs::write(path, out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1918: a blessed golden is RGB when the render is opaque, reads back
    /// as the same RGBA pixels, and is smaller than `RgbaImage::save`'s.
    #[test]
    fn a_blessed_golden_is_packed_and_reads_back_the_same_pixels() {
        let dir = std::env::temp_dir().join(format!("flint-save-golden-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbaImage::from_fn(97, 61, |x, y| {
            image::Rgba([
                (x * 7 % 251) as u8,
                (y * 13 % 241) as u8,
                ((x ^ y) % 199) as u8,
                255,
            ])
        });
        let packed = dir.join("packed.png");
        let plain = dir.join("plain.png");
        save_golden(&img, &packed).unwrap();
        img.save(&plain).unwrap();
        let back = image::open(&packed).unwrap();
        assert_eq!(back.color(), image::ColorType::Rgb8);
        assert_eq!(back.to_rgba8(), img);
        let size = |p: &Path| std::fs::metadata(p).unwrap().len();
        assert!(
            size(&packed) < size(&plain),
            "{} vs {}",
            size(&packed),
            size(&plain)
        );

        // A render with any transparency keeps its alpha
        let mut clear = img.clone();
        clear.put_pixel(3, 4, image::Rgba([1, 2, 3, 128]));
        save_golden(&clear, &packed).unwrap();
        let back = image::open(&packed).unwrap();
        assert_eq!(back.color(), image::ColorType::Rgba8);
        assert_eq!(back.to_rgba8(), clear);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn solid(v: u8) -> image::RgbaImage {
        image::RgbaImage::from_pixel(10, 10, image::Rgba([v, v, v, 255]))
    }

    /// #1954: `invert` left the rig's list for invert's, and CI's FXC step,
    /// still reading the rig's, drew the ASCII reveals with `invert` in
    /// their names instead. A word still picks what contains it (#388, and
    /// says so); with `--exact` it fails, naming the word.
    #[test]
    fn a_case_that_names_no_case_picks_by_word_unless_exact() {
        let rig = [
            "edges-view",
            "ascii-reveal-iris-invert",
            "ascii-reveal-invert-zero",
        ];
        let filters = |fs: &[&str]| fs.iter().map(|f| f.to_string()).collect::<Vec<_>>();

        let fs = filters(&["invert", "edges-view"]);
        let picked = pick_cases(&rig, &fs, false).unwrap();
        assert_eq!(picked.chosen, [true, true, true]);
        assert_eq!(
            picked.by_word,
            [(
                "invert",
                vec!["ascii-reveal-iris-invert", "ascii-reveal-invert-zero"]
            )]
        );
        let err = pick_cases(&rig, &fs, true).unwrap_err().to_string();
        assert!(err.contains("no case is named 'invert'"), "{err}");

        // Every list in the run: the name is exact, so it is the one case
        let every = ["invert", "edges-view", "ascii-reveal-iris-invert"];
        let picked = pick_cases(&every, &fs, true).unwrap();
        assert_eq!(picked.chosen, [true, true, false]);
        assert!(picked.by_word.is_empty());

        // An exact name skips the names that contain it (#388)
        let fs = filters(&["edges-view"]);
        let names = ["edges-view", "edges-view-inkline"];
        assert_eq!(
            pick_cases(&names, &fs, false).unwrap().chosen,
            [true, false]
        );

        // Every word the run misses is named at once
        let fs = filters(&["pencil-full", "edges-view", "watercolor"]);
        let err = pick_cases(&rig, &fs, true).unwrap_err().to_string();
        assert!(err.contains("'pencil-full', 'watercolor'"), "{err}");

        // No filter: every case
        assert_eq!(pick_cases(&rig, &[], true).unwrap().chosen, [true; 3]);
    }

    #[test]
    fn identical_images_compare_clean() {
        let (c, _) = compare(&solid(100), &solid(100), 48);
        assert_eq!(c, Comparison::default());
        assert!(c.passes(&Tolerance::default()));
    }

    #[test]
    fn a_few_far_pixels_pass_and_many_fail() {
        let want = solid(0);
        let mut got = solid(0);
        got.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let (c, diff) = compare(&want, &got, 48);
        assert_eq!((c.max, c.changed), (255, 1));
        assert!((c.far_share - 0.01).abs() < 1e-9);
        assert!(c.passes(&Tolerance::default()));
        assert_eq!(diff.get_pixel(0, 0)[0], 255);

        let (c, _) = compare(&want, &solid(200), 48);
        assert!(!c.passes(&Tolerance::default()));
    }

    #[test]
    fn variants_are_keyed_by_backend_and_software_adapters_by_name() {
        let info = |name: &str, device_type, backend| wgpu::AdapterInfo {
            name: name.into(),
            ..wgpu::AdapterInfo::new(device_type, backend)
        };
        use wgpu::{Backend, DeviceType};
        let warp = info(
            "Microsoft Basic Render Driver",
            DeviceType::Cpu,
            Backend::Dx12,
        );
        assert_eq!(adapter_key(&warp), "warp");
        // Headless Windows lists a WARP that claims to be integrated
        let warp2 = info(
            "Microsoft Basic Render Driver",
            DeviceType::IntegratedGpu,
            Backend::Dx12,
        );
        assert_eq!(adapter_key(&warp2), "warp");
        let lava = info(
            "llvmpipe (LLVM 15.0.7, 256 bits)",
            DeviceType::Cpu,
            Backend::Vulkan,
        );
        assert_eq!(adapter_key(&lava), "lavapipe");
        let rtx = info(
            "NVIDIA GeForce RTX 4070",
            DeviceType::DiscreteGpu,
            Backend::Vulkan,
        );
        assert_eq!(adapter_key(&rtx), "vulkan");
        let rtx = info(
            "NVIDIA GeForce RTX 4070",
            DeviceType::DiscreteGpu,
            Backend::Dx12,
        );
        assert_eq!(adapter_key(&rtx), "dx12");
        assert_eq!(
            variant_path(Path::new("g/kuwahara.png"), "warp"),
            Path::new("g/kuwahara.warp.png")
        );
        assert_eq!(
            variant_path(Path::new("g/ascii_pbr_test.txt"), "warp"),
            Path::new("g/ascii_pbr_test.warp.txt")
        );
    }

    /// Every list of the engine (#1745): the kernel's, then each package's.
    fn every_manifest() -> Vec<(PathBuf, Manifest)> {
        let root =
            super::super::golden_lists::engine_root_from(Path::new(env!("CARGO_MANIFEST_DIR")))
                .unwrap();
        super::super::golden_lists::engine_lists(&root)
            .into_iter()
            .map(|path| {
                let manifest = toml::from_str(&std::fs::read_to_string(&path).unwrap())
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                (path, manifest)
            })
            .collect()
    }

    /// Every case of every list.
    fn every_case() -> Vec<Case> {
        every_manifest()
            .into_iter()
            .flat_map(|(_, m)| m.cases)
            .collect()
    }

    /// The lists (#1745): the kernel's has no package, each package's names
    /// its own folder's package, and a case name is one case across them
    /// all, as a run of every list needs (one out dir).
    #[test]
    fn each_package_list_names_its_package_and_names_are_unique() {
        let lists = every_manifest();
        assert!(lists.len() > 1, "no package has a list");
        let mut names = std::collections::HashSet::new();
        for (i, (path, manifest)) in lists.iter().enumerate() {
            let folder = path
                .parent()
                .and_then(|g| g.parent())
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned());
            match &manifest.suite.package {
                None => assert_eq!(i, 0, "{}: a package's list names it", path.display()),
                Some(p) => assert_eq!(Some(p), folder.as_ref(), "{}", path.display()),
            }
            for case in &manifest.cases {
                assert!(
                    names.insert(case.name.clone()),
                    "case '{}' twice",
                    case.name
                );
            }
        }
    }

    #[test]
    fn only_a_missing_adapter_reads_as_no_gpu() {
        assert!(looks_like_no_gpu(
            "Failed to create headless render context: Failed to get adapter"
        ));
        assert!(!looks_like_no_gpu(
            "WARN wgpu_hal::vulkan::adapter: Adapter is not Vulkan compliant, hiding adapter\n\
             thread 'main' panicked: wgpu error: Validation Error"
        ));
    }

    /// Every case's flags parse as `flint render`'s (#329: in one process
    /// they go through `RenderCli`, so a bad flag would fail its case, not
    /// the parse of a subcommand).
    #[test]
    fn every_case_parses_as_flint_render() {
        use clap::Parser;
        for (_, manifest) in every_manifest() {
            for case in &manifest.cases {
                case.check().unwrap();
                // A sequence case's flags are its keys' (#478)
                let sequence = case.frames.map(|_| {
                    [
                        "--flip-json".to_string(),
                        "f.json".into(),
                        "--last-frame".into(),
                    ]
                });
                let argv = ["flint render".to_string(), case.scene.clone()]
                    .into_iter()
                    .chain(manifest.suite.args.iter().cloned())
                    .chain(case.args.iter().cloned())
                    .chain(case.sequence_flags())
                    .chain(sequence.into_iter().flatten());
                if let Err(e) = RenderCli::try_parse_from(argv) {
                    panic!("case '{}': {e}", case.name);
                }
                // ...and so do the flags of the render it must match (#417)
                if let Some(flags) = &case.matches {
                    let argv = ["flint render".to_string(), case.scene.clone()]
                        .into_iter()
                        .chain(manifest.suite.args.iter().cloned())
                        .chain(flags.iter().cloned());
                    if let Err(e) = RenderCli::try_parse_from(argv) {
                        panic!("case '{}' matches: {e}", case.name);
                    }
                }
            }
        }
    }

    /// #478: a sequence case is held to a budget and has no golden, and
    /// only a sequence case takes the sequence keys.
    #[test]
    fn sequence_keys_go_together() {
        let case = |extra: &str| -> Result<()> {
            let text = format!("name = \"c\"\nscene = \"s.scene.toml\"\n{extra}");
            toml::from_str::<Case>(&text).unwrap().check()
        };
        let refused = |extra: &str, says: &str| {
            let e = format!("{:#}", case(extra).unwrap_err());
            assert!(e.contains(says), "{extra}: {e}");
        };
        case("").unwrap();
        case("frames = 30\norbit = 6.0\nmax_reversals = 0.5").unwrap();
        case("frames = 30\nmax_reversals = 0.5\nmax_flips = 9.0").unwrap();
        refused("orbit = 6.0", "add `frames`");
        refused("max_reversals = 1.0", "add `frames`");
        refused("frames = 30", "give `max_reversals`");
        refused(
            "frames = 30\nmax_reversals = 1.0\ngolden = \"x.png\"",
            "drop `golden`",
        );
        refused(
            "frames = 30\nmax_reversals = 1.0\nmatches = []",
            "drop `matches`",
        );
        refused(
            "frames = 30\nmax_reversals = 1.0\ntolerance = { mean = 1.0 }",
            "drop `tolerance`",
        );
        refused(
            "frames = 30\nmax_reversals = 1.0\norbit = 1.0\ncamera_path = \"c.toml\"",
            "not both",
        );
        refused(
            "frames = 30\nmax_reversals = 1.0\nargs = [\"--frame-dt\", \"0.1\"]",
            "--frame-dt in `args`",
        );
        let seq: Case =
            toml::from_str("name = \"c\"\nscene = \"s\"\nframes = 4\norbit = -2.5\nframe_dt = 0.5")
                .unwrap();
        assert_eq!(
            seq.sequence_flags(),
            ["--frames", "4", "--orbit", "-2.5", "--frame-dt", "0.5"]
        );
    }

    /// The budget is a mean a frame, reversals always and flips when given.
    #[test]
    fn a_sequence_passes_within_its_budget() {
        let mut seq = SequenceReport {
            reversals_per_frame: 0.5,
            max_reversals: 0.5,
            flips_per_frame: 20.0,
            ..Default::default()
        };
        assert!(seq.passes());
        seq.max_flips = Some(19.9);
        assert!(!seq.passes());
        seq.max_flips = Some(20.0);
        seq.reversals_per_frame = 0.51;
        assert!(!seq.passes());
    }

    #[test]
    fn text_goldens_count_each_moved_cell() {
        let (same, diff) = compare_text("ab\ncd\n", "ab\ncd\n");
        assert_eq!((same.cells, diff.as_str()), (0, ""));
        let (moved, diff) = compare_text("##..\n....\n", "#=..\n...:\n");
        assert_eq!((moved.cells, moved.rows), (2, 2));
        assert!(diff.contains("golden |##..|") && diff.contains("render |#=..|"));
        assert!(diff.contains("           ^\n"), "{diff}");
        let (short, _) = compare_text("ab\ncd\n", "ab\n");
        assert_eq!(
            (short.cells, short.golden_size, short.size),
            (2, [2, 2], [2, 1])
        );
    }

    #[test]
    fn every_case_has_a_golden_and_every_golden_a_case() {
        // A folder may hold more than one list (#1811: a package's own and
        // its list with the rig), whose goldens lie side by side
        let mut by_folder: std::collections::BTreeMap<PathBuf, Vec<Case>> = Default::default();
        for (path, manifest) in every_manifest() {
            by_folder
                .entry(path.parent().unwrap().to_path_buf())
                .or_default()
                .extend(manifest.cases);
        }
        for (dir, cases) in &by_folder {
            golden_files_match_cases(dir, cases);
        }
    }

    /// One folder's half of the test above: its goldens are its lists'
    /// cases', no more and no fewer.
    fn golden_files_match_cases(dir: &Path, cases: &[Case]) {
        let mut used = std::collections::HashSet::new();
        for case in cases {
            // A case that matches its own reference render has no golden
            // file, and a golden it named would never be read
            // ...nor does a sequence case, held to a budget (#478)
            if case.matches.is_some() || case.frames.is_some() {
                assert!(
                    case.golden.is_none() && case.text.is_none(),
                    "{} matches a reference render or is a sequence: it takes no golden",
                    case.name
                );
                continue;
            }
            let name = case
                .golden
                .clone()
                .unwrap_or_else(|| format!("{}.png", case.name));
            assert!(dir.join(&name).exists(), "{} has no golden", case.name);
            used.insert(name);
            if let Some(text) = &case.text {
                assert!(dir.join(text).exists(), "{} has no text golden", case.name);
                used.insert(text.clone());
            }
        }
        // An adapter's variant (#314) belongs to the golden it varies
        let keys = ["warp", "lavapipe", "vulkan", "dx12", "metal", "gl"];
        for entry in std::fs::read_dir(dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            let Some((stem, ext)) = name
                .strip_suffix(".png")
                .map(|s| (s, "png"))
                .or_else(|| name.strip_suffix(".txt").map(|s| (s, "txt")))
            else {
                continue;
            };
            let owner = match stem.rsplit_once('.') {
                Some((base, key)) => {
                    assert!(keys.contains(&key), "{name}: unknown adapter key '{key}'");
                    format!("{base}.{ext}")
                }
                None => name.clone(),
            };
            assert!(
                used.contains(&owner),
                "{name} is no case's golden: remove it, or add its case"
            );
        }
    }

    /// A new style adds a golden case (#271): every registered style is
    /// reached by some case's `--style <name>` (`mask_view` by the style
    /// debug view that turns it on).
    #[test]
    fn every_registered_style_has_a_golden_case() {
        let cases = every_case();
        // Built-ins only: user styles (ADR 0112) that other tests in this
        // process registered aren't the engine's to golden (#417)
        for d in flint_render::stylize::builtins().iter() {
            let reached = cases.iter().any(|c| {
                c.args.windows(2).any(|w| {
                    (w[0] == "--style"
                        && (w[1] == d.name || w[1].starts_with(&format!("{}:", d.name))))
                        || (d.name == "mask_view" && w[0] == "--debug-mode" && w[1] == "style")
                })
            });
            assert!(
                reached,
                "style '{}' has no case in any golden list: add one and --bless it",
                d.name
            );
        }
    }

    /// Each style has a props bench of its own (#386): a case on the mixed
    /// bench, which carries ASCII and pencil props both, moves with either
    /// style, so only the mask views and the one deliberately mixed case
    /// may use it. Anything else picks `stylize_props_<style>` or `_plain`.
    /// In every list: they are the rig's since #1811 (its YBot is skinned).
    #[test]
    fn only_the_mixed_cases_use_the_mixed_props_bench() {
        let cases = every_case();
        let mixed = [
            "style-mask",
            "style-mask-msaa4",
            "styles-mixed",
            // ASCII giving way to pencil needs both styles' props
            "ascii-full-yields-to-pencil",
            "ascii-cell-yields-to-pencil",
        ];
        for case in &cases {
            if case.scene == "tests/fixtures/scenes/stylize_props.scene.toml" {
                assert!(
                    mixed.contains(&case.name.as_str()),
                    "case '{}' is on the mixed props bench: use the bench of its own \
                     style (tests/fixtures/scenes/stylize_props_ascii, _pencil or _plain), so another \
                     style's change doesn't move it",
                    case.name
                );
            }
        }
        for name in mixed {
            assert!(
                cases.iter().any(|c| c.name == name),
                "the mixed case '{name}' is gone"
            );
        }
    }

    /// The goldens load frozen fixtures, never the curated examples (#763):
    /// an example is free to change, and a golden on one would turn every
    /// improvement into a re-bless. A case that needs a scene copies it to
    /// tests/fixtures/scenes/ with the assets it loads.
    #[test]
    fn no_golden_case_loads_an_example() {
        for (_, manifest) in every_manifest() {
            // A package's cases load the scenes in its own folder (#1745)
            let own = manifest
                .suite
                .package
                .as_ref()
                .map(|p| format!("packages/{p}/goldens/scenes/"));
            for case in &manifest.cases {
                let fixture = match &own {
                    // Its own scenes, or the frozen ones it shares with other
                    // tests, whose files resolve beside them (#1742: the
                    // grass package's cases)
                    Some(own) => {
                        case.scene.starts_with(own.as_str())
                            || case.scene.starts_with("tests/fixtures/scenes/")
                    }
                    None => {
                        case.scene.starts_with("tests/fixtures/scenes/")
                            || case
                                .scene
                                .starts_with("crates/flint-cli/tests/golden/fixtures/")
                    }
                };
                assert!(
                    fixture,
                    "case '{}' loads {}: goldens load copies under tests/fixtures/scenes/, \
                     or a package's under its packages/<name>/goldens/scenes/",
                    case.name, case.scene
                );
            }
        }
    }

    /// A new look adds a golden case too (#279).
    #[test]
    fn every_shipped_look_has_a_golden_case() {
        let cases = every_case();
        for look in flint_render::look::builtin_names() {
            let reached = cases
                .iter()
                .any(|c| c.args.windows(2).any(|w| w[0] == "--look" && w[1] == look));
            assert!(
                reached,
                "look '{look}' has no case in any golden list: add one and --bless it"
            );
        }
    }
}
