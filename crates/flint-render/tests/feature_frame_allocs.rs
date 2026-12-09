//! What a render feature on the seam costs a steady frame (#1786): heap
//! allocations, and the GPU calls the web pays one JS call each for.
//!
//! The seam's own share is held at nothing: a toy kind whose feature
//! allocates nothing itself pushes three blended items, and a steady frame
//! that hands them over as a run, in the scene pass (`draw_kind`), the fog
//! veil (`draw_runs`) and the wireframe view's lines, allocates exactly what
//! one with no items does. The particles package's feature, eight additive
//! sparks, is printed beside it: the figure #1786 compared with the binary
//! from before particles were a feature (#1738). Its own binary, since the
//! counting allocator is the process's. Needs a GPU adapter; without one it
//! prints a note and passes.
#![allow(clippy::disallowed_methods)] // the test's own targets, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

use flint_ecs::FlintWorld;
use flint_particles::{ParticleBlendMode, ParticleDraw, ParticleFrame, ParticleInstance};
use flint_render::feature::*;
use flint_render::{Camera, DebugMode, FrameInputs, RendererConfig, SceneRenderer};

struct Counting;
static ALLOCS: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call goes straight to `System`; the counter is an atomic.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

const SIZE: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

fn spawn(world: &mut FlintWorld, name: &str, text: &str) {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
}

/// A box, a pane of glass and a sun: the shadow, scene and post passes all
/// run, and under fog the fog veil, with or without a feature's items.
fn world() -> FlintWorld {
    let mut world = FlintWorld::new();
    spawn(
        &mut world,
        "crate",
        "[transform]\nposition = [0, 0.5, 0]\n[bounds]\nmin = [-0.5, -0.5, -0.5]\nmax = [0.5, 0.5, 0.5]",
    );
    spawn(
        &mut world,
        "glass",
        "[transform]\nposition = [0, 1, 1.5]\n[bounds]\nmin = [-1, -0.5, -0.05]\nmax = [1, 0.5, 0.05]\n[material]\nopacity = 0.4",
    );
    spawn(
        &mut world,
        "sun",
        "[light]\ntype = \"directional\"\ndirection = [0.3, 1, 0.2]\nintensity = 2.0",
    );
    world
}

/// Eight sparks in a row in front of the crate.
fn sparks() -> Vec<ParticleInstance> {
    (0..8)
        .map(|i| ParticleInstance {
            pos_size: [i as f32 * 0.4 - 1.6, 1.5, 1.0, 0.4],
            color: [1.0, 0.5, 0.2, 0.8],
            rotation_frame: [0.0, 0.0, 1.0, 1.0],
            vel_stretch: [0.0, 0.0, 0.0, 0.4],
        })
        .collect()
}

/// What the frame draws beyond the crate and the sun.
#[derive(Clone, Copy, Debug)]
enum Drawn {
    /// The particles' feature, with its sparks or none.
    Particles(bool),
    /// The toy kind, with its three items or none.
    Dust(bool),
}

/// One configuration's steady frame.
#[derive(Debug, PartialEq, Eq)]
struct Steady {
    /// The fewest allocations any of 40 frames made, after 20 to warm
    /// every cache.
    allocations: u64,
    /// The last frame's GPU objects created and buffer writes.
    created: u64,
    writes: u64,
}

fn steady(lease: &shared_gpu::Lease, drawn: Drawn, fog: bool, debug: DebugMode) -> Steady {
    let (device, queue) = (&lease.gpu.device, &lease.gpu.queue);
    let target = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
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
            usage,
            view_formats: &[],
        })
    };
    let attach = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let color = target(FORMAT, attach).create_view(&Default::default());
    let depth = target(
        wgpu::TextureFormat::Depth32Float,
        attach | wgpu::TextureUsages::TEXTURE_BINDING,
    )
    .create_view(&Default::default());
    let features: Vec<Box<dyn RenderFeature>> = match drawn {
        Drawn::Particles(_) => vec![Box::new(flint_particles::render::ParticlesFeature::new())],
        Drawn::Dust(on) => vec![Box::new(Dust { on })],
    };
    let mut renderer = SceneRenderer::new_headless(
        device,
        queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig {
            features,
            ..Default::default()
        },
    );
    if fog {
        let mut config = renderer.post_process_config().clone();
        config.fog_enabled = true;
        config.fog_density = 0.09;
        config.fog_start = 1.0;
        renderer.set_post_process_config(config);
    }
    renderer.set_debug_mode(debug);
    let world = world();
    let instances = sparks();
    let sparks = ParticleFrame::of(&[ParticleDraw {
        instances: &instances,
        blend_mode: ParticleBlendMode::Additive,
        ..Default::default()
    }]);
    let mut fewest = u64::MAX;
    for frame in 0..60 {
        let before = ALLOCS.load(Ordering::Relaxed);
        let mut inputs = FrameInputs::default();
        if let Drawn::Particles(true) = drawn {
            inputs.features.give(&sparks);
        }
        renderer.prepare(device, queue, &world, &inputs);
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.encode_to(
            device,
            queue,
            &mut encoder,
            &depth,
            &Camera::default(),
            &color,
        );
        queue.submit([encoder.finish()]);
        renderer.frame_submitted();
        let _ = flint_render::wait_for_gpu(device);
        let made = ALLOCS.load(Ordering::Relaxed) - before;
        if frame >= 20 {
            fewest = fewest.min(made);
        }
    }
    let calls = renderer.frame_gpu_calls();
    Steady {
        allocations: fewest,
        created: calls.created(),
        writes: calls.writes,
    }
}

