//! The GPU timer's budget (#1784, ADR 0141 section 10): one frame has
//! [`MAX_SCOPES`] timer scopes, shared by every timed part of it: the
//! core's phases, each post effect, each style part, each render feature's
//! encoder places and the host's own (the player's `UI`). A part past the
//! budget is timed by nothing, and nothing but [`GpuTimer::refused`] says
//! so: its pass in the frame's description reads `timed: false`, as a part
//! that never had a scope does.
//!
//! So this draws the fullest frame there is, every built-in style of every
//! style package on together with every post effect, the selection, the
//! world lines, every render feature the engine's packages bring (grass and
//! the terrain's impostors staged so their scatter records), a feature at
//! each encoder place, and the host's `UI` scope, and holds it to the
//! budget: nothing refused, every scope read back is a timed pass of the
//! description (and the host's one), and every label is the frame's once.
//! `flint-render/CLAUDE.md` says how many it takes, so a part that moves
//! knows its headroom.
//!
//! These need a GPU adapter with timestamp queries (the shared test device
//! has none). Without one each test prints a note and passes; on CI's WARP
//! job, which sets `FLINT_REQUIRE_GPU`, that fails instead.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_render::feature::*;
use flint_render::frame_capture::FrameDescription;
use flint_render::gpu_timer::{GpuTimer, MAX_SCOPES};
use flint_render::stylize::StyleRegistry;
use flint_render::{Camera, FrameHost, FrameInputs, RendererConfig, SceneRenderer};

const SIZE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// A device that can time, if the adapter allows it.
fn timing_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(async {
        let instance = flint_render::gpu_select::instance();
        let adapter = flint_render::gpu_select::request_adapter(&instance, None).await?;
        let features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        if features.is_empty() {
            return None;
        }
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features: features,
                ..Default::default()
            })
            .await
            .ok()
    })
}

macro_rules! timing_or_skip {
    () => {
        match timing_device() {
            Some(d) => d,
            None => {
                flint_render::gpu_select::skip_without_gpu("no GPU adapter with timestamp queries");
                return;
            }
        }
    };
}

