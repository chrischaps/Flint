//! The pencil style on a real device (#273; its package's since #1980):
//! its strokes on a local grid ride on the prop they hatch (#544). It left
//! `crates/flint-render/tests/stylize.rs` with the style (ADR 0143: each
//! family's GPU tests go with it); the frame's tests that draw pencil
//! beside ASCII, contour and the rest (the shared edges, ownership, the
//! cross-fade, the variant table) stay there, on a dev-dependency.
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

/// The kernel's styles and pencil, as a host that lists the package has.
fn with_pencil() -> RendererConfig {
    let mut styles = StyleRegistry::new();
    styles
        .register_from(flint_pencil::PACKAGE_NAME, &flint_pencil::STYLE)
        .unwrap();
    RendererConfig {
        styles: Some(styles),
        ..Default::default()
    }
}

struct Gpu {
    device: &'static wgpu::Device,
    queue: &'static wgpu::Queue,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    _lease: shared_gpu::Lease,
}

/// The shared device (#598), alongside the other tests holding it.
fn gpu() -> Option<Gpu> {
    shared_gpu::lease().map(frame_for)
}

fn frame_for(lease: shared_gpu::Lease) -> Gpu {
    let shared = lease.gpu;
    let device = &shared.device;
    {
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
        let color = target(FORMAT, attach | wgpu::TextureUsages::COPY_SRC);
        let depth = target(
            wgpu::TextureFormat::Depth32Float,
            attach | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        Gpu {
            color_view: color.create_view(&Default::default()),
            depth_view: depth.create_view(&Default::default()),
            color,
            device,
            queue: &shared.queue,
            _lease: lease,
        }
    }
}

impl Gpu {
    /// The last frame's RGBA8 pixels, row by row.
    fn pixels(&self) -> Vec<u8> {
        read_pixels(self.device, self.queue, &self.color, SIZE)
    }
}

/// A `size`-square RGBA8 texture's pixels, row by row.
fn read_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    color: &wgpu::Texture,
    size: u32,
) -> Vec<u8> {
    {
        let row = (size * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * size) as u64,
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
                width: size,
                height: size,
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
        (0..size as usize)
            .flat_map(|y| {
                let start = y * row as usize;
                data[start..start + size as usize * 4].to_vec()
            })
            .collect()
    }
}

/// #544: `grid = "local"` lays pencil's strokes in the styled root's own
/// space. Move a cube and the camera together, by a turn and a step, and
/// the camera sees the same cube: its local strokes draw the same picture,
/// while `grid = "world"` strokes, which belong to the world, change. The
/// cube is unlit, so moving it under the lights changes no tone.
#[test]
fn local_strokes_ride_on_the_prop_and_world_strokes_stay_behind() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    // A point turned `yaw` degrees about +Y, then stepped by `step`
    let moved = |p: [f64; 3], yaw: f64, step: [f64; 3]| {
        let (s, c) = yaw.to_radians().sin_cos();
        [
            c * p[0] + s * p[2] + step[0],
            p[1] + step[1],
            -s * p[0] + c * p[2] + step[2],
        ]
    };
    let draw = |grid: &str, yaw: f64, step: [f64; 3]| {
        let mut world = FlintWorld::new();
        let cube = world.spawn("cube").unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3(moved([0.4, 0.0, -0.3], yaw, step)));
        // Euler ZYX with no roll: a turn about Y adds to the yaw
        transform.insert("rotation".into(), vec3([20.0, 35.0 + yaw, 0.0]));
        world
            .set_component(cube, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-2.5, -2.5, -2.5]));
        bounds.insert("max".into(), vec3([2.5, 2.5, 2.5]));
        world.set_component(cube, "bounds", bounds.into()).unwrap();
        let mut material = toml::Table::new();
        material.insert("color".into(), vec3([0.35, 0.35, 0.35]));
        material.insert("unlit".into(), true.into());
        world
            .set_component(cube, "material", material.into())
            .unwrap();
        let mut pencil = toml::Table::new();
        pencil.insert("grid".into(), grid.into());
        world
            .set_component(cube, "pencil_style", pencil.into())
            .unwrap();

        let mut renderer =
            SceneRenderer::new_headless(gpu.device, gpu.queue, FORMAT, SIZE, SIZE, with_pencil());
        let at = |p: [f64; 3]| {
            let p = moved(p, yaw, step);
            flint_core::Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
        };
        let camera = Camera {
            position: at([7.0, 6.0, 9.0]),
            target: at([0.4, 0.0, -0.3]),
            aspect: 1.0,
            ..Camera::default()
        };
        renderer.prepare(
            gpu.device,
            gpu.queue,
            &world,
            &flint_render::FrameInputs::default(),
        );
        renderer.render_to(
            gpu.device,
            gpu.queue,
            &gpu.depth_view,
            &camera,
            &gpu.color_view,
        );
        let _ = flint_render::wait_for_gpu(gpu.device);
        gpu.pixels()
    };
    // Pixels whose colour moved by more than float noise
    let differ = |a: &[u8], b: &[u8]| {
        a.chunks(4)
            .zip(b.chunks(4))
            .filter(|(p, q)| (0..3).any(|c| p[c].abs_diff(q[c]) > 8))
            .count()
    };
    let (yaw, step) = (50.0, [0.37, 0.21, -0.61]);
    let local = draw("local", 0.0, [0.0; 3]);
    let local_moved = draw("local", yaw, step);
    let world = draw("world", 0.0, [0.0; 3]);
    let world_moved = draw("world", yaw, step);
    let (local_d, world_d) = (differ(&local, &local_moved), differ(&world, &world_moved));
    eprintln!(
        "moved with the camera: local strokes changed {local_d} pixels, world strokes {world_d} \
         (of {})",
        SIZE * SIZE
    );
    assert_ne!(local, world, "the two grids drew the same strokes");
    assert!(
        world_d > 150,
        "world strokes should stay with the world as the cube moves: only {world_d} changed"
    );
    assert!(
        local_d * 10 < world_d,
        "local strokes should ride on the cube: {local_d} pixels changed against world's {world_d}"
    );
}
