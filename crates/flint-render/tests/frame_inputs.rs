//! The host protocol (ADR 0118 decision 5, #739): `bind_scene` once a scene,
//! `prepare` once a frame. A host that leaves a frame input at its default
//! gets the feature off, never the last frame's value; a scene bound loads
//! its terrain and masks it when it is styled, and forgets the last scene's.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_core::field_frame::BoilFrame;
use flint_core::world_line::WorldLine;
use flint_ecs::FlintWorld;
use flint_render::{Camera, FrameInputs, RendererConfig, SceneBinding, SceneRenderer};
use std::path::PathBuf;

/// The kernel's styles and ASCII, the per-entity style these tests draw
/// the mask with, the ascii package's since #1982, as a host that lists
/// the package registers it.
fn ascii_styles() -> flint_render::stylize::StyleRegistry {
    let mut styles = flint_render::stylize::StyleRegistry::new();
    styles
        .register_from(flint_ascii::PACKAGE_NAME, &flint_ascii::STYLE)
        .unwrap();
    styles
}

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
        device: &shared.device,
        queue: &shared.queue,
        _lease: lease,
    })
}

impl Gpu {
    /// A renderer with the terrain package's feature (#1740), which draws
    /// the terrain the package's binder builds, as every host's does.
    fn renderer(&self) -> SceneRenderer {
        SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig {
                features: vec![Box::new(flint_terrain::render::TerrainFeature::new())],
                styles: Some(ascii_styles()),
                ..Default::default()
            },
        )
    }

    /// A renderer with the sprite package's feature, which reads a scene's
    /// sprites and their 2D UI (#1665), as a host gives it one.
    fn renderer_with_sprites(&self) -> SceneRenderer {
        SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig {
                features: vec![Box::new(flint_sprite::SpriteFeature::new())],
                ..Default::default()
            },
        )
    }

    /// One frame of `world` with `inputs`, as every host draws it:
    /// `prepare`, then the frame, read back.
    fn frame(
        &self,
        renderer: &mut SceneRenderer,
        world: &FlintWorld,
        inputs: &FrameInputs,
    ) -> Vec<u8> {
        renderer.prepare(self.device, self.queue, world, inputs);
        renderer.render_to(
            self.device,
            self.queue,
            &self.depth_view,
            &Camera::default(),
            &self.color_view,
        );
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

fn vec3(v: [f64; 3]) -> toml::Value {
    toml::Value::Array(v.iter().map(|&x| x.into()).collect())
}

/// A box `half` metres each way at the origin.
fn boxed(world: &mut FlintWorld, name: &str, half: f64) {
    let id = world.spawn(name).unwrap();
    let mut transform = toml::Table::new();
    transform.insert("position".into(), vec3([0.0, 0.0, 0.0]));
    world
        .set_component(id, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-half, -half, -half]));
    bounds.insert("max".into(), vec3([half, half, half]));
    world.set_component(id, "bounds", bounds.into()).unwrap();
}

/// The fixture scene whose folder the terrain's heightmap is found from.
fn fixture_scene() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/scenes/terrain_grass.scene.toml")
}

/// A world with one heightmap terrain, 80 m square around the origin,
/// just below it.
fn terrain_world() -> (FlintWorld, flint_core::EntityId) {
    let mut world = FlintWorld::new();
    let ground = world.spawn("ground").unwrap();
    let mut transform = toml::Table::new();
    transform.insert("position".into(), vec3([-40.0, -1.0, -40.0]));
    world
        .set_component(ground, "transform", transform.into())
        .unwrap();
    let mut terrain = toml::Table::new();
    // The path the fixture scene names (its own copy since #984)
    terrain.insert("heightmap".into(), "./terrain/heightmap.png".into());
    terrain.insert("width".into(), 80.0.into());
    terrain.insert("depth".into(), 80.0.into());
    terrain.insert("height_scale".into(), 1.0.into());
    terrain.insert("chunk_resolution".into(), 64.into());
    world
        .set_component(ground, "terrain", terrain.into())
        .unwrap();
    (world, ground)
}

