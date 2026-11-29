//! The four particle blend modes, untextured, against a dark backdrop and a
//! pale one (#1722). Each draws the built-in soft disc: nothing past the
//! disc's edge (so no square), something at its centre. Multiply never
//! brightens what's behind it, and premultiplied draws the soft disc as alpha
//! does, since its disc is the same one premultiplied.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_core::Vec3;
use flint_ecs::FlintWorld;
use flint_particles::{ParticleBlendMode, ParticleDraw, ParticleFrame, ParticleInstance};
use flint_render::{Camera, CameraMode, RendererConfig, SceneRenderer};

const SIZE: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The backdrops, linear: a night and a pale wall.
const DARK: [f32; 4] = [0.02, 0.02, 0.03, 1.0];
const PALE: [f32; 4] = [0.75, 0.75, 0.7, 1.0];

/// Murmuration's colour (#1722): magenta, alpha 0.75.
const COLOR: [f32; 4] = [1.0, 0.2, 0.6, 0.75];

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
        device,
        queue: &shared.queue,
        _lease: lease,
    })
}

/// Straight on at the origin from 5 m, square.
fn camera() -> Camera {
    Camera {
        position: Vec3::new(0.0, 0.0, 5.0),
        target: Vec3::ZERO,
        aspect: 1.0,
        mode: CameraMode::FirstPerson,
        ..Camera::default()
    }
}

/// One frame over `backdrop`, with one untextured 3 m particle at the
/// origin in `mode`, or none.
fn frame(gpu: &Gpu, backdrop: [f32; 4], mode: Option<ParticleBlendMode>) -> Vec<u8> {
    // Drawn by the particles package's render feature (#1738)
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig {
            features: vec![Box::new(flint_particles::render::ParticlesFeature::new())],
            ..Default::default()
        },
    );
    renderer.set_clear_color(backdrop);
    let world = FlintWorld::new();
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let instances = [ParticleInstance {
        pos_size: [0.0, 0.0, 0.0, 3.0],
        color: COLOR,
        rotation_frame: [0.0, 0.0, 1.0, 1.0],
        vel_stretch: [0.0, 0.0, 0.0, 3.0],
    }];
    let frame = mode.map(|mode| {
        ParticleFrame::of(&[ParticleDraw {
            instances: &instances,
            blend_mode: mode,
            ..Default::default()
        }])
    });
    let mut inputs = flint_render::FrameInputs::default();
    if let Some(frame) = &frame {
        inputs.features.give(frame);
    }
    renderer.prepare(gpu.device, gpu.queue, &world, &inputs);
    renderer.render_to(
        gpu.device,
        gpu.queue,
        &gpu.depth_view,
        &camera(),
        &gpu.color_view,
    );
    let pixels = read(gpu);
    if let Some(e) = pollster::block_on(scope.pop()) {
        panic!("validation error drawing {mode:?}: {e}");
    }
    pixels
}

fn read(gpu: &Gpu) -> Vec<u8> {
    let row = (SIZE * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * SIZE) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        gpu.color.as_image_copy(),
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
    gpu.queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    let _ = flint_render::wait_for_gpu(gpu.device);
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped buffer range");
    let mut out = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        let at = (row * y) as usize;
        out.extend_from_slice(&data[at..at + (SIZE * 4) as usize]);
    }
    out
}

fn pixel(frame: &[u8], x: u32, y: u32) -> [u8; 3] {
    let at = ((y * SIZE + x) * 4) as usize;
    [frame[at], frame[at + 1], frame[at + 2]]
}

/// The pixels inside the particle's quad that lie past the disc's edge:
/// the corners a square would light. The quad is 3 m at 5 m under a 45
/// degree view, so it spans about 72% of the frame.
fn quad_corners() -> Vec<(u32, u32)> {
    let half_frame = 5.0 * (22.5f32).to_radians().tan();
    let half_quad = 1.5 / half_frame * SIZE as f32 / 2.0;
    let centre = SIZE as f32 / 2.0;
    let mut out = Vec::new();
    for y in 0..SIZE {
        for x in 0..SIZE {
            let u = (x as f32 + 0.5 - centre) / half_quad;
            let v = (y as f32 + 0.5 - centre) / half_quad;
            // Inside the quad by a texel's margin, and past the disc
            // (alpha is 0 from r = 1 out).
            if u.abs() < 0.95 && v.abs() < 0.95 && (u * u + v * v).sqrt() > 1.1 {
                out.push((x, y));
            }
        }
    }
    out
}

