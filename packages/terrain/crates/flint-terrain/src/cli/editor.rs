//! The terrain editor (`flint edit x.terrain.toml`, `flint terrain-edit`):
//! procgen + sculpt + paint. The terrain package's since #1623; the kernel's
//! commands open it through the `TerrainEditors` point.
//!
//! Opens a window with a 3D terrain viewport, procedural height generation,
//! direct brush sculpting, and splat-map painting. Operates on `.terrain.toml`
//! spec files and exports heightmap/splat PNGs.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::line_edit::{self, Gesture, Hover, LineEdit, Which};
use super::scatter_view::{self, ScatterView};
use crate::render::TerrainFeature;
use crate::spec::{
    BlendMode, ErosionKind, ErosionLayer, FalloffBlend, FalloffLayer, FalloffShape, FlattenLayer,
    FlattenMode, HeightLayer, NoiseLayer, NoiseType, ScatterRule, SeedMode, SplatFallback,
    SplatRule, TerrainSpec,
};
use crate::{
    apply_height_brush, apply_splat_brush, ray_heightmap_intersect, BrushParams, HeightBrushMode,
    Heightmap, HeightmapFiles, SplatBrushMode, Terrain, TerrainConfig,
};
use anyhow::Result;
use flint_core::Transform;
use flint_package::cli::random_seed;
use flint_render::{Camera, OrbitCameraController, RendererConfig, SceneRenderer};
use flint_viewer::host::{Editor, Flow, Gpu, InitCx, SpecEdit, StillOptions, Target, Tick};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::Window;

/// The terrain editor for `args.spec` (a default spec is written when it
/// isn't there), for [`flint_viewer::host`] to open in a window or draw as
/// a `--render` still (#712).
pub fn editor(args: SpecEdit) -> Result<TerrainEditApp> {
    let spec_path = PathBuf::from(&args.spec);

    let spec = if flint_core::vfs::exists(&spec_path) {
        TerrainSpec::from_file(&spec_path).map_err(|e| {
            anyhow::anyhow!("failed to load spec from {}: {}", spec_path.display(), e)
        })?
    } else {
        let name = spec_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("terrain")
            .replace(".terrain", "");
        let spec = TerrainSpec::default_spec(&name);
        spec.save(&spec_path).map_err(|e| {
            anyhow::anyhow!("failed to create spec at {}: {}", spec_path.display(), e)
        })?;
        tracing::info!("Created new terrain spec: {}", spec_path.display());
        spec
    };
    // As the file holds it, so a save writes what changed since (#1855):
    // a `--seed` among it
    let saved_spec = spec.clone();
    let mut spec = spec;

    if let Some(seed_val) = args.seed {
        spec.seed.mode = SeedMode::Fixed;
        spec.seed.value = seed_val;
    }

    let current_seed = if spec.seed.mode == SeedMode::Random {
        random_seed()
    } else {
        spec.seed.value
    };

    let spec_issues = spec_issues(&spec_path);
    // The line drawn over the ground from the start (#2267)
    let line = match &args.line {
        Some(words) => {
            let which = Which::parse(words).map_err(|e| anyhow::anyhow!("--line {words}: {e}"))?;
            which
                .check(&spec)
                .map_err(|e| anyhow::anyhow!("--line {words}: {e}"))?;
            Some(which)
        }
        None => None,
    };
    Ok(TerrainEditApp {
        spec,
        saved_spec,
        spec_path,
        spec_issues,
        material_dirty: false,

        // Edit mode
        edit_mode: EditMode::Generate,
        height_brush_mode: HeightBrushMode::Raise,
        splat_brush_mode: SplatBrushMode::Paint,
        brush_params: BrushParams::default(),
        active_paint_layer: 0,

        // Procgen state
        maps: None,
        scatter_view: ScatterView::new(args.show_scatter),
        line: LineEdit::new(line),
        ground_rev: 0,
        baked_at: Instant::now(),
        ground_moved: false,
        heightmap_data: Vec::new(),
        splat_data: Vec::new(),
        current_seed,
        dirty: true,
        last_change: Instant::now() - Duration::from_secs(1),
        debounce_ms: 200,
        gen_time_ms: 0.0,

        // Brush state
        painting: false,
        brush_uv: None,
        needs_geometry_upload: false,
        needs_splat_upload: false,

        // Window / GPU
        args,
        window: None,
        render_context: None,
        scene_renderer: None,
        world: flint_ecs::FlintWorld::new(),
        camera: Camera::new(),

        // Input
        orbit: OrbitCameraController::new(),
        cursor_pos: None,

        // egui
        egui_ctx: egui::Context::default(),
        show_ui: true,
        fps: 0.0,

        // Save state
        watcher_paused_until: None,
        status_message: None,
    })
}

/// A line's point dragged bakes as it goes while the last bake took less
/// than this (ms), at most every twice its time; a slower recipe bakes
/// once the drag stops (#2267).
const LIVE_BAKE_MS: f64 = 250.0;

// ─── Edit modes ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditMode {
    Generate,
    Sculpt,
    Paint,
}

// ─── App state ──────────────────────────────────────────────────────────────

pub struct TerrainEditApp {
    spec: TerrainSpec,
    /// The spec as the file held it at the load, the last save or reload:
    /// a save writes only what differs from it (#1855, `save::patched`).
    saved_spec: TerrainSpec,
    spec_path: PathBuf,
    /// A layer's colour or normal map path changed (#1855): the material
    /// is read again once the typing stops (`debounce_ms`), the chunks
    /// and the bake kept.
    material_dirty: bool,

    // Edit mode
    edit_mode: EditMode,
    height_brush_mode: HeightBrushMode,
    splat_brush_mode: SplatBrushMode,
    brush_params: BrushParams,
    active_paint_layer: u8,

    // Procgen state
    /// The last bake, which the scatter rules test (#2277)
    maps: Option<crate::TerrainMaps>,
    /// Where each scatter rule grows, over the ground (#2277)
    scatter_view: ScatterView,
    /// The line falloff drawn and edited over the ground (#2267)
    line: LineEdit,
    /// Moves whenever the drawn heights do: a bake, a sculpt
    ground_rev: u64,
    /// When the last bake finished: a drag bakes again at most every twice
    /// its time
    baked_at: Instant,
    /// A sculpt moved the ground since the placements were made: they are
    /// made again once the stroke ends
    ground_moved: bool,
    heightmap_data: Vec<f32>,
    splat_data: Vec<u8>,
    current_seed: u64,
    dirty: bool,
    last_change: Instant,
    debounce_ms: u64,
    gen_time_ms: f64,

    // Brush interaction
    painting: bool,
    brush_uv: Option<(f32, f32)>,
    needs_geometry_upload: bool,
    needs_splat_upload: bool,

    // Window / GPU
    args: SpecEdit,
    window: Option<Arc<Window>>,
    /// The host's GPU (#712)
    render_context: Option<Gpu>,
    scene_renderer: Option<SceneRenderer>,
    /// The renderer's world: nothing, the terrain being its feature's
    world: flint_ecs::FlintWorld,
    camera: Camera,

    // Input
    orbit: OrbitCameraController,
    cursor_pos: Option<(f64, f64)>,

    // egui
    egui_ctx: egui::Context,
    show_ui: bool,
    /// The host's frames-a-second readout
    fps: f32,

    // Save state
    watcher_paused_until: Option<Instant>,
    status_message: Option<(String, Instant)>,
    /// What `flint gen` warns of the spec file as it lies on disk (#1168):
    /// a key nothing reads, a value the bake can't use. Shown until a save
    /// or a reload clears them.
    spec_issues: Vec<String>,
}

/// The spec file's issues, as `flint gen` prints them: the terrain_v1
/// schema's, through the one check both run (the procgen package's
/// `SpecChecks::terrain_issues`, #1557). Without the package there is no
/// terrain_v1 schema to hold the file to, so the issues are the terrain
/// format's own: every key nothing reads and every value the bake skips
/// (`TerrainSpec::parse_checked`, #1543). A file that won't parse says so
/// as its one issue.
fn spec_issues(path: &std::path::Path) -> Vec<String> {
    let text = match flint_core::vfs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return vec![format!("couldn't read the spec: {e}")],
    };
    if let Some(checks) = flint_package::cli::points().get::<flint_package::cli::SpecChecks>() {
        return (checks.terrain_issues)(&text);
    }
    match TerrainSpec::parse_checked(&text) {
        Ok((_, issues)) => issues.iter().map(|i| format!("warning: {i}")).collect(),
        Err(e) => vec![format!("error: {e}")],
    }
}

// ─── Initialization ─────────────────────────────────────────────────────────

/// The renderer's terrain feature, which every upload goes into (#1740).
fn terrain_of(renderer: &mut SceneRenderer) -> Option<&mut TerrainFeature> {
    renderer.feature_mut::<TerrainFeature>()
}

impl TerrainEditApp {
    /// The window's or the still's GPU is here (#712): the camera over the
    /// terrain's middle, and the first generation drawn.
    fn initialize(&mut self, cx: InitCx) -> Result<()> {
        let context = cx.gpu.clone();
        self.camera.aspect = context.aspect();
        self.frame_terrain();
        // Its own terrain feature (#1740): the terrain is no longer the
        // renderer's own. The host adds the run's others (#1785)
        self.scene_renderer = Some(context.scene_renderer(RendererConfig {
            show_grid: !self.args.no_grid,
            features: vec![Box::new(TerrainFeature::new())],
            ..Default::default()
        }));
        self.egui_ctx = cx.egui.clone();
        self.window = cx.window;
        self.render_context = Some(context);
        self.regenerate();
        Ok(())
    }

    /// Above the terrain's middle, looking down at it (Space too).
    fn frame_terrain(&mut self) {
        let half_w = self.spec.geometry.width * 0.5;
        let half_d = self.spec.geometry.depth * 0.5;
        self.camera.target = flint_core::Vec3::new(half_w, 0.0, half_d);
        self.camera.distance = self.spec.geometry.width * 0.8;
        self.camera.pitch = 0.7;
        self.camera.yaw = std::f32::consts::FRAC_PI_4;
        self.camera.update_orbit();
    }

    // ─── Terrain generation ──────────────────────────────────────────────

    fn regenerate(&mut self) {
        let start = Instant::now();

        // The same bake `flint gen x.terrain.toml` runs (#719)
        let maps = crate::bake(&self.spec, self.current_seed);
        // Quantized as a scene's terrain from this recipe is (#1855,
        // `png_heights`), so the editor draws the mesh the game draws
        self.heightmap_data = maps.png_heights();
        self.splat_data = maps.splat.clone();
        // Kept for the scatter rules' tests (#2277): a new bake moves them
        self.maps = Some(maps);
        self.scatter_view.stale();
        self.ground_moved = false;
        self.ground_rev += 1;

        self.gen_time_ms = start.elapsed().as_secs_f64() * 1000.0;
        self.baked_at = Instant::now();

        self.upload_full_terrain();
        self.dirty = false;
    }

    /// The terrain the spec draws, as the editor draws it: its size, its
    /// chunks and its material's numbers, no file named.
    fn config(&self) -> TerrainConfig {
        let geo = &self.spec.geometry;
        TerrainConfig {
            heightmap_path: String::new(),
            spec_path: String::new(),
            seed: None,
            width: geo.width,
            depth: geo.depth,
            height_scale: geo.height_scale,
            chunk_resolution: geo.chunk_resolution,
            texture_tile: self.spec.textures.texture_tile,
            splat_map_path: String::new(),
            layer_textures: self.spec.layer_paths(),
            layer_surfaces: Default::default(),
            metallic: self.spec.textures.metallic,
            roughness: self.spec.textures.roughness,
            lod_distance: 0.0,
        }
    }

    fn upload_full_terrain(&mut self) {
        let geo = &self.spec.geometry;
        let hm = Heightmap::from_raw(self.heightmap_data.clone(), geo.resolution, geo.resolution);
        let config = self.config();
        let terrain = Terrain::generate(&hm, &config);
        let spec_dir = self.spec_dir();
        let texture_tile = self.spec.textures.texture_tile;
        let metallic = self.spec.textures.metallic;
        let roughness = self.spec.textures.roughness;
        let splat_data = self.splat_data.clone();
        let layer_paths = self.spec.layer_paths();
        let resolution = geo.resolution;

        let feature = self.scene_renderer.as_mut().and_then(terrain_of);
        if let (Some(context), Some(feature)) = (&self.render_context, feature) {
            feature.load_from_data(
                &context.device,
                &context.queue,
                &terrain.chunks,
                &Transform::default(),
                texture_tile,
                metallic,
                roughness,
                &splat_data,
                resolution,
                &layer_paths,
                &self.spec.layer_surfaces(),
                &spec_dir,
            );
        }
        // The material is the spec's again
        self.material_dirty = false;
    }

    /// The folder the spec's paths are from.
    fn spec_dir(&self) -> PathBuf {
        self.spec_path
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .to_path_buf()
    }

    /// The layers' colours and normal maps read again and the material
    /// made anew (#1855): a layer's file edited. The chunks, the splat map
    /// and the bake are kept.
    fn upload_material(&mut self) {
        self.material_dirty = false;
        let spec_dir = self.spec_dir();
        let t = &self.spec.textures;
        let feature = self.scene_renderer.as_mut().and_then(terrain_of);
        if let (Some(context), Some(feature)) = (&self.render_context, feature) {
            feature.reload_material(
                &context.device,
                &context.queue,
                t.texture_tile,
                t.metallic,
                t.roughness,
                &self.spec.layer_paths(),
                &self.spec.layer_surfaces(),
                &spec_dir,
            );
        }
    }