/// #739: binding a scene loads its terrain and names it for the style mask,
/// a step each host took by hand before (and the viewer never). Binding the
/// next scene forgets it.
#[test]
fn a_bound_scene_draws_its_terrain_masked_and_the_next_forgets_it() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::entity_style::set_entity_style;
    let (mut world, ground) = terrain_world();
    let binding = SceneBinding::over(
        flint_core::project::AssetScope::for_scene(&fixture_scene()),
        &ascii_styles(),
    );
    let mut renderer = gpu.renderer();
    // The terrain package builds the terrain after the bind (#1615), as
    // every host does
    let mut bound = renderer.bind_scene(gpu.device, gpu.queue, &world, &binding);
    let terrain = flint_terrain::scene::bind_terrain(
        &mut renderer,
        gpu.device,
        gpu.queue,
        &mut world,
        &mut bound,
        None,
    )
    .into_iter()
    .next()
    .expect("the scene's terrain loaded");
    assert_eq!(terrain.entity, ground);
    assert_eq!(terrain.heightmap_size, (257, 257));
    let plain = gpu.frame(&mut renderer, &world, &FrameInputs::default());

    set_entity_style(&mut world, &ascii_styles(), ground, "ascii").unwrap();
    let styled = gpu.frame(&mut renderer, &world, &FrameInputs::default());
    // The bottom rows are all ground: glyphs there, since the binding named
    // the terrain's entity for the mask
    let bottom = (SIZE as usize - 8) * SIZE as usize * 4;
    assert_ne!(
        styled[bottom..],
        plain[bottom..],
        "the bound terrain took no style"
    );

    // The next scene has no terrain: nothing of this one's is drawn
    let mut empty = FlintWorld::new();
    let mut bound = renderer.bind_scene(gpu.device, gpu.queue, &empty, &binding);
    let terrain = flint_terrain::scene::bind_terrain(
        &mut renderer,
        gpu.device,
        gpu.queue,
        &mut empty,
        &mut bound,
        None,
    );
    assert!(terrain.is_empty());
    let after = gpu.frame(&mut renderer, &empty, &FrameInputs::default());
    let mut fresh = gpu.renderer();
    fresh.bind_scene(gpu.device, gpu.queue, &empty, &binding);
    assert_eq!(
        after,
        gpu.frame(&mut fresh, &empty, &FrameInputs::default()),
        "the last scene's terrain is still drawn"
    );
}

/// #1889: a terrain streamed in draws nothing while its chunks are staged
/// a share at a time, then, committed, the pixels the scene's bind draws of
/// it; removed, the frame is the empty scene's again.
#[test]
fn a_staged_terrain_draws_once_committed_as_the_bind_draws_it_and_goes_when_removed() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_terrain::render::{TerrainFeature, TerrainSplat};
    let (mut world, ground) = terrain_world();
    let binding = SceneBinding::for_scene(&fixture_scene());

    // What the bind draws of it
    let mut bound_renderer = gpu.renderer();
    let mut bound = bound_renderer.bind_scene(gpu.device, gpu.queue, &world, &binding);
    flint_terrain::scene::bind_terrain(
        &mut bound_renderer,
        gpu.device,
        gpu.queue,
        &mut world,
        &mut bound,
        None,
    );
    let bound_frame = gpu.frame(&mut bound_renderer, &world, &FrameInputs::default());

    // The same terrain, its work done as a streamed tile's, into a renderer
    // whose bind built nothing of it
    let mut renderer = gpu.renderer();
    let mut empty = FlintWorld::new();
    renderer.bind_scene(gpu.device, gpu.queue, &empty, &binding);
    let empty_frame = gpu.frame(&mut renderer, &empty, &FrameInputs::default());
    let scene_dir = fixture_scene().parent().unwrap().to_path_buf();
    let mut bake = flint_terrain::stream::TileWork::run(flint_terrain::stream::TileOrder {
        entity: ground,
        name: "ground".into(),
        component: world.get_component(ground, "terrain").unwrap().clone(),
        position: [-40.0, -1.0, -40.0],
        project: flint_core::project::Project::for_scene(&fixture_scene()),
        scene_dir: scene_dir.clone(),
    })
    .expect("the terrain's work");
    let scope = renderer.asset_scope();
    let config = bake.made.config.clone();
    let count = bake.terrain.chunks.len();
    let transform = flint_core::Transform {
        position: flint_core::Vec3::new(-40.0, -1.0, -40.0),
        ..Default::default()
    };
    let feature = renderer.feature_mut::<TerrainFeature>().unwrap();
    assert!(feature.stage(
        gpu.device,
        gpu.queue,
        &scope,
        ground,
        &bake.terrain.chunks,
        0,
        config.lod_distance,
        config.texture_tile,
        config.metallic,
        config.roughness,
        TerrainSplat::None,
        &config.layer_textures,
        &config.layer_surfaces,
        &scene_dir,
    ));
    // One chunk a call, whatever the budget, until all are up
    let mut next = 0;
    let mut calls = 0;
    while next < count {
        next = feature.stage_chunks(
            gpu.device,
            ground,
            &mut bake.terrain.chunks,
            bake.levels.as_deref_mut(),
            &transform,
            next,
            Some(0.0),
            &mut |_, _| {},
        );
        calls += 1;
    }
    assert_eq!(calls, count);
    // Each chunk's vertices freed once up
    assert!(bake.terrain.chunks.iter().all(|c| c.positions.is_empty()));
    assert!(!feature.has(ground));
    assert_eq!(
        gpu.frame(&mut renderer, &empty, &FrameInputs::default()),
        empty_frame,
        "a staged terrain is drawn before it is committed"
    );

    let feature = renderer.feature_mut::<TerrainFeature>().unwrap();
    assert!(feature.commit(ground));
    assert!(feature.has(ground));
    assert!(
        gpu.frame(&mut renderer, &world, &FrameInputs::default()) == bound_frame,
        "the streamed terrain draws other pixels than the bind's"
    );

    let feature = renderer.feature_mut::<TerrainFeature>().unwrap();
    assert!(feature.remove(ground));
    assert!(!feature.remove(ground));
    empty = FlintWorld::new();
    assert_eq!(
        gpu.frame(&mut renderer, &empty, &FrameInputs::default()),
        empty_frame,
        "a removed terrain is still drawn"
    );
}