fn most_off(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap()
}

#[test]
fn every_blend_draws_an_untextured_particle_as_a_soft_disc_on_dark_and_pale() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let corners = quad_corners();
    assert!(
        corners.len() > 40,
        "the quad's corners hold {} pixels",
        corners.len()
    );
    let centre = SIZE / 2;
    for (backdrop_name, backdrop) in [("dark", DARK), ("pale", PALE)] {
        let bare = frame(&gpu, backdrop, None);
        let behind = pixel(&bare, centre, centre);
        for mode in ParticleBlendMode::ALL {
            let drawn = frame(&gpu, backdrop, Some(mode));
            // Past the disc's edge the frame is the backdrop: no square.
            let worst = corners
                .iter()
                .map(|&(x, y)| most_off(pixel(&drawn, x, y), pixel(&bare, x, y)))
                .max()
                .unwrap();
            assert!(
                worst <= 1,
                "{mode:?} on {backdrop_name}: the quad's corners moved by {worst} levels \
                 past the disc's edge (a square)"
            );
            // And the disc's centre shows the particle.
            let at = pixel(&drawn, centre, centre);
            assert!(
                most_off(at, behind) > 8,
                "{mode:?} on {backdrop_name}: the centre {at:?} is the backdrop {behind:?}"
            );
            eprintln!("{mode:?} on {backdrop_name}: centre {at:?} over {behind:?}, corners within {worst}");
        }
    }
}

#[test]
fn multiply_never_brightens_and_darkens_toward_the_colour() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    for (backdrop_name, backdrop) in [("dark", DARK), ("pale", PALE)] {
        let bare = frame(&gpu, backdrop, None);
        let drawn = frame(&gpu, backdrop, Some(ParticleBlendMode::Multiply));
        let brighter = bare
            .chunks(4)
            .zip(drawn.chunks(4))
            .filter(|(b, d)| (0..3).any(|c| d[c] > b[c].saturating_add(1)))
            .count();
        assert_eq!(
            brighter, 0,
            "multiply on {backdrop_name}: {brighter} pixels brighter than the backdrop"
        );
    }
    // On the pale wall the centre goes toward the wall times the colour
    // (1, 0.2, 0.6) by 0.75: red stays, green falls most, blue between.
    let bare = frame(&gpu, PALE, None);
    let drawn = frame(&gpu, PALE, Some(ParticleBlendMode::Multiply));
    let (b, d) = (
        pixel(&bare, SIZE / 2, SIZE / 2),
        pixel(&drawn, SIZE / 2, SIZE / 2),
    );
    let fall = |c: usize| b[c] as i32 - d[c] as i32;
    assert!(fall(0).abs() <= 2, "red moved: {b:?} -> {d:?}");
    assert!(fall(1) > 30, "green didn't fall: {b:?} -> {d:?}");
    assert!(
        fall(1) > fall(2) && fall(2) > fall(0) + 4,
        "the channels didn't fall in the colour's order: {b:?} -> {d:?}"
    );
}

#[test]
fn premultiplied_draws_the_soft_disc_as_alpha_does() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    for (backdrop_name, backdrop) in [("dark", DARK), ("pale", PALE)] {
        let alpha = frame(&gpu, backdrop, Some(ParticleBlendMode::Alpha));
        let premultiplied = frame(&gpu, backdrop, Some(ParticleBlendMode::Premultiplied));
        let worst = alpha
            .chunks(4)
            .zip(premultiplied.chunks(4))
            .map(|(a, p)| (0..3).map(|c| a[c].abs_diff(p[c])).max().unwrap())
            .max()
            .unwrap();
        assert!(
            worst <= 2,
            "premultiplied on {backdrop_name} is {worst} levels off alpha's soft disc"
        );
    }
}
