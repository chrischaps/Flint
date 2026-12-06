//! The viewer's share of a scene goes through the same binding as the
//! player's and `flint render`'s (#739). Before it, `flint edit` loaded no
//! terrain (so a styled hillside wasn't there at all) and read no
//! `[environment]`.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

use super::*;

const SIZE: u32 = 96;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// One device for this test binary's GPU tests (#598: a device a test
/// would hang the binary on some drivers).
pub(super) fn gpu() -> Option<&'static (wgpu::Device, wgpu::Queue)> {
    static GPU: std::sync::OnceLock<Option<(wgpu::Device, wgpu::Queue)>> =
        std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        pollster::block_on(async {
            let instance = flint_render::gpu_select::instance();
            let adapter = flint_render::gpu_select::request_adapter(&instance, None).await?;
            adapter
                .request_device(&wgpu::DeviceDescriptor::default())
                .await
                .ok()
        })
    })
    .as_ref()
}

/// The fixture scene as `run` reads it: schemas, world, the scene's own
/// tables.
fn viewer_state(scene: &str) -> ViewerState {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/scenes")
        .join(scene);
    let scene_path = path.to_string_lossy().into_owned();
    let (registry, constraint_registry, _) = load_schemas(&scene_path, &[]).unwrap();
    let (world, scene_file) = load_scene(&scene_path, &registry).unwrap();
    ViewerState {
        world,
        registry,
        constraint_registry,
        scene_path: scene_path.clone(),
        needs_reload: false,
        scene_doc: None,
        scene_post: scene_file.post_process.clone(),
        wooze: field_of(&scene_file),
        scene_camera: scene_file.camera.clone(),
        environment: scene_file.environment.clone(),
    }
}

/// The test run's points (`app::run_points`): ASCII's style and looks, the
/// ascii package's since #1982, as the CLI's points hand the viewer a
/// package's, so the commit and terrain-mask tests draw it and a reload
/// keeps it.
pub(super) fn run_points() -> flint_package::cli::Points {
    let mut styles = flint_package::styles::PackageStyles::default();
    styles.add(flint_ascii::PACKAGE_NAME, &flint_ascii::STYLE);
    for (name, text) in flint_ascii::LOOKS {
        styles.add_look(flint_ascii::PACKAGE_NAME, name, text);
    }
    let mut points = flint_package::cli::Points::new();
    points.insert(styles);
    points
}