#[test]
fn a_steady_frame_hands_a_features_items_over_without_allocating() {
    // Alone: the counts are the process's, so no other test may draw meanwhile
    let Some(lease) = shared_gpu::lease_alone() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    // No debug groups, as on the web: a group's label is wgpu's to copy,
    // the same for a feature's kind as for the core's layers
    flint_render::gpu_labels::set_level(flint_render::gpu_labels::GpuLabels::Off);
    let mut problems = Vec::new();
    for (fog, debug) in [
        (false, DebugMode::default()),
        (true, DebugMode::default()),
        (false, DebugMode::WireframeOnly),
    ] {
        let none = steady(&lease, Drawn::Dust(false), fog, debug);
        let dust = steady(&lease, Drawn::Dust(true), fog, debug);
        println!("fog {fog}, {debug:?}: a kind with no items {none:?}");
        println!("fog {fog}, {debug:?}: three items of it {dust:?}");
        if dust.allocations != none.allocations {
            problems.push(format!(
                "fog {fog}, {debug:?}: {} allocations with the items, {} without",
                dust.allocations, none.allocations
            ));
        }
        if debug == DebugMode::default() {
            let idle = steady(&lease, Drawn::Particles(false), fog, debug);
            let drawn = steady(&lease, Drawn::Particles(true), fog, debug);
            println!("fog {fog}: particles idle {idle:?}");
            println!("fog {fog}: eight sparks {drawn:?}");
        }
    }
    assert!(
        problems.is_empty(),
        "the seam allocates to hand a feature its items: {problems:#?}"
    );
}

/// A kind that draws nothing and allocates nothing: three blended items a
/// frame when on, its coverage and its lines its own, so the scene pass,
/// the fog veil and the wireframe views each hand it a run.
struct Dust {
    on: bool,
}

static KINDS: [KindAnswers; 1] = [KindAnswers {
    name: "Dust",
    band: Band::Blended(40),
    sort: Sort::Kept,
    cull: Cull::Never,
    blend: Blends::Blended,
    shadow: Redraw::None,
    geometry: Redraw::None,
    albedo: false,
    coverage: Coverage::Own,
    styled: false,
    selectable: false,
    wooze: false,
    wireframe: Lines::Own,
}];

impl RenderFeature for Dust {
    fn name(&self) -> &'static str {
        "dust"
    }
    fn kinds(&self) -> &'static [KindAnswers] {
        &KINDS
    }
    fn places(&self) -> &'static [PlaceAt] {
        &[]
    }
    fn build_pipelines(&mut self, _: &PipelineCx<'_>) {}
    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }
    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}
    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {}
    fn prepare(&mut self, cx: &mut PrepareCx<'_>, _: &FlintWorld, _: &FeatureInputs<'_>) {
        if !self.on {
            return;
        }
        for index in 0..3 {
            cx.push(
                KindId(0),
                FeatureItem {
                    entity: None,
                    blend: Blend::Alpha,
                    casts_shadow: false,
                    index,
                    mesh: None,
                    bounds: None,
                    triangles: 2,
                    soft_edge: false,
                    lod: None,
                    pipeline: "",
                    instances: 1,
                },
            );
        }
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
    fn camera(&mut self, _: &CameraCx<'_>) {}
    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}
    fn draw(&self, _: Place, _: &mut PassCx<'_, '_>) {}
    fn records(&self, _: Place) -> Records {
        Records::Yes
    }
    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        false
    }
    fn grab(&self, _: &mut EncodeCx<'_>) {}
    fn draws_at(&self, _: Place) -> bool {
        false
    }
    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        Vec::new()
    }

    fn texture_bytes(&self) -> u64 {
        0
    }
    fn listed(&self, _: Place, _: &mut dyn FnMut(Listed)) -> bool {
        false
    }
    fn draw_items(&self, _: PassKind, _: &mut PassCx<'_, '_>, items: &[&FeatureDraw]) {
        assert_eq!(items.len(), 3, "a run is the kind's three items");
    }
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
