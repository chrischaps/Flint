//! Runtime quality settings (FlintKart#55): MSAA, render scale, shadows and
//! post-process changed between frames on a live renderer, toggled over and
//! over, with no validation error and the frame coming back exactly.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_render::{Camera, MsaaResolve, QualitySettings, RendererConfig, SceneRenderer, Vertex};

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

/// The shared device (#598), alongside the other tests holding it. Every
/// frame here is drawn in an error scope, which since wgpu 28 is this
/// thread's alone.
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
                flint_render::gpu_select::skip_without_gpu("no GPU adapter");
                return;
            }
        }
    };
}

/// A flat, double-sided square of half-width `half` at height `y`.
fn square(half: f32, y: f32, color: [f32; 4]) -> (Vec<Vertex>, Vec<u32>) {
    let v = |x: f32, z: f32| Vertex {
        position: [x, y, z],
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

fn spawn(world: &mut FlintWorld, name: &str, mesh: &str) {
    let id = world.spawn(name).unwrap();
    let mut transform = toml::Table::new();
    transform.insert(
        "position".into(),
        toml::Value::Array(vec![0.0.into(), 0.0.into(), 0.0.into()]),
    );
    world
        .set_component(id, "transform", transform.into())
        .unwrap();
    let mut model = toml::Table::new();
    model.insert("asset".into(), mesh.into());
    model.insert("runtime".into(), true.into());
    world.set_component(id, "model", model.into()).unwrap();
}

/// A ground and a slab floating over it, so the slab's shadow and edges
/// are in the frame.
fn scene(gpu: &Gpu) -> (SceneRenderer, FlintWorld) {
    // Particles draw through the particles package's render feature
    // (#1738), as every host's renderer does
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig {
            features: vec![
                Box::new(flint_particles::render::ParticlesFeature::new()),
                Box::new(flint_rig::render::RigFeature::new()),
            ],
            ..Default::default()
        },
    );
    let mut world = FlintWorld::new();
    for (name, (vertices, indices)) in [
        ("ground", square(6.0, 0.0, [0.8, 0.8, 0.8, 1.0])),
        ("slab", square(1.5, 2.0, [0.9, 0.3, 0.2, 1.0])),
    ] {
        renderer.load_procedural_mesh(
            gpu.device,
            name,
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored(name),
        );
        spawn(&mut world, name, name);
    }
    (renderer, world)
}

impl Gpu {
    /// Render one frame inside a validation error scope and read it back.
    /// Panics on any validation error, which is what a pipeline left at
    /// the wrong sample count, or a target at the wrong size, would give.
    fn frame(&self, renderer: &mut SceneRenderer, world: &FlintWorld) -> Vec<u8> {
        self.frame_of(renderer, world, &Extras::default())
    }

    /// [`frame`](Self::frame) with the frame's shallow wooze and particles,
    /// which every frame hands over again (#739).
    fn frame_of(
        &self,
        renderer: &mut SceneRenderer,
        world: &FlintWorld,
        extras: &Extras,
    ) -> Vec<u8> {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let particles = flint_particles::ParticleFrame::of(&[flint_particles::ParticleDraw {
            instances: &extras.particles,
            blend_mode: flint_particles::ParticleBlendMode::Additive,
            ..Default::default()
        }]);
        let mut inputs = flint_render::FrameInputs {
            shallow_wooze: &extras.shallow,
            ..Default::default()
        };
        if !extras.particles.is_empty() {
            inputs.features.give(&particles);
        }
        renderer.prepare(self.device, self.queue, world, &inputs);
        renderer.render_to(
            self.device,
            self.queue,
            &self.depth_view,
            &Camera::default(),
            &self.color_view,
        );
        let pixels = self.read();
        if let Some(e) = pollster::block_on(scope.pop()) {
            panic!("validation error at {:?}: {e}", renderer.quality());
        }
        pixels
    }

    fn read(&self) -> Vec<u8> {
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
        let mut out = Vec::with_capacity((SIZE * SIZE * 4) as usize);
        for y in 0..SIZE {
            let at = (row * y) as usize;
            out.extend_from_slice(&data[at..at + (SIZE * 4) as usize]);
        }
        out
    }
}

/// Pixels whose colour differs by more than `tolerance` in any channel.
fn differing(a: &[u8], b: &[u8], tolerance: u8) -> usize {
    a.chunks(4)
        .zip(b.chunks(4))
        .filter(|(p, q)| {
            p.iter()
                .zip(q.iter())
                .any(|(x, y)| x.abs_diff(*y) > tolerance)
        })
        .count()
}

/// Sum of the RGB channels: the frame's brightness.
fn brightness(a: &[u8]) -> u64 {
    a.chunks(4)
        .map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64)
        .sum()
}

