//! The render-feature seam (ADR 0141, #1736), held by a toy feature that
//! uses every point the seam has: two draw kinds (an opaque slab that casts
//! a shadow, is styled and selectable, and a blended pane that draws its
//! own coverage into both veils), its own WGSL composed from the core's
//! prelude, an input lent by type, every place in the frame, a knob, a
//! capture section, and its input as a section of a capture (#1737). No feature of the engine is on the seam yet; this is
//! what the first move (#1738) lands on.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_render::feature::*;
use flint_render::frame_capture::FrameDescription;
use flint_render::gpu_counts::CountedDevice;
use flint_render::view_composer::{ComposeCx, LayOutCx, View, ViewComposer, ViewSceneCx};
use flint_render::{
    Camera, DebugMode, FrameHost, FrameInputs, QualitySettings, RendererConfig, SceneRenderer,
    TrustedShader,
};
use std::sync::Arc;

/// The kernel's styles and ASCII, the per-entity style these tests draw
/// the mask with, the ascii package's since #1982, as a host that lists
/// the package registers it.
fn ascii_styles() -> flint_render::stylize::StyleRegistry {
    let mut styles = flint_render::stylize::StyleRegistry::new();
    styles
        .register_from(flint_ascii::PACKAGE_NAME, &flint_ascii::STYLE)
        .unwrap();
    styles
}

const SIZE: u32 = 96;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

// ── The toy ───────────────────────────────────────────────────────────

/// What a host lends the toy each frame: without it the toy is off.
struct ToyInput {
    tint: [f32; 4],
}

const SLAB: KindId = KindId(0);
const PANE: KindId = KindId(1);

static KINDS: [KindAnswers; 2] = [
    KindAnswers {
        name: "toy slab",
        band: Band::Opaque(50),
        sort: Sort::Kept,
        cull: Cull::Bounds,
        blend: Blends::Opaque,
        shadow: Redraw::AsMesh,
        geometry: Redraw::AsMesh,
        albedo: false,
        coverage: Coverage::None,
        styled: true,
        selectable: true,
        wooze: false,
        // Its lines are its own (#1740): the wireframe views hand it a run
        wireframe: Lines::Own,
    },
    KindAnswers {
        name: "toy pane",
        band: Band::Blended(40),
        sort: Sort::BackToFront,
        cull: Cull::Bounds,
        blend: Blends::Blended,
        shadow: Redraw::None,
        geometry: Redraw::None,
        albedo: false,
        coverage: Coverage::Own,
        styled: false,
        selectable: false,
        wooze: false,
        wireframe: Lines::None,
    },
];

static PLACES: [PlaceAt; 5] = [
    PlaceAt {
        place: Place::BeforeShadows,
        label: "Toy before shadows",
    },
    PlaceAt {
        place: Place::InShadows,
        label: "Toy shadows",
    },
    PlaceAt {
        place: Place::Scene(Band::Ground(30)),
        label: "Toy ground",
    },
    PlaceAt {
        place: Place::AfterScene,
        label: "Toy after scene",
    },
    PlaceAt {
        place: Place::OverFrame,
        label: "Toy over frame",
    },
];

static KNOBS: [Knob; 2] = [
    Knob {
        key: "casts",
        label: "Casts a shadow",
        kind: KnobKind::Bool,
        range: (0.0, 1.0),
        quality: false,
        help: "whether the slab casts",
    },
    Knob {
        key: "glow",
        label: "Glow",
        kind: KnobKind::F32,
        range: (0.0, 4.0),
        // `toy.glow` in every quality reader (#1783)
        quality: true,
        help: "how bright the slab is",
    },
];

/// The toy's own WGSL, over the core's vertex side and lights. Its veils
/// are the core's stages (`wgsl::COVERAGE`, #1914) over its one answer: the
/// pane covers half of what's behind it.
const TOY_WGSL: &str = r#"
struct Toy {
    tint: vec4<f32>,
    glow: vec4<f32>,
};
@group(1) @binding(0)
var<uniform> toy: Toy;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) normal: vec3<f32>,
};

@vertex
fn vs(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
) -> VertexOutput {
    var out: VertexOutput;
    out.clip_position = clip_of(world_of(vec4<f32>(position, 1.0)));
    out.normal = world_normal_of(normal);
    return out;
}

@fragment
fn fs_slab(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    let sun = lights.directional_lights[0];
    let lit = 0.35 + 0.65 * max(dot(n, normalize(sun.direction)), 0.0);
    return vec4<f32>(toy.tint.rgb * lit * toy.glow.x, 1.0);
}

@fragment
fn fs_pane(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(toy.tint.bgr, 0.5);
}

fn coverage_of(in: VertexOutput) -> f32 {
    return 0.5;
}

fn light_coverage_of(in: VertexOutput) -> f32 {
    return 0.5;
}
"#;

struct ToyPipelines {
    slab: wgpu::RenderPipeline,
    pane: wgpu::RenderPipeline,
    fog_veil: wgpu::RenderPipeline,
    style_veil: wgpu::RenderPipeline,
}

/// One of the toy's meshes, as the passes that redraw it see it.
struct ToyMesh {
    mesh: MeshRef,
    transform: wgpu::Buffer,
    bounds: Aabb,
}

/// What the toy was asked, frame by frame, for the tests to read.
#[derive(Default, Debug)]
struct Log {
    /// The sample count of each `build_pipelines`.
    builds: Vec<u32>,
    /// Each place recorded at this frame, in order.
    places: Vec<String>,
    /// Each `draw_items` this frame: the pass, how many items.
    runs: Vec<(PassKind, usize)>,
    binds: usize,
    submitted: usize,
    /// The view each `camera` drew through: 0 the renderer's own, else a
    /// comic panel's (`new_view`'s number).
    cameras: Vec<u32>,
}

struct Toy {
    pipelines: Option<ToyPipelines>,
    uniform: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    meshes: Vec<ToyMesh>,
    tint: [f32; 4],
    glow: f32,
    casts: bool,
    /// Its size-keyed state, as the ocean's grab is: here only a number,
    /// 0 for the renderer's own view, swapped with each comic panel's.
    view: u32,
    views_made: std::sync::atomic::AtomicU32,
    log: std::sync::Mutex<Log>,
}

fn toy(_: &FeatureCx) -> Box<dyn RenderFeature> {
    Box::new(Toy {
        pipelines: None,
        uniform: None,
        meshes: Vec::new(),
        tint: [0.0; 4],
        glow: 1.0,
        casts: true,
        view: 0,
        views_made: Default::default(),
        log: Default::default(),
    })
}