/// The renderer the viewer makes, its scene staged as the viewer stages it:
/// with the terrain package's render feature (#1740), as the editors' host
/// makes it from the CLI's points (`Gpu::scene_renderer`).
fn staged(
    state: &mut ViewerState,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (SceneRenderer, Option<flint_package::bind::SceneGround>) {
    let config = RendererConfig {
        features: vec![Box::new(flint_terrain::render::TerrainFeature::new())],
        ..Default::default()
    };
    let mut renderer = SceneRenderer::new_headless(device, queue, FORMAT, SIZE, SIZE, config);
    let config = ModelLoadConfig::from_scene_path(&state.scene_path);
    let binding = scene_binding(&state.scene_path);
    let (_, terrain) = stage_scene(
        &mut renderer,
        device,
        queue,
        state,
        binding,
        &config,
        &terrain_binder(),
        None,
    );
    (renderer, terrain)
}

/// The terrain package's binder, as the CLI hands the viewer its packages'
/// (#1623).
fn terrain_binder() -> flint_package::bind::SceneBinders {
    flint_package::bind::SceneBinders(vec![("terrain", flint_terrain::player::bind)], Vec::new())
}

fn gpu_renderer(device: &wgpu::Device, queue: &wgpu::Queue) -> SceneRenderer {
    SceneRenderer::new_headless(device, queue, FORMAT, SIZE, SIZE, RendererConfig::default())
}

/// Draw the frame the viewer would, and read it back.
fn frame(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &FlintWorld,
    camera: &Camera,
) -> Vec<u8> {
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
    renderer.prepare(device, queue, world, &FrameInputs::default());
    renderer.render_to(
        device,
        queue,
        &depth.create_view(&Default::default()),
        camera,
        &color.create_view(&Default::default()),
    );
    let row = (SIZE * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * SIZE) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        color.as_image_copy(),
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
    queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    let _ = flint_render::wait_for_gpu(device);
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped buffer range");
    (0..SIZE as usize)
        .flat_map(|y| data[y * row as usize..][..SIZE as usize * 4].to_vec())
        .collect()
}

/// The fixture's authored framing, as the viewer seeds its orbit camera.
fn scene_camera(state: &ViewerState) -> Camera {
    let mut camera = Camera::new();
    camera.aspect = 1.0;
    if let Some(def) = &state.scene_camera {
        if let Some(p) = def.position {
            camera.position = flint_core::Vec3::new(p[0], p[1], p[2]);
        }
        if let Some(t) = def.target {
            camera.target = flint_core::Vec3::new(t[0], t[1], t[2]);
        }
        if let Some(fov) = def.fov {
            camera.fov = fov;
        }
    }
    camera
}

/// #739: `flint edit` of a scene with a styled heightmap terrain draws the
/// terrain, and its chunks are in the style mask (#310).
#[test]
fn the_viewer_draws_a_scenes_terrain_in_the_style_mask() {
    let Some((device, queue)) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut state =
        viewer_state("../../../packages/terrain/goldens/scenes/style_terrain.scene.toml");
    let (mut renderer, terrain) = staged(&mut state, device, queue);
    let terrain = terrain.expect("the viewer loaded the scene's terrain");
    let terrain = terrain.first();
    assert_eq!(state.world.get_name(terrain.entity), Some("ground"));
    let feature = renderer.feature::<flint_terrain::render::TerrainFeature>();
    assert_eq!(feature.map(|t| t.total_chunks()), Some(16));

    // Drawn and in the mask: its rows change when its style goes, as only a
    // masked entity's do (with no terrain, both frames show sky there)
    let camera = scene_camera(&state);
    if let Some(def) = &state.scene_post {
        renderer.set_post_process_config(post_process_config_from_def(def, renderer.styles()));
    }
    let styled = frame(&mut renderer, device, queue, &state.world, &camera);
    assert!(renderer.styled_entities().contains_key(&terrain.entity));
    assert!(flint_render::entity_style::clear_entity_style(
        &mut state.world,
        renderer.styles(),
        terrain.entity
    ));
    let plain = frame(&mut renderer, device, queue, &state.world, &camera);
    assert!(!renderer.styled_entities().contains_key(&terrain.entity));
    let bottom = (SIZE as usize - 8) * SIZE as usize * 4;
    assert_ne!(
        styled[bottom..],
        plain[bottom..],
        "the terrain's style changed nothing at the bottom of the frame"
    );
}

/// #739: the viewer sets a scene's `[environment]`: a scene with
/// `default_lights = false` is lit by its ambient alone, as in the player.
#[test]
fn the_viewer_sets_the_scenes_environment() {
    let Some((device, queue)) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut state =
        viewer_state("../../../packages/terrain/goldens/scenes/style_terrain.scene.toml");
    let (renderer, _) = staged(&mut state, device, queue);
    let built_in = gpu_renderer(device, queue).lighting_levers();
    assert_eq!(
        renderer.lighting_levers(),
        built_in,
        "the fixture has no [environment]"
    );

    let mut environment: flint_scene::EnvironmentDef =
        toml::from_str("ambient_sky = [0.9, 0.2, 0.1]\noren_nayar = 0.5").unwrap();
    environment.diffuse_wrap = Some(0.3);
    state.environment = Some(environment);
    let (renderer, _) = staged(&mut state, device, queue);
    let levers = renderer.lighting_levers();
    assert_eq!(levers.ambient_sky, [0.9, 0.2, 0.1]);
    assert_eq!(levers.oren_nayar, 0.5);
    assert_eq!(levers.diffuse_wrap, 0.3);
}

/// #1736 (ADR 0141 section 11): `flint edit` draws a render feature the
/// run's packages registered, with no viewer code naming it. The points a
/// package's CLI part fills (here flint-render's test swatch, a magenta
/// square over the origin) make the viewer's renderer through the editors'
/// host (`Gpu::scene_renderer`, #1785), as `run` does; without them the
/// frame has none.
#[test]
fn the_viewer_draws_a_render_feature_its_packages_registered() {
    let Some((device, queue)) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut registered = flint_package::cli::Points::new();
    flint_package::render::RenderFeatures::add_to(
        &mut registered,
        "swatch",
        flint_render::feature_swatch::swatch,
    );
    let none = flint_package::cli::Points::new();
    let mut magenta = Vec::new();
    let mut rows = Vec::new();
    for points in [&registered, &none] {
        let mut state = viewer_state("pbr_test.scene.toml");
        let host = crate::host::Gpu {
            device: device.clone(),
            queue: queue.clone(),
            format: FORMAT,
            width: SIZE,
            height: SIZE,
        };
        let mut renderer = host.scene_renderer_with(renderer_config(false), points, None);
        let config = ModelLoadConfig::from_scene_path(&state.scene_path);
        let binding = scene_binding(&state.scene_path);
        stage_scene(
            &mut renderer,
            device,
            queue,
            &mut state,
            binding,
            &config,
            &terrain_binder(),
            None,
        );
        let mut camera = Camera::new();
        camera.aspect = 1.0;
        let pixels = frame(&mut renderer, device, queue, &state.world, &camera);
        magenta.push(flint_render::feature_swatch::magenta_pixels(&pixels));
        // F4 draws a section a feature from its knobs, and a hand's edit
        // reaches the feature at the next sync
        let mut panel = flint_widgets::RenderDebugPanel::new(false);
        panel.sync_features(&mut renderer);
        rows.push(panel.feature_sections());
        if panel.edit_feature_knob(
            "swatch",
            "shown",
            flint_render::feature::KnobValue::Bool(false),
        ) {
            panel.sync_features(&mut renderer);
            let hidden = frame(&mut renderer, device, queue, &state.world, &camera);
            magenta.push(flint_render::feature_swatch::magenta_pixels(&hidden));
        }
    }
    assert_eq!(
        magenta.len(),
        3,
        "the knob edit ran with the swatch alone: {magenta:?}"
    );
    assert!(
        magenta[0] > 100 && magenta[1] == 0 && magenta[2] == 0,
        "magenta pixels with the swatch, with it switched off in F4, and without it: {magenta:?}"
    );
    assert_eq!(rows[0], [("swatch", vec!["Shown"])]);
    assert!(rows[1].is_empty());
}

/// The Sweep Garden's six `spline_mesh` entities, each swept along `loop`.
const SWEPT: [&str; 6] = ["path", "kerb_left", "kerb_right", "rail", "gutter", "beam"];

/// The model an entity draws, if any.
fn model_asset(world: &FlintWorld, name: &str) -> Option<String> {
    let id = world.get_id(name)?;
    world
        .view(id, comp::MODEL)
        .opt_str("asset")
        .map(String::from)
}

/// Pixels (RGBA8) two frames differ in.
fn pixels_apart(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a != b).count()
}

