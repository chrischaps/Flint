//! Instanced static draws (#1824): copies of one mesh under one material
//! draw as one batch in the scene pass and in each shadow view, culled a
//! copy at a time, and the frame is the frame each copy drawn alone makes,
//! pixel for pixel.
//!
//! A replay's controls turn the batches off (each draw stepped alone), so a
//! frame with `DrawControls::default()` (nothing hidden, no limit) is the
//! per-entity path on the same renderer.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_render::frame_capture::FrameDescription;
use flint_render::{
    Camera, DrawControls, FrameHost, FrameInputs, RendererConfig, SceneRenderer, Vertex,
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
    let lease = shared_gpu::lease()?;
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
    fn renderer(&self) -> SceneRenderer {
        let mut renderer = SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        let (vertices, indices) = post(0.25, 1.5);
        renderer.load_procedural_mesh(
            self.device,
            "post",
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored("post"),
        );
        renderer
    }

    /// One frame as a host draws it, read back.
    fn frame(&self, renderer: &mut SceneRenderer, world: &FlintWorld, alone: bool) -> Vec<u8> {
        let controls = DrawControls::default();
        let inputs = FrameInputs {
            draw_controls: alone.then_some(&controls),
            ..FrameInputs::default()
        };
        renderer.prepare(self.device, self.queue, world, &inputs);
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
        self.pixels()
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

/// A grove of posts in front of the default camera (at (10, 10, 10),
/// looking at the origin), a sun casting their shadows on a ground slab;
/// one post behind the camera, one past its own draw distance, and one
/// with a tint of its own (another material: its own draw).
fn grove() -> FlintWorld {
    let mut world = FlintWorld::new();
    for i in 0..5 {
        for j in 0..5 {
            let (x, z) = (i as f64 * 1.5 - 3.0, j as f64 * 1.5 - 3.0);
            spawn(
                &mut world,
                &format!("post_{i}_{j}"),
                &post_at(x, z, (i * 5 + j) as f64 * 17.0, ""),
            );
        }
    }
    spawn(&mut world, "behind", &post_at(40.0, 40.0, 0.0, ""));
    spawn(
        &mut world,
        "too_far",
        &post_at(-4.5, 1.0, 0.0, "[lod]\ndraw_distance = 5.0"),
    );
    spawn(
        &mut world,
        "tinted",
        &post_at(4.0, -4.0, 0.0, "[material]\ncolor = [0.2, 0.4, 0.8, 1.0]"),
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

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count()
}

#[test]
fn a_grove_of_copies_is_one_batch_and_the_frame_each_copy_alone_draws() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let world = grove();

    let batched = gpu.frame(&mut renderer, &world, false);
    let stats = renderer.collect_stats();
    // The 25 posts in view and the tinted one are drawn; the one behind and
    // the one too far are culled a copy at a time
    assert_eq!(stats.instanced_batches, 1, "{stats:?}");
    assert_eq!(stats.instanced_copies, 25, "{stats:?}");
    let alone = gpu.frame(&mut renderer, &world, true);
    let per_entity = renderer.collect_stats();
    assert_eq!(per_entity.instanced_batches, 0);
    assert_eq!(
        stats.draw_calls + 24,
        per_entity.draw_calls,
        "a batch is one draw where its copies were 25"
    );
    assert!(
        per_entity.shadow_draw_calls > stats.shadow_draw_calls,
        "the shadow views draw the batch once each: {} against {}",
        stats.shadow_draw_calls,
        per_entity.shadow_draw_calls
    );
    let lit = batched.chunks(4).filter(|p| p[..3] != batched[..3]).count();
    assert!(lit > 500, "the grove is in the picture ({lit} pixels)");
    assert_eq!(
        differing(&batched, &alone),
        0,
        "the batched frame is the per-entity frame, pixel for pixel"
    );
    // and back again on the same renderer
    let again = gpu.frame(&mut renderer, &world, false);
    assert_eq!(differing(&batched, &again), 0);
}

#[test]
fn a_copy_that_moves_is_drawn_where_it_went() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let mut world = grove();
    let before = gpu.frame(&mut renderer, &world, false);

    let id = world.get_id("post_2_2").expect("the middle post");
    world
        .set_component(
            id,
            "transform",
            toml::from_str("position = [0.75, 0, 5.0]\nrotation = [0, 40, 0]").unwrap(),
        )
        .unwrap();
    let moved = gpu.frame(&mut renderer, &world, false);
    assert!(differing(&before, &moved) > 0, "the frame shows the move");
    let alone = gpu.frame(&mut renderer, &world, true);
    assert_eq!(
        differing(&moved, &alone),
        0,
        "the moved copy draws where it does alone"
    );
}

/// Blockout (#1833): a yard of crates, each a `bounds` box of one size and
/// no material of its own, on a ground slab under a sun; one crate of
/// another size (another mesh) and one painted (another material).
fn crate_yard() -> FlintWorld {
    let mut world = FlintWorld::new();
    let box_at = |x: f64, z: f64, half: f64, extra: &str| {
        format!(
            "[transform]\nposition = [{x}, {half}, {z}]\n[bounds]\nmin = [-{half}, -{half}, -{half}]\nmax = [{half}, {half}, {half}]\n{extra}"
        )
    };
    for i in 0..4 {
        for j in 0..4 {
            let (x, z) = (i as f64 * 1.6 - 2.4, j as f64 * 1.6 - 2.4);
            spawn(
                &mut world,
                &format!("crate_{i}_{j}"),
                &box_at(x, z, 0.4, ""),
            );
        }
    }
    spawn(&mut world, "big_crate", &box_at(4.0, 1.0, 0.7, ""));
    spawn(
        &mut world,
        "painted_crate",
        &box_at(1.0, 4.0, 0.4, "[material]\ncolor = [0.8, 0.3, 0.2, 1.0]"),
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

#[test]
fn blockout_boxes_of_one_size_and_material_are_one_batch_and_the_frame_each_alone_draws() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let world = crate_yard();

    let batched = gpu.frame(&mut renderer, &world, false);
    let stats = renderer.collect_stats();
    // The 16 crates are one batch; the big one, the painted one and the
    // ground each have a mesh or a material of their own and draw alone
    assert_eq!(stats.instanced_batches, 1, "{stats:?}");
    assert_eq!(stats.instanced_copies, 16, "{stats:?}");
    let alone = gpu.frame(&mut renderer, &world, true);
    let per_entity = renderer.collect_stats();
    assert_eq!(per_entity.instanced_batches, 0);
    assert_eq!(
        stats.draw_calls + 15,
        per_entity.draw_calls,
        "a batch is one draw where its copies were 16"
    );
    assert!(
        per_entity.shadow_draw_calls > stats.shadow_draw_calls,
        "the shadow views draw the batch once each: {} against {}",
        stats.shadow_draw_calls,
        per_entity.shadow_draw_calls
    );
    let lit = batched.chunks(4).filter(|p| p[..3] != batched[..3]).count();
    assert!(lit > 500, "the yard is in the picture ({lit} pixels)");
    assert_eq!(
        differing(&batched, &alone),
        0,
        "the batched frame is the per-entity frame, pixel for pixel"
    );
}

/// What a frame's renderer is set to besides the world: the selection (an
/// entity drawn alone) and the draw-distance scale (a faded copy's band).
#[derive(Clone, Copy)]
struct Setup {
    selected: Option<flint_core::EntityId>,
    draw_distance_scale: f32,
}

impl Gpu {
    /// A frame on `renderer` under `setup`, with whether it kept the
    /// batches of the frame before, and the same frame from a new
    /// renderer, which has nothing to keep.
    fn kept_and_fresh(
        &self,
        renderer: &mut SceneRenderer,
        world: &FlintWorld,
        setup: Setup,
    ) -> (Vec<u8>, bool, Vec<u8>) {
        let set = |r: &mut SceneRenderer| {
            r.set_selected_entity(setup.selected);
            r.set_lod_settings(flint_render::LodSettings {
                draw_distance_scale: setup.draw_distance_scale,
                ..r.lod_settings()
            });
        };
        set(renderer);
        let frame = self.frame(renderer, world, false);
        let kept = renderer.collect_stats().instanced_kept;
        let mut fresh = self.renderer();
        set(&mut fresh);
        let first = self.frame(&mut fresh, world, false);
        assert!(!fresh.collect_stats().instanced_kept);
        (frame, kept, first)
    }
}

/// #1967: a frame whose batchable items are the last frame's, each where it
/// was, keeps the batches and reads only the copies' matrices; one where an
/// item came, went, changed its material, was drawn alone or took another
/// band groups again. Every frame is a new renderer's first, byte for byte.
#[test]
fn the_batches_are_kept_while_no_copy_joins_or_leaves_and_every_frame_is_a_fresh_ones() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let mut world = grove();
    // Two copies that dither away from 12 m (a batch of their own)
    for (n, x) in [(0, 2.0), (1, 3.0)] {
        spawn(
            &mut world,
            &format!("faded_{n}"),
            &post_at(x, 3.5, 0.0, "[lod]\ndraw_distance = 30.0\nfade = 18.0"),
        );
    }
    let mut setup = Setup {
        selected: None,
        draw_distance_scale: 1.0,
    };
    let mut step = |world: &FlintWorld, setup: Setup, keeps: bool, what: &str| {
        let (frame, kept, fresh) = gpu.kept_and_fresh(&mut renderer, world, setup);
        assert_eq!(kept, keeps, "{what}: kept the batches");
        assert_eq!(
            differing(&frame, &fresh),
            0,
            "{what}: the frame is a new renderer's"
        );
        frame
    };

    let first = step(&world, setup, false, "the first frame");
    let lit = first.chunks(4).filter(|p| p[..3] != first[..3]).count();
    assert!(lit > 500, "the grove is in the picture ({lit} pixels)");
    let still = step(&world, setup, true, "a still frame");
    assert_eq!(differing(&first, &still), 0);

    // A copy that moves keeps its place in its batch, and is drawn where
    // it went
    let mover = world.get_id("post_2_2").unwrap();
    world
        .set_component(
            mover,
            "transform",
            toml::from_str("position = [0.75, 0, 5.0]\nrotation = [0, 40, 0]").unwrap(),
        )
        .unwrap();
    let moved = step(&world, setup, true, "a copy moved");
    assert!(differing(&still, &moved) > 0, "the frame shows the move");

    // One gone, then one new: each groups again, and the frame after keeps
    let gone = world.get_id("post_0_0").unwrap();
    world.despawn(gone).unwrap();
    step(&world, setup, false, "a copy despawned");
    step(&world, setup, true, "the frame after a despawn");
    spawn(&mut world, "newcomer", &post_at(3.5, 0.5, 30.0, ""));
    step(&world, setup, false, "a copy spawned");
    step(&world, setup, true, "the frame after a spawn");

    // A copy painted another colour has another material: its own draw
    let painted = world.get_id("post_4_4").unwrap();
    world
        .set_component(
            painted,
            "material",
            toml::from_str("color = [0.9, 0.2, 0.2, 1.0]").unwrap(),
        )
        .unwrap();
    step(&world, setup, false, "a copy's material changed");
    step(&world, setup, true, "the frame after it");

    // Selected, a copy draws alone; let go, it joins again
    setup.selected = world.get_id("post_1_3");
    step(&world, setup, false, "a copy selected");
    step(&world, setup, true, "still selected");
    setup.selected = None;
    step(&world, setup, false, "the selection let go");

    // Another draw-distance scale writes the faded copies' bands again
    setup.draw_distance_scale = 0.8;
    step(&world, setup, false, "another draw-distance scale");
    step(&world, setup, true, "the same scale again");
}

#[test]
fn a_described_frame_names_the_batched_pipeline() {
    let gpu = gpu_or_skip!();
    let mut renderer = gpu.renderer();
    let world = grove();
    renderer.describe_next_frame();
    gpu.frame(&mut renderer, &world, false);
    let d: FrameDescription = renderer
        .describe_frame(Some(&world), &FrameHost::default())
        .expect("the frame was described");
    let text = serde_json::to_string(&d).unwrap();
    assert!(text.contains("pbr instanced"), "the scene's batched draws");
    assert!(
        text.contains("shadow instanced"),
        "the cascades' batched draws"
    );
    // The tinted post has a material of its own: it draws alone
    assert!(
        text.contains("\"pbr\""),
        "a copy alone keeps the plain pipeline"
    );
}