    /// The terrain's and the layers' numbers written into the material in
    /// place (#1855): a roughness, a triplanar box, the PBR sliders. Drawn
    /// the next frame; nothing read from disk.
    fn upload_surfaces(&mut self) {
        let t = &self.spec.textures;
        let feature = self.scene_renderer.as_mut().and_then(terrain_of);
        if let (Some(context), Some(feature)) = (&self.render_context, feature) {
            feature.set_surfaces(
                &context.queue,
                t.texture_tile,
                t.metallic,
                t.roughness,
                &self.spec.layer_surfaces(),
            );
        }
    }

    fn upload_geometry_only(&mut self) {
        let geo = &self.spec.geometry;
        let hm = Heightmap::from_raw(self.heightmap_data.clone(), geo.resolution, geo.resolution);
        let config = self.config();
        let terrain = Terrain::generate(&hm, &config);

        let feature = self.scene_renderer.as_mut().and_then(terrain_of);
        if let (Some(context), Some(feature)) = (&self.render_context, feature) {
            feature.reload_geometry(&context.device, &terrain.chunks, &Transform::default());
        }
    }

    fn upload_splat_only(&mut self) {
        if let (Some(context), Some(renderer)) = (&self.render_context, &mut self.scene_renderer) {
            if let Some(feature) = renderer.feature::<TerrainFeature>() {
                let _ = feature.update_splat(&context.queue, &self.splat_data);
            }
        }
    }

    // ─── Brush interaction ───────────────────────────────────────────────

    fn update_brush_hit(&mut self) {
        let Some((cx, cy)) = self.cursor_pos else {
            self.brush_uv = None;
            return;
        };

        let context = match &self.render_context {
            Some(c) => c,
            None => return,
        };

        let w = context.width as f32;
        let h = context.height as f32;
        let ndc_x = (cx as f32 / w) * 2.0 - 1.0;
        let ndc_y = 1.0 - (cy as f32 / h) * 2.0;

        // Unproject through camera
        let (origin, dir) = self.camera.unproject_ray(ndc_x, ndc_y);

        let geo = &self.spec.geometry;
        self.brush_uv = ray_heightmap_intersect(
            origin,
            dir,
            &self.heightmap_data,
            geo.resolution,
            geo.width,
            geo.depth,
            geo.height_scale,
        );
    }

    fn apply_brush(&mut self, dt: f32) {
        let Some((u, v)) = self.brush_uv else {
            return;
        };

        let geo = &self.spec.geometry;
        match self.edit_mode {
            EditMode::Sculpt => {
                apply_height_brush(
                    &mut self.heightmap_data,
                    geo.resolution,
                    u,
                    v,
                    self.height_brush_mode,
                    &self.brush_params,
                    dt,
                    self.current_seed,
                );
                self.needs_geometry_upload = true;
                // The dots stand on the new ground at once, the trees are
                // placed on it once the stroke ends
                self.ground_moved = true;
                self.ground_rev += 1;
                self.scatter_view.ground_moved();
            }
            EditMode::Paint => {
                apply_splat_brush(
                    &mut self.splat_data,
                    geo.resolution,
                    u,
                    v,
                    self.active_paint_layer,
                    self.splat_brush_mode,
                    &self.brush_params,
                    dt,
                );
                self.needs_splat_upload = true;
            }
            EditMode::Generate => {}
        }
    }

    // ─── File watching ───────────────────────────────────────────────────

