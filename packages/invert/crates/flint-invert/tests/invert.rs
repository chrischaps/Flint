//! The invert style on a real device, from its own crate (#1939): a style
//! built outside flint-render, its shader the frame's public prelude
//! (`stylize::prelude::CORE`) and its own `invert.wgsl` joined by
//! `kit::Wgsl::compose`, drawn by the kernel's style frame. Invert is the
//! template a new style package starts from, so this is the template's
//! GPU test too: the frame is the plain one's negative pixel for pixel,
//! half of it is grey, and without the package its table draws nothing.
//!
//! The renderer is handed the kernel's styles and this package's, as every
//! host that lists the package does. These need a GPU adapter. Without one
//! each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

// The renderer's own harness: one device for the binary (#598)
#[path = "../../../../../crates/flint-render/tests/shared_gpu/mod.rs"]
mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_render::stylize::StyleRegistry;
use flint_render::{Camera, RendererConfig, SceneRenderer};

const SIZE: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The shared device and this test's own frame to draw into. Fields drop
/// in order, so the targets go before the lease gives the turn back.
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
    let device = &shared.device;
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
    let color = target(
        FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = target(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    Some(Gpu {
        color_view: color.create_view(&Default::default()),
        depth_view: depth.create_view(&Default::default()),
        color,
        device,
        queue: &shared.queue,
        _lease: lease,
    })
}

impl Gpu {
    fn frame(&self, renderer: &mut SceneRenderer, world: &FlintWorld) -> Vec<u8> {
        renderer.prepare(
            self.device,
            self.queue,
            world,
            &flint_render::FrameInputs::default(),
        );
        renderer.render_to(
            self.device,
            self.queue,
            &self.depth_view,
            &Camera::default(),
            &self.color_view,
        );
        let _ = flint_render::wait_for_gpu(self.device);
        self.pixels()
    }

    /// The last frame's RGBA8 pixels, row by row.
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
}

/// The kernel's styles and this package's, as a host that lists it holds
/// them.
fn with_invert() -> RendererConfig {
    let mut styles = StyleRegistry::new();
    styles
        .register_from(flint_invert::PACKAGE_NAME, &flint_invert::STYLE)
        .unwrap();
    RendererConfig {
        styles: Some(styles),
        ..Default::default()
    }
}

/// A tilted box filling the middle of the frame, over the sky: shaded
/// faces and a gradient behind, so the frame has many values to invert.
fn box_world() -> FlintWorld {
    let mut world = FlintWorld::new();
    let cube = world.spawn("cube").unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("position".into(), vec3([0.0, 0.0, 0.0]));
    transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
    world
        .set_component(cube, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-3.0, -3.0, -3.0]));
    bounds.insert("max".into(), vec3([3.0, 3.0, 3.0]));
    world.set_component(cube, "bounds", bounds.into()).unwrap();
    world
}

/// The largest difference of any RGB channel between `want(plain)` and
/// what was drawn, over the frame.
fn worst(plain: &[u8], drawn: &[u8], want: impl Fn(u8) -> f32) -> f32 {
    plain
        .chunks(4)
        .zip(drawn.chunks(4))
        .flat_map(|(p, d)| (0..3).map(move |i| (p[i], d[i])))
        .map(|(p, d)| (want(p) - d as f32).abs())
        .fold(0.0, f32::max)
}

/// #1939's done-when, from the package's own crate: the style composed of
/// the public prelude and its own file draws through the kernel's frame.
/// On an sRGB target it inverts what the viewer sees, so each byte of the
/// full negative is 255 less the plain frame's, and at `strength` 0.5
/// every pixel is mid-grey (`mix(v, 1 - v, 0.5)`), up to the rounding of
/// the frame's 8-bit sRGB stages.
#[test]
fn the_package_built_style_draws_the_frames_negative() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut renderer =
        SceneRenderer::new_headless(gpu.device, gpu.queue, FORMAT, SIZE, SIZE, with_invert());
    let world = box_world();
    let plain = gpu.frame(&mut renderer, &world);
    let values: std::collections::BTreeSet<u8> =
        plain.chunks(4).flat_map(|p| p[..3].to_vec()).collect();
    assert!(
        values.len() >= 16,
        "the plain frame is nearly flat: {values:?}"
    );

    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("invert", true);
    config.styles.set_param("invert", "strength", 1.0);
    renderer.set_post_process_config(config.clone());
    renderer.ensure_style_resources(gpu.device);
    let negative = gpu.frame(&mut renderer, &world);
    let off = worst(&plain, &negative, |p| 255.0 - p as f32);
    assert!(off <= 2.0, "the negative is {off} levels off 255 - plain");
    // Alpha is the input's
    assert!(plain
        .chunks(4)
        .zip(negative.chunks(4))
        .all(|(p, n)| p[3] == n[3]));

    config.styles.set_param("invert", "strength", 0.5);
    renderer.set_post_process_config(config);
    let half = gpu.frame(&mut renderer, &world);
    let off = worst(&plain, &half, |_| 127.5);
    assert!(off <= 2.5, "half of the way is {off} levels off mid-grey");
}

/// Without the package the kernel has no invert style: its table reads as
/// no style's, and the frame is the plain one byte for byte (a game with
/// `invert = false`).
#[test]
fn without_the_package_the_table_draws_nothing() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    assert!(StyleRegistry::new().find("invert").is_none());
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let world = box_world();
    let plain = gpu.frame(&mut renderer, &world);
    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("invert", true);
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(gpu.device);
    assert_eq!(gpu.frame(&mut renderer, &world), plain);
}
