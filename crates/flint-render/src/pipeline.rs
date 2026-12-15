//! Render pipeline setup

use crate::gpu_counts::CountedDevice;
use crate::primitives::Vertex;
use crate::TrustedShader;

use bytemuck::{Pod, Zeroable};

/// Additive blending: src*SrcAlpha + dst*One.
pub const ADDITIVE_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// Lighten blending: the brighter of src and dst, channel by channel, for a
/// fragment that has already multiplied its colour by its alpha. Nothing drawn
/// with it can darken what's behind it.
pub const LIGHTEN_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Max,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Max,
    },
};

/// Multiply blending: src*DstColor + dst*OneMinusSrcAlpha.
pub const MULTIPLY_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Dst,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
};

/// Maximum bone count per skeleton: the size of a bone buffer, in matrices
/// (the core's bone layout, `SceneLayouts::bone_bind_group_layout`).
pub const MAX_BONES: usize = 256;

/// Blend mode for transparent materials
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    /// Standard alpha blending (default)
    Alpha,
    /// Additive blending (glow, energy, fire)
    Additive,
    /// Multiplicative blending (tinted glass, color filters)
    Multiply,
}

/// Transform uniform buffer data (bind group 0)
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct TransformUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub model: [[f32; 4]; 4],
    pub model_inv_transpose: [[f32; 4]; 4],
    pub camera_pos: [f32; 3],
    pub _pad: f32,
}

impl TransformUniforms {
    pub fn new() -> Self {
        let identity = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        Self {
            view_proj: identity,
            model: identity,
            model_inv_transpose: identity,
            camera_pos: [0.0, 0.0, 0.0],
            _pad: 0.0,
        }
    }
}

impl Default for TransformUniforms {
    fn default() -> Self {
        Self::new()
    }
}

/// Material uniform buffer data (bind group 1)
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct MaterialUniforms {
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub use_vertex_color: u32,
    pub debug_mode: u32,
    pub enable_tonemapping: u32,
    pub has_base_color_tex: u32,
    pub has_normal_map: u32,
    pub has_metallic_roughness_tex: u32,
    pub selection_highlight: u32,
    pub opacity: f32,
    pub alpha_cutoff: f32,
    pub texture_scale: f32,
    /// Emission (ADR 0076). `rgb` is the material's own light, linear and
    /// already times its strength. `w` scales per-vertex emission, where a
    /// vertex's alpha says how much of it is surface (see
    /// `ImportedMaterial::vertex_emission`).
    pub emissive: [f32; 4],
    /// 1 when the material has an emissive map (glTF `emissiveTexture`),
    /// bound at 7 and 8. Its rgb multiplies `emissive.rgb`.
    pub has_emissive_tex: u32,
    /// 1 when vertex alpha is the surface share, not opacity (ADR 0090).
    /// Separate from `emissive.w` so a strength of 0 leaves the light parts
    /// dark rather than turning them back into lit, see-through surface.
    pub vertex_emission: u32,
    /// How much of each per-vertex light part is also lit surface, 0..1
    /// (ADR 0096: the entity's `material.glow_surface`). Its light is
    /// unchanged, so with `emissive_scale` a light part's surface and light
    /// are set apart. 0 is the mesh as uploaded.
    pub glow_surface: f32,
    /// 1 when the material is glTF `doubleSided` (#623): a back face is lit
    /// with its normal turned toward the viewer. The draw also goes through
    /// a pipeline that culls nothing.
    pub double_sided: u32,
    /// Multiplies every vertex colour, `rgb` only, as surface and as
    /// per-vertex light (ADR 0102: the entity's `material.vertex_tint_*`).
    /// White is the mesh as uploaded. Unused without `use_vertex_color`.
    pub vertex_tint: [f32; 4],
    /// Unlit (#627: the entity's `material.unlit`). `x` is 1 when the
    /// material skips lighting and draws its base colour (texture and
    /// vertex colour included) times `y`, its `emissive_scale`, plus its
    /// emission, straight to the HDR target; 0 is lit. `z` is the edge
    /// softness (#582, a living prop's `softness`, skinned shader only): above
    /// 0 the surface's alpha falls toward its silhouette, where it turns away
    /// from the eye; 0 is a hard edge. `w` unused.
    pub unlit: [f32; 4],
}