#[test]
fn toggling_every_setting_brings_the_frame_back() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let base = gpu.frame(&mut renderer, &world);
    assert!(brightness(&base) > 0, "the scene drew nothing");

    let d = QualitySettings::default();
    let settings = [
        QualitySettings {
            msaa: 4,
            ..d.clone()
        },
        QualitySettings {
            render_scale: 0.5,
            ..d.clone()
        },
        QualitySettings {
            msaa: 4,
            render_scale: 0.75,
            ..d.clone()
        },
        QualitySettings {
            shadows: false,
            ..d.clone()
        },
        QualitySettings {
            shadow_cascades: 1,
            shadow_resolution: 512,
            ..d.clone()
        },
        QualitySettings {
            shadow_cascades: 2,
            shadow_distance: 40.0,
            ..d.clone()
        },
        QualitySettings {
            post_process: false,
            ..d.clone()
        },
        QualitySettings {
            post_process: false,
            msaa: 4,
            ..d.clone()
        },
        QualitySettings {
            bloom: false,
            ssao: false,
            fog: false,
            volumetric: false,
            ..d.clone()
        },
        QualitySettings {
            ssao_half_res: true,
            ..d.clone()
        },
        QualitySettings {
            ssao_half_res: true,
            render_scale: 0.75,
            msaa: 4,
            ..d.clone()
        },
        QualitySettings {
            render_scale: 0.6,
            msaa: 4,
            shadow_cascades: 1,
            shadow_resolution: 1024,
            ssao_samples: 16,
            bloom: false,
            ..d.clone()
        },
    ];
    // Round and round, a frame at each, as a menu or an auto-tuner would.
    let mut msaa_changes = Vec::new();
    for round in 0..5 {
        for q in &settings {
            let msaa_before = renderer.msaa();
            let start = std::time::Instant::now();
            let applied = renderer.set_quality(gpu.device, q);
            if msaa_before != q.msaa {
                msaa_changes.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            assert_eq!(&applied, renderer.quality(), "round {round}");
            assert_eq!(renderer.msaa(), q.msaa);
            gpu.frame(&mut renderer, &world);
        }
    }
    msaa_changes.sort_by(f64::total_cmp);
    eprintln!(
        "{} MSAA changes, rebuild ms: min {:.1} median {:.1} max {:.1}",
        msaa_changes.len(),
        msaa_changes[0],
        msaa_changes[msaa_changes.len() / 2],
        msaa_changes[msaa_changes.len() - 1]
    );

    renderer.set_quality(gpu.device, &d);
    let back = gpu.frame(&mut renderer, &world);
    assert_eq!(
        differing(&base, &back, 0),
        0,
        "after every toggle, the default settings must draw the same frame"
    );
}

