//! Runtime procedural meshes: create, replace and remove after init without
//! leaking GPU memory, vertex colours, and frustum culling by mesh bounds.
//! Also how an imported model's textures are sampled (the same frame rig),
//! a grass mask repainted in part after upload, and grass blades standing
//! on the blend of their ground's heights, and a mesh kept out of the
//! shadow map by `material.cast_shadows`. And meshes made ray targets,
//! met where their entities draw them (ADR 0105), and a ground fog lying
//! on its map's floors (ADR 0106).
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_import::{ImportResult, ImportedMaterial, ImportedMesh, ImportedTexture};
use flint_render::{Camera, DebugMode, GroundFog, RendererConfig, SceneRenderer, Vertex};

const SIZE: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct Gpu {
    instance: &'static wgpu::Instance,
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

/// The shared device with no other test on it: for a test that counts
/// the whole device's objects (`generate_report`).
fn gpu_alone() -> Option<Gpu> {
    shared_gpu::lease_alone().map(frame_for)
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
            instance: &shared.instance,
            device,
            queue: &shared.queue,
            _lease: lease,
        }
    }
}

macro_rules! gpu_or_skip {
    () => {
        gpu_or_skip!(gpu)
    };
    (alone) => {
        gpu_or_skip!(gpu_alone)
    };
    ($lend:ident) => {
        match $lend() {
            Some(g) => g,
            None => {
                flint_render::gpu_select::skip_without_gpu("no GPU adapter");
                return;
            }
        }
    };
}

/// A renderer's grass feature (the grass package's, #1742), which
/// [`Gpu::grass_renderer`] made it with.
trait GrassOf {
    fn grass(&mut self) -> &mut flint_grass::render::GrassFeature;
}

impl GrassOf for SceneRenderer {
    fn grass(&mut self) -> &mut flint_grass::render::GrassFeature {
        self.feature_mut::<flint_grass::render::GrassFeature>()
            .expect("a renderer made with the grass feature")
    }
}

/// The grass's tufts the frame's stats counted (#1742: its listed draw's
/// instances, where `grass_instances` was).
fn grass_instances(stats: &flint_render::RenderStats) -> u32 {
    stats
        .kinds
        .iter()
        .filter(|k| k.name == "Grass")
        .map(|k| k.instances)
        .sum()
}

impl Gpu {
    /// A renderer with the grass package's render feature, as every host
    /// makes it from the package list (#1742).
    fn grass_renderer(&self) -> SceneRenderer {
        SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig {
                features: vec![Box::new(flint_grass::render::GrassFeature::default())],
                ..Default::default()
            },
        )
    }

    fn renderer(&self) -> SceneRenderer {
        SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        )
    }

    /// A renderer that draws skinned meshes: with the rig package's render
    /// feature, as every host whose packages list the rig has (#1744).
    fn skinned_renderer(&self) -> SceneRenderer {
        SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig {
                features: vec![Box::new(flint_rig::render::RigFeature::new())],
                ..Default::default()
            },
        )
    }

    /// Extract and render one frame, then wait for the GPU.
    fn frame(&self, renderer: &mut SceneRenderer, world: &FlintWorld, camera: &Camera) {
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
            camera,
            &self.color_view,
        );
        let _ = flint_render::wait_for_gpu(&self.device);
    }

    /// Buffers the application holds, and bytes the allocator holds where
    /// the backend reports them (DX12).
    fn memory(&self) -> (usize, Option<u64>) {
        let buffers = self
            .instance
            .generate_report()
            .map(|r| r.hub_report().buffers.num_kept_from_user)
            .unwrap_or(0);
        let bytes = self
            .device
            .generate_allocator_report()
            .map(|r| r.total_allocated_bytes);
        (buffers, bytes)
    }

    /// The RGBA8 pixel at the centre of the last frame.
    fn centre_pixel(&self) -> [u8; 4] {
        self.pixel(SIZE / 2, SIZE / 2)
    }

    /// The RGBA8 pixel at (`x`, `y`) of the last frame, from the top left.
    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        self.column(x)[y as usize]
    }

    /// Column `x` of the last frame, top to bottom.
    fn column(&self, x: u32) -> Vec<[u8; 4]> {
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
        let _ = flint_render::wait_for_gpu(&self.device);
        let data = buffer
            .slice(..)
            .get_mapped_range()
            .expect("mapped buffer range");
        (0..SIZE)
            .map(|y| {
                let at = (row * y + x * 4) as usize;
                [data[at], data[at + 1], data[at + 2], data[at + 3]]
            })
            .collect()
    }
}

/// A flat, double-sided square of half-width `half` at the origin.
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

fn spawn(world: &mut FlintWorld, name: &str, mesh: &str, position: [f32; 3]) {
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
    model.insert("asset".into(), mesh.into());
    model.insert("runtime".into(), true.into());
    world.set_component(id, "model", model.into()).unwrap();
}

#[test]
fn replacing_a_mesh_1000_times_does_not_grow_gpu_memory() {
    // Alone: it counts the whole device's buffers and bytes
    let gpu = gpu_or_skip!(alone);
    let mut renderer = gpu.renderer();
    let mut world = FlintWorld::new();
    spawn(&mut world, "a", "m", [0.0; 3]);
    let camera = Camera::default();

    // Sizes cycle so the allocator can't reuse one block in place.
    let upload = |renderer: &mut SceneRenderer, i: usize| {
        let (vertices, indices) = square(1.0 + (i % 7) as f32, [0.5, 0.5, 0.5, 1.0]);
        let vertices: Vec<Vertex> = (0..1 + i % 5).flat_map(|_| vertices.clone()).collect();
        renderer.load_procedural_mesh(
            gpu.device,
            "m",
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored("m"),
        );
    };
    for i in 0..20 {
        upload(&mut renderer, i);
        gpu.frame(&mut renderer, &world, &camera);
    }
    let (buffers_before, bytes_before) = gpu.memory();

    for i in 20..1020 {
        upload(&mut renderer, i);
        gpu.frame(&mut renderer, &world, &camera);
    }
    let (buffers_after, bytes_after) = gpu.memory();
    eprintln!(
        "buffers {buffers_before} -> {buffers_after}, allocator bytes {bytes_before:?} -> {bytes_after:?}"
    );
    assert_eq!(buffers_after, buffers_before, "buffers leaked");
    if let (Some(before), Some(after)) = (bytes_before, bytes_after) {
        assert!(
            after <= before + 64 * 1024,
            "GPU memory grew from {before} to {after} bytes"
        );
    }
    assert_eq!(renderer.collect_stats().entity_draws, 1);

    // Removing frees the mesh's vertex and index buffers.
    assert!(renderer.remove_mesh("m"));
    assert!(!renderer.remove_mesh("m"));
    gpu.frame(&mut renderer, &world, &camera);
    assert!(!renderer.mesh_cache().contains("m"));
    assert_eq!(renderer.collect_stats().entity_draws, 0);
    let (buffers_removed, _) = gpu.memory();
    assert!(
        buffers_removed < buffers_after,
        "remove kept its buffers ({buffers_removed} vs {buffers_after})"
    );

    // And it can come back under the same name.
    upload(&mut renderer, 0);
    gpu.frame(&mut renderer, &world, &camera);
    assert_eq!(renderer.collect_stats().entity_draws, 1);
}

#[test]
fn hidden_entities_and_their_children_are_not_drawn() {
    // #628: `visibility { visible = false }` skips the draw outright (not
    // culled: never extracted), and a hidden parent takes its children.
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let mut world = FlintWorld::new();
    let (vertices, indices) = square(1.0, [1.0; 4]);
    renderer.load_procedural_mesh(
        gpu.device,
        "tile",
        &vertices,
        &indices,
        ImportedMaterial::vertex_colored("tile"),
    );
    spawn(&mut world, "a", "tile", [0.0; 3]);
    spawn(&mut world, "b", "tile", [0.5, 0.0, 0.0]);
    spawn(&mut world, "b_child", "tile", [0.0, 0.2, 0.0]);
    let b = world.get_id("b").unwrap();
    world
        .set_parent(world.get_id("b_child").unwrap(), b)
        .unwrap();
    let camera = Camera::default();

    gpu.frame(&mut renderer, &world, &camera);
    assert_eq!(renderer.collect_stats().entity_draws, 3);

    let hide = |world: &mut FlintWorld, visible: bool| {
        world
            .set_field(b, "visibility", "visible", toml::Value::Boolean(visible))
            .unwrap();
    };
    hide(&mut world, false);
    gpu.frame(&mut renderer, &world, &camera);
    let stats = renderer.collect_stats();
    assert_eq!(stats.entity_draws, 1, "b and its child are hidden");
    assert_eq!(stats.culled_draws, 0, "hidden is skipped, not culled");

    hide(&mut world, true);
    gpu.frame(&mut renderer, &world, &camera);
    assert_eq!(renderer.collect_stats().entity_draws, 3);
}

#[test]
fn meshes_outside_the_view_are_culled() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let mut world = FlintWorld::new();
    let (vertices, indices) = square(1.0, [1.0; 4]);
    renderer.load_procedural_mesh(
        gpu.device,
        "tile",
        &vertices,
        &indices,
        ImportedMaterial::vertex_colored("tile"),
    );
    // The default camera sits at (10, 10, 10) looking at the origin.
    spawn(&mut world, "in_view", "tile", [0.0; 3]);
    spawn(&mut world, "behind", "tile", [60.0, 0.0, 60.0]);
    spawn(&mut world, "far_left", "tile", [-200.0, 0.0, 200.0]);
    let mut camera = Camera::default();

    gpu.frame(&mut renderer, &world, &camera);
    let stats = renderer.collect_stats();
    assert_eq!(stats.entity_draws, 1, "only the tile in view draws");
    assert_eq!(stats.culled_draws, 2);
    assert_eq!(stats.triangles, 4);

    // Turn to look at the one behind: the culled lists come back each
    // render, so a second camera on the same extract sees its own set.
    camera.target = flint_core::Vec3::new(60.0, 0.0, 60.0);
    camera.position = flint_core::Vec3::new(70.0, 10.0, 70.0);
    renderer.render_to(
        gpu.device,
        gpu.queue,
        &gpu.depth_view,
        &camera,
        &gpu.color_view,
    );
    let stats = renderer.collect_stats();
    assert_eq!(stats.entity_draws, 1);
    assert_eq!(stats.culled_draws, 2);
}

#[test]
fn vertex_colours_render() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_debug_mode(DebugMode::Unlit);
    let mut world = FlintWorld::new();
    spawn(&mut world, "ground", "ground", [0.0; 3]);
    let camera = Camera::default();

    // Green vertices under a red material colour: the vertices win.
    let (vertices, indices) = square(20.0, [0.0, 1.0, 0.0, 1.0]);
    let material = ImportedMaterial {
        base_color: [1.0, 0.0, 0.0, 1.0],
        ..ImportedMaterial::vertex_colored("ground")
    };
    renderer.load_procedural_mesh(gpu.device, "ground", &vertices, &indices, material.clone());
    gpu.frame(&mut renderer, &world, &camera);
    let [r, g, b, _] = gpu.centre_pixel();
    assert!(
        g > 150 && r < 60 && b < 60,
        "expected green, got {r} {g} {b}"
    );

    // The same mesh with vertex colour off shows the material's red.
    let material = ImportedMaterial {
        use_vertex_color: false,
        ..material
    };
    renderer.load_procedural_mesh(gpu.device, "ground", &vertices, &indices, material);
    gpu.frame(&mut renderer, &world, &camera);
    let [r, g, b, _] = gpu.centre_pixel();
    assert!(r > 150 && g < 60 && b < 60, "expected red, got {r} {g} {b}");
}

/// Emission (ADR 0076) is added after lighting: a glowing face reads the
/// same whichever way it faces, whatever the ambient and however bright the
/// sun, both from the material and per vertex.
#[test]
fn emission_ignores_facing_and_light() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    let mut world = FlintWorld::new();
    spawn(&mut world, "lamp", "lamp", [0.0; 3]);
    // The test's own sun, overhead, so the default scene lights stay out.
    let sun = world.spawn("sun").unwrap();
    let camera = Camera::default();
    for (name, texel) in [
        ("lamp_green", [0, 255, 0, 255]),
        ("lamp_black", [0, 0, 0, 255]),
    ] {
        renderer
            .load_texture_rgba(gpu.device, gpu.queue, name, 1, 1, &texel, false)
            .unwrap();
    }

    let mut shoot = |vertices: &[Vertex], material: ImportedMaterial, ambient: f32, sun_on: f32| {
        let (_, indices) = square(20.0, [0.0; 4]);
        let mut light = toml::Table::new();
        light.insert("type".into(), "directional".into());
        light.insert("intensity".into(), (4.0 * sun_on as f64).into());
        light.insert(
            "direction".into(),
            toml::Value::Array(vec![0.0.into(), 1.0.into(), 0.0.into()]),
        );
        world.set_component(sun, "light", light.into()).unwrap();
        renderer.set_ambient([ambient; 3], [ambient; 3]);
        renderer.load_procedural_mesh(gpu.device, "lamp", vertices, &indices, material);
        gpu.frame(&mut renderer, &world, &camera);
        gpu.centre_pixel()
    };
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    let face_down = |mut v: Vec<Vertex>| {
        v.iter_mut().for_each(|v| v.normal = [0.0, -1.0, 0.0]);
        v
    };

    // A rough black metal reflects next to nothing (F0 = 0), so what's left
    // is the green it gives off.
    let lamp = ImportedMaterial {
        base_color: [0.0, 0.0, 0.0, 1.0],
        roughness: 1.0,
        metallic: 1.0,
        emissive: [0.0, 0.25, 0.0],
        emissive_strength: 2.0,
        ..ImportedMaterial::default()
    };
    let (up, _) = square(20.0, [1.0; 4]);
    let lit = shoot(&up, lamp.clone(), 0.0, 0.0);
    let [r, g, b, _] = lit;
    assert!(
        g > 150 && r < 30 && b < 30,
        "expected green, got {r} {g} {b}"
    );
    for (vertices, ambient, sun_on, what) in [
        (&up, 1.0, 0.0, "the ambient"),
        (&up, 0.0, 1.0, "the sun"),
        (&face_down(up.clone()), 1.0, 1.0, "facing away"),
    ] {
        let seen = shoot(vertices, lamp.clone(), ambient, sun_on);
        assert!(close(lit, seen), "{what} changed it: {lit:?} vs {seen:?}");
    }

    // An emissive map multiplies the factor: a grey factor over a green
    // texel gives off the same green, and a black texel gives off nothing.
    let painted = |map: &str| ImportedMaterial {
        emissive: [0.25; 3],
        emissive_texture: Some(map.into()),
        ..lamp.clone()
    };
    let seen = shoot(&up, painted("lamp_green"), 1.0, 1.0);
    assert!(
        close(lit, seen),
        "a green emissive map: {lit:?} vs {seen:?}"
    );
    let [r, g, b, _] = shoot(&up, painted("lamp_black"), 0.0, 0.0);
    assert!(
        r < 10 && g < 10 && b < 10,
        "a black emissive map glows: {r} {g} {b}"
    );

    // Per vertex: alpha 0 is light, alpha 1 an ordinary lit surface.
    let glowing = ImportedMaterial {
        roughness: 1.0,
        metallic: 1.0,
        vertex_emission: true,
        emissive_strength: 2.0,
        ..ImportedMaterial::vertex_colored("lamp")
    };
    let (light, _) = square(20.0, [0.0, 0.25, 0.0, 0.0]);
    for (vertices, ambient, sun_on, what) in [
        (&light, 0.0, 0.0, "per-vertex light"),
        (&light, 1.0, 1.0, "light on a per-vertex lamp"),
        (
            &face_down(light.clone()),
            1.0,
            1.0,
            "facing away from a per-vertex lamp",
        ),
    ] {
        let seen = shoot(vertices, glowing.clone(), ambient, sun_on);
        assert!(close(lit, seen), "{what}: {lit:?} vs {seen:?}");
    }
    let (surface, _) = square(20.0, [0.0, 0.25, 0.0, 1.0]);
    let dark = shoot(&surface, glowing.clone(), 0.0, 0.0);
    let bright = shoot(&surface, glowing, 1.0, 0.0);
    assert!(
        bright[1] > dark[1] + 20,
        "a surface vertex takes the ambient: {dark:?} {bright:?}"
    );
}