impl MaterialUniforms {
    /// Default material for procedural shapes (uses vertex color)
    pub fn procedural() -> Self {
        Self {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            use_vertex_color: 1,
            debug_mode: 0,
            enable_tonemapping: 1,
            has_base_color_tex: 0,
            has_normal_map: 0,
            has_metallic_roughness_tex: 0,
            selection_highlight: 0,
            opacity: 1.0,
            alpha_cutoff: 0.5,
            texture_scale: 1.0,
            emissive: [0.0; 4],
            has_emissive_tex: 0,
            vertex_emission: 0,
            glow_surface: 0.0,
            double_sided: 0,
            vertex_tint: [1.0; 4],
            unlit: [0.0; 4],
        }
    }

    /// Material from imported PBR parameters
    pub fn from_pbr(base_color: [f32; 4], metallic: f32, roughness: f32) -> Self {
        Self {
            base_color,
            metallic,
            roughness,
            use_vertex_color: 0,
            debug_mode: 0,
            enable_tonemapping: 1,
            has_base_color_tex: 0,
            has_normal_map: 0,
            has_metallic_roughness_tex: 0,
            selection_highlight: 0,
            opacity: 1.0,
            alpha_cutoff: 0.5,
            texture_scale: 1.0,
            emissive: [0.0; 4],
            has_emissive_tex: 0,
            vertex_emission: 0,
            glow_surface: 0.0,
            double_sided: 0,
            vertex_tint: [1.0; 4],
            unlit: [0.0; 4],
        }
    }

    /// Sets the emission from an imported material, with its `emissive`
    /// colour and `emissive_strength` replaced where given (#624: a
    /// `material_overrides` entry recolouring an imported model's glow). The
    /// strength reaches per-vertex light too, as the material's own does.
    pub fn set_emission_overridden(
        &mut self,
        material: &flint_import::ImportedMaterial,
        emissive: Option<[f32; 3]>,
        strength: Option<f32>,
    ) {
        let [r, g, b] = emissive.unwrap_or(material.emissive);
        let s = strength.unwrap_or(material.emissive_strength);
        let per_vertex = material.vertex_emission && material.use_vertex_color;
        self.emissive = [r * s, g * s, b * s, if per_vertex { s } else { 0.0 }];
        self.vertex_emission = per_vertex as u32;
    }

    /// Whether back faces are lit as the side the viewer sees, from an
    /// imported material's glTF `doubleSided` (#623).
    pub fn set_double_sided(&mut self, material: &flint_import::ImportedMaterial) {
        self.double_sided = material.double_sided as u32;
    }

    /// Draw unlit (#627): base colour times `scale` plus emission, no
    /// lights, ambient or shadows. `scale` below 0 counts as 0.
    pub fn set_unlit(&mut self, scale: f32) {
        self.unlit[0] = 1.0;
        self.unlit[1] = scale.max(0.0);
    }

    /// How far the surface's alpha feathers toward its silhouette (#582), 0 to
    /// 1; 0 is a hard edge. Only the skinned shader reads it.
    pub fn set_edge_softness(&mut self, softness: f32) {
        self.unlit[2] = softness.clamp(0.0, 1.0);
    }

    /// The edge softness [`set_edge_softness`](Self::set_edge_softness) gave.
    pub fn edge_softness(&self) -> f32 {
        self.unlit[2]
    }

