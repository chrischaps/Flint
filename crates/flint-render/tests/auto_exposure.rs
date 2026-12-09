//! Auto exposure (#1891): the GPU meter against its CPU mirror, the picture
//! it settles on, and how it adapts frame by frame.
//!
//! A flat unlit grey fills the frame; its brightness is the scene's light.
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_render::auto_exposure::{self, ExposureState, Metering};
use flint_render::{Camera, DebugMode, PostProcessConfig, RendererConfig, SceneRenderer, Vertex};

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

macro_rules! gpu_or_skip {
    () => {
        match shared_gpu::lease().map(Gpu::new) {
            Some(g) => g,
            None => {
                eprintln!("no GPU adapter; skipping");
                return;
            }
        }
    };
}

struct Bench {
    renderer: SceneRenderer,
    world: FlintWorld,
    camera: Camera,
}

impl Gpu {
    fn new(lease: shared_gpu::Lease) -> Gpu {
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

    fn bench(&self, grey: f32) -> Bench {
        let mut renderer = SceneRenderer::new_headless(
            self.device,
            self.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        renderer.set_debug_mode(DebugMode::Unlit);
        let mut world = FlintWorld::new();
        let id = world.spawn("card").unwrap();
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
                toml::toml! { asset = "card" runtime = true }.into(),
            )
            .unwrap();
        let mut camera = Camera {
            distance: 6.0,
            pitch: 89f32.to_radians(),
            yaw: 0.0,
            ..Default::default()
        };
        camera.update_orbit();
        let mut bench = Bench {
            renderer,
            world,
            camera,
        };
        self.light(&mut bench, grey);
        bench
    }

    /// The card's grey: the scene's light. Far wider than the view.
    fn light(&self, bench: &mut Bench, grey: f32) {
        let half = 20.0;
        let v = |x: f32, z: f32| Vertex {
            position: [x, 0.0, z],
            normal: [0.0, 1.0, 0.0],
            color: [grey, grey, grey, 1.0],
            uv: [0.0, 0.0],
        };
        let vertices = vec![
            v(-half, -half),
            v(-half, half),
            v(half, half),
            v(half, -half),
        ];
        let indices = vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2];
        bench.renderer.load_procedural_mesh(
            self.device,
            "card",
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored("card"),
        );
    }

