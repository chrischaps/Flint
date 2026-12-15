//! The trails' render feature (ADR 0141): it draws the [`TrailStore`] a
//! host lends it for the frame, and with none lent draws nothing.
//!
//! One vertex buffer mirrors the store's arena: a frame uploads the store's
//! dirty ranges (a ribbon's head and the point behind it), or everything
//! when the buffer is new, grew, or missed a frame of changes. Each chunk
//! of each ribbon is one triangle strip; each ribbon's style is a 256-byte
//! slot of one uniform buffer, bound at a dynamic offset. A steady frame
//! makes no GPU object.
//!
//! One kind, `Trails`, at `Blended(40)`: after the particles, no depth
//! write, never culled (a ribbon runs across the scene), casts nothing,
//! takes no style. It binds its own groups 0 (the camera) and 1 (the
//! ribbon's slot), as a kind no core pass redraws may.
//!
//! A store's [`Reveal`] goes to the fragment stage in the camera block: the
//! same strips are drawn, and the fragments past its time dropped there.
//!
//! The fog and the style mask (#2345): the kind answers `Coverage::Own`,
//! so it draws itself into both veils through the core's four veil stages
//! (`wgsl::COVERAGE`) over the shader's `coverage_of` (an `alpha` ribbon)
//! and `light_coverage_of` (an `additive` one). The fog then reaches a
//! ribbon at its own depth, as it does a particle. Those pipelines are made
//! the first frame with a ribbon.
//!
//! A frame capture keeps the store as drawn (`trails.bin`, the arena, and
//! the draws and slots as JSON), so `flint frame replay` draws its ribbons.

mod replay;

use crate::store::{Reveal, TrailBlend, TrailDraw, TrailStore, TrailVertex, CHUNK_VERTS};
use bytemuck::{Pod, Zeroable};
use flint_ecs::FlintWorld;
use flint_render::feature::*;
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::TrustedShader;

/// Its one kind.
const TRAILS: KindId = KindId(0);

/// The arena's file in a frame capture (`replay/trail/trails.bin`).
const TRAILS_BIN: &str = "trails.bin";

static KINDS: [KindAnswers; 1] = [KindAnswers {
    name: "Trails",
    // After the particles (30): a ribbon is light laid over the scene
    band: Band::Blended(40),
    sort: Sort::Kept,
    cull: Cull::Never,
    blend: Blends::Blended,
    shadow: Redraw::None,
    geometry: Redraw::None,
    albedo: false,
    // Both veils, through the core's stages over the shader's answers
    coverage: Coverage::Own,
    styled: false,
    selectable: false,
    wooze: false,
    wireframe: Lines::None,
}];

/// A ribbon's slot in the uniform buffer: WebGPU's least dynamic-offset
/// step.
const SLOT_STRIDE: u64 = 256;

/// The camera as the ribbons' shader reads it.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraGpu {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 3],
    now: f32,
    /// Width, height, the projection's vertical scale, unused.
    viewport: [f32; 4],
    /// [`Reveal::gpu`]: the time drawn up to, the glow before it, its peak.
    reveal: [f32; 4],
}

/// The bytes of `trail.wgsl`'s `TrailCamera` block, which [`CameraGpu`]
/// is written into.
const CAMERA_BLOCK: usize = 112;
/// The bytes of its `TrailSlot` block, [`SlotGpu`].
const SLOT_BLOCK: usize = 64;

// `trail.wgsl`'s two blocks are these structs, byte for byte: the shader
// test holds the WGSL to the same sizes.
const _: () = assert!(std::mem::size_of::<CameraGpu>() == CAMERA_BLOCK);
const _: () = assert!(std::mem::size_of::<SlotGpu>() == SLOT_BLOCK);

/// The trails' WGSL: the fog veil's texels and the core's veil stages
/// (`wgsl::FOG_VEIL`, `wgsl::COVERAGE`, ADR 0141 section 7), then
/// `trail.wgsl`, which draws the ribbons and answers the veils' two
/// questions with no veil stage of its own.
pub fn source() -> String {
    use flint_render::wgsl;
    wgsl::compose(&[wgsl::FOG_VEIL, wgsl::COVERAGE, include_str!("trail.wgsl")])
}