/// A scene's water (#2313): under its surface the sun's light is what the
/// water above left of it (red first), the caustics break a sunlit floor
/// into a net of bright lines, and a new scene's `reset_ambient` takes the
/// water away: the frame is a fresh renderer's byte for byte.
#[test]
fn scene_water_tints_the_sun_throws_caustics_and_leaves_with_the_scene() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    let mut world = FlintWorld::new();
    spawn(&mut world, "floor", "floor", [0.0; 3]);
    let sun = world.spawn("sun").unwrap();
    let mut light = toml::Table::new();
    light.insert("type".into(), "directional".into());
    light.insert("intensity".into(), 1.5.into());
    light.insert(
        "direction".into(),
        toml::Value::Array(vec![0.2.into(), 1.0.into(), 0.1.into()]),
    );
    world.set_component(sun, "light", light.into()).unwrap();
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    let (vertices, indices) = square(20.0, [1.0; 4]);
    let white = ImportedMaterial {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..ImportedMaterial::default()
    };
    renderer.load_procedural_mesh(gpu.device, "floor", &vertices, &indices, white);
    let camera = Camera::default();
    let shoot = |renderer: &mut SceneRenderer| {
        gpu.frame(renderer, &world, &camera);
        gpu.column(SIZE / 2)
    };

    let dry = shoot(&mut renderer);
    let centre = dry[SIZE as usize / 2];
    assert!(centre[0] > 60, "the floor is lit: {centre:?}");

    // Four metres under clear water: red goes first, then green
    let clear = flint_render::Water {
        absorption: [0.35, 0.06, 0.03],
        surface: Some(4.0),
        ..Default::default()
    };
    renderer.set_water(clear);
    let wet = shoot(&mut renderer)[SIZE as usize / 2];
    assert!(
        wet[0] < centre[0] / 2 && wet[2] > wet[0] && wet[1] > wet[0],
        "under water the floor goes green-blue: dry {centre:?}, wet {wet:?}"
    );

    // Caustics: the column runs bright and dark where it was even
    let spread = |column: &[[u8; 4]]| {
        let greens: Vec<u8> = column.iter().map(|p| p[1]).collect();
        greens.iter().max().unwrap() - greens.iter().min().unwrap()
    };
    let even = spread(&shoot(&mut renderer));
    renderer.set_water(flint_render::Water {
        caustics: 1.0,
        caustics_scale: 1.0,
        ..clear
    });
    let net = spread(&shoot(&mut renderer));
    assert!(
        net > even + 40,
        "the caustics make a net on the floor: spread {even} without, {net} with"
    );

    // A new scene that sets no lever: a fresh renderer's frame, byte for
    // byte
    renderer.reset_ambient();
    assert_eq!(renderer.water(), flint_render::Water::default());
    let mut fresh = gpu.renderer();
    fresh.set_tonemapping(false);
    fresh.load_procedural_mesh(
        gpu.device,
        "floor",
        &vertices,
        &indices,
        ImportedMaterial {
            base_color: [0.8, 0.8, 0.8, 1.0],
            roughness: 1.0,
            metallic: 0.0,
            ..ImportedMaterial::default()
        },
    );
    assert_eq!(
        shoot(&mut renderer),
        shoot(&mut fresh),
        "the water outlived its scene"
    );
}

/// `material.emissive_scale` (ADR 0090) changes a mesh's glow every frame
/// with no re-upload: it multiplies the material's own emission and the
/// per-vertex kind, a parent's scale reaches its children, and at 0 a
/// pure-light vertex goes dark instead of turning back into lit surface.
#[test]
fn emissive_scale_changes_glow_after_upload() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    let set_scale = |world: &mut FlintWorld, name: &str, scale: Option<f64>| {
        let id = world.get_id(name).unwrap();
        let mut material = toml::Table::new();
        if let Some(s) = scale {
            material.insert("emissive_scale".into(), s.into());
        }
        world
            .set_component(id, "material", material.into())
            .unwrap();
    };

    // Per vertex, uploaded once: green light at radiance 0.25.
    let (light, indices) = square(20.0, [0.0, 0.25, 0.0, 0.0]);
    let glowing = ImportedMaterial {
        roughness: 1.0,
        metallic: 1.0,
        vertex_emission: true,
        ..ImportedMaterial::vertex_colored("windows")
    };
    renderer.load_procedural_mesh(gpu.device, "windows", &light, &indices, glowing);
    spawn(&mut world, "windows", "windows", [0.0; 3]);
    gpu.frame(&mut renderer, &world, &camera);
    let one = gpu.centre_pixel();
    assert!(one[1] > 100 && one[0] < 30, "unscaled light: {one:?}");

    set_scale(&mut world, "windows", Some(1.0));
    gpu.frame(&mut renderer, &world, &camera);
    assert!(close(one, gpu.centre_pixel()), "a scale of 1 is the upload");

    set_scale(&mut world, "windows", Some(2.0));
    gpu.frame(&mut renderer, &world, &camera);
    let two = gpu.centre_pixel();
    assert!(
        two[1] > one[1] + 30,
        "a scale of 2 is brighter: {one:?} vs {two:?}"
    );

    set_scale(&mut world, "windows", Some(0.0));
    gpu.frame(&mut renderer, &world, &camera);
    let [r, g, b, _] = gpu.centre_pixel();
    assert!(
        r < 10 && g < 10 && b < 10,
        "a scale of 0 is dark glass: {r} {g} {b}"
    );

    set_scale(&mut world, "windows", None);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(one, gpu.centre_pixel()),
        "no scale is the upload again"
    );

    // A lit surface vertex keeps its light at a scale of 0.
    renderer.set_ambient([1.0; 3], [1.0; 3]);
    let (surface, _) = square(20.0, [0.0, 0.25, 0.0, 1.0]);
    let surface_mat = ImportedMaterial {
        roughness: 1.0,
        metallic: 0.0,
        vertex_emission: true,
        ..ImportedMaterial::vertex_colored("windows")
    };
    renderer.load_procedural_mesh(gpu.device, "windows", &surface, &indices, surface_mat);
    gpu.frame(&mut renderer, &world, &camera);
    let lit = gpu.centre_pixel();
    set_scale(&mut world, "windows", Some(0.0));
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(lit, gpu.centre_pixel()),
        "surface at scale 0: {lit:?}"
    );
    assert!(lit[1] > 20, "the surface vertex takes the ambient: {lit:?}");
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    world.despawn(world.get_id("windows").unwrap()).unwrap();

    // The material's own emission, scaled from the parent.
    let lamp = ImportedMaterial {
        base_color: [0.0, 0.0, 0.0, 1.0],
        roughness: 1.0,
        metallic: 1.0,
        emissive: [0.0, 0.25, 0.0],
        ..ImportedMaterial::default()
    };
    renderer.load_procedural_mesh(gpu.device, "lamp", &light, &indices, lamp);
    let parent = world.spawn("lamp_post").unwrap();
    spawn(&mut world, "lamp", "lamp", [0.0; 3]);
    let child = world.get_id("lamp").unwrap();
    world.set_parent(child, parent).unwrap();
    gpu.frame(&mut renderer, &world, &camera);
    let own = gpu.centre_pixel();
    assert!(
        close(one, own),
        "material emission matches per vertex: {own:?}"
    );
    set_scale(&mut world, "lamp_post", Some(2.0));
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(two, gpu.centre_pixel()),
        "the parent's scale reaches the child"
    );
    set_scale(&mut world, "lamp", Some(0.0));
    gpu.frame(&mut renderer, &world, &camera);
    let [r, g, b, _] = gpu.centre_pixel();
    assert!(
        r < 10 && g < 10 && b < 10,
        "the child's own scale wins: {r} {g} {b}"
    );
}

/// `material.glow_surface` (ADR 0096) lights a per-vertex light part as
/// surface too, every frame, without taking any of its light: with
/// `emissive_scale` it slides a face uploaded once as light from lit paint
/// (1, 0) to light only (0, 1), and the parent's value reaches a child.
#[test]
fn glow_surface_slides_light_to_surface_after_upload() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    let set = |world: &mut FlintWorld, name: &str, fields: &[(&str, f64)]| {
        let id = world.get_id(name).unwrap();
        let mut material = toml::Table::new();
        for (k, v) in fields {
            material.insert((*k).into(), (*v).into());
        }
        world
            .set_component(id, "material", material.into())
            .unwrap();
    };
    let material = |name: &str| ImportedMaterial {
        roughness: 1.0,
        metallic: 0.0,
        vertex_emission: true,
        ..ImportedMaterial::vertex_colored(name)
    };

    // The same colour twice: once as lit surface, once as light.
    let (paint, indices) = square(20.0, [0.0, 0.25, 0.0, 1.0]);
    let (light, _) = square(20.0, [0.0, 0.25, 0.0, 0.0]);
    renderer.load_procedural_mesh(gpu.device, "paint", &paint, &indices, material("paint"));
    renderer.load_procedural_mesh(gpu.device, "gold", &light, &indices, material("gold"));
    // A sun that's off, so the default scene lights stay out: the only
    // light is the ambient each step sets.
    let sun = world.spawn("sun").unwrap();
    let mut off = toml::Table::new();
    off.insert("type".into(), "directional".into());
    off.insert("intensity".into(), 0.0.into());
    world.set_component(sun, "light", off.into()).unwrap();
    let parent = world.spawn("plot").unwrap();
    spawn(&mut world, "gold", "gold", [0.0; 3]);
    world
        .set_parent(world.get_id("gold").unwrap(), parent)
        .unwrap();

    // In the dark it's its light, whatever its surface share.
    gpu.frame(&mut renderer, &world, &camera);
    let glow = gpu.centre_pixel();
    assert!(glow[1] > 100 && glow[0] < 30, "light: {glow:?}");
    set(&mut world, "gold", &[("glow_surface", 1.0)]);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(glow, gpu.centre_pixel()),
        "glow_surface takes no light away"
    );

    // Under the sky: none of it is paint at 0, all of it at 1.
    renderer.set_ambient([1.0; 3], [1.0; 3]);
    set(&mut world, "gold", &[("emissive_scale", 0.0)]);
    gpu.frame(&mut renderer, &world, &camera);
    let [r, g, b, _] = gpu.centre_pixel();
    assert!(
        r < 10 && g < 10 && b < 10,
        "light at scale 0 is dark: {r} {g} {b}"
    );
    set(
        &mut world,
        "gold",
        &[("emissive_scale", 0.0), ("glow_surface", 1.0)],
    );
    gpu.frame(&mut renderer, &world, &camera);
    let lit = gpu.centre_pixel();
    set(
        &mut world,
        "gold",
        &[("emissive_scale", 0.0), ("glow_surface", 0.5)],
    );
    gpu.frame(&mut renderer, &world, &camera);
    let half = gpu.centre_pixel();
    set(&mut world, "gold", &[("glow_surface", 1.0)]);
    gpu.frame(&mut renderer, &world, &camera);
    let both = gpu.centre_pixel();
    assert!(
        both[1] > lit[1] + 5 && both[1] > glow[1] + 5,
        "paint and light together: {both:?}, paint {lit:?}, light {glow:?}"
    );

    // From the parent, as from the entity itself.
    set(&mut world, "gold", &[]);
    set(&mut world, "plot", &[("glow_surface", 1.0)]);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(both, gpu.centre_pixel()),
        "the parent's glow_surface reaches the child"
    );

    // Paint at 1 is exactly a surface vertex of the same colour.
    world.despawn(world.get_id("gold").unwrap()).unwrap();
    spawn(&mut world, "paint", "paint", [0.0; 3]);
    gpu.frame(&mut renderer, &world, &camera);
    let painted = gpu.centre_pixel();
    assert!(painted[1] > 20, "the paint takes the ambient: {painted:?}");
    assert!(
        close(lit, painted),
        "glow_surface 1 is paint: {lit:?} vs {painted:?}"
    );
    assert!(
        half[1] > 5 && half[1] + 5 < painted[1],
        "0.5 is between: {half:?} vs {painted:?}"
    );
    // A surface vertex is surface already: glow_surface leaves it alone.
    set(&mut world, "paint", &[("glow_surface", 1.0)]);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(painted, gpu.centre_pixel()),
        "surface vertices don't change"
    );
}

