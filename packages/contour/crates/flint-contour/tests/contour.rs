//! The contour style on a real device (#214, #599; its package's since
//! #1916): ink round a silhouette and none on flat ground, and the ink's
//! boil, which changes with the drawing and only with the drawing. It
//! left `crates/flint-render/tests/shading_boil.rs` with the style (ADR
//! 0143: each family's GPU tests go with it); the paint's boil, Kuwahara's,
//! stays there. The kernel's test that ASCII, pencil and contour share one
//! edge pass stays in `tests/stylize.rs`, with this crate as a
//! dev-dependency.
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
            with_contour(),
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
fn with_contour() -> RendererConfig {
    RendererConfig {
        styles: Some(registry()),
        ..Default::default()
    }
}

fn registry() -> StyleRegistry {
    let mut styles = StyleRegistry::new();
    styles
        .register_from(flint_contour::PACKAGE_NAME, &flint_contour::STYLE)
        .expect("contour registers");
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

/// `config` with the contour style on or off.
fn contour(mut config: PostProcessConfig, on: bool) -> PostProcessConfig {
    config.styles.set_enabled("contour", on);
    config
}

/// The contour, a registered style since #599, boiling.
fn inked() -> PostProcessConfig {
    boiling(contour(bare(), true), "contour", 1.0)
}

/// Pixels darker by more than a little than the same pixel of `plain`.
fn darkened(with: &[u8], plain: &[u8]) -> usize {
    with.chunks(4)
        .zip(plain.chunks(4))
        .filter(|(a, b)| (0..3).any(|i| i32::from(b[i]) - i32::from(a[i]) > 40))
        .count()
}

#[test]
fn the_contour_inks_a_silhouette_and_leaves_flat_ground_alone() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench();
    let plain = contour(inked(), false);
    let without = gpu.pixels(&mut bench, &plain, BoilFrame::default());
    let still = boiling(inked(), "contour", 0.0);
    let with = gpu.pixels(&mut bench, &still, BoilFrame::default());

    let lines = darkened(&with, &without);
    let frame = (SIZE * SIZE) as usize;
    assert!(lines > 50, "expected a line round the card, got {lines} px");
    // The ground runs to the frame's edges at a steep angle, and draws no line.
    assert!(lines < frame / 4, "ink went everywhere: {lines} px");
    let corner = 0;
    assert_eq!(with[corner..corner + 4], without[corner..corner + 4]);
}

#[test]
fn ink_changes_with_the_drawing_and_with_nothing_else() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench();
    let config = inked();
    let first = gpu.pixels(&mut bench, &config, drawing(1, 1.0));
    let held = gpu.pixels(&mut bench, &config, drawing(1, 1.0));
    let next = gpu.pixels(&mut bench, &config, drawing(2, 1.0));
    assert_eq!(first, held, "a held drawing must repeat byte for byte");
    assert_ne!(first, next, "a new drawing must move the line");
}

#[test]
fn with_no_amount_the_drawing_means_nothing() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench();
    {
        let config = inked();
        // A field whose jitter is 0, and a scene with no field at all.
        let a = gpu.pixels(&mut bench, &config, drawing(1, 0.0));
        let b = gpu.pixels(&mut bench, &config, drawing(2, 0.0));
        let none = gpu.pixels(&mut bench, &config, BoilFrame::default());
        assert_eq!(a, b);
        assert_eq!(a, none);
    }
    // Likewise a scene with a field that hasn't asked its pass to boil.
    {
        let config = boiling(inked(), "contour", 0.0);
        let a = gpu.pixels(&mut bench, &config, drawing(1, 1.0));
        let b = gpu.pixels(&mut bench, &config, drawing(2, 1.0));
        assert_eq!(a, b);
    }
}

#[test]
fn the_contour_survives_a_resize() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench();
    let config = inked();
    let before = gpu.pixels(&mut bench, &config, drawing(3, 1.0));
    bench.renderer.resize_postprocess(gpu.device, SIZE, SIZE);
    // Nothing calls ensure here: the resize must have made its texture again.
    let after = gpu.pixels(&mut bench, &config, drawing(3, 1.0));
    assert_eq!(before, after);
}