/// A flat, double-sided square of half-width `half` around `centre`.
fn square_at(centre: [f32; 3], half: f32) -> (Vec<flint_render::Vertex>, Vec<u32>) {
    let v = |x: f32, z: f32| flint_render::Vertex {
        position: [centre[0] + x, centre[1], centre[2] + z],
        normal: [0.0, 1.0, 0.0],
        color: [1.0; 4],
        uv: [0.0, 0.0],
    };
    let vertices = vec![
        v(-half, -half),
        v(-half, half),
        v(half, half),
        v(half, -half),
    ];
    (vertices, vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2])
}

impl Toy {
    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().unwrap()
    }

    fn pipeline(&self, pass: PassKind, kind: KindId) -> &wgpu::RenderPipeline {
        let p = self.pipelines.as_ref().expect("built");
        match (pass, kind) {
            (PassKind::Scene, SLAB) => &p.slab,
            (PassKind::Scene, _) => &p.pane,
            (PassKind::FogVeil, _) => &p.fog_veil,
            (PassKind::StyleVeil, _) => &p.style_veil,
            // Its lines are logged, not drawn (`draw_items`)
            (PassKind::Wireframe { .. }, _) => &p.slab,
        }
    }
}

impl RenderFeature for Toy {
    fn name(&self) -> &'static str {
        "toy"
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &KINDS
    }

    fn places(&self) -> &'static [PlaceAt] {
        &PLACES
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        self.log().builds.push(cx.samples);
        let device = cx.device;
        let source = flint_render::wgsl::compose(&[
            flint_render::wgsl::LIGHTS,
            flint_render::wgsl::LIGHT_BINDINGS,
            flint_render::wgsl::MESH_VERTEX,
            flint_render::wgsl::FOG_VEIL,
            flint_render::wgsl::COVERAGE,
            TOY_WGSL,
        ]);
        let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Toy feature"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let own = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Toy uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Toy"),
            bind_group_layouts: &[
                Some(cx.layouts.transform),
                Some(&own),
                Some(cx.layouts.lights),
            ],
            immediate_size: 0,
        });
        let make = |fs: &str, target: wgpu::ColorTargetState, depth, samples| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    targets: &[Some(target)],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: Some(depth),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let scene = |blend| wgpu::ColorTargetState {
            format: cx.format,
            blend,
            write_mask: wgpu::ColorWrites::ALL,
        };
        self.pipelines = Some(ToyPipelines {
            slab: make("fs_slab", scene(None), cx.scene_depth(true), cx.samples),
            pane: make(
                "fs_pane",
                scene(Some(wgpu::BlendState::ALPHA_BLENDING)),
                cx.scene_depth(false),
                cx.samples,
            ),
            fog_veil: make("fs_fog_veil", targets::fog_veil(), targets::depth(false), 1),
            style_veil: make("fs_veil", targets::style_veil(), targets::depth(false), 1),
        });
        // The uniform and the meshes are made once: they hold no sample count
        if self.uniform.is_none() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Toy uniform"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Toy uniform"),
                layout: &own,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            self.uniform = Some((buffer, bind));
            for (centre, half) in [([0.0, 2.0, 0.0], 1.2), ([2.5, 3.0, 2.5], 1.0)] {
                let (vertices, indices) = square_at(centre, half);
                let vertex = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                    label: Some("Toy vertices"),
                    contents: bytemuck::cast_slice(&vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let index = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                    label: Some("Toy indices"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                let transform = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Toy transform"),
                    size: 256,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let transform_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Toy transform"),
                    layout: cx.layouts.transform,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: transform.as_entire_binding(),
                    }],
                });
                let identity = TransformUniforms::new().model;
                self.meshes.push(ToyMesh {
                    mesh: MeshRef {
                        vertex: Arc::new(vertex),
                        vertex_offset: 0,
                        index: Arc::new(index),
                        index_count: indices.len() as u32,
                        model: identity,
                        transform: Arc::new(transform_bind),
                        material: None,
                        double_sided: true,
                        bones: None,
                        shadow_bones: None,
                        kept: None,
                    },
                    transform,
                    bounds: (
                        [centre[0] - half, centre[1] - 0.01, centre[2] - half],
                        [centre[0] + half, centre[1] + 0.01, centre[2] + half],
                    ),
                });
            }
        }
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        let n = 1 + self
            .views_made
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(Box::new(n))
    }

    fn swap_view(&mut self, view: &mut Box<dyn std::any::Any + Send>) {
        if let Some(n) = view.downcast_mut::<u32>() {
            std::mem::swap(&mut self.view, n);
        }
    }

    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        self.log().binds += 1;
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, world: &FlintWorld, inputs: &FeatureInputs<'_>) {
        {
            let mut log = self.log();
            log.places.clear();
            log.runs.clear();
            log.cameras.clear();
        }
        // No input: off for the frame
        let Some(input) = inputs.get::<ToyInput>() else {
            return;
        };
        self.tint = input.tint;
        if let Some((buffer, _)) = &self.uniform {
            let words: [f32; 8] = [
                self.tint[0],
                self.tint[1],
                self.tint[2],
                self.tint[3],
                self.glow,
                0.0,
                0.0,
                0.0,
            ];
            cx.queue
                .write_buffer(buffer, 0, bytemuck::cast_slice(&words));
        }
        for (i, (kind, name, blend)) in [
            (SLAB, "toy_slab", Blend::Opaque),
            (PANE, "toy_pane", Blend::Alpha),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(m) = self.meshes.get(i) else {
                continue;
            };
            cx.push(
                kind,
                FeatureItem {
                    entity: world.get_id(name),
                    blend,
                    casts_shadow: self.casts,
                    index: i as u32,
                    mesh: Some(m.mesh.clone()),
                    bounds: Some(m.bounds),
                    triangles: 0,
                    pipeline: "",
                    instances: 1,
                    soft_edge: false,
                    lod: None,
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

    fn camera(&mut self, cx: &CameraCx<'_>) {
        let view = self.view;
        self.log().cameras.push(view);
        for m in &self.meshes {
            let mut t = TransformUniforms::new();
            t.view_proj = cx.view_proj;
            t.camera_pos = cx.camera_pos;
            cx.queue
                .write_buffer(&m.transform, 0, bytemuck::bytes_of(&t));
        }
    }

    fn encode(&mut self, place: Place, cx: &mut EncodeCx<'_>) {
        let had = match place {
            Place::OverFrame => cx.target.is_some() && cx.depth.is_some(),
            Place::AfterScene => cx.depth.is_some(),
            _ => true,
        };
        self.log().places.push(format!("{place:?} {had}"));
    }

    fn draw(&self, place: Place, cx: &mut PassCx<'_, '_>) {
        let layer = cx.shadow_layer.map_or(String::new(), |l| format!(" {l}"));
        self.log().places.push(format!("{place:?}{layer}"));
    }

    fn records(&self, _: Place) -> Records {
        Records::Yes
    }

    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        true
    }

    fn grab(&self, _: &mut EncodeCx<'_>) {
        self.log().places.push("Grab".into());
    }

    /// It draws at each of its in-pass places every frame
    fn draws_at(&self, _: Place) -> bool {
        true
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

    fn draw_items(&self, pass: PassKind, cx: &mut PassCx<'_, '_>, items: &[&FeatureDraw]) {
        self.log().runs.push((pass, items.len()));
        let Some((_, uniform)) = &self.uniform else {
            return;
        };
        if let PassKind::Wireframe { .. } = pass {
            return;
        }
        for item in items {
            let Some(m) = &item.mesh else { continue };
            if !cx.set_pipeline(self.pipeline(pass, item.kind)) {
                continue;
            }
            cx.pass.set_bind_group(0, &*m.transform, &[]);
            cx.pass.set_bind_group(1, uniform, &[]);
            cx.pass.set_bind_group(2, cx.lights, &[]);
            cx.pass.set_vertex_buffer(0, m.vertex.slice(..));
            cx.pass
                .set_index_buffer(m.index.slice(..), wgpu::IndexFormat::Uint32);
            cx.pass.draw_indexed(0..m.index_count, 0, 0..1);
        }
    }

    fn submitted(&mut self) {
        self.log().submitted += 1;
    }

    fn capture(&self, _: &mut CaptureCx<'_>) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "tint": self.tint, "glow": self.glow }))
    }

    fn restore(
        &mut self,
        _: &mut RestoreCx<'_>,
        section: RestoreSection<'_>,
        _: &InputFiles,
    ) -> Vec<String> {
        if let RestoreSection::Written(section) = section {
            if let Some(glow) = section.get("glow").and_then(|g| g.as_f64()) {
                self.glow = glow as f32;
            }
        }
        Vec::new()
    }

    fn fresh_only(&self, _: &FlintWorld) -> Vec<String> {
        Vec::new()
    }

    fn capture_input(
        &self,
        inputs: &FeatureInputs<'_>,
        _: &FlintWorld,
        files: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        let input = inputs.get::<ToyInput>()?;
        // Its tint as bytes too, a file of its own under replay/toy/ (#1738)
        files.put("tint.bin", bytemuck::cast_slice(&input.tint).to_vec());
        Some(serde_json::json!({ "tint": input.tint }))
    }

    fn restore_input(
        &self,
        section: InputSection<'_>,
        _: &FlintWorld,
        files: &InputFiles,
    ) -> Option<OwnedInput> {
        let tint = match section {
            // From its file, which a replay read back by its name: the
            // section says the same, for the description
            InputSection::Written(_) => {
                let bytes = files.get("tint.bin")?;
                let floats: &[f32] = bytemuck::try_cast_slice(bytes).ok()?;
                floats.try_into().ok()?
            }
            // The toy stands in for a feature that moved out of a core
            // field, as the ocean will move out of `ocean_tint` (#1741): a
            // capture from before sections holds its tint there
            InputSection::Legacy(inputs) => {
                let t = inputs.frame.ocean_tint.as_ref()?;
                [t.deep[0], t.deep[1], t.deep[2], t.amount]
            }
        };
        Some(Box::new(ToyInput { tint }))
    }

    fn knobs(&self) -> &'static [Knob] {
        &KNOBS
    }

    fn knob_mut(&mut self, key: &str) -> Option<KnobMut<'_>> {
        match key {
            "casts" => Some(KnobMut::Bool(&mut self.casts)),
            "glow" => Some(KnobMut::F32(&mut self.glow)),
            _ => None,
        }
    }

    fn models(&self) -> Option<&dyn flint_render::feature::FeatureModels> {
        None
    }

    fn models_mut(&mut self) -> Option<&mut dyn flint_render::feature::FeatureModels> {
        None
    }
}