/// `material.vertex_tint_*` (ADR 0102) multiplies a mesh's vertex colours
/// every frame, its per-vertex light and its lit surface alike: white
/// light uploaded once and tinted green draws as green light uploaded, and
/// as green paint under `glow_surface`. The parent's tint reaches a child,
/// the child's own wins, and a tint missing a channel is no tint.
#[test]
fn vertex_tint_colours_light_and_surface_after_upload() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    let set = |world: &mut FlintWorld, name: &str, fields: &[(&str, f64)]| {
        let id = world.get_id(name).unwrap();
        let mut material = toml::Table::new();
        for (k, v) in fields {
            material.insert((*k).into(), (*v).into());
        }
        world
            .set_component(id, "material", material.into())
            .unwrap();
    };
    let green = [
        ("vertex_tint_r", 0.0),
        ("vertex_tint_g", 1.0),
        ("vertex_tint_b", 0.0),
    ];
    let material = |name: &str| ImportedMaterial {
        roughness: 1.0,
        metallic: 0.0,
        vertex_emission: true,
        ..ImportedMaterial::vertex_colored(name)
    };
    let (white, indices) = square(20.0, [0.25, 0.25, 0.25, 0.0]);
    let (light, _) = square(20.0, [0.0, 0.25, 0.0, 0.0]);
    let (paint, _) = square(20.0, [0.0, 0.25, 0.0, 1.0]);
    renderer.load_procedural_mesh(gpu.device, "lamp", &white, &indices, material("lamp"));
    renderer.load_procedural_mesh(gpu.device, "light", &light, &indices, material("light"));
    renderer.load_procedural_mesh(gpu.device, "paint", &paint, &indices, material("paint"));
    // The sun off, as in the test above: the ambient is the only light.
    let sun = world.spawn("sun").unwrap();
    let mut off = toml::Table::new();
    off.insert("type".into(), "directional".into());
    off.insert("intensity".into(), 0.0.into());
    world.set_component(sun, "light", off.into()).unwrap();
    let shoot = |renderer: &mut SceneRenderer, world: &mut FlintWorld, mesh: &str| {
        spawn(world, "shot", mesh, [0.0; 3]);
        gpu.frame(renderer, world, &camera);
        world.despawn(world.get_id("shot").unwrap()).unwrap();
        gpu.centre_pixel()
    };

    // The references: green light, and green paint under the sky.
    let green_light = shoot(&mut renderer, &mut world, "light");
    assert!(
        green_light[1] > 100 && green_light[0] < 30,
        "light: {green_light:?}"
    );
    renderer.set_ambient([1.0; 3], [1.0; 3]);
    let green_paint = shoot(&mut renderer, &mut world, "paint");
    assert!(
        green_paint[1] > 20 && green_paint[0] < 10,
        "paint: {green_paint:?}"
    );
    renderer.set_ambient([0.0; 3], [0.0; 3]);

    let parent = world.spawn("window").unwrap();
    spawn(&mut world, "lamp", "lamp", [0.0; 3]);
    world
        .set_parent(world.get_id("lamp").unwrap(), parent)
        .unwrap();
    gpu.frame(&mut renderer, &world, &camera);
    let grey = gpu.centre_pixel();
    assert!(
        grey[0] > 100 && grey[1] > 100,
        "untinted, it's white light: {grey:?}"
    );

    // Tinted, the white light is the green light.
    set(&mut world, "lamp", &green);
    gpu.frame(&mut renderer, &world, &camera);
    let tinted = gpu.centre_pixel();
    assert!(
        close(green_light, tinted),
        "tinted light: {tinted:?} vs {green_light:?}"
    );

    // And as paint, the green paint.
    renderer.set_ambient([1.0; 3], [1.0; 3]);
    let painted = [
        green.as_slice(),
        &[("glow_surface", 1.0), ("emissive_scale", 0.0)],
    ]
    .concat();
    set(&mut world, "lamp", &painted);
    gpu.frame(&mut renderer, &world, &camera);
    let seen = gpu.centre_pixel();
    assert!(
        close(green_paint, seen),
        "tinted paint: {seen:?} vs {green_paint:?}"
    );
    renderer.set_ambient([0.0; 3], [0.0; 3]);

    // From the parent; the child's own tint wins.
    set(&mut world, "lamp", &[]);
    set(&mut world, "window", &green);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(green_light, gpu.centre_pixel()),
        "the parent's tint reaches the child"
    );
    set(
        &mut world,
        "lamp",
        &[
            ("vertex_tint_r", 1.0),
            ("vertex_tint_g", 1.0),
            ("vertex_tint_b", 1.0),
        ],
    );
    gpu.frame(&mut renderer, &world, &camera);
    assert!(close(grey, gpu.centre_pixel()), "the child's own tint wins");

    // A tint missing a channel is none: the parent's, then white.
    set(&mut world, "lamp", &[("vertex_tint_r", 0.0)]);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(green_light, gpu.centre_pixel()),
        "half a tint falls to the parent's"
    );
    set(&mut world, "window", &[]);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(close(grey, gpu.centre_pixel()), "and with none, white");
}

/// An imported model's data maps are sampled as stored, whatever they're
/// called (a glTF texture is often just `texture_<i>`): a metallic-roughness
/// texel of 0.5 shades like factors of 0.5, not the 0.21 an sRGB decode
/// makes of it. Colour maps stay sRGB, and a texture used both ways gets a
/// copy of each.
#[test]
fn model_data_maps_are_linear() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    let mut world = FlintWorld::new();
    spawn(&mut world, "plate", "plate", [0.0; 3]);
    let sun = world.spawn("sun").unwrap();
    let mut light = toml::Table::new();
    light.insert("type".into(), "directional".into());
    light.insert("intensity".into(), 3.0.into());
    light.insert(
        "direction".into(),
        toml::Value::Array(vec![0.3.into(), 1.0.into(), 0.2.into()]),
    );
    world.set_component(sun, "light", light.into()).unwrap();
    renderer.set_ambient([0.3; 3], [0.3; 3]);
    let camera = Camera::default();

    let (vertices, indices) = square(20.0, [1.0; 4]);
    let mesh = ImportedMesh {
        name: "plate".into(),
        positions: vertices.iter().map(|v| v.position).collect(),
        normals: vertices.iter().map(|v| v.normal).collect(),
        uvs: vertices.iter().map(|v| v.uv).collect(),
        indices: indices.clone(),
        material_index: Some(0),
        joint_indices: None,
        joint_weights: None,
        skin_index: None,
        lod: None,
    };
    let texel = |name: &str, rgba: [u8; 4]| ImportedTexture {
        name: name.into(),
        width: 1,
        height: 1,
        format: "rgba8".into(),
        data: rgba.to_vec(),
    };
    let surface = ImportedMaterial {
        base_color: [0.8, 0.3, 0.2, 1.0],
        ..ImportedMaterial::default()
    };
    // glTF packs roughness in green and metallic in blue; the factors scale them.
    let mapped = ImportedMaterial {
        metallic: 1.0,
        roughness: 1.0,
        metallic_roughness_texture: Some("texture_2".into()),
        normal_texture: Some("texture_1".into()),
        base_color_texture: Some("texture_0".into()),
        ..surface.clone()
    };
    // A second material reads the colour map as its metallic-roughness map.
    let odd = ImportedMaterial {
        metallic_roughness_texture: Some("texture_0".into()),
        base_color_texture: None,
        normal_texture: None,
        ..mapped.clone()
    };
    let model = ImportResult {
        asset_meta: flint_asset::AssetMeta {
            name: "plate".into(),
            asset_type: flint_asset::AssetType::Mesh,
            hash: String::new(),
            source_path: None,
            format: None,
            properties: Default::default(),
            tags: Vec::new(),
        },
        meshes: vec![mesh],
        textures: vec![
            texel("texture_0", [255; 4]),
            texel("texture_1", [128, 128, 255, 255]),
            texel("texture_2", [0, 128, 128, 255]),
        ],
        materials: vec![mapped, odd],
        skeletons: Vec::new(),
        skeletal_clips: Vec::new(),
        node_clips: Vec::new(),
        nodes: Vec::new(),
        root_nodes: Vec::new(),
    };
    renderer.load_model(gpu.device, gpu.queue, "plate", &model);

    let format = |name: &str| {
        let cache = renderer.texture_cache().unwrap();
        cache.get(name).map(|t| t.texture.format())
    };
    let (srgb, linear) = (
        Some(wgpu::TextureFormat::Rgba8UnormSrgb),
        Some(wgpu::TextureFormat::Rgba8Unorm),
    );
    assert_eq!(format("plate::texture_0"), srgb, "the base-colour map");
    assert_eq!(format("plate::texture_1"), linear, "the normal map");
    assert_eq!(
        format("plate::texture_2"),
        linear,
        "the metallic-roughness map"
    );
    assert_eq!(
        format("plate::texture_0#linear"),
        linear,
        "a colour map read as data"
    );

    gpu.frame(&mut renderer, &world, &camera);
    let seen = gpu.centre_pixel();
    let mut shoot = |metallic: f32, roughness: f32| {
        let material = ImportedMaterial {
            metallic,
            roughness,
            ..surface.clone()
        };
        renderer.load_procedural_mesh(gpu.device, "plate", &vertices, &indices, material);
        gpu.frame(&mut renderer, &world, &camera);
        gpu.centre_pixel()
    };
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    let want = shoot(0.5, 0.5);
    assert!(
        close(seen, want),
        "the map shades unlike factors of 0.5: {seen:?} vs {want:?}"
    );
    // And the test can tell: an sRGB decode would shade like 0.21.
    let srgb_read = shoot(0.216, 0.216);
    assert!(
        !close(want, srgb_read),
        "0.5 and 0.21 look alike: {want:?} vs {srgb_read:?}"
    );
}

#[test]
fn part_of_a_grass_mask_repaints_in_place() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.grass_renderer();
    let world = FlintWorld::new();
    let camera = Camera::default();
    if !renderer.grass().has_grass_pipeline() {
        eprintln!("no compute grass on this adapter; skipping");
        return;
    }
    // Nothing to repaint before a ground is set.
    assert!(renderer
        .grass()
        .update_grass_mask(gpu.queue, 0, 0, 1, 1, &[255])
        .is_err());

    // A bare 20 m square round the origin, which the default camera
    // (at (10, 10, 10)) looks down on.
    const N: u32 = 64;
    let bare = vec![0u8; (N * N) as usize];
    let config = flint_grass::GrassConfig {
        enabled: true,
        density: 20.0,
        max_distance: 60.0,
        ..flint_grass::GrassConfig::default()
    };
    let ground = flint_grass::render::GrassGround {
        origin: [-10.0, -10.0],
        size: [20.0, 20.0],
        mask: &bare,
        mask_width: N,
        mask_height: N,
        scale_by_mask: false,
        height: flint_grass::render::GrassHeight::Flat(0.0),
    };
    renderer
        .grass()
        .set_grass_ground(gpu.device, gpu.queue, &config, &ground)
        .unwrap();
    // The blade count is read back a frame or two late.
    let blades = |renderer: &mut SceneRenderer| {
        for _ in 0..4 {
            gpu.frame(renderer, &world, &camera);
        }
        grass_instances(&renderer.collect_stats())
    };
    assert_eq!(blades(&mut renderer), 0, "a bare mask grows nothing");

    // Fill the middle quarter: grass grows there, with the same buffers.
    let full = vec![255u8; (N / 2 * N / 2) as usize];
    renderer
        .grass()
        .update_grass_mask(gpu.queue, N / 4, N / 4, N / 2, N / 2, &full)
        .unwrap();
    let grown = blades(&mut renderer);
    assert!(grown > 0, "the repainted patch grows grass");

    // Clear a corner of it again: fewer blades, but some.
    let clear = vec![0u8; (N / 4 * N / 4) as usize];
    renderer
        .grass()
        .update_grass_mask(gpu.queue, N / 4, N / 4, N / 4, N / 4, &clear)
        .unwrap();
    let fewer = blades(&mut renderer);
    assert!(fewer > 0 && fewer < grown, "{fewer} of {grown} blades left");

    // A patch off the mask's edge, or of the wrong length, is refused.
    assert!(renderer
        .grass()
        .update_grass_mask(gpu.queue, N - 1, 0, 2, 1, &[0, 0])
        .is_err());
    assert!(renderer
        .grass()
        .update_grass_mask(gpu.queue, 0, 0, 2, 2, &[0; 3])
        .is_err());

    // Once the grass is gone, so is the mask.
    renderer.grass().unload_grass();
    assert!(renderer
        .grass()
        .update_grass_mask(gpu.queue, 0, 0, 1, 1, &[255])
        .is_err());
}

/// A tilted plane, world `y` at (`x`, `z`): a blend of four heights on it
/// lies on it, while the nearest one misses by up to half a texel's rise.
fn slope(x: f32, z: f32) -> f32 {
    0.3 * x + 0.2 * z
}

/// One frame of grass over the 20 m square round the origin, which the
/// default camera looks down on, and the blades it grew.
fn grown_blades(
    gpu: &Gpu,
    renderer: &mut SceneRenderer,
) -> Vec<flint_grass::render::GrassInstanceGpu> {
    gpu.frame(renderer, &FlintWorld::new(), &Camera::default());
    let blades = renderer.grass().read_grass_blades(gpu.device, gpu.queue);
    assert!(blades.len() > 500, "only {} blades grew", blades.len());
    blades
}

fn grass_config() -> flint_grass::GrassConfig {
    flint_grass::GrassConfig {
        enabled: true,
        density: 20.0,
        max_distance: 60.0,
        ..flint_grass::GrassConfig::default()
    }
}