#[test]
fn turning_the_contour_off_goes_back_to_the_same_pixels() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench();
    let off = contour(inked(), false);
    let never_on = gpu.pixels(&mut bench, &off, drawing(4, 1.0));
    let on = gpu.pixels(&mut bench, &inked(), drawing(4, 1.0));
    let off_again = gpu.pixels(&mut bench, &off, drawing(4, 1.0));
    assert_ne!(never_on, on);
    assert_eq!(never_on, off_again);
}

/// The kernel's boil amounts find contour's `boil` as the ink once the
/// package's style is registered (ADR 0143 decision 4), and write it
/// without switching the style on: what a wooze preset's `[boil]`, the
/// living A/B and `tune_living` do.
#[test]
fn the_boils_ink_is_contours_once_it_registers() {
    let _ = registry();
    let found = flint_render::stylize::shading_boil(ShadingBoil::Ink);
    assert_eq!(found.map(|(d, p)| (d.name, p)), Some(("contour", "boil")));
    let mut config = bare();
    assert_eq!(config.boil_amounts().1, 0.0);
    config.set_boil_amounts(0.0, 1.25);
    assert_eq!(config.boil_amounts(), (0.0, 1.25));
    assert_eq!(config.styles.param("contour", "boil"), Some(1.25));
    assert!(
        !config.styles.is_enabled("contour"),
        "a boil switches nothing on"
    );
    // An amount already held writes nothing, so no table is made
    let mut untouched = bare();
    untouched.set_boil_amounts(0.0, 0.0);
    assert!(untouched.styles.get("contour").is_none());
}

/// A scene's old flat keys fold into the style's table once the package's
/// style is registered: they are its descriptor's `legacy_keys`, and the
/// package's schema declares the same eight (ADR 0143 decision 4).
#[test]
fn the_old_flat_keys_are_the_descriptors_and_the_schemas() {
    let styles = registry();
    let def: flint_scene::PostProcessDef = toml::from_str(
        "contour_enabled = true\ncontour_width = 1.5\ncontour_color = [0.1, 0.2, 0.3]\ncontour_boil = 1.0",
    )
    .unwrap();
    let config = flint_render::postprocess::post_process_config_from_def(&def, &styles);
    assert!(config.styles.is_enabled("contour"));
    assert_eq!(config.styles.param("contour", "width"), Some(1.5));
    assert_eq!(config.styles.param("contour", "boil"), Some(1.0));
    assert_eq!(config.styles.param("contour", "color_g"), Some(0.2));
    // Width alone leaves the ink off, as before the table
    let width_only: flint_scene::PostProcessDef = toml::from_str("contour_width = 2.0").unwrap();
    let config = flint_render::postprocess::post_process_config_from_def(&width_only, &styles);
    assert!(!config.styles.is_enabled("contour"));
    assert!(flint_scene::PostProcessDef::unknown_field_warnings(
        "[post_process]\ncontour_fade = 26.0\n",
        None
    )
    .is_empty());

    let schema: toml::Table =
        toml::from_str(include_str!("../../../schemas/scene/post_process.toml")).unwrap();
    let fields = schema["table"]["post_process"]["fields"]
        .as_table()
        .unwrap();
    let declared: Vec<&str> = fields.keys().map(String::as_str).collect();
    let mut keys: Vec<&str> = flint_contour::LEGACY_KEYS.iter().map(|(k, _)| *k).collect();
    keys.sort();
    assert_eq!(declared, keys, "the schema declares the descriptor's keys");
    for (old, key) in flint_contour::LEGACY_KEYS {
        let known = key == &"enabled"
            || key == &"color"
            || flint_contour::STYLE.params.iter().any(|p| p.name == *key);
        assert!(
            known,
            "{old} folds into `{key}`, which the style doesn't have"
        );
    }
}