    /// Multiplies all of the emission, the material's own and per-vertex,
    /// by `scale` (ADR 0090: the entity's `material.emissive_scale`). The
    /// surface share of each vertex is unchanged, so 0 leaves pure-light
    /// vertices black and lit-surface vertices lit.
    pub fn scale_emission(&mut self, scale: f32) {
        let scale = scale.max(0.0);
        for c in &mut self.emissive {
            *c *= scale;
        }
    }
}

impl Default for MaterialUniforms {
    fn default() -> Self {
        Self::procedural()
    }
}

/// A directional light (sun, moon, etc.)
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct DirectionalLight {
    pub direction: [f32; 3],
    pub volumetric_intensity: f32, // 0.0 = no volumetric (was _pad0)
    pub color: [f32; 3],
    pub intensity: f32,
    pub volumetric_color: [f32; 3], // god ray tint, defaults to light color
    /// Apparent angular size of the source in radians (authored in degrees
    /// on the light table); 0 = punctual → hard legacy shadows. Drives PCSS
    /// penumbra via ShadowUniforms.pcss.w — `lights.wgsl` keeps this slot
    /// named `_pad1` because no shader reads it directly (ADR 0056).
    pub angular_size: f32, // was _pad1 — layout unchanged
}

impl Default for DirectionalLight {
    fn default() -> Self {
        Self {
            direction: [0.0, -1.0, 0.0],
            volumetric_intensity: 0.0,
            color: [1.0, 1.0, 1.0],
            intensity: 0.0,
            volumetric_color: [1.0, 1.0, 1.0],
            angular_size: 0.0,
        }
    }
}

/// A point light with radius-based attenuation
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct PointLight {
    pub position: [f32; 3],
    pub radius: f32,
    pub color: [f32; 3],
    pub intensity: f32,
    /// Physical source radius in world units (representative-point area
    /// light, ADR 0056); 0 = punctual → verbatim legacy shading. Grew the
    /// struct 32 → 48 B — `lights.wgsl` declares it for every shader (#738).
    pub source_radius: f32,
    /// 1.0 on the point light whose cube shadow map is drawn (#1112): the
    /// former `_pad0`, as the spot's mark is its old `_pad1`.
    pub shadow: f32,
    /// How strongly it lights the air round it
    /// (`light.volumetric_intensity`, #2312): 0 = no glow. The former
    /// `_pad1`.
    pub volumetric: f32,
    pub _pad2: f32,
}

impl Default for PointLight {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            radius: 10.0,
            color: [1.0, 1.0, 1.0],
            intensity: 0.0,
            source_radius: 0.0,
            shadow: 0.0,
            volumetric: 0.0,
            _pad2: 0.0,
        }
    }
}

/// A spot light with inner/outer cone angles
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SpotLight {
    pub position: [f32; 3],
    pub radius: f32,
    pub direction: [f32; 3],
    pub inner_angle: f32,
    pub color: [f32; 3],
    pub outer_angle: f32,
    pub intensity: f32,
    /// Physical source radius in world units (ADR 0056); 0 = punctual.
    /// Rides the former _pad0 slot — layout unchanged.
    pub source_radius: f32, // was _pad0
    /// 1.0 on the one spot whose shadow map is drawn this frame (#504),
    /// else 0.0. Rides the former _pad1 slot, so the layout is unchanged;
    /// the mirrors that draw spot light (shader, skinned, terrain) name it
    /// `shadow`, the rest keep `_pad1`.
    pub shadow: f32, // was _pad1
    /// How strongly its beam lights the air it passes through
    /// (`light.volumetric_intensity`, #2312): 0 = no beam. The former
    /// `_pad2`.
    pub volumetric: f32,
}

impl Default for SpotLight {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            radius: 10.0,
            direction: [0.0, -1.0, 0.0],
            inner_angle: 0.3,
            color: [1.0, 1.0, 1.0],
            outer_angle: 0.5,
            intensity: 0.0,
            source_radius: 0.0,
            shadow: 0.0,
            volumetric: 0.0,
        }
    }
}