/// A ribbon's style as the shader reads it.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SlotGpu {
    color: [f32; 4],
    color_end: [f32; 4],
    /// Width, width at the end, lifetime, least pixels.
    shape: [f32; 4],
    /// Brightness, unused.
    light: [f32; 4],
}

struct Pipelines {
    additive: wgpu::RenderPipeline,
    alpha: wgpu::RenderPipeline,
    slot_layout: wgpu::BindGroupLayout,
    /// What the veils' pipelines are made from, the first frame with a
    /// ribbon.
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
}

/// The veils' pipelines (#2345): single-sample, the scene's depth read and
/// never written, both faces. An `alpha` ribbon covers what is behind it;
/// an `additive` one only adds light.
struct Veils {
    fog_covers: wgpu::RenderPipeline,
    fog_light: wgpu::RenderPipeline,
    style_covers: wgpu::RenderPipeline,
    style_light: wgpu::RenderPipeline,
}

impl Veils {
    fn new(device: &wgpu::Device, p: &Pipelines) -> Self {
        use flint_render::feature::targets;
        let make = |label: &str, fs: &str, target: wgpu::ColorTargetState| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&p.layout),
                vertex: wgpu::VertexState {
                    module: &p.module,
                    entry_point: Some("vs_trail"),
                    buffers: &[Some(vertex_layout())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &p.module,
                    entry_point: Some(fs),
                    targets: &[Some(target)],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(targets::depth(false)),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            fog_covers: make(
                "Trails fog veil (covers)",
                "fs_fog_veil",
                targets::fog_veil(),
            ),
            fog_light: make(
                "Trails fog veil (light)",
                "fs_fog_veil_light",
                targets::fog_veil(),
            ),
            style_covers: make(
                "Trails style veil (covers)",
                "fs_veil",
                targets::style_veil(),
            ),
            style_light: make(
                "Trails style veil (light)",
                "fs_veil_light",
                targets::style_veil(),
            ),
        }
    }
}

const ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    0 => Float32x3, 1 => Float32, 2 => Float32x3, 3 => Float32
];

/// A [`TrailVertex`] as the vertex stage reads it.
fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<TrailVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRIBUTES,
    }
}

/// The trails' render feature.
#[derive(Default)]
pub struct TrailFeature {
    pipelines: Option<Pipelines>,
    veils: Option<Veils>,
    camera: Option<(CountedBuffer, wgpu::BindGroup)>,
    vertices: Option<CountedBuffer>,
    /// How many vertices the buffer holds.
    capacity: usize,
    slots: Option<(CountedBuffer, wgpu::BindGroup)>,
    slot_capacity: usize,
    /// The store and the revision of it the buffer mirrors.
    seen: Option<(u64, u64)>,
    draws: Vec<TrailDraw>,
    now: f32,
    /// The store's reveal as of the frame last prepared.
    reveal: Reveal,
    scratch: Vec<u8>,
}

