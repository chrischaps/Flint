//! A render feature for the hosts' tests (#1736, the `test-support`
//! Cargo feature): a flat magenta square over the origin, one opaque mesh
//! item that casts and can be selected, drawn unlit through its own WGSL.
//! A host test registers its maker on the package list the way a package
//! would, and counts the magenta: what `flint render` and `flint edit` draw
//! of a feature no host code names. The toy that holds every point of the
//! seam is `tests/feature_seam.rs`.

#![allow(clippy::disallowed_methods)] // a test helper's own few objects, made once a renderer (#1091)

use crate::feature::*;
use crate::gpu_counts::CountedDevice;
use flint_ecs::FlintWorld;
use std::sync::Arc;

/// The swatch's colour, linear: unlit, so it reaches the picture magenta.
pub const MAGENTA: [f32; 3] = [1.0, 0.0, 1.0];

static KINDS: [KindAnswers; 1] = [KindAnswers {
    name: "swatch",
    band: Band::Opaque(60),
    sort: Sort::Kept,
    cull: Cull::Bounds,
    blend: Blends::Opaque,
    shadow: Redraw::AsMesh,
    geometry: Redraw::AsMesh,
    albedo: false,
    coverage: Coverage::None,
    styled: false,
    selectable: true,
    wooze: false,
    wireframe: Lines::None,
}];

const WGSL: &str = r#"
@vertex
fn vs(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
) -> @builtin(position) vec4<f32> {
    return clip_of(world_of(vec4<f32>(position, 1.0)));
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 0.0, 1.0, 1.0);
}
"#;

struct Swatch {
    pipeline: Option<wgpu::RenderPipeline>,
    mesh: Option<(MeshRef, wgpu::Buffer)>,
    half: f32,
    shown: bool,
}

static KNOBS: [Knob; 1] = [Knob {
    key: "shown",
    label: "Shown",
    kind: KnobKind::Bool,
    range: (0.0, 1.0),
    // `--quality swatch.shown=off` (#1783): a host's quality key test
    quality: true,
    help: "",
}];

/// The swatch's maker: what a test registers
/// (`flint_package::render::RenderFeatures::add`).
pub fn swatch(_: &FeatureCx) -> Box<dyn RenderFeature> {
    Box::new(Swatch {
        pipeline: None,
        mesh: None,
        half: 1.5,
        shown: true,
    })
}

impl RenderFeature for Swatch {
    fn name(&self) -> &'static str {
        "swatch"
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &KINDS
    }

    fn places(&self) -> &'static [PlaceAt] {
        &[]
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        let device = cx.device;
        let source = crate::wgsl::compose(&[crate::wgsl::MESH_VERTEX, WGSL]);
        let module = crate::TrustedShader::create_trusted_shader_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("Swatch"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            },
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Swatch"),
            bind_group_layouts: &[Some(cx.layouts.transform)],
            immediate_size: 0,
        });
        self.pipeline = Some(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Swatch"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    buffers: &[Some(Vertex::desc())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: cx.format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: Some(cx.scene_depth(true)),
                multisample: cx.multisample(),
                multiview_mask: None,
                cache: None,
            }),
        );
        if self.mesh.is_none() {
            let h = self.half;
            let v = |x: f32, z: f32| Vertex {
                position: [x, 0.5, z],
                normal: [0.0, 1.0, 0.0],
                color: [1.0; 4],
                uv: [0.0; 2],
            };
            let vertices = [v(-h, -h), v(-h, h), v(h, h), v(h, -h)];
            let indices: [u32; 12] = [0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2];
            let vertex = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                label: Some("Swatch vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let index = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                label: Some("Swatch indices"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            let transform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Swatch transform"),
                size: 256,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Swatch transform"),
                layout: cx.layouts.transform,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: transform.as_entire_binding(),
                }],
            });
            self.mesh = Some((
                MeshRef {
                    vertex: Arc::new(vertex),
                    vertex_offset: 0,
                    index: Arc::new(index),
                    index_count: indices.len() as u32,
                    model: TransformUniforms::new().model,
                    transform: Arc::new(bind),
                    material: None,
                    double_sided: true,
                    bones: None,
                    shadow_bones: None,
                    kept: None,
                },
                transform,
            ));
        }
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {}

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, world: &FlintWorld, _: &FeatureInputs<'_>) {
        let Some((mesh, _)) = self.mesh.as_ref().filter(|_| self.shown) else {
            return;
        };
        let h = self.half;
        cx.push(
            KindId(0),
            FeatureItem {
                entity: world.get_id("swatch"),
                blend: Blend::Opaque,
                casts_shadow: true,
                index: 0,
                mesh: Some(mesh.clone()),
                bounds: Some(([-h, 0.49, -h], [h, 0.51, h])),
                triangles: 0,
                pipeline: "",
                instances: 1,
                soft_edge: false,
                lod: None,
            },
        );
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
        if let Some((_, buffer)) = &self.mesh {
            let mut t = TransformUniforms::new();
            t.view_proj = cx.view_proj;
            t.camera_pos = cx.camera_pos;
            cx.queue.write_buffer(buffer, 0, bytemuck::bytes_of(&t));
        }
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
        let (PassKind::Scene, Some(pipeline)) = (pass, &self.pipeline) else {
            return;
        };
        if !cx.set_pipeline(pipeline) {
            return;
        }
        for item in items {
            let Some(m) = &item.mesh else { continue };
            cx.pass.set_bind_group(0, &*m.transform, &[]);
            cx.pass
                .set_vertex_buffer(0, m.vertex.slice(m.vertex_offset..));
            cx.pass
                .set_index_buffer(m.index.slice(..), wgpu::IndexFormat::Uint32);
            cx.pass.draw_indexed(0..m.index_count, 0, 0..1);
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

    // It takes no input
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
        &KNOBS
    }

    fn knob_mut(&mut self, key: &str) -> Option<KnobMut<'_>> {
        (key == "shown").then_some(KnobMut::Bool(&mut self.shown))
    }

    fn models(&self) -> Option<&dyn crate::feature::FeatureModels> {
        None
    }

    fn models_mut(&mut self) -> Option<&mut dyn crate::feature::FeatureModels> {
        None
    }
}

/// How many of `rgba`'s pixels are the swatch's magenta: red and blue high,
/// green low.
pub fn magenta_pixels(rgba: &[u8]) -> usize {
    rgba.chunks(4)
        .filter(|p| p[0] > 150 && p[2] > 150 && p[1] < 80)
        .count()
}
