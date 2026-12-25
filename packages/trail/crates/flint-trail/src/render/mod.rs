//! The trails' render feature (ADR 0141): it draws the [`TrailStore`] a
//! host lends it for the frame, and with none lent draws nothing.
//!
//! One storage buffer mirrors the store's arena, a point once (#2366): a
//! frame uploads the store's dirty ranges (a ribbon's head and the point
//! behind it), or everything when the buffer is new, grew, or missed a
//! frame of changes. The vertex stage pulls each point twice, once a side.
//! Each chunk of each ribbon is one triangle strip, drawn as one instance
//! that reads its strip from a second buffer and its ribbon's style from a
//! third. A steady frame makes no GPU object.
//!
//! The strips are listed again for each camera ([`RenderFeature::camera`]):
//! a strip whose box is off screen is left out, and one whose points lie
//! close together on screen is drawn at every second, fourth, ... point,
//! as far as its chords stay within [`STRAY_PIXELS`] of the curve, so a far
//! or straight ribbon costs the triangles its pixels need and no more.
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

use crate::store::{Reveal, TrailBlend, TrailDraw, TrailPoint, TrailStore, CHUNK_POINTS};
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

/// How far a thinned strip may stray from the points it leaves out, in
/// pixels: a strip is drawn at every second point, or fourth, ..., while
/// its chords stay this close to the curve its points lay
/// ([`TrailDraw::stray`]). A straight run thins the most; a tight curve
/// near the eye not at all.
pub const STRAY_PIXELS: f32 = 0.25;

/// The longest a thinned strip's chords grow on screen, in pixels: a
/// ribbon's colour and width change along it by its points' ages, which a
/// chord interpolates.
const LONGEST_CHORD: f32 = 32.0;

/// The most a strip is thinned: every this many points.
const MOST_STRIDE: u32 = 32;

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
    /// Group 1: the points, the strips, the slots.
    arena_layout: wgpu::BindGroupLayout,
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
                    buffers: &[],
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

/// A strip as `trail.wgsl` reads it: its first point, its last, its
/// stride and how far past the first the second point drawn is
/// (`TrailDraw::thinned`, the stride low), its slot.
type StripGpu = [u32; 4];

/// A storage buffer of at least `bytes` (rounded up to a power of two).
fn storage(device: &wgpu::Device, label: &str, bytes: usize) -> (CountedBuffer, usize) {
    let capacity = bytes.next_power_of_two().max(4096);
    let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some(label),
        size: capacity as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    (buffer, capacity)
}

/// The four planes a point in view is inside of (left, right, bottom, top),
/// each `[normal, offset]` with a unit normal, so a point's distance in
/// front of one is metres; and the row of `view_proj` that gives a point's
/// clip w.
fn view_planes(m: &[[f32; 4]; 4]) -> ([[f32; 4]; 4], [f32; 4]) {
    let row = |r: usize| [m[0][r], m[1][r], m[2][r], m[3][r]];
    let (x, y, w) = (row(0), row(1), row(3));
    let plane = |s: f32, a: [f32; 4]| {
        let p = [
            w[0] + s * a[0],
            w[1] + s * a[1],
            w[2] + s * a[2],
            w[3] + s * a[3],
        ];
        let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-12);
        [p[0] / len, p[1] / len, p[2] / len, p[3] / len]
    };
    (
        [plane(1.0, x), plane(-1.0, x), plane(1.0, y), plane(-1.0, y)],
        w,
    )
}

/// The least and most of `a . p + a[3]` over the box `lo..hi`.
fn span_over(a: [f32; 4], lo: [f32; 3], hi: [f32; 3]) -> (f32, f32) {
    let mut mid = a[3];
    let mut reach = 0.0;
    for i in 0..3 {
        mid += a[i] * (lo[i] + hi[i]) * 0.5;
        reach += a[i].abs() * (hi[i] - lo[i]) * 0.5;
    }
    (mid - reach, mid + reach)
}

/// How a strip is drawn from a camera: `None` when it is out of view, else
/// the stride its points are thinned to. `reach` is how far its ribbon
/// spreads from its points (half its widest width, metres) and
/// `min_pixels` the least it is drawn across; `pixel_scale` is the
/// metres a pixel spans at clip w 1 (2 / (height x the projection's
/// vertical scale)).
fn strip_view(
    d: &TrailDraw,
    planes: &[[f32; 4]; 4],
    w_row: [f32; 4],
    pixel_scale: f32,
    reach: f32,
    min_pixels: f32,
) -> Option<u32> {
    let (near_w, far_w) = span_over(w_row, d.lo, d.hi);
    if far_w <= 0.0 {
        // All of it behind the eye
        return None;
    }
    // A far ribbon is held to `min_pixels` across, wider than its width
    let margin = reach + min_pixels * 0.5 * far_w.max(0.0) * pixel_scale + 1e-3;
    if planes.iter().any(|p| span_over(*p, d.lo, d.hi).1 < -margin) {
        return None;
    }
    if d.step <= 0.0 || near_w <= 1e-3 {
        return Some(1);
    }
    // Its longest segment in pixels where it is nearest: no longer from
    // any side
    let apart = d.step / (near_w * pixel_scale);
    let mut stride = 1;
    while stride < MOST_STRIDE {
        let next = stride * 2;
        if d.stray(next, apart) > STRAY_PIXELS || apart * next as f32 > LONGEST_CHORD {
            break;
        }
        stride = next;
    }
    Some(stride)
}

