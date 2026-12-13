//! A still entity's draws, kept from the frame before (#1831): a model
//! entity nothing changed pushes last frame's items again instead of being
//! read afresh, and the frame is the one a renderer reading everything
//! draws, pixel for pixel. Every change that could alter an entity's items
//! makes it read again: its own write, an ancestor's, a reparent, a mesh
//! replaced, a debug view that reads per draw. The wireframe views keep
//! them too (#2297), their lines made once a mesh.
//!
//! "Fresh" is a new renderer's first frame of the same world: it has kept
//! nothing, so it reads every entity.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_render::{
    Camera, DebugMode, FrameInputs, RenderStats, RendererConfig, SceneRenderer, Vertex,
};

const SIZE: u32 = 96;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct Gpu {
    device: &'static wgpu::Device,
    queue: &'static wgpu::Queue,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    _lease: shared_gpu::Lease,
}

fn gpu() -> Option<Gpu> {
    gpu_from(shared_gpu::lease()?)
}

/// The device with no other test beside: for one that counts the GPU
/// objects frames make, which are the process's.
fn gpu_alone() -> Option<Gpu> {
    gpu_from(shared_gpu::lease_alone()?)
}

fn gpu_from(lease: shared_gpu::Lease) -> Option<Gpu> {
    let shared = lease.gpu;
    let target = |format, usage| {
        shared.device.create_texture(&wgpu::TextureDescriptor {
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
        device: &shared.device,
        queue: &shared.queue,
        _lease: lease,
    })
}

macro_rules! gpu_or_skip {
    (alone) => {
        match gpu_alone() {
            Some(g) => g,
            None => {
                flint_render::gpu_select::skip_without_gpu("no GPU adapter");
                return;
            }
        }
    };
    () => {
        match gpu() {
            Some(g) => g,
            None => {
                flint_render::gpu_select::skip_without_gpu("no GPU adapter");
                return;
            }
        }
    };
}

impl Gpu {
    /// A renderer with the post mesh `height` tall.
    fn renderer(&self, height: f32) -> SceneRenderer {
        let mut renderer = SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        self.post_mesh(&mut renderer, height);
        renderer
    }

    fn post_mesh(&self, renderer: &mut SceneRenderer, height: f32) {
        let (vertices, indices) = post(0.25, height);
        renderer.load_procedural_mesh(
            self.device,
            "post",
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored("post"),
        );
    }

    /// One frame as a host draws it, read back, with the frame's stats.
    fn frame(&self, renderer: &mut SceneRenderer, world: &FlintWorld) -> (Vec<u8>, RenderStats) {
        renderer.prepare(self.device, self.queue, world, &FrameInputs::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        renderer.encode_to(
            self.device,
            self.queue,
            &mut encoder,
            &self.depth_view,
            &Camera::default(),
            &self.color_view,
        );
        self.queue.submit([encoder.finish()]);
        renderer.frame_submitted();
        (self.pixels(), renderer.collect_stats())
    }

    /// What a renderer that reads every entity draws of `world`.
    fn fresh(&self, world: &FlintWorld, height: f32) -> Vec<u8> {
        let mut renderer = self.renderer(height);
        let (pixels, stats) = self.frame(&mut renderer, world);
        assert_eq!(stats.kept_entities, 0, "a new renderer has kept nothing");
        pixels
    }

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

/// A square post `2 * half` wide and `height` tall, standing on the ground,
/// its four sides facing out (back faces culled).
fn post(half: f32, height: f32) -> (Vec<Vertex>, Vec<u32>) {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let sides: [([f32; 3], [f32; 3]); 4] = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0]),
    ];
    for (normal, across) in sides {
        let base = vertices.len() as u32;
        let at = |a: f32, y: f32| Vertex {
            position: [
                normal[0] * half + across[0] * a,
                y,
                normal[2] * half + across[2] * a,
            ],
            normal,
            color: [0.7, 0.5, 0.3, 1.0],
            uv: [0.0, 0.0],
        };
        vertices.extend([
            at(-half, 0.0),
            at(half, 0.0),
            at(half, height),
            at(-half, height),
        ]);
        indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (vertices, indices)
}

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> flint_core::EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

fn post_at(x: f64, z: f64, yaw: f64, extra: &str) -> String {
    format!(
        "[transform]\nposition = [{x}, 0, {z}]\nrotation = [0, {yaw}, 0]\n[model]\nasset = \"post\"\nruntime = true\n{extra}"
    )
}

/// Sixteen posts in front of the default camera, four more standing on a
/// stand (their parent, which has no model), one tinted, a ground box and
/// a sun casting their shadows.
fn grove() -> FlintWorld {
    let mut world = FlintWorld::new();
    for i in 0..4 {
        for j in 0..4 {
            let (x, z) = (i as f64 * 1.5 - 3.0, j as f64 * 1.5 - 3.0);
            spawn(
                &mut world,
                &format!("post_{i}_{j}"),
                &post_at(x, z, (i * 4 + j) as f64 * 17.0, ""),
            );
        }
    }
    let stand = spawn(&mut world, "stand", "[transform]\nposition = [3.0, 0, 2.0]");
    for k in 0..4 {
        let id = spawn(
            &mut world,
            &format!("on_stand_{k}"),
            &post_at(k as f64 * 0.7 - 1.0, 0.0, 0.0, ""),
        );
        world.set_parent(id, stand).unwrap();
    }
    spawn(
        &mut world,
        "tinted",
        &post_at(-4.0, 3.0, 0.0, "[material]\ncolor = [0.2, 0.4, 0.8, 1.0]"),
    );
    spawn(
        &mut world,
        "ground",
        "[transform]\nposition = [0, -0.05, 0]\n[bounds]\nmin = [-8, -0.05, -8]\nmax = [8, 0.05, 8]",
    );
    spawn(
        &mut world,
        "sun",
        "[light]\ntype = \"directional\"\ndirection = [0.4, 1, 0.25]\nintensity = 2.5",
    );
    world
}

/// The model entities `grove` has.
const MODELS: u32 = 16 + 4 + 1;

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count()
}