fn target(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

// ── Every built-in style ──────────────────────────────────────────────

/// The kernel's two views and every style the engine's style packages
/// register, as a host that lists all nine does (ADR 0143).
fn every_style() -> StyleRegistry {
    let mut styles = StyleRegistry::new();
    let mut add = |package, style| styles.register_from(package, style).unwrap();
    add(flint_invert::PACKAGE_NAME, &flint_invert::STYLE);
    add(
        flint_palette_style::PACKAGE_NAME,
        &flint_palette_style::STYLE,
    );
    add(
        flint_display_bloom::PACKAGE_NAME,
        &flint_display_bloom::STYLE,
    );
    add(flint_contour::PACKAGE_NAME, &flint_contour::STYLE);
    add(flint_kuwahara::PACKAGE_NAME, &flint_kuwahara::STYLE);
    for style in flint_reality::STYLES {
        add(flint_reality::PACKAGE_NAME, style);
    }
    add(flint_watercolor::PACKAGE_NAME, &flint_watercolor::STYLE);
    add(flint_pencil::PACKAGE_NAME, &flint_pencil::STYLE);
    add(flint_ascii::PACKAGE_NAME, &flint_ascii::STYLE);
    styles
}

// ── A feature at each encoder place ───────────────────────────────────

/// A feature of encoder places alone: each opens its own scope and records
/// nothing in it, which is all the budget sees of a feature.
struct Places;

static PLACES: [PlaceAt; 3] = [
    PlaceAt {
        place: Place::BeforeShadows,
        label: "Budget before shadows",
    },
    PlaceAt {
        place: Place::AfterScene,
        label: "Budget after scene",
    },
    PlaceAt {
        place: Place::OverFrame,
        label: "Budget over frame",
    },
];

fn places(_: &FeatureCx) -> Box<dyn RenderFeature> {
    Box::new(Places)
}

impl RenderFeature for Places {
    fn name(&self) -> &'static str {
        "budget places"
    }
    fn kinds(&self) -> &'static [KindAnswers] {
        &[]
    }
    fn places(&self) -> &'static [PlaceAt] {
        &PLACES
    }
    fn entity_components(&self) -> &'static [&'static str] {
        &[]
    }
    fn entity(
        &mut self,
        _: &mut EntityCx<'_>,
        _: &FlintWorld,
        _: flint_core::EntityId,
        _: [[f32; 4]; 4],
    ) -> bool {
        false
    }
    fn listed(&self, _: Place, _: &mut dyn FnMut(Listed)) -> bool {
        false
    }
    fn build_pipelines(&mut self, _: &PipelineCx<'_>) {}
    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }
    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}
    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {}
    fn prepare(&mut self, _: &mut PrepareCx<'_>, _: &FlintWorld, _: &FeatureInputs<'_>) {}
    fn camera(&mut self, _: &CameraCx<'_>) {}
    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}
    fn grab(&self, _: &mut EncodeCx<'_>) {}
    fn draw(&self, _: Place, _: &mut PassCx<'_, '_>) {}
    fn records(&self, _: Place) -> Records {
        Records::Yes
    }
    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        false
    }
    fn draws_at(&self, _: Place) -> bool {
        false
    }
    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        Vec::new()
    }

    fn texture_bytes(&self) -> u64 {
        0
    }
    fn draw_items(&self, _: PassKind, _: &mut PassCx<'_, '_>, _: &[&FeatureDraw]) {}
    fn submitted(&mut self) {}
    fn capture(&self, _: &mut CaptureCx<'_>) -> Option<serde_json::Value> {
        None
    }
    fn restore(
        &mut self,
        _: &mut RestoreCx<'_>,
        _: RestoreSection<'_>,
        _: &InputFiles,
    ) -> Vec<String> {
        Vec::new()
    }
    fn fresh_only(&self, _: &FlintWorld) -> Vec<String> {
        Vec::new()
    }
    fn capture_input(
        &self,
        _: &FeatureInputs<'_>,
        _: &FlintWorld,
        _: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        None
    }
    fn restore_input(
        &self,
        _: InputSection<'_>,
        _: &FlintWorld,
        _: &InputFiles,
    ) -> Option<OwnedInput> {
        None
    }
    fn knobs(&self) -> &'static [Knob] {
        &[]
    }
    fn knob_mut(&mut self, _: &str) -> Option<KnobMut<'_>> {
        None
    }

    fn models(&self) -> Option<&dyn flint_render::feature::FeatureModels> {
        None
    }

    fn models_mut(&mut self) -> Option<&mut dyn flint_render::feature::FeatureModels> {
        None
    }
}

/// Every render feature the engine's packages bring, and [`Places`].
fn every_feature() -> Vec<Box<dyn RenderFeature>> {
    let cx = FeatureCx { host: "test" };
    vec![
        Box::new(flint_terrain::render::TerrainFeature::new()),
        flint_terrain::render::impostor::ImpostorFeature::make(&cx),
        Box::new(flint_grass::render::GrassFeature::default()),
        flint_ocean::render::OceanFeature::make(&cx),
        Box::new(flint_particles::render::ParticlesFeature::new()),
        Box::new(flint_rig::render::RigFeature::new()),
        Box::new(flint_sprite::SpriteFeature::new()),
        places(&cx),
    ]
}

// ── The scene ─────────────────────────────────────────────────────────

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> flint_core::EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

/// A flat, double-sided square of half-width `half` at height 0.
fn square(half: f32) -> (Vec<flint_render::Vertex>, Vec<u32>) {
    let v = |x: f32, z: f32| flint_render::Vertex {
        position: [x, 0.0, z],
        normal: [0.0, 1.0, 0.0],
        color: [0.5, 0.55, 0.5, 1.0],
        uv: [0.0, 0.0],
    };
    (
        vec![
            v(-half, -half),
            v(-half, half),
            v(half, half),
            v(half, -half),
        ],
        vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2],
    )
}