    /// The spec changed on disk (the host's watch), unless by our own save.
    fn check_file_reload(&mut self) {
        if let Some(until) = self.watcher_paused_until {
            if Instant::now() < until {
                return;
            }
            self.watcher_paused_until = None;
        }

        {
            match TerrainSpec::from_file(&self.spec_path) {
                Ok(new_spec) => {
                    self.saved_spec = new_spec.clone();
                    self.spec = new_spec;
                    // An undo step of the old file could put it back
                    self.line.forget();
                    self.spec_issues = spec_issues(&self.spec_path);
                    self.mark_dirty();
                }
                Err(e) => tracing::warn!("Failed to reload spec: {}", e),
            }
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.last_change = Instant::now();
    }

    fn should_regenerate(&self) -> bool {
        let quiet = self.last_change.elapsed() > Duration::from_millis(self.debounce_ms);
        // A line's point dragged: the bake follows it, if it is quick
        let live = self.line.dragging().is_some()
            && self.gen_time_ms < LIVE_BAKE_MS
            && self.baked_at.elapsed().as_secs_f64() * 1000.0 >= (2.0 * self.gen_time_ms).max(30.0);
        self.dirty && (quiet || live)
    }

    // ─── Save / Export ───────────────────────────────────────────────────

    /// The spec written to `path` (#1855): the file at the spec's own path
    /// as it lies on disk with only what changed since the load (or the
    /// last save) patched into it, its comments, order and the keys it left
    /// out kept; a file that isn't there or doesn't parse is written whole.
    fn write_spec(&mut self, path: &std::path::Path) -> Result<(), String> {
        self.spec.seed.mode = SeedMode::Fixed;
        self.spec.seed.value = self.current_seed;
        let text = flint_core::vfs::read_to_string(&self.spec_path).unwrap_or_default();
        let out = super::save::patched(&text, &self.saved_spec, &self.spec)?;
        std::fs::write(path, out)
            .map_err(|e| format!("Failed to write '{}': {e}", path.display()))?;
        self.saved_spec = self.spec.clone();
        Ok(())
    }

    fn save_spec(&mut self) {
        match self.write_spec(&self.spec_path.clone()) {
            Ok(()) => {
                self.watcher_paused_until = Some(Instant::now() + Duration::from_millis(1000));
                // A save writes only what the editor changed, so a key
                // nothing reads is still there, and still named
                self.spec_issues = spec_issues(&self.spec_path);
                self.set_status(&format!("Saved {}", self.spec_path.display()));
            }
            Err(e) => self.set_status(&format!("Save failed: {e}")),
        }
    }

    fn save_spec_as(&mut self) {
        let dialog = flint_viewer::file_dialog::FileDialog::new()
            .set_title("Save Terrain Spec As")
            .add_filter("Terrain Spec", &["toml"])
            .set_file_name(
                self.spec_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("terrain.terrain.toml"),
            );
        let dialog = if let Some(parent) = self.spec_path.parent() {
            dialog.set_directory(parent)
        } else {
            dialog
        };

        if let Some(path) = dialog.save_file() {
            match self.write_spec(&path) {
                Ok(()) => {
                    self.spec_path = path.clone();
                    self.spec_issues = spec_issues(&self.spec_path);
                    self.watcher_paused_until = Some(Instant::now() + Duration::from_millis(1000));
                    self.set_status(&format!("Saved to {}", path.display()));
                }
                Err(e) => self.set_status(&format!("Save failed: {e}")),
            }
        }
    }

    fn export_maps(&mut self) {
        let dialog = flint_viewer::file_dialog::FileDialog::new()
            .set_title("Export Heightmap PNG")
            .add_filter("PNG Image", &["png"])
            .set_file_name("heightmap.png");
        let dialog = if let Some(parent) = self.spec_path.parent() {
            dialog.set_directory(parent)
        } else {
            dialog
        };

        if let Some(hm_path) = dialog.save_file() {
            let geo = &self.spec.geometry;
            let hm =
                Heightmap::from_raw(self.heightmap_data.clone(), geo.resolution, geo.resolution);

            match hm.save_png(&hm_path) {
                Ok(()) => {
                    // Also save splat map next to heightmap
                    let splat_path = hm_path.with_file_name(
                        hm_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("heightmap")
                            .to_owned()
                            + "_splat.png",
                    );
                    // The encoding `flint gen` writes, so the files match (#719)
                    let res = geo.resolution;
                    let written =
                        crate::encode_splat_png(&self.splat_data, res, res).and_then(|png| {
                            std::fs::write(&splat_path, png).map_err(|e| e.to_string())
                        });
                    match written {
                        Ok(()) => {
                            self.set_status(&format!(
                                "Exported {} + {}",
                                hm_path.display(),
                                splat_path.display()
                            ));
                        }
                        Err(e) => {
                            self.set_status(&format!("Heightmap OK, splat failed: {e}"));
                        }
                    }
                }
                Err(e) => self.set_status(&format!("Export failed: {e}")),
            }
        }
    }

    fn set_status(&mut self, msg: &str) {
        tracing::info!("{}", msg);
        self.status_message = Some((msg.to_string(), Instant::now()));
    }

    // ─── Where the scatter rules grow (#2277) ─────────────────────────────

    /// The placements as a scene plants them, made again if an edit, a bake
    /// or a sculpt moved them; `None` while the overlay is hidden.
    fn scatter_placed(&mut self) -> Option<&scatter_view::Placed> {
        let config = self.config();
        self.scatter_view.placed(
            &self.spec,
            self.maps.as_ref(),
            &self.heightmap_data,
            &config,
            self.current_seed,
        )
    }

    /// The dots on a screen of `size` points: each tree the camera sees
    /// over the drawn ground; `None` while the overlay is hidden.
    fn scatter_dots(&mut self, size: egui::Vec2) -> Option<Vec<scatter_view::Dot>> {
        self.scatter_placed()?;
        let geo = &self.spec.geometry;
        let ground = scatter_view::Ground {
            heights: &self.heightmap_data,
            resolution: geo.resolution,
            width: geo.width,
            depth: geo.depth,
            height_scale: geo.height_scale,
        };
        Some(
            self.scatter_view
                .dots(&self.spec, &ground, &self.camera, size)
                .to_vec(),
        )
    }

    /// A dot a tree over the view, each in its rule's colour, behind the
    /// panels; and the rules' legend.
    fn paint_scatter(&mut self, ctx: &egui::Context) {
        let rect = ctx.content_rect();
        let Some(dots) = self.scatter_dots(rect.size()) else {
            return;
        };
        let Some(placed) = self.scatter_view.last() else {
            return;
        };
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Background,
            egui::Id::new("scatter_overlay"),
        ));
        scatter_view::paint(&painter, rect, &dots, &self.spec, placed);
    }

    // ─── A line's points over the ground (#2267) ─────────────────────────

    /// The chosen line's shapes on a screen of `size` points, kept until
    /// the camera, the screen, the ground or the line moves; `None` with no
    /// line chosen.
    fn line_drawn(&mut self, size: egui::Vec2) -> Option<line_edit::Drawn> {
        let (_, f) = self.line.line(&self.spec)?;
        let f = f.clone();
        let geo = &self.spec.geometry;
        let ground = scatter_view::Ground {
            heights: &self.heightmap_data,
            resolution: geo.resolution,
            width: geo.width,
            depth: geo.depth,
            height_scale: geo.height_scale,
        };
        Some(
            self.line
                .drawn(&f, &ground, self.ground_rev, &self.camera, size)
                .clone(),
        )
    }

    /// The map point under `at` (points) on a screen of `size` points: the
    /// camera's ray marched against the drawn heights, as the brush is.
    fn ground_uv(&self, at: egui::Pos2, size: egui::Vec2) -> Option<[f64; 2]> {
        if size.x <= 0.0 || size.y <= 0.0 {
            return None;
        }
        let ndc = (at.x / size.x * 2.0 - 1.0, 1.0 - at.y / size.y * 2.0);
        let (origin, dir) = self.camera.unproject_ray(ndc.0, ndc.1);
        let geo = &self.spec.geometry;
        ray_heightmap_intersect(
            origin,
            dir,
            &self.heightmap_data,
            geo.resolution,
            geo.width,
            geo.depth,
            geo.height_scale,
        )
        .map(|(u, v)| [u as f64, v as f64])
    }

    /// The chosen line edited by `edit`, through [`Self::take_edit`] (so the
    /// bake follows), its undo step kept first when `gesture` begins one.
    fn edit_line<R>(
        &mut self,
        gesture: Option<Gesture>,
        edit: impl FnOnce(&mut FalloffLayer) -> R,
    ) -> Option<R> {
        let (which, now) = self.line.line(&self.spec)?;
        let now = now.clone();
        let mut spec = self.spec.clone();
        let f = which.of_mut(&mut spec)?;
        let out = edit(f);
        if let Some(g) = gesture {
            self.line.step(g, which, &now);
        }
        self.take_edit(spec);
        Some(out)
    }

    /// The window's screen in points and the pointer on it.
    fn pointer(&self) -> Option<(egui::Pos2, egui::Vec2)> {
        let (x, y) = self.cursor_pos?;
        let gpu = self.render_context.as_ref()?;
        let ppp = self.egui_ctx.pixels_per_point();
        Some((
            egui::pos2(x as f32 / ppp, y as f32 / ppp),
            egui::vec2(gpu.width as f32 / ppp, gpu.height as f32 / ppp),
        ))
    }

    /// The left button pressed at `at`: a point grabbed (Ctrl: taken away),
    /// a point added on the segment under it, or with Shift (or on a line
    /// with none) at the nearer end. False when it is the orbit's.
    fn line_press(&mut self, at: egui::Pos2, size: egui::Vec2, mods: egui::Modifiers) -> bool {
        let Some((_, f)) = self.line.line(&self.spec) else {
            return false;
        };
        let empty = f.points.is_empty();
        let Some(drawn) = self.line_drawn(size) else {
            return false;
        };
        match line_edit::pick(&drawn, at) {
            Hover::Point(i) if mods.command => {
                self.edit_line(Some(Gesture::Remove), |f| line_edit::remove_point(f, i));
                self.line.selected = None;
                self.line.hover = Hover::Nothing;
                true
            }
            Hover::Point(i) => {
                if let Some((which, f)) = self.line.line(&self.spec) {
                    let f = f.clone();
                    self.line.step(Gesture::Drag, which, &f);
                }
                self.line.grab(i);
                true
            }
            Hover::Segment { seg, t } => {
                let added =
                    self.edit_line(Some(Gesture::Add), |f| line_edit::insert_point(f, seg, t));
                if let Some(i) = added {
                    self.line.grab(i);
                }
                true
            }
            Hover::Nothing if mods.shift || empty => {
                let Some(uv) = self.ground_uv(at, size) else {
                    return false;
                };
                let added = self.edit_line(Some(Gesture::Add), |f| line_edit::extend(f, uv));
                if let Some(i) = added {
                    self.line.grab(i);
                }
                true
            }
            Hover::Nothing => false,
        }
    }

    /// The pointer moved to `at`: the point dragged follows the ground
    /// under it, else what it is over is lit.
    fn line_moved(&mut self, at: egui::Pos2, size: egui::Vec2) {
        if let Some(i) = self.line.dragging() {
            if let Some(uv) = self.ground_uv(at, size) {
                self.edit_line(None, |f| line_edit::move_point(f, i, uv));
                self.line.moved();
            }
            return;
        }
        self.line.hover = match self.line_drawn(size) {
            Some(drawn) => line_edit::pick(&drawn, at),
            None => Hover::Nothing,
        };
    }

    /// `notches` of the wheel at `at`: the radius of the point under it
    /// (Shift: its weight). False when no point is under it (the orbit's).
    fn line_wheel(&mut self, at: egui::Pos2, size: egui::Vec2, notches: f32, shift: bool) -> bool {
        let Some(drawn) = self.line_drawn(size) else {
            return false;
        };
        let Hover::Point(i) = line_edit::pick(&drawn, at) else {
            return false;
        };
        self.line.selected = Some(i);
        self.edit_line(
            Some(Gesture::Wheel {
                point: i,
                weight: shift,
            }),
            |f| {
                if shift {
                    let w = line_edit::wheel_weight(f, i, notches);
                    line_edit::set_weight(f, i, w);
                } else {
                    let r = line_edit::wheel_radius(f, i, notches);
                    line_edit::set_radius(f, i, r);
                }
            },
        );
        true
    }

    /// Ctrl+Z (or with Shift, Ctrl+Y: again) of the line's edits.
    fn line_undo(&mut self, again: bool) -> bool {
        let spec = if again {
            self.line.redo(&self.spec)
        } else {
            self.line.undo(&self.spec)
        };
        match spec {
            Some(spec) => {
                self.take_edit(spec);
                self.set_status(if again { "Redone" } else { "Undone" });
                true
            }
            None => false,
        }
    }

    /// What a window event does to the chosen line, in generate mode:
    /// `None` when it is the rest of the editor's.
    fn line_event(&mut self, event: &WindowEvent) -> Option<Flow> {
        let mods = self.egui_ctx.input(|i| i.modifiers);
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::KeyZ) if mods.command => {
                        self.line_undo(mods.shift).then_some(Flow::Handled)
                    }
                    PhysicalKey::Code(KeyCode::KeyY) if mods.command => {
                        self.line_undo(true).then_some(Flow::Handled)
                    }
                    PhysicalKey::Code(KeyCode::Delete | KeyCode::Backspace) => {
                        let i = self.line.selected?;
                        self.edit_line(Some(Gesture::Remove), |f| line_edit::remove_point(f, i))?;
                        self.line.selected = None;
                        Some(Flow::Handled)
                    }
                    // The line put away first, the editor closed after
                    PhysicalKey::Code(KeyCode::Escape) if self.line.which.is_some() => {
                        self.line.choose(None);
                        Some(Flow::Handled)
                    }
                    _ => None,
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = Some((position.x, position.y));
                if self.line.which.is_some() {
                    let (at, size) = self.pointer()?;
                    self.line_moved(at, size);
                }
                // The orbit's drag too
                Some(Flow::Pass)
            }
            &WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                self.line.which?;
                if state == ElementState::Released {
                    if self.line.release() {
                        // Baked once more as it lies, after the debounce
                        self.mark_dirty();
                    }
                    return Some(Flow::Pass);
                }
                let (at, size) = self.pointer()?;
                self.line_press(at, size, mods).then_some(Flow::Handled)
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.line.which?;
                let notches = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => *y,
                    winit::event::MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                let (at, size) = self.pointer()?;
                self.line_wheel(at, size, notches, mods.shift)
                    .then_some(Flow::Handled)
            }
            _ => None,
        }
    }

    /// The chosen line over the view, behind the panels: its band, rings
    /// and points, and a caption naming it.
    fn paint_line(&mut self, ctx: &egui::Context) {
        if self.edit_mode != EditMode::Generate {
            return;
        }
        let rect = ctx.content_rect();
        let Some(drawn) = self.line_drawn(rect.size()) else {
            return;
        };
        let Some((which, f)) = self.line.line(&self.spec) else {
            return;
        };
        let metres = self.spec.geometry.width;
        // Each point's own radius is its tag's; the layer's only when it is
        // every point's
        let whole = if f.radii.is_empty() {
            format!("whole to {:.1} m, ", f.radius as f32 * metres)
        } else {
            String::new()
        };
        let mut caption = format!(
            "{}  \u{00b7}  {} points  \u{00b7}  {whole}fading over {:.1} m",
            which.label(&self.spec),
            f.points.len(),
            f.width as f32 * metres,
        );
        if self.window.is_some() {
            caption.push_str(
                "\ndrag a point  \u{00b7}  click the line to add one  \u{00b7}  Shift+click: at its end  \
                 \u{00b7}  Ctrl+click or Del: take it away  \u{00b7}  wheel: radius, Shift: weight  \
                 \u{00b7}  Ctrl+Z  \u{00b7}  Esc: done",
            );
        }
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Background,
            egui::Id::new("line_overlay"),
        ));
        line_edit::paint(
            &painter,
            rect,
            f,
            &drawn,
            self.line.selected,
            self.line.hover,
            &caption,
            metres,
        );
    }

    // ─── egui UI ─────────────────────────────────────────────────────────

    fn render_egui(&mut self, ui: &mut egui::Ui) {
        // Snapshot state for closure
        let mut spec = self.spec.clone();
        let mut current_seed = self.current_seed;
        let edit_mode = self.edit_mode;
        let mut height_brush_mode = self.height_brush_mode;
        let mut splat_brush_mode = self.splat_brush_mode;
        let mut brush_params = self.brush_params;
        let mut active_paint_layer = self.active_paint_layer;
        let gen_time_ms = self.gen_time_ms;
        let fps = self.fps;
        let brush_uv = self.brush_uv;
        let status_msg = self.status_message.clone();
        let spec_issues = self.spec_issues.clone();
        let spec_file = self
            .spec_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let heightmap_res = spec.geometry.resolution;

        let mut dirty = false;
        let mut new_mode = edit_mode;
        let mut want_save = false;
        let mut want_save_as = false;
        let mut want_export = false;
        let mut want_randomize = false;
        let mut browse = None;
        let terrain_roughness = spec.textures.roughness;
        // Where the scatter rules grow (#2277): shown, and each rule's
        // count as last placed
        let mut show_scatter = self.scatter_view.shown;
        let scatter_counts = self
            .scatter_view
            .last()
            .map(|p| (p.counts.clone(), p.took_ms));
        // The line drawn over the ground, and its points' rows (#2267)
        let mut line_panel = LinePanel {
            chosen: self.line.which,
            selected: self.line.selected,
            metres: f64::from(spec.geometry.width).max(1e-6),
            choose: None,
            select: None,
            edited: None,
        };

        {
            let ctx = &ui.ctx().clone();
            // ─── Left panel ──────────────────────────────────────────
            egui::Panel::left("left_panel")
                .default_size(320.0)
                .resizable(true)
                .show(ui, |ui| {
                    ui.heading(&spec.meta.name);
                    ui.separator();

                    // Mode tabs
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(new_mode == EditMode::Generate, "Generate")
                            .clicked()
                        {
                            new_mode = EditMode::Generate;
                        }
                        if ui
                            .selectable_label(new_mode == EditMode::Sculpt, "Sculpt")
                            .clicked()
                        {
                            new_mode = EditMode::Sculpt;
                        }
                        if ui
                            .selectable_label(new_mode == EditMode::Paint, "Paint")
                            .clicked()
                        {
                            new_mode = EditMode::Paint;
                        }
                    });
                    ui.separator();

                    // Seed control
                    ui.horizontal(|ui| {
                        ui.label("Seed:");
                        let mut seed_i64 = current_seed as i64;
                        if ui
                            .add(egui::DragValue::new(&mut seed_i64).speed(1))
                            .changed()
                        {
                            current_seed = seed_i64.max(0) as u64;
                            dirty = true;
                        }
                        if ui.button("Random").clicked() {
                            want_randomize = true;
                        }
                    });
                    ui.separator();

                    // Bottom buttons
                    egui::Panel::bottom("left_bottom").show(ui, |ui| {
                        ui.label(format!("Gen: {:.1} ms | FPS: {:.0}", gen_time_ms, fps));
                        ui.label(format!("Heightmap: {}x{}", heightmap_res, heightmap_res));

                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Save").clicked() {
                                want_save = true;
                            }
                            if ui.button("Save As").clicked() {
                                want_save_as = true;
                            }
                            if ui.button("Export").clicked() {
                                want_export = true;
                            }
                        });

                        // The spec's issues stay up: they don't fade
                        // like a status, since the file still has them
                        if !spec_issues.is_empty() {
                            ui.separator();
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} in {}:",
                                    match spec_issues.len() {
                                        1 => "1 spec issue".to_string(),
                                        n => format!("{n} spec issues"),
                                    },
                                    spec_file
                                ))
                                .small()
                                .strong()
                                .color(egui::Color32::from_rgb(232, 190, 110)),
                            );
                            for issue in &spec_issues {
                                ui.label(
                                    egui::RichText::new(issue)
                                        .small()
                                        .color(egui::Color32::from_rgb(222, 196, 150)),
                                );
                            }
                        }
                        if let Some((msg, when)) = &status_msg {
                            let age = when.elapsed().as_secs_f32();
                            if age < 4.0 {
                                let alpha = if age > 3.0 { 1.0 - (age - 3.0) } else { 1.0 };
                                ui.label(egui::RichText::new(msg).small().color(
                                    egui::Color32::from_rgba_unmultiplied(
                                        180,
                                        220,
                                        180,
                                        (alpha * 255.0) as u8,
                                    ),
                                ));
                            }
                        }
                    });

                    // Mode-specific content
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            match new_mode {
                                EditMode::Generate => {
                                    // Geometry params
                                    egui::CollapsingHeader::new("Geometry")
                                        .default_open(true)
                                        .show(ui, |ui| {
                                            dirty |= drag_f32(
                                                ui,
                                                "Width",
                                                &mut spec.geometry.width,
                                                1.0,
                                                1.0..=2048.0,
                                            );
                                            dirty |= drag_f32(
                                                ui,
                                                "Depth",
                                                &mut spec.geometry.depth,
                                                1.0,
                                                1.0..=2048.0,
                                            );
                                            dirty |= drag_f32(
                                                ui,
                                                "Height Scale",
                                                &mut spec.geometry.height_scale,
                                                0.5,
                                                0.0..=500.0,
                                            );
                                            let mut res = spec.geometry.resolution as i64;
                                            if drag_i64(ui, "Resolution", &mut res, 1, 4..=2048) {
                                                spec.geometry.resolution = res as u32;
                                                dirty = true;
                                            }
                                            let mut chunk_res =
                                                spec.geometry.chunk_resolution as i64;
                                            if drag_i64(ui, "Chunk Res", &mut chunk_res, 1, 2..=256)
                                            {
                                                spec.geometry.chunk_resolution = chunk_res as u32;
                                                dirty = true;
                                            }
                                        });

                                    // Height layers
                                    egui::CollapsingHeader::new(format!(
                                        "Height Layers ({})",
                                        spec.height_layers.len()
                                    ))
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        let mut remove_idx = None;
                                        for (i, layer) in spec.height_layers.iter_mut().enumerate()
                                        {
                                            let label = match layer {
                                                HeightLayer::Noise(n) => {
                                                    format!("[{}] Noise ({:?})", i, n.noise_type)
                                                }
                                                HeightLayer::Flatten(f) => {
                                                    format!("[{}] Flatten ({:?})", i, f.mode)
                                                }
                                                HeightLayer::Erosion(e) => {
                                                    format!("[{}] Erosion ({:?})", i, e.kind)
                                                }
                                                HeightLayer::Falloff(f) => {
                                                    format!("[{}] Falloff ({:?})", i, f.shape)
                                                }
                                            };
                                            egui::CollapsingHeader::new(&label)
                                                .id_salt(format!("hlayer_{i}"))
                                                .default_open(i == 0)
                                                .show(ui, |ui| {
                                                    dirty |= render_height_layer_ui(
                                                        ui,
                                                        layer,
                                                        i,
                                                        &mut line_panel,
                                                    );
                                                    if ui.small_button("Remove").clicked() {
                                                        remove_idx = Some(i);
                                                    }
                                                });
                                        }
                                        if let Some(idx) = remove_idx {
                                            spec.height_layers.remove(idx);
                                            dirty = true;
                                        }

                                        ui.horizontal(|ui| {
                                            if ui.button("+ Noise").clicked() {
                                                spec.height_layers.push(HeightLayer::Noise(
                                                    NoiseLayer {
                                                        noise_type: NoiseType::Perlin,
                                                        octaves: 4,
                                                        frequency: 2.0,
                                                        lacunarity: 2.0,
                                                        persistence: 0.5,
                                                        amplitude: 1.0,
                                                        blend: BlendMode::Add,
                                                        range: None,
                                                    },
                                                ));
                                                dirty = true;
                                            }
                                            if ui.button("+ Flatten").clicked() {
                                                spec.height_layers.push(HeightLayer::Flatten(
                                                    FlattenLayer {
                                                        height: 0.1,
                                                        falloff: 0.05,
                                                        mode: FlattenMode::Below,
                                                    },
                                                ));
                                                dirty = true;
                                            }
                                            if ui.button("+ Erosion").clicked() {
                                                spec.height_layers.push(HeightLayer::Erosion(
                                                    ErosionLayer {
                                                        kind: ErosionKind::Thermal,
                                                        ..ErosionLayer::default()
                                                    },
                                                ));
                                                dirty = true;
                                            }
                                            if ui.button("+ Falloff").clicked() {
                                                // Before any erosion, so the
                                                // shore it leaves is worn too
                                                let at = spec
                                                    .height_layers
                                                    .iter()
                                                    .position(|l| {
                                                        matches!(l, HeightLayer::Erosion(_))
                                                    })
                                                    .unwrap_or(spec.height_layers.len());
                                                spec.height_layers.insert(
                                                    at,
                                                    HeightLayer::Falloff(FalloffLayer::default()),
                                                );
                                                dirty = true;
                                            }
                                        });
                                    });

                                    // Splat rules
                                    egui::CollapsingHeader::new(format!(
                                        "Splat Rules ({})",
                                        spec.splat_rules.len()
                                    ))
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        let mut remove_idx = None;
                                        for (i, rule) in spec.splat_rules.iter_mut().enumerate() {
                                            egui::CollapsingHeader::new(format!(
                                                "[{}] Layer {}",
                                                i, rule.layer
                                            ))
                                            .id_salt(format!("srule_{i}"))
                                            .default_open(true)
                                            .show(
                                                ui,
                                                |ui| {
                                                    dirty |= render_splat_rule_ui(ui, rule, i);
                                                    if ui.small_button("Remove").clicked() {
                                                        remove_idx = Some(i);
                                                    }
                                                },
                                            );
                                        }
                                        if let Some(idx) = remove_idx {
                                            spec.splat_rules.remove(idx);
                                            dirty = true;
                                        }
                                        dirty |=
                                            render_splat_fallback_ui(ui, &mut spec.splat.fallback);
                                        if ui.button("+ Splat Rule").clicked() {
                                            spec.splat_rules.push(SplatRule {
                                                layer: 0,
                                                height_min: 0.0,
                                                height_max: 1.0,
                                                slope_min: None,
                                                slope_max: None,
                                                noise_amount: 0.0,
                                                noise_scale: 4.0,
                                            });
                                            dirty = true;
                                        }
                                    });

                                    // Where each scatter rule grows (#1989):
                                    // its falloffs; the rest is the recipe's.
                                    // Shown over the ground (#2277)
                                    if !spec.scatter.is_empty() {
                                        egui::CollapsingHeader::new(format!(
                                            "Scatter ({})",
                                            spec.scatter.len()
                                        ))
                                        .default_open(show_scatter)
                                        .show(ui, |ui| {
                                            ui.checkbox(
                                                &mut show_scatter,
                                                "Show where each rule grows (G)",
                                            )
                                            .on_hover_text(
                                                "A dot a tree, as a scene plants them, \
                                                 placed again on each edit",
                                            );
                                            if let (true, Some((_, ms))) =
                                                (show_scatter, &scatter_counts)
                                            {
                                                ui.weak(format!("placed in {ms:.0} ms"));
                                            }
                                            for (i, rule) in spec.scatter.iter_mut().enumerate() {
                                                let count = scatter_counts
                                                    .as_ref()
                                                    .filter(|_| show_scatter)
                                                    .and_then(|(c, _)| c.get(i))
                                                    .map_or(String::new(), |n| {
                                                        format!(": {n} placed")
                                                    });
                                                egui::CollapsingHeader::new(format!(
                                                    "[{i}] {} ({} falloffs){count}",
                                                    rule.name,
                                                    rule.falloff.len()
                                                ))
                                                .id_salt(format!("scatter_{i}"))
                                                .show(ui, |ui| {
                                                    if show_scatter {
                                                        rule_swatch(ui, i);
                                                    }
                                                    dirty |= render_scatter_falloffs_ui(
                                                        ui,
                                                        rule,
                                                        i,
                                                        &mut line_panel,
                                                    );
                                                });
                                            }
                                        });
                                    }
                                }

                                EditMode::Sculpt => {
                                    ui.label("Height Brush");
                                    ui.separator();

                                    let modes = [
                                        (HeightBrushMode::Raise, "Raise"),
                                        (HeightBrushMode::Lower, "Lower"),
                                        (HeightBrushMode::Smooth, "Smooth"),
                                        (HeightBrushMode::Flatten, "Flatten"),
                                        (HeightBrushMode::Noise, "Noise"),
                                    ];
                                    ui.horizontal(|ui| {
                                        for (mode, label) in &modes {
                                            if ui
                                                .selectable_label(
                                                    height_brush_mode == *mode,
                                                    *label,
                                                )
                                                .clicked()
                                            {
                                                height_brush_mode = *mode;
                                            }
                                        }
                                    });

                                    ui.separator();
                                    render_brush_params_ui(ui, &mut brush_params);

                                    if let Some((u, v)) = brush_uv {
                                        ui.separator();
                                        ui.label(format!("UV: ({:.3}, {:.3})", u, v));
                                    }
                                }

                                EditMode::Paint => {
                                    ui.label("Splat Paint");
                                    ui.separator();

                                    ui.horizontal(|ui| {
                                        if ui
                                            .selectable_label(
                                                splat_brush_mode == SplatBrushMode::Paint,
                                                "Paint",
                                            )
                                            .clicked()
                                        {
                                            splat_brush_mode = SplatBrushMode::Paint;
                                        }
                                        if ui
                                            .selectable_label(
                                                splat_brush_mode == SplatBrushMode::Erase,
                                                "Erase",
                                            )
                                            .clicked()
                                        {
                                            splat_brush_mode = SplatBrushMode::Erase;
                                        }
                                    });

                                    ui.separator();
                                    ui.label("Active Layer:");
                                    ui.horizontal(|ui| {
                                        for i in 0..4u8 {
                                            let label = format!("{}", i);
                                            if ui
                                                .selectable_label(active_paint_layer == i, &label)
                                                .clicked()
                                            {
                                                active_paint_layer = i;
                                            }
                                        }
                                    });

                                    ui.separator();
                                    render_brush_params_ui(ui, &mut brush_params);

                                    if let Some((u, v)) = brush_uv {
                                        ui.separator();
                                        ui.label(format!("UV: ({:.3}, {:.3})", u, v));
                                    }
                                }
                            }
                        });
                });

            // ─── Right panel ──────────────────────────────────────────
            egui::Panel::right("right_panel")
                .default_size(280.0)
                .resizable(true)
                .show(ui, |ui| {
                    // Texture layers
                    egui::CollapsingHeader::new("Texture Layers")
                        .default_open(true)
                        .show(ui, |ui| {
                            for (i, channel) in ["R", "G", "B", "A"].into_iter().enumerate() {
                                let row = render_texture_layer_ui(
                                    ui,
                                    &format!("Layer {i} ({channel})"),
                                    layer_mut(&mut spec, i),
                                    i,
                                    terrain_roughness,
                                );
                                dirty |= row.dirty;
                                if let Some(file) = row.browse {
                                    browse = Some((i, file));
                                }
                                if i < 3 {
                                    ui.separator();
                                }
                            }
                        });

                    // PBR params
                    egui::CollapsingHeader::new("PBR")
                        .default_open(true)
                        .show(ui, |ui| {
                            dirty |= drag_f32(
                                ui,
                                "Texture Tile",
                                &mut spec.textures.texture_tile,
                                0.5,
                                0.1..=128.0,
                            );
                            dirty |= drag_f32(
                                ui,
                                "Metallic",
                                &mut spec.textures.metallic,
                                0.01,
                                0.0..=1.0,
                            );
                            dirty |= drag_f32(
                                ui,
                                "Roughness",
                                &mut spec.textures.roughness,
                                0.01,
                                0.0..=1.0,
                            );
                        });
                });

            // FPS overlay
            egui::Area::new(egui::Id::new("stats_overlay"))
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-290.0, 10.0))
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(format!("FPS: {:.0}", fps));
                        let mode_label = match new_mode {
                            EditMode::Generate => "Generate",
                            EditMode::Sculpt => "Sculpt",
                            EditMode::Paint => "Paint",
                        };
                        ui.label(format!("Mode: {}", mode_label));
                    });
                });
        }

        // Tessellate and render egui

        // Apply deferred mutations
        if let Some(which) = line_panel.edited {
            // The line as it was, so Ctrl+Z takes the panel's edit back too
            if let Some(f) = which.of(&self.spec) {
                let f = f.clone();
                self.line.step(Gesture::Panel, which, &f);
            }
        }
        if dirty {
            self.take_edit(spec);
        }
        if let Some(choice) = line_panel.choose {
            self.line.choose(choice);
        }
        if let Some(point) = line_panel.select {
            self.line.selected = point;
        }
        // A line the edit took away (a layer removed, its shape changed)
        if self.line.which.is_some() && self.line.line(&self.spec).is_none() {
            self.line.choose(None);
        }
        if current_seed != self.current_seed {
            self.current_seed = current_seed;
            self.mark_dirty();
        }
        self.edit_mode = new_mode;
        self.scatter_view.shown = show_scatter;
        self.height_brush_mode = height_brush_mode;
        self.splat_brush_mode = splat_brush_mode;
        self.brush_params = brush_params;
        self.active_paint_layer = active_paint_layer;

        if want_randomize {
            self.current_seed = random_seed();
            self.mark_dirty();
        }
        if want_save {
            self.save_spec();
        }
        if want_save_as {
            self.save_spec_as();
        }
        if want_export {
            self.export_maps();
        }
        if let Some((layer, file)) = browse {
            self.browse_layer_file(layer, file);
        }
    }

    /// The panel's edit of the spec taken, asking of the GPU only what it
    /// changed (#1855): a layer's roughness, its triplanar box or a PBR
    /// slider is written into the material at once, a path is read again
    /// once the typing stops, and only what the bake reads bakes again.
    fn take_edit(&mut self, spec: TerrainSpec) -> Change {
        let change = Change::between(&self.spec, &spec);
        // A rule's edit is placed again at once, with no bake (#2277)
        if self.spec.scatter != spec.scatter {
            self.scatter_view.stale();
        }
        self.spec = spec;
        match change {
            Change::Bake => self.mark_dirty(),
            Change::Files => {
                self.material_dirty = true;
                self.last_change = Instant::now();
            }
            Change::Numbers => self.upload_surfaces(),
            Change::Nothing => {}
        }
        change
    }

    /// A file dialog for layer `layer`'s colour or normal map, from the
    /// spec's folder; the picked file written as a path from that folder,
    /// as the recipe's paths are.
    fn browse_layer_file(&mut self, layer: usize, file: LayerFile) {
        let dir = self.spec_dir();
        let picked = flint_viewer::file_dialog::FileDialog::new()
            .set_title(match file {
                LayerFile::Colour => "Layer Texture",
                LayerFile::Normal => "Layer Normal Map",
            })
            .add_filter("Image", &["png", "jpg", "jpeg", "ktx2"])
            .set_directory(&dir)
            .pick_file();
        let Some(picked) = picked else {
            return;
        };
        let path = relative_path(&picked, &dir);
        let mut spec = self.spec.clone();
        let Some(l) = layer_mut(&mut spec, layer).as_mut() else {
            return;
        };
        match file {
            LayerFile::Colour => l.path = path.clone(),
            LayerFile::Normal => l.normal = Some(path.clone()),
        }
        self.spec = spec;
        self.upload_material();
        self.set_status(&format!("Layer {layer}: {path}"));
    }
}