/// The blades come out in grid order, the same every frame and every run
/// (#341). An atomic append ordered them by which GPU thread got there
/// first; where two blades meet at one depth the one drawn first wins, so
/// `--frame-step` captures moved by a level in a few pixels.
#[test]
fn grass_blades_come_out_in_grid_order_every_run() {
    let gpu = gpu_or_skip!();
    let config = grass_config();
    let ground = flint_grass::render::GrassGround {
        origin: [-10.0, -10.0],
        size: [20.0, 20.0],
        mask: &[255],
        mask_width: 1,
        mask_height: 1,
        scale_by_mask: false,
        height: flint_grass::render::GrassHeight::Flat(0.0),
    };
    let grow = || {
        let mut renderer = gpu.grass_renderer();
        if !renderer.grass().has_grass_pipeline() {
            return None;
        }
        renderer
            .grass()
            .set_grass_ground(gpu.device, gpu.queue, &config, &ground)
            .unwrap();
        let first = grown_blades(&gpu, &mut renderer);
        let again = grown_blades(&gpu, &mut renderer);
        Some((first, again))
    };
    let Some((first, again)) = grow() else {
        eprintln!("no compute grass on this adapter; skipping");
        return;
    };
    let bytes = |blades: &[flint_grass::render::GrassInstanceGpu]| -> Vec<u8> {
        bytemuck::cast_slice(blades).to_vec()
    };
    assert_eq!(
        bytes(&first),
        bytes(&again),
        "the next frame reorders the blades"
    );
    let (other, _) = grow().unwrap();
    assert_eq!(
        bytes(&first),
        bytes(&other),
        "another renderer orders them differently"
    );

    // In grid order: workgroup by workgroup (8x8 cells, x first), then cell
    // by cell inside it. The whole square is in the camera's window, so the
    // window starts at cell 0. A blade is jittered up to half a cell from
    // its cell's corner; one too near the half-way mark to tell is skipped.
    let spacing = 1.0 / config.density.sqrt();
    let cell = |at: f32| {
        let t = (at + 10.0) / spacing + 0.5;
        (t - t.round()).abs().gt(&1e-3).then_some(t.floor() as u32)
    };
    let mut last = None;
    for blade in &first {
        let [x, _, z] = blade.position;
        let (Some(cx), Some(cz)) = (cell(x), cell(z)) else {
            continue;
        };
        let key = (cz / 8, cx / 8, cz % 8, cx % 8);
        if let Some(last) = last {
            assert!(
                key > last,
                "a blade in cell ({cx}, {cz}) comes after {last:?}"
            );
        }
        last = Some(key);
    }
}

#[test]
fn grass_stands_on_the_blend_of_a_ground_maps_heights() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.grass_renderer();
    if !renderer.grass().has_grass_pipeline() {
        eprintln!("no compute grass on this adapter; skipping");
        return;
    }
    // Eight texels a side, 2.5 m each, every height taken at the middle of
    // its cell, as `GrassHeight::Map` says.
    const N: u32 = 8;
    const CELL: f32 = 20.0 / N as f32;
    let centre = |i: u32| -10.0 + (i as f32 + 0.5) * CELL;
    let heights: Vec<f32> = (0..N)
        .flat_map(|j| (0..N).map(move |i| slope(centre(i), centre(j))))
        .collect();
    let ground = flint_grass::render::GrassGround {
        origin: [-10.0, -10.0],
        size: [20.0, 20.0],
        mask: &[255],
        mask_width: 1,
        mask_height: 1,
        scale_by_mask: false,
        height: flint_grass::render::GrassHeight::Map {
            heights: &heights,
            width: N,
            depth: N,
        },
    };
    renderer
        .grass()
        .set_grass_ground(gpu.device, gpu.queue, &grass_config(), &ground)
        .unwrap();

    // On the plane between the outermost cells' middles, and level past them.
    let inner = 10.0 - CELL / 2.0;
    for blade in grown_blades(&gpu, &mut renderer) {
        let [x, y, z] = blade.position;
        let want = slope(x.clamp(-inner, inner), z.clamp(-inner, inner));
        assert!(
            (y - want).abs() < 1e-3,
            "a blade at ({x}, {z}) stands at {y}, the ground is at {want}"
        );
        // ...and holds the ground's slope there (#1788), which its blades
        // stand on and the field is lit by: the plane's, a texel in from
        // where the heights hold level
        if x.abs() < inner - CELL && z.abs() < inner - CELL {
            let [rise_x, rise_z] = blade.slope();
            assert!(
                (rise_x - 0.3).abs() < 0.02 && (rise_z - 0.2).abs() < 0.02,
                "a blade at ({x}, {z}) holds the slope ({rise_x}, {rise_z})"
            );
        }
    }
}

/// A level 120 m square of full grass round the origin.
fn wide_meadow() -> flint_grass::render::GrassGround<'static> {
    flint_grass::render::GrassGround {
        origin: [-60.0, -60.0],
        size: [120.0, 120.0],
        mask: &[255],
        mask_width: 1,
        mask_height: 1,
        scale_by_mask: false,
        height: flint_grass::render::GrassHeight::Flat(0.0),
    }
}

fn distance_from(camera: &Camera, at: [f32; 3]) -> f32 {
    let d = [
        at[0] - camera.position.x,
        at[1] - camera.position.y,
        at[2] - camera.position.z,
    ];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Past `lod_distance` the tufts thin out as `GrassConfig::lod_keep` says,
/// evenly, and each one left is drawn wider by one over the share kept, so
/// the field's cover holds while its triangles fall (#1788). Before it
/// every tuft is there at its own width.
#[test]
fn tufts_thin_with_distance_and_the_ones_left_widen() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.grass_renderer();
    if !renderer.grass().has_grass_pipeline() {
        eprintln!("no compute grass on this adapter; skipping");
        return;
    }
    // Straight down from 30 m: the ground under the camera is 30 m away,
    // and 25 m out it is 39 m away
    let camera = Camera {
        position: flint_core::Vec3::new(0.0, 30.0, 0.0),
        target: flint_core::Vec3::new(0.0, 0.0, 0.0),
        up: flint_core::Vec3::new(0.0, 0.0, -1.0),
        fov: 90.0,
        ..Camera::default()
    };
    const DENSITY: f32 = 16.0;
    const REACH: f32 = 25.0;
    let thinning = flint_grass::GrassConfig {
        enabled: true,
        density: DENSITY,
        lod_distance: 15.0,
        max_distance: 80.0,
        fade_start: 70.0,
        ..flint_grass::GrassConfig::default()
    };
    let in_reach = |blade: &flint_grass::render::GrassInstanceGpu| {
        let [x, _, z] = blade.position;
        (x * x + z * z).sqrt() < REACH
    };
    let mut grow = |config: &flint_grass::GrassConfig| {
        renderer
            .grass()
            .set_grass_ground(gpu.device, gpu.queue, config, &wide_meadow())
            .unwrap();
        gpu.frame(&mut renderer, &FlintWorld::new(), &camera);
        let blades = renderer.grass().read_grass_blades(gpu.device, gpu.queue);
        assert!(
            blades.len() as u32 <= config.instance_capacity(120.0, 120.0),
            "{} tufts outran the buffer's {}",
            blades.len(),
            config.instance_capacity(120.0, 120.0)
        );
        blades
    };

    // Never thinned: every cell's tuft, each at its own width
    let never = flint_grass::GrassConfig {
        lod_distance: 0.0,
        ..thinning.clone()
    };
    let all = grow(&never);
    let whole = all.iter().filter(|b| in_reach(b)).count() as f32;
    let disc = std::f32::consts::PI * REACH * REACH;
    assert!(
        (whole - DENSITY * disc).abs() < DENSITY * disc * 0.03,
        "{whole} tufts in the disc, {} cells",
        DENSITY * disc
    );
    for blade in &all {
        assert!((blade.width - 1.0).abs() < 1e-4, "{} wide", blade.width);
        assert_eq!(blade.far(), 0.0);
    }

    // Thinned: each tuft says how far gone it is and is as much wider
    let thinned = grow(&thinning);
    let mut widest = 0.0f32;
    for blade in &thinned {
        let keep = thinning.lod_keep(distance_from(&camera, blade.position));
        assert!(keep < 1.0, "nothing here is nearer than the LOD distance");
        assert!(
            (blade.far() - (1.0 - keep)).abs() < 0.01,
            "a tuft kept at {keep} says it is {} gone",
            blade.far()
        );
        // Whole, it is 1 / keep wide; still growing in, no less than 0.6 of that
        let full = 1.0 / keep;
        assert!(
            blade.width <= full + 1e-3 && blade.width >= full * 0.6 - 1e-3,
            "a tuft kept at {keep} is {} wide",
            blade.width
        );
        assert!(blade.height > 0.0);
        widest = widest.max(blade.width);
    }
    assert!(widest > 2.0, "the far tufts are no wider ({widest})");

    // ...and as many are left as the rule keeps: the share at each cell's
    // distance, summed over the disc
    let step = 0.25f32;
    let mut expected = 0.0f32;
    let mut x = -REACH;
    while x < REACH {
        let mut z = -REACH;
        while z < REACH {
            let (cx, cz) = (x + step * 0.5, z + step * 0.5);
            if (cx * cx + cz * cz).sqrt() < REACH {
                expected += DENSITY
                    * step
                    * step
                    * thinning.lod_keep(distance_from(&camera, [cx, 0.0, cz]));
            }
            z += step;
        }
        x += step;
    }
    let left = thinned.iter().filter(|b| in_reach(b)).count() as f32;
    assert!(
        (left - expected).abs() < expected * 0.05,
        "{left} tufts left in the disc, the rule keeps {expected}"
    );
    assert!(left < whole * 0.5, "{left} of {whole}: barely thinned");

    // Evenly: each quarter of the disc has its quarter of them
    for (sx, sz) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        let quarter = thinned
            .iter()
            .filter(|b| in_reach(b) && b.position[0] * sx > 0.0 && b.position[2] * sz > 0.0)
            .count() as f32;
        assert!(
            (quarter - left / 4.0).abs() < left / 4.0 * 0.06,
            "{quarter} of {left} tufts in one quarter"
        );
    }
}

/// From `fade_start` to `max_distance` a tuft sinks into the ground, so the
/// field ends without a line or a pop (#1788): its height follows the
/// distance, and there is none at all past the end.
#[test]
fn tufts_sink_into_the_ground_over_the_fade() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.grass_renderer();
    if !renderer.grass().has_grass_pipeline() {
        eprintln!("no compute grass on this adapter; skipping");
        return;
    }
    // Standing in the field, looking along it
    let camera = Camera {
        position: flint_core::Vec3::new(0.0, 2.0, 0.0),
        target: flint_core::Vec3::new(0.0, 1.0, 40.0),
        ..Camera::default()
    };
    let config = flint_grass::GrassConfig {
        enabled: true,
        density: 8.0,
        // Neither thinned nor varied: the fade is all that sizes a tuft
        lod_distance: 0.0,
        height_variation: 0.0,
        fade_start: 20.0,
        max_distance: 40.0,
        ..flint_grass::GrassConfig::default()
    };
    renderer
        .grass()
        .set_grass_ground(gpu.device, gpu.queue, &config, &wide_meadow())
        .unwrap();
    gpu.frame(&mut renderer, &FlintWorld::new(), &camera);
    let blades = renderer.grass().read_grass_blades(gpu.device, gpu.queue);
    assert!(blades.len() > 500, "only {} tufts grew", blades.len());

    let (mut near, mut sinking, mut nearly_gone) = (0, 0, 0);
    for blade in &blades {
        let away = distance_from(&camera, blade.position);
        assert!(away < 40.0, "a tuft {away} m away, past the grass's end");
        let t = ((away - 20.0) / 20.0).clamp(0.0, 1.0);
        let standing = 1.0 - t * t * (3.0 - 2.0 * t);
        assert!(
            (blade.height - config.blade_height * standing).abs() < 2e-3,
            "a tuft {away} m away is {} tall, the fade says {}",
            blade.height,
            config.blade_height * standing
        );
        match away {
            a if a <= 20.0 => near += 1,
            a if a > 36.0 => nearly_gone += 1,
            _ => sinking += 1,
        }
    }
    assert!(
        near > 100 && sinking > 100 && nearly_gone > 20,
        "{near} near, {sinking} sinking, {nearly_gone} nearly gone"
    );
}

#[test]
fn terrain_grass_stands_where_the_terrain_mesh_does() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.grass_renderer();
    if !renderer.grass().has_grass_pipeline() {
        eprintln!("no compute grass on this adapter; skipping");
        return;
    }
    // A terrain's samples sit on its corners: nine a side over 20 m, the
    // first on the near edge and the last on the far one, as
    // `Heightmap::sample` reads them. They're scaled by `height_scale` and
    // raised by the offset's `y`.
    const N: u32 = 9;
    const SCALE: f32 = 4.0;
    const RAISE: f32 = 1.5;
    let corner = |i: u32| -10.0 + i as f32 * 20.0 / (N - 1) as f32;
    let heights: Vec<f32> = (0..N)
        .flat_map(|j| (0..N).map(move |i| slope(corner(i), corner(j)) / SCALE))
        .collect();
    renderer.grass().load_grass(
        gpu.device,
        gpu.queue,
        &grass_config(),
        &heights,
        N,
        N,
        &[255, 0, 0, 0],
        1,
        1,
        [-10.0, RAISE, -10.0],
        20.0,
        20.0,
        SCALE,
    );

    for blade in grown_blades(&gpu, &mut renderer) {
        let [x, y, z] = blade.position;
        let want = RAISE + slope(x, z);
        assert!(
            (y - want).abs() < 1e-3,
            "a blade at ({x}, {z}) stands at {y}, the terrain is at {want}"
        );
    }
}

