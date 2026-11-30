//! The Kuwahara style on a real device (#262; its package's since #1957):
//! the paint's boil (#214) changes with the drawing and only with the
//! drawing, and the boil's paint is found through the registry. It left
//! `crates/flint-render/tests/shading_boil.rs` with the style (ADR 0143:
//! each family's GPU tests go with it); the ink's, contour's, is the
//! contour package's `tests/contour.rs`. The frame's chain and blend tests
//! that draw Kuwahara beside invert stay in `tests/stylize.rs`.
//!
//! The renderer is handed the kernel's styles and this package's, as every
//! host that lists the package does. These need a GPU adapter. Without one
//! each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

// The renderer's own harness: one device for the binary (#598)
#[path = "../../../../../crates/flint-render/tests/shared_gpu/mod.rs"]
mod shared_gpu;

use flint_core::field_frame::BoilFrame;
use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_render::stylize::{ShadingBoil, StyleRegistry};
use flint_render::{Camera, DebugMode, PostProcessConfig, RendererConfig, SceneRenderer, Vertex};

const SIZE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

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

macro_rules! gpu_or_skip {
    () => {
        match gpu() {
            Some(g) => g,
            None => {
                eprintln!("no GPU adapter; skipping");
                return;
            }
        }
    };
}

/// A pale square raised over a darker ground: one clean silhouette to ink.
struct Bench {
    renderer: SceneRenderer,
    world: FlintWorld,
    camera: Camera,
}

fn square(half: f32, color: [f32; 4]) -> (Vec<Vertex>, Vec<u32>) {
    let v = |x: f32, z: f32| Vertex {
        position: [x, 0.0, z],
        normal: [0.0, 1.0, 0.0],
        color,
        uv: [0.0, 0.0],
    };
    let vertices = vec![
        v(-half, -half),
        v(-half, half),
        v(half, half),
        v(half, -half),
    ];
    let indices = vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2];
    (vertices, indices)
}

fn spawn(world: &mut FlintWorld, name: &str, position: [f32; 3]) {
    let id = world.spawn(name).unwrap();
    let mut transform = toml::Table::new();
    transform.insert(
        "position".into(),
        toml::Value::Array(position.iter().map(|&p| (p as f64).into()).collect()),
    );
    world
        .set_component(id, "transform", transform.into())
        .unwrap();
    let mut model = toml::Table::new();
    model.insert("asset".into(), name.into());
    model.insert("runtime".into(), true.into());
    world.set_component(id, "model", model.into()).unwrap();
}

impl Gpu {
    fn bench(&self) -> Bench {
        let mut renderer = SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            with_kuwahara(),
        );
        renderer.set_debug_mode(DebugMode::Unlit);
        for (name, half, color) in [
            ("ground", 40.0, [0.25, 0.3, 0.2, 1.0]),
            ("card", 3.0, [0.8, 0.75, 0.6, 1.0]),
        ] {
            let (vertices, indices) = square(half, color);
            renderer.load_procedural_mesh(
                self.device,
                name,
                &vertices,
                &indices,
                ImportedMaterial::vertex_colored(name),
            );
        }
        let mut world = FlintWorld::new();
        spawn(&mut world, "ground", [0.0; 3]);
        spawn(&mut world, "card", [0.0, 2.0, 0.0]);
        let mut camera = Camera {
            distance: 14.0,
            pitch: 70f32.to_radians(),
            yaw: 20f32.to_radians(),
            ..Default::default()
        };
        camera.update_orbit();
        Bench {
            renderer,
            world,
            camera,
        }
    }

    /// Render one frame with this config and drawing, and read it all back.
    fn pixels(&self, bench: &mut Bench, config: &PostProcessConfig, boil: BoilFrame) -> Vec<u8> {
        bench.renderer.set_post_process_config(config.clone());
        bench.renderer.ensure_style_resources(self.device);
        bench.renderer.prepare(
            self.device,
            self.queue,
            &bench.world,
            &flint_render::FrameInputs {
                boil,
                ..Default::default()
            },
        );
        bench.renderer.render_to(
            self.device,
            self.queue,
            &self.depth_view,
            &bench.camera,
            &self.color_view,
        );
        let _ = flint_render::wait_for_gpu(self.device);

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
fn with_kuwahara() -> RendererConfig {
    RendererConfig {
        styles: Some(registry()),
        ..Default::default()
    }
}

fn registry() -> StyleRegistry {
    let mut styles = StyleRegistry::new();
    styles
        .register_from(flint_kuwahara::PACKAGE_NAME, &flint_kuwahara::STYLE)
        .expect("kuwahara registers");
    styles
}

fn drawing(seed: u32, amount: f32) -> BoilFrame {
    BoilFrame {
        seed,
        amount,
        step: 0.25,
    }
}

fn bare() -> PostProcessConfig {
    PostProcessConfig {
        ssao_enabled: false,
        bloom_enabled: false,
        vignette_enabled: false,
        ..Default::default()
    }
}

/// `config` with `style`'s boil at `amount`.
fn boiling(mut config: PostProcessConfig, style: &str, amount: f32) -> PostProcessConfig {
    config.styles.set_param(style, "boil", amount);
    config
}

fn painted() -> PostProcessConfig {
    let mut config = bare();
    // Kuwahara is a style since #298, and its boil one of its params (#599)
    config.styles.set_enabled("kuwahara", true);
    config.styles.set_param("kuwahara", "radius", 3.0);
    boiling(config, "kuwahara", 0.5)
}

#[test]
fn paint_changes_with_the_drawing_and_with_nothing_else() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench();
    let config = painted();
    let first = gpu.pixels(&mut bench, &config, drawing(1, 1.0));
    let held = gpu.pixels(&mut bench, &config, drawing(1, 1.0));
    let next = gpu.pixels(&mut bench, &config, drawing(2, 1.0));
    assert_eq!(first, held, "a held drawing must repeat byte for byte");
    assert_ne!(first, next, "a new drawing must move the paint");
}