/// A ground, a sun, and a crate that is selected and wears watercolor (the
/// style mask), with grass grown round it and a ring of far trees drawn as
/// impostors.
fn scene(device: &wgpu::Device, queue: &wgpu::Queue) -> (SceneRenderer, FlintWorld) {
    let styles = every_style();
    let mut world = FlintWorld::new();
    spawn(
        &mut world,
        "ground",
        "[transform]\nposition = [0, 0, 0]\n[model]\nasset = \"ground\"\nruntime = true",
    );
    spawn(
        &mut world,
        "sun",
        "[light]\ntype = \"directional\"\ndirection = [0.3, 1, 0.2]\nintensity = 2.0",
    );
    let crate_id = spawn(
        &mut world,
        "crate",
        "[transform]\nposition = [0, 0.5, 0]\n[bounds]\nmin = [-0.5, -0.5, -0.5]\nmax = [0.5, 0.5, 0.5]",
    );
    flint_render::entity_style::set_entity_style(&mut world, &styles, crate_id, "watercolor")
        .unwrap();

    let mut renderer = SceneRenderer::new_headless(
        device,
        queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig {
            features: every_feature(),
            styles: Some(styles.clone()),
            ..Default::default()
        },
    );
    let (vertices, indices) = square(20.0);
    renderer.load_procedural_mesh(
        device,
        "ground",
        &vertices,
        &indices,
        ImportedMaterial::vertex_colored("ground"),
    );
    let binding = flint_render::SceneBinding::over(
        flint_core::project::AssetScope::for_scene(std::path::Path::new("scene.scene.toml")),
        &styles,
    );
    renderer.bind_scene(device, queue, &world, &binding);
    renderer.set_selected_entity(Some(crate_id));

    // Grass on the ground round the origin
    const N: u32 = 16;
    let mask = vec![255u8; (N * N) as usize];
    let grass = flint_grass::GrassConfig {
        enabled: true,
        density: 4.0,
        max_distance: 40.0,
        ..flint_grass::GrassConfig::default()
    };
    renderer
        .feature_mut::<flint_grass::render::GrassFeature>()
        .unwrap()
        .set_grass_ground(
            device,
            queue,
            &grass,
            &flint_grass::render::GrassGround {
                origin: [-10.0, -10.0],
                size: [20.0, 20.0],
                mask: &mask,
                mask_width: N,
                mask_height: N,
                scale_by_mask: false,
                height: flint_grass::render::GrassHeight::Flat(0.0),
            },
        )
        .unwrap();

    // A ring of far trees, drawn as cards from a blank atlas
    use flint_terrain::render::impostor::{bake::Atlas, ImpostorInstance, ImpostorKind};
    let shape = flint_pixels::impostor::ImpostorShape {
        frames: 2,
        cell: 8,
        center: [0.0, 2.0, 0.0],
        radius: 2.5,
        half_extent: [1.5, 2.0, 1.5],
    };
    let mut images = flint_pixels::impostor::ImpostorImages {
        shape,
        albedo: Vec::new(),
        normal: Vec::new(),
    };
    let bytes: usize = images.level_bytes().iter().sum();
    images.albedo = vec![200; bytes];
    images.normal = vec![128; bytes];
    let trees = (0..12)
        .map(|i| {
            let a = i as f32 / 12.0 * std::f32::consts::TAU;
            ImpostorInstance::new([a.cos() * 8.0, 0.0, a.sin() * 8.0], 1.0, 0.0, [-1.0, 0.0])
        })
        .collect();
    let impostors = renderer
        .feature_mut::<flint_terrain::render::impostor::ImpostorFeature>()
        .unwrap();
    impostors.add_kinds(
        device,
        queue,
        crate_id,
        vec![ImpostorKind {
            model: "tree".into(),
            atlas: Atlas {
                images,
                metallic: 0.0,
                roughness: 0.8,
            },
            trees,
            far: false,
            canopy: None,
        }],
    );
    assert!(impostors.drawing(), "the impostors have nothing to draw");

    // Every post effect, every style
    let mut config = renderer.post_process_config().clone();
    config.bloom_enabled = true;
    config.ssao_enabled = true;
    config.fog_enabled = true;
    config.fog_density = 0.02;
    config.volumetric_enabled = true;
    config.auto_exposure = true;
    config.fxaa = true;
    for name in renderer.styles().names() {
        config.styles.set_enabled(name, true);
    }
    // Pencil in light reads the style albedo
    config.styles.set_option("pencil", "tone", "light");
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(device);
    renderer.ensure_fxaa_resources(device);
    (renderer, world)
}