/// `material.cast_shadows = false` (ADR 0100) keeps a mesh out of the
/// shadow cascades. A sheet that's all but clear, hung over lit ground,
/// shadows it as if it were solid until it says it doesn't cast, on its own
/// material or its parent's.
#[test]
fn cast_shadows_false_keeps_a_mesh_out_of_the_shadow_map() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    let set = |world: &mut FlintWorld, name: &str, fields: &[(&str, toml::Value)]| {
        let id = world.get_id(name).unwrap();
        let mut material = toml::Table::new();
        for (k, v) in fields {
            material.insert((*k).into(), v.clone());
        }
        world
            .set_component(id, "material", material.into())
            .unwrap();
    };
    let material = |name: &str| ImportedMaterial {
        roughness: 1.0,
        metallic: 0.0,
        ..ImportedMaterial::vertex_colored(name)
    };

    // Grey ground under a slanting sun (its direction points at it), and a
    // sheet 2 m up whose shadow falls on the middle of the view, while the
    // camera sees past the sheet's side to the ground there.
    let (ground, indices) = square(20.0, [0.5, 0.5, 0.5, 1.0]);
    let (sheet, _) = square(1.5, [0.5, 0.5, 0.5, 1.0]);
    renderer.load_procedural_mesh(gpu.device, "ground", &ground, &indices, material("ground"));
    renderer.load_procedural_mesh(gpu.device, "sheet", &sheet, &indices, material("sheet"));
    let sun = world.spawn("sun").unwrap();
    let mut light = toml::Table::new();
    light.insert("type".into(), "directional".into());
    light.insert("intensity".into(), 3.0.into());
    light.insert(
        "direction".into(),
        toml::Value::Array(vec![0.5.into(), 1.0.into(), 0.0.into()]),
    );
    world.set_component(sun, "light", light.into()).unwrap();
    spawn(&mut world, "ground", "ground", [0.0; 3]);
    gpu.frame(&mut renderer, &world, &camera);
    let lit = gpu.centre_pixel();
    assert!(lit[0] > 40, "the ground is lit: {lit:?}");

    // 2% opaque, it still casts a solid shadow by default. Its parent is a
    // bare group, with no transform, there only to carry `cast_shadows`.
    let parent = world.spawn("mist").unwrap();
    spawn(&mut world, "sheet", "sheet", [1.0, 2.0, 0.0]);
    world
        .set_parent(world.get_id("sheet").unwrap(), parent)
        .unwrap();
    set(&mut world, "sheet", &[("opacity", 0.02.into())]);
    gpu.frame(&mut renderer, &world, &camera);
    let shaded = gpu.centre_pixel();
    assert!(
        shaded[0] + 30 < lit[0],
        "a clear sheet casts: {shaded:?} vs {lit:?}"
    );

    set(
        &mut world,
        "sheet",
        &[("opacity", 0.02.into()), ("cast_shadows", false.into())],
    );
    gpu.frame(&mut renderer, &world, &camera);
    let seen = gpu.centre_pixel();
    assert!(
        close(lit, seen),
        "cast_shadows = false: {seen:?} vs {lit:?}"
    );

    // Opaque too, and from the parent.
    set(&mut world, "sheet", &[]);
    gpu.frame(&mut renderer, &world, &camera);
    let solid = gpu.centre_pixel();
    set(&mut world, "mist", &[("cast_shadows", false.into())]);
    gpu.frame(&mut renderer, &world, &camera);
    let seen = gpu.centre_pixel();
    assert!(
        seen[0] > solid[0] + 30,
        "the parent's cast_shadows: {seen:?} vs {solid:?}"
    );
    set(&mut world, "sheet", &[("cast_shadows", true.into())]);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(
        close(solid, gpu.centre_pixel()),
        "the child's own value wins"
    );
}

/// A flat square of half-width `half` at the origin wound once, so it has
/// one face: up (+Y, normal up) or down.
fn card(half: f32, color: [f32; 4], up: bool) -> (Vec<Vertex>, Vec<u32>) {
    let (mut vertices, _) = square(half, color);
    let ny = if up { 1.0 } else { -1.0 };
    vertices.iter_mut().for_each(|v| v.normal = [0.0, ny, 0.0]);
    let indices = if up {
        vec![0, 1, 2, 0, 2, 3]
    } else {
        vec![0, 2, 1, 0, 3, 2]
    };
    (vertices, indices)
}

/// A camera 8 m above (or below) `target` and 4 m back, looking at it.
fn looking_at(target: [f32; 3], above: bool) -> Camera {
    let [x, y, z] = target;
    Camera {
        position: flint_core::Vec3::new(x, y + if above { 8.0 } else { -8.0 }, z + 4.0),
        target: flint_core::Vec3::new(x, y, z),
        ..Camera::default()
    }
}

fn set_sun(world: &mut FlintWorld, direction: [f64; 3], intensity: f64) {
    let sun = world
        .get_id("sun")
        .unwrap_or_else(|| world.spawn("sun").unwrap());
    let mut light = toml::Table::new();
    light.insert("type".into(), "directional".into());
    light.insert("intensity".into(), intensity.into());
    light.insert(
        "direction".into(),
        toml::Value::Array(direction.iter().map(|&d| d.into()).collect()),
    );
    world.set_component(sun, "light", light.into()).unwrap();
}

/// glTF `doubleSided` (#623): `tests/fixtures/models/DoubleSidedCard.glb` holds two
/// cards wound once with their normals up, one `doubleSided`. From above
/// both draw; from below only the double-sided one does, where before the
/// fix both were culled.
#[test]
fn a_double_sided_glb_card_draws_from_behind() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_debug_mode(DebugMode::Unlit);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/models/DoubleSidedCard.glb"
    );
    let model = flint_import::import_gltf(path).unwrap();
    renderer.load_model(gpu.device, gpu.queue, "cards", &model);
    let mut world = FlintWorld::new();
    spawn(&mut world, "cards", "cards", [0.0; 3]);

    // The GLB's colours, warm and cool, as against the cool grey sky.
    let orange = |[r, _, b, _]: [u8; 4]| r > b + 50;
    let blue = |[r, _, b, _]: [u8; 4]| b > r + 45;
    let mut seen = |x: f32, above: bool| {
        gpu.frame(&mut renderer, &world, &looking_at([x, 0.0, 0.0], above));
        gpu.centre_pixel()
    };
    let two_above = seen(-1.25, true);
    let one_above = seen(1.25, true);
    let two_below = seen(-1.25, false);
    let one_below = seen(1.25, false);
    assert!(
        orange(two_above),
        "the two-sided card from above: {two_above:?}"
    );
    assert!(
        blue(one_above),
        "the one-sided card from above: {one_above:?}"
    );
    assert!(
        orange(two_below),
        "the two-sided card from below: {two_below:?}"
    );
    assert!(
        !blue(one_below) && !orange(one_below),
        "the one-sided card from below is culled: {one_below:?}"
    );
}

/// A GLB whose primitive has no index buffer (#1342) draws as a triangle
/// list in vertex order, through the shadow pass that used to panic on it
/// ("buffer slice can not be empty"). And a mesh that reaches the renderer
/// with no indices anyway (an import made some other way) is not uploaded,
/// so it can't panic a pass either. The fixture is
/// `tools/test-models/unindexed.py`'s: a warm 2 m card facing up.
#[test]
fn a_glb_with_no_index_buffer_draws_in_vertex_order() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/models/Unindexed.glb"
    );
    let mut model = flint_import::import_gltf(path).unwrap();
    // A second mesh with vertices and no indices, as a hand-built import
    // could carry: before the fix, an empty index buffer
    let mut bare = model.meshes[0].clone();
    bare.indices.clear();
    model.meshes.push(bare);
    model.nodes[0].mesh_primitive_indices.push(1);
    renderer.load_model(gpu.device, gpu.queue, "card", &model);
    assert_eq!(
        renderer.mesh_cache().get("card").map(Vec::len),
        Some(1),
        "the mesh with no indices isn't uploaded"
    );

    let mut world = FlintWorld::new();
    set_sun(&mut world, [0.3, 1.0, 0.2], 2.0);
    spawn(&mut world, "card", "card", [0.0; 3]);
    gpu.frame(&mut renderer, &world, &looking_at([0.0; 3], true));
    let [r, g, b, _] = gpu.centre_pixel();
    assert!(
        r > b + 50 && g > b,
        "the warm card at the centre: {:?}",
        [r, g, b]
    );
}

/// A double-sided card's back face is lit with its normal turned toward the
/// viewer (#623): seen from below under a sun below, it reads as its front
/// does from above under a sun above, and from below under a sun above it
/// is in the dark, as the side that faces away from the light.
#[test]
fn a_double_sided_back_face_is_lit_as_the_side_it_shows() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    let mut world = FlintWorld::new();
    spawn(&mut world, "card", "card", [0.0; 3]);
    let (vertices, indices) = card(20.0, [0.5, 0.5, 0.5, 1.0], true);
    let material = ImportedMaterial {
        roughness: 1.0,
        double_sided: true,
        ..ImportedMaterial::vertex_colored("card")
    };
    renderer.load_procedural_mesh(gpu.device, "card", &vertices, &indices, material);
    let mut shoot = |sun_up: bool, above: bool| {
        set_sun(&mut world, [0.0, if sun_up { 1.0 } else { -1.0 }, 0.0], 3.0);
        gpu.frame(&mut renderer, &world, &looking_at([0.0; 3], above));
        gpu.centre_pixel()
    };
    let front = shoot(true, true);
    let back = shoot(false, false);
    let back_in_the_dark = shoot(true, false);
    assert!(front[0] > 60, "the front is lit: {front:?}");
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    assert!(
        close(front, back),
        "the back lit as a front: {back:?} vs {front:?}"
    );
    assert!(
        back_in_the_dark[0] + 50 < front[0],
        "the back faces away from a sun above: {back_in_the_dark:?} vs {front:?}"
    );
}

/// A double-sided sheet casts a shadow whichever way it faces the sun
/// (#623): wound to face the ground, away from the sun, a single-sided
/// sheet is culled from the shadow map and the ground under it stays lit.
#[test]
fn a_double_sided_sheet_casts_from_either_side() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    let material = |name: &str, double_sided: bool| ImportedMaterial {
        roughness: 1.0,
        double_sided,
        ..ImportedMaterial::vertex_colored(name)
    };
    // As in the cast_shadows test: a sheet 2 m up whose shadow falls on the
    // middle of the view, while the camera sees past it to the ground there.
    let (ground, ground_indices) = square(20.0, [0.5, 0.5, 0.5, 1.0]);
    let (sheet, sheet_indices) = card(1.5, [0.5, 0.5, 0.5, 1.0], false);
    renderer.load_procedural_mesh(
        gpu.device,
        "ground",
        &ground,
        &ground_indices,
        material("ground", false),
    );
    set_sun(&mut world, [0.5, 1.0, 0.0], 3.0);
    spawn(&mut world, "ground", "ground", [0.0; 3]);
    gpu.frame(&mut renderer, &world, &camera);
    let lit = gpu.centre_pixel();
    assert!(lit[0] > 40, "the ground is lit: {lit:?}");

    spawn(&mut world, "sheet", "sheet", [1.0, 2.0, 0.0]);
    let mut shadow_with = |double_sided: bool| {
        let sheet_material = material("sheet", double_sided);
        renderer.load_procedural_mesh(gpu.device, "sheet", &sheet, &sheet_indices, sheet_material);
        gpu.frame(&mut renderer, &world, &camera);
        gpu.centre_pixel()
    };
    let one_sided = shadow_with(false);
    let two_sided = shadow_with(true);
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    assert!(
        close(lit, one_sided),
        "a one-sided sheet facing away casts: {one_sided:?}"
    );
    assert!(
        two_sided[0] + 30 < lit[0],
        "a two-sided one casts: {two_sided:?} vs {lit:?}"
    );
}

#[test]
fn a_ray_target_is_met_where_each_entity_draws_it() {
    use flint_geometry::ray_mesh::RayMesh;
    use std::sync::Arc;

    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let mut world = FlintWorld::new();
    spawn(&mut world, "near", "floor", [0.0, 1.0, 0.0]);
    spawn(&mut world, "far", "floor", [0.0, 5.0, 0.0]);
    spawn(&mut world, "other", "plain", [0.0, 3.0, 0.0]);
    let camera = Camera::default();
    let (vertices, indices) = square(1.0, [0.5, 0.5, 0.5, 1.0]);
    let positions: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
    let upload = |renderer: &mut SceneRenderer, name: &str| {
        renderer.load_procedural_mesh(
            gpu.device,
            name,
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored(name),
        );
    };
    upload(&mut renderer, "floor");
    upload(&mut renderer, "plain");
    renderer.set_ray_mesh("floor", Some(Arc::new(RayMesh::new(&positions, &indices))));
    assert!(
        renderer.ray_scene().is_empty(),
        "nothing placed before an update"
    );
    gpu.frame(&mut renderer, &world, &camera);

    // Straight up from below: the floor at y = 1, not "plain" at 3.
    let scene = renderer.ray_scene();
    assert_eq!(scene.len(), 2);
    let hit = scene.cast([0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 100.0).unwrap();
    assert_eq!(hit.entity, world.get_id("near").unwrap());
    assert!((hit.distance - 1.0).abs() < 1e-5, "{hit:?}");
    // From above, the higher one.
    let hit = scene
        .cast([0.0, 9.0, 0.0], [0.0, -1.0, 0.0], 100.0)
        .unwrap();
    assert_eq!(hit.entity, world.get_id("far").unwrap());

    // An upload without the flag, or a remove, ends it from the next update;
    // a scene already taken keeps answering for its frame.
    upload(&mut renderer, "floor");
    gpu.frame(&mut renderer, &world, &camera);
    assert!(renderer.ray_scene().is_empty());
    assert_eq!(scene.len(), 2);
    renderer.set_ray_mesh("floor", Some(Arc::new(RayMesh::new(&positions, &indices))));
    gpu.frame(&mut renderer, &world, &camera);
    assert_eq!(renderer.ray_scene().len(), 2);
    assert!(renderer.remove_mesh("floor"));
    gpu.frame(&mut renderer, &world, &camera);
    assert!(renderer.ray_scene().is_empty());
}

#[test]
fn a_ground_fog_lies_on_its_floors() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let mut world = FlintWorld::new();
    // From (10, 10, 10), looking down at the middle of dark ground.
    let camera = Camera::default();
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 3);
    let (ground, indices) = square(40.0, [0.2, 0.2, 0.2, 1.0]);
    let material = ImportedMaterial::vertex_colored("ground");
    renderer.load_procedural_mesh(gpu.device, "ground", &ground, &indices, material);
    spawn(&mut world, "ground", "ground", [0.0; 3]);
    gpu.frame(&mut renderer, &world, &camera);
    let clear = gpu.centre_pixel();

    // A red fog, dense at its floor and thinning by e a metre over it. With
    // no map it isn't there.
    let mut config = renderer.post_process_config().clone();
    config.ground_fog_density = 2.0;
    config.ground_fog_color = [1.0, 0.0, 0.0];
    config.ground_fog_falloff = 1.0;
    renderer.set_post_process_config(config.clone());
    gpu.frame(&mut renderer, &world, &camera);
    assert!(close(clear, gpu.centre_pixel()), "no map, no fog");

    let fog = |renderer: &mut SceneRenderer, texels: &[[f32; 2]]| -> Result<(), String> {
        let map = GroundFog {
            origin: [-30.0, -30.0],
            size: [60.0, 60.0],
            width: 16,
            depth: 16,
            texels,
        };
        renderer.set_ground_fog(gpu.device, gpu.queue, &map)
    };
    // On the ground's floor it lies thick round the middle.
    let on_ground = vec![[0.0, 1.0]; 256];
    fog(&mut renderer, &on_ground).unwrap();
    gpu.frame(&mut renderer, &world, &camera);
    let thick = gpu.centre_pixel();
    assert!(
        thick[0] > clear[0] + 80 && thick[1] <= clear[1] + 5,
        "fogged red: {thick:?} vs {clear:?}"
    );

    // On a floor 6 m under the ground, it has thinned to nothing by the
    // ground: the floor, not the scene's level, says where it lies.
    fog(&mut renderer, &vec![[-6.0, 1.0]; 256]).unwrap();
    gpu.frame(&mut renderer, &world, &camera);
    let under = gpu.centre_pixel();
    assert!(
        under[0] < clear[0] + 6,
        "thin 6 m over its floor: {under:?} vs {clear:?}"
    );

    // Half as much of it where the map says so.
    fog(&mut renderer, &vec![[0.0, 0.25]; 256]).unwrap();
    gpu.frame(&mut renderer, &world, &camera);
    let some = gpu.centre_pixel();
    assert!(
        some[0] > clear[0] + 10 && some[0] + 10 < thick[0],
        "a quarter: {some:?}"
    );

    // A bad map is refused and keeps what was set; a clear map clears it,
    // and so does a density of 0.
    assert!(fog(&mut renderer, &on_ground[..10]).is_err());
    gpu.frame(&mut renderer, &world, &camera);
    assert!(close(some, gpu.centre_pixel()), "the bad map kept the last");
    fog(&mut renderer, &on_ground).unwrap();
    config.ground_fog_density = 0.0;
    renderer.set_post_process_config(config.clone());
    gpu.frame(&mut renderer, &world, &camera);
    assert!(close(clear, gpu.centre_pixel()), "density 0 is off");
    config.ground_fog_density = 2.0;
    renderer.set_post_process_config(config);
    fog(&mut renderer, &vec![[0.0, 0.0]; 256]).unwrap();
    assert!(!renderer.has_ground_fog());
    gpu.frame(&mut renderer, &world, &camera);
    assert!(close(clear, gpu.centre_pixel()), "a clear map clears it");
}