impl TrailFeature {
    /// The maker the package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::new(Self::default())
    }

    /// The strips of the frame last prepared.
    pub fn draw_count(&self) -> usize {
        self.draws.len()
    }

    fn blend_state(blend: TrailBlend) -> wgpu::BlendState {
        use wgpu::{BlendComponent, BlendFactor, BlendOperation, BlendState};
        // The fragment stage's colour is premultiplied
        let keep_alpha = BlendComponent {
            src_factor: BlendFactor::Zero,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        };
        match blend {
            TrailBlend::Additive => BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
                alpha: keep_alpha,
            },
            TrailBlend::Alpha => BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::OneMinusSrcAlpha,
                    operation: BlendOperation::Add,
                },
                alpha: keep_alpha,
            },
        }
    }

    /// Mirror the store's arena: its dirty ranges, or all of it when the
    /// buffer is new or missed a frame's changes.
    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, store: &TrailStore) {
        let vertices = store.vertices();
        let size = std::mem::size_of::<TrailVertex>() as u64;
        let mut all = self.seen.map(|(uid, _)| uid) != Some(store.uid());
        if self.vertices.is_none() || self.capacity < vertices.len() {
            let capacity = vertices.len().next_power_of_two().max(CHUNK_VERTS * 8);
            self.vertices = Some(device.create_buffer_counted(&wgpu::BufferDescriptor {
                label: Some("Trail vertices"),
                size: capacity as u64 * size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.capacity = capacity;
            all = true;
        }
        let Some(buffer) = &self.vertices else { return };
        let revision = store.revision();
        let seen = self.seen.map_or(0, |(_, r)| r);
        if all || (revision != seen && revision != seen + 1) {
            queue.write_buffer_counted(buffer, 0, bytemuck::cast_slice(vertices));
        } else if revision == seen + 1 {
            for &(start, end) in store.dirty() {
                let (start, end) = (start as usize, (end as usize).min(vertices.len()));
                if start < end {
                    queue.write_buffer_counted(
                        buffer,
                        start as u64 * size,
                        bytemuck::cast_slice(&vertices[start..end]),
                    );
                }
            }
        }
        self.seen = Some((store.uid(), revision));
    }

    /// Each ribbon's style into its slot, one write.
    fn upload_slots(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, store: &TrailStore) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        let styles = store.slots();
        if styles.is_empty() {
            return;
        }
        if self.slots.is_none() || self.slot_capacity < styles.len() {
            let capacity = styles.len().next_power_of_two().max(32);
            let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
                label: Some("Trail slots"),
                size: capacity as u64 * SLOT_STRIDE,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Trail slots"),
                layout: &pipelines.slot_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<SlotGpu>() as u64),
                    }),
                }],
            });
            self.slots = Some((buffer, bind));
            self.slot_capacity = capacity;
        }
        self.scratch.clear();
        self.scratch.resize(styles.len() * SLOT_STRIDE as usize, 0);
        for (n, s) in styles.iter().enumerate() {
            let slot = SlotGpu {
                color: s.color,
                color_end: s.color_end,
                shape: [s.width, s.width_end, s.lifetime, s.min_pixels],
                light: [s.brightness, 0.0, 0.0, 0.0],
            };
            let at = n * SLOT_STRIDE as usize;
            self.scratch[at..at + std::mem::size_of::<SlotGpu>()]
                .copy_from_slice(bytemuck::bytes_of(&slot));
        }
        if let Some((buffer, _)) = &self.slots {
            queue.write_buffer_counted(buffer, 0, &self.scratch);
        }
    }
}

