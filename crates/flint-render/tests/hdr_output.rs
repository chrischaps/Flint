//! HDR output (#1356) on the GPU: the composite's HDR variant and the
//! window's output pass, read back as floats.
//!
//! No HDR display is needed: the composite draws into the float stage and
//! the output pass into a float texture standing in for the swapchain, so
//! what an HDR display would be sent is read here exactly.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_render::hdr_output::{
    aces, Encoding, HdrOutput, HdrSpec, KNEE, OVERLAY_FORMAT, STAGE_FORMAT,
};
use flint_render::{
    Camera, DebugMode, HdrTone, PostProcessConfig, RendererConfig, SceneRenderer, Vertex,
};

const SIZE: u32 = 128;

macro_rules! gpu_or_skip {
    () => {
        match shared_gpu::lease() {
            Some(lease) => lease,
            None => {
                eprintln!("no GPU adapter; skipping");
                return;
            }
        }
    };
}

/// f32 to IEEE half, round to nearest (normal numbers, zero).
fn to_half(v: f32) -> u16 {
    if v == 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mant = bits & 0x7f_ffff;
    let rounded = (mant + 0x1000) >> 13;
    sign | (((exp as u32) << 10) + rounded) as u16
}

fn from_half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let mant = (h & 0x3ff) as f32;
    match exp {
        0 => sign * mant * 2f32.powi(-24),
        31 => f32::INFINITY,
        _ => sign * (1.0 + mant / 1024.0) * 2f32.powi(exp - 15),
    }
}

fn texture(device: &wgpu::Device, w: u32, h: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// A float texture's texels, RGBA, as f32.
fn read_half(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture) -> Vec<[f32; 4]> {
    let (w, h) = (tex.width(), tex.height());
    let row =
        (w * 8).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        tex.size(),
    );
    queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    let _ = flint_render::wait_for_gpu(device);
    let data = buffer.slice(..).get_mapped_range().expect("mapped");
    let mut out = Vec::new();
    for y in 0..h as usize {
        for x in 0..w as usize {
            let at = y * row as usize + x * 8;
            let c =
                |i: usize| from_half(u16::from_le_bytes([data[at + i * 2], data[at + i * 2 + 1]]));
            out.push([c(0), c(1), c(2), c(3)]);
        }
    }
    out
}

/// An unlit ramp in X from black to `top` (linear), filling the view, into
/// the float stage; the green channel of each pixel, with and without the
/// HDR curve.
fn ramp(lease: &shared_gpu::Lease, top: f32, tone: Option<HdrTone>) -> Vec<f32> {
    let device = &lease.gpu.device;
    let queue = &lease.gpu.queue;
    let mut renderer = SceneRenderer::new_headless(
        device,
        queue,
        STAGE_FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_debug_mode(DebugMode::Unlit);
    renderer.set_hdr_tone(tone);
    assert_eq!(renderer.hdr_tone(), tone);
    let half = 2.6;
    let v = |x: f32, z: f32, c: f32| Vertex {
        position: [x, 0.0, z],
        normal: [0.0, 1.0, 0.0],
        color: [c, c, c, 1.0],
        uv: [0.0, 0.0],
    };
    let vertices = vec![
        v(-half, -half, 0.0),
        v(-half, half, 0.0),
        v(half, half, top),
        v(half, -half, top),
    ];
    let indices = vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2];
    renderer.load_procedural_mesh(
        device,
        "ramp",
        &vertices,
        &indices,
        ImportedMaterial::vertex_colored("ramp"),
    );
    let mut world = FlintWorld::new();
    let id = world.spawn("ramp").unwrap();
    world
        .set_component(
            id,
            "transform",
            toml::toml! { position = [0.0, 0.0, 0.0] }.into(),
        )
        .unwrap();
    world
        .set_component(
            id,
            "model",
            toml::toml! { asset = "ramp"
            runtime = true }
            .into(),
        )
        .unwrap();
    let mut camera = Camera {
        distance: 6.0,
        pitch: 89f32.to_radians(),
        yaw: 0.0,
        ..Default::default()
    };
    camera.update_orbit();
    renderer.set_post_process_config(PostProcessConfig {
        ssao_enabled: false,
        bloom_enabled: false,
        vignette_enabled: false,
        ..Default::default()
    });
    renderer.prepare(device, queue, &world, &flint_render::FrameInputs::default());
    let color = texture(device, SIZE, SIZE, STAGE_FORMAT);
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: color.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    renderer.render_to(
        device,
        queue,
        &depth.create_view(&Default::default()),
        &camera,
        &color.create_view(&Default::default()),
    );
    let _ = flint_render::wait_for_gpu(device);
    read_half(device, queue, &color)
        .iter()
        .map(|p| p[1])
        .collect()
}