/// #1893: a streamed tile's stand-in draws while the tile isn't in; once the
/// tile commits only the tile draws (the bind's pixels, to the byte), and
/// once it is removed the stand-in draws again.
#[test]
fn a_stand_in_draws_until_its_tile_is_in_and_again_once_it_goes() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_terrain::render::{TerrainFeature, TerrainSplat};
    let (mut world, ground) = terrain_world();
    let binding = SceneBinding::for_scene(&fixture_scene());

    let mut bound_renderer = gpu.renderer();
    let mut bound = bound_renderer.bind_scene(gpu.device, gpu.queue, &world, &binding);
    flint_terrain::scene::bind_terrain(
        &mut bound_renderer,
        gpu.device,
        gpu.queue,
        &mut world,
        &mut bound,
        None,
    );
    let bound_frame = gpu.frame(&mut bound_renderer, &world, &FrameInputs::default());

    let mut renderer = gpu.renderer();
    let empty = FlintWorld::new();
    renderer.bind_scene(gpu.device, gpu.queue, &empty, &binding);
    let empty_frame = gpu.frame(&mut renderer, &empty, &FrameInputs::default());
    let scene_dir = fixture_scene().parent().unwrap().to_path_buf();
    let mut bake = flint_terrain::stream::TileWork::run(flint_terrain::stream::TileOrder {
        entity: ground,
        name: "ground".into(),
        component: world.get_component(ground, "terrain").unwrap().clone(),
        position: [-40.0, -1.0, -40.0],
        project: flint_core::project::Project::for_scene(&fixture_scene()),
        scene_dir: scene_dir.clone(),
    })
    .expect("the terrain's work");
    let scope = renderer.asset_scope();
    let config = bake.made.config.clone();
    let transform = flint_core::Transform {
        position: flint_core::Vec3::new(-40.0, -1.0, -40.0),
        ..Default::default()
    };
    let stand = flint_terrain::stand_in::stand_in(&bake.made.heightmap, &config, None);
    let feature = renderer.feature_mut::<TerrainFeature>().unwrap();
    feature.put_stand_in(
        gpu.device,
        gpu.queue,
        &scope,
        ground,
        &stand,
        &transform,
        config.texture_tile,
        config.metallic,
        config.roughness,
        TerrainSplat::None,
        &config.layer_textures,
        &config.layer_surfaces,
        &scene_dir,
    );
    assert_eq!(
        (feature.stand_in_count(), feature.stand_ins_drawn()),
        (1, 1)
    );
    let stand_frame = gpu.frame(&mut renderer, &empty, &FrameInputs::default());
    assert!(stand_frame != empty_frame, "a stand-in drew nothing");

    // The tile in: its own chunks, the stand-in gone
    let feature = renderer.feature_mut::<TerrainFeature>().unwrap();
    assert!(feature.stage(
        gpu.device,
        gpu.queue,
        &scope,
        ground,
        &bake.terrain.chunks,
        0,
        config.lod_distance,
        config.texture_tile,
        config.metallic,
        config.roughness,
        TerrainSplat::None,
        &config.layer_textures,
        &config.layer_surfaces,
        &scene_dir,
    ));
    let count = bake.terrain.chunks.len();
    let next = feature.stage_chunks(
        gpu.device,
        ground,
        &mut bake.terrain.chunks,
        bake.levels.as_deref_mut(),
        &transform,
        0,
        None,
        &mut |_, _| {},
    );
    assert_eq!(next, count);
    assert_eq!(
        gpu.frame(&mut renderer, &empty, &FrameInputs::default()),
        stand_frame,
        "a staged tile hid its stand-in before it was in"
    );
    let feature = renderer.feature_mut::<TerrainFeature>().unwrap();
    assert!(feature.commit(ground));
    assert_eq!(feature.stand_ins_drawn(), 0);
    assert!(
        gpu.frame(&mut renderer, &world, &FrameInputs::default()) == bound_frame,
        "with its tile in, a stand-in still drew"
    );

    // Gone again: the stand-in again
    let feature = renderer.feature_mut::<TerrainFeature>().unwrap();
    assert!(feature.remove(ground));
    assert_eq!(feature.stand_ins_drawn(), 1);
    assert_eq!(
        gpu.frame(&mut renderer, &empty, &FrameInputs::default()),
        stand_frame,
        "a tile streamed out left no stand-in"
    );
}

