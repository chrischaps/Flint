//! Impostors for distant trees (#1892): a render feature that draws every
//! scattered tree of a kind past its handover distance as one card a tree,
//! in one instanced draw a kind, with no item and no entity walked.
//!
//! **A kind** is a model a scatter rule with an `impostor` places: its
//! atlas ([`bake::atlas_of`], baked on the CPU on first load and kept on
//! the disk by the model's bytes), its material's metal and roughness, and
//! every placement as an [`ImpostorInstance`] (origin, scale, yaw and its
//! handover band), uploaded once at the bind, grouped into [`TILE`]-metre
//! squares of ground. Nothing is written a tree a frame: the vertex stage
//! folds away a card nearer than its band's start.
//!
//! **Each camera draws the tiles nearest first** ([`Tile`], at `camera`):
//! those in its view and not wholly nearer than their trees' bands start,
//! sorted by distance, a draw a tile. Alpha-tested cards discard, so their
//! depth is written late; drawn far first, every nearer card shaded over
//! the farther ones (50,000 pines from the Mountain's lip cost 2.8 ms over
//! the bare slope in placement order). Near first, the depth test turns
//! the hidden ones away before they shade. The CPU's share is a frustum
//! test and a sort of a few hundred tiles.
//!
//! **The handover** is lod_fade.wgsl's: the tree's mesh (a `lod.fade`
//! copy of the core's instanced draw) keeps a pixel while the pixel's
//! dither threshold is at least how far through the band the tree is, and
//! the card takes the rest, so across the band the two trade pixels and
//! neither pops.
//!
//! Its places, both labelled `Impostors`:
//!
//! | place | what |
//! |---|---|
//! | `BeforeShadows` | the frame's eye and the sun's direction into the one uniform every draw of the frame reads (a buffer holds its last write when the frame is submitted, so they are written once, before anything draws) |
//! | `InShadows` | the cards facing the sun into each of its cascades, only where they are impostors (the mesh casts until its draw distance) |
//! | `Scene(Opaque(20))` | the cards, after the opaque meshes (so a near mesh's depth saves their fill): one listed draw a kind |

pub mod bake;

use bytemuck::{Pod, Zeroable};
use flint_ecs::FlintWorld;
use flint_render::feature::*;
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::TrustedShader;
use std::sync::Arc;

/// The feature's name, and its capture section's.
pub const NAME: &str = "impostors";

/// Its places' one label: F2, a GPU debugger's groups, the pass knobs and
/// the frame's description.
const LABEL: &str = "Impostors";

static PLACES: [PlaceAt; 3] = [
    PlaceAt {
        place: Place::BeforeShadows,
        label: LABEL,
    },
    PlaceAt {
        place: Place::InShadows,
        label: LABEL,
    },
    PlaceAt {
        place: Place::Scene(Band::Opaque(20)),
        label: LABEL,
    },
];

/// The feature's module: the meshes' lighting and vertex side from the
/// core's prelude, the handover's dither, then its own stages.
pub fn source() -> String {
    use flint_render::wgsl::*;
    compose(&[
        LIGHTS,
        LIGHT_BINDINGS,
        BRDF,
        SHADOWS,
        DIRECT_LIGHT,
        TONEMAP,
        MESH_VERTEX,
        LOD_FADE,
        include_str!("impostor_shader.wgsl"),
    ])
}

/// One tree as the cards read it (`ImpostorInstance` in the WGSL).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct ImpostorInstance {
    /// Its origin in the world, and its uniform scale.
    pub base: [f32; 4],
    /// cos and sin of its yaw about +Y, and its handover band: metres from
    /// the camera to its origin where the card starts and finishes taking
    /// over. A band that always holds (`[-2, -1]`, [`ALWAYS`]) is a tree
    /// drawn only as its card.
    pub turn: [f32; 4],
    /// Its rank among its kind (0..1, from its name, so it keeps it while
    /// the forest round it changes) and the distance its rule starts
    /// thinning at (0: never; [`ImpostorInstance::thinned`]), then unused.
    pub thin: [f32; 4],
}