// ── The harness ───────────────────────────────────────────────────────

struct Gpu {
    device: &'static wgpu::Device,
    queue: &'static wgpu::Queue,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    _lease: shared_gpu::Lease,
}

fn gpu() -> Option<Gpu> {
    let lease = shared_gpu::lease()?;
    let shared = lease.gpu;
    let target = |format, usage| {
        shared.device.create_texture(&wgpu::TextureDescriptor {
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
    let color = target(FORMAT, attach | wgpu::TextureUsages::COPY_SRC);
    let depth = target(
        wgpu::TextureFormat::Depth32Float,
        attach | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    Some(Gpu {
        color_view: color.create_view(&Default::default()),
        depth_view: depth.create_view(&Default::default()),
        color,
        device: &shared.device,
        queue: &shared.queue,
        _lease: lease,
    })
}

macro_rules! gpu_or_skip {
    () => {
        match gpu() {
            Some(g) => g,
            None => {
                flint_render::gpu_select::skip_without_gpu("no GPU adapter");
                return;
            }
        }
    };
}

fn spawn(world: &mut FlintWorld, name: &str, text: &str) {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
}

/// A grey ground with a sun over it, and the toy's two entities (which
/// draw nothing of the core's).
fn world() -> FlintWorld {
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
    spawn(&mut world, "toy_slab", "[transform]\nposition = [0, 0, 0]");
    spawn(&mut world, "toy_pane", "[transform]\nposition = [0, 0, 0]");
    world
}

impl Gpu {
    /// A renderer with `features` made, the ground loaded and the scene
    /// bound.
    fn renderer(&self, world: &FlintWorld, features: &[MakeFeature]) -> SceneRenderer {
        self.composed(world, features, None)
    }

    /// [`renderer`](Self::renderer) with a view composer (ADR 0141 section
    /// 13).
    fn composed(
        &self,
        world: &FlintWorld,
        features: &[MakeFeature],
        composer: Option<Box<dyn ViewComposer>>,
    ) -> SceneRenderer {
        let cx = FeatureCx { host: "test" };
        let mut renderer = SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig {
                features: features.iter().map(|make| make(&cx)).collect(),
                composer,
                styles: Some(ascii_styles()),
                ..Default::default()
            },
        );
        let (vertices, indices) = square_at([0.0, 0.0, 0.0], 6.0);
        renderer.load_procedural_mesh(
            self.device,
            "ground",
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored("ground"),
        );
        let binding = flint_render::SceneBinding::over(
            flint_core::project::AssetScope::for_scene(std::path::Path::new("scene.scene.toml")),
            &ascii_styles(),
        );
        renderer.bind_scene(self.device, self.queue, world, &binding);
        renderer
    }

    /// One frame, the toy's input lent when `tint` is given, inside a
    /// validation error scope, then read back.
    fn frame(
        &self,
        renderer: &mut SceneRenderer,
        world: &FlintWorld,
        tint: Option<[f32; 4]>,
    ) -> Vec<u8> {
        let input = tint.map(|tint| ToyInput { tint });
        let mut inputs = FrameInputs::default();
        if let Some(input) = &input {
            inputs.features.give(input);
        }
        self.frame_with(renderer, world, &inputs)
    }

    /// One frame of `inputs`, as [`frame`](Self::frame).
    fn frame_with(
        &self,
        renderer: &mut SceneRenderer,
        world: &FlintWorld,
        inputs: &FrameInputs<'_>,
    ) -> Vec<u8> {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        renderer.prepare(self.device, self.queue, world, inputs);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        renderer.encode_to(
            self.device,
            self.queue,
            &mut encoder,
            &self.depth_view,
            &Camera::default(),
            &self.color_view,
        );
        self.queue.submit([encoder.finish()]);
        renderer.frame_submitted();
        let pixels = self.pixels();
        if let Some(e) = pollster::block_on(scope.pop()) {
            panic!("validation error at {:?}: {e}", renderer.quality());
        }
        pixels
    }

    fn pixels(&self) -> Vec<u8> {
        let row = (SIZE * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * SIZE) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.unwrap());
        let _ = flint_render::wait_for_gpu(self.device);
        let data = buffer
            .slice(..)
            .get_mapped_range()
            .expect("mapped buffer range");
        (0..SIZE as usize)
            .flat_map(|y| {
                let start = y * row as usize;
                data[start..start + SIZE as usize * 4].to_vec()
            })
            .collect()
    }

    /// One frame described.
    fn describe(
        &self,
        renderer: &mut SceneRenderer,
        world: &FlintWorld,
        tint: Option<[f32; 4]>,
    ) -> FrameDescription {
        renderer.describe_next_frame();
        self.frame(renderer, world, tint);
        renderer
            .describe_frame(Some(world), &FrameHost::default())
            .expect("the frame was described")
    }
}

/// Keep a frame where the test binary's scratch folder is, to look at.
fn keep(name: &str, frame: &[u8]) {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("feature_seam");
    let _ = std::fs::create_dir_all(&dir);
    let _ = image::save_buffer(
        dir.join(format!("{name}.png")),
        frame,
        SIZE,
        SIZE,
        image::ColorType::Rgba8,
    );
}

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count()
}

/// Pixels whose red runs over their green and blue by `by`: the toy's tint.
fn reddish(pixels: &[u8], by: u8) -> usize {
    pixels
        .chunks(4)
        .filter(|p| p[0] > p[1].saturating_add(by) && p[0] > p[2].saturating_add(by))
        .count()
}

/// A pass's draws, by entity and pipeline name.
fn draws_of(d: &FrameDescription, pass: &str) -> Vec<(String, String)> {
    let p = d
        .pass(pass)
        .unwrap_or_else(|| panic!("no {pass} pass in {:?}", d.passes));
    p.draws
        .iter()
        .map(|dr| (dr.entity.clone().unwrap_or_default(), dr.pipeline.clone()))
        .collect()
}

fn has(draws: &[(String, String)], entity: &str, pipeline: &str) -> bool {
    draws.iter().any(|(e, p)| e == entity && p == pipeline)
}

const RED: [f32; 4] = [4.0, 0.2, 0.1, 1.0];

// ── The tests ─────────────────────────────────────────────────────────

/// With its input absent the toy pushes nothing, and the frame is the
/// kernel's byte for byte: the kinds and places in the order change no
/// draw. With its input it draws, and in its tint.
#[test]
fn a_feature_off_draws_the_kernels_frame_and_on_draws_its_own() {
    let gpu = gpu_or_skip!();
    let world = world();
    let mut kernel = gpu.renderer(&world, &[]);
    let mut with_toy = gpu.renderer(&world, &[toy]);
    gpu.frame(&mut kernel, &world, None);
    gpu.frame(&mut with_toy, &world, None);
    let plain = gpu.frame(&mut kernel, &world, None);
    let off = gpu.frame(&mut with_toy, &world, None);
    assert_eq!(
        differing(&plain, &off),
        0,
        "a feature with no input moved pixels"
    );
    assert!(with_toy.feature::<Toy>().unwrap().log().runs.is_empty());

    let on = gpu.frame(&mut with_toy, &world, Some(RED));
    keep("kernel", &plain);
    keep("toy_off", &off);
    keep("toy_on", &on);
    assert!(
        reddish(&on, 40) > reddish(&plain, 40) + 50,
        "the slab didn't draw in its tint: {} red pixels against {}",
        reddish(&on, 40),
        reddish(&plain, 40)
    );
    let runs = with_toy.feature::<Toy>().unwrap().log().runs.clone();
    assert!(runs.contains(&(PassKind::Scene, 1)), "{runs:?}");
    // The input is the frame's: the next frame without it draws none
    let again = gpu.frame(&mut with_toy, &world, None);
    assert_eq!(differing(&plain, &again), 0, "the toy lingered a frame");
}

/// Every pass the toy's kinds answer for draws them: the scene at their
/// bands, the shadow layers (the slab as a mesh), the style mask and the
/// selection (the slab as a mesh, by its entity), the fog veil and the
/// style veil (the pane, through the toy's own stages), each listed in the
/// frame's description; and every place records, once a frame, in the
/// frame's order.
#[test]
fn every_pass_asks_the_toys_kinds_and_every_place_records() {
    let gpu = gpu_or_skip!();
    let mut world = world();
    let slab = world.get_id("toy_slab").unwrap();
    flint_render::entity_style::set_entity_style(&mut world, &ascii_styles(), slab, "ascii")
        .unwrap();
    let mut renderer = gpu.renderer(&world, &[toy]);
    let mut config = renderer.post_process_config().clone();
    config.fog_enabled = true;
    config.fog_density = 0.05;
    renderer.set_post_process_config(config);
    renderer.set_selected_entity(Some(slab));
    gpu.frame(&mut renderer, &world, Some(RED));
    let d = gpu.describe(&mut renderer, &world, Some(RED));

    let scene = draws_of(&d, "Scene");
    assert!(has(&scene, "toy_slab", "toy slab"), "{scene:?}");
    assert!(has(&scene, "toy_pane", "toy pane"), "{scene:?}");
    // In its band: the slab after the ground (Opaque 50), the pane last (Blended 40)
    let at = |e: &str| scene.iter().position(|(x, _)| x == e).unwrap();
    assert!(at("ground") < at("toy_slab") && at("toy_slab") < at("toy_pane"));
    let casters = draws_of(&d, "Shadow cascade 0");
    assert!(
        has(&casters, "toy_slab", "shadow double-sided"),
        "{casters:?}"
    );
    assert!(!casters.iter().any(|(e, _)| e == "toy_pane"));
    assert!(has(&draws_of(&d, "Style mask"), "toy_slab", "style mask"));
    assert!(has(
        &draws_of(&d, "Selection mask"),
        "toy_slab",
        "selection mask"
    ));
    assert!(has(&draws_of(&d, "Fog veil"), "toy_pane", "toy pane"));

    let log = renderer.feature::<Toy>().unwrap().log();
    for pass in [PassKind::Scene, PassKind::FogVeil, PassKind::StyleVeil] {
        assert!(
            log.runs.iter().any(|(p, n)| *p == pass && *n == 1),
            "no {pass:?} run: {:?}",
            log.runs
        );
    }
    // Each place once a frame (the shadow place once a layer drawn), in order
    let places: Vec<&str> = log.places.iter().map(String::as_str).collect();
    assert_eq!(places.first(), Some(&"BeforeShadows true"), "{places:?}");
    let i = |p: &str| places.iter().position(|x| *x == p).unwrap_or(usize::MAX);
    assert!(i("InShadows 0") < i("Scene(Ground(30))"), "{places:?}");
    assert!(i("Scene(Ground(30))") < i("AfterScene true"), "{places:?}");
    assert_eq!(places.last(), Some(&"OverFrame true"), "{places:?}");
    assert_eq!(log.binds, 1);
    assert!(log.submitted >= 2);
    drop(log);

    // The description names each place's part, in the frame's order
    let names: Vec<String> = d.all_passes().into_iter().map(|p| p.name.clone()).collect();
    let n = |p: &str| {
        names
            .iter()
            .position(|x| x == p)
            .unwrap_or_else(|| panic!("{p} not in {names:?}"))
    };
    assert!(n("Toy before shadows") < n("Shadows"));
    assert!(n("Scene") < n("Toy after scene") && n("Toy after scene") < n("Fog veil"));
    assert!(n("Composite") < n("Toy over frame"));
    // Every label the frame names is its own (F2, the knobs, RenderDoc)
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "a label twice in {names:?}");
}