#[test]
fn each_setting_changes_what_is_drawn() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let d = QualitySettings::default();
    let base = gpu.frame(&mut renderer, &world);

    let mut at = |q: QualitySettings| {
        renderer.set_quality(gpu.device, &q);
        gpu.frame(&mut renderer, &world)
    };
    let msaa = at(QualitySettings {
        msaa: 4,
        ..d.clone()
    });
    let half = at(QualitySettings {
        render_scale: 0.5,
        ..d.clone()
    });
    let unshadowed = at(QualitySettings {
        shadows: false,
        ..d.clone()
    });
    let one_cascade = at(QualitySettings {
        shadow_cascades: 1,
        ..d.clone()
    });
    let two_cascades = at(QualitySettings {
        shadow_cascades: 2,
        ..d.clone()
    });
    let one_near = at(QualitySettings {
        shadow_cascades: 1,
        shadow_distance: 40.0,
        ..d.clone()
    });

    let edges = differing(&base, &msaa, 8);
    eprintln!("msaa changed {edges} pixels");
    assert!(edges > 0, "4x MSAA should soften the slab's edges");
    // But only the edges: the faces are the same colour.
    assert!(
        edges < (SIZE * SIZE / 4) as usize,
        "MSAA changed {edges} pixels"
    );

    assert!(
        differing(&base, &half, 8) > 0,
        "half scale should draw a coarser frame"
    );

    // FLINT_QUALITY_PNG=<dir> writes the frames, to look at.
    if let Some(dir) = flint_core::env::QUALITY_PNG.path() {
        let frames = [
            ("base", &base),
            ("msaa", &msaa),
            ("half", &half),
            ("unshadowed", &unshadowed),
            ("one_cascade", &one_cascade),
            ("two_cascades", &two_cascades),
            ("one_cascade_40m", &one_near),
        ];
        for (name, px) in frames {
            let path = dir.join(format!("{name}.png"));
            image::save_buffer(path, px, SIZE, SIZE, image::ColorType::Rgba8).unwrap();
        }
    }

    assert!(
        brightness(&unshadowed) > brightness(&base),
        "with shadows off, the slab's shadow should go"
    );
    // The shadow's darkness, against the unshadowed frame.
    let shadow = |f: &[u8]| brightness(&unshadowed) as f64 - brightness(f) as f64;
    let full = shadow(&base);
    assert!(full > 0.0);
    // One cascade covers the same 200 m at a third the texels: the shadow
    // stays (before the cascades used the camera's own far plane it all
    // but vanished, the one map stretched over 1000 m).
    assert!(
        shadow(&one_cascade) > 0.8 * full,
        "one cascade drew {} of {full}",
        shadow(&one_cascade)
    );
    assert!(shadow(&two_cascades) > 0.9 * full);
    assert!(
        shadow(&one_near) > 0.9 * full,
        "one cascade over 40 m is sharp"
    );
}

/// SSAO at half resolution (#1976) finds the occlusion the full pass
/// finds, and the frame with it off again is the full pass's byte for byte.
#[test]
fn ssao_at_half_resolution_darkens_what_the_full_pass_does() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let d = QualitySettings::default();
    let mut at = |q: QualitySettings| {
        renderer.set_quality(gpu.device, &q);
        gpu.frame(&mut renderer, &world)
    };
    let full = at(d.clone());
    let unoccluded = at(QualitySettings {
        ssao: false,
        ..d.clone()
    });
    let half = at(QualitySettings {
        ssao_half_res: true,
        ..d.clone()
    });
    let full_again = at(d.clone());

    assert_eq!(
        differing(&full, &full_again, 0),
        0,
        "with the key off again, the frame is the full pass's"
    );
    let darkened = |f: &[u8]| brightness(&unoccluded) as f64 - brightness(f) as f64;
    let (dark_full, dark_half) = (darkened(&full), darkened(&half));
    eprintln!("SSAO darkens: full {dark_full}, half {dark_half}");
    // FLINT_QUALITY_PNG=<dir> writes the frames, to look at.
    if let Some(dir) = flint_core::env::QUALITY_PNG.path() {
        for (name, px) in [
            ("ssao_full", &full),
            ("ssao_off", &unoccluded),
            ("ssao_half", &half),
        ] {
            let path = dir.join(format!("{name}.png"));
            image::save_buffer(path, px, SIZE, SIZE, image::ColorType::Rgba8).unwrap();
        }
    }
    assert!(dark_full > 0.0, "the scene has occlusion to find");
    assert!(
        dark_half > 0.5 * dark_full && dark_half < 1.5 * dark_full,
        "half resolution darkened {dark_half} against the full pass's {dark_full}"
    );
    assert!(
        differing(&full, &half, 0) > 0,
        "half resolution is drawn: its frame differs from the full pass's"
    );
}

#[test]
fn a_scene_load_keeps_the_caps() {
    let gpu = gpu_or_skip!();
    let (mut renderer, _) = scene(&gpu);
    let q = QualitySettings {
        bloom: false,
        ssao_samples: 16,
        ..QualitySettings::default()
    };
    renderer.set_quality(gpu.device, &q);

    // A scene load hands the renderer its own look, bloom and all.
    let mut look = renderer.post_process_config().clone();
    look.bloom_enabled = true;
    look.ssao_enabled = true;
    look.ssao_samples = 64;
    renderer.set_post_process_config(look);

    assert!(
        renderer.post_process_config().bloom_enabled,
        "the look is kept"
    );
    assert!(!renderer.effective_post_process_config().bloom_enabled);
    assert!(renderer.effective_post_process_config().ssao_enabled);
    assert_eq!(renderer.effective_post_process_config().ssao_samples, 16);

    // Lifting the cap brings the scene's bloom back.
    renderer.set_quality(gpu.device, &QualitySettings::default());
    assert!(renderer.effective_post_process_config().bloom_enabled);
    assert_eq!(renderer.effective_post_process_config().ssao_samples, 64);
}