/// Maximum counts for each light type in the uniform buffer
pub const MAX_DIRECTIONAL_LIGHTS: usize = 4;
pub const MAX_POINT_LIGHTS: usize = 16;
pub const MAX_SPOT_LIGHTS: usize = 8;

/// Combined light uniform buffer (bind group 2)
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct LightUniforms {
    pub directional_lights: [DirectionalLight; MAX_DIRECTIONAL_LIGHTS],
    pub point_lights: [PointLight; MAX_POINT_LIGHTS],
    pub spot_lights: [SpotLight; MAX_SPOT_LIGHTS],
    pub directional_count: u32,
    pub point_count: u32,
    pub spot_count: u32,
    pub _pad: u32,
    /// rgb = hemisphere sky color; w encodes the diffuse-wrap knob as
    /// (1 + wrap) so legacy writes of 1.0 decode to wrap = 0 (ADR 0044).
    pub ambient_sky: [f32; 4],
    /// rgb = hemisphere ground color; w encodes the Oren-Nayar diffuse
    /// blend the same way: (1 + oren), legacy 1.0 = off (ADR 0048).
    pub ambient_ground: [f32; 4],
    /// rgb = sheen tint (linear), w = sheen strength; all-zero = off.
    /// New field (not an encoding trick): `Pod::zeroed()` and every
    /// pre-existing writer leave it disabled. Mirrored in SIX WGSL structs —
    /// shader / skinned / terrain / grass_render / volumetric / ocean —
    /// see the `light_uniforms_layout` test (ADR 0048).
    pub sheen_color_strength: [f32; 4],
    /// The water the scene is under (`[environment] water_absorption`,
    /// `water_surface`, #2313): rgb = what a metre of it takes from light,
    /// w = its surface's height. Zero, the default, is no water.
    pub water: [f32; 4],
    /// Caustics under that surface: x = strength, y = waves a metre, z =
    /// the pattern's phase, w = metres down over which they blur away.
    pub caustics: [f32; 4],
    /// x = 1 when the scene has a water surface.
    pub water_flags: [f32; 4],
}

impl LightUniforms {
    /// Built-in hemisphere ambient colors (linear RGB), used whenever a scene
    /// does not author `[environment] ambient_sky / ambient_ground`.
    /// (The scene format's, `flint_scene::DEFAULT_AMBIENT_*`, which scripts'
    /// `get_ambient` reads too, #2317.)
    pub const DEFAULT_AMBIENT_SKY: [f32; 3] = flint_scene::DEFAULT_AMBIENT_SKY;
    pub const DEFAULT_AMBIENT_GROUND: [f32; 3] = flint_scene::DEFAULT_AMBIENT_GROUND;

    /// Default lighting — matches the original two hardcoded directionals
    pub fn default_scene_lights() -> Self {
        let mut lights = Self::zeroed();

        // Key light (warm sun from upper-right)
        lights.directional_lights[0] = DirectionalLight {
            direction: [0.5, 1.0, 0.3],
            volumetric_intensity: 0.0,
            color: [1.0, 0.98, 0.95],
            intensity: 3.0,
            volumetric_color: [1.0, 0.98, 0.95],
            angular_size: 0.0,
        };

        // Fill light (cool, from lower-left-behind)
        lights.directional_lights[1] = DirectionalLight {
            direction: [-0.4, -0.3, -0.6],
            volumetric_intensity: 0.0,
            color: [0.6, 0.7, 0.9],
            intensity: 0.8,
            volumetric_color: [0.6, 0.7, 0.9],
            angular_size: 0.0,
        };

        lights.directional_count = 2;
        lights.point_count = 0;
        lights.spot_count = 0;
        lights._pad = 0;
        let [sr, sg, sb] = Self::DEFAULT_AMBIENT_SKY;
        let [gr, gg, gb] = Self::DEFAULT_AMBIENT_GROUND;
        lights.ambient_sky = [sr, sg, sb, 1.0];
        lights.ambient_ground = [gr, gg, gb, 1.0];

        lights
    }
}

