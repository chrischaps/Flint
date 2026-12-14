//! GPU-instanced particle render pipeline
//!
//! Renders camera-facing quads via instanced draw calls. One pipeline per
//! [`ParticleBlendMode`] (alpha, additive, premultiplied, multiply), all
//! sharing a single persistent storage buffer of [`ParticleInstance`]s that
//! is grown on demand and written once per frame (ADR 0068). Instance data
//! is the same `#[repr(C)]` type the simulation packs — no per-crate copy.
//!
//! flint-render's `particle_pipeline.rs` until #1738, moved whole: the same
//! states, so the pixels are the same. Its veils are the core's stages over
//! the shader's two answers ([`source`], #1914). Every object is made
//! through the kernel's counted calls (#1091).

use bytemuck::{Pod, Zeroable};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::TrustedShader;
use std::sync::Arc;

pub use crate::frame::{ParticleBlendMode, ParticleInstance};

/// The particles' WGSL: the core's light at a point (`wgsl::LIGHT_AT` and
/// the lighting it reads, group 2, #2314), the style frame's veil stages
/// (`wgsl::COVERAGE` over `wgsl::FOG_VEIL`'s texels, ADR 0141 section 7,
/// #1914) and the package's own shader, which draws the particles and
/// answers the veils' two questions (`coverage_of`, `light_coverage_of`),
/// with no veil stage of its own.
pub fn source() -> String {
    use flint_render::wgsl;
    wgsl::compose(&[
        wgsl::LIGHTS,
        wgsl::LIGHT_BINDINGS,
        wgsl::BRDF,
        wgsl::SHADOWS,
        wgsl::LIGHT_AT,
        wgsl::FOG_VEIL,
        wgsl::COVERAGE,
        include_str!("particle_shader.wgsl"),
    ])
}

/// Camera uniforms shared across all particle draws in a frame
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct ParticleUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub camera_right: [f32; 3],
    pub _pad0: f32,
    pub camera_up: [f32; 3],
    pub _pad1: f32,
}

/// One draw's own values (#2314), a slot of [`ParticleBuffers`]' draw
/// buffer bound at a dynamic offset: `params[0]` is the emitter's
/// `lighting`. Must match the shader's `ParticleDrawParams`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Pod, Zeroable)]
pub(crate) struct DrawParams {
    pub params: [f32; 4],
}

/// A particle draw call (one per emitter with alive particles), indexing a
/// range of the shared instance buffer.
pub(crate) struct ParticleDrawCall {
    pub first_instance: u32,
    pub instance_count: u32,
    pub texture_bind_group: Arc<wgpu::BindGroup>,
    pub blend: ParticleBlendMode,
    pub sort_key: f32,
    /// How much the scene's light tints it (0 = unlit)
    pub lighting: f32,
}

/// The particle rendering pipeline (one variant per blend mode) and the
/// layouts its bind groups are made against. The sample count is baked in,
/// so the feature's `build_pipelines` makes it, at every MSAA change too
/// (#735); what the draws read stays in [`ParticleBuffers`]. Groups: 0 the
/// camera, 1 the instances and the draw's slot, 2 the core's lights
/// (`FeatureLayouts::lights`, #2314), 3 the sprite.
pub(crate) struct ParticlePipeline {
    pipelines: [wgpu::RenderPipeline; 4],
    pub uniform_bind_group_layout: wgpu::BindGroupLayout,
    pub instance_bind_group_layout: wgpu::BindGroupLayout,
    pub lights_bind_group_layout: wgpu::BindGroupLayout,
    pub texture_bind_group_layout: wgpu::BindGroupLayout,
}

/// What every particle draw reads: the quad, the camera uniforms, the one
/// instance buffer all emitters are packed into (ADR 0068) and a slot of
/// [`DrawParams`] a draw (#2314), both in group 1. It outlives an MSAA
/// change, so instances uploaded before one still draw after it.
pub(crate) struct ParticleBuffers {
    pub quad_index_buffer: CountedBuffer,
    pub uniform_buffer: CountedBuffer,
    pub uniform_bind_group: wgpu::BindGroup,
    instance_buffer: CountedBuffer,
    instance_capacity: u32,
    draw_buffer: CountedBuffer,
    draw_capacity: u32,
    /// A draw slot's bytes: the device's uniform offset alignment
    draw_stride: u64,
    instance_bind_group: wgpu::BindGroup,
}