/// Shadow layers with a view of their own: the sun's cascades come first
/// (flint-render's `shadow::SHADOW_LAYERS` has the spot's and point's
/// after them, which the cards never cast into).
const SHADOW_VIEWS: usize = 4;

/// A tile's side, in metres: the squares of ground a kind's trees are
/// grouped in, which a camera culls and orders.
pub const TILE: f32 = 128.0;

/// A far ring's tile side (#1944): its cards stand kilometres off, where a
/// 128 m square is a few pixels, and a tile in view is a draw.
pub const FAR_TILE: f32 = 512.0;

/// The band of a tree with no mesh: past its end from anywhere.
pub const ALWAYS: [f32; 2] = [-2.0, -1.0];

impl ImpostorInstance {
    /// A tree at `origin` (world), `scale`, turned `yaw_degrees` about +Y,
    /// handed over between `band[0]` and `band[1]` metres.
    pub fn new(origin: [f32; 3], scale: f32, yaw_degrees: f32, band: [f32; 2]) -> Self {
        let (s, c) = yaw_degrees.to_radians().sin_cos();
        Self {
            base: [origin[0], origin[1], origin[2], scale],
            turn: [c, s, band[0], band[1]],
            thin: [0.0; 4],
        }
    }

    /// Thinned past `from` metres (times the draw-distance scale): kept
    /// while `rank` (0..1) is under `from / distance`, as the shader does.
    pub fn thinned(mut self, rank: f32, from: f32) -> Self {
        self.thin = [rank.clamp(0.0, 1.0), from.max(0.0), 0.0, 0.0];
        self
    }

    /// How much of the tree a camera `distance` metres off draws (0: none,
    /// 1: whole) and how much wider than its scale: the shader's thinning.
    pub fn shown_at(&self, distance: f32) -> (f32, f32) {
        let [rank, from, ..] = self.thin;
        if from <= 0.0 {
            return (1.0, 1.0);
        }
        let keep = (from / distance.max(1e-3)).min(1.0);
        let shown = ((keep * (1.0 + THIN_SHRINK) - rank) / (keep * THIN_SHRINK)).clamp(0.0, 1.0);
        (shown, (1.0 / keep.sqrt()).min(MAX_WIDEN))
    }
}

/// How far under its rank a tree's keep falls, as a share, while it
/// shrinks away (the shader's `THIN_SHRINK`): whole while the keep is at
/// least its rank, gone at rank / 1.3. The scatter's, which a far ring's
/// placing reads too (#1944).
pub use crate::scatter::THIN_SHRINK;

/// The most a thinned forest's survivors widen (the shader's `MAX_WIDEN`).
pub const MAX_WIDEN: f32 = 1.5;

/// A kind's uniforms (`ImpostorKind`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct KindUniforms {
    center: [f32; 4],
    params: [f32; 4],
    extent: [f32; 4],
}

/// The frame's eye and light (`ImpostorFrame`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
struct FrameUniforms {
    eye: [f32; 4],
    light: [f32; 4],
}

/// What a kind is made of before it reaches the GPU.
pub struct ImpostorKind {
    /// The model, as its trees' `model.asset` names it.
    pub model: String,
    pub atlas: bake::Atlas,
    pub trees: Vec<ImpostorInstance>,
    /// A far ring's trees (#1944): cast no shadow (the ring casts none),
    /// grouped in [`FAR_TILE`] squares.
    pub far: bool,
}

/// A square of ground's trees of one kind: a range of its instances, the
/// box their cards fill, and the nearest any of them starts its handover.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub range: std::ops::Range<u32>,
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// The least band start of its trees (negative for cards alone): a
    /// camera nearer than this to every point of the box draws none of it.
    pub from: f32,
}

/// `trees` ordered by their [`TILE`] square (row by row in z, then x, each
/// keeping their order) and each square's [`Tile`]: a card reaches `reach`
/// times its tree's scale from its origin, `center_y` up.
pub fn tile(trees: &mut [ImpostorInstance], reach: f32, center_y: f32) -> Vec<Tile> {
    tile_by(trees, reach, center_y, TILE)
}