/// The stages that see the light group's lights and shadows (bindings 0-3):
/// the fragment's, and the vertex's for what is lit at a point (#2314).
pub(crate) const LIGHT_STAGES: wgpu::ShaderStages =
    wgpu::ShaderStages::VERTEX.union(wgpu::ShaderStages::FRAGMENT);

/// The bind group layouts every scene pipeline is made against, and the
/// sampler the light group lends every material. Made once per renderer:
/// they don't depend on the sample count, so an MSAA change keeps them and
/// every bind group made from them (#735).
pub struct SceneLayouts {
    pub transform_bind_group_layout: wgpu::BindGroupLayout,
    pub material_bind_group_layout: wgpu::BindGroupLayout,
    pub light_bind_group_layout: wgpu::BindGroupLayout,
    /// Group 3 of a skinned mesh: its bones, a read-only storage buffer the
    /// vertex stage reads (`skinning.wgsl`'s `bone_matrices`). Every pass's
    /// skinned stage binds it, so it is the core's (ADR 0141 section 4); the
    /// skinned pipelines themselves are the rig package's (#1744).
    pub bone_bind_group_layout: wgpu::BindGroupLayout,
    /// The sampler every PBR material's textures share, bound in the light
    /// group (binding 4) rather than in each material's: linear, with linear
    /// mips, repeating, as `TextureCache` made every texture's own.
    pub material_sampler: wgpu::Sampler,
}

impl SceneLayouts {
    pub fn new(device: &wgpu::Device) -> Self {
        // Bind group 0: Transform uniforms (vertex + fragment)
        let transform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
                label: Some("Transform Bind Group Layout"),
            });

        // Bind group 1: Material uniforms + textures (fragment only). No
        // samplers: they sample with the light group's `material_sampler`,
        // so a material bind group spends no sampler descriptors. wgpu 23's
        // DX12 backend copies every bind group's samplers into a 2048-slot
        // shader-visible heap with no sharing, and four a material capped a
        // scene at about 512 distinct looks (Capitol #525, #577). Bindings
        // keep their numbers (textures at 1, 3, 5, 7).
        let material_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[
                    // binding 0: MaterialUniforms
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // binding 1: base_color_texture
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // binding 3: normal_map_texture
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // binding 5: metallic_roughness_texture
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // binding 7: emissive_texture
                    wgpu::BindGroupLayoutEntry {
                        binding: 7,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
                label: Some("Material Bind Group Layout"),
            });

        // Bind group 2: Light uniforms + shadow resources. The lights and
        // shadows reach the vertex stage too (#2314): a particle takes the
        // light at its centre there, once a corner, not once a pixel
        // (`wgsl::LIGHT_AT`). The material sampler stays the fragment's.
        let light_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[
                    // binding 0: LightUniforms
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: LIGHT_STAGES,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // binding 1: shadow_maps (depth texture array)
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: LIGHT_STAGES,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // binding 2: shadow comparison sampler
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: LIGHT_STAGES,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                        count: None,
                    },
                    // binding 3: ShadowUniforms (cascade matrices + splits)
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: LIGHT_STAGES,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // binding 4: material_sampler, the one sampler every
                    // material's textures share (see bind group 1)
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
                label: Some("Light Bind Group Layout"),
            });

        let material_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Material Sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            // Ground seen edge-on (roads, floors) keeps its detail; needs
            // all three filters linear, as they are
            anisotropy_clamp: 8,
            ..Default::default()
        });
        // Bind group 3: Bone matrices storage buffer (vertex shader only)
        let bone_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
                label: Some("Bone Bind Group Layout"),
            });
        Self {
            transform_bind_group_layout,
            material_bind_group_layout,
            light_bind_group_layout,
            bone_bind_group_layout,
            material_sampler,
        }
    }
}