impl RenderFeature for TrailFeature {
    fn name(&self) -> &'static str {
        "trail"
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &KINDS
    }

    fn places(&self) -> &'static [PlaceAt] {
        &[]
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        let device = cx.device;
        let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trails"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        // The camera's block is the fragment stage's too: the reveal is there
        let uniform = |size: usize, dynamic: bool| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: match dynamic {
                true => wgpu::ShaderStages::VERTEX,
                false => wgpu::ShaderStages::VERTEX_FRAGMENT,
            },
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: wgpu::BufferSize::new(size as u64),
            },
            count: None,
        };
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Trail camera"),
            entries: &[uniform(std::mem::size_of::<CameraGpu>(), false)],
        });
        let slot_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Trail slot"),
            entries: &[uniform(std::mem::size_of::<SlotGpu>(), true)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Trails"),
            bind_group_layouts: &[Some(&camera_layout), Some(&slot_layout)],
            immediate_size: 0,
        });
        let make = |label: &str, blend: TrailBlend| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_trail"),
                    buffers: &[Some(vertex_layout())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_trail"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: cx.format,
                        blend: Some(Self::blend_state(blend)),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    cull_mode: None,
                    ..Default::default()
                },
                // Behind what is nearer, and writing no depth of its own
                depth_stencil: Some(cx.scene_depth(false)),
                multisample: cx.multisample(),
                multiview_mask: None,
                cache: None,
            })
        };
        if self.camera.is_none() {
            let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
                label: Some("Trail camera"),
                size: std::mem::size_of::<CameraGpu>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Trail camera"),
                layout: &camera_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            self.camera = Some((buffer, bind));
        }
        let additive = make("Trails additive", TrailBlend::Additive);
        let alpha = make("Trails alpha", TrailBlend::Alpha);
        self.pipelines = Some(Pipelines {
            additive,
            alpha,
            slot_layout,
            module,
            layout,
        });
        // Made again from these the first frame with a ribbon
        self.veils = None;
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        // The last scene's ribbons went with its store
        self.draws.clear();
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, _: &FlintWorld, inputs: &FeatureInputs<'_>) {
        self.draws.clear();
        let Some(store) = inputs.get::<TrailStore>() else {
            return;
        };
        if store.draws().is_empty() {
            return;
        }
        if self.veils.is_none() {
            if let Some(p) = &self.pipelines {
                self.veils = Some(Veils::new(cx.device, p));
            }
        }
        self.upload(cx.device, cx.queue, store);
        self.upload_slots(cx.device, cx.queue, store);
        self.draws.extend_from_slice(store.draws());
        self.now = store.now();
        self.reveal = store.reveal();
        // One item a blend: `alpha` ribbons (index 0) under the additive
        // ones (index 1)
        for (index, blend, name) in [
            (0, TrailBlend::Alpha, "trails alpha"),
            (1, TrailBlend::Additive, "trails additive"),
        ] {
            let mine = self.draws.iter().filter(|d| d.blend == blend);
            let strips = mine.clone().count() as u32;
            if strips == 0 {
                continue;
            }
            cx.push(
                TRAILS,
                FeatureItem {
                    entity: None,
                    blend: match blend {
                        TrailBlend::Alpha => Blend::Premultiplied,
                        TrailBlend::Additive => Blend::Additive,
                    },
                    casts_shadow: false,
                    index,
                    mesh: None,
                    bounds: None,
                    triangles: mine.map(|d| d.vertex_count.saturating_sub(2)).sum(),
                    pipeline: name,
                    instances: strips,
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
        if self.draws.is_empty() {
            return;
        }
        let Some((buffer, _)) = &self.camera else {
            return;
        };
        // The projection's vertical scale is the length of the clip row
        // that carries y, the view's rotation being orthonormal
        let m = cx.view_proj;
        let scale = (m[0][1] * m[0][1] + m[1][1] * m[1][1] + m[2][1] * m[2][1]).sqrt();
        let camera = CameraGpu {
            view_proj: m,
            camera_pos: cx.camera_pos,
            now: self.now,
            viewport: [cx.size.0 as f32, cx.size.1 as f32, scale, 0.0],
            reveal: self.reveal.gpu(),
        };
        cx.queue
            .write_buffer_counted(buffer, 0, bytemuck::bytes_of(&camera));
    }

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

    fn draw_items(&self, pass: PassKind, cx: &mut PassCx<'_, '_>, items: &[&FeatureDraw]) {
        let (Some(pipelines), Some((_, camera)), Some(vertices), Some((_, slots))) =
            (&self.pipelines, &self.camera, &self.vertices, &self.slots)
        else {
            return;
        };
        let veils = self.veils.as_ref();
        cx.pass.set_bind_group(0, camera, &[]);
        cx.pass.set_vertex_buffer(0, vertices.slice(..));
        for item in items {
            let blend = match item.index {
                0 => TrailBlend::Alpha,
                _ => TrailBlend::Additive,
            };
            let covers = blend == TrailBlend::Alpha;
            let pipeline = match (pass, veils) {
                (PassKind::Scene, _) if covers => &pipelines.alpha,
                (PassKind::Scene, _) => &pipelines.additive,
                (PassKind::FogVeil, Some(v)) if covers => &v.fog_covers,
                (PassKind::FogVeil, Some(v)) => &v.fog_light,
                (PassKind::StyleVeil, Some(v)) if covers => &v.style_covers,
                (PassKind::StyleVeil, Some(v)) => &v.style_light,
                // No veils yet, or a pass it answers nothing in (lines)
                _ => return,
            };
            if !cx.set_pipeline(pipeline) {
                continue;
            }
            for d in self.draws.iter().filter(|d| d.blend == blend) {
                cx.pass
                    .set_bind_group(1, slots, &[d.slot * SLOT_STRIDE as u32]);
                cx.pass
                    .draw(d.first_vertex..d.first_vertex + d.vertex_count, 0..1);
            }
        }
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

    /// A capture keeps the ribbons as drawn (`capture_input`), so nothing
    /// of them is the live run's alone.
    fn fresh_only(&self, _: &FlintWorld) -> Vec<String> {
        Vec::new()
    }

    /// The store as the frame drew it: its arena (`trails.bin`), and its
    /// strips, their styles, the time and the reveal as JSON.
    fn capture_input(
        &self,
        inputs: &FeatureInputs<'_>,
        _: &FlintWorld,
        files: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        let store = inputs.get::<TrailStore>()?;
        files.put(TRAILS_BIN, bytemuck::cast_slice(store.vertices()).to_vec());
        Some(replay::section(store))
    }

    fn restore_input(
        &self,
        section: InputSection<'_>,
        _: &FlintWorld,
        files: &InputFiles,
    ) -> Option<OwnedInput> {
        let InputSection::Written(section) = section else {
            return None;
        };
        let bytes = files.get(TRAILS_BIN)?;
        Some(Box::new(replay::store(section, bytes)?))
    }

    fn knobs(&self) -> &'static [Knob] {
        &[]
    }

    fn knob_mut(&mut self, _: &str) -> Option<KnobMut<'_>> {
        None
    }

    fn models(&self) -> Option<&dyn FeatureModels> {
        None
    }

    fn models_mut(&mut self) -> Option<&mut dyn FeatureModels> {
        None
    }
}