/// #802: the renderer reads materials, the sprite package's feature sprites
/// and their 2D UI (#1665), and the terrain package the terrain (#1615),
/// through the typed view, so a wrong
/// type or an unknown choice is reported once by entity, component and field,
/// however many frames read it.
#[test]
fn a_mistake_in_a_sprite_its_ui_a_material_or_the_terrain_is_said_once() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let (mut world, _) = terrain_world();
    let spawn = |world: &mut FlintWorld, name: &str, text: &str| {
        let id = world.spawn(name).unwrap();
        let table: toml::Table = toml::from_str(text).unwrap();
        for (component, data) in table {
            world.set_component(id, &component, data).unwrap();
        }
    };
    let ground = world.get_id("ground").unwrap();
    world
        .set_field(ground, "terrain", "texture_tile", "lots".into())
        .unwrap();
    spawn(
        &mut world,
        "coin",
        "[transform]\nposition = [0, 0, 0]\n[sprite]\nmode = \"sprit2d\"\nwidth = \"wide\"",
    );
    spawn(
        &mut world,
        "score",
        "[transform]\nposition = [0, 0, 0]\n[ui_text]\nfont = \"builtin\"\ntext = \"42\"\n\
         align = \"centre\"\n[screen_anchor]\nanchor = \"top_left\"",
    );
    spawn(
        &mut world,
        "crate",
        "[transform]\nposition = [0, 0, 0]\n[bounds]\nmin = [-1, -1, -1]\nmax = [1, 1, 1]\n\
         [material]\nblend_mode = \"add\"\ncast_shadows = \"no\"",
    );

    let binding = SceneBinding::for_scene(&fixture_scene());
    let mut renderer = gpu.renderer_with_sprites();
    let mut bound = renderer.bind_scene(gpu.device, gpu.queue, &world, &binding);
    flint_terrain::scene::bind_terrain(
        &mut renderer,
        gpu.device,
        gpu.queue,
        &mut world,
        &mut bound,
        None,
    );
    for _ in 0..3 {
        gpu.frame(&mut renderer, &world, &FrameInputs::default());
    }

    let mut said: Vec<String> = world
        .read_reports()
        .snapshot()
        .iter()
        .map(|d| d.one_line())
        .collect();
    said.sort();
    assert_eq!(
        said,
        [
            "error[bad-enum-value] entity 'coin' sprite.mode: \"sprit2d\" is not a value of \
             `mode` (did you mean `sprite2d`? allowed values: billboard, sprite2d; the default \
             \"billboard\" is used)",
            "error[bad-enum-value] entity 'crate' material.blend_mode: \"add\" is not a value \
             of `blend_mode` (allowed values: alpha, additive, multiply; the default \"alpha\" \
             is used)",
            "error[bad-enum-value] entity 'score' screen_anchor.anchor: \"top_left\" is not a \
             value of `anchor` (did you mean `top-left`? allowed values: top-left, top-center, \
             top-right, center-left, center, center-right, bottom-left, bottom-center, \
             bottom-right; the default \"center\" is used)",
            "error[bad-enum-value] entity 'score' ui_text.align: \"centre\" is not a value of \
             `align` (did you mean `center`? allowed values: left, center, right; the default \
             \"left\" is used)",
            "error[bad-type] entity 'coin' sprite.width: expected a number, got string \"wide\" \
             (the default 1 is used)",
            "error[bad-type] entity 'crate' material.cast_shadows: expected true or false, got \
             string \"no\" (read as if it were not set)",
            "error[bad-type] entity 'ground' terrain.texture_tile: expected a number, got \
             string \"lots\" (the default 16 is used)",
        ]
    );
}