/// The main render pipeline
pub struct RenderPipeline {
    pub pipeline: wgpu::RenderPipeline,
    /// `pipeline` culling nothing, for glTF `doubleSided` materials (#623).
    pub pipeline_double_sided: wgpu::RenderPipeline,
    pub line_pipeline: wgpu::RenderPipeline,
    pub overlay_line_pipeline: wgpu::RenderPipeline,
    pub skeleton_line_pipeline: wgpu::RenderPipeline,
    pub transparent_alpha_pipeline: wgpu::RenderPipeline,
    /// Back-face pass of the alpha pipeline (drawn first).
    pub transparent_alpha_back_pipeline: wgpu::RenderPipeline,
    pub transparent_additive_pipeline: wgpu::RenderPipeline,
    pub transparent_multiply_pipeline: wgpu::RenderPipeline,
    /// What shallow wooze's pipelines build on (#215), made only when a scene
    /// asks for them: the PBR fragment stage and the layout it has.
    pub(crate) shader: wgpu::ShaderModule,
    pub(crate) pipeline_layout: wgpu::PipelineLayout,
}

impl RenderPipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        sample_count: u32,
        layouts: &SceneLayouts,
    ) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("PBR Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::wgsl_sources::SCENE.into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("PBR Pipeline Layout"),
            bind_group_layouts: &[
                Some(&layouts.transform_bind_group_layout),
                Some(&layouts.material_bind_group_layout),
                Some(&layouts.light_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let make_opaque = |label: &str, cull_mode: Option<wgpu::Face>| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = make_opaque("PBR Render Pipeline", Some(wgpu::Face::Back));
        // glTF `doubleSided` (#623): thin cards seen from behind
        let pipeline_double_sided = make_opaque("PBR Render Pipeline (double-sided)", None);

        // Line pipeline for wireframes and grid
        let line_pipeline =
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some("Line Render Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::LineList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });

        // Overlay line pipeline: lines over solid geometry, LessEqual and no
        // depth bias. WebGPU and wgpu 29+ reject a bias on line topologies,
        // and Vulkan never applied one to lines (#944).
        let overlay_line_pipeline =
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some("Overlay Line Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::LineList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });

        // Skeleton line pipeline: as the overlay's, unbiased (#944)
        let skeleton_line_pipeline =
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some("Skeleton Line Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::LineList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });

        // Alpha-blended meshes draw in two passes, back faces first (cull front) then
        // front faces (cull back). Depth write stays off, but with no sort inside one
        // mesh a single double-sided pass blends its own back faces over its front
        // faces in index order, which shows as triangular patches on a translucent
        // sphere. Two passes make every convex translucent object order-independent.
        let make_transparent_alpha = |label: &str, cull_mode: Option<wgpu::Face>| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let transparent_alpha_back_pipeline = make_transparent_alpha(
            "Transparent Alpha Pipeline (back faces)",
            Some(wgpu::Face::Front),
        );
        let transparent_alpha_pipeline = make_transparent_alpha(
            "Transparent Alpha Pipeline (front faces)",
            Some(wgpu::Face::Back),
        );

        // Transparent additive pipeline: src*SrcAlpha + dst*One
        let transparent_additive_pipeline =
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some("Transparent Additive Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(ADDITIVE_BLEND),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });

        // Transparent multiply pipeline: src*DstColor + dst*OneMinusSrcAlpha
        let transparent_multiply_pipeline =
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some("Transparent Multiply Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(MULTIPLY_BLEND),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });

        Self {
            pipeline,
            pipeline_double_sided,
            line_pipeline,
            overlay_line_pipeline,
            skeleton_line_pipeline,
            transparent_alpha_pipeline,
            transparent_alpha_back_pipeline,
            transparent_additive_pipeline,
            transparent_multiply_pipeline,
            shader,
            pipeline_layout,
        }
    }
}