/// #1441: `flint edit` sweeps a scene's `spline_mesh`es at load, as the
/// player and `flint render` do. Before, only the lawn drew: no entity had
/// a model, so the track editor showed the centreline of a track it never
/// drew. Each of the six is its own mesh, under its name, and the frame
/// changes where they lie (the same world with them taken out is another
/// picture).
#[test]
fn the_viewer_sweeps_a_scenes_spline_meshes() {
    let Some((device, queue)) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut state = viewer_state("editors/sweep_garden.scene.toml");
    let (mut renderer, _) = staged(&mut state, device, queue);
    for name in SWEPT {
        assert_eq!(
            model_asset(&state.world, name).as_deref(),
            Some(name),
            "{name} draws its swept mesh"
        );
    }
    let camera = scene_camera(&state);
    let swept = frame(&mut renderer, device, queue, &state.world, &camera);
    for name in SWEPT {
        let id = state.world.get_id(name).unwrap();
        state.world.despawn(id).unwrap();
    }
    let lawn = frame(&mut renderer, device, queue, &state.world, &camera);
    let differ = pixels_apart(&swept, &lawn);
    assert!(
        differ > (SIZE * SIZE) as usize / 50,
        "the track covers {differ} pixels of {}",
        SIZE * SIZE
    );
}