/// A translucent pane in front of a horizon, in fog (#513). The composite
/// fogs by the depth buffer and the pane writes no depth, so it used to be
/// fogged as whatever lay behind it: as far ground (gone into the fog)
/// below the ground's far edge, as sky (which isn't fogged) above it, with
/// a hard line across the pane between. Here the sky is the fog's own
/// colour, so what's behind looks nearly alike on both sides of the edge,
/// and the pane, nearer than the fog starts, must look alike too.
#[test]
fn a_translucent_draw_is_fogged_at_its_own_depth() {
    let gpu = gpu_or_skip!();
    const FOG: [f32; 3] = [0.30, 0.34, 0.42];
    let level = |a: [u8; 4], b: [u8; 4]| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap();
    // 4 m over the ground, looking straight ahead at its far edge 46 m off
    let camera = Camera {
        position: flint_core::Vec3::new(0.0, 4.0, 6.0),
        target: flint_core::Vec3::new(0.0, 4.0, 0.0),
        aspect: 1.0,
        ..Camera::default()
    };
    // A pane 3 m off, standing across the whole column, two metres wide
    let pane = |color: [f32; 4]| {
        let v = |x: f32, y: f32| Vertex {
            position: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            color,
            uv: [0.0, 0.0],
        };
        let vertices = vec![v(-1.0, 0.5), v(1.0, 0.5), v(1.0, 8.0), v(-1.0, 8.0)];
        (vertices, vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2])
    };
    let (inside, outside) = (SIZE / 2, 2);
    for samples in [1, 4] {
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig {
                sample_count: samples,
                ..Default::default()
            },
        );
        renderer.set_clear_color([FOG[0], FOG[1], FOG[2], 1.0]);
        let mut world = FlintWorld::new();
        let (ground, indices) = square(40.0, [0.05, 0.05, 0.05, 1.0]);
        let material = ImportedMaterial::vertex_colored("ground");
        renderer.load_procedural_mesh(gpu.device, "ground", &ground, &indices, material);
        spawn(&mut world, "ground", "ground", [0.0; 3]);

        // With no fog: the first row of ground under the sky
        gpu.frame(&mut renderer, &world, &camera);
        let column = gpu.column(inside);
        let horizon = column
            .iter()
            .position(|p| level(*p, column[0]) > 8)
            .expect("ground under the sky");
        assert!(
            (8..SIZE as usize - 8).contains(&horizon),
            "{samples}x: the horizon at row {horizon}"
        );
        let (above, below) = (horizon as u32 - 2, horizon as u32 + 1);

        let (vertices, indices) = pane([1.0, 0.45, 0.1, 1.0]);
        let material = ImportedMaterial::vertex_colored("pane");
        renderer.load_procedural_mesh(gpu.device, "pane", &vertices, &indices, material);
        spawn(&mut world, "pane", "pane", [0.0, 0.0, 3.0]);
        let id = world.get_id("pane").unwrap();
        let mut glass = toml::Table::new();
        glass.insert("opacity".into(), 0.4.into());
        world.set_component(id, "material", glass.into()).unwrap();

        let mut config = renderer.post_process_config().clone();
        config.fog_enabled = true;
        config.fog_color = FOG;
        config.fog_density = 0.09;
        config.fog_start = 4.0;
        renderer.set_post_process_config(config);
        gpu.frame(&mut renderer, &world, &camera);
        let (pane_above, pane_below) = (gpu.pixel(inside, above), gpu.pixel(inside, below));
        let (sky, ground) = (gpu.pixel(outside, above), gpu.pixel(outside, below));

        // The fog took the far ground: behind the pane is near enough alike
        assert!(
            level(sky, ground) <= 6,
            "{samples}x: sky {sky:?}, fogged ground {ground:?}"
        );
        // The pane shows, on both sides of the edge
        assert!(
            level(pane_above, sky) > 20 && level(pane_below, ground) > 20,
            "{samples}x: the pane {pane_above:?} / {pane_below:?} over {sky:?} / {ground:?}"
        );
        // And reads as one pane across it, no seam: it was the sky's colour
        // under the edge, unfogged over it
        assert!(
            level(pane_above, pane_below) <= level(sky, ground) + 3,
            "{samples}x: a seam across the pane at row {horizon}: \
             {pane_above:?} over it, {pane_below:?} under it"
        );
    }
}

/// Thousands of distinct material looks draw on every backend. wgpu 23's
/// DX12 backend copies each bind group's samplers into one 2048-slot
/// shader-visible heap, with no sharing; when a material bind group held
/// four samplers, the 513th distinct look ran it dry and the device panicked
/// (Capitol #577). Materials now share the light group's one sampler, so a
/// look spends none. Run with `WGPU_BACKEND=dx12` to test the heap itself.
#[test]
fn thousands_of_distinct_looks_draw() {
    const LOOKS: usize = 3000;
    // Its error scopes are this thread's (wgpu 28+), so it shares the device
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    let (tile, indices) = square(20.0, [0.5, 0.5, 0.5, 1.0]);
    renderer.load_procedural_mesh(
        gpu.device,
        "tile",
        &tile,
        &indices,
        ImportedMaterial::vertex_colored("tile"),
    );
    // Each tile its own tint, so each its own material key and bind group.
    for i in 0..LOOKS {
        let name = format!("tile_{i}");
        spawn(&mut world, &name, "tile", [0.0; 3]);
        let mut material = toml::Table::new();
        material.insert("vertex_tint_r".into(), (i as f64 / LOOKS as f64).into());
        material.insert("vertex_tint_g".into(), 0.5.into());
        material.insert("vertex_tint_b".into(), 0.5.into());
        let id = world.get_id(&name).unwrap();
        world
            .set_component(id, "material", material.into())
            .unwrap();
    }

    let oom_scope = gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation_scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    gpu.frame(&mut renderer, &world, &camera);
    let validation = pollster::block_on(validation_scope.pop());
    let out_of_memory = pollster::block_on(oom_scope.pop());
    assert!(validation.is_none(), "{LOOKS} looks: {validation:?}");
    assert!(out_of_memory.is_none(), "{LOOKS} looks: {out_of_memory:?}");
    let stats = renderer.collect_stats();
    eprintln!(
        "{LOOKS} looks on {:?}: {} entity draws",
        flint_render::gpu_select::backends(),
        stats.entity_draws
    );
    assert_eq!(stats.entity_draws as usize, LOOKS);
    assert!(gpu.centre_pixel()[1] > 0, "the tiles drew");
}
/// A directional light of `intensity`, pointing at `direction`, on the
/// entity `name` (spawned the first time).
fn sun(world: &mut FlintWorld, name: &str, intensity: f64, direction: [f64; 3]) {
    let id = world
        .get_id(name)
        .unwrap_or_else(|| world.spawn(name).unwrap());
    let mut light = toml::Table::new();
    light.insert("type".into(), "directional".into());
    light.insert("intensity".into(), intensity.into());
    light.insert(
        "direction".into(),
        toml::Value::Array(direction.iter().map(|&d| d.into()).collect()),
    );
    world.set_component(id, "light", light.into()).unwrap();
}

/// A grey double-sided ground filling the view, rough and vertex-coloured.
fn grey_ground(gpu: &Gpu, renderer: &mut SceneRenderer, world: &mut FlintWorld) {
    let (ground, indices) = square(20.0, [0.5, 0.5, 0.5, 1.0]);
    let material = ImportedMaterial {
        roughness: 1.0,
        ..ImportedMaterial::vertex_colored("ground")
    };
    renderer.load_procedural_mesh(gpu.device, "ground", &ground, &indices, material);
    spawn(world, "ground", "ground", [0.0; 3]);
}

/// A sun of intensity 0 (#627) lights nothing the shadow maps could darken:
/// its pass is skipped with every caster, the stats count 0 shadow
/// triangles, and the frame is the one shadows off draws. God rays still
/// read the maps, so a dark sun with a `volumetric_intensity` keeps them.
#[test]
fn a_dark_sun_draws_no_shadow_pass() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_shadows(true);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    grey_ground(&gpu, &mut renderer, &mut world);

    sun(&mut world, "sun", 3.0, [0.5, 1.0, 0.0]);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(renderer.shadows_drawn());
    assert!(
        renderer.collect_stats().shadow_triangles > 0,
        "a lit sun casts"
    );

    sun(&mut world, "sun", 0.0, [0.5, 1.0, 0.0]);
    gpu.frame(&mut renderer, &world, &camera);
    let dark = gpu.centre_pixel();
    assert!(!renderer.shadows_drawn(), "a sun of 0 draws no cascades");
    let stats = renderer.collect_stats();
    assert_eq!((stats.shadow_triangles, stats.shadow_draw_calls), (0, 0));
    assert!(renderer.shadows_enabled(), "the setting itself is kept");

    renderer.set_shadows(false);
    gpu.frame(&mut renderer, &world, &camera);
    assert_eq!(dark, gpu.centre_pixel(), "the frame shadows off draws");
    renderer.set_shadows(true);

    let id = world.get_id("sun").unwrap();
    let mut light = world
        .get_components(id)
        .unwrap()
        .get("light")
        .unwrap()
        .clone();
    light
        .as_table_mut()
        .unwrap()
        .insert("volumetric_intensity".into(), 1.0.into());
    world.set_component(id, "light", light).unwrap();
    gpu.frame(&mut renderer, &world, &camera);
    assert!(renderer.shadows_drawn(), "a dark sun with god rays casts");
}

/// `[environment] shadows = false` (#627) holds the pass off over the
/// quality setting, which keeps its own value, and `default_lights =
/// false` lights a scene with no light entities by its ambient alone.
#[test]
fn the_scene_says_no_shadows_and_no_default_lights() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_shadows(true);
    renderer.set_tonemapping(false);
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    grey_ground(&gpu, &mut renderer, &mut world);

    // No light entities: the built-in key and fill light it, and the key casts
    gpu.frame(&mut renderer, &world, &camera);
    let built_in = gpu.centre_pixel();
    assert!(
        built_in[0] > 40,
        "the default lights light it: {built_in:?}"
    );
    assert!(renderer.collect_stats().shadow_triangles > 0);

    renderer.set_scene_shadows(false);
    gpu.frame(&mut renderer, &world, &camera);
    assert!(!renderer.shadows_drawn() && renderer.shadows_enabled());
    assert_eq!(renderer.collect_stats().shadow_triangles, 0);

    // Without them: black under a black ambient, grey under a white one
    renderer.set_default_lights(false);
    gpu.frame(&mut renderer, &world, &camera);
    let [r, g, b, _] = gpu.centre_pixel();
    assert!(r < 3 && g < 3 && b < 3, "nothing lights it: {r} {g} {b}");
    renderer.set_ambient([1.0; 3], [1.0; 3]);
    gpu.frame(&mut renderer, &world, &camera);
    let ambient = gpu.centre_pixel();
    assert!(ambient[0] > 150, "the ambient alone lights it: {ambient:?}");

    renderer.set_scene_shadows(true);
    renderer.set_default_lights(true);
    renderer.set_ambient([0.0; 3], [0.0; 3]);
    gpu.frame(&mut renderer, &world, &camera);
    assert_eq!(gpu.centre_pixel(), built_in, "back as it was");
}