/// [`tile`] in squares of `side` metres.
pub fn tile_by(trees: &mut [ImpostorInstance], reach: f32, center_y: f32, side: f32) -> Vec<Tile> {
    let key = |t: &ImpostorInstance| {
        (
            (t.base[2] / side).floor() as i64,
            (t.base[0] / side).floor() as i64,
        )
    };
    trees.sort_by_key(key);
    let mut tiles: Vec<Tile> = Vec::new();
    let mut last = None;
    for (i, t) in trees.iter().enumerate() {
        let k = key(t);
        let s = t.base[3];
        let (lo, hi) = (
            [
                t.base[0] - reach * s,
                t.base[1] + (center_y - reach) * s,
                t.base[2] - reach * s,
            ],
            [
                t.base[0] + reach * s,
                t.base[1] + (center_y + reach) * s,
                t.base[2] + reach * s,
            ],
        );
        if last != Some(k) {
            tiles.push(Tile {
                range: i as u32..i as u32,
                min: lo,
                max: hi,
                from: f32::INFINITY,
            });
            last = Some(k);
        }
        let tile = tiles.last_mut().expect("pushed");
        tile.range.end = i as u32 + 1;
        for a in 0..3 {
            tile.min[a] = tile.min[a].min(lo[a]);
            tile.max[a] = tile.max[a].max(hi[a]);
        }
        tile.from = tile.from.min(t.turn[2]);
    }
    tiles
}

/// The tiles a camera at `eye` draws, nearest first: in `frustum`, and not
/// all of them nearer than their trees' bands start (times `scale`).
pub fn tiles_in_order(
    tiles: &[Tile],
    eye: [f32; 3],
    frustum: &flint_render::Frustum,
    scale: f32,
) -> Vec<u32> {
    let mut drawn: Vec<(f32, u32)> = tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| frustum.aabb_visible(t.min, t.max))
        .filter_map(|(i, t)| {
            let (mut near, mut far) = (0.0f32, 0.0f32);
            for ((e, lo), hi) in eye.iter().zip(t.min).zip(t.max) {
                let n = (lo - e).max(0.0).max(e - hi);
                let f = (e - lo).abs().max((hi - e).abs());
                near += n * n;
                far += f * f;
            }
            // Every tree in it still its mesh: nothing to draw
            if t.from >= 0.0 && far.sqrt() < t.from * scale {
                return None;
            }
            Some((near.sqrt(), i as u32))
        })
        .collect();
    drawn.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    drawn.into_iter().map(|(_, i)| i).collect()
}

/// A kind on the GPU.
struct GpuKind {
    /// The terrain whose scatter placed its trees (a scene may hold
    /// several, #1888): what a rebake of that terrain replaces.
    owner: flint_core::EntityId,
    model: String,
    count: u32,
    /// Into the sun's cascades: not a far ring's (#1944).
    casts: bool,
    tiles: Vec<Tile>,
    /// This camera's tiles, nearest first.
    order: Vec<u32>,
    bind: wgpu::BindGroup,
    // Kept alive for the bind group, and counted (`texture_bytes`)
    textures: [wgpu::Texture; 2],
    _buffers: [CountedBuffer; 2],
}

/// The scene and shadow pipelines and the kinds' group layout.
pub struct ImpostorPipelines {
    scene: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    kind_layout: wgpu::BindGroupLayout,
}