/// The trails' render feature.
#[derive(Default)]
pub struct TrailFeature {
    pipelines: Option<Pipelines>,
    veils: Option<Veils>,
    camera: Option<(CountedBuffer, wgpu::BindGroup)>,
    /// The arena, and how many bytes it holds.
    points: Option<(CountedBuffer, usize)>,
    /// The camera's strips, and how many bytes the buffer holds.
    strips: Option<(CountedBuffer, usize)>,
    /// Each ribbon's style, and how many bytes the buffer holds.
    slots: Option<(CountedBuffer, usize)>,
    /// Group 1 over the three; `None` when one of them was made again.
    arena: Option<wgpu::BindGroup>,
    /// The store and the revision of it the buffer mirrors.
    seen: Option<(u64, u64)>,
    draws: Vec<TrailDraw>,
    /// Each slot's reach (half its widest width) and least pixels across,
    /// which the strips are culled by.
    reach: Vec<(f32, f32)>,
    /// The strips the camera sees, `alpha` ones first, and how many
    /// vertices each draws.
    listed: Vec<StripGpu>,
    vertices: Vec<u32>,
    /// How many of `listed` are `alpha`.
    alpha_strips: usize,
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

    /// The strips the last camera drew, and the points they drew together:
    /// fewer than the store's when strips were off screen or thinned.
    pub fn drawn(&self) -> (usize, u64) {
        let points = self.vertices.iter().map(|&v| v as u64 / 2).sum();
        (self.listed.len(), points)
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
        let points = store.points();
        let size = std::mem::size_of::<TrailPoint>();
        let mut all = self.seen.map(|(uid, _)| uid) != Some(store.uid());
        let bytes = std::mem::size_of_val(points);
        if self.points.as_ref().is_none_or(|(_, held)| *held < bytes) {
            let at_least = bytes.max(CHUNK_POINTS * size * 8);
            self.points = Some(storage(device, "Trail points", at_least));
            self.arena = None;
            all = true;
        }
        let Some((buffer, _)) = &self.points else {
            return;
        };
        let revision = store.revision();
        let seen = self.seen.map_or(0, |(_, r)| r);
        if all || (revision != seen && revision != seen + 1) {
            queue.write_buffer_counted(buffer, 0, bytemuck::cast_slice(points));
        } else if revision == seen + 1 {
            for &(start, end) in store.dirty() {
                let (start, end) = (start as usize, (end as usize).min(points.len()));
                if start < end {
                    queue.write_buffer_counted(
                        buffer,
                        (start * size) as u64,
                        bytemuck::cast_slice(&points[start..end]),
                    );
                }
            }
        }
        self.seen = Some((store.uid(), revision));
    }

    /// Each ribbon's style into its slot, one write.
    fn upload_slots(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, store: &TrailStore) {
        let styles = store.slots();
        self.reach.clear();
        if styles.is_empty() {
            return;
        }
        self.scratch.clear();
        for s in styles {
            let slot = SlotGpu {
                color: s.color,
                color_end: s.color_end,
                shape: [s.width, s.width_end, s.lifetime, s.min_pixels],
                light: [s.brightness, 0.0, 0.0, 0.0],
            };
            self.scratch.extend_from_slice(bytemuck::bytes_of(&slot));
            self.reach.push((
                s.width.max(s.width_end).max(0.0) * 0.5,
                s.min_pixels.max(0.0),
            ));
        }
        if self
            .slots
            .as_ref()
            .is_none_or(|(_, held)| *held < self.scratch.len())
        {
            self.slots = Some(storage(device, "Trail slots", self.scratch.len()));
            self.arena = None;
        }
        if let Some((buffer, _)) = &self.slots {
            queue.write_buffer_counted(buffer, 0, &self.scratch);
        }
    }