/// Which of a layer's files a browse button asks for (#1855).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayerFile {
    Colour,
    Normal,
}

/// Layer `i`'s table in `spec`.
fn layer_mut(spec: &mut TerrainSpec, i: usize) -> &mut Option<crate::spec::TextureLayer> {
    let l = &mut spec.textures.layers;
    match i {
        0 => &mut l.layer0,
        1 => &mut l.layer1,
        2 => &mut l.layer2,
        _ => &mut l.layer3,
    }
}

/// `file` as a path from `dir`, climbing with `..` as the recipes'
/// shared textures do, `/` between the parts; `file` as it is when the two
/// share no root (another drive).
fn relative_path(file: &std::path::Path, dir: &std::path::Path) -> String {
    use std::path::Component;
    let parts = |p: &std::path::Path| {
        std::path::absolute(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    // Windows' names are one whatever their case
    let alike = |a: &String, b: &String| {
        if cfg!(windows) {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let (f, d) = (parts(file), parts(dir));
    let common = f.iter().zip(&d).take_while(|(a, b)| alike(a, b)).count();
    if common == 0 {
        return file.to_string_lossy().replace('\\', "/");
    }
    let up = std::iter::repeat_n("..".to_string(), d.len() - common);
    up.chain(f[common..].iter().cloned())
        .collect::<Vec<_>>()
        .join("/")
}

/// What an edit of the spec asks of the GPU (#1855), most first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// Something the bake reads: bake again and upload it all.
    Bake,
    /// A layer's colour or normal map path: the material read again.
    Files,
    /// Only numbers the material's uniforms hold: written in place.
    Numbers,
    Nothing,
}

impl Change {
    fn between(old: &TerrainSpec, new: &TerrainSpec) -> Self {
        let value = |s: &TerrainSpec| toml::Value::try_from(s).ok();
        let (Some(toml::Value::Table(mut o)), Some(toml::Value::Table(mut n))) =
            (value(old), value(new))
        else {
            return Change::Bake;
        };
        // `[textures]` is the material's alone: no bake or chunk reads it
        let (ot, nt) = (o.remove("textures"), n.remove("textures"));
        // Nor `[[scatter]]` (#1989): no bake reads it, the overlay places
        // the trees again from the bake it has (#2277), and the save
        // writes the edit
        o.remove("scatter");
        n.remove("scatter");
        if o != n {
            Change::Bake
        } else if old.layer_paths() != new.layer_paths()
            || old.layer_surfaces().map(|s| s.normal) != new.layer_surfaces().map(|s| s.normal)
        {
            Change::Files
        } else if ot != nt {
            Change::Numbers
        } else {
            Change::Nothing
        }
    }
}

// ─── The host's editor (#712) ───────────────────────────────────────────────

impl Editor for TerrainEditApp {
    fn title(&self) -> String {
        format!("Flint Terrain Edit \u{2014} {}", self.spec.meta.name)
    }

    fn init(&mut self, cx: InitCx) -> Result<()> {
        self.initialize(cx)
    }

    fn orbit(&mut self) -> Option<(&mut Camera, &mut OrbitCameraController)> {
        Some((&mut self.camera, &mut self.orbit))
    }

    fn watched_files(&self) -> Vec<PathBuf> {
        vec![self.spec_path.clone()]
    }

    fn on_file_changed(&mut self) {
        self.check_file_reload();
    }

    fn resized(&mut self, gpu: &Gpu) {
        if let Some(renderer) = &mut self.scene_renderer {
            renderer.resize_postprocess(&gpu.device, gpu.width, gpu.height);
        }
        self.render_context = Some(gpu.clone());
    }

    fn event(&mut self, event: &WindowEvent) -> Flow {
        // A line's points over the ground (#2267)
        if self.edit_mode == EditMode::Generate {
            if let Some(flow) = self.line_event(event) {
                return flow;
            }
        }
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) => return Flow::Exit,
                    PhysicalKey::Code(KeyCode::Tab) => self.show_ui = !self.show_ui,
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.edit_mode = EditMode::Generate;
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.edit_mode = EditMode::Sculpt;
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.edit_mode = EditMode::Paint;
                    }
                    PhysicalKey::Code(KeyCode::KeyR) => {
                        self.current_seed = random_seed();
                        self.mark_dirty();
                    }
                    PhysicalKey::Code(KeyCode::KeyS) if !event.repeat => {
                        let mods = self.egui_ctx.input(|i| i.modifiers);
                        if mods.command && mods.shift {
                            self.save_spec_as();
                        } else if mods.command {
                            self.save_spec();
                        }
                    }
                    PhysicalKey::Code(KeyCode::KeyE) if !event.repeat => {
                        if self.egui_ctx.input(|i| i.modifiers.command) {
                            self.export_maps();
                        }
                    }
                    PhysicalKey::Code(KeyCode::Space) => self.frame_terrain(),
                    PhysicalKey::Code(KeyCode::KeyG) if !event.repeat => {
                        self.scatter_view.shown = !self.scatter_view.shown;
                    }
                    PhysicalKey::Code(KeyCode::BracketRight) => {
                        self.brush_params.radius = (self.brush_params.radius * 1.2).min(0.5);
                    }
                    PhysicalKey::Code(KeyCode::BracketLeft) => {
                        self.brush_params.radius = (self.brush_params.radius / 1.2).max(0.005);
                    }
                    _ => return Flow::Pass,
                }
                Flow::Handled
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = Some((position.x, position.y));
                if self.edit_mode == EditMode::Sculpt || self.edit_mode == EditMode::Paint {
                    self.update_brush_hit();
                }
                // The orbit camera's right-drag too
                Flow::Pass
            }
            &WindowEvent::MouseInput { state, button, .. } => {
                if matches!(
                    (self.edit_mode, button),
                    (EditMode::Sculpt | EditMode::Paint, MouseButton::Left)
                ) {
                    self.painting = state == ElementState::Pressed;
                }
                // Right-click orbit in sculpt/paint, all orbit in generate
                let pass_to_orbit = match self.edit_mode {
                    EditMode::Generate => true,
                    EditMode::Sculpt | EditMode::Paint => button == MouseButton::Right,
                };
                if pass_to_orbit {
                    Flow::Pass
                } else {
                    Flow::Handled
                }
            }
            _ => Flow::Pass,
        }
    }

    fn update(&mut self, tick: Tick) {
        self.fps = tick.fps;
        let dt = tick.dt;
        // Debounced regeneration
        if self.should_regenerate() {
            self.regenerate();
        }
        // A layer's file, once the typing stops (a bake pending takes it)
        if self.material_dirty
            && !self.dirty
            && self.last_change.elapsed() > Duration::from_millis(self.debounce_ms)
        {
            self.upload_material();
        }

        // Brush painting (continuous while held)
        if self.painting && !self.egui_ctx.is_pointer_over_egui() {
            self.update_brush_hit();
            self.apply_brush(dt);
        }
        // A stroke ended: the trees placed again on the ground it left
        if self.ground_moved && !self.painting {
            self.scatter_view.stale();
            self.ground_moved = false;
        }

        // Upload changed data
        if self.needs_geometry_upload {
            self.upload_geometry_only();
            self.needs_geometry_upload = false;
        }
        if self.needs_splat_upload {
            self.upload_splat_only();
            self.needs_splat_upload = false;
        }
    }

    fn draw(&mut self, target: &Target) {
        if let Some(renderer) = &mut self.scene_renderer {
            // The chunks are the terrain feature's items, pushed at each
            // `prepare` (#1740): a frame of an empty world, then the draw
            let (device, queue) = (&target.gpu.device, &target.gpu.queue);
            renderer.prepare(device, queue, &self.world, &Default::default());
            target.render(renderer, &self.camera);
        }
    }

    fn show_ui(&self) -> bool {
        self.show_ui
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.render_egui(ui);
    }

    /// The terrain as generated (init generates it), from above.
    fn still(&mut self, _options: &StillOptions) -> Result<Option<image::RgbaImage>> {
        Ok(None)
    }

    /// Where each scatter rule grows (#2277), while it is shown: nothing
    /// otherwise, so a still is the bare view.
    fn overlay(&mut self, ctx: &egui::Context) {
        self.paint_scatter(ctx);
        // The line chosen (#2267), over the dots
        self.paint_line(ctx);
    }

    fn still_note(&self) -> Option<String> {
        let scatter = self
            .scatter_view
            .last()
            .map(|placed| scatter_view::note(&self.spec, placed));
        let line = self.line.line(&self.spec).map(|(which, f)| {
            format!(
                "line: {}, {} points",
                which.label(&self.spec),
                f.points.len()
            )
        });
        match (scatter, line) {
            (Some(s), Some(l)) => Some(format!("{s}; {l}")),
            (s, l) => s.or(l),
        }
    }
}