#[test]
fn a_still_grove_is_kept_and_draws_the_frame_a_fresh_read_draws() {
    let gpu = gpu_or_skip!();
    let world = grove();
    let mut renderer = gpu.renderer(1.5);

    let (first, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!((stats.kept_entities, stats.read_entities), (0, MODELS));
    let lit = first.chunks(4).filter(|p| p[..3] != first[..3]).count();
    assert!(lit > 500, "the grove is in the picture ({lit} pixels)");

    for _ in 0..3 {
        let (kept, stats) = gpu.frame(&mut renderer, &world);
        assert_eq!(
            (stats.kept_entities, stats.read_entities),
            (MODELS, 0),
            "nothing changed, so every model is kept"
        );
        assert_eq!(differing(&first, &kept), 0, "a kept frame is the frame");
    }
    assert_eq!(differing(&first, &gpu.fresh(&world, 1.5)), 0);
    // The batch is made from kept items as from read ones (#1824)
    let (_, stats) = gpu.frame(&mut renderer, &world);
    assert!(stats.instanced_batches >= 1, "{stats:?}");
}

#[test]
fn a_write_to_an_entity_or_an_ancestor_reads_it_again() {
    let gpu = gpu_or_skip!();
    let mut world = grove();
    let mut renderer = gpu.renderer(1.5);
    gpu.frame(&mut renderer, &world);
    gpu.frame(&mut renderer, &world);

    // Its own transform
    let post = world.get_id("post_1_1").unwrap();
    world
        .set_field(
            post,
            "transform",
            "position",
            toml::Value::try_from([0.75, 0.0, 0.75]).unwrap(),
        )
        .unwrap();
    let (moved, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!((stats.kept_entities, stats.read_entities), (MODELS - 1, 1));
    assert_eq!(
        differing(&moved, &gpu.fresh(&world, 1.5)),
        0,
        "the move shows"
    );

    // Its material: its vertex colours tinted red, so another material
    world
        .set_component(
            post,
            "material",
            toml::from_str("vertex_tint_r = 1.0\nvertex_tint_g = 0.1\nvertex_tint_b = 0.1")
                .unwrap(),
        )
        .unwrap();
    let (tinted, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!(stats.read_entities, 1);
    assert!(differing(&moved, &tinted) > 0, "the tint shows");
    assert_eq!(differing(&tinted, &gpu.fresh(&world, 1.5)), 0);

    // An ancestor with no model moves: its four children are read again
    let stand = world.get_id("stand").unwrap();
    world
        .set_field(
            stand,
            "transform",
            "position",
            toml::Value::try_from([1.0, 0.0, -1.0]).unwrap(),
        )
        .unwrap();
    let (stood, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!((stats.kept_entities, stats.read_entities), (MODELS - 4, 4));
    assert!(differing(&tinted, &stood) > 0, "the stand's posts moved");
    assert_eq!(differing(&stood, &gpu.fresh(&world, 1.5)), 0);

    // A post moved onto another stand
    let other = spawn(
        &mut world,
        "other_stand",
        "[transform]\nposition = [-2.0, 0, 4.0]",
    );
    let on_stand = world.get_id("on_stand_0").unwrap();
    world.set_parent(on_stand, other).unwrap();
    let (off, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!(stats.read_entities, 1, "a new parent is a change");
    assert_eq!(differing(&off, &gpu.fresh(&world, 1.5)), 0);

    // And kept again the frame after
    let (_, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!((stats.kept_entities, stats.read_entities), (MODELS, 0));
}

#[test]
fn a_despawned_or_hidden_entity_leaves_and_a_new_one_is_read() {
    let gpu = gpu_or_skip!();
    let mut world = grove();
    let mut renderer = gpu.renderer(1.5);
    gpu.frame(&mut renderer, &world);
    gpu.frame(&mut renderer, &world);

    let gone = world.get_id("post_2_2").unwrap();
    world.despawn(gone).unwrap();
    let hidden = world.get_id("post_0_3").unwrap();
    world
        .set_component(
            hidden,
            "visibility",
            toml::from_str("visible = false").unwrap(),
        )
        .unwrap();
    spawn(&mut world, "late", &post_at(0.5, 4.0, 30.0, ""));
    let (frame, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!(
        (stats.kept_entities, stats.read_entities),
        (MODELS - 2, 1),
        "the hidden one is drawn by neither"
    );
    assert_eq!(differing(&frame, &gpu.fresh(&world, 1.5)), 0);

    // Shown again, it is read again
    world
        .set_component(
            hidden,
            "visibility",
            toml::from_str("visible = true").unwrap(),
        )
        .unwrap();
    let (shown, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!(stats.read_entities, 1);
    assert_eq!(differing(&shown, &gpu.fresh(&world, 1.5)), 0);
}

#[test]
fn a_mesh_replaced_under_its_name_reads_every_entity_drawing_it() {
    let gpu = gpu_or_skip!();
    let world = grove();
    let mut renderer = gpu.renderer(1.5);
    let (short, _) = gpu.frame(&mut renderer, &world);
    gpu.frame(&mut renderer, &world);

    gpu.post_mesh(&mut renderer, 2.5);
    let (tall, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!((stats.kept_entities, stats.read_entities), (0, MODELS));
    assert!(differing(&short, &tall) > 0, "the taller posts show");
    assert_eq!(differing(&tall, &gpu.fresh(&world, 2.5)), 0);
    let (_, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!(stats.kept_entities, MODELS);
}

#[test]
fn a_debug_view_made_per_draw_reads_every_entity() {
    let gpu = gpu_or_skip!();
    let world = grove();
    let mut renderer = gpu.renderer(1.5);
    gpu.frame(&mut renderer, &world);
    gpu.frame(&mut renderer, &world);

    // Normal arrows are made per draw (the wireframe views aren't: #2297)
    assert!(renderer.toggle_normal_arrows());
    let (arrows, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!(stats.kept_entities, 0, "the arrows are made per draw");
    let mut fresh = gpu.renderer(1.5);
    assert!(fresh.toggle_normal_arrows());
    let (fresh_arrows, _) = gpu.frame(&mut fresh, &world);
    assert_eq!(differing(&arrows, &fresh_arrows), 0);

    assert!(!renderer.toggle_normal_arrows());
    let (back, stats) = gpu.frame(&mut renderer, &world);
    assert_eq!(stats.read_entities, MODELS);
    assert_eq!(differing(&back, &gpu.fresh(&world, 1.5)), 0);
}

/// The wireframe views (#2297) drew every mesh's lines from nothing each
/// frame: its edges found again, its vertices copied black, four buffers
/// and two bind groups a mesh, and no entity kept. Now a still entity is
/// kept under them, a steady frame makes no GPU object, and the picture is
/// a fresh renderer's.
#[test]
fn the_wireframe_views_keep_still_entities_and_make_nothing_a_steady_frame() {
    // Alone: the counts are the process's
    let gpu = gpu_or_skip!(alone);
    for mode in [DebugMode::WireframeOverlay, DebugMode::WireframeOnly] {
        let mut world = grove();
        let mut renderer = gpu.renderer(1.5);
        let (shaded, _) = gpu.frame(&mut renderer, &world);
        gpu.frame(&mut renderer, &world);

        // The first frame of the view reads the first post afresh (a kept
        // record has no triangles to make its mesh's edges from); every
        // other post shares its mesh, so is kept with the edges it made
        renderer.set_debug_mode(mode);
        let (first, stats) = gpu.frame(&mut renderer, &world);
        assert_eq!(
            (stats.kept_entities, stats.read_entities),
            (MODELS - 1, 1),
            "{mode:?}"
        );
        assert!(differing(&shaded, &first) > 0, "{mode:?}: the lines show");
        for _ in 0..3 {
            gpu.frame(&mut renderer, &world);
        }
        renderer.frame_gpu_calls();
        for n in 0..5 {
            let (kept, stats) = gpu.frame(&mut renderer, &world);
            assert_eq!(
                (stats.kept_entities, stats.read_entities),
                (MODELS, 0),
                "{mode:?}: kept under the view"
            );
            let calls = renderer.frame_gpu_calls();
            assert_eq!(
                calls.created(),
                0,
                "{mode:?}: steady frame {n} made {}",
                calls.created_line()
            );
            assert_eq!(differing(&first, &kept), 0, "{mode:?}: a kept frame");
        }

        // A post moved: its lines move with it, the rest stay kept
        let post = world.get_id("post_1_1").unwrap();
        world
            .set_field(
                post,
                "transform",
                "position",
                toml::Value::try_from([0.75, 0.0, 0.75]).unwrap(),
            )
            .unwrap();
        let (moved, stats) = gpu.frame(&mut renderer, &world);
        assert_eq!((stats.kept_entities, stats.read_entities), (MODELS - 1, 1));
        assert!(differing(&first, &moved) > 0, "{mode:?}: the move shows");
        let mut fresh = gpu.renderer(1.5);
        fresh.set_debug_mode(mode);
        let (fresh_moved, _) = gpu.frame(&mut fresh, &world);
        assert_eq!(differing(&moved, &fresh_moved), 0, "{mode:?}");

        renderer.set_debug_mode(DebugMode::Pbr);
        let (back, _) = gpu.frame(&mut renderer, &world);
        assert_eq!(differing(&back, &gpu.fresh(&world, 1.5)), 0, "{mode:?}");
    }
}

/// What `prepare` costs the frame `per_frame` model entities arrive among
/// 5,000 kept ones, as a streamed tile's trees do (#1949), against a frame
/// with nothing new. `cargo test -p flint-render --release --test
/// kept_draws arriving_entities_cost -- --ignored --nocapture`
#[test]
#[ignore]
fn arriving_entities_cost() {
    let gpu = gpu_or_skip!();
    for per_frame in [64usize, 16] {
        let mut world = FlintWorld::new();
        let tile = spawn(&mut world, "tile", "[transform]\nposition = [0, 0, 0]");
        let mut n = 0usize;
        let mut add = |world: &mut FlintWorld, count: usize| {
            for _ in 0..count {
                let (x, z) = ((n % 100) as f64 * 3.0 - 150.0, (n / 100) as f64 * 3.0);
                let id = spawn(
                    world,
                    &format!("tile__pine_{n}"),
                    &post_at(x, -z, (n * 37 % 360) as f64, ""),
                );
                world.set_parent(id, tile).unwrap();
                n += 1;
            }
        };
        add(&mut world, 5000);
        let mut renderer = gpu.renderer(1.5);
        for _ in 0..3 {
            gpu.frame(&mut renderer, &world);
        }
        let time = |renderer: &mut SceneRenderer, world: &FlintWorld| {
            let start = std::time::Instant::now();
            renderer.prepare(gpu.device, gpu.queue, world, &FrameInputs::default());
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            gpu.frame(renderer, world);
            ms
        };
        let (mut arriving, mut still) = (Vec::new(), Vec::new());
        for _ in 0..30 {
            add(&mut world, per_frame);
            arriving.push(time(&mut renderer, &world));
            for _ in 0..3 {
                still.push(time(&mut renderer, &world));
            }
        }
        let median = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        eprintln!(
            "arriving_entities_cost, 5000 kept, {per_frame} arriving: prepare {:.3} ms (still {:.3} ms)",
            median(arriving),
            median(still)
        );
    }
}