#[test]
fn the_shadow_settings_hold_through_a_resolution_change() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let q = QualitySettings {
        shadow_cascades: 2,
        shadow_distance: 80.0,
        shadow_resolution: 1024,
        ..QualitySettings::default()
    };
    let applied = renderer.set_quality(gpu.device, &q);
    assert_eq!(applied, q);
    assert_eq!(renderer.shadow_resolution(), 1024);
    // A debug panel changing the resolution alone keeps the cascades.
    renderer.set_shadow_resolution(gpu.device, 2048);
    gpu.frame(&mut renderer, &world);
    // Two casters (ground and slab), each drawn into two cascades.
    assert_eq!(renderer.collect_stats().shadow_draw_calls, 4);
    renderer.set_shadows(false);
    assert_eq!(renderer.collect_stats().shadow_draw_calls, 0);
}

/// The distance levers are quality keys (#1149): `set_quality` moves what
/// the LOD cull draws, and `set_lod_settings` (a script's `set_lod_scale`)
/// is read back through `quality()`, so the two are one state.
#[test]
fn the_distance_levers_are_quality_keys() {
    let gpu = gpu_or_skip!();
    let (mut renderer, mut world) = scene(&gpu);
    // The slab stops drawing 4 m out; the default camera is about 15 m away
    let slab = world.get_id("slab").unwrap();
    let mut lod = toml::Table::new();
    lod.insert("draw_distance".into(), 4.0.into());
    world.set_component(slab, "lod", lod.into()).unwrap();

    let plain = gpu.frame(&mut renderer, &world);
    assert_eq!(
        renderer.collect_stats().lod_culled_draws,
        1,
        "past its draw distance"
    );

    let far = QualitySettings {
        draw_distance_scale: 10.0,
        lod_scale: 0.5,
        ..renderer.quality().clone()
    };
    let applied = renderer.set_quality(gpu.device, &far);
    assert_eq!(
        (applied.lod_scale, applied.draw_distance_scale),
        (0.5, 10.0)
    );
    let s = renderer.lod_settings();
    assert_eq!((s.lod_scale, s.draw_distance_scale), (0.5, 10.0));
    let drawn = gpu.frame(&mut renderer, &world);
    assert_eq!(
        renderer.collect_stats().lod_culled_draws,
        0,
        "40 m reaches it"
    );
    assert!(differing(&plain, &drawn, 2) > 50, "the slab is drawn");

    // The script's setter is the same two keys
    renderer.set_lod_settings(flint_render::LodSettings {
        lod_scale: 2.0,
        draw_distance_scale: 1.0,
    });
    assert_eq!(renderer.quality().lod_scale, 2.0);
    assert_eq!(renderer.quality().draw_distance_scale, 1.0);
    let again = gpu.frame(&mut renderer, &world);
    assert_eq!(renderer.collect_stats().lod_culled_draws, 1);
    assert_eq!(differing(&plain, &again, 0), 0, "back to the first frame");
}