// ─── UI helpers ─────────────────────────────────────────────────────────────

fn drag_f32(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    speed: f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    let before = *value;
    ui.horizontal(|ui| {
        ui.label(format!("{label}:"));
        ui.add(
            egui::DragValue::new(value)
                .speed(speed)
                .range(range)
                .max_decimals(3),
        );
    });
    (*value - before).abs() > f32::EPSILON
}

/// A noise layer's `range` (#1695): ticked, its raw range (shown beside the
/// box) maps onto From..To before it blends; a new range starts at 0..1,
/// what a `multiply` layer wants.
fn range_row(ui: &mut egui::Ui, n: &mut NoiseLayer) -> bool {
    let mut dirty = false;
    let [lo, hi] = n.noise_type.raw_range();
    ui.horizontal(|ui| {
        let mut on = n.range.is_some();
        if ui
            .checkbox(&mut on, "Range")
            .on_hover_text(format!(
                "Map the noise's raw {lo}..{hi} onto From..To before it blends. \
                 A multiply layer wants 0..1: a negative multiplier turns land upside down"
            ))
            .changed()
        {
            n.range = on.then_some([0.0, 1.0]);
            dirty = true;
        }
        match &mut n.range {
            Some([from, to]) => {
                for v in [from, to] {
                    let before = *v;
                    ui.add(egui::DragValue::new(v).speed(0.01).max_decimals(3));
                    dirty |= (*v - before).abs() > f64::EPSILON;
                }
            }
            None => {
                ui.weak(format!("raw {lo}..{hi}"));
            }
        }
    });
    dirty
}

fn drag_f64(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    speed: f64,
    range: std::ops::RangeInclusive<f64>,
) -> bool {
    let before = *value;
    ui.horizontal(|ui| {
        ui.label(format!("{label}:"));
        ui.add(
            egui::DragValue::new(value)
                .speed(speed)
                .range(range)
                .max_decimals(4),
        );
    });
    (*value - before).abs() > f64::EPSILON
}

fn drag_i64(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut i64,
    speed: i32,
    range: std::ops::RangeInclusive<i64>,
) -> bool {
    let before = *value;
    ui.horizontal(|ui| {
        ui.label(format!("{label}:"));
        ui.add(egui::DragValue::new(value).speed(speed).range(range));
    });
    *value != before
}

fn render_height_layer_ui(
    ui: &mut egui::Ui,
    layer: &mut HeightLayer,
    idx: usize,
    line: &mut LinePanel,
) -> bool {
    let mut dirty = false;
    match layer {
        HeightLayer::Noise(n) => {
            // Noise type
            let types = [
                NoiseType::Perlin,
                NoiseType::Simplex,
                NoiseType::Value,
                NoiseType::Ridged,
            ];
            ui.horizontal(|ui| {
                ui.label("Type:");
                for t in &types {
                    if ui
                        .selectable_label(n.noise_type == *t, format!("{:?}", t))
                        .clicked()
                    {
                        n.noise_type = *t;
                        dirty = true;
                    }
                }
            });

            let mut octaves = n.octaves as i64;
            if drag_i64(ui, "Octaves", &mut octaves, 1, 1..=12) {
                n.octaves = octaves as u32;
                dirty = true;
            }
            dirty |= drag_f64(ui, "Frequency", &mut n.frequency, 0.1, 0.01..=100.0);
            dirty |= drag_f64(ui, "Lacunarity", &mut n.lacunarity, 0.05, 0.1..=10.0);
            dirty |= drag_f64(ui, "Persistence", &mut n.persistence, 0.01, 0.0..=1.0);
            dirty |= drag_f64(ui, "Amplitude", &mut n.amplitude, 0.05, 0.0..=10.0);
            dirty |= range_row(ui, n);

            // Blend mode
            let blends = [
                BlendMode::Add,
                BlendMode::Multiply,
                BlendMode::Max,
                BlendMode::Min,
                BlendMode::Overlay,
            ];
            ui.horizontal(|ui| {
                ui.label("Blend:");
                for b in &blends {
                    if ui
                        .selectable_label(n.blend == *b, format!("{:?}", b))
                        .clicked()
                    {
                        n.blend = *b;
                        dirty = true;
                    }
                }
            });
        }
        HeightLayer::Flatten(f) => {
            dirty |= drag_f64(ui, "Height", &mut f.height, 0.01, 0.0..=1.0);
            dirty |= drag_f64(ui, "Falloff", &mut f.falloff, 0.01, 0.0..=1.0);
            ui.horizontal(|ui| {
                ui.label("Mode:");
                if ui
                    .selectable_label(f.mode == FlattenMode::Below, "Below")
                    .clicked()
                {
                    f.mode = FlattenMode::Below;
                    dirty = true;
                }
                if ui
                    .selectable_label(f.mode == FlattenMode::Above, "Above")
                    .clicked()
                {
                    f.mode = FlattenMode::Above;
                    dirty = true;
                }
            });
        }
        HeightLayer::Erosion(e) => {
            ui.horizontal(|ui| {
                ui.label("Kind:");
                if ui
                    .selectable_label(e.kind == ErosionKind::Thermal, "Thermal")
                    .clicked()
                {
                    e.kind = ErosionKind::Thermal;
                    dirty = true;
                }
                if ui
                    .selectable_label(e.kind == ErosionKind::Hydraulic, "Hydraulic")
                    .clicked()
                {
                    e.kind = ErosionKind::Hydraulic;
                    dirty = true;
                }
            });
            match e.kind {
                ErosionKind::Thermal => {
                    let mut iters = e.iterations as i64;
                    if drag_i64(ui, "Iterations", &mut iters, 1, 0..=1000) {
                        e.iterations = iters as u32;
                        dirty = true;
                    }
                    dirty |= drag_f64(ui, "Talus Angle", &mut e.talus_angle, 0.01, 0.0..=2.0);
                }
                ErosionKind::Hydraulic => {
                    // Droplets per texel (#1693), so it reads the same at any size
                    dirty |= drag_f64(ui, "Rainfall", &mut e.rainfall, 0.05, 0.0..=8.0);
                    dirty |= drag_f64(ui, "Radius", &mut e.radius, 0.1, 0.5..=12.0);
                }
            }
            dirty |= drag_f64(ui, "Strength", &mut e.strength, 0.01, 0.0..=2.0);
        }
        HeightLayer::Falloff(f) => dirty |= render_falloff_ui(ui, f, Which::Height(idx), line),
    }
    dirty
}