/// The slab casts onto the ground as a mesh: off by its knob, the ground
/// under it is lit.
#[test]
fn a_feature_mesh_casts_a_shadow() {
    let gpu = gpu_or_skip!();
    let world = world();
    let mut renderer = gpu.renderer(&world, &[toy]);
    gpu.frame(&mut renderer, &world, Some(RED));
    let casting = gpu.frame(&mut renderer, &world, Some(RED));
    match renderer.feature_knob_mut("toy", "casts") {
        Some(KnobMut::Bool(casts)) => *casts = false,
        _ => panic!("the toy's casts knob"),
    }
    gpu.frame(&mut renderer, &world, Some(RED));
    let lit = gpu.frame(&mut renderer, &world, Some(RED));
    keep("casting", &casting);
    keep("not_casting", &lit);
    let darker = casting
        .chunks(4)
        .zip(lit.chunks(4))
        .filter(|(c, l)| {
            (c[0] as i32 + c[1] as i32 + c[2] as i32) + 30
                < (l[0] as i32 + l[1] as i32 + l[2] as i32)
        })
        .count();
    assert!(darker > 20, "the slab's shadow darkened {darker} pixels");
    // Its knobs are the render panel's rows
    let knobs: Vec<_> = renderer.feature_knobs().collect();
    assert_eq!(knobs.len(), 1);
    assert_eq!(knobs[0].0, "toy");
    assert_eq!(knobs[0].1.len(), 2);
}