/// `material.unlit` (#627) draws the base colour times `emissive_scale`,
/// whatever the sun, the ambient and the way it faces, and a parent's
/// reaches its children.
#[test]
fn unlit_draws_its_colour_whatever_the_light() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    renderer.set_tonemapping(false);
    let mut world = FlintWorld::new();
    let camera = Camera::default();
    let (up, indices) = square(20.0, [0.5, 0.25, 0.0, 1.0]);
    let mut down = up.clone();
    down.iter_mut().for_each(|v| v.normal = [0.0, -1.0, 0.0]);
    let material = ImportedMaterial {
        roughness: 1.0,
        ..ImportedMaterial::vertex_colored("card")
    };
    let group = world.spawn("group").unwrap();
    spawn(&mut world, "card", "card", [0.0; 3]);
    world
        .set_parent(world.get_id("card").unwrap(), group)
        .unwrap();
    let set = |world: &mut FlintWorld, name: &str, fields: &[(&str, toml::Value)]| {
        let id = world.get_id(name).unwrap();
        let mut table = toml::Table::new();
        for (k, v) in fields {
            table.insert((*k).into(), v.clone());
        }
        world.set_component(id, "material", table.into()).unwrap();
    };
    let close = |a: [u8; 4], b: [u8; 4]| (0..3).all(|i| a[i].abs_diff(b[i]) <= 2);
    // `albedo`: draw in the albedo debug view, which returns the surface
    // colour with no light at all, through the same composite
    let mut shoot =
        |world: &mut FlintWorld, vertices: &[Vertex], ambient: f32, sun_on: f64, albedo: bool| {
            sun(world, "sun", 4.0 * sun_on, [0.0, 1.0, 0.0]);
            renderer.set_ambient([ambient; 3], [ambient; 3]);
            renderer.set_debug_mode(if albedo {
                DebugMode::Unlit
            } else {
                DebugMode::Pbr
            });
            renderer.load_procedural_mesh(gpu.device, "card", vertices, &indices, material.clone());
            gpu.frame(&mut renderer, world, &camera);
            gpu.centre_pixel()
        };

    // Lit, the sun and the ambient move it
    let lit_dark = shoot(&mut world, &up, 0.0, 0.0, false);
    let lit_bright = shoot(&mut world, &up, 1.0, 1.0, false);
    assert!(
        lit_bright[0] > lit_dark[0] + 40,
        "{lit_dark:?} {lit_bright:?}"
    );

    // Unlit from the parent: its colour, every time
    let colour = shoot(&mut world, &up, 0.0, 0.0, true);
    set(&mut world, "group", &[("unlit", true.into())]);
    let unlit = shoot(&mut world, &up, 0.0, 0.0, false);
    assert!(close(unlit, colour), "{unlit:?} vs its colour {colour:?}");
    for (vertices, ambient, sun_on, what) in [
        (&up, 1.0, 0.0, "the ambient"),
        (&up, 0.0, 1.0, "the sun"),
        (&down, 1.0, 1.0, "facing away"),
    ] {
        let seen = shoot(&mut world, vertices, ambient, sun_on, false);
        assert!(
            close(unlit, seen),
            "{what} changed it: {unlit:?} vs {seen:?}"
        );
    }

    // Times emissive_scale, and the child's own false wins
    let (twice, _) = square(20.0, [1.0, 0.5, 0.0, 1.0]);
    let twice = shoot(&mut world, &twice, 0.0, 0.0, true);
    set(&mut world, "card", &[("emissive_scale", 2.0.into())]);
    let doubled = shoot(&mut world, &up, 0.0, 0.0, false);
    assert!(
        close(doubled, twice),
        "{doubled:?} vs twice its colour {twice:?}"
    );
    set(&mut world, "card", &[("unlit", false.into())]);
    let lit = shoot(&mut world, &up, 0.0, 0.0, false);
    assert!(close(lit_dark, lit), "lit again: {lit:?}");
}

/// Several entities sharing one skinned GLB all draw it skinned (#624).
/// The second used to be re-imported and expanded into glTF nodes, which
/// took its model away: of five figures in a row, one drew.
#[test]
fn every_instance_of_a_skinned_model_stays_skinned() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.skinned_renderer();
    let mut world = FlintWorld::new();
    let ids: Vec<_> = (0..3)
        .map(|i| {
            let id = world.spawn(format!("figure_{i}")).unwrap();
            let mut model = toml::Table::new();
            model.insert("asset".into(), "YBotWithIdle".into());
            world.set_component(id, "model", model.into()).unwrap();
            id
        })
        .collect();
    let demo = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/scenes/x.scene.toml"
    );
    let config = flint_render::model_loader::ModelLoadConfig::from_scene_path(demo);
    let loaded = flint_render::model_loader::load_models_from_world(
        &mut world,
        &mut renderer,
        gpu.device,
        gpu.queue,
        &config,
    );
    for id in ids {
        assert!(
            loaded.skinned_entities.contains_key(&id),
            "{id:?} is skinned"
        );
        assert!(
            world.get_component(id, "model").is_some(),
            "{id:?} kept its model"
        );
    }
    assert!(loaded.models.iter().all(|m| !m.was_expanded));
}

/// Every copy of a model that expands into its glTF nodes draws from one
/// upload of each node (#1832). Each copy used to upload its nodes again,
/// and the buffers that replaced were freed only at the next poll, which a
/// load never makes: a forest of 1,000 trees of three `__LOD_n` nodes ran
/// the GPU out of memory before its first frame. With the kept-geometry
/// cache off, as a game runs, twelve lanterns make the buffers one does,
/// and a reload (the file read again) uploads each node once, not once a
/// copy.
#[test]
fn copies_of_a_node_expanded_model_share_one_upload() {
    use flint_render::gpu_counts;
    use flint_render::model_loader::{load_models_from_world, ModelLoadConfig};
    // Alone: the counts are the process's. The cache is off while the
    // lease is held (it puts the harness's setting back), or a re-upload
    // would find its bytes kept and make nothing
    let gpu = gpu_or_skip!(alone);
    flint_render::pipeline_cache::set_enabled(false);
    let demo = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/scenes/x.scene.toml"
    );
    let config = ModelLoadConfig::from_scene_path(demo);
    let lanterns = |n: usize| {
        let mut world = FlintWorld::new();
        for i in 0..n {
            let id = world.spawn(format!("lantern_{i}")).unwrap();
            let mut model = toml::Table::new();
            model.insert("asset".into(), "Lantern".into());
            world.set_component(id, "model", model.into()).unwrap();
        }
        world
    };
    let load = |renderer: &mut SceneRenderer, world: &mut FlintWorld| {
        let before = gpu_counts::totals();
        let loaded = load_models_from_world(world, renderer, gpu.device, gpu.queue, &config);
        (gpu_counts::totals().since(&before).buffers, loaded)
    };

    let (one, _) = load(&mut gpu.renderer(), &mut lanterns(1));
    let mut renderer = gpu.renderer();
    let mut world = lanterns(12);
    let (twelve, loaded) = load(&mut renderer, &mut world);
    assert!(one > 0, "a lantern uploads its meshes");
    assert_eq!(twelve, one, "twelve lanterns upload what one does");
    assert_eq!(loaded.models.len(), 12);
    for model in &loaded.models {
        assert!(
            model.was_expanded,
            "{} expands into its nodes",
            model.asset_name
        );
        let nodes = model.node_map.as_ref().expect("a node map");
        let drawn = nodes
            .values()
            .filter_map(|&id| world.view(id, "model").opt_str("asset").map(str::to_owned))
            .filter(|asset| renderer.mesh_cache().contains(asset))
            .count();
        assert_eq!(drawn, 3, "each copy draws its three meshes from the cache");
    }

    // A reload into the same renderer reads the file again, in case it
    // changed, and uploads its nodes afresh: once, for all twelve
    let (reload, _) = load(&mut renderer, &mut lanterns(12));
    assert!(
        reload > 0 && reload < one,
        "a reload uploads the nodes once ({reload} buffers), the whole model not again ({one})"
    );
}

/// A model that doesn't expand is read once a load however many entities
/// name it (#2383). Each copy after the first found the mesh cached and
/// read the file again to see whether it expanded, then threw the answer
/// away: 81,487 scattered trees of two 7 KB GLBs added 18 s to a load. A
/// reload into the same renderer still reads it, once, in case it changed.
#[test]
fn copies_of_a_model_that_does_not_expand_read_its_file_once_a_load() {
    use flint_core::frame_notes::{self, FrameNote, NoteKind};
    use flint_render::model_loader::{load_models_from_world, ModelLoadConfig};
    let gpu = gpu_or_skip!();
    let demo = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/scenes/x.scene.toml"
    );
    let config = ModelLoadConfig::from_scene_path(demo);
    let pines = |n: usize| {
        let mut world = FlintWorld::new();
        for i in 0..n {
            let id = world.spawn(format!("pine_{i}")).unwrap();
            let mut model = toml::Table::new();
            model.insert("asset".into(), "pine".into());
            world.set_component(id, "model", model.into()).unwrap();
        }
        world
    };
    // The model loads this thread notes: the file read, each time
    let reads = |renderer: &mut SceneRenderer, world: &mut FlintWorld| {
        frame_notes::listen(true);
        let loaded = load_models_from_world(world, renderer, gpu.device, gpu.queue, &config);
        let mut notes: Vec<FrameNote> = Vec::new();
        let dropped = frame_notes::take(&mut notes);
        frame_notes::listen(false);
        let read = notes
            .iter()
            .filter(|n| n.kind == NoteKind::ModelLoad && n.detail.contains("pine"))
            .count();
        (read + dropped as usize, loaded)
    };

    let mut renderer = gpu.renderer();
    let mut world = pines(200);
    let (first, loaded) = reads(&mut renderer, &mut world);
    assert_eq!(first, 1, "200 pines read pine.glb once");
    assert!(loaded.models.iter().all(|m| !m.was_expanded));
    assert_eq!(world.entity_count(), 200, "no pine expanded into nodes");
    for id in world.ids_by_name() {
        assert_eq!(
            world.view(id, "model").opt_str("asset"),
            Some("pine"),
            "{id:?} keeps its model and draws it from the cache"
        );
    }
    assert!(renderer.mesh_cache().contains("pine"));

    // A reload: the mesh is cached, and the file is read once to see
    // whether it changed into a model that expands (#331, #624)
    let (again, _) = reads(&mut renderer, &mut pines(200));
    assert_eq!(again, 1, "a reload reads pine.glb once, not once a pine");
}

