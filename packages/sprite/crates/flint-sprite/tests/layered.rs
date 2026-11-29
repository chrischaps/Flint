//! The 2D-draw point (ADR 0141 decision 16, #1665): another package's draw
//! goes between the sprite batches by layer, on a live renderer.
//!
//! A red sprite on layer 0 and a small green one on layer 5, both untextured,
//! are one batch. A toy `Layered2d` adds a blue square on layer 3: the batch
//! splits there, the square covers the red and the green covers the square.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own pipeline, targets and read-back

// The renderer's own harness: one device for the binary (#598)
#[path = "../../../../../crates/flint-render/tests/shared_gpu/mod.rs"]
mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_render::feature::{CameraCx, PrepareCx};
use flint_render::{Camera, FrameInputs, RendererConfig, SceneRenderer};
use flint_sprite::render::{LayerDraw, Layered2d, Layered2dBuild, Layered2dPass};
use flint_sprite::SpriteFeature;

const W: u32 = 160;
const H: u32 = 96;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// A blue square, 4 x 4 about the origin, on layer 3.
#[derive(Default)]
struct Square {
    pipeline: Option<wgpu::RenderPipeline>,
    prepared: u32,
}

const SQUARE: &str = r#"
struct View { view_proj: mat4x4<f32> };
@group(0) @binding(0) var<uniform> view: View;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    var p = array<vec2<f32>, 6>(
        vec2(-2.0, -2.0), vec2(2.0, -2.0), vec2(-2.0, 2.0),
        vec2(-2.0, 2.0), vec2(2.0, -2.0), vec2(2.0, 2.0));
    return view.view_proj * vec4<f32>(p[i], 0.03, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 0.0, 1.0, 1.0); }
"#;

impl Layered2d for Square {
    fn name(&self) -> &'static str {
        "Square"
    }

    fn pipeline_name(&self) -> &'static str {
        "square"
    }

    fn build(&mut self, cx: &Layered2dBuild<'_>) {
        let module = cx
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("square"),
                source: wgpu::ShaderSource::Wgsl(SQUARE.into()),
            });
        let layout = cx
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(cx.view_layout)],
                immediate_size: 0,
            });
        self.pipeline = Some(
            cx.device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("square"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vs"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("fs"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: cx.format,
                            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: Some(cx.depth()),
                    multisample: cx.multisample(),
                    multiview_mask: None,
                    cache: None,
                }),
        );
    }

    fn prepare(&mut self, _: &mut PrepareCx<'_>, _: &FlintWorld, draws: &mut Vec<LayerDraw>) {
        self.prepared += 1;
        draws.push(LayerDraw {
            layer: 3,
            index: 0,
            instances: 1,
            triangles: 2,
        });
    }

    fn camera(&mut self, _: &CameraCx<'_>) {}

    fn draw(&self, _: u32, cx: &mut Layered2dPass<'_, '_>) {
        if let Some(p) = &self.pipeline {
            cx.pass.set_pipeline(p);
            cx.pass.set_bind_group(0, cx.view, &[]);
            cx.pass.draw(0..6, 0..1);
        }
    }
}

fn sprite(world: &mut FlintWorld, name: &str, size: f32, tint: [f32; 4], layer: i64) {
    let id = world.spawn(name).unwrap();
    let transform: toml::Value = toml::from_str("position = [0.0, 0.0, 0.0]").unwrap();
    world.set_component(id, "transform", transform).unwrap();
    let mut table = toml::Table::new();
    table.insert("mode".into(), "sprite2d".into());
    table.insert("width".into(), (size as f64).into());
    table.insert("height".into(), (size as f64).into());
    table.insert("anchor_y".into(), 0.5.into());
    table.insert("layer".into(), layer.into());
    table.insert(
        "tint".into(),
        toml::Value::Array(tint.iter().map(|c| (*c as f64).into()).collect()),
    );
    world.set_component(id, "sprite", table.into()).unwrap();
}

fn camera() -> Camera {
    Camera {
        position: flint_core::Vec3::new(0.0, 0.0, 50.0),
        target: flint_core::Vec3::ZERO,
        orthographic: true,
        ortho_height: 6.0,
        aspect: W as f32 / H as f32,
        ..Camera::default()
    }
}