    /// The strips `view_proj` sees, thinned for a view `height` pixels tall
    /// whose projection's vertical scale is `scale`: `alpha` ones first.
    fn list(&mut self, view_proj: &[[f32; 4]; 4], height: f32, scale: f32) {
        self.listed.clear();
        self.vertices.clear();
        let (planes, w_row) = view_planes(view_proj);
        let pixel_scale = 2.0 / (height * scale).max(1e-4);
        for blend in [TrailBlend::Alpha, TrailBlend::Additive] {
            for d in self.draws.iter().filter(|d| d.blend == blend) {
                let (reach, min_pixels) = self
                    .reach
                    .get(d.slot as usize)
                    .copied()
                    .unwrap_or((0.0, 0.0));
                let Some(stride) = strip_view(d, &planes, w_row, pixel_scale, reach, min_pixels)
                else {
                    continue;
                };
                let (next, count) = d.thinned(stride);
                self.listed.push([
                    d.first,
                    d.first + d.count - 1,
                    stride | (next << 16),
                    d.slot,
                ]);
                self.vertices.push(count * 2);
            }
            if blend == TrailBlend::Alpha {
                self.alpha_strips = self.listed.len();
            }
        }
    }

    /// Group 1 over the points, the strips and the slots, made again when
    /// one of them was.
    fn bind_arena(&mut self, device: &wgpu::Device) {
        if self.arena.is_some() {
            return;
        }
        let (Some(p), Some((points, _)), Some((strips, _)), Some((slots, _))) =
            (&self.pipelines, &self.points, &self.strips, &self.slots)
        else {
            return;
        };
        fn entry(binding: u32, buffer: &CountedBuffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }
        }
        self.arena = Some(
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Trail arena"),
                layout: &p.arena_layout,
                entries: &[entry(0, points), entry(1, strips), entry(2, slots)],
            }),
        );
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
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Trail camera"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(CAMERA_BLOCK as u64),
                },
                count: None,
            }],
        });
        // The points, the strips and the slots, which only the vertex stage reads
        let read = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let arena_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Trail arena"),
            entries: &[read(0), read(1), read(2)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Trails"),
            bind_group_layouts: &[Some(&camera_layout), Some(&arena_layout)],
            immediate_size: 0,
        });
        let make = |label: &str, blend: TrailBlend| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_trail"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_trail"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: cx.format,
                        blend: Some(Self::blend_state(blend)),
                        // The blend keeps the target's alpha, so it is left
                        // unwritten: on an integrated GPU blending the
                        // half-float target's alpha cost the bench 0.09 ms
                        // of its 0.58 (#2366)
                        write_mask: wgpu::ColorWrites::COLOR,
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
            arena_layout,
            module,
            layout,
        });
        // Made again from these the first frame with a ribbon
        self.veils = None;
        self.arena = None;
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
                    // Before the camera culls and thins them
                    triangles: mine.map(|d| (d.count - 1) * 2).sum(),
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
        // The projection's vertical scale is the length of the clip row
        // that carries y, the view's rotation being orthonormal
        let m = cx.view_proj;
        let scale = (m[0][1] * m[0][1] + m[1][1] * m[1][1] + m[2][1] * m[2][1]).sqrt();
        // The strips this camera sees, thinned for it
        self.list(&m, cx.size.1 as f32, scale);
        let bytes = std::mem::size_of_val(self.listed.as_slice());
        if self.strips.as_ref().is_none_or(|(_, held)| *held < bytes) {
            self.strips = Some(storage(cx.device, "Trail strips", bytes));
            self.arena = None;
        }
        if let Some((strips, _)) = &self.strips {
            if bytes > 0 {
                cx.queue
                    .write_buffer_counted(strips, 0, bytemuck::cast_slice(&self.listed));
            }
        }
        self.bind_arena(cx.device);
        let Some((buffer, _)) = &self.camera else {
            return;
        };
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
        let (Some(pipelines), Some((_, camera)), Some(arena)) =
            (&self.pipelines, &self.camera, &self.arena)
        else {
            return;
        };
        let veils = self.veils.as_ref();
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
            cx.pass.set_bind_group(0, camera, &[]);
            cx.pass.set_bind_group(1, arena, &[]);
            let strips = match blend {
                TrailBlend::Alpha => 0..self.alpha_strips,
                TrailBlend::Additive => self.alpha_strips..self.listed.len(),
            };
            // Each strip an instance, which finds its points by its index
            for s in strips {
                let s32 = s as u32;
                cx.pass.draw(0..self.vertices[s], s32..s32 + 1);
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
        files.put(TRAILS_BIN, bytemuck::cast_slice(store.points()).to_vec());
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
mod strip_tests {
    use super::*;

    /// A camera at the origin looking down -Z, 60 degrees tall, 16:9, as
    /// wgpu's clip space has it (depth 0..1), column-major.
    fn view_proj() -> [[f32; 4]; 4] {
        let (near, far) = (0.1f32, 1000.0f32);
        let f = 1.0 / (30.0f32.to_radians()).tan();
        [
            [f / (16.0 / 9.0), 0.0, 0.0, 0.0],
            [0.0, f, 0.0, 0.0],
            [0.0, 0.0, far / (near - far), -1.0],
            [0.0, 0.0, near * far / (near - far), 0.0],
        ]
    }

    /// A strip whose segments are at most `step` long, turning `turn`
    /// radians each, in a box `size` either side of `at`.
    fn curve(at: [f32; 3], size: f32, step: f32, turn: f32) -> TrailDraw {
        TrailDraw {
            first: 0,
            count: 64,
            slot: 0,
            blend: TrailBlend::Additive,
            lo: [at[0] - size, at[1] - size, at[2] - size],
            hi: [at[0] + size, at[1] + size, at[2] + size],
            step,
            turn,
        }
    }

    fn strip(at: [f32; 3], size: f32, step: f32) -> TrailDraw {
        curve(at, size, step, 0.05)
    }

    /// How `d` is drawn from `view_proj` at 1080 pixels tall, a ribbon 0.1 m
    /// wide and held to 1.5 pixels.
    fn seen(d: &TrailDraw) -> Option<u32> {
        let m = view_proj();
        let (planes, w) = view_planes(&m);
        let pixel_scale = 2.0 / (1080.0 * m[1][1]);
        strip_view(d, &planes, w, pixel_scale, 0.05, 1.5)
    }

    /// A strip behind the eye, or off past an edge of the view by more than
    /// its ribbon spreads, is left out; one in view, or across an edge, or
    /// whose ribbon reaches into view from just outside, is drawn.
    #[test]
    fn a_strip_out_of_view_is_left_out() {
        assert!(seen(&strip([0.0, 0.0, -10.0], 1.0, 0.1)).is_some());
        assert!(seen(&strip([0.0, 0.0, 10.0], 1.0, 0.1)).is_none(), "behind");
        // The view reaches 10.26 m either side of its middle at 10 m, and
        // 5.77 m up and down
        assert!(
            seen(&strip([30.0, 0.0, -10.0], 1.0, 0.1)).is_none(),
            "right"
        );
        assert!(
            seen(&strip([0.0, -20.0, -10.0], 1.0, 0.1)).is_none(),
            "below"
        );
        assert!(
            seen(&strip([10.5, 0.0, -10.0], 1.0, 0.1)).is_some(),
            "across the edge"
        );
        // At 20 m the edge is 20.53 m out. A point 2 cm past it: its ribbon,
        // 5 cm and more either side, reaches in. A metre past: it doesn't
        assert!(seen(&strip([20.55, 0.0, -20.0], 0.0, 0.1)).is_some());
        assert!(seen(&strip([21.53, 0.0, -20.0], 0.0, 0.1)).is_none());
        // Around the eye: drawn, every point
        assert_eq!(seen(&strip([0.0, 0.0, 0.0], 5.0, 0.1)), Some(1));
    }

    /// A strip is drawn at every second, fourth, ... point while its chords
    /// stay within `STRAY_PIXELS` of the points it leaves out, judged where
    /// it is nearest, and while they are at most `LONGEST_CHORD` long; never
    /// fewer than every 32nd.
    #[test]
    fn a_far_or_straight_strip_is_drawn_at_fewer_points() {
        // A pixel spans 1.07 mm at 1 m. Points 10 cm apart at 30 m are 3.1
        // pixels apart; turning 0.05 a point, every 2nd strays 0.08 pixels
        // and every 4th 0.31
        assert_eq!(seen(&strip([0.0, 0.0, -30.0], 0.0, 0.1)), Some(2));
        // At 300 m, 0.31 apart: every 8th strays 0.12, every 16th 0.5
        assert_eq!(seen(&strip([0.0, 0.0, -300.0], 0.0, 0.1)), Some(8));
        // A sharp turn is drawn at every point
        assert_eq!(seen(&curve([0.0, 0.0, -30.0], 0.0, 0.1, 0.5)), Some(1));
        // Straight, it strays nowhere: its chords' length is what holds it,
        // 9.4 pixels apart at 10 m, 18.7 every 2nd, 37 every 4th
        assert_eq!(seen(&curve([0.0, 0.0, -10.0], 0.0, 0.1, 0.0)), Some(2));
        assert_eq!(
            seen(&curve([0.0, 0.0, -300.0], 0.0, 0.1, 0.0)),
            Some(MOST_STRIDE)
        );
        // It is judged where its box is nearest, not its middle: 8 m away,
        // 11.7 pixels apart, every 2nd strays 0.29
        assert_eq!(seen(&strip([0.0, 0.0, -30.0], 22.0, 0.1)), Some(1));
        // A strip that knows no step (its head alone) is drawn whole
        assert_eq!(seen(&strip([0.0, 0.0, -300.0], 0.0, 0.0)), Some(1));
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