/// A scene's `grass_ground` loads through `flint_grass::render::load_scene_grass_ground`,
/// the one loader the player, `flint render` and the scene viewer share
/// (#332: the viewer had none, so `flint edit` showed a meadow bare). Its
/// mask is found beside the scene, and the blades grow inside its square.
#[test]
fn a_scenes_grass_ground_loads_from_beside_the_scene() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.grass_renderer();
    if !renderer.grass().has_grass_pipeline() {
        eprintln!("no compute grass on this adapter; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("flint-332-grass-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    image::GrayImage::from_pixel(4, 4, image::Luma([255]))
        .save(dir.join("mask.png"))
        .unwrap();
    let scene = dir.join("meadow.scene.toml");
    std::fs::write(&scene, "[scene]\nname = \"meadow\"\n").unwrap();
    let scene = scene.to_string_lossy().into_owned();

    let world_with = |ground: toml::Table| {
        let mut world = FlintWorld::new();
        let id = world.spawn("meadow").unwrap();
        let transform: toml::Value = toml::toml! { position = [-10.0, 0.0, -10.0] }.into();
        world.set_component(id, "transform", transform).unwrap();
        world
            .set_component(id, "grass_ground", ground.into())
            .unwrap();
        world
    };
    let ground = toml::toml! {
        mask = "mask.png"
        width = 20.0
        depth = 20.0
        scale_by_mask = false
        "grass.density" = 20.0
        "grass.max_distance" = 60.0
    };

    let loaded = flint_grass::render::load_scene_grass_ground(
        &world_with(ground.clone()),
        &scene,
        gpu.device,
        gpu.queue,
        renderer.grass(),
    )
    .expect("the grass_ground loads");
    assert_eq!(loaded.entity_name, "meadow");
    assert_eq!(loaded.config.density, 20.0);
    let blades = grown_blades(&gpu, &mut renderer);
    let edge = 10.0 + 1.0 / loaded.config.density.sqrt();
    for blade in &blades {
        let [x, _, z] = blade.position;
        assert!(
            x.abs() <= edge && z.abs() <= edge,
            "a blade at ({x}, {z}) grew off the ground"
        );
    }

    // Switched off, or with a mask that isn't there: nothing is set.
    let mut off = ground.clone();
    off.insert("grass.enabled".into(), false.into());
    let mut missing = ground;
    missing.insert("mask".into(), "not_drawn_yet.png".into());
    for (what, ground) in [("switched off", off), ("a missing mask", missing)] {
        let mut renderer = gpu.grass_renderer();
        let loaded = flint_grass::render::load_scene_grass_ground(
            &world_with(ground),
            &scene,
            gpu.device,
            gpu.queue,
            renderer.grass(),
        );
        assert!(loaded.is_none(), "{what} still loaded grass");
        assert!(
            renderer.grass().grass_config().is_none(),
            "{what} set a grass config"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A scene reload (`flint edit --watch`) spawns every entity again under a
/// new id into a fresh world and loads its models into the same renderer,
/// whose mesh cache still holds the skinned GLB. The figure draws skinned
/// after the reload as before it (#331).
#[test]
fn a_skinned_model_still_draws_after_a_reload() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.skinned_renderer();
    let demo = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/scenes/x.scene.toml"
    );
    let config = flint_render::model_loader::ModelLoadConfig::from_scene_path(demo);
    let camera = Camera::default();
    let mut skinned_draws = Vec::new();
    for _load in 0..2 {
        let mut world = FlintWorld::new();
        let id = world.spawn("ybot").unwrap();
        let mut model = toml::Table::new();
        model.insert("asset".into(), "YBotWithIdle".into());
        world.set_component(id, "model", model.into()).unwrap();
        let mut skeleton = toml::Table::new();
        skeleton.insert("skin".into(), "Armature".into());
        world
            .set_component(id, "skeleton", skeleton.into())
            .unwrap();
        flint_render::model_loader::load_models_from_world(
            &mut world,
            &mut renderer,
            gpu.device,
            gpu.queue,
            &config,
        );
        gpu.frame(&mut renderer, &world, &camera);
        skinned_draws.push(renderer.collect_stats().skinned_draws);
    }
    assert!(skinned_draws[0] > 0, "the first load drew it skinned");
    assert_eq!(
        skinned_draws[1], skinned_draws[0],
        "the reload drew it as the first load did"
    );
}

/// GPU skinning is the rig package's (#1744), and so are skinned models
/// (#1843): a renderer with no render feature to take one (a build without
/// the rig) loads nothing of a skinned GLB, reads its file once however
/// many entities name it, and draws nothing; the same scene with the rig's
/// feature loads it into the feature, which draws it skinned, and its
/// static meshes into the core's cache, as before.
#[test]
fn without_the_rig_feature_a_skinned_model_draws_nothing() {
    let gpu = gpu_or_skip!();
    let demo = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/scenes/x.scene.toml"
    );
    let config = flint_render::model_loader::ModelLoadConfig::from_scene_path(demo);
    let camera = Camera::default();
    let mut draws = Vec::new();
    for (mut renderer, rig) in [(gpu.renderer(), false), (gpu.skinned_renderer(), true)] {
        let mut world = FlintWorld::new();
        let ids: Vec<_> = ["ybot", "ybot_2"]
            .iter()
            .map(|name| {
                let id = world.spawn(*name).unwrap();
                let mut model = toml::Table::new();
                model.insert("asset".into(), "YBotWithIdle".into());
                world.set_component(id, "model", model.into()).unwrap();
                id
            })
            .collect();
        let loaded = flint_render::model_loader::load_models_from_world(
            &mut world,
            &mut renderer,
            gpu.device,
            gpu.queue,
            &config,
        );
        for id in &ids {
            assert_eq!(
                loaded.skinned_entities.contains_key(id),
                rig,
                "skinned only where a feature took it (rig: {rig})"
            );
        }
        assert_eq!(renderer.has_model("YBotWithIdle"), rig);
        assert_eq!(renderer.feature_holds_model("YBotWithIdle"), rig);
        assert_eq!(renderer.mesh_cache().contains("YBotWithIdle"), rig);
        assert_eq!(renderer.model_unheld("YBotWithIdle"), !rig);
        assert_eq!(loaded.models.len(), if rig { 2 } else { 0 });
        renderer.describe_next_frame();
        gpu.frame(&mut renderer, &world, &camera);
        let described = renderer
            .describe_frame(Some(&world), &flint_render::FrameHost::default())
            .expect("the frame was described");
        let stats = renderer.collect_stats();
        draws.push((
            stats.skinned_draws,
            stats.draw_calls,
            renderer.feature_names().count(),
        ));
        if rig {
            // The description names the feature's meshes as the core's
            let named = described
                .all_passes()
                .into_iter()
                .flat_map(|p| p.draws.iter())
                .filter(|d| d.kind == "Opaque skinned" || d.kind == "Blended skinned")
                .filter(|d| {
                    d.mesh
                        .as_deref()
                        .is_some_and(|m| m.starts_with("YBotWithIdle#"))
                })
                .count();
            assert!(named > 0, "the skinned draws name their meshes");
            // The memory count holds the feature's buffers beside the cache's
            let m = renderer.gpu_memory();
            assert!(
                m.mesh_buffers > renderer.mesh_cache().buffer_bytes(),
                "the feature's skinned meshes are counted: {m:?}"
            );
        }
        // Removing it lets go of the feature's model and the static meshes
        if rig {
            assert!(renderer.remove_mesh("YBotWithIdle"));
            assert!(!renderer.has_model("YBotWithIdle"));
        }
    }
    let (kernel, rig) = (draws[0], draws[1]);
    assert_eq!(kernel, (0, 0, 0), "the kernel draws no skinned mesh");
    assert!(rig.0 > 0, "the rig's feature draws it: {rig:?}");
    assert_eq!(rig.0, rig.1, "and nothing else");
}

/// The terrain editor's two uploads (`flint terrain-edit`): a full load
/// from data, then a brush stroke that reloads only the chunks and keeps
/// the material. The stroke reshapes what's drawn, and the reloaded
/// terrain draws as a full load of the sculpted heights does.
#[test]
fn a_sculpted_terrain_reloads_its_chunks() {
    use flint_terrain::{apply_height_brush, BrushParams, HeightBrushMode, Heightmap, Terrain};
    let gpu = gpu_or_skip!();
    const RES: u32 = 33;
    let config = flint_terrain::TerrainConfig {
        heightmap_path: String::new(),
        spec_path: String::new(),
        seed: None,
        width: 20.0,
        depth: 20.0,
        height_scale: 6.0,
        chunk_resolution: 16,
        texture_tile: 1.0,
        splat_map_path: String::new(),
        layer_textures: Default::default(),
        layer_surfaces: Default::default(),
        metallic: 0.0,
        roughness: 0.8,
        lod_distance: 0.0,
    };
    let chunks = |heights: &[f32]| {
        Terrain::generate(&Heightmap::from_raw(heights.to_vec(), RES, RES), &config).chunks
    };
    let flat = vec![0.0f32; (RES * RES) as usize];
    let mut sculpted = flat.clone();
    let brush = BrushParams {
        radius: 0.3,
        strength: 1.0,
        falloff: 1.0,
    };
    apply_height_brush(
        &mut sculpted,
        RES,
        0.35,
        0.5,
        HeightBrushMode::Raise,
        &brush,
        1.0,
        0,
    );
    assert_ne!(flat, sculpted, "the brush raised nothing");

    let world = FlintWorld::new();
    // The terrain spans 0..20 on x and z; the view's centre is on the
    // bump's flank, where the stroke tilts the ground.
    let camera = looking_at([10.0, 0.0, 10.0], true);
    let transform = flint_core::Transform::default();
    // The terrain package's feature draws it (#1740), as the editor's does
    use flint_terrain::render::TerrainFeature;
    let make = || {
        SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig {
                features: vec![Box::new(TerrainFeature::new())],
                ..Default::default()
            },
        )
    };
    let full_load = |renderer: &mut SceneRenderer, heights: &[f32]| {
        let terrain = renderer
            .feature_mut::<TerrainFeature>()
            .expect("the feature");
        terrain.load_from_data(
            gpu.device,
            gpu.queue,
            &chunks(heights),
            &transform,
            config.texture_tile,
            config.metallic,
            config.roughness,
            &[255, 0, 0, 255],
            1,
            &config.layer_textures,
            &config.layer_surfaces,
            std::path::Path::new("."),
        );
    };

    let mut renderer = make();
    full_load(&mut renderer, &flat);
    gpu.frame(&mut renderer, &world, &camera);
    let before = gpu.centre_pixel();
    renderer
        .feature_mut::<TerrainFeature>()
        .expect("the feature")
        .reload_geometry(gpu.device, &chunks(&sculpted), &transform);
    gpu.frame(&mut renderer, &world, &camera);
    let after = gpu.centre_pixel();
    assert_ne!(before, after, "the stroke left the terrain as it was");

    let mut fresh = make();
    full_load(&mut fresh, &sculpted);
    gpu.frame(&mut fresh, &world, &camera);
    assert_eq!(
        after,
        gpu.centre_pixel(),
        "a reloaded terrain draws as a full load of the same heights"
    );
}

#[test]
fn a_spawned_entity_creates_gpu_objects_that_frame_and_none_after() {
    // #1091. Alone: the counts are the process's, and a test beside this
    // one would make objects in its frames
    let gpu = gpu_or_skip!(alone);
    let mut renderer = gpu.renderer();
    let mut world = FlintWorld::new();
    let (vertices, indices) = square(1.0, [0.6, 0.6, 0.6, 1.0]);
    renderer.load_procedural_mesh(
        gpu.device,
        "tile",
        &vertices,
        &indices,
        ImportedMaterial::vertex_colored("tile"),
    );
    spawn(&mut world, "first", "tile", [0.0; 3]);
    let camera = Camera::default();
    // Every frame's objects, printed at the end: the series #1091's
    // presentation charts
    let mut series: Vec<u64> = Vec::new();
    fn step(gpu: &Gpu, r: &mut SceneRenderer, w: &FlintWorld, c: &Camera, s: &mut Vec<u64>) {
        gpu.frame(r, w, c);
        s.push(r.frame_gpu_calls().created());
    }

    // The first frames build what the frame draws with: targets, pipelines,
    // the transform arena's page and the first entity's binds
    step(&gpu, &mut renderer, &world, &camera, &mut series);
    let first = renderer.frame_gpu_calls();
    eprintln!("first frame: {}", first.created_line());
    assert!(
        first.created() > 0,
        "the first frame makes what it draws with"
    );
    for _ in 0..4 {
        step(&gpu, &mut renderer, &world, &camera, &mut series);
    }

    // Steady: nothing made, every frame, though each still writes
    for n in 0..30 {
        step(&gpu, &mut renderer, &world, &camera, &mut series);
        let calls = renderer.frame_gpu_calls();
        assert_eq!(
            calls.created(),
            0,
            "steady frame {n} made {}",
            calls.created_line()
        );
        assert!(calls.writes > 0, "a frame writes its uniforms");
    }

    // An entity spawned mid-run: its binds are made the frame it first draws
    spawn(&mut world, "second", "tile", [1.5, 0.0, 0.0]);
    step(&gpu, &mut renderer, &world, &camera, &mut series);
    let spawned = renderer.frame_gpu_calls();
    eprintln!("spawn frame: {}", spawned.created_line());
    assert!(
        spawned.created() > 0,
        "the spawned entity's frame made nothing: the count missed it"
    );
    assert_eq!(renderer.collect_stats().entity_draws, 2);
    // RenderStats carries the same frame's count
    assert_eq!(renderer.collect_stats().gpu_calls, spawned);

    // And back to zero the frame after
    for n in 0..5 {
        step(&gpu, &mut renderer, &world, &camera, &mut series);
        let calls = renderer.frame_gpu_calls();
        assert_eq!(
            calls.created(),
            0,
            "frame {n} after the spawn made {}",
            calls.created_line()
        );
    }

    // A new mesh is buffers too: one vertex and one index buffer
    let (vertices, indices) = square(0.5, [0.2, 0.8, 0.2, 1.0]);
    renderer.load_procedural_mesh(
        gpu.device,
        "small",
        &vertices,
        &indices,
        ImportedMaterial::vertex_colored("small"),
    );
    spawn(&mut world, "third", "small", [-1.5, 0.0, 0.0]);
    step(&gpu, &mut renderer, &world, &camera, &mut series);
    let loaded = renderer.frame_gpu_calls();
    eprintln!("load frame: {}", loaded.created_line());
    assert!(
        loaded.buffers >= 2,
        "the mesh's vertex and index buffers: {loaded:?}"
    );
    step(&gpu, &mut renderer, &world, &camera, &mut series);
    assert_eq!(renderer.frame_gpu_calls().created(), 0);
    eprintln!("objects a frame: {series:?}");
}

#[test]
fn the_renderer_knows_the_memory_it_holds_by_class() {
    // #1091: the walk over the renderer's own fields
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let mut world = FlintWorld::new();
    let (vertices, indices) = square(1.0, [0.6, 0.6, 0.6, 1.0]);
    renderer.load_procedural_mesh(
        gpu.device,
        "tile",
        &vertices,
        &indices,
        ImportedMaterial::vertex_colored("tile"),
    );
    spawn(&mut world, "tile", "tile", [0.0; 3]);
    gpu.frame(&mut renderer, &world, &Camera::default());
    let m = renderer.gpu_memory();
    eprintln!(
        "{m:?}, device {:?}",
        flint_render::gpu_counts::device_memory(gpu.device)
    );
    // The HDR buffer alone at 64x64 in Rgba16Float
    assert!(m.scene_targets >= 64 * 64 * 8, "scene targets: {m:?}");
    assert!(m.shadow_maps > 0, "the shadow cascades: {m:?}");
    // The texture cache's three 1x1 defaults at least
    assert!(m.model_textures >= 12, "model textures: {m:?}");
    // The tile's 4 vertices and 12 indices
    let vertex = std::mem::size_of::<Vertex>() as u64;
    assert!(m.mesh_buffers >= 4 * vertex + 12 * 4, "mesh buffers: {m:?}");
    assert_eq!(m.glyph_atlases, 0, "no glyph style is on");
    // The stats carry the same walk. The buffers are the process's live
    // totals (#1403), which the tests beside this one move between two
    // readings, so they are held alone, by
    // `the_live_buffers_are_the_devices_less_wgpus_own_*`
    let stats = renderer.collect_stats().gpu_memory;
    assert_eq!(
        flint_render::gpu_counts::GpuMemory {
            buffers: m.buffers,
            ..stats
        },
        m
    );
}

#[test]
fn the_live_buffers_are_the_devices_less_wgpus_own_and_leave_with_the_renderer() {
    // #1403: every counted buffer adds its size as it's made and takes it
    // off as it drops, so the web, with no device total, still reads the
    // renderer's buffers. Alone: it reads the whole device.
    use flint_render::gpu_counts::{device_memory, live_buffers};
    let gpu = gpu_or_skip!(alone);
    let (vertices, indices) = square(1.0, [0.6, 0.6, 0.6, 1.0]);
    let draw = |renderer: &mut SceneRenderer| {
        let mut world = FlintWorld::new();
        renderer.load_procedural_mesh(
            gpu.device,
            "tile",
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored("tile"),
        );
        spawn(&mut world, "tile", "tile", [0.0; 3]);
        gpu.frame(renderer, &world, &Camera::default());
    };
    // A first renderer leaves what the pipeline cache keeps for the next
    drop({
        let mut r = gpu.renderer();
        draw(&mut r);
        r
    });
    // The device's buffers once freed ones have reached its total (a poll)
    let device = || {
        let _ = flint_render::wait_for_gpu(gpu.device);
        device_memory(gpu.device).map(|(buffers, _)| buffers)
    };
    let before = (live_buffers(), device());

    let mut renderer = gpu.renderer();
    draw(&mut renderer);
    let m = renderer.gpu_memory();
    let live = live_buffers();
    let during = device();
    assert_eq!(m.buffers, live, "the renderer reads the live totals");
    let made = live.total() - before.0.total();
    assert!(made > 0, "{:?} -> {live:?}", before.0);
    assert!(
        m.buffers.geometry >= m.mesh_buffers,
        "meshes are geometry: {m:?}"
    );
    assert!(m.buffers.uniform > 0, "lights, transforms, post: {m:?}");

    // On a device with a total, the count moves as the device does. The
    // device also holds what the count never sees (wgpu-core's 512 KB zero
    // buffer, its 2 MB of indirect validation once a draw on the device
    // was indirect, what earlier tests on this shared device left), so the
    // change is compared, not the totals.
    if let (Some(then), Some(now)) = (before.1, during) {
        let grew = now.saturating_sub(then);
        eprintln!(
            "renderer's buffers: counted {} KB, device grew {} KB (device {} KB, counted {} KB)",
            made / 1024,
            grew / 1024,
            now / 1024,
            live.total() / 1024
        );
        assert!(live.total() <= now, "{live:?} over the device's {now}");
        assert!(
            grew.abs_diff(made) <= (64 << 10) + made / 20,
            "the device grew {grew} bytes, the count {made}"
        );
    }

    // Dropped, the renderer takes every buffer it made with it
    drop(renderer);
    assert_eq!(
        live_buffers(),
        before.0,
        "the renderer's buffers left with it"
    );
    if let (Some(then), Some(after)) = (before.1, device()) {
        assert!(
            after.abs_diff(then) <= 64 << 10,
            "the device went from {then} to {after} bytes across the renderer"
        );
    }
}