/// One frame as the player draws it: the renderer's parts, the host's
/// `UI` scope after them in the same encoder, the timer's resolve, one
/// submission.
fn frame(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut SceneRenderer,
    world: &FlintWorld,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
) {
    let particles = [flint_particles::ParticleInstance {
        pos_size: [0.0, 1.5, 0.0, 0.6],
        color: [1.0, 0.6, 0.2, 0.7],
        rotation_frame: [0.0, 0.0, 1.0, 1.0],
        vel_stretch: [0.0, 0.0, 0.0, 0.6],
    }];
    let particles = flint_particles::ParticleFrame::of(&[flint_particles::ParticleDraw {
        instances: &particles,
        blend_mode: flint_particles::ParticleBlendMode::Alpha,
        ..Default::default()
    }]);
    let lines = [flint_core::world_line::WorldLine {
        a: [-2.0, 0.1, 0.0],
        b: [2.0, 0.1, 0.0],
        color: [1.0, 1.0, 0.0, 1.0],
        thickness: 2.0,
    }];
    let mut inputs = FrameInputs {
        world_lines: &lines,
        ..Default::default()
    };
    inputs.features.give(&particles);

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    renderer.prepare(device, queue, world, &inputs);
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.encode_to(
        device,
        queue,
        &mut encoder,
        depth,
        &Camera::default(),
        color,
    );
    let ui = flint_render::gpu_labels::begin(renderer.gpu_timer_mut(), &mut encoder, "UI");
    flint_render::gpu_labels::end(renderer.gpu_timer_mut(), &mut encoder, ui);
    renderer.encode_gpu_timings(device, &mut encoder);
    queue.submit([encoder.finish()]);
    renderer.frame_submitted();
    let _ = flint_render::wait_for_gpu(device);
    if let Some(e) = pollster::block_on(scope.pop()) {
        panic!("validation error: {e}");
    }
}

/// Each pass the description lists, its own and its parts', by name and
/// whether the timer has a scope for it.
fn passes(d: &FrameDescription) -> Vec<(String, bool, bool)> {
    d.all_passes()
        .into_iter()
        .map(|p| (p.name.clone(), p.ran, p.timed))
        .collect()
}

// ── The tests ─────────────────────────────────────────────────────────