/// A skinned quad of half-width `half` at height `y`, every vertex on the
/// one joint, so a bone matrix moves it whole.
fn skinned_square(name: &str, half: f32, y: f32) -> flint_import::ImportResult {
    let (vertices, indices) = square(half, y, [0.3, 0.6, 0.9, 1.0]);
    flint_import::ImportResult {
        asset_meta: flint_asset::AssetMeta {
            name: name.to_string(),
            asset_type: flint_asset::AssetType::Mesh,
            hash: String::new(),
            source_path: None,
            format: None,
            properties: Default::default(),
            tags: Vec::new(),
        },
        meshes: vec![flint_import::ImportedMesh {
            name: name.to_string(),
            positions: vertices.iter().map(|v| v.position).collect(),
            normals: vertices.iter().map(|v| v.normal).collect(),
            uvs: vertices.iter().map(|v| v.uv).collect(),
            indices,
            material_index: Some(0),
            joint_indices: Some(vec![[0; 4]; vertices.len()]),
            joint_weights: Some(vec![[1.0, 0.0, 0.0, 0.0]; vertices.len()]),
            skin_index: Some(0),
            lod: None,
        }],
        textures: Vec::new(),
        materials: vec![ImportedMaterial {
            base_color: [0.3, 0.6, 0.9, 1.0],
            ..ImportedMaterial::vertex_colored(name)
        }],
        skeletons: vec![flint_import::ImportedSkeleton {
            name: name.to_string(),
            joints: vec![flint_import::ImportedJoint {
                name: "root".to_string(),
                index: 0,
                parent: None,
                inverse_bind_matrix: IDENTITY,
                rest_translation: [0.0; 3],
                rest_rotation: [0.0, 0.0, 0.0, 1.0],
                rest_scale: [1.0; 3],
                parent_offset: None,
            }],
        }],
        skeletal_clips: Vec::new(),
        node_clips: Vec::new(),
        nodes: Vec::new(),
        root_nodes: Vec::new(),
    }
}

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn translation(x: f32, y: f32, z: f32) -> [[f32; 4]; 4] {
    let mut m = IDENTITY;
    m[3] = [x, y, z, 1.0];
    m
}

fn set_material(world: &mut FlintWorld, name: &str, keys: &[(&str, toml::Value)]) {
    let id = world.get_id(name).unwrap();
    let mut look = toml::Table::new();
    for (k, v) in keys {
        look.insert((*k).into(), v.clone());
    }
    world.set_component(id, "material", look.into()).unwrap();
}

/// Every kind of scene draw at once (#735): plain and blended static meshes,
/// both woozy (#215), a skinned mesh woozy too, a skinned prop with a
/// `lighten` echo and a soft-edged part (#582), a billboard and particles.
/// What a frame draws beyond the world: shallow wooze and particles.
#[derive(Default)]
struct Extras {
    shallow: Vec<(flint_core::EntityId, flint_render::ShallowWoozeDraw)>,
    particles: Vec<flint_particles::ParticleInstance>,
}

fn every_draw_kind(gpu: &Gpu) -> (SceneRenderer, FlintWorld, Extras) {
    let (mut renderer, mut world) = scene(gpu);
    for (name, (vertices, indices)) in [
        ("woozy", square(0.8, 1.0, [0.2, 0.9, 0.3, 1.0])),
        ("woozy_glass", square(0.8, 3.0, [0.9, 0.9, 0.2, 1.0])),
        ("glass", square(0.8, 3.5, [0.2, 0.2, 0.9, 1.0])),
    ] {
        renderer.load_procedural_mesh(
            gpu.device,
            name,
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored(name),
        );
        spawn(&mut world, name, name);
    }
    set_material(
        &mut world,
        "woozy_glass",
        &[("opacity", 0.5.into()), ("blend_mode", "alpha".into())],
    );
    set_material(
        &mut world,
        "glass",
        &[("opacity", 0.5.into()), ("blend_mode", "additive".into())],
    );

    for name in ["prop", "woozy_figure"] {
        renderer.load_feature_model(gpu.device, gpu.queue, name, &skinned_square(name, 0.7, 2.5));
        spawn(&mut world, name, name);
    }
    let prop = world.get_id("prop").unwrap();
    let figure = world.get_id("woozy_figure").unwrap();
    // The rig package's render half holds the bones (#1744)
    let rig = renderer
        .feature_mut::<flint_rig::render::RigFeature>()
        .expect("the rig's feature");
    rig.write_entity_bones(
        gpu.device,
        gpu.queue,
        prop,
        0,
        &[translation(-2.0, 0.0, 0.0)],
    );
    rig.write_entity_echo_bones(
        gpu.device,
        gpu.queue,
        prop,
        0,
        0.6,
        0,
        &[translation(-2.5, 0.3, 0.5)],
    );
    rig.set_entity_echo_lighten(prop, true);
    rig.write_entity_bones(
        gpu.device,
        gpu.queue,
        figure,
        0,
        &[translation(2.0, 0.0, 0.0)],
    );
    rig.set_entity_part_softness(figure, 0, 0.5);

    let woozy = flint_render::ShallowWoozeDraw {
        amplitude: 0.3,
        wavelength: 2.0,
        index: 3,
        weight: 0.4,
    };
    let shallow = ["woozy", "woozy_glass", "woozy_figure"]
        .map(|n| (world.get_id(n).unwrap(), woozy))
        .to_vec();

    let sprite_id = world.spawn("sprite").unwrap();
    let mut transform = toml::Table::new();
    transform.insert(
        "position".into(),
        toml::Value::Array(vec![0.0.into(), 4.0.into(), 2.0.into()]),
    );
    world
        .set_component(sprite_id, "transform", transform.into())
        .unwrap();
    let mut sprite = toml::Table::new();
    sprite.insert("width".into(), 1.0.into());
    sprite.insert("height".into(), 1.0.into());
    world
        .set_component(sprite_id, "sprite", sprite.into())
        .unwrap();

    let instances: Vec<flint_particles::ParticleInstance> = (0..8)
        .map(|i| flint_particles::ParticleInstance {
            pos_size: [i as f32 * 0.4 - 1.6, 1.5, 2.5, 0.4],
            color: [1.0, 0.5, 0.2, 0.8],
            rotation_frame: [0.0, 0.0, 1.0, 1.0],
            vel_stretch: [0.0, 0.0, 0.0, 0.4],
        })
        .collect();
    (
        renderer,
        world,
        Extras {
            shallow,
            particles: instances,
        },
    )
}