/// A falloff's fields (#1694), each shown only where its shape reads it.
fn render_falloff_ui(
    ui: &mut egui::Ui,
    f: &mut FalloffLayer,
    here: Which,
    line: &mut LinePanel,
) -> bool {
    let mut dirty = false;
    ui.horizontal(|ui| {
        ui.label("Shape:");
        for s in [
            FalloffShape::Island,
            FalloffShape::Edge,
            FalloffShape::Radial,
            FalloffShape::Gradient,
            FalloffShape::Line,
        ] {
            if ui
                .selectable_label(f.shape == s, format!("{s:?}"))
                .clicked()
            {
                f.shape = s;
                dirty = true;
            }
        }
    });
    let disc = matches!(f.shape, FalloffShape::Island | FalloffShape::Radial);
    if disc || f.shape == FalloffShape::Gradient {
        let [mut u, mut v] = f.center;
        dirty |= drag_f64(ui, "Center U (+X)", &mut u, 0.005, 0.0..=1.0);
        dirty |= drag_f64(ui, "Center V (+Z)", &mut v, 0.005, 0.0..=1.0);
        f.center = [u, v];
    }
    if disc {
        dirty |= drag_f64(ui, "Radius", &mut f.radius, 0.005, 0.0..=1.5);
    }
    if f.shape == FalloffShape::Gradient {
        // The direction as a compass angle: 0 is toward -Z, 90 toward +X
        let [du, dv] = f.direction;
        let mut deg = du.atan2(-dv).to_degrees().rem_euclid(360.0).round();
        if drag_f64(ui, "Direction (deg)", &mut deg, 1.0, 0.0..=360.0) {
            let r = deg.to_radians();
            f.direction = [r.sin(), -r.cos()];
            dirty = true;
        }
    }
    if f.shape == FalloffShape::Line {
        // The band's size; its points are drawn over the ground (#2267)
        dirty |= drag_f64(ui, "Radius", &mut f.radius, 0.001, 0.0..=0.5);
        dirty |= line.points_ui(ui, f, here);
    }
    dirty |= drag_f64(ui, "Width", &mut f.width, 0.005, 0.0..=1.0);
    dirty |= drag_f64(ui, "Curve", &mut f.curve, 0.05, 0.05..=8.0);
    dirty |= ui.checkbox(&mut f.invert, "Invert").changed();
    ui.horizontal(|ui| {
        ui.label("Blend:");
        for b in [
            FalloffBlend::Sink,
            FalloffBlend::Multiply,
            FalloffBlend::Add,
        ] {
            if ui
                .selectable_label(f.blend == b, format!("{b:?}"))
                .clicked()
            {
                f.blend = b;
                dirty = true;
            }
        }
    });
    if f.blend == FalloffBlend::Add {
        dirty |= drag_f64(ui, "Amplitude", &mut f.amplitude, 0.05, -10.0..=10.0);
    }
    dirty
}

/// The panel's side of the line drawn over the ground (#2267): which is
/// drawn, which point is chosen, and what the rows asked.
struct LinePanel {
    chosen: Option<Which>,
    selected: Option<usize>,
    /// Metres a map unit along u: a radius is shown in metres
    metres: f64,
    /// A box ticked or unticked: the line to draw, or none
    choose: Option<Option<Which>>,
    /// A row's number clicked (or its point taken away)
    select: Option<Option<usize>>,
    /// A row edited this line
    edited: Option<Which>,
}

impl LinePanel {
    /// Line `here`'s box, and while it is drawn a row a point: where it is,
    /// its radius in metres and its weight. True when a row changed it.
    fn points_ui(&mut self, ui: &mut egui::Ui, f: &mut FalloffLayer, here: Which) -> bool {
        let mut on = self.chosen == Some(here);
        if ui
            .checkbox(
                &mut on,
                format!("Draw over the ground ({} points)", f.points.len()),
            )
            .on_hover_text(
                "Its points over the view: drag one over the ground, click the line to \
                 add one, Shift+click to add one at its end, Ctrl+click or Del to take \
                 one away, the wheel over one for its radius (Shift: its weight)",
            )
            .changed()
        {
            self.choose = Some(on.then_some(here));
        }
        if !on {
            return false;
        }
        if f.points.is_empty() {
            ui.weak("Click the ground for its first point");
            return false;
        }
        let mut dirty = false;
        let mut remove = None;
        let metres = self.metres;
        egui::Grid::new(("line_points", format!("{here:?}")))
            .striped(true)
            .num_columns(6)
            .show(ui, |ui| {
                for head in ["#", "u (+X)", "v (+Z)", "radius m", "weight", ""] {
                    ui.weak(head);
                }
                ui.end_row();
                for i in 0..f.points.len() {
                    if ui
                        .selectable_label(self.selected == Some(i), i.to_string())
                        .clicked()
                    {
                        self.select = Some(Some(i));
                    }
                    let [mut u, mut v] = f.points[i];
                    let mut moved = false;
                    for c in [&mut u, &mut v] {
                        moved |= ui
                            .add(
                                egui::DragValue::new(c)
                                    .speed(0.001)
                                    .range(0.0..=1.0)
                                    .max_decimals(4),
                            )
                            .changed();
                    }
                    if moved {
                        line_edit::move_point(f, i, [u, v]);
                        dirty = true;
                    }
                    let mut r = line_edit::radius_of(f, i) * metres;
                    if ui
                        .add(
                            egui::DragValue::new(&mut r)
                                .speed(0.1)
                                .range(0.0..=metres * 0.5)
                                .max_decimals(2),
                        )
                        .changed()
                    {
                        line_edit::set_radius(f, i, r / metres);
                        dirty = true;
                    }
                    let mut w = line_edit::weight_of(f, i);
                    if ui
                        .add(
                            egui::DragValue::new(&mut w)
                                .speed(0.01)
                                .range(0.0..=4.0)
                                .max_decimals(3),
                        )
                        .changed()
                    {
                        line_edit::set_weight(f, i, w);
                        dirty = true;
                    }
                    if ui
                        .small_button("x")
                        .on_hover_text("Take this point away")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
        if let Some(i) = remove {
            line_edit::remove_point(f, i);
            self.select = Some(None);
            dirty = true;
        }
        // A list back to what the layer says for every point
        ui.horizontal(|ui| {
            if !f.radii.is_empty()
                && ui
                    .small_button("Every radius the band's")
                    .on_hover_text("Take `radii` out: each point whole to `radius`")
                    .clicked()
            {
                f.radii.clear();
                dirty = true;
            }
            if !f.weights.is_empty()
                && ui
                    .small_button("Every weight 1")
                    .on_hover_text("Take `weights` out: each point the whole shape")
                    .clicked()
            {
                f.weights.clear();
                dirty = true;
            }
        });
        if dirty {
            self.edited = Some(here);
        }
        dirty
    }
}

/// Rule `rule`'s colour over the ground (#2277), as a swatch and a word.
fn rule_swatch(ui: &mut egui::Ui, rule: usize) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        let fill = scatter_view::colour_of(rule);
        ui.painter().circle(
            rect.center(),
            5.0,
            fill,
            egui::Stroke::new(
                1.0,
                egui::Color32::from_rgb(fill.r() / 3, fill.g() / 3, fill.b() / 3),
            ),
        );
        ui.weak("its dots over the ground");
    });
}

/// A scatter rule's `[[scatter.falloff]]` (#1989): each a falloff as a
/// height layer's, where `add`'s amplitude raises the density instead.
fn render_scatter_falloffs_ui(
    ui: &mut egui::Ui,
    rule: &mut ScatterRule,
    idx: usize,
    line: &mut LinePanel,
) -> bool {
    let mut dirty = false;
    ui.label(format!(
        "density {} a m², spacing {} m: the falloffs shape where it grows",
        rule.density, rule.spacing
    ));
    let mut remove = None;
    for (j, f) in rule.falloff.iter_mut().enumerate() {
        egui::CollapsingHeader::new(format!("Falloff [{j}] ({:?})", f.shape))
            .id_salt(format!("scatter_{idx}_falloff_{j}"))
            .default_open(true)
            .show(ui, |ui| {
                let here = Which::Scatter {
                    rule: idx,
                    falloff: j,
                };
                dirty |= render_falloff_ui(ui, f, here, line);
                if ui.small_button("Remove").clicked() {
                    remove = Some(j);
                }
            });
    }
    if let Some(j) = remove {
        rule.falloff.remove(j);
        dirty = true;
    }
    if ui.button("+ Falloff").clicked() {
        // A stand in the middle, whole to 0.1 and gone by 0.2
        rule.falloff.push(FalloffLayer {
            shape: FalloffShape::Radial,
            radius: 0.1,
            width: 0.1,
            ..FalloffLayer::default()
        });
        dirty = true;
    }
    dirty
}

fn render_splat_rule_ui(ui: &mut egui::Ui, rule: &mut SplatRule, _idx: usize) -> bool {
    let mut dirty = false;
    let mut layer = rule.layer as i64;
    if drag_i64(ui, "Layer", &mut layer, 1, 0..=3) {
        rule.layer = layer as u8;
        dirty = true;
    }
    dirty |= drag_f32(ui, "Height Min", &mut rule.height_min, 0.01, 0.0..=1.0);
    dirty |= drag_f32(ui, "Height Max", &mut rule.height_max, 0.01, 0.0..=1.0);
    dirty |= optional_slope(ui, "Slope Min", &mut rule.slope_min, 0.5);
    dirty |= optional_slope(ui, "Slope Max", &mut rule.slope_max, 1.0);
    dirty |= drag_f32(ui, "Noise Amt", &mut rule.noise_amount, 0.01, 0.0..=1.0);
    dirty |= drag_f32(ui, "Noise Scale", &mut rule.noise_scale, 0.1, 0.1..=100.0);
    dirty
}

/// A rule's slope floor or ceiling (rise over run: 1 is 45 degrees), with a
/// box to turn it off; `start` is what ticking the box sets.
fn optional_slope(ui: &mut egui::Ui, label: &str, value: &mut Option<f32>, start: f32) -> bool {
    let mut dirty = false;
    ui.horizontal(|ui| {
        let mut on = value.is_some();
        if ui.checkbox(&mut on, format!("{label}:")).changed() {
            *value = on.then_some(start);
            dirty = true;
        }
        if let Some(v) = value {
            let r = ui.add(
                egui::DragValue::new(v)
                    .speed(0.01)
                    .range(0.0..=20.0)
                    .max_decimals(2),
            );
            dirty |= r.changed();
            ui.weak(format!("{:.0}°", v.atan().to_degrees()));
        } else {
            ui.weak("none");
        }
    });
    dirty
}

/// What a texel no rule covers is painted: a layer, or none (#1696).
fn render_splat_fallback_ui(ui: &mut egui::Ui, fallback: &mut SplatFallback) -> bool {
    let mut dirty = false;
    ui.horizontal(|ui| {
        ui.label("Uncovered:")
            .on_hover_text("What a texel no rule covers is painted");
        for (choice, name) in [
            (SplatFallback::Layer(0), "0"),
            (SplatFallback::Layer(1), "1"),
            (SplatFallback::Layer(2), "2"),
            (SplatFallback::Layer(3), "3"),
            (SplatFallback::None, "none"),
        ] {
            if ui.selectable_label(*fallback == choice, name).clicked() && *fallback != choice {
                *fallback = choice;
                dirty = true;
            }
        }
    });
    dirty
}