/// The wireframe views hand a kind that answered `wireframe: Own` its
/// items (#1740, terrain's chunk edges): the overlay after the meshes'
/// lines, the wireframe-only view asking for their depth first, and a lit
/// frame never. The toy's pane answered no lines, so only the slab comes.
#[test]
fn the_wireframe_views_hand_a_lined_kind_its_items() {
    let gpu = gpu_or_skip!();
    let world = world();
    let mut renderer = gpu.renderer(&world, &[toy]);
    let wires = |renderer: &SceneRenderer| -> Vec<(PassKind, usize)> {
        let log = renderer.feature::<Toy>().unwrap().log();
        let runs = log.runs.iter().copied();
        runs.filter(|(p, _)| matches!(p, PassKind::Wireframe { .. }))
            .collect()
    };
    gpu.frame(&mut renderer, &world, Some(RED));
    assert!(wires(&renderer).is_empty(), "a lit frame drew lines");
    renderer.set_debug_mode(DebugMode::WireframeOverlay);
    gpu.frame(&mut renderer, &world, Some(RED));
    let overlay = PassKind::Wireframe { depth_first: false };
    assert_eq!(wires(&renderer), [(overlay, 1)]);
    renderer.set_debug_mode(DebugMode::WireframeOnly);
    gpu.frame(&mut renderer, &world, Some(RED));
    let only = PassKind::Wireframe { depth_first: true };
    // The log is each frame's
    assert_eq!(wires(&renderer), [(only, 1)]);
}

/// `set_msaa` from 1 to 4 to 1 rebuilds the toy's pipelines each time
/// (`ScenePipelines::build` is the one path, #735), draws with no
/// validation error, and comes back to the first frame exactly.
#[test]
fn msaa_switches_with_the_toy_on_screen() {
    let gpu = gpu_or_skip!();
    let world = world();
    let mut renderer = gpu.renderer(&world, &[toy]);
    let d = QualitySettings::default();
    gpu.frame(&mut renderer, &world, Some(RED));
    let base = gpu.frame(&mut renderer, &world, Some(RED));
    renderer.set_quality(
        gpu.device,
        &QualitySettings {
            msaa: 4,
            ..d.clone()
        },
    );
    assert_eq!(renderer.msaa(), 4);
    let smooth = gpu.frame(&mut renderer, &world, Some(RED));
    renderer.set_quality(gpu.device, &d);
    let back = gpu.frame(&mut renderer, &world, Some(RED));
    keep("msaa1", &base);
    keep("msaa4", &smooth);
    assert_eq!(
        differing(&base, &back),
        0,
        "1 to 4 to 1 must draw the first frame again"
    );
    assert!(differing(&base, &smooth) > 0, "4x should smooth some edge");
    assert_eq!(renderer.feature::<Toy>().unwrap().log().builds, [1, 4, 1]);
}