/// The exposed input ACES maps to `y` (for y under ACES's top).
fn aces_inverse(y: f32) -> f32 {
    let (mut lo, mut hi) = (0.0f32, 64.0f32);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if aces(mid) < y {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

#[test]
fn the_hdr_composite_is_the_sdr_picture_below_the_knee_and_rises_past_white() {
    let lease = gpu_or_skip!();
    let tone = HdrTone::new(4.0);
    let sdr = ramp(&lease, 24.0, None);
    let hdr = ramp(&lease, 24.0, Some(tone));
    let max = |v: &[f32]| v.iter().cloned().fold(0.0f32, f32::max);
    eprintln!("brightest: SDR {:.3}, HDR {:.3}", max(&sdr), max(&hdr));
    // The middle row, every 8th pixel: what each composite drew
    let row = (SIZE / 2 * SIZE) as usize;
    for x in (0..SIZE as usize).step_by(8) {
        eprintln!("x {x:3}: SDR {:.4} HDR {:.4}", sdr[row + x], hdr[row + x]);
    }
    assert!(max(&sdr) <= 1.0, "the SDR composite stops at white");
    assert!(
        max(&hdr) > 2.5 && max(&hdr) < 4.0,
        "HDR reaches toward 4x: {}",
        max(&hdr)
    );
    let (mut same, mut checked) = (0, 0);
    for (s, h) in sdr.iter().zip(&hdr) {
        if *s < KNEE - 0.01 {
            // Under the knee the HDR frame is the SDR one, exactly
            assert_eq!(s.to_bits(), h.to_bits(), "{s} vs {h}");
            same += 1;
        } else if *s < 0.97 {
            // Over it the GPU's curve is the CPU twin's at the same input
            let want = tone.map(aces_inverse(*s));
            assert!(
                (h - want).abs() < 0.02 * want.max(1.0),
                "SDR {s}: HDR {h}, want {want}"
            );
            checked += 1;
        }
    }
    assert!(
        same > 1000 && checked > 100,
        "{same} under the knee, {checked} over"
    );
}

fn spec(encoding: Encoding, white: Option<f32>) -> HdrSpec {
    HdrSpec {
        encoding,
        tone: HdrTone::new(4.0),
        sdr_white_nits: white,
    }
}

/// Four stage texels and four HUD texels through the output pass into a
/// float target, twice (the overlay is cleared by the first).
fn output_pass(lease: &shared_gpu::Lease, spec: HdrSpec) -> [Vec<[f32; 4]>; 2] {
    let device = &lease.gpu.device;
    let queue = &lease.gpu.queue;
    let out = HdrOutput::new(device, queue, spec, STAGE_FORMAT, (4, 1));
    let stage: Vec<u8> = [0.5f32, 2.0, 2.0, 1.0]
        .iter()
        .flat_map(|&v| [v, v, v, 1.0])
        .flat_map(|v| to_half(v).to_le_bytes())
        .collect();
    // Nothing, nothing, opaque white, black at half alpha (premultiplied)
    let hud: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 128];
    let write = |tex: &wgpu::Texture, bytes: &[u8], texel: u32| {
        queue.write_texture(
            tex.as_image_copy(),
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * texel),
                rows_per_image: None,
            },
            tex.size(),
        );
    };
    write(out.stage(), &stage, 8);
    assert_eq!(out.overlay().format(), OVERLAY_FORMAT);
    write(out.overlay(), &hud, 4);
    let target = texture(device, 4, 1, STAGE_FORMAT);
    let view = target.create_view(&Default::default());
    let mut frames = Vec::new();
    for _ in 0..2 {
        let mut encoder = device.create_command_encoder(&Default::default());
        out.encode(&mut encoder, &view);
        queue.submit([encoder.finish()]);
        frames.push(read_half(device, queue, &target));
    }
    [frames.remove(0), frames.remove(0)]
}