const INITIAL_INSTANCE_CAPACITY: u32 = 1024;
/// The shader's `ParticleDrawParams`.
const DRAW_PARAMS_SIZE: u64 = std::mem::size_of::<DrawParams>() as u64;
const INITIAL_DRAW_CAPACITY: u32 = 16;

impl ParticlePipeline {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        sample_count: u32,
        lights: &wgpu::BindGroupLayout,
    ) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Particle Shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });

        // Group 0: ParticleUniforms (camera data)
        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
                label: Some("Particle Uniform Bind Group Layout"),
            });

        // Group 1: Instance storage buffer (read-only), and the draw's slot
        // of `DrawParams` at a dynamic offset (#2314)
        let instance_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: wgpu::BufferSize::new(DRAW_PARAMS_SIZE),
                        },
                        count: None,
                    },
                ],
                label: Some("Particle Instance Bind Group Layout"),
            });

        // Group 3: Texture + sampler (group 2 is the core's lights)
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
                label: Some("Particle Texture Bind Group Layout"),
            });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Particle Pipeline Layout"),
            bind_group_layouts: &[
                Some(&uniform_bind_group_layout),
                Some(&instance_bind_group_layout),
                Some(lights),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        // Shared depth stencil: depth test enabled, depth write DISABLED (translucent)
        let depth_stencil = wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        };

        let make = |mode: ParticleBlendMode| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(&format!("Particle {} Pipeline", mode.as_str())),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_particle"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment_entry(mode)),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend_state(mode)),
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
                depth_stencil: Some(depth_stencil.clone()),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = [
            make(ParticleBlendMode::Alpha),
            make(ParticleBlendMode::Additive),
            make(ParticleBlendMode::Premultiplied),
            make(ParticleBlendMode::Multiply),
        ];

        Self {
            pipelines,
            uniform_bind_group_layout,
            instance_bind_group_layout,
            lights_bind_group_layout: lights.clone(),
            texture_bind_group_layout,
        }
    }

    /// Pipeline variant for a blend mode.
    pub fn pipeline(&self, mode: ParticleBlendMode) -> &wgpu::RenderPipeline {
        &self.pipelines[mode.index()]
    }

    /// Bind group for a sprite texture.
    pub fn create_texture_bind_group(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        label: &str,
    ) -> wgpu::BindGroup {
        device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
            label: Some(label),
        })
    }
}