/// A quality knob is a quality key (ADR 0141 section 10, #1783): the
/// renderer's settings hold `toy.glow` and not `toy.casts`, `--quality`'s
/// reader sets it, `set_quality` hands it to the toy clamped to its range,
/// the frame draws it, and an unknown key is refused naming the keys.
#[test]
fn a_quality_knob_is_a_quality_key_that_reaches_its_feature() {
    use flint_render::QualityValue;
    let gpu = gpu_or_skip!();
    let world = world();
    let mut renderer = gpu.renderer(&world, &[toy]);
    let keys: Vec<_> = renderer.quality().features.keys().cloned().collect();
    assert_eq!(keys, ["toy.glow"], "a knob without `quality` is no key");
    assert_eq!(
        renderer.quality().get("toy.glow"),
        Some(QualityValue::Float(1.0))
    );
    let base = gpu.frame(&mut renderer, &world, Some(RED));

    let mut q = renderer.quality().clone();
    assert!(q.apply_str("toy.glow=2").is_empty());
    let applied = renderer.set_quality(gpu.device, &q);
    assert_eq!(renderer.feature::<Toy>().unwrap().glow, 2.0);
    assert_eq!(applied.get("toy.glow"), Some(QualityValue::Float(2.0)));
    let bright = gpu.frame(&mut renderer, &world, Some(RED));
    keep("quality_glow2", &bright);
    let red = |frame: &[u8]| -> u64 { frame.chunks(4).map(|p| p[0] as u64).sum() };
    assert!(
        differing(&base, &bright) > 0,
        "glow 2 drew the frame it did"
    );
    assert!(
        red(&bright) > red(&base),
        "glow 2 should light the slab brighter"
    );

    // Clamped to the knob's range, and a refusal names the feature keys
    let mut q = renderer.quality().clone();
    assert!(q.apply_str("toy.glow=99").is_empty());
    let applied = renderer.set_quality(gpu.device, &q);
    assert_eq!(renderer.feature::<Toy>().unwrap().glow, 4.0);
    assert_eq!(applied.get("toy.glow"), Some(QualityValue::Float(4.0)));
    let errors = q.apply_str("nope.x=1,toy.casts=0");
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0].to_string().contains("(feature keys: toy.glow)"),
        "{}",
        errors[0]
    );

    // Settings that leave the key out (a host's from `Default`) keep it,
    // and an F4 change since the last apply stays
    match renderer.feature_knob_mut("toy", "glow") {
        Some(KnobMut::F32(glow)) => *glow = 3.0,
        _ => panic!("the toy's glow knob"),
    }
    let applied = renderer.set_quality(gpu.device, &QualitySettings::default());
    assert_eq!(renderer.feature::<Toy>().unwrap().glow, 3.0);
    assert_eq!(applied.get("toy.glow"), Some(QualityValue::Float(3.0)));
    let applied = renderer.set_quality(gpu.device, &applied);
    assert_eq!(renderer.feature::<Toy>().unwrap().glow, 3.0, "{applied:?}");

    // A renderer with no feature has no feature key
    let kernel = gpu.renderer(&world, &[]);
    assert!(kernel.quality().features.is_empty());
}

/// A captured frame holds the toy's section by its name, and a replay
/// hands it back; a section for a feature the build lacks is said.
#[test]
fn a_capture_holds_the_toys_section() {
    let gpu = gpu_or_skip!();
    let world = world();
    let mut renderer = gpu.renderer(&world, &[toy]);
    match renderer.feature_knob_mut("toy", "glow") {
        Some(KnobMut::F32(glow)) => *glow = 2.5,
        _ => panic!("the toy's glow knob"),
    }
    gpu.frame(&mut renderer, &world, Some(RED));
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let capture = renderer.capture_replay_state(gpu.device, &mut encoder, &world);
    gpu.queue.submit([encoder.finish()]);
    let mut state = capture.renderer.clone();
    assert_eq!(state.features["toy"]["glow"], 2.5);

    let mut other = gpu.renderer(&world, &[toy]);
    state.features.insert("ocean".into(), serde_json::json!({}));
    let said = other.restore_replay_state(gpu.device, gpu.queue, &world, &state, &[]);
    assert_eq!(other.feature::<Toy>().unwrap().glow, 2.5);
    assert!(
        said.iter().any(|s| s == "feature-missing: ocean"),
        "{said:?}"
    );
    // A renderer with none writes no section
    let mut kernel = gpu.renderer(&world, &[]);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let none = kernel.capture_replay_state(gpu.device, &mut encoder, &world);
    gpu.queue.submit([encoder.finish()]);
    assert!(none.renderer.features.is_empty());
}