impl ImpostorPipelines {
    fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
        layouts: &FeatureLayouts<'_>,
    ) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Impostor Shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let kind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Impostor Kind Layout"),
            entries: &[
                uniform(0),
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                uniform(5),
            ],
        });
        let scene_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Impostor Pipeline Layout"),
            bind_group_layouts: &[
                Some(layouts.transform),
                Some(&kind_layout),
                Some(layouts.lights),
            ],
            immediate_size: 0,
        });
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Impostor Shadow Pipeline Layout"),
            bind_group_layouts: &[Some(layouts.transform), Some(&kind_layout)],
            immediate_size: 0,
        });
        let primitive = wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            // A card always faces its eye; neither side is culled
            cull_mode: None,
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        };
        let scene = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Impostor Pipeline"),
            layout: Some(&scene_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_impostor"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_impostor"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive,
            depth_stencil: Some(targets::depth(true)),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let shadow = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Impostor Shadow Pipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_impostor_shadow"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_impostor_shadow"),
                targets: &[],
                compilation_options: Default::default(),
            }),
            primitive,
            // The shadow casters' depth state (flint-render's shadow.rs)
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            scene,
            shadow,
            kind_layout,
        }
    }
}

/// The impostors' render feature.
#[derive(Default)]
pub struct ImpostorFeature {
    pipelines: Option<Arc<ImpostorPipelines>>,
    /// The build failed once: an MSAA change doesn't try again.
    failed: bool,
    transform_layout: Option<wgpu::BindGroupLayout>,
    kinds: Vec<GpuKind>,
    /// The frame's eye and light, shared by every kind's group.
    frame: Option<CountedBuffer>,
    frame_now: FrameUniforms,
    /// The camera's view (group 0 of the scene draw).
    view: Option<(CountedBuffer, wgpu::BindGroup)>,
    /// Each shadow layer's view, made as layers are met.
    shadow_views: Vec<Option<(CountedBuffer, wgpu::BindGroup)>>,
}