impl ParticleBuffers {
    pub fn new(device: &wgpu::Device, pipeline: &ParticlePipeline) -> Self {
        // Shared quad index buffer
        let quad_indices: [u32; 6] = [0, 1, 2, 2, 1, 3];
        let quad_index_buffer =
            device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                label: Some("Particle Quad Index Buffer"),
                contents: bytemuck::cast_slice(&quad_indices),
                usage: wgpu::BufferUsages::INDEX,
            });

        // Persistent uniform buffer for camera data
        let uniform_buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some("Particle Uniform Buffer"),
            contents: bytemuck::cast_slice(&[ParticleUniforms {
                view_proj: [[0.0; 4]; 4],
                camera_right: [1.0, 0.0, 0.0],
                _pad0: 0.0,
                camera_up: [0.0, 1.0, 0.0],
                _pad1: 0.0,
            }]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let uniform_bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout: &pipeline.uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
            label: Some("Particle Uniform Bind Group"),
        });

        let draw_stride =
            (device.limits().min_uniform_buffer_offset_alignment as u64).max(DRAW_PARAMS_SIZE);
        let instance_buffer = Self::create_instance_buffer(device, INITIAL_INSTANCE_CAPACITY);
        let draw_buffer = Self::create_draw_buffer(device, draw_stride, INITIAL_DRAW_CAPACITY);
        let instance_bind_group = Self::create_bind_group(
            device,
            &pipeline.instance_bind_group_layout,
            &instance_buffer,
            &draw_buffer,
        );

        Self {
            quad_index_buffer,
            uniform_buffer,
            uniform_bind_group,
            instance_buffer,
            instance_capacity: INITIAL_INSTANCE_CAPACITY,
            draw_buffer,
            draw_capacity: INITIAL_DRAW_CAPACITY,
            draw_stride,
            instance_bind_group,
        }
    }

    fn create_instance_buffer(device: &wgpu::Device, capacity: u32) -> CountedBuffer {
        device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Particle Instance Buffer"),
            size: capacity as u64 * std::mem::size_of::<ParticleInstance>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn create_draw_buffer(device: &wgpu::Device, stride: u64, capacity: u32) -> CountedBuffer {
        device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Particle Draw Buffer"),
            size: capacity as u64 * stride,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        instances: &wgpu::Buffer,
        draws: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: instances.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: draws,
                        offset: 0,
                        size: wgpu::BufferSize::new(DRAW_PARAMS_SIZE),
                    }),
                },
            ],
            label: Some("Particle Instance Bind Group"),
        })
    }

    pub fn instance_bind_group(&self) -> &wgpu::BindGroup {
        &self.instance_bind_group
    }

    /// The dynamic offset of draw `slot`'s [`DrawParams`].
    pub fn draw_offset(&self, slot: u32) -> u32 {
        (slot as u64 * self.draw_stride) as u32
    }

    /// A draw slot's bytes.
    pub fn draw_stride(&self) -> u64 {
        self.draw_stride
    }

    /// Grow the shared instance buffer and the draws' (next power of two)
    /// so they hold at least `instances` instances and `draws` draws.
    /// Returns `true` when either was reallocated (and the group made again).
    pub fn ensure_capacity(
        &mut self,
        device: &wgpu::Device,
        pipeline: &ParticlePipeline,
        instances: u32,
        draws: u32,
    ) -> bool {
        let grow_instances = instances > self.instance_capacity;
        let grow_draws = draws > self.draw_capacity;
        if !grow_instances && !grow_draws {
            return false;
        }
        if grow_instances {
            let capacity = instances.max(INITIAL_INSTANCE_CAPACITY).next_power_of_two();
            self.instance_buffer = Self::create_instance_buffer(device, capacity);
            self.instance_capacity = capacity;
        }
        if grow_draws {
            let capacity = draws.max(INITIAL_DRAW_CAPACITY).next_power_of_two();
            self.draw_buffer = Self::create_draw_buffer(device, self.draw_stride, capacity);
            self.draw_capacity = capacity;
        }
        self.instance_bind_group = Self::create_bind_group(
            device,
            &pipeline.instance_bind_group_layout,
            &self.instance_buffer,
            &self.draw_buffer,
        );
        true
    }

    /// Upload the frame's draw slots, [`draw_stride`](Self::draw_stride)
    /// bytes each (call after `ensure_capacity`).
    pub fn write_draws(&self, queue: &wgpu::Queue, slots: &[u8]) {
        if slots.is_empty() {
            return;
        }
        debug_assert!(slots.len() as u64 <= self.draw_capacity as u64 * self.draw_stride);
        queue.write_buffer_counted(&self.draw_buffer, 0, slots);
    }

    /// Upload the frame's packed instances (call after `ensure_capacity`).
    pub fn write_instances(&self, queue: &wgpu::Queue, instances: &[ParticleInstance]) {
        if instances.is_empty() {
            return;
        }
        debug_assert!(instances.len() as u32 <= self.instance_capacity);
        queue.write_buffer_counted(&self.instance_buffer, 0, bytemuck::cast_slice(instances));
    }
}

/// The veils' particle pipelines (#290, #513), built the first frame with
/// particles, against the scene pipeline's layouts: the fog veil's pair
/// (one that covers, one an additive particle draws, adding light only)
/// and the style veil's (alpha-like modes, and additive). Single-sample,
/// the scene's depth read and never written, both faces: the states the
/// core's veils made them with before #1738 (`feature::targets`).
pub(crate) struct VeilPipelines {
    pub fog_covers: wgpu::RenderPipeline,
    pub fog_light: wgpu::RenderPipeline,
    pub style_alpha: wgpu::RenderPipeline,
    pub style_additive: wgpu::RenderPipeline,
}

impl VeilPipelines {
    pub fn new(device: &wgpu::Device, pp: &ParticlePipeline) -> Self {
        use flint_render::feature::targets;
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Particle Veils Shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Particle Veils"),
            bind_group_layouts: &[
                Some(&pp.uniform_bind_group_layout),
                Some(&pp.instance_bind_group_layout),
                Some(&pp.lights_bind_group_layout),
                Some(&pp.texture_bind_group_layout),
            ],
            immediate_size: 0,
        });
        let make = |label: &str, fs: &str, target: wgpu::ColorTargetState| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_particle"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    targets: &[Some(target)],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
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
                "Fog Veil Particle (covers)",
                "fs_fog_veil",
                targets::fog_veil(),
            ),
            fog_light: make(
                "Fog Veil Particle (light)",
                "fs_fog_veil_light",
                targets::fog_veil(),
            ),
            style_alpha: make(
                "Style Veil Particle Pipeline",
                "fs_veil",
                targets::style_veil(),
            ),
            style_additive: make(
                "Style Veil Additive Particle Pipeline",
                "fs_veil_light",
                targets::style_veil(),
            ),
        }
    }
}