/// The toy's input is a section of its own (#1737): written into the
/// frame's inputs and the description under its name, read back into an
/// input a replay lends, and the replayed frame is the captured one byte
/// for byte. A capture from before sections hands it the old fields.
#[test]
fn the_toys_input_section_round_trips_through_a_capture() {
    let gpu = gpu_or_skip!();
    let world = world();
    let mut renderer = gpu.renderer(&world, &[toy]);
    let input = ToyInput { tint: RED };
    let mut inputs = FrameInputs::default();
    inputs.features.give(&input);
    // What a host keeps of a captured frame, then the frame described
    let state = renderer.frame_inputs_state(&inputs, &world);
    assert_eq!(
        state.features["toy"],
        serde_json::json!({ "tint": RED }),
        "{:?}",
        state.features
    );
    renderer.describe_next_frame();
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    renderer.prepare(gpu.device, gpu.queue, &world, &inputs);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    renderer.encode_to(
        gpu.device,
        gpu.queue,
        &mut encoder,
        &gpu.depth_view,
        &Camera::default(),
        &gpu.color_view,
    );
    gpu.queue.submit([encoder.finish()]);
    renderer.frame_submitted();
    let captured = gpu.pixels();
    if let Some(e) = pollster::block_on(scope.pop()) {
        panic!("validation error: {e}");
    }
    let described = renderer
        .describe_frame(Some(&world), &FrameHost::default())
        .expect("described");
    let section = &described.features["toy"];
    assert_eq!(section.input, Some(serde_json::json!({ "tint": RED })));
    assert_eq!(section.state.as_ref().unwrap()["glow"], 1.0);

    // Through the file and back: inputs.json's `frame` table, which names
    // the toy's file; the bytes are the file's own (#1738)
    let json = serde_json::to_string(&state).unwrap();
    let back: flint_render::frame_replay::FrameInputsState = serde_json::from_str(&json).unwrap();
    assert_eq!(back.features, state.features);
    assert_eq!(
        state.feature_files["toy"].get("tint.bin"),
        Some(bytemuck::cast_slice::<f32, u8>(&RED))
    );
    let dir = std::env::temp_dir().join(format!("flint-feature-seam-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let written = flint_render::frame_replay::ReplayInputs {
        version: 1,
        frame: state.clone(),
        ..Default::default()
    };
    let files = flint_render::frame_capture::ReplayFiles {
        world_toml: "",
        inputs: &written,
        skinning: &[],
        history: &[],
    };
    flint_render::frame_capture::write_replay(&dir, &files).unwrap();
    assert!(files.listed().contains(&"replay/toy/tint.bin".to_string()));
    assert!(dir.join("replay/toy/tint.bin").is_file());
    let mut read: flint_render::frame_replay::ReplayInputs =
        serde_json::from_str(&std::fs::read_to_string(dir.join("replay/inputs.json")).unwrap())
            .unwrap();
    let said = flint_render::frame_replay::read_feature_files(&dir.join("replay"), &[], &mut read);
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(read.frame, state);
    let _ = std::fs::remove_dir_all(&dir);

    // A replay: a fresh renderer lends what the section and its file read
    // back as
    let mut other = gpu.renderer(&world, &[toy]);
    let owned = other.replay_inputs(&read, &world);
    assert!(owned.notes.is_empty(), "{:?}", owned.notes);
    let replayed = gpu.frame_with(&mut other, &world, &owned.inputs());
    assert_eq!(other.feature::<Toy>().unwrap().tint, RED);
    assert_eq!(
        differing(&captured, &replayed),
        0,
        "the replay is the frame"
    );

    // A section for a feature this build lacks is said, and left out
    let mut lacking = read.clone();
    lacking
        .frame
        .features
        .insert("ocean".into(), serde_json::json!({ "tint": 1 }));
    let owned = other.replay_inputs(&lacking, &world);
    assert_eq!(owned.notes, ["feature-missing: ocean"]);

    // A capture from before sections: no `features`, the old fields read
    let old: flint_render::frame_replay::FrameInputsState = serde_json::from_str(
        r#"{ "time": 1.0, "ocean_tint": { "amount": 1.0, "deep": [4.0, 0.2, 0.1] } }"#,
    )
    .unwrap();
    assert!(old.features.is_empty());
    let old = flint_render::frame_replay::ReplayInputs {
        frame: old,
        ..Default::default()
    };
    let owned = other.replay_inputs(&old, &world);
    let legacy = gpu.frame_with(&mut other, &world, &owned.inputs());
    assert_eq!(other.feature::<Toy>().unwrap().tint, RED);
    assert_eq!(differing(&captured, &legacy), 0);

    // A kernel frame keeps no section, and writes none
    let mut kernel = gpu.renderer(&world, &[]);
    let state = kernel.frame_inputs_state(&inputs, &world);
    assert!(state.features.is_empty());
    assert!(!serde_json::to_string(&state).unwrap().contains("features"));
    let described = gpu.describe(&mut kernel, &world, None);
    assert!(described.features.is_empty());
    assert!(!serde_json::to_string(&described)
        .unwrap()
        .contains("\"features\""));
}

/// Two kinds at one band and rank would draw in an order nothing decides:
/// the second feature to take it is left out.
#[test]
fn a_feature_on_a_taken_rank_is_left_out() {
    let gpu = gpu_or_skip!();
    let world = world();
    let renderer = gpu.renderer(&world, &[toy, toy]);
    assert_eq!(renderer.feature_names().collect::<Vec<_>>(), ["toy"]);
}

/// The toy view composer (ADR 0141 section 13, #1739): with a `[toy_views]`
/// table in the scene, the frame as two views side by side, the second
/// looking down from above; without one, no views. Its page is nothing:
/// it counts what it is asked.
#[derive(Default)]
struct TwoViews {
    on: bool,
    cameras: Vec<Camera>,
    composed: Vec<usize>,
}

impl ViewComposer for TwoViews {
    fn name(&self) -> &'static str {
        "two-views"
    }

    fn page_pass(&self) -> &'static str {
        "Two views"
    }

    fn bind_scene(&mut self, cx: &ViewSceneCx<'_>) {
        self.on = cx.tables.contains_key("toy_views");
    }

    fn lay_out(&mut self, cx: &LayOutCx<'_>) -> usize {
        self.cameras.clear();
        if !self.on {
            return 0;
        }
        let mut above = cx.camera.clone();
        above.position = flint_core::Vec3::new(0.0, 8.0, 0.1);
        self.cameras.extend([cx.camera.clone(), above]);
        2
    }

    fn view(&self, index: usize) -> View<'_> {
        View {
            name: ["left", "right"][index],
            size: (SIZE / 2, SIZE),
            camera: self.cameras[index].clone(),
            post: None,
        }
    }

    fn picture(&self, _: &wgpu::Device, _: &wgpu::TextureView) -> Box<dyn std::any::Any + Send> {
        Box::new(())
    }

    fn compose(&mut self, _: &mut ComposeCx<'_>, pictures: &[&(dyn std::any::Any + Send)]) {
        self.composed.push(pictures.len());
    }
}

/// A composer that lays out no views draws the frame `encode_to` draws,
/// byte for byte: the kernel's one view.
#[test]
fn a_composer_with_no_views_draws_the_one_view() {
    let gpu = gpu_or_skip!();
    let world = world();
    let draw = |renderer: &mut SceneRenderer| {
        renderer.prepare(gpu.device, gpu.queue, &world, &FrameInputs::default());
        renderer.render_frame_to(
            gpu.device,
            gpu.queue,
            &gpu.depth_view,
            &Camera::default(),
            &gpu.color_view,
            Some(&world),
        );
        gpu.pixels()
    };
    let plain = draw(&mut gpu.renderer(&world, &[]));
    let mut composed = gpu.composed(&world, &[], Some(Box::<TwoViews>::default()));
    composed.bind_scene_views(&toml::Table::new(), "test", None);
    let one = draw(&mut composed);
    assert_eq!(differing(&plain, &one), 0);
    assert_eq!(composed.views_kept(), 0);
    let composer = composed.view_composer::<TwoViews>().unwrap();
    assert!(
        composer.composed.is_empty(),
        "no page: {:?}",
        composer.composed
    );
}