impl ImpostorFeature {
    /// The maker the package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::<ImpostorFeature>::default()
    }

    /// Whether it draws: kinds with trees, on a device with the pipelines.
    pub fn drawing(&self) -> bool {
        self.pipelines.is_some() && self.kinds.iter().any(|k| k.count > 0)
    }

    /// How many trees each kind draws, by model.
    pub fn counts(&self) -> Vec<(String, u32)> {
        self.kinds
            .iter()
            .map(|k| (k.model.clone(), k.count))
            .collect()
    }

    /// Forget every kind (the next scene).
    pub fn clear(&mut self) {
        self.kinds.clear();
    }

    /// Forget the kinds the terrain `owner` placed (its rebake), keeping
    /// every other terrain's.
    pub fn forget(&mut self, owner: flint_core::EntityId) {
        self.kinds.retain(|k| k.owner != owner);
    }

    /// Upload `kinds`, the terrain `owner`'s trees, after those already
    /// in. A device without the pipelines keeps none and says so.
    pub fn add_kinds(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        owner: flint_core::EntityId,
        kinds: Vec<ImpostorKind>,
    ) {
        let Some(pipelines) = self.pipelines.clone() else {
            if !kinds.is_empty() {
                tracing::warn!(
                    "impostors: this renderer has no impostor pipeline, so far trees aren't drawn"
                );
            }
            return;
        };
        let frame = self
            .frame
            .get_or_insert_with(|| {
                device.create_buffer_counted(&wgpu::BufferDescriptor {
                    label: Some("Impostor Frame Uniforms"),
                    size: std::mem::size_of::<FrameUniforms>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .clone();
        for kind in kinds {
            if kind.trees.is_empty() {
                continue;
            }
            self.kinds
                .push(upload_kind(device, queue, &pipelines, &frame, owner, kind));
        }
    }

    /// The core's transform layout's group over a buffer of its own.
    fn view_group(
        &self,
        device: &wgpu::Device,
        label: &str,
    ) -> Option<(CountedBuffer, wgpu::BindGroup)> {
        let layout = self.transform_layout.as_ref()?;
        let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some(label),
            size: std::mem::size_of::<TransformUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Some((buffer, bind))
    }
}

/// A kind's atlas, uniforms and trees on the GPU, in one group.
fn upload_kind(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipelines: &ImpostorPipelines,
    frame: &wgpu::Buffer,
    owner: flint_core::EntityId,
    mut kind: ImpostorKind,
) -> GpuKind {
    let shape = kind.atlas.images.shape;
    let reach = shape.radius + shape.center[0].abs().max(shape.center[2].abs());
    let side = if kind.far { FAR_TILE } else { TILE };
    let tiles = tile_by(&mut kind.trees, reach, shape.center[1], side);
    let size = wgpu::Extent3d {
        width: shape.size(),
        height: shape.size(),
        depth_or_array_layers: 1,
    };
    let atlas = |label: &str, format, bytes: &[u8]| {
        device.create_texture_with_data_counted(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: shape.levels(),
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytes,
        )
    };
    let albedo = atlas(
        "Impostor Albedo Atlas",
        wgpu::TextureFormat::Rgba8UnormSrgb,
        &kind.atlas.images.albedo,
    );
    let normal = atlas(
        "Impostor Normal Atlas",
        wgpu::TextureFormat::Rgba8Unorm,
        &kind.atlas.images.normal,
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Impostor Sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let uniforms = KindUniforms {
        center: [
            shape.center[0],
            shape.center[1],
            shape.center[2],
            shape.radius,
        ],
        params: [
            shape.frames as f32,
            kind.atlas.metallic,
            kind.atlas.roughness,
            0.0,
        ],
        extent: [
            shape.half_extent[0],
            shape.half_extent[1],
            shape.half_extent[2],
            0.0,
        ],
    };
    let kind_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some("Impostor Kind Uniforms"),
        size: std::mem::size_of::<KindUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer_counted(&kind_buffer, 0, bytemuck::bytes_of(&uniforms));
    let trees = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some("Impostor Trees"),
        size: (std::mem::size_of::<ImpostorInstance>() * kind.trees.len()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer_counted(&trees, 0, bytemuck::cast_slice(&kind.trees));
    let albedo_view = albedo.create_view(&Default::default());
    let normal_view = normal.create_view(&Default::default());
    let bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
        label: Some("Impostor Kind"),
        layout: &pipelines.kind_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: kind_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&albedo_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: trees.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: frame.as_entire_binding(),
            },
        ],
    });
    GpuKind {
        owner,
        model: kind.model,
        count: kind.trees.len() as u32,
        casts: !kind.far,
        tiles,
        order: Vec::new(),
        bind,
        textures: [albedo, normal],
        _buffers: [kind_buffer, trees],
    }
}

/// Toward the light a shadow view looks from: its depth axis (the third
/// row of an orthographic view-projection) turned round.
pub fn toward_light(view_proj: &[[f32; 4]; 4]) -> [f32; 3] {
    let row = [-view_proj[0][2], -view_proj[1][2], -view_proj[2][2]];
    let l = (row[0] * row[0] + row[1] * row[1] + row[2] * row[2]).sqrt();
    if l > 0.0 {
        row.map(|c| c / l)
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn identity() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn view_uniforms(view_proj: [[f32; 4]; 4], camera_pos: [f32; 3]) -> TransformUniforms {
    TransformUniforms {
        view_proj,
        model: identity(),
        model_inv_transpose: identity(),
        camera_pos,
        _pad: 0.0,
    }
}

impl RenderFeature for ImpostorFeature {
    fn name(&self) -> &'static str {
        NAME
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &[]
    }

    fn places(&self) -> &'static [PlaceAt] {
        &PLACES
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        self.transform_layout = Some(cx.layouts.transform.clone());
        if self.failed {
            return;
        }
        let (device, format, samples, layouts) = (cx.device, cx.format, cx.samples, &cx.layouts);
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            flint_render::pipeline_cache::shared(device, "scene: impostors", cx.cache_key(), || {
                ImpostorPipelines::new(device, format, samples, layouts)
            })
        }));
        match built {
            Ok(p) => self.pipelines = Some(p),
            Err(_) => {
                tracing::warn!("Impostor pipeline creation failed: far trees aren't drawn");
                self.failed = true;
                self.pipelines = None;
            }
        }
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    /// The last scene's trees go; the terrain's bind adds this scene's.
    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        self.clear();
    }

    fn prepare(&mut self, _: &mut PrepareCx<'_>, _: &FlintWorld, _: &FeatureInputs<'_>) {}

    /// The camera's view and eye.
    fn camera(&mut self, cx: &CameraCx<'_>) {
        if !self.drawing() {
            return;
        }
        if self.view.is_none() {
            self.view = self.view_group(cx.device, "Impostor View Uniforms");
        }
        if let Some((buffer, _)) = &self.view {
            let u = view_uniforms(cx.view_proj, cx.camera_pos);
            cx.queue
                .write_buffer_counted(buffer, 0, bytemuck::cast_slice(&[u]));
        }
        let p = cx.camera_pos;
        self.frame_now.eye = [p[0], p[1], p[2], (cx.tonemapping == 1) as u32 as f32];
        self.frame_now.light[3] = cx.draw_scale;
        let frustum = flint_render::Frustum::from_view_projection(&cx.view_proj);
        for kind in &mut self.kinds {
            kind.order = tiles_in_order(&kind.tiles, cx.camera_pos, &frustum, cx.draw_scale);
        }
        if let Some(frame) = &self.frame {
            cx.queue
                .write_buffer_counted(frame, 0, bytemuck::bytes_of(&self.frame_now));
        }
    }

    /// Before the shadows: a view for each shadow layer the cards may cast
    /// into (made once), and the frame's eye and the sun's direction, which
    /// every draw this frame reads from the one buffer (`camera` writes it
    /// again with the tonemapping flag; the values are the same).
    fn encode(&mut self, place: Place, cx: &mut EncodeCx<'_>) {
        if place != Place::BeforeShadows || !self.drawing() {
            return;
        }
        while self.shadow_views.len() < SHADOW_VIEWS {
            let group = self.view_group(cx.device, "Impostor Shadow View Uniforms");
            self.shadow_views.push(group);
        }
        let p = cx.camera.position;
        self.frame_now.eye[..3].copy_from_slice(&[p.x, p.y, p.z]);
        if let Some(l) = cx.sun_shadows {
            self.frame_now.light[..3].copy_from_slice(&l);
        }
        if let Some(frame) = &self.frame {
            cx.queue
                .write_buffer_counted(frame, 0, bytemuck::bytes_of(&self.frame_now));
        }
    }

    fn records(&self, place: Place) -> Records {
        if !self.drawing() {
            return Records::Idle("no impostors in the scene");
        }
        match place {
            // Two writes of one uniform are the same work as one
            Place::BeforeShadows => Records::Once("writes the frame's eye and sun once"),
            _ => Records::Yes,
        }
    }

    /// Into each of the sun's cascades: a card casts only past its band's
    /// start, and the cascade's own box clips the rest.
    fn casts_into(&self, _layer: usize, from: Option<f32>) -> bool {
        self.drawing() && from.is_some()
    }

    fn grab(&self, _: &mut EncodeCx<'_>) {}

    fn draws_at(&self, _: Place) -> bool {
        self.drawing()
    }

    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        Vec::new()
    }

    /// Each kind's atlas, albedo and normals (#1924).
    fn texture_bytes(&self) -> u64 {
        self.kinds
            .iter()
            .flat_map(|k| &k.textures)
            .map(flint_render::gpu_counts::bytes_of)
            .sum()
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

    /// One draw a kind, of all its trees (those still meshes fold away in
    /// the vertex stage, which the count doesn't see).
    fn listed(&self, place: Place, list: &mut dyn FnMut(Listed)) -> bool {
        if !matches!(place, Place::Scene(_)) {
            return false;
        }
        if self.drawing() {
            for kind in &self.kinds {
                list(Listed {
                    what: LABEL,
                    pipeline: NAME,
                    instances: kind.count,
                    triangles: kind.count * 2,
                });
            }
        }
        true
    }

    fn draw(&self, place: Place, cx: &mut PassCx<'_, '_>) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        match place {
            Place::InShadows => {
                let Some(layer) = cx.shadow_layer else {
                    return;
                };
                let Some(Some((buffer, bind))) = self.shadow_views.get(layer) else {
                    return;
                };
                // The layer's view, in its own buffer (the eye and the sun
                // are the frame's, written before the shadows)
                if let Some(queue) = cx.queue {
                    let u = view_uniforms(cx.view_proj, [0.0; 3]);
                    queue.write_buffer_counted(buffer, 0, bytemuck::cast_slice(&[u]));
                }
                let pass = &mut *cx.pass;
                pass.set_pipeline(&pipelines.shadow);
                pass.set_bind_group(0, bind, &[]);
                for kind in self.kinds.iter().filter(|k| k.casts) {
                    pass.set_bind_group(1, &kind.bind, &[]);
                    pass.draw(0..6, 0..kind.count);
                }
            }
            Place::Scene(_) => {
                let Some((_, view)) = &self.view else {
                    return;
                };
                // Its twin in a replay's overdraw view (#1817)
                let Some(scene) = cx.pipeline(&pipelines.scene) else {
                    return;
                };
                let lights = cx.lights;
                for (k, kind) in self.kinds.iter().enumerate() {
                    if k >= cx.listed_limit {
                        break;
                    }
                    cx.timed(|pass| {
                        pass.set_pipeline(&scene);
                        pass.set_bind_group(0, view, &[]);
                        pass.set_bind_group(1, &kind.bind, &[]);
                        pass.set_bind_group(2, lights, &[]);
                        // Nearest first, so the depth test turns hidden
                        // cards away before they shade
                        for &t in &kind.order {
                            pass.draw(0..6, kind.tiles[t as usize].range.clone());
                        }
                    });
                }
            }
            Place::BeforeShadows | Place::AfterScene | Place::OverFrame | Place::Grab => {}
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_impostor_shader_parses_and_validates() {
        let src = source();
        let module = naga::front::wgsl::parse_str(&src)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    }

    #[test]
    fn the_structs_are_the_sizes_the_shader_declares() {
        assert_eq!(std::mem::size_of::<ImpostorInstance>(), 48);
        assert_eq!(std::mem::size_of::<KindUniforms>(), 48);
        assert_eq!(std::mem::size_of::<FrameUniforms>(), 32);
    }

    /// An orthographic view down the sun's direction: its depth axis turned
    /// round is toward the sun.
    #[test]
    fn a_cascades_depth_axis_points_away_from_the_sun() {
        // Looking along -Y (the sun overhead): depth grows as y falls
        let m = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, -0.01, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 0.5, 1.0],
        ];
        let l = toward_light(&m);
        assert!((l[1] - 1.0).abs() < 1e-6, "{l:?}");
    }

    /// A far ring's cards (#1944) fall into squares of `FAR_TILE`: four
    /// trees across 400 m are one draw, where 128 m squares made them three.
    #[test]
    fn a_far_rings_cards_are_tiled_coarser() {
        let mut trees: Vec<_> = [10.0, 140.0, 300.0, 410.0]
            .iter()
            .map(|&x| ImpostorInstance::new([x, 0.0, 10.0], 1.0, 0.0, ALWAYS))
            .collect();
        assert_eq!(tile(&mut trees.clone(), 3.0, 3.0).len(), 4);
        let far = tile_by(&mut trees, 3.0, 3.0, FAR_TILE);
        assert_eq!(far.len(), 1);
        assert_eq!(far[0].range, 0..4);
    }

    /// Trees fall into their squares with their ranges and boxes, and a
    /// camera draws the squares in view nearest first, none whose trees
    /// are all still meshes.
    #[test]
    fn tiles_are_drawn_nearest_first_and_only_where_cards_are() {
        let mut trees = vec![
            ImpostorInstance::new([10.0, 0.0, 10.0], 1.0, 0.0, [300.0, 340.0]),
            ImpostorInstance::new([500.0, 0.0, 10.0], 1.0, 0.0, [300.0, 340.0]),
            ImpostorInstance::new([20.0, 0.0, 20.0], 1.0, 0.0, [300.0, 340.0]),
            ImpostorInstance::new([900.0, 0.0, 10.0], 1.0, 0.0, ALWAYS),
        ];
        let tiles = tile(&mut trees, 3.0, 3.0);
        assert_eq!(tiles.len(), 3);
        assert_eq!(
            tiles[0].range,
            0..2,
            "the two near the origin share a square"
        );
        assert_eq!(tiles[0].max[1], 6.0);
        assert_eq!(tiles[2].from, ALWAYS[0]);
        // A camera at the origin looking down +x sees all three squares
        let eye = [0.0, 2.0, 10.0];
        let view = flint_render::Camera {
            position: flint_core::Vec3::new(eye[0], eye[1], eye[2]),
            target: flint_core::Vec3::new(100.0, 2.0, 10.0),
            far: 5000.0,
            ..Default::default()
        };
        let frustum = flint_render::Frustum::from_view_projection(&view.view_projection_matrix());
        let order = tiles_in_order(&tiles, eye, &frustum, 1.0);
        // The square at the origin is all meshes from 10 m: left out
        assert_eq!(order, vec![1, 2]);
        // At half the scale its trees hand over by 150 m: 500 m is cards
        let order = tiles_in_order(&tiles, eye, &frustum, 0.5);
        assert_eq!(order, vec![1, 2]);
    }

    /// Past its rule's thinning distance a forest keeps the share of its
    /// trees `from / distance` says, by rank, each leaving tree shrinking
    /// away rather than vanishing, the rest widened to cover.
    #[test]
    fn a_forest_thins_by_rank_with_distance_and_its_trees_shrink_away() {
        let trees: Vec<ImpostorInstance> = (0..1000)
            .map(|i| {
                ImpostorInstance::new([0.0; 3], 1.0, 0.0, [300.0, 340.0])
                    .thinned(i as f32 / 1000.0, 800.0)
            })
            .collect();
        let kept = |d: f32| trees.iter().filter(|t| t.shown_at(d).0 > 0.0).count();
        let whole = |d: f32| trees.iter().filter(|t| t.shown_at(d).0 == 1.0).count();
        assert_eq!(
            whole(500.0),
            1000,
            "nearer than its start: every tree, whole"
        );
        assert_eq!(whole(800.0), 1000);
        // At twice the start half are whole, a few more on their way out
        assert!((500..=501).contains(&whole(1600.0)), "{}", whole(1600.0));
        assert!((600..=660).contains(&kept(1600.0)), "{}", kept(1600.0));
        assert!((250..=251).contains(&whole(3200.0)), "{}", whole(3200.0));
        // The tree ranked 0.3 is whole to 2,666 m (keep 0.3), shrinking at
        // 3,077 m (keep 0.26) and gone by 3,500 m (keep under 0.3 / 1.3)
        let t = trees[300];
        assert_eq!(t.shown_at(2600.0).0, 1.0);
        let going = t.shown_at(3077.0).0;
        assert!(going > 0.0 && going < 1.0, "{going}");
        assert_eq!(t.shown_at(3500.0).0, 0.0);
        // The ones kept widen by the root of the share gone, to a limit
        assert!((t.shown_at(1600.0).1 - 2f32.sqrt()).abs() < 1e-5);
        assert_eq!(trees[0].shown_at(100_000.0).1, MAX_WIDEN);
        // A rule that doesn't thin keeps all at every distance
        let plain = ImpostorInstance::new([0.0; 3], 1.0, 0.0, [300.0, 340.0]);
        assert_eq!(plain.shown_at(100_000.0), (1.0, 1.0));
    }

    /// The yaw the card turns by is the transform's: a tree turned 90
    /// degrees has its +X along -Z (`x' = c x + s z, z' = -s x + c z`).
    #[test]
    fn a_turned_tree_carries_its_cos_and_sin() {
        let t = ImpostorInstance::new([1.0, 2.0, 3.0], 2.0, 90.0, [300.0, 340.0]);
        assert!((t.turn[0]).abs() < 1e-6 && (t.turn[1] - 1.0).abs() < 1e-6);
        assert_eq!(t.base, [1.0, 2.0, 3.0, 2.0]);
        assert_eq!(&t.turn[2..], &[300.0, 340.0]);
    }
}