/// #1441: the track editor sweeps its spline again from the points it
/// holds, so the road follows a dragged handle before anything is saved:
/// the spline's `spline_data` and the picture both move, every mesh on it
/// is swept again, a chunked mesh's chunks are made anew rather than
/// piled up, and an undo puts the picture back byte for byte.
#[test]
fn a_moved_point_moves_the_swept_track() {
    let Some((device, queue)) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut state = viewer_state("editors/sweep_garden.scene.toml");
    // One mesh in chunks, so a sweep again has chunks to replace
    let path = state.world.get_id("path").unwrap();
    state.world.get_components_mut(path).unwrap().set_field(
        "spline_mesh",
        "chunk_size",
        toml::Value::Integer(8),
    );
    let file_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/scenes/editors/splines/sweep_garden.spline.toml");
    let file = flint_geometry::spline_file::SplineFile::read(&file_path).unwrap();
    let mut editor = SplineEditor::from_config(SplineEditorConfig {
        control_points: crate::spline_editor::ControlPoint::of_file(&file),
        closed: file.closed,
        spacing: file.spacing,
        name: "Sweep Garden".into(),
        file_path: file_path.to_string_lossy().into_owned(),
        entity: "loop".into(),
    });
    assert_eq!(
        editor.spline_file().gap_ranges(),
        file.gap_ranges(),
        "the editor keeps the file's gap"
    );

    let mut renderer = gpu_renderer(device, queue);
    let config = ModelLoadConfig::from_scene_path(&state.scene_path);
    let binding = scene_binding(&state.scene_path);
    let held_file = editor.spline_file();
    stage_scene(
        &mut renderer,
        device,
        queue,
        &mut state,
        binding,
        &config,
        &terrain_binder(),
        Some(flint_render::HeldSpline {
            entity: "loop",
            file: &held_file,
        }),
    );
    let chunks = |world: &FlintWorld| {
        world
            .all_entities()
            .iter()
            .filter(|e| e.name.starts_with("path__chunk_"))
            .count()
    };
    let first_chunks = chunks(&state.world);
    assert!(first_chunks > 1, "the path is in {first_chunks} chunks");
    let samples_x = |world: &FlintWorld| {
        let id = world.get_id("loop").unwrap();
        world
            .get_component(id, "spline_data")
            .and_then(|d| d.get("positions_x").cloned())
    };
    let before_x = samples_x(&state.world);
    let camera = scene_camera(&state);
    let before = frame(&mut renderer, device, queue, &state.world, &camera);

    // The second point, the bend nearest the camera, dragged out and up
    editor.push_undo();
    editor.control_points[1].position[0] += 6.0;
    editor.control_points[1].position[1] += 2.0;
    editor.resample();
    let sweep = |state: &mut ViewerState,
                 renderer: &mut SceneRenderer,
                 file: &flint_geometry::spline_file::SplineFile| {
        flint_render::sweep_held_spline(
            &state.scene_path,
            &mut state.world,
            renderer,
            device,
            queue,
            flint_render::HeldSpline {
                entity: "loop",
                file,
            },
        )
    };
    let swept = sweep(&mut state, &mut renderer, &editor.spline_file());
    assert_eq!(swept.meshes, SWEPT.len(), "every mesh on the loop, again");
    assert_ne!(samples_x(&state.world), before_x, "spline_data follows");
    // The longer path takes another chunk, and each draws its own mesh
    // (a chunk's name is unique, so none could be there twice)
    assert_eq!(
        chunks(&state.world),
        first_chunks + 1,
        "the bend pulled out is longer"
    );
    for e in state.world.all_entities() {
        if e.name.starts_with("path__chunk_") {
            assert_eq!(model_asset(&state.world, &e.name), Some(e.name.clone()));
        }
    }
    let after = frame(&mut renderer, device, queue, &state.world, &camera);
    let moved = pixels_apart(&before, &after);
    assert!(moved > 50, "the track moved {moved} pixels");

    editor.undo();
    sweep(&mut state, &mut renderer, &editor.spline_file());
    assert_eq!(
        chunks(&state.world),
        first_chunks,
        "the chunks are made anew: the one the longer path took is gone"
    );
    let undone = frame(&mut renderer, device, queue, &state.world, &camera);
    assert_eq!(
        pixels_apart(&undone, &before),
        0,
        "undo puts the track back"
    );
}