#[cfg(test)]
mod shader_tests {
    use super::*;

    /// `trail.wgsl` is valid WGSL, its two blocks are the size the renderer
    /// writes, and a fragment has its point's `birth`, which is what a
    /// reveal (`set_trail_reveal`) cuts by.
    #[test]
    fn the_shader_is_valid_and_a_fragment_knows_when_its_point_was_laid() {
        let source = &source();
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("trail.wgsl validates");
        let members = |name: &str| {
            module
                .types
                .iter()
                .find_map(|(_, t)| match (&t.name, &t.inner) {
                    (Some(n), naga::TypeInner::Struct { members, span }) if n == name => {
                        Some((members.clone(), *span as usize))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no struct {name}"))
        };
        assert_eq!(members("TrailCamera").1, CAMERA_BLOCK);
        assert_eq!(members("TrailSlot").1, SLOT_BLOCK);
        let reveal = members("TrailCamera").0;
        let reveal = reveal.last().expect("a member");
        assert_eq!(reveal.name.as_deref(), Some("reveal"));
        assert_eq!(reveal.offset as usize, CAMERA_BLOCK - 16);
        // What the vertex stage hands the fragment stage carries `birth`
        assert!(members("VertexOutput")
            .0
            .iter()
            .any(|m| m.name.as_deref() == Some("birth")));
        let fragment = module
            .entry_points
            .iter()
            .find(|e| e.name == "fs_trail")
            .expect("fs_trail");
        let drops = fragment
            .function
            .body
            .iter()
            .any(|s| !matches!(s, naga::Statement::Emit(_)))
            && source.contains("discard;");
        assert!(drops, "the fragment stage drops what is past the reveal");
        // The veils are the core's four stages over the shader's two
        // answers (#2345): the module has them from `wgsl::COVERAGE`, and
        // trail.wgsl declares no veil stage of its own
        for stage in [
            "fs_veil",
            "fs_veil_light",
            "fs_fog_veil",
            "fs_fog_veil_light",
        ] {
            assert!(
                module.entry_points.iter().any(|e| e.name == stage),
                "{stage}"
            );
            assert!(!include_str!("trail.wgsl").contains(&format!("fn {stage}(")));
        }
        let own = include_str!("trail.wgsl");
        assert!(own.contains("fn coverage_of(") && own.contains("fn light_coverage_of("));
    }
}