/// MSAA 1 to 4 to 1 at run time with every kind of draw on screen (#735).
/// Each frame is drawn in a validation error scope, so a pipeline left at
/// the old sample count fails here, naming the pass. Twice: once with the
/// lazily built pipelines (shallow wooze's) made before the switch, once
/// with the switch before they're first needed.
#[test]
fn msaa_switches_with_every_draw_kind_on_screen() {
    let gpu = gpu_or_skip!();
    let d = QualitySettings::default();
    let four = QualitySettings {
        msaa: 4,
        ..d.clone()
    };
    for built_first in [true, false] {
        let (mut renderer, world, extras) = every_draw_kind(&gpu);
        let base = if built_first {
            Some(gpu.frame_of(&mut renderer, &world, &extras))
        } else {
            None
        };
        renderer.set_quality(gpu.device, &four);
        assert_eq!(renderer.msaa(), 4);
        let smooth = gpu.frame_of(&mut renderer, &world, &extras);
        renderer.set_quality(gpu.device, &d);
        assert_eq!(renderer.msaa(), 1);
        let back = gpu.frame_of(&mut renderer, &world, &extras);
        if let Some(base) = base {
            assert!(brightness(&base) > 0, "the scene drew nothing");
            assert_eq!(
                differing(&base, &back, 0),
                0,
                "1 to 4 to 1 must draw the first frame again"
            );
            assert!(
                differing(&base, &smooth, 8) > 0,
                "4x should smooth some edge"
            );
        }
    }
}

/// DX12's own resolve of the 4x HDR target wasn't the same twice (#1941),
/// so the colour is resolved there by a pass of Flint's own. On any
/// backend that pass draws what the render pass's resolve draws, to a
/// level, still smooths the edges, and draws the same frame every time;
/// and switching between the two remakes what it must with no validation
/// error.
#[test]
fn the_shader_resolve_draws_the_render_passes_and_the_same_every_frame() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let one = gpu.frame(&mut renderer, &world);
    renderer.set_quality(
        gpu.device,
        &QualitySettings {
            msaa: 4,
            ..QualitySettings::default()
        },
    );
    renderer.set_msaa_resolve(MsaaResolve::Hardware);
    let hardware = gpu.frame(&mut renderer, &world);
    renderer.set_msaa_resolve(MsaaResolve::Shader);
    let shader = gpu.frame(&mut renderer, &world);
    let again = gpu.frame(&mut renderer, &world);
    assert!(brightness(&shader) > 0, "the scene drew nothing");
    assert_eq!(
        differing(&shader, &again, 0),
        0,
        "the shader resolve draws one frame twice"
    );
    assert_eq!(
        differing(&hardware, &shader, 1),
        0,
        "the shader resolve draws what the render pass's does"
    );
    assert!(
        differing(&one, &shader, 8) > 0,
        "the shader resolve averages the samples, so 4x smooths some edge"
    );
    renderer.set_msaa_resolve(MsaaResolve::Hardware);
    let back = gpu.frame(&mut renderer, &world);
    assert_eq!(differing(&hardware, &back, 1), 0, "and back again");
}