#[test]
fn with_no_amount_the_drawing_means_nothing() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench();
    {
        let config = painted();
        // A field whose jitter is 0, and a scene with no field at all.
        let a = gpu.pixels(&mut bench, &config, drawing(1, 0.0));
        let b = gpu.pixels(&mut bench, &config, drawing(2, 0.0));
        let none = gpu.pixels(&mut bench, &config, BoilFrame::default());
        assert_eq!(a, b);
        assert_eq!(a, none);
    }
    // Likewise a scene with a field that hasn't asked its pass to boil.
    {
        let config = boiling(painted(), "kuwahara", 0.0);
        let a = gpu.pixels(&mut bench, &config, drawing(1, 1.0));
        let b = gpu.pixels(&mut bench, &config, drawing(2, 1.0));
        assert_eq!(a, b);
    }
}

/// The kernel's boil amounts find Kuwahara's `boil` as the paint once the
/// package's style is registered (ADR 0143 decision 4), and write it
/// without switching the style on.
#[test]
fn the_boils_paint_is_kuwaharas_once_it_registers() {
    let _ = registry();
    let found = flint_render::stylize::shading_boil(ShadingBoil::Paint);
    assert_eq!(found.map(|(d, p)| (d.name, p)), Some(("kuwahara", "boil")));
    let mut config = bare();
    config.set_boil_amounts(0.75, 0.0);
    assert_eq!(config.boil_amounts().0, 0.75);
    assert_eq!(config.styles.param("kuwahara", "boil"), Some(0.75));
    assert!(
        !config.styles.is_enabled("kuwahara"),
        "a boil switches nothing on"
    );
}

/// A scene's old flat keys fold into the style's table once the package's
/// style is registered: they are its descriptor's `legacy_keys`, and the
/// package's schema declares the same six (ADR 0143 decision 4).
#[test]
fn the_old_flat_keys_are_the_descriptors_and_the_schemas() {
    let styles = registry();
    let def: flint_scene::PostProcessDef =
        toml::from_str("kuwahara_enabled = true\nkuwahara_radius = 4\nkuwahara_boil = 0.5")
            .unwrap();
    let config = flint_render::postprocess::post_process_config_from_def(&def, &styles);
    assert!(config.styles.is_enabled("kuwahara"));
    assert_eq!(config.styles.param("kuwahara", "radius"), Some(4.0));
    assert_eq!(config.styles.param("kuwahara", "boil"), Some(0.5));
    // Radius alone leaves the filter off, as before the table
    let radius_only: flint_scene::PostProcessDef = toml::from_str("kuwahara_radius = 6").unwrap();
    let config = flint_render::postprocess::post_process_config_from_def(&radius_only, &styles);
    assert!(!config.styles.is_enabled("kuwahara"));

    let schema: toml::Table =
        toml::from_str(include_str!("../../../schemas/scene/post_process.toml")).unwrap();
    let fields = schema["table"]["post_process"]["fields"]
        .as_table()
        .unwrap();
    let mut declared: Vec<&str> = fields.keys().map(String::as_str).collect();
    declared.sort();
    let mut keys: Vec<&str> = flint_kuwahara::LEGACY_KEYS
        .iter()
        .map(|(k, _)| *k)
        .collect();
    keys.sort();
    assert_eq!(declared, keys, "the schema declares the descriptor's keys");
    for (old, key) in flint_kuwahara::LEGACY_KEYS {
        let known =
            key == &"enabled" || flint_kuwahara::STYLE.params.iter().any(|p| p.name == *key);
        assert!(
            known,
            "{old} folds into `{key}`, which the style doesn't have"
        );
    }
}