/// A composer's view keeps the toy's size-keyed state apart (ADR 0141
/// section 13): each view draws through its own, swapped in with the
/// view, and the renderer's own is back after the page.
#[test]
fn each_view_draws_the_toy_through_its_own() {
    let gpu = gpu_or_skip!();
    let world = world();
    let mut renderer = gpu.composed(&world, &[toy], Some(Box::<TwoViews>::default()));
    let tables: toml::Table = "[toy_views]\n".parse().unwrap();
    renderer.bind_scene_views(&tables, "test", None);
    let input = ToyInput { tint: RED };
    let mut inputs = FrameInputs::default();
    inputs.features.give(&input);
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    for _ in 0..2 {
        renderer.prepare(gpu.device, gpu.queue, &world, &inputs);
        renderer.render_frame_to(
            gpu.device,
            gpu.queue,
            &gpu.depth_view,
            &Camera::default(),
            &gpu.color_view,
            Some(&world),
        );
    }
    keep("views", &gpu.pixels());
    if let Some(e) = pollster::block_on(scope.pop()) {
        panic!("validation error: {e}");
    }
    let toy = renderer.feature::<Toy>().unwrap();
    let cameras = toy.log().cameras.clone();
    assert_eq!(cameras.len(), 2, "one camera a view: {cameras:?}");
    assert!(
        cameras.iter().all(|v| *v != 0) && cameras[0] != cameras[1],
        "each view drew through a view of its own: {cameras:?}"
    );
    assert_eq!(
        toy.view, 0,
        "the renderer's own view is back after the page"
    );
    // One submission a view, two views kept, and the page asked twice
    // with both pictures
    assert_eq!(renderer.view_submissions(), 2);
    assert_eq!(renderer.views_kept(), 2);
    let composer = renderer.view_composer::<TwoViews>().unwrap();
    assert_eq!(composer.composed, [2, 2]);
}

// ── The refraction grab (#1741) ───────────────────────────────────────

/// What the grabber is lent: ask for the grab this frame.
struct AsksGrab;

static GRABBER_PLACES: [PlaceAt; 2] = [
    PlaceAt {
        place: Place::Scene(Band::Water(10)),
        label: "Grabber water",
    },
    PlaceAt {
        place: Place::Grab,
        label: "Grabber grab",
    },
];

/// A feature of places alone, the ocean's shape: it asks for the grab
/// when lent [`AsksGrab`], and logs what it was told and when.
#[derive(Default)]
struct Grabber {
    asked: bool,
    log: std::sync::Mutex<Vec<String>>,
}

fn grabber(_: &FeatureCx) -> Box<dyn RenderFeature> {
    Box::new(Grabber::default())
}

impl Grabber {
    fn said(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

impl RenderFeature for Grabber {
    fn name(&self) -> &'static str {
        "grabber"
    }
    fn kinds(&self) -> &'static [KindAnswers] {
        &[]
    }
    fn places(&self) -> &'static [PlaceAt] {
        &GRABBER_PLACES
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
    fn prepare(&mut self, cx: &mut PrepareCx<'_>, _: &FlintWorld, inputs: &FeatureInputs<'_>) {
        self.log.lock().unwrap().clear();
        self.asked = inputs.get::<AsksGrab>().is_some();
        if self.asked {
            cx.ask_grab();
        }
    }
    fn camera(&mut self, cx: &CameraCx<'_>) {
        self.log
            .lock()
            .unwrap()
            .push(format!("camera grab={}", cx.grab));
    }
    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}
    fn grab(&self, cx: &mut EncodeCx<'_>) {
        self.log.lock().unwrap().push(format!(
            "grab target={} depth={} size={:?}",
            cx.target.is_some(),
            cx.depth.is_some(),
            cx.size
        ));
    }
    fn draw(&self, place: Place, _: &mut PassCx<'_, '_>) {
        self.log.lock().unwrap().push(format!("{place:?}"));
    }
    fn records(&self, _: Place) -> Records {
        Records::Yes
    }
    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        false
    }
    fn draws_at(&self, _: Place) -> bool {
        self.asked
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

/// #1741: a feature that asks for the refraction grab has the scene pass
/// split around it: the camera is told it runs, the grab records between
/// the opaque part and the `Water` band with the scene's colour, depth and
/// size, and the description names the split. A frame that doesn't ask is
/// one pass, and its water place is passed over and left out of the
/// description.
#[test]
fn a_feature_that_asks_for_the_grab_splits_the_scene_pass_around_it() {
    let gpu = gpu_or_skip!();
    let world = world();
    let mut renderer = gpu.renderer(&world, &[toy, grabber]);
    let toy_input = ToyInput { tint: RED };
    let asks = AsksGrab;

    let mut inputs = FrameInputs::default();
    inputs.features.give(&toy_input);
    inputs.features.give(&asks);
    renderer.describe_next_frame();
    gpu.frame_with(&mut renderer, &world, &inputs);
    let d = renderer
        .describe_frame(Some(&world), &FrameHost::default())
        .unwrap();
    assert_eq!(
        renderer.feature::<Grabber>().unwrap().said(),
        [
            "camera grab=true".to_string(),
            format!("grab target=true depth=true size=({SIZE}, {SIZE})"),
            "Scene(Water(10))".to_string(),
        ]
    );
    let scene = d.pass("Scene").unwrap();
    assert_eq!(
        scene.render_passes,
        [
            "Render Pass A (before the grab)",
            "Grabber grab",
            "Render Pass B (after the grab)"
        ],
        "{scene:?}"
    );
    assert!(
        scene.also.iter().any(|a| a == "Grabber water"),
        "{:?}",
        scene.also
    );

    // Not asked: one pass, no grab, no water
    let mut inputs = FrameInputs::default();
    inputs.features.give(&toy_input);
    renderer.describe_next_frame();
    gpu.frame_with(&mut renderer, &world, &inputs);
    let d = renderer
        .describe_frame(Some(&world), &FrameHost::default())
        .unwrap();
    assert_eq!(
        renderer.feature::<Grabber>().unwrap().said(),
        ["camera grab=false"]
    );
    let scene = d.pass("Scene").unwrap();
    assert_eq!(scene.render_passes, ["Render Pass"]);
    assert!(!scene.also.iter().any(|a| a == "Grabber water"));
}
