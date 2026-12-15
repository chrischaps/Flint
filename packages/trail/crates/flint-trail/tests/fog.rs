//! A ribbon in fog, on a real device (#2345): the trail feature answers
//! `Coverage::Own`, so the fog veil weighs a ribbon at its own depth and
//! the composite fogs it there. A ribbon running away from the eye over an
//! empty sky fades into the fog with the distance; without fog it doesn't.
//! The sky is never fogged by the composite, so before the veil a ribbon
//! over it was drawn unfogged however far away it ran.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![cfg(feature = "render")]
#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

// The renderer's own harness: one device for the binary (#598)
#[path = "../../../../../crates/flint-render/tests/shared_gpu/mod.rs"]
mod shared_gpu;

use flint_core::Vec3;
use flint_ecs::FlintWorld;
use flint_render::{Camera, CameraMode, RendererConfig, SceneRenderer};
use flint_trail::render::TrailFeature;
use flint_trail::store::{TrailBlend, TrailStore, TrailStyle};

const SIZE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The night behind, linear.
const SKY: [f32; 4] = [0.01, 0.01, 0.015, 1.0];
/// The fog: a pale grey.
const FOG: [f32; 3] = [0.6, 0.6, 0.6];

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

/// How high the eye is over the thread, and where on it it looks.
const EYE: f32 = 20.0;
const LOOK: f32 = 60.0;

/// 20 m up, looking down the thread at a point 60 m along it, square, 60
/// degrees: the thread runs from the bottom of the frame to above its
/// middle, its distance spread down the rows.
fn camera() -> Camera {
    Camera {
        position: Vec3::new(0.0, EYE, 0.0),
        target: Vec3::new(0.0, 0.0, -LOOK),
        fov: 60.0,
        aspect: 1.0,
        mode: CameraMode::FirstPerson,
        ..Camera::default()
    }
}

/// One green thread laid along the ground from 3 m to 150 m ahead, kept,
/// held to 6 pixels wide however far: so its near and far ends are drawn
/// alike but for the fog. Dim enough that the tonemap doesn't flatten it.
fn thread() -> TrailStore {
    let style = TrailStyle {
        color: [0.0, 0.35, 0.0, 1.0],
        color_end: [0.0, 0.35, 0.0, 1.0],
        width: 0.01,
        width_end: 0.01,
        lifetime: 1000.0,
        keep: true,
        min_pixels: 6.0,
        blend: TrailBlend::Additive,
        spacing: 0.5,
        max_spacing: 0.5,
        max_points: 4096,
        ..TrailStyle::default()
    };
    let mut store = TrailStore::new();
    for n in 0..=300 {
        store.begin(n as f32 / 60.0);
        store.feed(1, [0.0, 0.0, -3.0 - n as f32 * 0.49], &style);
        store.settle();
    }
    store
}

/// The frame, with the thread when `trail` and fog when `fog`.
fn frame(gpu: &Gpu, trail: bool, fog: bool) -> Vec<u8> {
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig {
            features: vec![Box::new(TrailFeature::default())],
            ..Default::default()
        },
    );
    renderer.set_clear_color(SKY);
    let mut config = renderer.post_process_config().clone();
    config.fog_enabled = fog;
    config.fog_color = FOG;
    config.fog_density = 0.03;
    config.fog_start = 0.0;
    // Bloom is gathered from the unfogged picture (the core's, for every
    // translucent draw), so it would add the near end's glow to the far
    config.bloom_enabled = false;
    config.ssao_enabled = false;
    renderer.set_post_process_config(config);
    let store = thread();
    let mut inputs = flint_render::FrameInputs::default();
    if trail {
        inputs.features.give(&store);
    }
    renderer.prepare(gpu.device, gpu.queue, &FlintWorld::new(), &inputs);
    renderer.render_to(
        gpu.device,
        gpu.queue,
        &gpu.depth_view,
        &camera(),
        &gpu.color_view,
    );
    let _ = flint_render::wait_for_gpu(gpu.device);
    pixels(gpu)
}

/// The last frame's RGBA8 pixels, row by row.
fn pixels(gpu: &Gpu) -> Vec<u8> {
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
    (0..SIZE as usize)
        .flat_map(|y| {
            let start = y * row as usize;
            data[start..start + SIZE as usize * 4].to_vec()
        })
        .collect()
}

/// The row the point on the thread `ahead` metres along is drawn on, and
/// how far it is from the eye.
fn row_at(ahead: f32) -> (usize, f32) {
    let below_middle = (EYE / ahead).atan() - (EYE / LOOK).atan();
    let f = 1.0 / 30.0f32.to_radians().tan();
    let row = (1.0 + below_middle.tan() * f) * 0.5 * SIZE as f32;
    (row as usize, (ahead * ahead + EYE * EYE).sqrt())
}

/// How much greener than red the thread's middle is on `row`: the fog is
/// grey, so it takes the green back to grey as it thickens.
fn green_on(pixels: &[u8], row: usize) -> i32 {
    (SIZE as usize / 2 - 3..SIZE as usize / 2 + 3)
        .map(|x| {
            let p = &pixels[(row * SIZE as usize + x) * 4..][..4];
            p[1] as i32 - p[0] as i32
        })
        .max()
        .unwrap()
}

/// #2345's done-when: a trail in a fogged scene fades into the fog with
/// distance. Without fog the thread is one green from near to far; with
/// it each row keeps what the fog leaves of it, `exp(-density x
/// distance)`, near and far, so it fades out where the fog is thick. The
/// composite leaves the sky unfogged, so this is the veil's work: a pixel
/// the ribbon covers takes the fog at the ribbon's own depth.
#[test]
fn a_thread_fades_into_the_fog_with_distance() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let clear = frame(&gpu, true, false);
    let fogged = frame(&gpu, true, true);
    let sky = frame(&gpu, false, true);
    let night = green_on(&sky, SIZE as usize / 2);
    let mut kept = Vec::new();
    for ahead in [22.0, 40.0, 70.0, 120.0] {
        let (row, distance) = row_at(ahead);
        let (c, f) = (
            green_on(&clear, row) - night,
            green_on(&fogged, row) - night,
        );
        assert!(
            c > 60,
            "the thread is drawn {ahead} m along (row {row}): {c}"
        );
        kept.push((distance, f as f32 / c as f32));
    }
    // Without fog, one green from near to far
    let rows: Vec<i32> = [22.0, 120.0]
        .map(|a| green_on(&clear, row_at(a).0))
        .to_vec();
    assert!(
        (rows[0] - rows[1]).abs() <= rows[0] / 10,
        "without fog it is one green near and far: {rows:?}"
    );
    // With it, fainter with every step away, and what is left follows the
    // fog's own falloff (through the tonemap, so loosely)
    for pair in kept.windows(2) {
        assert!(pair[1].1 < pair[0].1, "it fades with distance: {kept:?}");
    }
    let (near, far) = (kept[0], kept[kept.len() - 1]);
    assert!(near.1 > 0.35, "near, the fog leaves most of it: {kept:?}");
    assert!(far.1 < 0.1, "at {} m all but gone: {kept:?}", far.0);
}

/// Without a ribbon the fog changes nothing of the sky (it never fogs it),
/// so the grey at the far end above is the ribbon's own fog.
#[test]
fn the_sky_alone_is_not_fogged() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    assert_eq!(frame(&gpu, false, true), frame(&gpu, false, false));
}