/// The pixel at world `x` on the horizontal line through the origin.
fn at(pixels: &[u8], x: f32) -> [u8; 3] {
    let half_w = 6.0 * W as f32 / H as f32;
    let px = ((x / half_w * 0.5 + 0.5) * W as f32) as usize;
    let i = ((H as usize / 2) * W as usize + px) * 4;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

/// Which of red, green and blue is the strongest.
fn hue(p: [u8; 3]) -> char {
    let m = p.iter().copied().max().unwrap();
    ['r', 'g', 'b'][p.iter().position(|&c| c == m).unwrap()]
}

#[test]
fn a_layered_draw_goes_between_the_sprites_by_layer() {
    let Some(lease) = shared_gpu::lease() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let (device, queue) = (&lease.gpu.device, &lease.gpu.queue);
    let target = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: W,
                height: H,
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
    let (color_view, depth_view) = (
        color.create_view(&Default::default()),
        depth.create_view(&Default::default()),
    );
    let mut renderer = SceneRenderer::new_headless(
        device,
        queue,
        FORMAT,
        W,
        H,
        RendererConfig {
            features: vec![Box::new(SpriteFeature::new())],
            ..Default::default()
        },
    );
    let mut world = FlintWorld::new();
    sprite(&mut world, "back", 8.0, [1.0, 0.0, 0.0, 1.0], 0);
    sprite(&mut world, "front", 1.0, [0.0, 1.0, 0.0, 1.0], 5);

    let frame = |renderer: &mut SceneRenderer| -> Vec<u8> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        renderer.prepare(device, queue, &world, &FrameInputs::default());
        renderer.render_frame_to(
            device,
            queue,
            &depth_view,
            &camera(),
            &color_view,
            Some(&world),
        );
        let pixels = read(device, queue, &color);
        if let Some(e) = pollster::block_on(scope.pop()) {
            panic!("validation error: {e}");
        }
        pixels
    };

    let plain = frame(&mut renderer);
    let sprites = renderer.feature::<SpriteFeature>().unwrap();
    assert_eq!(sprites.batch_count(), 1, "one texture, one batch");
    assert_eq!(hue(at(&plain, 0.0)), 'g', "{:?}", at(&plain, 0.0));
    assert_eq!(hue(at(&plain, 1.5)), 'r', "{:?}", at(&plain, 1.5));

    renderer
        .feature_mut::<SpriteFeature>()
        .unwrap()
        .add_layered(Box::<Square>::default());
    let layered = frame(&mut renderer);
    let sprites = renderer.feature_mut::<SpriteFeature>().unwrap();
    assert_eq!(sprites.batch_count(), 2, "split at layer 3");
    assert_eq!(sprites.layered_mut::<Square>().unwrap().prepared, 1);
    assert_eq!(
        hue(at(&layered, 0.0)),
        'g',
        "layer 5 over 3: {:?}",
        at(&layered, 0.0)
    );
    assert_eq!(
        hue(at(&layered, 1.5)),
        'b',
        "layer 3 over 0: {:?}",
        at(&layered, 1.5)
    );
    assert_eq!(
        hue(at(&layered, 3.0)),
        'r',
        "past the square: {:?}",
        at(&layered, 3.0)
    );
    dump("plain", &plain);
    dump("layered", &layered);
}

/// `FLINT_SPRITE_DUMP=<dir>` writes the two frames there, to look at.
fn dump(name: &str, frame: &[u8]) {
    if let Some(dir) = flint_core::env::SPRITE_DUMP.path() {
        let path = dir.join(format!("{name}.png"));
        image::save_buffer(&path, frame, W, H, image::ExtendedColorType::Rgba8).unwrap();
    }
}

fn read(device: &wgpu::Device, queue: &wgpu::Queue, color: &wgpu::Texture) -> Vec<u8> {
    let row =
        (W * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * H) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    let _ = flint_render::wait_for_gpu(device);
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped buffer range");
    let mut out = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        let at = (row * y) as usize;
        out.extend_from_slice(&data[at..at + (W * 4) as usize]);
    }
    out
}