/// The fragment stage each blend mode draws with, handing its blend state
/// the colour it adds up (#1722). Alpha and additive take straight colour;
/// premultiplied takes a premultiplied image and premultiplies the colour;
/// multiply takes straight colour and premultiplies it, so it fades toward
/// what's behind and never brightens.
pub fn fragment_entry(mode: ParticleBlendMode) -> &'static str {
    match mode {
        ParticleBlendMode::Alpha | ParticleBlendMode::Additive => "fs_particle",
        ParticleBlendMode::Premultiplied => "fs_particle_premultiplied",
        ParticleBlendMode::Multiply => "fs_particle_multiply",
    }
}

/// wgpu blend state for each particle blend mode.
pub fn blend_state(mode: ParticleBlendMode) -> wgpu::BlendState {
    use wgpu::{BlendComponent, BlendFactor, BlendOperation, BlendState};
    match mode {
        ParticleBlendMode::Alpha => BlendState::ALPHA_BLENDING,
        ParticleBlendMode::Additive => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::SrcAlpha,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
        },
        ParticleBlendMode::Premultiplied => BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        ParticleBlendMode::Multiply => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::Dst,
                dst_factor: BlendFactor::OneMinusSrcAlpha,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent {
                src_factor: BlendFactor::Zero,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
        },
    }
}

/// Order draws for correct blending: order-dependent modes far-to-near
/// (stable on the caller's deterministic order), additive last.
///
/// Emitters on one origin tie exactly, and the caller's order decides
/// them: `ParticleSync` hands its instances over by `EntityId`, which is
/// the name's rank for a scene's entities (#688). The `style-veil` golden
/// has such a tie (`blaze` and the campfire's alpha emitters), and drew one
/// of two images run to run while ids followed `HashMap` spawn order
/// (#858; `crates/flint-cli/tests/particle_tie_order.rs`).
pub(crate) fn sort_particle_draws(draws: &mut [ParticleDrawCall]) {
    draws.sort_by(|a, b| {
        let ka = a.blend.is_order_independent();
        let kb = b.blend.is_order_independent();
        ka.cmp(&kb).then_with(|| {
            if ka {
                std::cmp::Ordering::Equal
            } else {
                b.sort_key
                    .partial_cmp(&a.sort_key)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shader parses and validates as one module, its veils' stages and
    /// texels the core's (was flint-render's `particle_shader_wgsl_parses_and_validates`).
    #[test]
    fn the_shader_parses_and_validates() {
        let source = source();
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::default(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }

    /// The veils' four stages are the core's (#1914): the module has them,
    /// from `wgsl::COVERAGE`, and the package's shader declares none, only
    /// the answers they read. Each blend mode's stage is the shader's own.
    #[test]
    fn the_veils_are_the_cores_stages_over_the_shaders_answers() {
        let source = source();
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        let stages: Vec<&str> = module
            .entry_points
            .iter()
            .filter(|e| e.stage == naga::ShaderStage::Fragment)
            .map(|e| e.name.as_str())
            .collect();
        let veils = [
            "fs_veil",
            "fs_veil_light",
            "fs_fog_veil",
            "fs_fog_veil_light",
        ];
        for stage in veils {
            assert!(stages.contains(&stage), "{stage} missing: {stages:?}");
        }
        for mode in [
            ParticleBlendMode::Alpha,
            ParticleBlendMode::Additive,
            ParticleBlendMode::Premultiplied,
            ParticleBlendMode::Multiply,
        ] {
            assert!(stages.contains(&fragment_entry(mode)), "{mode:?}");
        }
        let own = include_str!("particle_shader.wgsl");
        for stage in veils {
            assert!(
                !own.contains(&format!("fn {stage}(")),
                "particle_shader.wgsl declares {stage}: it answers \
                 `coverage_of` / `light_coverage_of` and the core draws the veils"
            );
        }
        assert!(own.contains("fn coverage_of(") && own.contains("fn light_coverage_of("));
        use flint_render::wgsl;
        assert_eq!(
            source,
            format!(
                "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{own}\n",
                wgsl::LIGHTS,
                wgsl::LIGHT_BINDINGS,
                wgsl::BRDF,
                wgsl::SHADOWS,
                wgsl::LIGHT_AT,
                wgsl::FOG_VEIL,
                wgsl::COVERAGE
            )
        );
    }
}