fn srgb_encode(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_decode(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn close(got: f32, want: f32) -> bool {
    (got - want).abs() <= 0.004 * want.abs().max(1.0)
}

#[test]
fn the_output_pass_lays_the_hud_at_sdr_white_and_encodes_scrgb() {
    let lease = gpu_or_skip!();
    // SDR white at 250 nits: scRGB 3.125
    let s = 250.0 / 80.0;
    let [first, second] = output_pass(&lease, spec(Encoding::ScRgb, Some(250.0)));
    let half_black = srgb_decode((1.0 - 128.0 / 255.0) * srgb_encode(1.0)) * s;
    let want = [0.5 * s, 2.0 * s, 1.0 * s, half_black];
    for (i, (got, want)) in first.iter().zip(want).enumerate() {
        assert!(close(got[0], want), "texel {i}: {} want {want}", got[0]);
    }
    // A highlight with no HUD over it keeps its HDR value; white text sits
    // at SDR white, not at the highlight's
    assert!(first[1][0] > first[2][0] * 1.9);
    // The overlay was cleared: the next frame is the stage alone
    let bare = [0.5 * s, 2.0 * s, 2.0 * s, 1.0 * s];
    for (i, (got, want)) in second.iter().zip(bare).enumerate() {
        assert!(
            close(got[0], want),
            "frame 2 texel {i}: {} want {want}",
            got[0]
        );
    }
}

#[test]
fn the_output_pass_encodes_pq_and_extended_srgb() {
    let lease = gpu_or_skip!();
    // ST 2084's constants, exact in f64
    let pq = |nits: f32| {
        let (m1, m2) = (0.1593017578125f64, 78.84375f64);
        let (c1, c2, c3) = (0.8359375f64, 18.8515625f64, 18.6875f64);
        let yp = (f64::from(nits) / 10000.0).powf(m1);
        ((c1 + c2 * yp) / (1.0 + c3 * yp)).powf(m2) as f32
    };
    // A grey stays grey through BT.709 to BT.2020 (each row sums to 1)
    let [first, _] = output_pass(&lease, spec(Encoding::Pq, None));
    let white = flint_render::hdr_output::PQ_REFERENCE_WHITE_NITS;
    assert!(close(first[0][0], pq(0.5 * white)), "{}", first[0][0]);
    assert!(close(first[1][0], pq(2.0 * white)), "{}", first[1][0]);
    assert!(close(first[2][0], pq(white)), "{}", first[2][0]);
    eprintln!("PQ of SDR white (203 nits): {:.4}", first[2][0]);
    let [first, _] = output_pass(&lease, spec(Encoding::ExtendedSrgb, None));
    let ext = |c: f32| 1.055 * c.powf(1.0 / 2.4) - 0.055;
    assert!(close(first[1][0], ext(2.0)), "{}", first[1][0]);
    assert!(first[1][0] > 1.0, "a highlight past white stays past it");
    assert!(close(first[2][0], 1.0), "{}", first[2][0]);
}