    /// One frame of `dt` seconds with this config; the centre pixel's
    /// green level and the meter's state after it.
    fn frame(
        &self,
        bench: &mut Bench,
        config: &PostProcessConfig,
        dt: f32,
    ) -> (u8, Option<ExposureState>) {
        bench.renderer.set_post_process_config(config.clone());
        bench.renderer.prepare(
            self.device,
            self.queue,
            &bench.world,
            &flint_render::FrameInputs {
                dt,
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
        let pixels = self.pixels();
        let centre = ((SIZE / 2 * SIZE + SIZE / 2) * 4 + 1) as usize;
        (
            pixels[centre],
            bench.renderer.read_exposure(self.device, self.queue),
        )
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

/// Nothing but the exposure: no bloom, SSAO, vignette.
fn bare(auto: bool) -> PostProcessConfig {
    PostProcessConfig {
        ssao_enabled: false,
        bloom_enabled: false,
        vignette_enabled: false,
        auto_exposure: auto,
        ..Default::default()
    }
}

/// The CPU mirror's EV for a frame all at `grey`.
fn mirrored(grey: f32, config: &PostProcessConfig) -> f32 {
    let mut histogram = [0u32; auto_exposure::BINS];
    histogram[auto_exposure::bin_of(grey).unwrap()] = 1000;
    auto_exposure::metered(&histogram, &Metering::of(config))
}

#[test]
fn the_gpu_meters_what_its_mirror_meters_and_settles_on_the_first_frame() {
    let gpu = gpu_or_skip!();
    for grey in [0.03, 0.18, 0.9] {
        let mut bench = gpu.bench(grey);
        let config = bare(true);
        let (_, state) = gpu.frame(&mut bench, &config, 1.0 / 60.0);
        let state = state.expect("a frame that meters has a state");
        let want = mirrored(grey, &config);
        assert!(
            (state.target_ev - want).abs() < 1e-3,
            "{grey}: the GPU meters {} where the mirror meters {want}",
            state.target_ev
        );
        assert_eq!(state.ev, state.target_ev, "{grey}: the first frame settles");
        assert_eq!(state.primed, 1.0);
        assert!((state.scale - state.ev.exp2()).abs() < 1e-5);
    }
}

#[test]
fn a_dim_and_a_bright_scene_settle_on_the_same_grey() {
    let gpu = gpu_or_skip!();
    let config = bare(true);
    let levels: Vec<u8> = [0.03, 0.18, 0.9]
        .into_iter()
        .map(|grey| {
            let mut bench = gpu.bench(grey);
            gpu.frame(&mut bench, &config, 1.0 / 60.0).0
        })
        .collect();
    // Middle grey through ACES and sRGB is about level 144; the bins are
    // 0.16 EV wide, a few levels
    for level in &levels {
        assert!(level.abs_diff(levels[1]) <= 4, "{levels:?}");
    }
    // ...where without it they are far apart
    let fixed: Vec<u8> = [0.03, 0.9]
        .into_iter()
        .map(|grey| gpu.frame(&mut gpu.bench(grey), &bare(false), 1.0 / 60.0).0)
        .collect();
    assert!(fixed[1] - fixed[0] > 100, "{fixed:?}");
}

#[test]
fn off_draws_as_if_the_meter_had_never_run() {
    let gpu = gpu_or_skip!();
    let mut fresh = gpu.bench(0.4);
    let (plain, state) = gpu.frame(&mut fresh, &bare(false), 1.0 / 60.0);
    assert!(state.is_none(), "nothing metered, nothing made");
    let plain_all = gpu.pixels();
    let mut used = gpu.bench(0.4);
    gpu.frame(&mut used, &bare(true), 1.0 / 60.0);
    let (after, _) = gpu.frame(&mut used, &bare(false), 1.0 / 60.0);
    assert_eq!(after, plain);
    assert_eq!(gpu.pixels(), plain_all, "byte for byte");
}

#[test]
fn walking_into_the_dark_brightens_within_a_second_without_overshoot_and_the_same_every_run() {
    let gpu = gpu_or_skip!();
    let run = || {
        let mut bench = gpu.bench(0.9);
        let config = bare(true);
        let (_, first) = gpu.frame(&mut bench, &config, 1.0 / 60.0);
        let start = first.unwrap().ev;
        gpu.light(&mut bench, 0.03);
        let mut evs = Vec::new();
        for _ in 0..60 {
            evs.push(gpu.frame(&mut bench, &config, 1.0 / 60.0).1.unwrap());
        }
        (start, evs)
    };
    let (start, evs) = run();
    let target = evs[0].target_ev;
    assert!(target - start > 4.0, "{start} to {target}");
    // Up every frame, never past the target
    let mut last = start;
    for s in &evs {
        assert!(s.ev >= last && s.ev <= target, "{last} then {}", s.ev);
        last = s.ev;
    }
    // At the default speed of 3 a second, 95% of the way in a second
    assert!(
        (target - last) / (target - start) < 0.06,
        "{start} {last} {target}"
    );
    let (_, again) = run();
    assert_eq!(evs, again, "the fixed clock adapts the same way twice");
}

/// #1920: the readout F2 and F4 show is the meter's own state read back a
/// frame or two late, never waited on: nothing before a frame asks, and
/// once asked, a later frame finds what an earlier one metered.
#[test]
fn the_readout_is_the_meters_state_a_frame_or_two_late() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench(0.9);
    let config = bare(true);
    let (_, first) = gpu.frame(&mut bench, &config, 1.0 / 60.0);
    assert_eq!(
        bench.renderer.exposure_reading(),
        None,
        "nothing asked, nothing read"
    );
    gpu.light(&mut bench, 0.03);
    let mut states = vec![first.unwrap()];
    for _ in 0..6 {
        bench.renderer.ask_exposure_reading();
        states.push(gpu.frame(&mut bench, &config, 1.0 / 60.0).1.unwrap());
    }
    let read = bench
        .renderer
        .exposure_reading()
        .expect("asked frames are read back");
    // One of the frames the meter stepped through, not the newest's own
    // copy only (the frame's own lands a frame later)
    assert!(states.contains(&read), "{read:?} not in {states:?}");
    assert!(read.target_ev > states[0].target_ev + 4.0, "{read:?}");
    // Part of the way up from the bright card to the dim one's EV
    let words = flint_render::auto_exposure::reading_words(&read);
    assert!(
        read.ev > states[0].ev && read.ev < read.target_ev && words.contains(" EV -> +"),
        "{words}"
    );
    // Off, no reading is offered
    gpu.frame(&mut bench, &bare(false), 1.0 / 60.0);
    assert_eq!(bench.renderer.exposure_reading(), None);
}

#[test]
fn a_new_scene_settles_at_once() {
    let gpu = gpu_or_skip!();
    let mut bench = gpu.bench(0.9);
    let config = bare(true);
    gpu.frame(&mut bench, &config, 1.0 / 60.0);
    gpu.light(&mut bench, 0.03);
    let binding = flint_render::SceneBinding::new(flint_core::project::AssetScope::for_scene(
        std::path::Path::new("scene.scene.toml"),
    ));
    bench
        .renderer
        .bind_scene(gpu.device, gpu.queue, &bench.world, &binding);
    let (_, state) = gpu.frame(&mut bench, &config, 1.0 / 60.0);
    let state = state.unwrap();
    assert_eq!(state.ev, state.target_ev);
}

/// Bloom with a threshold every adapted grey is over and no knee (#1919).
fn blooming(auto: bool, bloom: bool) -> PostProcessConfig {
    PostProcessConfig {
        bloom_enabled: bloom,
        bloom_intensity: 1.0,
        bloom_threshold: 0.1,
        bloom_soft_threshold: 0.0,
        ..bare(auto)
    }
}

#[test]
fn what_blooms_is_what_is_bright_on_screen() {
    let gpu = gpu_or_skip!();
    // How much bloom lifts the centre of a card of each grey
    let lift = |auto: bool, grey: f32| {
        let with = gpu.frame(&mut gpu.bench(grey), &blooming(auto, true), 1.0 / 60.0);
        let without = gpu.frame(&mut gpu.bench(grey), &blooming(auto, false), 1.0 / 60.0);
        i32::from(with.0) - i32::from(without.0)
    };
    // Adapted, a dim and a bright card are both middle grey on screen,
    // over the threshold of 0.1, and both glow alike
    let (dim, bright) = (lift(true, 0.03), lift(true, 0.9));
    assert!(dim > 10, "the dim card glows once adapted: {dim}");
    assert!(dim.abs_diff(bright) <= 4, "{dim} {bright}");
    // Without the meter the threshold is in the scene's light: 0.03 is
    // under it, 0.9 far over
    let (dim, bright) = (lift(false, 0.03), lift(false, 0.9));
    assert_eq!(dim, 0, "a dim card under the threshold doesn't glow");
    assert!(bright > 10, "{bright}");
}

#[test]
fn blooming_without_the_meter_draws_as_if_it_had_never_run() {
    let gpu = gpu_or_skip!();
    let mut fresh = gpu.bench(0.9);
    gpu.frame(&mut fresh, &blooming(false, true), 1.0 / 60.0);
    let plain = gpu.pixels();
    let mut used = gpu.bench(0.9);
    gpu.frame(&mut used, &blooming(true, true), 1.0 / 60.0);
    gpu.frame(&mut used, &blooming(false, true), 1.0 / 60.0);
    assert_eq!(gpu.pixels(), plain, "byte for byte");
}
