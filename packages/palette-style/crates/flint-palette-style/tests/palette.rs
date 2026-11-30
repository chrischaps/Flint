//! The palette style on a real device (#324; its package's since #1916):
//! every pixel in its table's colours, the colour `Palette::quantize`
//! gives for what was there, and `pixel` makes blocks of one colour. It
//! left `crates/flint-render/tests/stylize.rs` with the style (ADR 0143:
//! each family's GPU tests go with it); the frame's matcher test,
//! `the_palette_matcher_agrees_with_its_cpu_reference`, stays there.
//!
//! The renderer is handed the kernel's styles and this package's, as every
//! host that lists the package does. These need a GPU adapter. Without one
//! each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

// The renderer's own harness: one device for the binary (#598)
#[path = "../../../../../crates/flint-render/tests/shared_gpu/mod.rs"]
mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_render::palette::{nearest_two_in, Palette, PaletteMatch};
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
fn with_palette() -> RendererConfig {
    let mut styles = StyleRegistry::new();
    styles
        .register_from(
            flint_palette_style::PACKAGE_NAME,
            &flint_palette_style::STYLE,
        )
        .unwrap();
    RendererConfig {
        styles: Some(styles),
        ..Default::default()
    }
}

/// A tilted box filling the middle of the frame: silhouettes against the
/// sky and creases where its faces meet.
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

/// The distinct RGB colours of an RGBA8 frame.
fn colours(pixels: &[u8]) -> std::collections::BTreeSet<[u8; 3]> {
    pixels.chunks(4).map(|p| [p[0], p[1], p[2]]).collect()
}

/// The `period` x `period` block at cell (cx, cy) of an RGBA8 frame.
fn block(pixels: &[u8], period: usize, cx: usize, cy: usize) -> Vec<u8> {
    let size = SIZE as usize;
    (0..period)
        .flat_map(|y| {
            let start = ((cy * period + y) * size + cx * period) * 4;
            pixels[start..start + period * 4].to_vec()
        })
        .collect()
}

/// #324: the palette style draws every pixel in its table's colours, the
/// colour `Palette::quantize` gives for what was there (flat, and with
/// chroma and dither), and `pixel` makes blocks of one colour. Its nearest
/// pick is `pal_pick`, the matcher ASCII draws with, which flint-render's
/// `the_palette_matcher_agrees_with_its_cpu_reference` holds to
/// `Palette::pick`; the style's ladder is its own and is checked here.
#[test]
fn the_palette_style_quantizes_the_frame_to_its_table() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut renderer =
        SceneRenderer::new_headless(gpu.device, gpu.queue, FORMAT, SIZE, SIZE, with_palette());
    let world = box_world();
    let plain = gpu.frame(&mut renderer, &world);
    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("palette", true);
    for (name, chroma, dither) in [
        ("cga", 1.0, 0.0),
        ("cga16", 1.0, 0.0),
        ("phosphor", 1.0, 0.0),
        ("paper", 1.0, 0.0),
        ("cga16", 2.0, 1.0),
        ("paper", 1.0, 1.0),
    ] {
        let palette = Palette::builtin(name).unwrap();
        config.styles.set_option("palette", "palette", name);
        config.styles.set_param("palette", "pixel", 1.0);
        config.styles.set_param("palette", "dither", dither);
        config.styles.set_param("palette", "chroma", chroma);
        renderer.set_post_process_config(config.clone());
        renderer.ensure_style_resources(gpu.device);
        let styled = gpu.frame(&mut renderer, &world);
        let table: Vec<[u8; 3]> = palette
            .table()
            .iter()
            .map(|c| c.map(|v| (v * 255.0).round() as u8))
            .collect();
        let seen = colours(&styled);
        assert!(seen.len() >= 2, "{name}: one flat colour");
        let mut off = 0;
        let mut ties = 0;
        for (i, (p, s)) in plain.chunks(4).zip(styled.chunks(4)).enumerate() {
            let s = [s[0], s[1], s[2]];
            let cell = [(i % SIZE as usize) as i32, (i / SIZE as usize) as i32];
            assert!(
                table
                    .iter()
                    .any(|t| (0..3).all(|i| t[i].abs_diff(s[i]) <= 1)),
                "{name}: {s:?} is not in {table:?}"
            );
            // The CPU reads the plain frame's 8-bit bytes and the GPU its
            // input's floats: a colour within a rounding step of a tie
            // between two colours may go either way, and is left out (as
            // the matcher test leaves out float ties)
            let colour = [p[0], p[1], p[2]].map(|v| v as f32 / 255.0);
            if palette.matching() == PaletteMatch::Nearest {
                let ([_, _], [d1, d2]) = nearest_two_in(&palette.table(), colour, chroma);
                if d2 - d1 < 1e-4 {
                    ties += 1;
                    continue;
                }
            }
            let want = palette
                .quantize(colour, chroma, dither, cell)
                .map(|v| (v * 255.0).round() as u8);
            if (0..3).any(|i| want[i].abs_diff(s[i]) > 1) {
                off += 1;
            }
        }
        let n = (SIZE * SIZE) as usize;
        eprintln!(
            "{name} chroma {chroma} dither {dither}: {} colours, {off} of {n} pixels off the CPU's pick, {ties} near ties left out",
            seen.len()
        );
        assert!(
            ties * 20 <= n,
            "{name}: {ties} near ties is most of the frame"
        );
        assert!(
            off * 200 <= n,
            "{name} chroma {chroma} dither {dither}: {off} pixels disagree with Palette::quantize"
        );
    }

    // Four-point blocks: every 4x4 block is one colour
    config.styles.set_option("palette", "palette", "cga16");
    config.styles.set_param("palette", "pixel", 4.0);
    config.styles.set_param("palette", "dither", 1.0);
    renderer.set_post_process_config(config);
    let chunky = gpu.frame(&mut renderer, &world);
    let n = SIZE as usize / 4;
    for i in 0..n * n {
        let b = block(&chunky, 4, i % n, i / n);
        assert!(
            b.chunks(4).all(|p| p == &b[..4]),
            "block {i} is not one colour"
        );
    }
}

/// Without the package the kernel has no palette style: its table reads
/// as no style's, and the frame is the plain one byte for byte (the 2d
/// template and any game with `palette-style = false`).
#[test]
fn without_the_package_the_table_draws_nothing() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    assert!(StyleRegistry::new().find("palette").is_none());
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
    config.styles.set_enabled("palette", true);
    config.styles.set_option("palette", "palette", "cga");
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(gpu.device);
    assert_eq!(gpu.frame(&mut renderer, &world), plain);
}