fn render_brush_params_ui(ui: &mut egui::Ui, params: &mut BrushParams) {
    ui.horizontal(|ui| {
        ui.label("Radius:");
        ui.add(
            egui::DragValue::new(&mut params.radius)
                .speed(0.002)
                .range(0.005..=0.5)
                .max_decimals(3),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Strength:");
        ui.add(
            egui::DragValue::new(&mut params.strength)
                .speed(0.01)
                .range(0.01..=2.0)
                .max_decimals(2),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Falloff:");
        ui.add(
            egui::DragValue::new(&mut params.falloff)
                .speed(0.01)
                .range(0.0..=1.0)
                .max_decimals(2),
        );
    });
}

/// What a layer's row did this frame: an edit, or a browse button pressed.
#[derive(Default)]
struct LayerRow {
    dirty: bool,
    browse: Option<LayerFile>,
}

/// The width of a layer's path fields, so a row fits the panel.
const PATH_WIDTH: f32 = 150.0;

/// One layer's row (#1855): its colour's path, and under it its surface:
/// the normal map's path, its own roughness (unset follows the terrain's
/// `terrain_roughness`, which the slider then shows dimmed) and triplanar.
/// Each path has a browse button, which the caller opens after the UI.
fn render_texture_layer_ui(
    ui: &mut egui::Ui,
    label: &str,
    layer: &mut Option<crate::spec::TextureLayer>,
    idx: usize,
    terrain_roughness: f32,
) -> LayerRow {
    let mut row = LayerRow::default();
    ui.horizontal(|ui| {
        ui.strong(label);
        if layer.is_some() {
            if ui
                .small_button("X")
                .on_hover_text("Take the layer out")
                .clicked()
            {
                *layer = None;
                row.dirty = true;
            }
        } else if ui
            .small_button("+")
            .on_hover_text("Add the layer")
            .clicked()
        {
            *layer = Some(crate::spec::TextureLayer {
                label: format!("Layer {idx}"),
                ..Default::default()
            });
            row.dirty = true;
        }
    });
    let Some(l) = layer else {
        return row;
    };
    egui::Grid::new(("terrain_layer", idx))
        .num_columns(2)
        .spacing([6.0, 3.0])
        .show(ui, |ui| {
            // The colour
            ui.label("Texture");
            ui.horizontal(|ui| {
                let edit = egui::TextEdit::singleline(&mut l.path)
                    .desired_width(PATH_WIDTH)
                    .hint_text("none");
                row.dirty |= ui.add(edit).changed();
                if ui.small_button("…").on_hover_text("Browse").clicked() {
                    row.browse = Some(LayerFile::Colour);
                }
            });
            ui.end_row();

            // The normal map: empty is none, written as no key
            ui.label("Normal");
            ui.horizontal(|ui| {
                let mut normal = l.normal.clone().unwrap_or_default();
                let edit = egui::TextEdit::singleline(&mut normal)
                    .desired_width(PATH_WIDTH)
                    .hint_text("flat");
                if ui.add(edit).changed() {
                    l.normal = (!normal.is_empty()).then_some(normal);
                    row.dirty = true;
                }
                if ui
                    .small_button("…")
                    .on_hover_text("Browse (green up, as glTF's)")
                    .clicked()
                {
                    row.browse = Some(LayerFile::Normal);
                }
            });
            ui.end_row();

            // Its own roughness, or the terrain's
            ui.label("Roughness");
            ui.horizontal(|ui| {
                let own = l.roughness.is_some();
                let mut value = l.roughness.unwrap_or(terrain_roughness);
                let slider = egui::Slider::new(&mut value, 0.0..=1.0)
                    .step_by(0.01)
                    .fixed_decimals(2);
                let changed = ui
                    .scope(|ui| {
                        if !own {
                            ui.style_mut().visuals.override_text_color =
                                Some(ui.visuals().weak_text_color());
                        }
                        ui.add(slider)
                    })
                    .inner
                    .on_hover_text(if own {
                        "The layer's own roughness"
                    } else {
                        "The terrain's roughness: drag to give the layer its own"
                    })
                    .changed();
                if changed {
                    // The slider's step, as an author types it
                    l.roughness = Some(((value * 100.0).round() / 100.0).clamp(0.0, 1.0));
                    row.dirty = true;
                }
                if own {
                    if ui
                        .small_button("Unset")
                        .on_hover_text("Follow the terrain's roughness")
                        .clicked()
                    {
                        l.roughness = None;
                        row.dirty = true;
                    }
                } else {
                    ui.weak("terrain's");
                }
            });
            ui.end_row();

            // Triplanar: unticked is no key
            ui.label("");
            let mut triplanar = l.triplanar.unwrap_or(false);
            if ui
                .checkbox(&mut triplanar, "Triplanar")
                .on_hover_text("Sampled from all three axes, so it doesn't stretch on a cliff")
                .changed()
            {
                l.triplanar = triplanar.then_some(true);
                row.dirty = true;
            }
            ui.end_row();
        });
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layered() -> TerrainSpec {
        let mut spec = TerrainSpec::default_spec("t");
        spec.textures.layers.layer0 = Some(crate::spec::TextureLayer {
            path: "powder.png".into(),
            normal: Some("ripples_normal.png".into()),
            ..Default::default()
        });
        spec
    }

    #[test]
    fn a_layers_numbers_are_written_in_place_its_files_read_again() {
        let old = layered();
        let edit = |f: &dyn Fn(&mut TerrainSpec)| {
            let mut new = old.clone();
            f(&mut new);
            Change::between(&old, &new)
        };
        fn layer0(s: &mut TerrainSpec) -> &mut crate::spec::TextureLayer {
            s.textures.layers.layer0.as_mut().unwrap()
        }
        assert_eq!(edit(&|_| {}), Change::Nothing);
        assert_eq!(edit(&|s| layer0(s).roughness = Some(0.15)), Change::Numbers);
        assert_eq!(edit(&|s| layer0(s).triplanar = Some(true)), Change::Numbers);
        assert_eq!(edit(&|s| s.textures.roughness = 0.3), Change::Numbers);
        assert_eq!(edit(&|s| layer0(s).normal = None), Change::Files);
        assert_eq!(edit(&|s| layer0(s).path = "ice.png".into()), Change::Files);
        assert_eq!(edit(&|s| s.textures.layers.layer0 = None), Change::Files);
        assert_eq!(edit(&|s| s.geometry.height_scale = 3.0), Change::Bake);
        // A scatter rule's falloff (#1989): no tree is drawn, nothing baked
        let mut with_rule = old.clone();
        with_rule.scatter = vec![toml::from_str("name = \"pines\"\nmodel = \"pine\"").unwrap()];
        let mut stand = with_rule.clone();
        stand.scatter[0].falloff.push(FalloffLayer::default());
        assert_eq!(Change::between(&with_rule, &stand), Change::Nothing);
        assert_eq!(
            edit(&|s| {
                s.geometry.height_scale = 3.0;
                layer0(s).roughness = Some(0.15);
            }),
            Change::Bake
        );
    }

    /// The snow recipe (#1855): powder with a normal map and its own
    /// roughness, glossy ice, triplanar rock.
    fn snow() -> SpecEdit {
        let recipe = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../tests/fixtures/scenes/terrain/snow/snow.terrain.toml");
        SpecEdit {
            spec: recipe.to_string_lossy().into_owned(),
            seed: None,
            width: 160,
            height: 96,
            no_grid: true,
            auto_orbit: false,
            show_scatter: false,
            line: None,
        }
    }

    /// What the app draws into `ctx`, read back.
    fn frame(app: &mut TerrainEditApp, ctx: &flint_render::HeadlessContext, gpu: &Gpu) -> Vec<u8> {
        app.draw(&Target {
            view: &ctx.color_view,
            depth: ctx.depth_target(),
            gpu,
        });
        pollster::block_on(ctx.read_pixels()).expect("pixels")
    }

    /// #1855's done-when on the GPU: a layer's roughness or triplanar box
    /// edited in the panel draws on the next frame, with no bake and no
    /// file read, exactly as the editor opened on a recipe that says it
    /// draws; a normal map's path, read again, the same.
    #[test]
    fn a_layers_surface_edit_draws_at_once_as_a_fresh_load_draws_it() {
        let Ok(ctx) = pollster::block_on(flint_render::HeadlessContext::new(160, 96)) else {
            flint_render::gpu_select::skip_without_gpu("no GPU adapter");
            return;
        };
        let gpu = Gpu {
            device: ctx.device.clone(),
            queue: ctx.queue.clone(),
            format: ctx.format,
            width: ctx.width,
            height: ctx.height,
        };
        let egui = egui::Context::default();
        let open = |edit: &dyn Fn(&mut TerrainSpec)| {
            let mut app = editor(snow()).expect("the snow recipe");
            edit(&mut app.spec);
            app.init(InitCx {
                gpu: &gpu,
                egui: &egui,
                window: None,
            })
            .expect("init");
            app
        };
        fn layer(s: &mut TerrainSpec, i: usize) -> &mut crate::spec::TextureLayer {
            layer_mut(s, i).as_mut().expect("the recipe's layer")
        }
        // The ice as rough as the powder, the rock planar
        let matte = |s: &mut TerrainSpec| {
            layer(s, 1).roughness = Some(0.9);
            layer(s, 2).triplanar = None;
        };
        let flat = |s: &mut TerrainSpec| {
            matte(s);
            layer(s, 0).normal = None;
        };

        let mut app = open(&|_| {});
        let before = frame(&mut app, &ctx, &gpu);
        assert_eq!(
            frame(&mut app, &ctx, &gpu),
            before,
            "a still frame draws alike"
        );

        let mut edited = app.spec.clone();
        matte(&mut edited);
        assert_eq!(app.take_edit(edited), Change::Numbers);
        assert!(!app.dirty && !app.material_dirty, "nothing to bake or read");
        let numbers = frame(&mut app, &ctx, &gpu);
        assert_ne!(numbers, before, "the edit shows on the next frame");
        assert!(
            numbers == frame(&mut open(&matte), &ctx, &gpu),
            "the edit in place draws as the edited recipe opened"
        );

        let mut edited = app.spec.clone();
        flat(&mut edited);
        assert_eq!(app.take_edit(edited), Change::Files);
        assert!(
            !app.dirty && app.material_dirty,
            "the material is read, not baked"
        );
        app.upload_material();
        let files = frame(&mut app, &ctx, &gpu);
        assert_ne!(files, numbers, "the ripples are gone");
        assert!(
            files == frame(&mut open(&flat), &ctx, &gpu),
            "the material read again draws as the edited recipe opened"
        );
    }

    /// The stand fixture (#1989): a sparse forest, a round stand fifteen
    /// times as thick in the middle, a route's gap winding through it.
    fn stand(show_scatter: bool) -> SpecEdit {
        let recipe = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../tests/fixtures/scenes/terrain/stand.terrain.toml");
        SpecEdit {
            spec: recipe.to_string_lossy().into_owned(),
            seed: None,
            width: 800,
            height: 800,
            no_grid: true,
            auto_orbit: false,
            show_scatter,
            line: None,
        }
    }

    /// The editor on `args`, baked, with no GPU: the overlay needs none.
    fn opened(args: SpecEdit) -> TerrainEditApp {
        let mut app = editor(args).expect("the recipe");
        app.camera.aspect = 1.0;
        app.frame_terrain();
        app.regenerate();
        app
    }

    /// The trees within [from, to) metres of the stand's middle.
    fn in_ring(s: &crate::scatter::Scattered, from: f32, to: f32) -> usize {
        s.placements
            .iter()
            .filter(|p| {
                let (dx, dz) = (p.position[0] - 80.0, p.position[2] - 80.0);
                (from..to).contains(&(dx * dx + dz * dz).sqrt())
            })
            .count()
    }

    /// #2277: the overlay's trees are the ones a scene plants from the
    /// recipe (`scatter::place` over the bake at its seed, standing on the
    /// PNG-quantized heights): the stand's 221 pines, the book's count.
    /// Hidden, it places nothing and says nothing after a still.
    #[test]
    fn the_overlay_places_the_trees_a_scene_plants() {
        let mut hidden = opened(stand(false));
        assert!(hidden.scatter_placed().is_none());
        assert!(hidden.scatter_dots(egui::vec2(800.0, 800.0)).is_none());
        assert!(hidden.still_note().is_none());

        let mut app = opened(stand(true));
        let spec = app.spec.clone();
        let maps = crate::bake(&spec, 23);
        let drawn = Heightmap::from_raw(maps.png_heights(), maps.resolution, maps.resolution);
        let config = app.config();
        let scene = crate::scatter::place(
            &spec,
            &crate::scatter::Tested::bake(&maps),
            &drawn,
            &config,
            23,
        );
        let placed = app.scatter_placed().expect("shown");
        assert_eq!(placed.scattered, scene);
        assert_eq!(placed.counts, vec![221]);
        assert_eq!(
            app.still_note()
                .as_deref()
                .map(|n| n.starts_with("scatter: pines 221")),
            Some(true)
        );
    }

    /// #2277's first done-when: a stand's radius dragged in the Scatter
    /// section moves its edge on the next frame. The edit asks no bake
    /// (`Change::Nothing`, nothing dirty), the placements are made again
    /// at once, and the ring past the old edge fills.
    #[test]
    fn dragging_a_stands_radius_moves_its_edge_at_once() {
        let mut app = opened(stand(true));
        let size = egui::vec2(800.0, 800.0);
        let before = app.scatter_placed().expect("shown").scattered.clone();
        let dots_before = app.scatter_dots(size).expect("shown");

        let mut wider = app.spec.clone();
        // Whole to 29 m, gone by 48: whole to 48 m, gone by 67
        wider.scatter[0].falloff[0].radius = 0.30;
        assert_eq!(app.take_edit(wider), Change::Nothing);
        assert!(!app.dirty && !app.material_dirty, "nothing to bake or read");

        let after = app.scatter_placed().expect("shown").scattered.clone();
        let dots_after = app.scatter_dots(size).expect("shown");
        // Past the old edge, where the forest was its own thin self
        let (was, now) = (in_ring(&before, 48.0, 60.0), in_ring(&after, 48.0, 60.0));
        assert!(
            now > 2 * was && now > 40,
            "the ring past the old edge held {was} trees and holds {now}"
        );
        assert!(after.placements.len() > before.placements.len());
        assert_ne!(dots_after, dots_before, "the dots moved with the edge");
    }

    /// #2277's second done-when: an inverted line's gap shows as a band
    /// with no dot in it. From straight above, every dot's centre is at
    /// least the gap's 4 m from the line on screen (less its own radius),
    /// and the stand's dots line the band either side.
    #[test]
    fn an_inverted_lines_gap_is_a_band_with_no_dot() {
        let mut app = opened(stand(true));
        app.camera.target = flint_core::Vec3::new(80.0, 15.0, 80.0);
        app.camera.distance = 230.0;
        app.camera.pitch = Camera::PITCH_LIMIT;
        app.camera.update_orbit();
        let size = egui::vec2(800.0, 800.0);
        let dots = app.scatter_dots(size).expect("shown");
        assert!(dots.len() > 150, "{} dots", dots.len());

        let geo = app.spec.geometry.clone();
        let ground = |x: f32, z: f32| {
            let hm =
                Heightmap::from_raw(app.heightmap_data.clone(), geo.resolution, geo.resolution);
            hm.sample(x / geo.width, z / geo.depth) * geo.height_scale
        };
        let on_screen = |x: f32, z: f32| {
            scatter_view::project(&app.camera, size, [x, ground(x, z), z])
                .expect("on screen")
                .0
        };
        let line = &app.spec.scatter[0].falloff[1];
        let points: Vec<egui::Pos2> = line
            .points
            .iter()
            .map(|[u, v]| on_screen(*u as f32 * geo.width, *v as f32 * geo.depth))
            .collect();
        // 4 m on screen, at the lowest and so farthest of the line's points
        let metres = |m: f32| {
            let (x, z) = (80.0, 8.0);
            (on_screen(x + m, z) - on_screen(x, z)).length()
        };
        let to_line = |p: egui::Pos2| {
            points
                .windows(2)
                .map(|w| {
                    let (a, b) = (w[0], w[1]);
                    let ab = b - a;
                    let t = ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0);
                    (p - (a + ab * t)).length()
                })
                .fold(f32::INFINITY, f32::min)
        };
        let gap = metres(4.0);
        for d in &dots {
            assert!(
                to_line(d.at) + d.radius >= gap * 0.85,
                "a dot {:.1} points from the line, inside the gap's {gap:.1}",
                to_line(d.at)
            );
        }
        let beside = dots
            .iter()
            .filter(|d| (gap..gap + metres(6.0)).contains(&to_line(d.at)))
            .count();
        assert!(beside > 15, "{beside} dots line the gap");
    }

    /// The lines fixture (#1986): a cliff band and its break, a gully
    /// narrowing at its neck, an arête. `line` is `--line`'s words.
    fn lines(spec: &std::path::Path, line: &str) -> SpecEdit {
        SpecEdit {
            spec: spec.to_string_lossy().into_owned(),
            seed: None,
            width: 800,
            height: 800,
            no_grid: true,
            auto_orbit: false,
            show_scatter: false,
            line: Some(line.into()),
        }
    }

    fn lines_recipe() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../tests/fixtures/scenes/terrain/lines.terrain.toml")
    }

    /// The gully (`height_layers[5]`) from straight above it,
    /// on an 800-point screen.
    fn over_the_gully() -> (TerrainEditApp, egui::Vec2) {
        let mut app = opened(lines(&lines_recipe(), "5"));
        app.camera.target = flint_core::Vec3::new(300.0, 150.0, 780.0);
        // From over the gully, the slope's top inside the far plane
        app.camera.distance = 700.0;
        app.camera.pitch = Camera::PITCH_LIMIT;
        app.camera.update_orbit();
        (app, egui::vec2(800.0, 800.0))
    }

    /// Where point `i` of the gully is on the screen.
    fn point_at(app: &mut TerrainEditApp, size: egui::Vec2, i: usize) -> egui::Pos2 {
        let drawn = app.line_drawn(size).expect("the gully is drawn");
        drawn.points[i].at.expect("on the screen")
    }

    fn gully(app: &TerrainEditApp) -> &FalloffLayer {
        Which::Height(5).of(&app.spec).expect("the gully")
    }

    /// #2267's first done-when, without a window: a point grabbed and
    /// dragged lands where the pointer meets the ground, the bake follows
    /// it, and while the bake is quick it follows during the drag.
    #[test]
    fn a_dragged_point_lands_where_the_pointer_meets_the_ground() {
        let (mut app, size) = over_the_gully();
        let none = egui::Modifiers::NONE;
        let heights = app.heightmap_data.clone();
        let from = point_at(&mut app, size, 1);
        assert!(app.line_press(from, size, none), "the point is grabbed");
        assert_eq!(app.line.dragging(), Some(1));

        let to = from + egui::vec2(60.0, 25.0);
        let uv = app.ground_uv(to, size).expect("the ground is under it");
        app.line_moved(to, size);
        let p = gully(&app).points[1];
        assert!(
            (p[0] - uv[0]).abs() < 2e-4 && (p[1] - uv[1]).abs() < 2e-4,
            "the point is at {p:?}, the pointer over {uv:?}"
        );
        assert!(app.dirty, "the gully moved: the bake is asked for");
        // A quick bake follows the drag, not only its end
        app.gen_time_ms = 10.0;
        app.baked_at = Instant::now() - Duration::from_millis(100);
        assert!(app.should_regenerate(), "a quick recipe bakes mid-drag");
        app.gen_time_ms = LIVE_BAKE_MS * 2.0;
        assert!(
            !app.should_regenerate(),
            "a slow one waits for the drag to stop"
        );

        app.regenerate();
        assert_ne!(app.heightmap_data, heights, "the ground follows the gully");
        assert!(app.line.release(), "the drag moved something");
        // The point is drawn where it was dropped, a few points off: the
        // gully has since carved the ground under it, so it stands lower
        let now = point_at(&mut app, size, 1);
        assert!(
            (now - to).length() < 8.0,
            "drawn at {now:?}, dropped at {to:?}"
        );
    }

    /// A click on a segment adds a point there that changes no height;
    /// Ctrl+click takes it away; Shift+click adds one at the nearer end;
    /// Ctrl+Z takes each back.
    #[test]
    fn a_point_is_added_on_the_line_and_taken_away() {
        let (mut app, size) = over_the_gully();
        let none = egui::Modifiers::NONE;
        let before = gully(&app).clone();
        let (a, b) = (point_at(&mut app, size, 1), point_at(&mut app, size, 2));
        let mid = a + (b - a) * 0.5;
        assert!(app.line_press(mid, size, none));
        assert!(!app.line.release(), "a click, not a drag");
        let added = gully(&app).clone();
        assert_eq!(added.points.len(), 5);
        assert_eq!(app.line.selected, Some(2));
        assert!(
            (added.radii[2] - 0.007).abs() < 1e-3,
            "eased: {:?}",
            added.radii
        );
        let mask = |f: &FalloffLayer| {
            (0..33 * 33)
                .map(|i| {
                    let (u, v) = ((i % 33) as f64 / 32.0, (i / 33) as f64 / 32.0);
                    crate::procgen::falloff_mask(f, u, v)
                })
                .collect::<Vec<_>>()
        };
        let moved = mask(&before)
            .iter()
            .zip(mask(&added))
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f64::max);
        assert!(moved < 0.02, "adding a point moved the mask by {moved}");

        let ctrl = egui::Modifiers::COMMAND;
        let new = point_at(&mut app, size, 2);
        assert!(app.line_press(new, size, ctrl));
        assert_eq!(gully(&app).points, before.points, "taken away again");

        let shift = egui::Modifiers::SHIFT;
        let past = point_at(&mut app, size, 3) + egui::vec2(0.0, 80.0);
        assert!(app.line_press(past, size, shift));
        app.line.release();
        assert_eq!(gully(&app).points.len(), 5);
        assert_eq!(app.line.selected, Some(4), "the end nearer the click");

        // Three steps back to the recipe's line
        for _ in 0..3 {
            assert!(app.line_undo(false));
        }
        assert_eq!(gully(&app), &before);
        assert!(!app.line_undo(false));
        assert!(app.line_undo(true), "and forward again");
        assert_eq!(gully(&app).points.len(), 5);
    }

    /// The line is drawn where the bake carves it: across the gully at
    /// each segment's middle, the drawn ground is lowest within a few
    /// metres of the line the overlay lays over it.
    #[test]
    fn the_line_is_drawn_along_the_gullys_floor() {
        let app = opened(lines(&lines_recipe(), "5"));
        let geo = &app.spec.geometry;
        let ground = scatter_view::Ground {
            heights: &app.heightmap_data,
            resolution: geo.resolution,
            width: geo.width,
            depth: geo.depth,
            height_scale: geo.height_scale,
        };
        let f = gully(&app);
        for pair in f.points.windows(2).take(2) {
            let (a, b) = (pair[0], pair[1]);
            let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
            let e = [b[0] - a[0], b[1] - a[1]];
            let len = e[0].hypot(e[1]);
            let n = [-e[1] / len, e[0] / len];
            // Across it, a metre a step, 40 m either side
            let lowest = (-40i32..=40)
                .map(|k| {
                    let off = k as f64 / geo.width as f64;
                    let (u, v) = (mid[0] + n[0] * off, mid[1] + n[1] * off);
                    let h = ground
                        .at(u as f32 * geo.width, v as f32 * geo.depth)
                        .unwrap();
                    (k, h)
                })
                .min_by(|x, y| x.1.total_cmp(&y.1))
                .unwrap();
            assert!(
                lowest.0.abs() <= 4,
                "the floor is {} m off the line at {mid:?}",
                lowest.0
            );
        }
    }

    /// A click on the ground away from the line is the orbit's.
    #[test]
    fn a_click_off_the_line_is_the_orbits() {
        let (mut app, size) = over_the_gully();
        let before = gully(&app).clone();
        assert!(!app.line_press(egui::pos2(40.0, 760.0), size, egui::Modifiers::NONE));
        assert_eq!(gully(&app), &before);
        assert!(!app.dirty, "nothing to bake");
        assert!(!app.line_wheel(egui::pos2(40.0, 760.0), size, 1.0, false));
    }

    #[test]
    fn the_wheel_over_a_point_sets_its_radius_and_with_shift_its_weight() {
        let (mut app, size) = over_the_gully();
        let at = point_at(&mut app, size, 2);
        let r = line_edit::radius_of(gully(&app), 2);
        assert!(app.line_wheel(at, size, 2.0, false));
        let grown = line_edit::radius_of(gully(&app), 2);
        assert!(grown > r * 1.2, "{r} to {grown}");
        assert!(app.line_wheel(at, size, -2.0, true));
        assert!((line_edit::weight_of(gully(&app), 2) - 0.7).abs() < 1e-9);
        // Two runs of notches, two steps
        assert!(app.line_undo(false) && app.line_undo(false));
        assert!((line_edit::radius_of(gully(&app), 2) - r).abs() < 1e-12);
    }

    /// #2267's second done-when: a save after a drag writes the gully's
    /// `points` line and nothing else of the recipe, its comments and
    /// order kept.
    #[test]
    fn a_saved_drag_writes_the_points_line_alone() {
        let dir = std::env::temp_dir().join(format!("flint-line-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lines.terrain.toml");
        let text = flint_core::vfs::read_to_string(lines_recipe()).unwrap();
        std::fs::write(&path, &text).unwrap();

        let mut app = opened(lines(&path, "5"));
        app.camera.target = flint_core::Vec3::new(300.0, 150.0, 780.0);
        // From over the gully, the slope's top inside the far plane
        app.camera.distance = 700.0;
        app.camera.pitch = Camera::PITCH_LIMIT;
        app.camera.update_orbit();
        let size = egui::vec2(800.0, 800.0);
        let from = point_at(&mut app, size, 0);
        assert!(app.line_press(from, size, egui::Modifiers::NONE));
        app.line_moved(from + egui::vec2(-30.0, 10.0), size);
        app.line.release();
        app.write_spec(&path.clone()).expect("saved");

        let saved = flint_core::vfs::read_to_string(&path).unwrap();
        let changed: Vec<(&str, &str)> = text
            .lines()
            .zip(saved.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(text.lines().count(), saved.lines().count());
        assert_eq!(changed.len(), 1, "{changed:#?}");
        let (was, now) = changed[0];
        assert!(was.starts_with("points = [[0.3, 0.95]"), "{was}");
        assert!(
            now.starts_with("points = [[0.") && now.ends_with("[0.3, 0.58]]"),
            "{now}"
        );
        // It reads back as the line the editor drew
        let back = TerrainSpec::from_file(&path).unwrap();
        assert_eq!(Which::Height(5).of(&back), Some(gully(&app)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_flag_that_names_no_line_says_what_is_there() {
        let err = editor(lines(&lines_recipe(), "0"))
            .err()
            .expect("a gradient is no line")
            .to_string();
        assert!(
            err.contains("--line 0") && err.contains("Gradient") && err.contains("2, 5, 6"),
            "{err}"
        );
        assert!(editor(lines(&lines_recipe(), "gully")).is_err());
        let stand = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../tests/fixtures/scenes/terrain/stand.terrain.toml");
        let app = editor(lines(&stand, "scatter.0.1")).expect("the route's gap is a line");
        assert_eq!(
            app.still_note().as_deref(),
            Some("line: scatter[0] (pines) falloff[1], 4 points")
        );
    }

    #[test]
    fn a_picked_file_is_a_path_from_the_specs_folder() {
        let root = std::env::temp_dir().join("flint-terrain-relative");
        let dir = root.join("examples").join("mountain");
        assert_eq!(
            relative_path(&dir.join("textures").join("crust.png"), &dir),
            "textures/crust.png"
        );
        assert_eq!(
            relative_path(&root.join("tests").join("snow").join("ice.png"), &dir),
            "../../tests/snow/ice.png"
        );
    }
}