/// The fullest frame fits: no part is turned away, the scopes read back
/// are the description's timed passes and the host's `UI`, in order, and no
/// label is the frame's twice (F2, `--gpu-time`, the pass knobs and
/// RenderDoc each find a part by it).
#[test]
fn the_frame_with_every_feature_and_every_style_on_fits_max_scopes() {
    let (device, queue) = timing_or_skip!();
    let (mut renderer, world) = scene(&device, &queue);
    assert!(
        renderer.set_gpu_timing(&device, &queue, true),
        "the device can time"
    );
    let color = target(&device, FORMAT);
    let depth = target(&device, wgpu::TextureFormat::Depth32Float);

    // The styles build and the grass counts in the first frames
    for _ in 0..3 {
        frame(&device, &queue, &mut renderer, &world, &color, &depth);
    }
    renderer.gpu_timer_mut().unwrap().record(true);
    renderer.describe_next_frame();
    frame(&device, &queue, &mut renderer, &world, &color, &depth);
    let d = renderer
        .describe_frame(Some(&world), &FrameHost::default())
        .expect("the frame was described");
    let timer = renderer.gpu_timer_mut().unwrap();
    timer.flush(&device);
    let refused = timer.refused().to_vec();
    let recorded = timer
        .recorded()
        .last()
        .cloned()
        .expect("the frame came back");
    timer.record(false);

    let all = passes(&d);
    let timed: Vec<&str> = all
        .iter()
        .filter(|(_, _, timed)| *timed)
        .map(|(n, _, _)| n.as_str())
        .collect();
    let scopes: Vec<&str> = recorded.passes.iter().map(|p| p.label).collect();
    eprintln!(
        "{} of {MAX_SCOPES} scopes ({} to spare): {scopes:?}",
        scopes.len(),
        MAX_SCOPES as usize - scopes.len().min(MAX_SCOPES as usize),
    );
    eprintln!("every pass (name, ran, timed): {all:?}");

    assert!(
        refused.is_empty(),
        "the frame asked for more than {MAX_SCOPES} scopes: {refused:?} went untimed \
         (timed: {scopes:?})"
    );
    assert!(scopes.len() as u32 <= MAX_SCOPES);
    // Every scope came back, each a timed pass of the description, in its
    // order, and the host's UI last
    let mut expected: Vec<&str> = timed.clone();
    expected.push("UI");
    assert_eq!(
        scopes, expected,
        "the scopes read back aren't the timed passes"
    );
    let mut unique = scopes.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), scopes.len(), "a label twice in {scopes:?}");

    // The frame is the fullest: each part that can take a scope took one
    for part in [
        "Budget before shadows",
        "Grass",
        "Impostors",
        "Shadows",
        "Scene",
        "Budget after scene",
        "Fog veil",
        "Style mask",
        "Style albedo",
        "Selection mask",
        "SSAO",
        "Volumetric",
        "Bloom",
        flint_render::auto_exposure::LABEL,
        "FXAA",
        "Selection outline",
        "Budget over frame",
        "World lines",
    ] {
        assert!(timed.contains(&part), "{part} took no scope: {timed:?}");
    }
    // ...and each style that is on drew its part, named as its label
    // (`display_bloom`'s is `Display bloom`)
    let label = |s: &str| s.to_lowercase().replace('_', " ");
    for name in renderer.styles().names() {
        let ran = all
            .iter()
            .any(|(n, ran, timed)| *ran && *timed && label(n) == label(name));
        assert!(ran, "the {name} style took no scope: {all:?}");
    }
}

/// A part past the budget goes untimed and the timer says which:
/// [`MAX_SCOPES`] scopes are timed, the rest refused by label until the
/// next frame resolves.
#[test]
fn a_scope_past_the_budget_is_refused_by_name() {
    let (device, queue) = timing_or_skip!();
    let mut timer = GpuTimer::new(&device, &queue).expect("the device can time");
    let labels: Vec<&'static str> = (0..MAX_SCOPES + 2)
        .map(|i| &*Box::leak(format!("part {i}").into_boxed_str()))
        .collect();
    let mut encoder = device.create_command_encoder(&Default::default());
    let timed: Vec<bool> = labels
        .iter()
        .map(|label| {
            let scope = timer.begin(&mut encoder, label);
            timer.end(&mut encoder, scope);
            scope.is_timed()
        })
        .collect();
    assert_eq!(timed.iter().filter(|t| **t).count() as u32, MAX_SCOPES);
    assert!(timer.refused().is_empty(), "said before the frame ended");
    timer.resolve_into(&device, &mut encoder);
    queue.submit([encoder.finish()]);
    timer.start_readback();
    assert_eq!(timer.refused(), &labels[MAX_SCOPES as usize..]);

    // The next frame, within the budget, refuses none
    let mut encoder = device.create_command_encoder(&Default::default());
    let scope = timer.begin(&mut encoder, "alone");
    timer.end(&mut encoder, scope);
    timer.resolve_into(&device, &mut encoder);
    queue.submit([encoder.finish()]);
    timer.start_readback();
    assert!(timer.refused().is_empty());
    timer.flush(&device);
}