/// #751: a placeholder box takes its colour from its archetype's schema,
/// `[archetype.<name>.visual]`, which the binding hands over; the renderer
/// knows no archetype by name, so a binding without the schemas draws it
/// grey, and the next scene's binding replaces the last one's colours.
#[test]
fn a_games_archetype_colours_its_box_from_its_schema() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut schemas = flint_schema::SchemaRegistry::new();
    schemas
        .load_archetype_string(
            "[archetype.crate]\ncomponents = [\"transform\", \"bounds\"]\n\n\
             [archetype.crate.visual]\ncolor = [0.9, 0.1, 0.1]\n",
        )
        .unwrap();
    let mut world = FlintWorld::new();
    world.spawn_archetype("box", "crate", &schemas).unwrap();
    let id = world.get_id("box").unwrap();
    let mut transform = toml::Table::new();
    transform.insert("position".into(), vec3([0.0, 0.0, 0.0]));
    world
        .set_component(id, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-2.0, -2.0, -2.0]));
    bounds.insert("max".into(), vec3([2.0, 2.0, 2.0]));
    world.set_component(id, "bounds", bounds.into()).unwrap();

    let centre = |pixels: &[u8]| {
        let at = ((SIZE / 2) * SIZE + SIZE / 2) as usize * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    };
    let plain = SceneBinding::for_scene(&fixture_scene());
    let coloured = plain.clone().with_archetypes(&schemas);

    let mut renderer = gpu.renderer();
    renderer.bind_scene(gpu.device, gpu.queue, &world, &coloured);
    let [r, g, b] = centre(&gpu.frame(&mut renderer, &world, &FrameInputs::default()));
    assert!(
        r > 2 * g.max(b) && r > 64,
        "the crate is not the schema's red: {:?}",
        [r, g, b]
    );

    // Bound again without the schemas: grey, as any archetype with no visual
    renderer.bind_scene(gpu.device, gpu.queue, &world, &plain);
    let grey = centre(&gpu.frame(&mut renderer, &world, &FrameInputs::default()));
    let spread = grey.iter().max().unwrap() - grey.iter().min().unwrap();
    assert!(
        spread <= 8 && grey[0] > 32,
        "the last binding's colour outlived it: {grey:?}"
    );
}

/// #739: what a frame's inputs leave at the default is off that frame,
/// whatever an earlier frame set: no host can leave a stale world line or
/// boil behind by not setting it.
#[test]
fn a_frame_input_left_at_its_default_is_off() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut world = FlintWorld::new();
    boxed(&mut world, "cube", 1.0);
    let lines = [WorldLine {
        a: [-6.0, 0.0, 6.0],
        b: [6.0, 0.0, -6.0],
        color: [1.0, 0.1, 0.1, 1.0],
        thickness: 6.0,
    }];
    let boil = BoilFrame {
        seed: 7,
        amount: 0.5,
        step: 0.25,
    };

    let mut fresh = gpu.renderer();
    let bare = gpu.frame(&mut fresh, &world, &FrameInputs::default());

    let mut renderer = gpu.renderer();
    let with_line = gpu.frame(
        &mut renderer,
        &world,
        &FrameInputs {
            world_lines: &lines,
            boil,
            ..Default::default()
        },
    );
    assert_ne!(with_line, bare, "the world line drew nothing");
    assert_eq!(renderer.post_process_config().boil, boil);

    let next = gpu.frame(&mut renderer, &world, &FrameInputs::default());
    assert_eq!(next, bare, "a world line outlived the frame that drew it");
    assert_eq!(
        renderer.post_process_config().boil,
        BoilFrame::default(),
        "the boil outlived its frame"
    );
}

/// The frame's boil is drawn whatever config a host sets after `prepare`
/// (a look, a panel's edit), as the player's did when it set the boil last.
#[test]
fn the_prepared_boil_survives_a_config_set_after_it() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let world = FlintWorld::new();
    let boil = BoilFrame {
        seed: 3,
        amount: 1.0,
        step: 0.5,
    };
    let mut renderer = gpu.renderer();
    renderer.prepare(
        gpu.device,
        gpu.queue,
        &world,
        &FrameInputs {
            boil,
            ..Default::default()
        },
    );
    // A look arrives with a fresh config, which carries no boil
    renderer.set_post_process_config(flint_render::PostProcessConfig::default());
    renderer.render_to(
        gpu.device,
        gpu.queue,
        &gpu.depth_view,
        &Camera::default(),
        &gpu.color_view,
    );
    assert_eq!(renderer.effective_post_process_config().boil, boil);
}
