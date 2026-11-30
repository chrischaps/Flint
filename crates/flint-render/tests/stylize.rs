//! Stylize passes (#262) on a real device: a display style inverts the
//! finished frame, switching it off gives back the exact bytes, the chain
//! survives a resize, and an HDR style and a display style run in one
//! frame without a validation error. The ASCII style (#265) draws one
//! glyph per cell on one grid, and its cells scale with pixels per point;
//! with its history on (#277) a wobbling camera leaves its glyphs still.
//!
//! These need a GPU adapter. Without one each test prints a note and passes.
//!
//! They share one device ([`shared_gpu`], #598): making one per test hung
//! the binary for hours on NVIDIA's Vulkan driver. They share the
//! pipelines they build (#913). A test that counts objects across the
//! device takes it alone ([`gpu_alone`]); the rest take [`gpu`], which
//! lends it as `shared_gpu` decides (`FLINT_GPU_TEST_PARALLEL`).

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_render::TrustedShader;
use flint_render::{Camera, RendererConfig, SceneRenderer};

const SIZE: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The shared device and this test's own frame to draw into. Fields drop
/// in order, so the targets go before the lease gives the turn back.
struct Gpu {
    instance: &'static wgpu::Instance,
    device: &'static wgpu::Device,
    queue: &'static wgpu::Queue,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    _lease: shared_gpu::Lease,
}

/// The device, alongside the other tests holding it ([`shared_gpu::lease`]).
fn gpu() -> Option<Gpu> {
    shared_gpu::lease().map(frame_for)
}

/// The device with no other test on it: for a test that counts the
/// device's objects ([`held`], `generate_report`). A user style's error
/// scopes are its thread's since wgpu 28, so building one needs nothing.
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
        let color = target(
            FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = target(
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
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

impl Gpu {
    fn frame(&self, renderer: &mut SceneRenderer, world: &FlintWorld) -> Vec<u8> {
        self.frame_with(renderer, world, &flint_render::FrameInputs::default())
    }

    /// [`frame`](Self::frame) with this frame's inputs (#739).
    fn frame_with(
        &self,
        renderer: &mut SceneRenderer,
        world: &FlintWorld,
        inputs: &flint_render::FrameInputs,
    ) -> Vec<u8> {
        renderer.prepare(self.device, self.queue, world, inputs);
        renderer.render_to(
            self.device,
            self.queue,
            &self.depth_view,
            &Camera::default(),
            &self.color_view,
        );
        let _ = flint_render::wait_for_gpu(&self.device);
        self.pixels()
    }

    /// The last frame's RGBA8 pixels, row by row.
    fn pixels(&self) -> Vec<u8> {
        read_pixels(self.device, self.queue, &self.color, SIZE)
    }
}

/// A `size`-square RGBA8 texture's pixels, row by row.
fn read_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    color: &wgpu::Texture,
    size: u32,
) -> Vec<u8> {
    {
        let row = (size * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * size) as u64,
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
                width: size,
                height: size,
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
        (0..size as usize)
            .flat_map(|y| {
                let start = y * row as usize;
                data[start..start + size as usize * 4].to_vec()
            })
            .collect()
    }
}

#[test]
fn a_display_style_inverts_the_frame_and_lets_it_go() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let world = FlintWorld::new();
    let plain = gpu.frame(&mut renderer, &world);

    let set = |renderer: &mut SceneRenderer, f: &dyn Fn(&mut flint_render::PostProcessConfig)| {
        let mut config = renderer.post_process_config().clone();
        f(&mut config);
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
    };

    // On: the negative of every pixel, alpha kept. The style inverts
    // display values on an sRGB target, so it's exact to a rounding step.
    set(&mut renderer, &|c| c.styles.set_enabled("invert", true));
    let inverted = gpu.frame(&mut renderer, &world);
    for (i, (a, b)) in plain.iter().zip(&inverted).enumerate() {
        let want = if i % 4 == 3 { *a } else { 255 - *a };
        assert!(
            want.abs_diff(*b) <= 1,
            "byte {i}: plain {a}, inverted {b}, want {want}"
        );
    }

    // Off: the composite writes the target again, byte for byte.
    set(&mut renderer, &|c| c.styles.set_enabled("invert", false));
    assert_eq!(gpu.frame(&mut renderer, &world), plain);

    // A resize rebuilds the chain's targets; the style still draws.
    set(&mut renderer, &|c| c.styles.set_enabled("invert", true));
    renderer.resize_postprocess(gpu.device, SIZE, SIZE);
    assert_eq!(gpu.frame(&mut renderer, &world), inverted);

    // A host that only sets the config (no ensure call) still gets the
    // style: the frame builds it.
    let mut fresh = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let mut config = fresh.post_process_config().clone();
    config.styles.set_enabled("invert", true);
    fresh.set_post_process_config(config);
    assert_eq!(gpu.frame(&mut fresh, &world), inverted);

    // Half strength meets in the middle.
    set(&mut renderer, &|c| {
        c.styles.set_param("invert", "strength", 0.5)
    });
    let half = gpu.frame(&mut renderer, &world);
    for (i, b) in half.iter().enumerate() {
        if i % 4 != 3 {
            assert!((127..=128).contains(b), "byte {i}: {b}");
        }
    }
}

/// A style from outside the engine (#419): this test crate is another
/// crate, so everything below is public API. Two passes: the first fills a
/// target of the style's own with one colour, the second draws that target.
mod game_style {
    use bytemuck::{Pod, Zeroable};
    use flint_render::stylize::{
        kit, StyleDescriptor, StyleDevice, StyleFrame, StyleInput, StyleParam, StylePass,
        StyleStage,
    };

    pub static TWO_PASS: StyleDescriptor = StyleDescriptor::new(
        "utest_game_two_pass",
        "Two pass",
        StyleStage::Display,
        create,
    )
    .params(&[StyleParam::new("level", 0.5, 0.0..=1.0)]);

    const WGSL: &str = r#"
struct U { level: f32, _p0: f32, _p1: f32, _p2: f32 };
@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var t: texture_2d<f32>;
@group(1) @binding(1) var s: sampler;
struct V { @builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> V {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return V(vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0), vec2<f32>(uv.x, 1.0 - uv.y));
}
@fragment fn fs_fill(v: V) -> @location(0) vec4<f32> {
    return vec4<f32>(u.level, 0.25, 0.75, 1.0);
}
@fragment fn fs_draw(v: V) -> @location(0) vec4<f32> {
    return textureSample(t, s, v.uv);
}
"#;

    #[repr(C)]
    #[derive(Copy, Clone, Pod, Zeroable)]
    struct U {
        level: f32,
        _p: [f32; 3],
    }

    struct TwoPass {
        fill: wgpu::RenderPipeline,
        draw: wgpu::RenderPipeline,
        uniforms: wgpu::Buffer,
        uniform_bgl: wgpu::BindGroupLayout,
        sampled_bgl: wgpu::BindGroupLayout,
    }

    const FILL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

    fn create(d: &StyleDevice) -> Box<dyn StylePass> {
        let uniform_bgl = kit::uniform_layout(d.device, "TwoPass U");
        let sampled_bgl = kit::sampled_layout(d.device, "TwoPass S");
        let module = kit::shader(d.device, "TwoPass", WGSL);
        Box::new(TwoPass {
            fill: kit::fullscreen_pipeline_entry(
                d.device,
                "TwoPass Fill",
                &module,
                "fs_fill",
                &[&uniform_bgl],
                FILL_FORMAT,
            ),
            draw: kit::fullscreen_pipeline_entry(
                d.device,
                "TwoPass Draw",
                &module,
                "fs_draw",
                &[&uniform_bgl, &sampled_bgl],
                d.format,
            ),
            uniforms: kit::uniform_buffer::<U>(d.device, "TwoPass Uniforms"),
            uniform_bgl,
            sampled_bgl,
        })
    }

    impl StylePass for TwoPass {
        fn encode(
            &self,
            frame: &StyleFrame<'_>,
            encoder: &mut wgpu::CommandEncoder,
            _input: &StyleInput<'_>,
            output: &wgpu::TextureView,
        ) {
            let u = U {
                level: frame.param("level"),
                _p: [0.0; 3],
            };
            frame
                .queue
                .write_buffer(&self.uniforms, 0, bytemuck::cast_slice(&[u]));
            let target = frame.target("utest_game_two_pass.fill", FILL_FORMAT);
            let params = frame.uniform("TwoPass U BG", &self.uniform_bgl, &self.uniforms);
            kit::fullscreen_pass(
                encoder,
                "TwoPass Fill",
                &target.view,
                &self.fill,
                &[&params],
            );
            let sampled = frame.sampled("TwoPass S BG", &self.sampled_bgl, &target.view);
            kit::fullscreen_pass(
                encoder,
                "TwoPass Draw",
                output,
                &self.draw,
                &[&params, &sampled],
            );
        }
    }
}

/// #419: a style registered from another crate is switched on by a scene
/// table's settings and by a `--style` word, and draws both its passes.
#[test]
fn a_style_registered_from_another_crate_draws_its_two_passes() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut registry = flint_render::stylize::StyleRegistry::new();
    registry.register(&game_style::TWO_PASS).unwrap();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry.clone());
    let world = FlintWorld::new();
    let plain = gpu.frame(&mut renderer, &world);

    // As a scene says it
    let tables: std::collections::BTreeMap<String, toml::Table> =
        toml::from_str("[utest_game_two_pass]\nlevel = 1.0\n").unwrap();
    let (styles, warnings) = flint_render::stylize::StyleSettings::from_tables(&tables, &registry);
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut config = renderer.post_process_config().clone();
    config.styles = styles;
    renderer.set_post_process_config(config);
    let drawn = gpu.frame(&mut renderer, &world);
    assert_ne!(drawn, plain);
    // Linear (1, 0.25, 0.75) on an sRGB target
    let want = [255u8, 137, 225, 255];
    for (i, px) in drawn.chunks(4).enumerate() {
        for c in 0..4 {
            assert!(
                px[c].abs_diff(want[c]) <= 1,
                "pixel {i}: {px:?}, want {want:?}"
            );
        }
    }

    // As a `--style` word says it, over the defaults
    let mut config = flint_render::PostProcessConfig::default();
    let errors = flint_render::stylize::apply_style_specs(
        &mut config,
        &["utest_game_two_pass".into()],
        &registry,
    );
    assert!(errors.is_empty(), "{errors:?}");
    renderer.set_post_process_config(config);
    let drawn = gpu.frame(&mut renderer, &world);
    // level 0.5 linear is 188 in sRGB
    assert!(drawn[0].abs_diff(188) <= 1, "{:?}", &drawn[..4]);
}

fn panics_building(
    _: &flint_render::stylize::StyleDevice,
) -> Box<dyn flint_render::stylize::StylePass> {
    panic!("a game's broken create (test)")
}

static BROKEN_GAME_STYLE: flint_render::stylize::StyleDescriptor =
    flint_render::stylize::StyleDescriptor::new(
        "utest_game_broken",
        "Broken",
        flint_render::stylize::StyleStage::Display,
        panics_building,
    );

/// #419: a game style whose `create` panics is the game's bug. It is
/// switched off in the config as set (not only in the one drawn, which the
/// next quality change rebuilds from) and the renderer keeps drawing.
#[test]
fn a_game_style_that_panics_building_is_switched_off() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut registry = flint_render::stylize::StyleRegistry::new();
    registry.register(&BROKEN_GAME_STYLE).unwrap();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry);
    let world = FlintWorld::new();
    let plain = gpu.frame(&mut renderer, &world);
    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("utest_game_broken", true);
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(gpu.device);
    assert!(!renderer
        .post_process_config()
        .styles
        .is_enabled("utest_game_broken"));
    assert!(!renderer
        .effective_post_process_config()
        .styles
        .is_enabled("utest_game_broken"));
    // Not a lost device: the frame still draws, as it did without the style
    assert_eq!(gpu.frame(&mut renderer, &world), plain);
}

#[test]
fn hdr_and_display_styles_chain_in_one_frame() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let world = FlintWorld::new();
    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("kuwahara", true);
    renderer.set_post_process_config(config.clone());
    renderer.ensure_style_resources(gpu.device);
    let painted = gpu.frame(&mut renderer, &world);

    config.styles.set_enabled("invert", true);
    config.fxaa = true;
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(gpu.device);
    renderer.ensure_fxaa_resources(gpu.device);
    // Two frames: the second reuses every bind group the first made
    gpu.frame(&mut renderer, &world);
    let both = gpu.frame(&mut renderer, &world);
    // An empty world is flat sky, which FXAA leaves be: still the negative
    for (i, (a, b)) in painted.iter().zip(&both).enumerate() {
        if i % 4 != 3 {
            assert!((255 - *a).abs_diff(*b) <= 2, "byte {i}: {a} then {b}");
        }
    }
}

/// #302: invert + FXAA holds two full-size surface-format textures (the
/// stage's input and FXAA's intermediate), and so does every longer chain
/// with FXAA, which draws through the intermediate instead of pings. The
/// frame is the one the chain drew before it reused them (sky inverted).
#[test]
fn display_styles_with_fxaa_hold_two_full_size_textures() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let world = FlintWorld::new();
    for styles in [
        &["invert"][..],
        &["ascii", "invert"],
        &["ascii", "pencil", "invert"],
    ] {
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        let plain = gpu.frame(&mut renderer, &world);
        let mut config = renderer.post_process_config().clone();
        for style in styles {
            config.styles.set_enabled(style, true);
        }
        config.fxaa = true;
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
        renderer.ensure_fxaa_resources(gpu.device);
        gpu.frame(&mut renderer, &world);
        let drawn = gpu.frame(&mut renderer, &world);
        let stats = renderer.collect_stats();
        assert_eq!(stats.full_size_targets, 2, "{styles:?}: {stats:?}");
        if styles.len() == 1 {
            for (i, (a, b)) in plain.iter().zip(&drawn).enumerate() {
                if i % 4 != 3 {
                    assert!((255 - *a).abs_diff(*b) <= 2, "byte {i}: {a} then {b}");
                }
            }
        }
    }
}

/// #1912: the post chain draws with no style registered at all and makes
/// no style target, neither a style's own texture nor one of the chain's
/// stage hand-offs (the HDR ping-pong, the composite's display input).
/// With bloom, SSAO, fog and FXAA on, the frame is the one the built-in
/// registry draws with no style on, byte for byte, and FXAA's intermediate
/// is the one full-size texture either holds.
#[test]
fn the_post_chain_draws_with_no_style_registered_and_makes_no_style_target() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let world = box_world();
    let renderer = |styles: Option<flint_render::stylize::StyleRegistry>| {
        let mut r = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        if let Some(styles) = styles {
            r.set_styles(styles);
        }
        let mut config = r.post_process_config().clone();
        config.bloom_enabled = true;
        config.ssao_enabled = true;
        config.fog_enabled = true;
        config.fxaa = true;
        r.set_post_process_config(config);
        r.ensure_style_resources(gpu.device);
        r.ensure_fxaa_resources(gpu.device);
        r
    };
    let mut none = renderer(Some(flint_render::stylize::StyleRegistry::empty()));
    assert!(none.styles().names().is_empty());
    let mut builtins = renderer(None);
    let (a, b) = (
        [gpu.frame(&mut none, &world), gpu.frame(&mut none, &world)],
        [
            gpu.frame(&mut builtins, &world),
            gpu.frame(&mut builtins, &world),
        ],
    );
    assert!(a[1] == b[1], "no style registered drew another frame");
    assert!(a[0] == a[1] && b[0] == b[1]);
    for r in [&none, &builtins] {
        assert_eq!(r.style_target_entries(), vec![]);
        assert_eq!(r.gpu_memory().style_targets, 0);
        assert_eq!(r.collect_stats().full_size_targets, 1);
    }
    // And a style switched on makes them, so the counts above can see one
    let mut config = builtins.post_process_config().clone();
    config.styles.set_enabled("invert", true);
    builtins.set_post_process_config(config);
    builtins.ensure_style_resources(gpu.device);
    gpu.frame(&mut builtins, &world);
    let names: Vec<_> = builtins
        .style_target_entries()
        .iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, vec!["style display in"]);
}

/// #297: FXAA switched on through the config alone, as the viewer's scene
/// load, F11 toggle and hot reload do, is drawn on the next frame, the
/// same as when the host builds it first; and so is FXAA turned on after
/// frames drew without it. Before, the frame drew no FXAA until a resize.
#[test]
fn fxaa_set_by_the_config_alone_is_drawn() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let world = box_world();
    // How many bytes two frames differ in
    let differ = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x != y).count();
    let renderer = || {
        SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        )
    };
    let with_fxaa = |renderer: &mut SceneRenderer, on: bool| {
        let mut config = renderer.post_process_config().clone();
        config.fxaa = on;
        renderer.set_post_process_config(config);
    };

    let mut plain = renderer();
    with_fxaa(&mut plain, false);
    let without = gpu.frame(&mut plain, &world);
    assert_eq!(plain.collect_stats().full_size_targets, 0);

    // The host builds it, as F4 does: the reference
    let mut built = renderer();
    with_fxaa(&mut built, true);
    built.ensure_fxaa_resources(gpu.device);
    let reference = gpu.frame(&mut built, &world);
    let smoothed = differ(&without, &reference);
    assert!(smoothed > 0, "FXAA changed none of the cube's edges");

    // The config alone, from the first frame (a scene load)
    let mut loaded = renderer();
    with_fxaa(&mut loaded, true);
    let on_load = gpu.frame(&mut loaded, &world);
    assert_eq!(differ(&on_load, &reference), 0, "on load");
    assert_eq!(loaded.collect_stats().full_size_targets, 1);

    // Off, then on by the config (F11, a hot reload)
    let mut reloaded = renderer();
    with_fxaa(&mut reloaded, false);
    let off = gpu.frame(&mut reloaded, &world);
    assert_eq!(differ(&off, &without), 0, "off");
    with_fxaa(&mut reloaded, true);
    let later = gpu.frame(&mut reloaded, &world);
    assert_eq!(differ(&later, &reference), 0, "turned on later");
    println!("FXAA smooths {smoothed} of {} bytes", without.len());
}

/// #299: two styles of one stage in the two orders draw two pictures, and
/// a scene that orders nothing draws what registration order always drew.
#[test]
fn an_authored_order_rearranges_a_stage() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    // A fresh renderer per frame, so ASCII's cell history starts clean
    let draw = |orders: Option<(f32, f32)>| {
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        let mut config = renderer.post_process_config().clone();
        config.styles.set_enabled("ascii", true);
        config.styles.set_enabled("invert", true);
        if let Some((ascii, invert)) = orders {
            config.styles.set_order("ascii", Some(ascii));
            config.styles.set_order("invert", Some(invert));
        }
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
        gpu.frame(&mut renderer, &FlintWorld::new())
    };
    let default = draw(None);
    let ascii_first = draw(Some((0.0, 1.0)));
    let invert_first = draw(Some((1.0, 0.0)));
    // Registration order is ascii then invert, and stays the default
    assert_eq!(default, ascii_first);
    let differing = ascii_first
        .chunks(4)
        .zip(invert_first.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert!(
        differing > (SIZE * SIZE / 4) as usize,
        "only {differing} pixels differ between the orders"
    );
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

#[test]
fn ascii_draws_one_glyph_per_cell_on_one_grid() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let world = FlintWorld::new();
    let plain = gpu.frame(&mut renderer, &world);
    // An empty world is one flat sky colour, so every cell is the same glyph
    assert!(
        plain.chunks(4).all(|p| p == &plain[..4]),
        "flat sky expected"
    );

    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("ascii", true);
    renderer.set_post_process_config(config.clone());
    renderer.ensure_style_resources(gpu.device);
    let glyphs = gpu.frame(&mut renderer, &world);
    assert_ne!(glyphs, plain, "the style drew nothing");

    // 8-point cells at 1 px per point: 64 / 8 = 8 cells a side, all alike,
    // and each holds a glyph (ink and ground both appear)
    let first = block(&glyphs, 8, 0, 0);
    let shades: std::collections::BTreeSet<&[u8]> = first.chunks(4).collect();
    assert!(shades.len() >= 2, "the cell is one flat colour: {shades:?}");
    for cy in 0..8 {
        for cx in 0..8 {
            assert_eq!(block(&glyphs, 8, cx, cy), first, "cell ({cx}, {cy})");
        }
    }

    // At 2 px per point (a high-DPI window) the cells are 16 px: 4 a side,
    // each the 8 px cell drawn at twice the size
    let doubled = gpu.frame_with(
        &mut renderer,
        &world,
        &flint_render::FrameInputs {
            pixels_per_point: 2.0,
            ..Default::default()
        },
    );
    let big = block(&doubled, 16, 0, 0);
    for cy in 0..4 {
        for cx in 0..4 {
            assert_eq!(block(&doubled, 16, cx, cy), big, "cell ({cx}, {cy}) at 2x");
        }
    }
    for y in 0..16 {
        for x in 0..16 {
            let at = |b: &[u8], w: usize, x: usize, y: usize| b[(y * w + x) * 4..][..4].to_vec();
            assert_eq!(
                at(&big, 16, x, y),
                at(&first, 8, x / 2, y / 2),
                "pixel ({x}, {y})"
            );
        }
    }

    // The ramp and colour options reach the shader: a different ramp
    // draws a different glyph for the same sky, the tint another colour
    config.styles.set_option("ascii", "ramp", "blocks");
    renderer.set_post_process_config(config.clone());
    assert_ne!(block(&gpu.frame(&mut renderer, &world), 8, 0, 0), first);
    config.styles.set_option("ascii", "ramp", "classic");
    config.styles.set_option("ascii", "color", "tint");
    renderer.set_post_process_config(config);
    assert_ne!(block(&gpu.frame(&mut renderer, &world), 8, 0, 0), first);
}

#[test]
fn a_calibrated_ramp_draws_the_glyph_its_cpu_pick_names() {
    // #281: the shader's `ramp_step` over the `ramp_tone` table picks what
    // `GlyphRamp::pick` does. With contrast 0 the tone is 0.5 + brightness
    // everywhere, so each frame is one glyph over the whole grid
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_core::vfs::{self, MemorySource};
    let classic = " .:-=+*#%@";
    let calibrated = flint_render::GlyphSet::builtin()
        .ramp("classic")
        .unwrap()
        .calibrated();
    let order: String = calibrated.glyphs().iter().collect();
    let mut src = MemorySource::new();
    src.insert(
        "fonts/cal.glyphs.toml",
        format!("[ramps.r]\nglyphs = \"{classic}\"\nmap = \"coverage\"\n"),
    );
    // The same glyphs, written in the calibrated order on equal bands: the
    // reference that names each glyph by its band's centre
    src.insert(
        "fonts/ref.glyphs.toml",
        format!("[ramps.r]\nglyphs = \"{order}\"\n"),
    );
    vfs::scoped(std::sync::Arc::new(src), || {
        let world = FlintWorld::new();
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        let mut config = renderer.post_process_config().clone();
        config.styles.set_enabled("ascii", true);
        for (k, v) in [
            ("contrast", 0.0),
            ("hysteresis", 0.0),
            ("smoothing", 0.0),
            ("dither", 0.0),
            ("edges", 0.0),
            ("glow", 0.0),
        ] {
            config.styles.set_param("ascii", k, v);
        }
        config.styles.set_option("ascii", "ramp", "r");
        config.styles.set_option("ascii", "color", "tint");
        config.styles.set_option("ascii", "ground", "black");
        renderer.ensure_style_resources(gpu.device);
        let mut draw = |font: &str, tone: f32| -> Vec<bool> {
            let mut c = config.clone();
            c.styles.set_option("ascii", "font", font);
            c.styles.set_param("ascii", "brightness", tone - 0.5);
            renderer.set_post_process_config(c);
            renderer.reset_style_history();
            let frame = gpu.frame(&mut renderer, &world);
            block(&frame, 8, 3, 3)
                .chunks(4)
                .map(|p| p[..3] != [0, 0, 0])
                .collect()
        };
        let n = calibrated.len();
        let reference: Vec<Vec<bool>> = (0..n)
            .map(|i| draw("ref", (i as f32 + 0.5) / n as f32))
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        let bounds = calibrated.bounds();
        for i in 0..=40 {
            let tone = i as f32 / 40.0;
            // A tone on a band's edge is either side of it after the
            // shader's arithmetic
            if bounds.iter().any(|b| (b - tone).abs() < 1e-3) {
                continue;
            }
            let want = calibrated.step(tone);
            seen.insert(want);
            assert_eq!(
                draw("cal", tone),
                reference[want],
                "tone {tone}: the CPU picks {:?}",
                calibrated.glyphs()[want]
            );
        }
        assert!(seen.len() >= 8, "the sweep crossed most bands: {seen:?}");
    });
}

/// The distinct RGB colours of an RGBA8 frame.
fn colours(pixels: &[u8]) -> std::collections::BTreeSet<[u8; 3]> {
    pixels.chunks(4).map(|p| [p[0], p[1], p[2]]).collect()
}

fn hex_bytes(palette: &flint_render::palette::Palette) -> Vec<[u8; 3]> {
    palette
        .colors()
        .iter()
        .chain(std::iter::once(&palette.background()))
        .map(|c| c.map(|v| (v * 255.0).round() as u8))
        .collect()
}

#[test]
fn ascii_palette_modes_draw_only_the_palettes_colours() {
    use flint_render::palette::Palette;
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let world = FlintWorld::new();
    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("ascii", true);
    config.styles.set_option("ascii", "color", "palette");

    // At a whole-number scale coverage is 0 or 1, so every pixel is a
    // palette ink or its ground, whichever way round the ground puts them
    for (palette, ground) in [
        ("cga", "dim"),
        ("cga", "inverse"),
        ("cga16", "dim"),
        ("amber", "dim"),
        ("phosphor", "inverse"),
    ] {
        config.styles.set_option("ascii", "palette", palette);
        config.styles.set_option("ascii", "ground", ground);
        renderer.set_post_process_config(config.clone());
        renderer.ensure_style_resources(gpu.device);
        let frame = gpu.frame(&mut renderer, &world);
        let allowed = hex_bytes(&Palette::builtin(palette).unwrap());
        let seen = colours(&frame);
        assert!(seen.len() >= 2, "{palette}/{ground}: one flat colour");
        for c in &seen {
            assert!(
                allowed
                    .iter()
                    .any(|a| (0..3).all(|i| a[i].abs_diff(c[i]) <= 1)),
                "{palette}/{ground}: {c:?} is not in the palette {allowed:?}"
            );
        }
    }

    // Mono draws greys only; black ground draws pure black behind glyphs
    config.styles.set_option("ascii", "color", "mono");
    config.styles.set_option("ascii", "ground", "black");
    renderer.set_post_process_config(config.clone());
    let mono = colours(&gpu.frame(&mut renderer, &world));
    assert!(mono.contains(&[0, 0, 0]), "{mono:?}");
    assert!(
        mono.iter().all(|c| c[0] == c[1] && c[1] == c[2]),
        "mono drew colour: {mono:?}"
    );

    // Glow adds light around the glyph, never takes any away
    config.styles.set_option("ascii", "color", "source");
    config.styles.set_option("ascii", "ground", "dim");
    renderer.set_post_process_config(config.clone());
    let plain = gpu.frame(&mut renderer, &world);
    config.styles.set_param("ascii", "glow", 1.0);
    renderer.set_post_process_config(config);
    let glowing = gpu.frame(&mut renderer, &world);
    assert_ne!(plain, glowing, "glow changed nothing");
    assert!(
        plain
            .iter()
            .zip(&glowing)
            .all(|(a, b)| b.saturating_add(1) >= *a),
        "glow darkened a pixel"
    );
}

/// The colour of grid pixel (x, y) in the palette agreement test: 16
/// steps of each channel over the 64x64 target.
fn grid_colour(x: u32, y: u32) -> [f32; 3] {
    let i = y * SIZE + x;
    [i % 16, (i / 16) % 16, i / 256].map(|c| c as f32 / 15.0)
}

const PALETTE_HARNESS: &str = r#"
struct Harness {
    inks: array<vec4<f32>, 32>,
    lab: array<vec4<f32>, 32>,
    // len, chroma, dither, unused
    look: vec4<f32>,
};
@group(0) @binding(0) var<uniform> h: Harness;
fn palette_ink(i: u32) -> vec3<f32> { return h.inks[i].rgb; }
fn palette_ink_lab(i: u32) -> vec3<f32> { return h.lab[i].rgb; }
@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}
@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<u32>(floor(pos.xy));
    let i = p.y * 64u + p.x;
    let c = vec3<f32>(f32(i % 16u), f32((i / 16u) % 16u), f32(i / 256u)) / 15.0;
    let ink = pal_pick(0u, u32(h.look.x), c, h.look.y, h.look.z, vec2<i32>(p));
    // The target is sRGB: hand it linear so its bytes are the display ink
    let lo = ink / 12.92;
    let hi = pow((ink + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(hi, lo, ink <= vec3<f32>(0.04045)), 1.0);
}
"#;

/// `Palette::pick` and `palette.wgsl`'s `pal_pick` give every colour of a
/// grid the same ink, with chroma pushed and dither on (#320). A colour
/// within float noise of a tie (two inks, or the dither threshold) may go
/// either way and is left out.
#[test]
fn the_palette_matcher_agrees_with_its_cpu_reference() {
    use flint_render::palette::{bayer4, oklab, Palette, PALETTE_WGSL};
    use wgpu::util::DeviceExt;
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let device = gpu.device;
    let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("palette harness"),
        source: wgpu::ShaderSource::Wgsl(format!("{PALETTE_WGSL}\n{PALETTE_HARNESS}").into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            }),
        ),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            targets: &[Some(FORMAT.into())],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });

    let mut checked = 0;
    for (name, chroma, dither) in [
        ("cga", 1.0, 0.0),
        ("cga16", 1.0, 0.0),
        ("cga16", 2.0, 0.0),
        ("cga", 1.5, 1.0),
        ("cga16", 2.5, 0.6),
        ("cga-warm", 0.0, 0.0),
    ] {
        let palette = Palette::builtin(name).unwrap();
        let mut data: Vec<f32> = Vec::new();
        let pad = |v: &mut Vec<f32>, rows: Vec<[f32; 3]>| {
            for i in 0..32 {
                let c = rows.get(i).copied().unwrap_or_default();
                v.extend([c[0], c[1], c[2], 0.0]);
            }
        };
        pad(&mut data, palette.colors().to_vec());
        pad(&mut data, palette.lab_colors());
        data.extend([palette.colors().len() as f32, chroma, dither, 0.0]);
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&data),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &gpu.color_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);
        let pixels = gpu.pixels();

        for y in 0..SIZE {
            for x in 0..SIZE {
                let colour = grid_colour(x, y);
                let ([_, _], [d1, d2]) = palette.nearest_two(colour, chroma);
                // A tie between the two nearest, or a share on the
                // dither's threshold, is float noise either side
                let share = d1.sqrt() / (d1.sqrt() + d2.sqrt()).max(1e-6);
                if (d2 - d1).abs() < 1e-5
                    || (dither > 0.0
                        && (share * dither - bayer4([x as i32, y as i32])).abs() < 1e-4)
                {
                    continue;
                }
                let want = palette
                    .pick(colour, chroma, dither, [x as i32, y as i32])
                    .map(|v| (v * 255.0).round() as u8);
                let at = ((y * SIZE + x) * 4) as usize;
                let got = &pixels[at..at + 3];
                assert!(
                    (0..3).all(|i| got[i].abs_diff(want[i]) <= 1),
                    "{name} chroma {chroma} dither {dither}: {colour:?} (lab {:?}) at ({x}, {y}) \
                     is {got:?} on the GPU, {want:?} on the CPU",
                    oklab(colour)
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 6 * 4000, "only {checked} colours compared");
}

/// Cells (8 px) whose pixels differ between two RGBA8 frames.
fn changed_cells(a: &[u8], b: &[u8]) -> usize {
    let n = SIZE as usize / 8;
    (0..n * n)
        .filter(|i| block(a, 8, i % n, i / n) != block(b, 8, i % n, i / n))
        .count()
}

#[test]
fn ascii_holds_its_glyphs_still_under_a_wobbling_camera() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    // A box: its edges cut cells, whose tones sit between the box's and
    // the sky's, on ramp boundaries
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
    bounds.insert("min".into(), vec3([-1.0, -1.0, -1.0]));
    bounds.insert("max".into(), vec3([1.0, 1.0, 1.0]));
    world.set_component(cube, "bounds", bounds.into()).unwrap();

    let run = |temporal: &str| -> Vec<Vec<u8>> {
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        let mut config = renderer.post_process_config().clone();
        config.styles.set_enabled("ascii", true);
        config.styles.set_option("ascii", "temporal", temporal);
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
        (0..24)
            .map(|i| {
                // A camera that wobbles back and forth by a fraction of a
                // cell, as a hand-held or idle-sway camera does
                let mut camera = Camera::default();
                let wobble = if i % 2 == 0 { 0.0 } else { WOBBLE };
                camera.target.x += wobble;
                camera.target.y += wobble;
                renderer.prepare(
                    gpu.device,
                    gpu.queue,
                    &world,
                    &flint_render::FrameInputs::default(),
                );
                renderer.render_to(
                    gpu.device,
                    gpu.queue,
                    &gpu.depth_view,
                    &camera,
                    &gpu.color_view,
                );
                let _ = flint_render::wait_for_gpu(&gpu.device);
                gpu.pixels()
            })
            .collect()
    };
    let flips = |frames: &[Vec<u8>]| -> usize {
        frames[1..]
            .iter()
            .zip(frames)
            .map(|(b, a)| changed_cells(a, b))
            .sum()
    };

    let off = run("off");
    let on = run("on");
    // The first frame has no past: it is exactly the stateless style's
    assert_eq!(on[0], off[0], "the first frame differs with history on");
    let (off_flips, on_flips) = (flips(&off), flips(&on));
    eprintln!("cells changed over 23 frames: off {off_flips}, on {on_flips}");
    assert!(
        off_flips > 0,
        "the wobble moved no glyph; the bench tests nothing"
    );
    assert!(
        on_flips * 4 <= off_flips,
        "history should hold most glyphs still: off {off_flips}, on {on_flips}"
    );
    // The same frames in, the same frames out
    assert_eq!(run("on"), on, "a second run differs");
}

/// How far the wobbling camera's target moves, in metres.
const WOBBLE: f32 = 0.08;

/// Two views of one frame (ADR 0120's comic panels, ADR 0141 section 13):
/// the frame's camera on the left, and on the right the same camera moved
/// round the box ([`right_of`]). Each view's picture is kept, for the test
/// to read after the frame.
struct TwoPanels {
    cameras: Vec<Camera>,
    pictures: std::sync::Arc<std::sync::Mutex<Vec<wgpu::Texture>>>,
}

/// The right panel's camera: `camera` moved to the box's other side.
fn right_of(camera: &Camera) -> Camera {
    let mut right = camera.clone();
    right.position.x = -camera.position.x - 2.0;
    right.position.y += 1.5;
    right
}

impl flint_render::view_composer::ViewComposer for TwoPanels {
    fn name(&self) -> &'static str {
        "two-panels"
    }

    fn page_pass(&self) -> &'static str {
        "Two panels"
    }

    fn bind_scene(&mut self, _: &flint_render::view_composer::ViewSceneCx<'_>) {}

    fn lay_out(&mut self, cx: &flint_render::view_composer::LayOutCx<'_>) -> usize {
        self.cameras = vec![cx.camera.clone(), right_of(cx.camera)];
        2
    }

    fn view(&self, index: usize) -> flint_render::view_composer::View<'_> {
        flint_render::view_composer::View {
            name: ["left", "right"][index],
            size: (SIZE, SIZE),
            camera: self.cameras[index].clone(),
            post: None,
        }
    }

    fn picture(&self, _: &wgpu::Device, view: &wgpu::TextureView) -> Box<dyn std::any::Any + Send> {
        self.pictures.lock().unwrap().push(view.texture().clone());
        Box::new(())
    }

    fn compose(
        &mut self,
        _: &mut flint_render::view_composer::ComposeCx<'_>,
        _: &[&(dyn std::any::Any + Send)],
    ) {
    }
}

/// #1913: ASCII's temporal history in two panels is one history each. The
/// styles are the renderer's, shared by its views, so a style's state from
/// frame to frame trades per view as the panels' targets do
/// (`StylePass::swap_view`), and each view numbers its own frames. Each
/// panel's frames, under a wobbling camera that history holds still, are
/// then the frames that camera draws alone, byte for byte. Before, the
/// panels took turns with one history: neither followed on from its own
/// last frame, and both flickered as with history off.
#[test]
fn ascii_keeps_one_history_a_panel() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut world = FlintWorld::new();
    let cube = world.spawn("cube").unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
    world
        .set_component(cube, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-1.0, -1.0, -1.0]));
    bounds.insert("max".into(), vec3([1.0, 1.0, 1.0]));
    world.set_component(cube, "bounds", bounds.into()).unwrap();

    const FRAMES: usize = 12;
    let camera = |i: usize| {
        let mut camera = Camera::default();
        let wobble = if i.is_multiple_of(2) { 0.0 } else { WOBBLE };
        camera.target.x += wobble;
        camera.target.y += wobble;
        camera
    };
    let renderer = |composer: Option<Box<dyn flint_render::view_composer::ViewComposer>>| {
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig {
                composer,
                ..Default::default()
            },
        );
        let mut config = renderer.post_process_config().clone();
        config.styles.set_enabled("ascii", true);
        config.styles.set_option("ascii", "temporal", "on");
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
        renderer
    };
    let inputs = flint_render::FrameInputs::default();

    // Each camera drawn alone, frame after frame
    let alone = |of: &dyn Fn(usize) -> Camera| -> Vec<Vec<u8>> {
        let mut renderer = renderer(None);
        (0..FRAMES)
            .map(|i| {
                renderer.prepare(gpu.device, gpu.queue, &world, &inputs);
                renderer.render_to(
                    gpu.device,
                    gpu.queue,
                    &gpu.depth_view,
                    &of(i),
                    &gpu.color_view,
                );
                let _ = flint_render::wait_for_gpu(gpu.device);
                gpu.pixels()
            })
            .collect()
    };
    let left_alone = alone(&camera);
    let right_alone = alone(&|i| right_of(&camera(i)));
    assert_ne!(
        left_alone[1], right_alone[1],
        "the two cameras see the same picture; the bench tests nothing"
    );

    // The two as panels of one frame
    let pictures = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut panels = renderer(Some(Box::new(TwoPanels {
        cameras: Vec::new(),
        pictures: pictures.clone(),
    })));
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for i in 0..FRAMES {
        panels.prepare(gpu.device, gpu.queue, &world, &inputs);
        panels.render_frame_to(
            gpu.device,
            gpu.queue,
            &gpu.depth_view,
            &camera(i),
            &gpu.color_view,
            Some(&world),
        );
        let _ = flint_render::wait_for_gpu(gpu.device);
        let pictures = pictures.lock().unwrap();
        assert_eq!(pictures.len(), 2, "each view's picture is made once");
        left.push(read_pixels(gpu.device, gpu.queue, &pictures[0], SIZE));
        right.push(read_pixels(gpu.device, gpu.queue, &pictures[1], SIZE));
    }
    assert_eq!(panels.view_submissions(), 2);
    let cells = |a: &[Vec<u8>], b: &[Vec<u8>]| -> Vec<usize> {
        a.iter().zip(b).map(|(a, b)| changed_cells(a, b)).collect()
    };
    eprintln!(
        "cells unlike the camera alone, by frame: left {:?}, right {:?}",
        cells(&left, &left_alone),
        cells(&right, &right_alone)
    );
    for i in 0..FRAMES {
        assert!(
            left[i] == left_alone[i],
            "frame {i}: the left panel differs from its camera alone ({} cells)",
            changed_cells(&left[i], &left_alone[i])
        );
        assert!(
            right[i] == right_alone[i],
            "frame {i}: the right panel differs from its camera alone ({} cells)",
            changed_cells(&right[i], &right_alone[i])
        );
    }
}

/// Each 8 px cell's mean RGB, row by row.
fn cell_means(frame: &[u8]) -> Vec<[f32; 3]> {
    let n = SIZE as usize / 8;
    (0..n * n)
        .map(|i| {
            let (cx, cy) = (i % n, i / n);
            let mut sum = [0.0f32; 3];
            for y in 0..8 {
                for x in 0..8 {
                    let p = pixel(frame, cx * 8 + x, cy * 8 + y);
                    for c in 0..3 {
                        sum[c] += p[c] as f32 / 64.0;
                    }
                }
            }
            sum
        })
        .collect()
}

#[test]
fn reprojected_history_reads_the_past_of_the_surface_now_in_the_cell() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    // A wall of boxes two metres wide, red and green by turns, at equal
    // luminance: smoothing can't tell a red cell's past from a green one
    // by its jump, so a past read from the wrong surface shows as a hue
    let mut world = FlintWorld::new();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    for i in -12..12 {
        let id = world.spawn(format!("panel_{i}")).unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3([i as f64 * 2.0 + 1.0, 0.0, 0.0]));
        world
            .set_component(id, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-1.0, -12.0, -0.5]));
        bounds.insert("max".into(), vec3([1.0, 12.0, 0.5]));
        world.set_component(id, "bounds", bounds.into()).unwrap();
        let color = if i % 2 == 0 {
            [0.8, 0.2, 0.2]
        } else {
            [0.2, 0.377, 0.2]
        };
        let mut material = toml::Table::new();
        material.insert(
            "color".into(),
            toml::Value::Array(
                color
                    .iter()
                    .map(|&c| c.into())
                    .chain([1.0.into()])
                    .collect(),
            ),
        );
        world
            .set_component(id, "material", material.into())
            .unwrap();
    }

    // Two frames: the camera trucks one panel to the side between them, so
    // every cell's surface last frame was in another cell, and the cell
    // itself last showed the other colour
    let run = |temporal: &str| -> Vec<Vec<u8>> {
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        let mut config = renderer.post_process_config().clone();
        config.styles.set_enabled("ascii", true);
        config.styles.set_option("ascii", "temporal", temporal);
        config.styles.set_option("ascii", "color", "raw");
        config.styles.set_param("ascii", "background", 1.0);
        config.styles.set_param("ascii", "smoothing", 0.95);
        config.styles.set_param("ascii", "hysteresis", 0.0);
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
        [0.0f32, 2.0]
            .iter()
            .map(|&x| {
                let camera = Camera {
                    position: flint_core::Vec3::new(x, 0.0, 12.0),
                    target: flint_core::Vec3::new(x, 0.0, 0.0),
                    ..Camera::default()
                };
                renderer.prepare(
                    gpu.device,
                    gpu.queue,
                    &world,
                    &flint_render::FrameInputs::default(),
                );
                renderer.render_to(
                    gpu.device,
                    gpu.queue,
                    &gpu.depth_view,
                    &camera,
                    &gpu.color_view,
                );
                let _ = flint_render::wait_for_gpu(gpu.device);
                gpu.pixels()
            })
            .collect()
    };
    // Cells whose colour is off the stateless frame's by more than 12 levels
    let wrong = |frames: &[Vec<u8>], truth: &[Vec<u8>]| -> usize {
        cell_means(&frames[1])
            .iter()
            .zip(cell_means(&truth[1]))
            .filter(|(a, b)| (0..3).any(|c| (a[c] - b[c]).abs() > 12.0))
            .count()
    };
    let off = run("off");
    let on = run("on");
    let reproject = run("reproject");
    assert_eq!(reproject[0], off[0], "the first frame differs reprojected");
    assert_ne!(off[0], off[1], "the camera moved nothing");
    let (on_wrong, reproject_wrong) = (wrong(&on, &off), wrong(&reproject, &off));
    eprintln!(
        "cells off the present after a one-panel truck: on {on_wrong}, reproject {reproject_wrong}"
    );
    // Screen-space history smooths most cells towards the other colour
    assert!(
        on_wrong >= 24,
        "screen-space history should show the other panel: {on_wrong}"
    );
    // Reprojected, a cell's past is its own panel, but for the column that
    // came on screen and the cells a panel edge crosses
    assert!(
        reproject_wrong * 3 <= on_wrong,
        "reprojected history should read each surface's own past: on {on_wrong}, reproject {reproject_wrong}"
    );
}

/// The GPU objects the application holds: buffers, bind groups, textures
/// and texture views.
fn held(gpu: &Gpu) -> [usize; 4] {
    let Some(report) = gpu.instance.generate_report() else {
        return [0; 4];
    };
    let hub = report.hub_report();
    [
        hub.buffers.num_kept_from_user,
        hub.bind_groups.num_kept_from_user,
        hub.textures.num_kept_from_user,
        hub.texture_views.num_kept_from_user,
    ]
}

/// #379, #960: at render scale 1 the scene draws into the caller's depth
/// view. The bind groups over it (SSAO's, the composite's, the style
/// mask's) are kept from frame to frame while it is the same view, which
/// wgpu 30 tells by identity (wgpu 23 couldn't, so a host passed an id and
/// a bare view's groups were made every frame), and a new view remakes them
/// once.
#[test]
fn the_callers_depth_view_makes_no_bind_groups_a_frame() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut world = FlintWorld::new();
    let cube = world.spawn("cube").unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
    world
        .set_component(cube, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-1.0, -1.0, -1.0]));
    bounds.insert("max".into(), vec3([1.0, 1.0, 1.0]));
    world.set_component(cube, "bounds", bounds.into()).unwrap();
    // The cube in glyphs, outlined: the style mask runs (#350)
    flint_render::entity_style::set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "ascii",
    )
    .unwrap();

    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let mut config = renderer.post_process_config().clone();
    config.ssao_enabled = true;
    renderer.set_post_process_config(config);

    let frame = |renderer: &mut SceneRenderer, depth: flint_render::DepthTarget<'_>| {
        renderer.prepare(
            gpu.device,
            gpu.queue,
            &world,
            &flint_render::FrameInputs::default(),
        );
        renderer.render_to(
            gpu.device,
            gpu.queue,
            depth,
            &Camera::default(),
            &gpu.color_view,
        );
        let _ = flint_render::wait_for_gpu(gpu.device);
        gpu.pixels()
    };
    let per_frame = |renderer: &mut SceneRenderer, depth: flint_render::DepthTarget<'_>| {
        let before = renderer.post_binds_made();
        let pixels = frame(renderer, depth);
        (renderer.post_binds_made() - before, pixels)
    };

    // A bare view, as every host but the player passed one (#960: on wgpu
    // 23 its groups were made every frame). The first two frames make the
    // groups, the next ones none. Two, not one: ASCII's cell history (#277)
    // ping-pongs a pair of textures, and its group over the depth binds the
    // side it reads, so the second side is first bound on the second frame
    // (#572). The chain itself was made at the first frame, so its own
    // groups are in the first count too.
    let bare = flint_render::DepthTarget::from(&gpu.depth_view);
    frame(&mut renderer, bare);
    assert!(
        renderer.style_mask_draws().is_some_and(|(_, n)| n > 0),
        "the test needs the style mask on"
    );
    let (made_second, _) = per_frame(&mut renderer, bare);
    let kept = renderer.kept_post_binds();
    let steady: Vec<u64> = (0..8).map(|_| per_frame(&mut renderer, bare).0).collect();
    let (_, kept_pixels) = per_frame(&mut renderer, bare);
    // A clone of the view is the same view
    let (made_clone, _) = per_frame(&mut renderer, (&gpu.depth_view.clone()).into());

    // A new depth texture (a resize, say) is a new view: the groups over the
    // depth are made once again over the same two frames, and the old
    // view's dropped rather than piled up
    let depth = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let next_view = depth.create_view(&Default::default());
    let next = flint_render::DepthTarget::from(&next_view);
    let (made_next_first, _) = per_frame(&mut renderer, next);
    let (made_next_second, _) = per_frame(&mut renderer, next);
    let (made_after, next_pixels) = per_frame(&mut renderer, next);
    eprintln!(
        "bind groups a frame: second {made_second} then {steady:?}, a clone {made_clone}, \
         new view {made_next_first} + {made_next_second} then {made_after}; kept {kept} -> {}",
        renderer.kept_post_binds()
    );
    // The new chain's second frame makes the history's second side and the
    // chain's own groups first asked for then (measured: 2)
    assert!(
        made_second <= 2,
        "the second frame made {made_second} bind groups"
    );
    assert!(
        steady.iter().all(|&n| n == 0),
        "a steady frame over the caller's depth made bind groups: {steady:?}"
    );
    assert_eq!(made_clone, 0, "a clone of the view is the same view");
    assert!(
        made_next_first >= 3,
        "a new view remakes SSAO's, the composite's and the mask's groups, made {made_next_first}"
    );
    assert!(
        made_next_second <= 1,
        "only the history's second side waits for the second frame, made {made_next_second}"
    );
    assert_eq!(made_after, 0);
    assert_eq!(
        renderer.kept_post_binds(),
        kept,
        "the old view's groups were kept"
    );
    assert_eq!(
        next_pixels, kept_pixels,
        "groups made again drew a different frame"
    );
}

/// #960: the style mask's per-draw buffer grows with the styled draws (16,
/// 32, 64, 128 slots). Its bind group was keyed on an id taken with each
/// buffer, so every growth left the last buffer's group, and the buffer it
/// held, in the chain's cache until a resize. Keyed on the buffer itself,
/// the new group takes the old one's place.
#[test]
fn a_grown_mask_buffer_leaves_no_bind_group_behind() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let styles = flint_render::stylize::StyleRegistry::new();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut world = FlintWorld::new();
    let spawn = |world: &mut FlintWorld, i: usize| {
        let cube = world.spawn(format!("cube {i:03}")).unwrap();
        // A 12-wide grid on the ground under the default camera
        let (x, z) = ((i % 12) as f64 - 5.5, (i / 12) as f64 - 4.5);
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3([x * 0.4, 0.0, z * 0.4]));
        world
            .set_component(cube, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-0.15, -0.15, -0.15]));
        bounds.insert("max".into(), vec3([0.15, 0.15, 0.15]));
        world.set_component(cube, "bounds", bounds.into()).unwrap();
        flint_render::entity_style::set_entity_style(world, &styles, cube, "ascii").unwrap();
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let frame = |renderer: &mut SceneRenderer, world: &FlintWorld| {
        renderer.prepare(
            gpu.device,
            gpu.queue,
            world,
            &flint_render::FrameInputs::default(),
        );
        renderer.render_to(
            gpu.device,
            gpu.queue,
            &gpu.depth_view,
            &Camera::default(),
            &gpu.color_view,
        );
        let _ = flint_render::wait_for_gpu(gpu.device);
    };
    let mut kept = Vec::new();
    let mut spawned = 0;
    for count in [8, 24, 48, 100] {
        while spawned < count {
            spawn(&mut world, spawned);
            spawned += 1;
        }
        // Three frames a size: the history's second side and the grown
        // buffer's first frame are made, the third is steady
        for _ in 0..3 {
            frame(&mut renderer, &world);
        }
        let masked = renderer.style_mask_draws().map_or(0, |(_, n)| n);
        kept.push((count, masked, renderer.kept_post_binds()));
    }
    eprintln!("(cubes, masked draws, kept bind groups): {kept:?}");
    assert!(
        kept.last().is_some_and(|&(_, masked, _)| masked > 64),
        "the test needs the mask buffer grown past 64 slots: {kept:?}"
    );
    let first = kept[0].2;
    assert!(
        kept.iter().all(|&(_, _, n)| n == first),
        "each growth of the mask's buffer left a bind group behind: {kept:?}"
    );
}

#[test]
fn a_script_set_style_animates_without_allocating_and_clears_exactly() {
    let Some(gpu) = gpu_alone() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let mut world = FlintWorld::new();
    let cube = world.spawn("cube").unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
    world
        .set_component(cube, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-1.0, -1.0, -1.0]));
    bounds.insert("max".into(), vec3([1.0, 1.0, 1.0]));
    world.set_component(cube, "bounds", bounds.into()).unwrap();

    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let plain = gpu.frame(&mut renderer, &world);

    // What set_entity_style does: the cube, and only the cube, in glyphs
    flint_render::entity_style::set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "ascii",
    )
    .unwrap();
    let styled = gpu.frame(&mut renderer, &world);
    assert_ne!(styled, plain, "the style drew nothing");
    assert_eq!(
        styled[..4],
        plain[..4],
        "the sky's corner should stay smooth"
    );

    // Warm up (the mask target and the first binds), then animate the
    // cell and glow every frame, as a script tweening them would
    let animate = |renderer: &mut SceneRenderer, world: &mut FlintWorld, i: usize| {
        let t = i as f64 / 24.0;
        flint_render::entity_style::set_style_param(
            world,
            &flint_render::stylize::StyleRegistry::new(),
            cube,
            "cell",
            (6.0 + 6.0 * t).into(),
        )
        .unwrap();
        flint_render::entity_style::set_style_param(
            world,
            &flint_render::stylize::StyleRegistry::new(),
            cube,
            "glow",
            t.into(),
        )
        .unwrap();
        gpu.frame(renderer, world)
    };
    animate(&mut renderer, &mut world, 0);
    let (binds, objects) = (renderer.kept_post_binds(), held(&gpu));
    let mut seen = std::collections::BTreeSet::new();
    for i in 1..=24 {
        seen.insert(animate(&mut renderer, &mut world, i));
    }
    eprintln!(
        "24 animated frames: {} distinct, post binds {binds} -> {}, held {objects:?} -> {:?}",
        seen.len(),
        renderer.kept_post_binds(),
        held(&gpu)
    );
    assert!(seen.len() > 4, "the animation changed nothing on screen");
    assert_eq!(
        renderer.kept_post_binds(),
        binds,
        "a param change kept a new bind group"
    );
    assert_eq!(
        held(&gpu),
        objects,
        "a param change left GPU objects behind"
    );

    // What clear_entity_style does: the plain frame, byte for byte
    assert!(flint_render::entity_style::clear_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
    ));
    assert_eq!(gpu.frame(&mut renderer, &world), plain);
}

#[test]
fn a_blend_fades_and_dissolves_an_entity_into_ascii() {
    let Some(gpu) = gpu_alone() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::entity_style::{set_entity_style, set_style_param};
    let mut world = FlintWorld::new();
    let cube = world.spawn("cube").unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
    world
        .set_component(cube, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-2.5, -2.5, -2.5]));
    bounds.insert("max".into(), vec3([2.5, 2.5, 2.5]));
    world.set_component(cube, "bounds", bounds.into()).unwrap();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let plain = gpu.frame(&mut renderer, &world);
    set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "ascii",
    )
    .unwrap();
    // Small cells, so a 64-pixel cube holds enough of them to dissolve
    set_style_param(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "cell",
        4.0.into(),
    )
    .unwrap();
    let full = gpu.frame(&mut renderer, &world);
    assert_ne!(full, plain);

    let at = |renderer: &mut SceneRenderer, world: &mut FlintWorld, b: f64| {
        set_style_param(
            world,
            &flint_render::stylize::StyleRegistry::new(),
            cube,
            "blend",
            b.into(),
        )
        .unwrap();
        gpu.frame(renderer, world)
    };
    assert_eq!(
        at(&mut renderer, &mut world, 0.0),
        plain,
        "blend 0 is the entity's own shading"
    );
    assert_eq!(
        at(&mut renderer, &mut world, 1.0),
        full,
        "blend 1 is the full style"
    );

    // Fade: every pixel that differs lies between the two, none outside
    let half = at(&mut renderer, &mut world, 0.5);
    let styled_px = plain
        .chunks(4)
        .zip(full.chunks(4))
        .filter(|(p, f)| p != f)
        .count();
    let mut between = 0;
    for ((p, f), h) in plain.chunks(4).zip(full.chunks(4)).zip(half.chunks(4)) {
        if p == f {
            assert_eq!(h, p, "a pixel the style never touches changed");
            continue;
        }
        let inside = (0..3).all(|c| {
            let (lo, hi) = (p[c].min(f[c]), p[c].max(f[c]));
            h[c].saturating_add(1) >= lo && h[c] <= hi.saturating_add(1)
        });
        assert!(inside, "a faded pixel {h:?} left the span {p:?}..{f:?}");
        between += (h != p && h != f) as usize;
    }
    eprintln!("fade 0.5: {between} of {styled_px} styled pixels between the two");
    assert!(between * 2 > styled_px, "the fade mixed too few pixels");

    // Dissolve: each pixel is wholly one or the other, and more cells
    // turn as the blend rises
    set_style_param(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "transition",
        "dissolve".into(),
    )
    .unwrap();
    let mut turned = Vec::new();
    for b in [0.25, 0.5, 0.75] {
        let frame = at(&mut renderer, &mut world, b);
        let mut glyph = 0;
        for ((p, f), d) in plain.chunks(4).zip(full.chunks(4)).zip(frame.chunks(4)) {
            assert!(d == p || d == f, "dissolve drew a mixed pixel");
            glyph += (p != f && d == f) as usize;
        }
        turned.push(glyph);
    }
    eprintln!("dissolve 0.25/0.5/0.75 of {styled_px}: {turned:?}");
    assert!(turned[0] < turned[1] && turned[1] < turned[2], "{turned:?}");
    assert!(turned[0] > 0 && turned[2] < styled_px, "{turned:?}");

    // A ramp allocates nothing: the blend is a mask channel, not a variant
    let (binds, objects) = (renderer.kept_post_binds(), held(&gpu));
    // and (#400) 0 -> 1 -> 0 keeps one id throughout, though at 0 the
    // style asks for nothing and its pass and the mask are skipped
    let names = |r: &SceneRenderer| {
        r.style_ids()
            .iter()
            .map(|(id, n)| (id, n.to_string()))
            .collect::<Vec<_>>()
    };
    let ids = names(&renderer);
    assert_eq!(ids.len(), 1);
    for i in (0..=12).chain((0..12).rev()) {
        let b = i as f64 / 12.0;
        let frame = at(&mut renderer, &mut world, b);
        assert_eq!(names(&renderer), ids, "a blend step made a variant");
        assert_eq!(
            renderer.style_ids().requests("ascii"),
            i > 0,
            "blend {b}: the style is on only above 0"
        );
        if i == 0 {
            assert_eq!(frame, plain, "the skipped style changed a pixel");
        }
    }
    assert_eq!(renderer.kept_post_binds(), binds);
    assert_eq!(held(&gpu), objects, "a blend ramp left GPU objects behind");
    // ASCII blends itself (#396): the framework's cross-fade never ran
    assert_eq!(renderer.style_fade_runs(), 0, "ASCII was cross-faded twice");
}

/// #396: a per-entity style with no blend code of its own (pencil) fades
/// with `blend`, the framework cross-fading its output back toward its
/// input: blend 0 is the entity's own shading, 1 the full style, and 0.5
/// lands every styled pixel halfway between the two. Fully styled, the
/// cross-fade isn't drawn at all, and a ramp allocates nothing.
#[test]
fn a_style_with_no_blend_code_fades_by_the_framework() {
    let Some(gpu) = gpu_alone() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::entity_style::{set_entity_style, set_style_param};
    let mut world = FlintWorld::new();
    let cube = world.spawn("cube").unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
    world
        .set_component(cube, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-2.5, -2.5, -2.5]));
    bounds.insert("max".into(), vec3([2.5, 2.5, 2.5]));
    world.set_component(cube, "bounds", bounds.into()).unwrap();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let plain = gpu.frame(&mut renderer, &world);
    set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "pencil",
    )
    .unwrap();
    let full = gpu.frame(&mut renderer, &world);
    assert_ne!(full, plain, "pencil drew nothing");
    assert_eq!(
        renderer.style_fade_runs(),
        0,
        "a full blend was cross-faded"
    );

    let at = |renderer: &mut SceneRenderer, world: &mut FlintWorld, b: f64| {
        set_style_param(
            world,
            &flint_render::stylize::StyleRegistry::new(),
            cube,
            "blend",
            b.into(),
        )
        .unwrap();
        gpu.frame(renderer, world)
    };
    let close = |a: &[u8], b: &[u8]| a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 1);
    // At 0 pencil is off (#400): no pass, no cross-fade, the plain frame
    let none = at(&mut renderer, &mut world, 0.0);
    assert_eq!(none, plain, "blend 0 is the entity's own shading");
    assert_eq!(renderer.style_fade_runs(), 0, "blend 0 was cross-faded");
    assert_eq!(
        at(&mut renderer, &mut world, 1.0),
        full,
        "blend 1 is the full style, byte for byte"
    );

    // Every pixel pencil touches lands near the midpoint in linear light
    // (an sRGB target blends there); none it doesn't touch moves
    let to_linear = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let half = at(&mut renderer, &mut world, 0.5);
    assert!(renderer.style_fade_runs() > 0, "the cross-fade never ran");
    let (mut styled_px, mut worst) = (0, 0.0f32);
    for ((p, f), h) in plain.chunks(4).zip(full.chunks(4)).zip(half.chunks(4)) {
        if p == f {
            assert!(close(h, p), "a pixel the style never touches changed");
            continue;
        }
        styled_px += 1;
        for c in 0..3 {
            let mid = 0.5 * (to_linear(p[c]) + to_linear(f[c]));
            worst = worst.max((to_linear(h[c]) - mid).abs());
        }
    }
    eprintln!("fade 0.5 over {styled_px} styled pixels: worst {worst:.4} from the midpoint");
    assert!(styled_px > 100, "pencil styled only {styled_px} pixels");
    assert!(worst < 0.02, "a pixel strayed {worst} from the midpoint");

    // A ramp allocates nothing: the table and binds are made once
    at(&mut renderer, &mut world, 0.25);
    let (binds, objects) = (renderer.kept_post_binds(), held(&gpu));
    for i in 0..12 {
        at(&mut renderer, &mut world, i as f64 / 12.0);
    }
    assert_eq!(renderer.kept_post_binds(), binds);
    assert_eq!(held(&gpu), objects, "a blend ramp left GPU objects behind");
}

/// #398: a small prop's dissolve turns `blend` of its cells wherever it
/// sits. A box of about 6x5 cells is slid across the grid a part of a cell
/// at a time; at each place its cells (those its full style changes) and
/// its turned cells (those drawn as the full style) are counted. On the
/// order alone a 6x5 prop turned 30-73% of its cells at 0.5 by where it
/// sat; ranked among its own cells it turns half of them ([`turns_half`]).
/// In 4-pixel cells every pixel is a lattice sample, so no cell is a
/// sliver (#554's test is).
#[test]
fn a_small_props_dissolve_turns_blend_of_its_cells_wherever_it_sits() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    turns_half(&dissolve_shares(&gpu, &DissolveBench::BOX));
}

/// #554: the cells the 16 lattice samples miss are ranked too. In 8-pixel
/// cells the samples are 2 pixels apart, so a tilted box's slanted edges
/// leave slivers of a pixel or so in cells no sample of it lands in. Those
/// cells took their place in the raw order, which isn't balanced against
/// the ranked cells, so a prop turned a cell or two more or fewer than
/// half. Each of the variant's cells is now found from its pixels, so at
/// every place half of them turn.
#[test]
fn a_dissolve_ranks_the_sliver_cells_between_the_lattice_samples() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    turns_half(&dissolve_shares(&gpu, &DissolveBench::TILTED));
}

/// Every place's (cells, turned) at blend 0.5 is exactly half. The ranks
/// are (k + 0.5) / n, so for an odd n the middle cell's is 0.5 itself, and
/// it turns or not by the blend's last bit in the mask (0.5 is stored as
/// 32768 / 65535, a hair over, so it turns): either half is exact.
fn turns_half(shares: &[(usize, usize)]) {
    let off: Vec<_> = shares
        .iter()
        .enumerate()
        .filter(|(_, &(cells, turned))| turned != cells / 2 && turned != cells.div_ceil(2))
        .collect();
    assert!(
        off.is_empty(),
        "places whose (cells, turned) at blend 0.5 aren't half: {off:?}"
    );
}

/// A box slid across the grid for [`dissolve_shares`].
struct DissolveBench {
    /// ASCII's cell, points (the frame has one pixel a point)
    cell: usize,
    /// Places to measure
    steps: usize,
    /// The box's half extents
    half: [f64; 3],
    /// Its rotation, degrees
    rotation: [f64; 3],
    /// Screen right and up of the first place, and the step of each
    start: [f64; 2],
    step: [f64; 2],
    /// The cells it should cover at every place
    cells: std::ops::RangeInclusive<usize>,
}

impl DissolveBench {
    /// #398's box: about 6x5 cells of 4 pixels, facing the camera, slid
    /// over 40 places
    const BOX: DissolveBench = DissolveBench {
        cell: 4,
        steps: 40,
        half: [4.5, 1.6, 0.8],
        rotation: [0.0, 45.0, 0.0],
        start: [-1.3, -0.8],
        step: [0.23, 0.14],
        cells: 20..=48,
    };
    /// #554's: in 8-pixel cells, and tilted so its edges slant across them
    const TILTED: DissolveBench = DissolveBench {
        cell: 8,
        steps: 24,
        half: [8.0, 4.0, 1.0],
        rotation: [18.0, 45.0, 14.0],
        start: [-0.9, -0.6],
        step: [0.17, 0.11],
        cells: 16..=56,
    };
}

/// Slides `bench`'s box across the grid a part of a cell at a time and, at
/// each place, counts its cells (those its full style changes) and those
/// turned at blend 0.5 (drawn as the full style). The places run past 32
/// dissolves switched on and off in one renderer, which once wrapped the
/// glyph pass's bind key onto a stale rank texture (#398).
fn dissolve_shares(gpu: &Gpu, bench: &DissolveBench) -> Vec<(usize, usize)> {
    use flint_render::entity_style::{set_entity_style, set_style_param};
    let cell_px = bench.cell;
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let mut shares = Vec::new();
    let mut binds = None;
    for step in 0..bench.steps {
        let mut world = FlintWorld::new();
        let prop = world.spawn("prop").unwrap();
        let mut transform = toml::Table::new();
        // Across the screen (the default camera looks down (-1, -1, -1), so
        // (1, 0, -1) is its right) and up, by uneven steps, so the prop
        // meets the cell grid (and the noise) at a new phase each time
        let across = bench.start[0] + step as f64 * bench.step[0];
        let up = bench.start[1] + (step * 7 % 12) as f64 * bench.step[1];
        transform.insert(
            "position".into(),
            vec3([
                across * std::f64::consts::FRAC_1_SQRT_2,
                up,
                -across * std::f64::consts::FRAC_1_SQRT_2,
            ]),
        );
        // Turned to face the camera (or tilted off it), and wide: the frame
        // is squeezed to the camera's 16:9
        transform.insert("rotation".into(), vec3(bench.rotation));
        world
            .set_component(prop, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        let [hx, hy, hz] = bench.half;
        bounds.insert("min".into(), vec3([-hx, -hy, -hz]));
        bounds.insert("max".into(), vec3([hx, hy, hz]));
        world.set_component(prop, "bounds", bounds.into()).unwrap();
        let plain = gpu.frame(&mut renderer, &world);
        set_entity_style(
            &mut world,
            &flint_render::stylize::StyleRegistry::new(),
            prop,
            "ascii",
        )
        .unwrap();
        set_style_param(
            &mut world,
            &flint_render::stylize::StyleRegistry::new(),
            prop,
            "cell",
            (cell_px as f64).into(),
        )
        .unwrap();
        let full = gpu.frame(&mut renderer, &world);
        set_style_param(
            &mut world,
            &flint_render::stylize::StyleRegistry::new(),
            prop,
            "transition",
            "dissolve".into(),
        )
        .unwrap();
        set_style_param(
            &mut world,
            &flint_render::stylize::StyleRegistry::new(),
            prop,
            "blend",
            0.5.into(),
        )
        .unwrap();
        let half = gpu.frame(&mut renderer, &world);
        // 64 / 4 or 64 / 8: the grid starts at the frame's corner
        let cells = SIZE as usize / cell_px;
        let (mut member, mut turned) = (0usize, 0usize);
        for cy in 0..cells {
            for cx in 0..cells {
                let (mut styled, mut glyph, mut mixed, mut n) = (false, false, 0, 0usize);
                for py in cy * cell_px..(cy + 1) * cell_px {
                    for px in cx * cell_px..(cx + 1) * cell_px {
                        let (p, f, h) = (
                            pixel(&plain, px, py),
                            pixel(&full, px, py),
                            pixel(&half, px, py),
                        );
                        if h != p && h != f {
                            mixed += 1;
                        }
                        styled |= p != f;
                        glyph |= p != f && h == f;
                        n += (p != f) as usize;
                    }
                }
                // A cell turns whole or not at all. A turned cell's line
                // glyph can still differ from the full style's, since the
                // edge passes give a line to whichever of two cells is drawn
                // (#910), and at 0.5 its neighbour may not be
                assert!(
                    mixed == 0 || (glyph && bench.cell > 4),
                    "step {step}: cell {cx},{cy} drew {mixed} of its {n} styled pixels \
                     as neither the scene nor the style"
                );
                member += styled as usize;
                turned += glyph as usize;
            }
        }
        assert!(
            bench.cells.contains(&member),
            "the prop should cover {:?} cells: {member} at step {step}",
            bench.cells
        );
        shares.push((member, turned));
        // Switching the dissolve on and off makes nothing new
        let kept = renderer.kept_post_binds();
        assert_eq!(
            *binds.get_or_insert(kept),
            kept,
            "step {step} kept more binds"
        );
    }
    eprintln!("cells, turned at blend 0.5: {shares:?}");
    shares
}

/// #335: two entities in one frame draw in two glyph sets. The right cube
/// names a set whose every glyph is solid ink in tall 4x8 cells: tinted
/// red, all of its pixels turn red, while the left cube, in the built-in
/// letters, keeps its ground between glyphs and doesn't change a pixel.
#[test]
fn two_entities_draw_in_two_glyph_sets_in_one_frame() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    use flint_core::vfs::{self, MemorySource};
    use flint_render::entity_style::{set_entity_style, set_style_param};
    let mut src = MemorySource::new();
    let solid = "####\n".repeat(8);
    src.insert("fonts/solid.txt", format!("== #\n{solid}"));
    src.insert(
        "fonts/solid.glyphs.toml",
        "[font]\nfile = \"solid.txt\"\ncell = [4, 8]\n[ramps.ink]\nglyphs = \"#\"\n\
         [edges]\nhorizontal = \"#\"\nvertical = \"#\"\ndiagonal = \"#\"\nantidiagonal = \"#\"\n",
    );
    vfs::scoped(std::sync::Arc::new(src), || {
        let mut world = FlintWorld::new();
        boxed(&mut world, "left", 1.0, 0.0, None);
        boxed(&mut world, "right", 1.0, 0.0, None);
        let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
        for (name, x) in [("left", -2.2), ("right", 2.2)] {
            let id = world.get_id(name).unwrap();
            let mut transform = toml::Table::new();
            transform.insert("position".into(), vec3([x, 0.0, 0.0]));
            transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
            world
                .set_component(id, "transform", transform.into())
                .unwrap();
            set_entity_style(
                &mut world,
                &flint_render::stylize::StyleRegistry::new(),
                id,
                "ascii",
            )
            .unwrap();
            set_style_param(
                &mut world,
                &flint_render::stylize::StyleRegistry::new(),
                id,
                "cell",
                4.0.into(),
            )
            .unwrap();
            set_style_param(
                &mut world,
                &flint_render::stylize::StyleRegistry::new(),
                id,
                "color",
                "tint".into(),
            )
            .unwrap();
            set_style_param(
                &mut world,
                &flint_render::stylize::StyleRegistry::new(),
                id,
                "tint",
                vec3([1.0, 0.0, 0.0]),
            )
            .unwrap();
            set_style_param(
                &mut world,
                &flint_render::stylize::StyleRegistry::new(),
                id,
                "outline",
                0.0.into(),
            )
            .unwrap();
            set_style_param(
                &mut world,
                &flint_render::stylize::StyleRegistry::new(),
                id,
                "min_coverage",
                0.0.into(),
            )
            .unwrap();
        }
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        let letters = gpu.frame(&mut renderer, &world);
        let right = world.get_id("right").unwrap();
        set_style_param(
            &mut world,
            &flint_render::stylize::StyleRegistry::new(),
            right,
            "font",
            "solid".into(),
        )
        .unwrap();
        let fonts = gpu.frame(&mut renderer, &world);
        assert_eq!(renderer.style_ids().len(), 2, "one id each");

        // Per half: pixels the style inked red, and red-tinted pixels that
        // aren't solid red (ground between glyphs, or a glyph's edge)
        let side = |frame: &[u8], right: bool| {
            let (mut red, mut ground) = (0, 0);
            for (i, p) in frame.chunks(4).enumerate() {
                if ((i % SIZE as usize) >= SIZE as usize / 2) != right {
                    continue;
                }
                let tinted = p[1] < 8 && p[2] < 8;
                red += (tinted && p[0] > 250) as usize;
                ground += (tinted && p[0] <= 250) as usize;
            }
            (red, ground)
        };
        let half = |frame: &[u8], right: bool| -> Vec<u8> {
            frame
                .chunks(SIZE as usize * 4)
                .flat_map(|row| {
                    let mid = row.len() / 2;
                    if right {
                        row[mid..].to_vec()
                    } else {
                        row[..mid].to_vec()
                    }
                })
                .collect()
        };
        let (letters_red, letters_ground) = side(&letters, true);
        let (solid_red, solid_ground) = side(&fonts, true);
        eprintln!(
            "right cube: letters {letters_red} ink / {letters_ground} ground, \
             solid {solid_red} ink / {solid_ground} ground"
        );
        assert!(
            letters_ground > letters_red / 4,
            "letters leave ground showing"
        );
        assert!(
            solid_red > letters_red + letters_ground / 2,
            "the solid set inks the cube"
        );
        assert!(
            solid_ground * 20 < solid_red,
            "almost nothing of it is ground"
        );
        assert_eq!(
            half(&fonts, false),
            half(&letters, false),
            "the left cube's letters don't change"
        );
    });
}

/// How far `scene` is from whole `cell`-pixel cells: over every grid
/// offset (0..cell on each axis), the least sum, block by block, of the
/// pixels on the block's minority side (0 = every block all scene or all
/// glyph).
fn part_cell_pixels(scene: &[bool], cell: usize) -> usize {
    let n = SIZE as usize;
    let mut best = usize::MAX;
    for oy in 0..cell {
        for ox in 0..cell {
            let mut blocks = std::collections::HashMap::<(usize, usize), (usize, usize)>::new();
            for (i, s) in scene.iter().enumerate() {
                let b = ((i % n + cell - ox) / cell, (i / n + cell - oy) / cell);
                let e = blocks.entry(b).or_default();
                if *s {
                    e.0 += 1;
                } else {
                    e.1 += 1;
                }
            }
            best = best.min(blocks.values().map(|(a, b)| *a.min(b)).sum());
        }
    }
    best
}

/// #338: `silhouette = "cell"` makes a per-entity silhouette of whole
/// glyphs: every 8x8 cell is all scene or all glyph, where the pixel
/// silhouette cuts cells, and a dropped cell shows the scene, not the
/// cube's own shading. The mask misses a few of the cube's grazing
/// silhouette pixels (its depth tolerance; they pass through as they are in
/// both modes), and a dropped pixel whose nearest scene sample is one of
/// them takes its colour, so the cell frame gets a budget of twice those.
#[test]
fn a_cell_silhouette_draws_every_edge_cell_whole_or_not_at_all() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::entity_style::{set_entity_style, set_style_param};
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let empty = gpu.frame(&mut renderer, &FlintWorld::new());
    let mut world = box_world();
    let plain = gpu.frame(&mut renderer, &world);
    let cube = world.get_id("cube").unwrap();
    set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "ascii",
    )
    .unwrap();
    set_style_param(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "cell",
        8.0.into(),
    )
    .unwrap();
    let pixel = gpu.frame(&mut renderer, &world);
    set_style_param(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        cube,
        "silhouette",
        "cell".into(),
    )
    .unwrap();
    let cell = gpu.frame(&mut renderer, &world);

    // A pixel shows the scene where it is (near enough) the empty frame's
    let scene = |frame: &[u8]| -> Vec<bool> {
        frame
            .chunks(4)
            .zip(empty.chunks(4))
            .map(|(p, e)| (0..3).all(|c| p[c].abs_diff(e[c]) <= 2))
            .collect()
    };
    let cube_px: Vec<bool> = scene(&plain).iter().map(|s| !s).collect();
    let covered = cube_px.iter().filter(|c| **c).count();
    // The cube's pixels a frame leaves exactly as they were: its own shading
    let unchanged = |frame: &[u8]| -> usize {
        (0..cube_px.len())
            .filter(|&i| cube_px[i] && plain[i * 4..i * 4 + 4] == frame[i * 4..i * 4 + 4])
            .count()
    };
    let missed = unchanged(&pixel);
    let pixel_part = part_cell_pixels(&scene(&pixel), 8);
    let cell_part = part_cell_pixels(&scene(&cell), 8);
    eprintln!(
        "cube {covered} px, {missed} unmasked; part-cell px: pixel silhouette {pixel_part}, cell {cell_part}"
    );
    assert!(covered > 400, "the cube fills the middle of the frame");
    assert!(missed < 20, "the mask covers the cube");
    assert!(
        pixel_part > 4 * missed,
        "the pixel silhouette cuts cells (the test's control)"
    );
    assert!(
        cell_part <= 2 * missed,
        "a cell silhouette leaves part cells"
    );
    assert_eq!(
        unchanged(&cell),
        missed,
        "a dropped cell left the cube's own shading"
    );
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

/// The pixels whose red, green and blue differ: `edges_view` paints edges
/// in hues and everything else in grey.
fn coloured(pixels: &[u8]) -> Vec<bool> {
    pixels
        .chunks(4)
        .map(|p| p[0].abs_diff(p[1]) > 8 || p[1].abs_diff(p[2]) > 8 || p[0].abs_diff(p[2]) > 8)
        .collect()
}

/// #301: the shared geometry edges. `edges_view` draws them; a user style
/// asking for them (`inputs = ["edges"]`) in the same frame reads the very
/// same texture; and however many styles ask, a frame draws the edge pass
/// once, and a frame where none asks draws it not at all.
#[test]
fn two_styles_share_one_edge_pass_a_frame() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    // A user style that paints white where the shared edges say edge
    let dir = std::env::temp_dir().join(format!("flint-edges-301-{}", std::process::id()));
    let styles = dir.join("styles");
    std::fs::create_dir_all(&styles).unwrap();
    std::fs::write(
        styles.join("utest_edge_ink.shader.toml"),
        "version = 1\nname = \"utest_edge_ink\"\nshader = \"utest_edge_ink.wgsl\"\ninputs = [\"edges\"]\n",
    )
    .unwrap();
    std::fs::write(
        styles.join("utest_edge_ink.wgsl"),
        "fn style(p: StylePixel) -> vec4<f32> {\n    \
         return vec4<f32>(vec3<f32>(select(0.0, 1.0, flint_edge(p.uv) >= 1.0)), 1.0);\n}\n",
    )
    .unwrap();
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&dir);
    assert!(messages.is_empty(), "{messages:?}");
    let ink = registry
        .find("utest_edge_ink")
        .expect("the user style registered");
    assert!(ink.needs_edges());

    let world = box_world();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry.clone());
    let set = |renderer: &mut SceneRenderer, f: &dyn Fn(&mut flint_render::PostProcessConfig)| {
        let mut config = renderer.post_process_config().clone();
        f(&mut config);
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
    };

    // No style asks: no pass
    gpu.frame(&mut renderer, &world);
    assert_eq!(renderer.style_edge_runs(), 0, "drawn with no style asking");
    set(&mut renderer, &|c| c.styles.set_enabled("invert", true));
    gpu.frame(&mut renderer, &world);
    assert_eq!(renderer.style_edge_runs(), 0, "invert doesn't need edges");

    // edges_view alone: one pass a frame, and the box's outline in hues
    set(&mut renderer, &|c| {
        c.styles.set_enabled("invert", false);
        c.styles.set_enabled("edges_view", true);
        c.styles.set_param("edges_view", "ghost", 0.0);
    });
    let viewed = gpu.frame(&mut renderer, &world);
    assert_eq!(renderer.style_edge_runs(), 1);
    let edges = coloured(&viewed);
    let count = edges.iter().filter(|&&e| e).count();
    eprintln!("edge pixels: {count} of {}", SIZE * SIZE);
    assert!(count > 30, "only {count} edge pixels around a box");
    assert!(
        count < (SIZE * SIZE / 3) as usize,
        "{count} edge pixels: the box's faces are lit up, not outlined"
    );
    // The two pixels at each border are never edges (degenerate normals)
    let size = SIZE as usize;
    for (i, &e) in edges.iter().enumerate() {
        let (x, y) = (i % size, i / size);
        if x < 2 || y < 2 || x >= size - 2 || y >= size - 2 {
            assert!(!e, "border pixel {x},{y} is an edge");
        }
    }
    // Several directions: a box's outline isn't one hue
    let hues: std::collections::BTreeSet<[u8; 3]> = viewed
        .chunks(4)
        .zip(&edges)
        .filter(|(_, &e)| e)
        .map(|(p, _)| [p[0] / 64, p[1] / 64, p[2] / 64])
        .collect();
    assert!(hues.len() >= 2, "every edge has one direction: {hues:?}");

    // Both styles on: still one pass a frame, over several frames
    set(&mut renderer, &|c| {
        c.styles.set_enabled("utest_edge_ink", true)
    });
    let before = renderer.style_edge_runs();
    let mut both = Vec::new();
    for _ in 0..3 {
        both = gpu.frame(&mut renderer, &world);
    }
    assert_eq!(
        renderer.style_edge_runs() - before,
        3,
        "two styles reading the edges drew the pass more than once a frame"
    );
    // The user style ran after edges_view and saw the same texture: its
    // white is exactly edges_view's hues
    let inked: Vec<bool> = both.chunks(4).map(|p| p[0] > 127).collect();
    let disagree = inked.iter().zip(&edges).filter(|(a, b)| a != b).count();
    assert_eq!(disagree, 0, "the two styles read different edges");

    // Both off: the pass stops
    set(&mut renderer, &|c| {
        c.styles.set_enabled("utest_edge_ink", false);
        c.styles.set_enabled("edges_view", false);
    });
    let after = renderer.style_edge_runs();
    gpu.frame(&mut renderer, &world);
    assert_eq!(
        renderer.style_edge_runs(),
        after,
        "drawn after every style let go"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// #952 (#484's fix, carried into the shared pass by #743): a crease in
/// the shared edges is the two pixels astride the fold, not a band. A
/// pillar stands on the ground, seen square on, so its foot is a level
/// crease across the frame; each column through the foot holds one run of
/// crease pixels, as tall as the band is wide. Rebuilt by central
/// difference, every normal beside the fold mixed the two faces and the
/// Sobel widened those into a band about 4 px tall (5 here).
#[test]
fn a_crease_in_the_shared_edges_is_two_pixels_wide() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    // A user style that paints green where the shared edges hold a
    // crease, red where a silhouette, black elsewhere
    let dir = std::env::temp_dir().join(format!("flint-edges-952-{}", std::process::id()));
    let styles = dir.join("styles");
    std::fs::create_dir_all(&styles).unwrap();
    std::fs::write(
        styles.join("utest_crease_ink.shader.toml"),
        "version = 1\nname = \"utest_crease_ink\"\nshader = \"utest_crease_ink.wgsl\"\ninputs = [\"edges\"]\n",
    )
    .unwrap();
    std::fs::write(
        styles.join("utest_crease_ink.wgsl"),
        "fn style(p: StylePixel) -> vec4<f32> {\n    \
         let e = flint_edges(p.uv);\n    \
         return vec4<f32>(select(0.0, 1.0, e.r >= 1.0), select(0.0, 1.0, e.g >= 1.0), 0.0, 1.0);\n}\n",
    )
    .unwrap();
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&dir);
    assert!(messages.is_empty(), "{messages:?}");

    let mut world = FlintWorld::new();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    for (name, min, max) in [
        ("ground", [-30.0, -0.1, -30.0], [30.0, 0.0, 30.0]),
        ("pillar", [-2.0, 0.0, -2.0], [2.0, 8.0, 2.0]),
    ] {
        let id = world.spawn(name).unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3(min));
        bounds.insert("max".into(), vec3(max));
        world.set_component(id, "bounds", bounds.into()).unwrap();
    }
    let camera = Camera {
        position: flint_core::Vec3::new(0.0, 4.0, 14.0),
        target: flint_core::Vec3::new(0.0, 1.5, 0.0),
        aspect: 1.0,
        ..Camera::default()
    };

    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry);
    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("utest_crease_ink", true);
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(gpu.device);
    renderer.prepare(
        gpu.device,
        gpu.queue,
        &world,
        &flint_render::FrameInputs::default(),
    );
    renderer.render_to(
        gpu.device,
        gpu.queue,
        &gpu.depth_view,
        &camera,
        &gpu.color_view,
    );
    let _ = flint_render::wait_for_gpu(gpu.device);
    let pixels = gpu.pixels();
    let _ = std::fs::remove_dir_all(&dir);

    let size = SIZE as usize;
    let crease = |x: usize, y: usize| pixels[(y * size + x) * 4 + 1] > 127;
    let silhouette = |x: usize, y: usize| pixels[(y * size + x) * 4] > 127;
    // The frame as text, for the failures: S silhouette, c crease, B both
    let map: String = (0..size)
        .map(|y| {
            let row: String = (0..size)
                .map(|x| match (silhouette(x, y), crease(x, y)) {
                    (true, true) => 'B',
                    (true, false) => 'S',
                    (false, true) => 'c',
                    _ => '.',
                })
                .collect();
            format!("{row}\n")
        })
        .collect();
    // The pillar's columns: those its two outlines bound, in a row above
    // the horizon, where nothing else is drawn
    let outline: Vec<usize> = (0..size).filter(|&x| silhouette(x, size / 4)).collect();
    assert_eq!(
        outline.len(),
        2,
        "the pillar's two sides: {outline:?}\n{map}"
    );
    let (left, right) = (outline[0], outline[1]);
    assert!(
        right - left > 12,
        "the pillar spans columns {left}..{right}: too narrow to measure\n{map}"
    );
    // Each column well inside the outlines: its runs of crease pixels
    let mut widths = Vec::new();
    let mut foot = size;
    for x in left + 3..=right - 3 {
        let mut runs = Vec::new();
        let mut run = 0;
        for y in 0..size {
            if crease(x, y) {
                foot = foot.min(y);
                run += 1;
            } else if run > 0 {
                runs.push(run);
                run = 0;
            }
        }
        if run > 0 {
            runs.push(run);
        }
        assert_eq!(
            runs.len(),
            1,
            "column {x}: crease runs {runs:?}, not one foot\n{map}"
        );
        widths.push(runs[0]);
    }
    eprintln!("crease widths at the foot, columns {left}..{right}: {widths:?}");
    assert!(
        widths.iter().all(|&w| (1..=2).contains(&w)),
        "the foot's crease is a band, not a line: {widths:?}\n{map}"
    );
    // Beside each side, from the top of the frame down to the foot, the
    // ground just behind the pillar is a step too shallow for the depth
    // Sobel: a row there holds at most two crease pixels a side (central
    // differences made three or four)
    for y in 0..foot {
        for side in [left, right] {
            let near = (side - 3..=side + 3).filter(|&x| crease(x, y)).count();
            assert!(
                near <= 2,
                "row {y}: {near} crease pixels beside the side at column {side}\n{map}"
            );
        }
    }
}

/// #743: ASCII, pencil and contour read the one shared edge pass, which
/// is drawn once a frame with all three on; ASCII asks for it only while
/// its `edges` are on, and contour asks for the depth steps alone.
#[test]
fn ascii_pencil_and_contour_share_one_edge_pass() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let find = |name| flint_render::stylize::builtin(name).expect("a built-in style");
    for name in ["ascii", "pencil", "contour"] {
        assert!(find(name).needs_edges(), "{name} reads the shared edges");
    }
    assert!(find("ascii").needs_creases() && find("pencil").needs_creases());
    assert!(
        !find("contour").needs_creases(),
        "contour inks silhouettes only"
    );

    let world = box_world();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let set = |renderer: &mut SceneRenderer, f: &dyn Fn(&mut flint_render::PostProcessConfig)| {
        let mut config = renderer.post_process_config().clone();
        f(&mut config);
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
    };

    // ASCII with its edges off reads none of them
    set(&mut renderer, &|c| {
        c.styles.set_enabled("ascii", true);
        c.styles.set_param("ascii", "edges", 0.0);
    });
    gpu.frame(&mut renderer, &world);
    assert_eq!(
        renderer.style_edge_runs(),
        0,
        "ASCII without edges drew the edge pass"
    );

    // All three on: one pass a frame
    set(&mut renderer, &|c| {
        c.styles.set_param("ascii", "edges", 1.0);
        c.styles.set_enabled("pencil", true);
        c.styles.set_enabled("contour", true);
    });
    for frames in 1..=3 {
        gpu.frame(&mut renderer, &world);
        assert_eq!(
            renderer.style_edge_runs(),
            frames,
            "three styles reading the edges drew the pass more than once a frame"
        );
    }

    // Contour alone still draws it (its steps), and nothing does with all off
    set(&mut renderer, &|c| {
        c.styles.set_enabled("ascii", false);
        c.styles.set_enabled("pencil", false);
    });
    gpu.frame(&mut renderer, &world);
    assert_eq!(renderer.style_edge_runs(), 4);
    set(&mut renderer, &|c| c.styles.set_enabled("contour", false));
    gpu.frame(&mut renderer, &world);
    assert_eq!(
        renderer.style_edge_runs(),
        4,
        "drawn after every style let go"
    );
}

/// #427: a user style replaced 100 times (each a `.shader.toml` save, as
/// the hot reload installs it) leaves the chain's bind cache holding what
/// it held after the first frame, not one set of groups per save until a
/// resize; and each frame draws the install it follows.
#[test]
fn a_hundred_user_style_saves_keep_the_bind_cache_level() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    // Two copies of one style, a level apart, in two folders: loading one
    // file and then the other replaces the style each time, as a save does
    let root = std::env::temp_dir().join(format!("flint-saves-427-{}", std::process::id()));
    let toml_in = |copy: &str, level: f32| {
        let styles = root.join(copy).join("styles");
        std::fs::create_dir_all(&styles).unwrap();
        let toml = styles.join("utest_saves.shader.toml");
        std::fs::write(
            &toml,
            format!(
                "version = 1\nname = \"utest_saves\"\nshader = \"utest_saves.wgsl\"\n\
                 [params.level]\ndefault = {level}\nmin = 0.0\nmax = 1.0\n"
            ),
        )
        .unwrap();
        std::fs::write(
            styles.join("utest_saves.wgsl"),
            "fn style(p: StylePixel) -> vec4<f32> {\n    \
             return vec4<f32>(params.level, params.level, params.level, 1.0);\n}\n",
        )
        .unwrap();
        toml
    };
    let (dark, light) = (toml_in("a", 0.25), toml_in("b", 0.75));
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&root.join("a"));
    assert!(messages.is_empty(), "{messages:?}");

    let world = box_world();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry.clone());
    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled("utest_saves", true);
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(gpu.device);
    let level = |frame: &[u8]| frame[0];
    let first = gpu.frame(&mut renderer, &world);
    let held = renderer.kept_post_binds();
    let mut kept = vec![held];
    for save in 1..=100 {
        let (toml, grey) = if save % 2 == 1 {
            (&light, 0.75)
        } else {
            (&dark, 0.25)
        };
        let mut messages = Vec::new();
        registry.load_file(toml, &mut messages).unwrap();
        renderer.set_styles(registry.clone());
        assert!(messages.is_empty(), "{messages:?}");
        let frame = gpu.frame(&mut renderer, &world);
        kept.push(renderer.kept_post_binds());
        // The frame is the install it follows (#275), in display values
        let want = grey * 255.0;
        assert!(
            (level(&frame) as f32 - want).abs() < 6.0,
            "save {save} drew {} for level {grey}",
            level(&frame)
        );
    }
    eprintln!("kept bind groups after saves 0..=100 (every 10th): {:?}", {
        kept.iter().step_by(10).collect::<Vec<_>>()
    });
    assert!(
        kept.iter().all(|&k| k == held),
        "the cache grew with the saves: {kept:?}"
    );
    assert_eq!(level(&first), level(&gpu.frame(&mut renderer, &world)));
    let _ = std::fs::remove_dir_all(&root);
}

/// #432: a pass looks at its WGSL every 15 frames, which a window passes
/// in a quarter of a second; `flint render --watch` draws one frame a
/// save, so it asks for the look with `poll_files_now` and that frame
/// draws the saved shader.
#[test]
fn a_saved_wgsl_draws_at_the_frame_after_poll_files_now() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let grey = |level: f32| {
        format!(
            "fn style(p: StylePixel) -> vec4<f32> {{\n    \
             return vec4<f32>({level:?}, {level:?}, {level:?}, 1.0);\n}}\n"
        )
    };
    let dir = user_styles("poll-432", &["utest_poll"], &grey(0.25));
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&dir);
    assert!(messages.is_empty(), "{messages:?}");
    let world = box_world();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry.clone());
    let all = ["utest_poll"];
    let level = |frame: &[u8]| frame[0];
    let before = level(&with_styles(&gpu, &mut renderer, &world, &all, &all));
    assert!((before as f32 - 64.0).abs() < 6.0, "drew {before}");

    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(dir.join("styles").join("utest_poll.wgsl"), grey(0.75)).unwrap();
    // Two frames on, the pass hasn't looked yet
    gpu.frame(&mut renderer, &world);
    let unasked = level(&gpu.frame(&mut renderer, &world));
    assert_eq!(unasked, before, "the pass looked before its 15 frames");

    flint_render::stylize::custom::poll_files_now();
    let asked = level(&gpu.frame(&mut renderer, &world));
    assert!((asked as f32 - 191.0).abs() < 6.0, "drew {asked} for 0.75");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #414: a user style that reads the mask is per-entity. Its generated
/// `<name>_style` component (or a `style_mask` naming it) switches it on
/// with no `[post_process.styles]` table, and each entity's settings reach
/// its own pixels as `params`: three boxes, three `glow`s, one frame.
#[test]
fn a_user_style_takes_settings_per_entity() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    // Paints its entities (r = glow, g = 1, b = 0) and passes the rest
    let dir = std::env::temp_dir().join(format!("flint-glow-414-{}", std::process::id()));
    let styles = dir.join("styles");
    std::fs::create_dir_all(&styles).unwrap();
    std::fs::write(
        styles.join("utest_glow.shader.toml"),
        "version = 1\nname = \"utest_glow\"\nshader = \"utest_glow.wgsl\"\ninputs = [\"mask\"]\n\
         [params.glow]\ndefault = 0.5\nmin = 0.0\nmax = 1.0\n",
    )
    .unwrap();
    std::fs::write(
        styles.join("utest_glow.wgsl"),
        "fn style(p: StylePixel) -> vec4<f32> {\n    \
         if (flint_style_blend(p.uv) <= 0.0) {\n        return p.color;\n    }\n    \
         return vec4<f32>(params.glow, 1.0, 0.0, 1.0);\n}\n",
    )
    .unwrap();
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&dir);
    assert!(messages.is_empty(), "{messages:?}");
    let glow = registry
        .find("utest_glow")
        .expect("the user style registered");
    assert_eq!(glow.component, Some("utest_glow_style"));

    // Three boxes in a row across the default camera's view
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let mut world = FlintWorld::new();
    let mut boxes = Vec::new();
    for (i, a) in [-3.2, 0.0, 3.2].into_iter().enumerate() {
        let e = world.spawn(format!("box{i}")).unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3([a * s, -a * s, 0.0]));
        world
            .set_component(e, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-1.0; 3]));
        bounds.insert("max".into(), vec3([1.0; 3]));
        world.set_component(e, "bounds", bounds.into()).unwrap();
        boxes.push(e);
    }
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry.clone());
    let plain = gpu.frame(&mut renderer, &world);
    let painted = |f: &[u8]| f.chunks(4).filter(|p| p[1] == 255 && p[2] == 0).count();
    assert_eq!(
        painted(&plain),
        0,
        "the test's colour is in the plain frame"
    );

    let glow_of = |g: f64| {
        let mut t = toml::Table::new();
        t.insert("glow".into(), g.into());
        toml::Value::Table(t)
    };
    world
        .set_component(boxes[0], "utest_glow_style", glow_of(0.25))
        .unwrap();
    world
        .set_component(boxes[1], "utest_glow_style", glow_of(0.75))
        .unwrap();
    let mut mask = toml::Table::new();
    mask.insert("style".into(), "utest_glow".into());
    world
        .set_component(boxes[2], "style_mask", mask.into())
        .unwrap();
    assert!(
        !renderer
            .post_process_config()
            .styles
            .is_enabled("utest_glow"),
        "the scene has no table for it"
    );
    renderer.prepare(
        gpu.device,
        gpu.queue,
        &world,
        &flint_render::FrameInputs::default(),
    );
    renderer.ensure_style_resources(gpu.device);
    let styled = gpu.frame(&mut renderer, &world);

    // Each box in its own glow (display values; 6 levels for the sRGB
    // round trip), the third at the default
    let quarter = near(&styled, [0.25, 1.0, 0.0]);
    let three_quarters = near(&styled, [0.75, 1.0, 0.0]);
    let half = near(&styled, [0.5, 1.0, 0.0]);
    eprintln!(
        "glow 0.25: {quarter} px, 0.75: {three_quarters} px, default 0.5: {half} px, all {}",
        painted(&styled)
    );
    for (n, what) in [
        (quarter, "glow = 0.25"),
        (three_quarters, "glow = 0.75"),
        (half, "the style_mask's default"),
    ] {
        assert!(n > 40, "only {n} pixels in {what}");
    }
    assert_eq!(
        quarter + three_quarters + half,
        painted(&styled),
        "a painted pixel took none of the three settings"
    );
    // The rest of the frame is the plain one
    let changed_off_boxes = plain
        .chunks(4)
        .zip(styled.chunks(4))
        .filter(|(a, b)| a != b && !(b[1] == 255 && b[2] == 0))
        .count();
    assert_eq!(changed_off_boxes, 0, "pixels off the boxes changed");

    // An opt-out leaves its box as it was
    let mut off = toml::Table::new();
    off.insert("enabled".into(), false.into());
    world
        .set_component(boxes[1], "utest_glow_style", off.into())
        .unwrap();
    let opted = gpu.frame(&mut renderer, &world);
    assert_eq!(near(&opted, [0.75, 1.0, 0.0]), 0, "the opt-out was painted");
    assert!(near(&opted, [0.25, 1.0, 0.0]) > 40);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The pixels within 6 of `rgb` (8-bit display values) in each channel.
fn near(pixels: &[u8], rgb: [f32; 3]) -> usize {
    let want = rgb.map(|v| (v * 255.0).round() as i32);
    pixels
        .chunks(4)
        .filter(|p| (0..3).all(|c| (i32::from(p[c]) - want[c]).abs() <= 6))
        .count()
}

/// #349: `DebugMode::StyleEdges` draws the ASCII style's edge view, ASCII
/// switched on for it in a scene that has none: the box's silhouette in the
/// depth step's colour, its cells' line glyphs in green, and no glyphs.
/// Leaving the mode gives the plain frame back exactly.
#[test]
fn the_edges_debug_view_shows_sources_and_cells_and_lets_go() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let world = box_world();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let plain = gpu.frame(&mut renderer, &world);
    assert!(!renderer
        .effective_post_process_config()
        .styles
        .is_enabled("ascii"));

    renderer.set_debug_mode(flint_render::DebugMode::StyleEdges);
    let viewed = gpu.frame(&mut renderer, &world);
    assert!(
        renderer
            .effective_post_process_config()
            .styles
            .is_enabled("ascii"),
        "the view switched ASCII on"
    );
    let legend = flint_render::stylize::EDGE_VIEW_LEGEND;
    let colour = |name: &str| legend.iter().find(|(_, n)| n.starts_with(name)).unwrap().0;
    let depth = near(&viewed, colour("depth"));
    let crease = near(&viewed, colour("crease"));
    let line = near(&viewed, colour("cell draws"));
    eprintln!("depth {depth}, crease {crease}, line glyph {line} pixels");
    assert!(depth > 20, "only {depth} depth-step pixels around the box");
    assert!(crease > 5, "only {crease} crease pixels on a turned box");
    assert!(line > 20, "only {line} pixels of line glyphs");

    renderer.set_debug_mode(flint_render::DebugMode::Pbr);
    let after = gpu.frame(&mut renderer, &world);
    assert!(
        !renderer
            .effective_post_process_config()
            .styles
            .is_enabled("ascii"),
        "ASCII stayed on after the view"
    );
    assert_eq!(after, plain, "the frame changed after the view let go");
}

/// A transparent pane in front of a styled entity takes back the share of
/// each pixel it covers (#290): nearly opaque glass gives the unstyled
/// pixels back exactly, half-clear glass leaves the style showing through
/// faintly, and glass that is itself styled stays out of the veil.
#[test]
fn glass_in_front_of_a_styled_entity_unmasks_it_by_its_coverage() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::entity_style::{clear_entity_style, set_entity_style, set_style_param};
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let boxed = |world: &mut FlintWorld, name: &str, at: [f64; 3], half: f64| {
        let e = world.spawn(name).unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3(at));
        world
            .set_component(e, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-half; 3]));
        bounds.insert("max".into(), vec3([half; 3]));
        world.set_component(e, "bounds", bounds.into()).unwrap();
        e
    };
    let mut world = FlintWorld::new();
    let cube = boxed(&mut world, "cube", [0.0; 3], 2.5);
    // A box of glass between the default camera (10, 10, 10) and the
    // cube, wide enough to cover all of it
    let glass = boxed(&mut world, "glass", [5.0; 3], 3.0);
    let set_opacity = |world: &mut FlintWorld, opacity: f64| {
        let mut material = toml::Table::new();
        material.insert("color".into(), vec3([0.4, 0.8, 0.7]));
        material.insert("opacity".into(), opacity.into());
        world
            .set_component(glass, "material", material.into())
            .unwrap();
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let styled = |renderer: &mut SceneRenderer, world: &mut FlintWorld, on: bool| {
        if on {
            set_entity_style(
                world,
                &flint_render::stylize::StyleRegistry::new(),
                cube,
                "ascii",
            )
            .unwrap();
            set_style_param(
                world,
                &flint_render::stylize::StyleRegistry::new(),
                cube,
                "cell",
                4.0.into(),
            )
            .unwrap();
        } else {
            clear_entity_style(world, &flint_render::stylize::StyleRegistry::new(), cube);
        }
        gpu.frame(renderer, world)
    };
    let weight =
        |a: &[u8], b: &[u8]| -> u32 { a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum() };

    // Nearly opaque glass: its two faces cover all but a millionth, so the
    // cube's blend rounds to 0 and the frame is the unstyled one
    set_opacity(&mut world, 0.999);
    let plain = styled(&mut renderer, &mut world, false);
    let veiled = styled(&mut renderer, &mut world, true);
    assert_eq!(
        veiled, plain,
        "glass in front still drew the cube in glyphs"
    );

    // Half-clear glass covers 75% (two faces): the glyphs show, faintly
    set_opacity(&mut world, 0.5);
    let plain = styled(&mut renderer, &mut world, false);
    let through = styled(&mut renderer, &mut world, true);
    let weak = weight(&plain, &through);
    assert!(weak > 0, "half-clear glass hid the style entirely");

    // Styled glass is no veil: behind it the cube is wholly glyphs. Since
    // #310 a styled transparent is a lens, so they are the glass's glyphs,
    // measured against the frame with nothing styled (the `plain` above)
    set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        glass,
        "ascii",
    )
    .unwrap();
    let full = styled(&mut renderer, &mut world, true);
    let strong = weight(&plain, &full);
    eprintln!("half-clear glass: style weight {weak}; styled glass: {strong}");
    assert!(
        strong > weak * 2,
        "the veil didn't weaken the style ({weak} vs {strong})"
    );
}

/// A `ground` entity with a flat heightmap terrain `half` metres each way
/// around the origin (the fixture's heightmap at no height), its file found
/// from the style_terrain fixture's folder.
fn flat_terrain(world: &mut FlintWorld, half: f64) -> flint_core::EntityId {
    let ground = world.spawn("ground").unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("position".into(), vec3([-half, 0.0, -half]));
    world
        .set_component(ground, "transform", transform.into())
        .unwrap();
    let mut terrain = toml::Table::new();
    terrain.insert("heightmap".into(), "./terrain/heightmap.png".into());
    terrain.insert("width".into(), (2.0 * half).into());
    terrain.insert("depth".into(), (2.0 * half).into());
    terrain.insert("height_scale".into(), 0.0.into());
    terrain.insert("chunk_resolution".into(), 64.into());
    world
        .set_component(ground, "terrain", terrain.into())
        .unwrap();
    ground
}

/// A procedural box `half` metres each way, centred `y` up, made
/// transparent by `opacity`.
fn boxed(world: &mut FlintWorld, name: &str, half: f64, y: f64, opacity: Option<f64>) {
    let id = world.spawn(name).unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("position".into(), vec3([0.0, y, 0.0]));
    world
        .set_component(id, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-half, -half, -half]));
    bounds.insert("max".into(), vec3([half, half, half]));
    world.set_component(id, "bounds", bounds.into()).unwrap();
    if let Some(opacity) = opacity {
        let mut material = toml::Table::new();
        material.insert(
            "color".into(),
            toml::Value::Array(vec![0.6.into(), 0.9.into(), 1.0.into(), 1.0.into()]),
        );
        material.insert("opacity".into(), opacity.into());
        world
            .set_component(id, "material", material.into())
            .unwrap();
    }
}

/// #385: a per-entity style draws only inside its entities' screen bounds.
/// Two small props, one in pencil and one in ASCII, over a floor nobody
/// styles: each id's bounds are a small part of the frame, they hold every
/// pixel the style changed, and the scissored frame is the full one byte
/// for byte, frame after frame.
#[test]
fn per_entity_styles_scissored_to_their_props_draw_the_same_bytes() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::entity_style::set_entity_style;
    use flint_render::style_mask::IdBounds;
    let mut world = FlintWorld::new();
    boxed(&mut world, "floor", 30.0, -30.0, None);
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    for (name, at) in [("sketch", [2.5, 0.0, -2.5]), ("glyphs", [-2.5, 0.0, 2.5])] {
        let id = world.spawn(name).unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3(at));
        transform.insert("rotation".into(), vec3([10.0, 30.0, 0.0]));
        world
            .set_component(id, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-0.6; 3]));
        bounds.insert("max".into(), vec3([0.6; 3]));
        world.set_component(id, "bounds", bounds.into()).unwrap();
    }
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let plain = gpu.frame(&mut renderer, &world);
    let (sketch, glyphs) = (
        world.get_id("sketch").unwrap(),
        world.get_id("glyphs").unwrap(),
    );
    set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        sketch,
        "pencil",
    )
    .unwrap();
    set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        glyphs,
        "ascii",
    )
    .unwrap();
    renderer.set_style_scissor(true);
    let scissored = gpu.frame(&mut renderer, &world);

    // Each id is bounded, and small
    let bounds = renderer.style_screen_bounds(&Camera::default());
    let ids = renderer.style_ids().clone();
    assert_eq!(ids.len(), 2, "{ids:?}");
    let mut rects = Vec::new();
    for (id, name) in ids.iter() {
        let IdBounds::Uv(r) = bounds.get(id) else {
            panic!("{name}: {:?}", bounds.get(id));
        };
        eprintln!("{name}: {r:?}");
        assert!(
            r[2] - r[0] < 0.25 && r[3] - r[1] < 0.25,
            "{name} fills {r:?}"
        );
        rects.push(r);
    }
    // Every pixel the styles changed is inside an id's bounds, padded by
    // a few pixels of ASCII's reach (two 8 px cells)
    let size = SIZE as f32;
    let inside = |x: usize, y: usize| {
        rects.iter().any(|r| {
            let pad = 20.0;
            (x as f32) >= r[0] * size - pad
                && (x as f32) < r[2] * size + pad
                && (y as f32) >= r[1] * size - pad
                && (y as f32) < r[3] * size + pad
        })
    };
    let mut changed = 0;
    for (i, (a, b)) in plain.chunks(4).zip(scissored.chunks(4)).enumerate() {
        if a != b {
            changed += 1;
            let (x, y) = (i % SIZE as usize, i / SIZE as usize);
            assert!(inside(x, y), "pixel {x},{y} changed outside the props");
        }
    }
    assert!(changed > 20, "the styles changed only {changed} pixels");

    // The full passes draw the same frame
    renderer.set_style_scissor(false);
    for _ in 0..2 {
        let full = gpu.frame(&mut renderer, &world);
        assert!(
            full == scissored,
            "the scissored frame differs from the full one"
        );
    }
    renderer.set_style_scissor(true);
    assert!(gpu.frame(&mut renderer, &world) == scissored);
}

/// #930: per-entity ASCII's edge cell pass is scissored to the cells around
/// its entities (#385), and since #910 the thin and corner passes run over
/// the whole grid, reading those edge cells up to three cells away and
/// last frame's cells and slots (#477's history). An ASCII crate moves
/// through a ring of plain crates, whose silhouettes put real edges a few
/// cells outside it, for a dozen frames with history on: each frame,
/// scissored and full, is the same bytes and the same text. Before #930 the
/// full passes kept the plain crates' lines in the cells round the crate's
/// region, the scissored ones nothing, and the frame after the crate's
/// jump started from those different pasts: two pixels of its outline
/// differed (and none with `temporal = "off"` or `hysteresis = 0`).
#[test]
fn a_moving_ascii_crate_draws_the_same_scissored_as_full_frame_after_frame() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::entity_style::set_entity_style;
    use flint_render::style_mask::IdBounds;
    // Enough cells that the crate's region is a small part of the grid
    const BIG: u32 = 256;
    let target = |format, usage| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: BIG,
                height: BIG,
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
    let color_view = color.create_view(&Default::default());
    let depth = target(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let depth_view = depth.create_view(&Default::default());

    // Close enough that the crate's outline is a few cells long
    let camera = Camera {
        position: flint_core::Vec3::new(5.0, 5.0, 5.0),
        ..Camera::default()
    };
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let place = |world: &mut FlintWorld, name: &str, at: [f64; 3], turn: f64, half: f64| {
        let id = world
            .get_id(name)
            .or_else(|| world.spawn(name).ok())
            .unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3(at));
        transform.insert("rotation".into(), vec3([0.0, turn, 0.0]));
        world
            .set_component(id, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-half; 3]));
        bounds.insert("max".into(), vec3([half; 3]));
        world.set_component(id, "bounds", bounds.into()).unwrap();
        id
    };
    // Where the ASCII crate is each frame: sliding a cell or so, a jump of
    // four cells (past its last region), standing still, sliding back
    let path: Vec<[f64; 3]> = (0..6)
        .map(|i| [-1.6 + 0.25 * i as f64, 0.0, 0.3])
        .chain([[0.9, 0.0, -0.6]; 3])
        .chain((0..3).map(|i| [0.9 - 0.3 * i as f64, 0.0, -0.6 + 0.3 * i as f64]))
        .collect();

    let styles = flint_render::stylize::StyleRegistry::new();
    for cell in [8.0, 4.0] {
        let mut world = FlintWorld::new();
        boxed(&mut world, "floor", 30.0, -30.0, None);
        // The ring: crates a metre or two from the path (four to eight 8 px
        // cells), turned so their outlines meet in corners
        for (i, (at, turn, half)) in [
            ([-2.4, 0.0, -1.0], 20.0, 0.5),
            ([-0.4, 0.0, 1.6], 55.0, 0.45),
            ([0.6, 0.0, 1.4], 10.0, 0.4),
            ([2.2, 0.0, -0.2], 35.0, 0.6),
            ([0.0, 0.0, -2.0], 70.0, 0.5),
            ([-1.2, 0.9, -1.8], 0.0, 0.35),
        ]
        .into_iter()
        .enumerate()
        {
            place(&mut world, &format!("plain{i}"), at, turn, half);
        }
        let crate_id = place(&mut world, "glyphs", path[0], 25.0, 0.45);
        set_entity_style(&mut world, &styles, crate_id, "ascii").unwrap();

        let make = |scissor: bool| {
            let mut renderer = SceneRenderer::new_headless(
                gpu.device,
                gpu.queue,
                FORMAT,
                BIG,
                BIG,
                RendererConfig::default(),
            );
            renderer.set_style_scissor(scissor);
            // The screen grid's cell, which the edge cells are on (a crate
            // with a cell of its own keeps tone glyphs): a table presetting
            // the entities' settings, which doesn't draw the whole frame
            let mut config = renderer.post_process_config().clone();
            config.styles.set_option("ascii", "scope", "entities");
            config.styles.set_param("ascii", "cell", cell);
            renderer.set_post_process_config(config);
            renderer.ensure_style_resources(gpu.device);
            renderer.set_style_text_capture(true);
            renderer
        };
        let (mut scissored, mut full) = (make(true), make(false));
        let draw = |renderer: &mut SceneRenderer, world: &FlintWorld, frame: usize| {
            let inputs = flint_render::FrameInputs {
                time: frame as f64 / 60.0,
                dt: 1.0 / 60.0,
                ..Default::default()
            };
            renderer.prepare(gpu.device, gpu.queue, world, &inputs);
            renderer.render_to(gpu.device, gpu.queue, &depth_view, &camera, &color_view);
            let _ = flint_render::wait_for_gpu(gpu.device);
            let pixels = read_pixels(gpu.device, gpu.queue, &color, BIG);
            let text = renderer
                .style_text(gpu.device, "ascii")
                .expect("ASCII drew its cells as text");
            (pixels, text)
        };
        let mut edge_glyphs = 0;
        for (frame, &at) in path.iter().enumerate() {
            place(&mut world, "glyphs", at, 25.0 + 3.0 * frame as f64, 0.45);
            let (a, a_text) = draw(&mut scissored, &world, frame);
            let (b, b_text) = draw(&mut full, &world, frame);

            // The scissor is drawing only around the crate: its bounds
            // are a small part of the frame
            let bounds = scissored.style_screen_bounds(&camera);
            let ids = scissored.style_ids().clone();
            assert_eq!(ids.len(), 1, "{ids:?}");
            for (id, name) in ids.iter() {
                let IdBounds::Uv(r) = bounds.get(id) else {
                    panic!("{name}: {:?}", bounds.get(id));
                };
                assert!(r[2] - r[0] < 0.3 && r[3] - r[1] < 0.3, "{name} fills {r:?}");
            }

            let rows: Vec<String> = (0..a_text.rows).map(|y| a_text.line(y)).collect();
            if a_text != b_text {
                let full_rows: Vec<String> = (0..b_text.rows).map(|y| b_text.line(y)).collect();
                panic!(
                    "cell {cell}, frame {frame}: the scissored cells differ from the full ones\n\
                     scissored:\n{}\nfull:\n{}",
                    rows.join("\n"),
                    full_rows.join("\n")
                );
            }
            let differing = a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p != q).count();
            assert!(
                differing == 0,
                "cell {cell}, frame {frame}: {differing} pixels differ scissored from full"
            );
            // Line glyphs drawn on the crate, so the edges are in play
            edge_glyphs += rows
                .iter()
                .flat_map(|r| r.chars())
                .filter(|c| ('\u{2500}'..='\u{257f}').contains(c))
                .count();
        }
        assert!(
            edge_glyphs > 3 * path.len(),
            "cell {cell}: only {edge_glyphs} edge glyphs over {} frames",
            path.len()
        );
    }
}

/// #538: per-entity watercolor (its wash, blur and paint passes) and a
/// user style that declares its `reach` are scissored as pencil and ASCII
/// are: the frame is the full one byte for byte, and a style that breaks
/// its promise (it changes every pixel but says `reach = 0`) shows the
/// scissor is drawing only around its entity.
#[test]
fn per_entity_watercolor_and_a_user_style_with_a_reach_draw_the_same_bytes_scissored() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::entity_style::set_entity_style;
    let dir = std::env::temp_dir().join(format!("flint-reach-538-{}", std::process::id()));
    let styles = dir.join("styles");
    std::fs::create_dir_all(&styles).unwrap();
    // A rim two points out around its entities, read from the mask: what
    // `reach = 2` promises
    std::fs::write(
        styles.join("utest_rim.shader.toml"),
        "version = 1\nname = \"utest_rim\"\nshader = \"utest_rim.wgsl\"\ninputs = [\"mask\"]\nreach = 2\n",
    )
    .unwrap();
    std::fs::write(
        styles.join("utest_rim.wgsl"),
        "fn style(p: StylePixel) -> vec4<f32> {\n    \
         let o = 2.0 * flint.pixels_per_point * flint.texel;\n    \
         var near = flint_style_blend(p.uv);\n    \
         near = max(near, flint_style_blend(p.uv + vec2<f32>(o.x, 0.0)));\n    \
         near = max(near, flint_style_blend(p.uv - vec2<f32>(o.x, 0.0)));\n    \
         near = max(near, flint_style_blend(p.uv + vec2<f32>(0.0, o.y)));\n    \
         near = max(near, flint_style_blend(p.uv - vec2<f32>(0.0, o.y)));\n    \
         if (near <= 0.0) {\n        return p.color;\n    }\n    \
         return vec4<f32>(1.0 - p.color.rgb, 1.0);\n}\n",
    )
    .unwrap();
    // Inverts every pixel, its entities' or not, yet says it reaches none
    std::fs::write(
        styles.join("utest_leak.shader.toml"),
        "version = 1\nname = \"utest_leak\"\nshader = \"utest_leak.wgsl\"\ninputs = [\"mask\"]\nreach = 0\n",
    )
    .unwrap();
    std::fs::write(
        styles.join("utest_leak.wgsl"),
        "fn style(p: StylePixel) -> vec4<f32> {\n    \
         return vec4<f32>(1.0 - p.color.rgb, 1.0);\n}\n",
    )
    .unwrap();
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&dir);
    assert!(messages.is_empty(), "{messages:?}");

    let mut world = FlintWorld::new();
    boxed(&mut world, "floor", 30.0, -30.0, None);
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    for (name, at) in [("wash", [2.5, 0.0, -2.5]), ("rim", [-2.5, 0.0, 2.5])] {
        let id = world.spawn(name).unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3(at));
        transform.insert("rotation".into(), vec3([10.0, 30.0, 0.0]));
        world
            .set_component(id, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-0.6; 3]));
        bounds.insert("max".into(), vec3([0.6; 3]));
        world.set_component(id, "bounds", bounds.into()).unwrap();
    }
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry.clone());
    let plain = gpu.frame(&mut renderer, &world);
    let (wash, rim) = (world.get_id("wash").unwrap(), world.get_id("rim").unwrap());
    set_entity_style(&mut world, &registry, wash, "watercolor").unwrap();
    set_entity_style(&mut world, &registry, rim, "utest_rim").unwrap();
    renderer.set_style_scissor(true);
    let scissored = gpu.frame(&mut renderer, &world);
    let changed = plain
        .chunks(4)
        .zip(scissored.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(changed > 20, "the styles changed only {changed} pixels");
    renderer.set_style_scissor(false);
    for _ in 0..2 {
        assert!(
            gpu.frame(&mut renderer, &world) == scissored,
            "the scissored frame differs from the full one"
        );
    }

    // The broken promise: scissored, the far corner from its entity is the
    // plain frame's; drawn whole, it is inverted
    set_entity_style(&mut world, &registry, rim, "utest_leak").unwrap();
    flint_render::entity_style::clear_entity_style(&mut world, &registry, wash);
    let full = gpu.frame(&mut renderer, &world);
    renderer.set_style_scissor(true);
    let cut = gpu.frame(&mut renderer, &world);
    let far = SIZE as usize - 2;
    let corners = [(1, 1), (far, 1), (1, far), (far, far)];
    let untouched = corners
        .iter()
        .filter(|&&(x, y)| pixel(&cut, x, y) == pixel(&plain, x, y))
        .count();
    assert!(untouched >= 1, "the scissor drew every corner");
    for (x, y) in corners {
        assert!(
            pixel(&full, x, y) != pixel(&plain, x, y),
            "drawn whole, {x},{y} isn't inverted"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn pixel(frame: &[u8], x: usize, y: usize) -> &[u8] {
    &frame[(y * SIZE as usize + x) * 4..][..4]
}

#[test]
fn a_styled_terrain_is_masked_around_the_props_on_it() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    use flint_render::entity_style::set_entity_style;
    let mut world = FlintWorld::new();
    let ground = flat_terrain(&mut world, 40.0);
    boxed(&mut world, "cube", 2.5, 2.5, None);
    // With the terrain package's feature, which draws its chunks (#1740)
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig {
            features: vec![Box::new(flint_terrain::render::TerrainFeature::new())],
            ..Default::default()
        },
    );
    // Binding the scene and then its terrain loads the terrain and names it
    // for the mask (#739; the terrain package's since #1615). The scene is
    // only the folder its heightmap is found from (style_terrain's went to
    // the terrain package's goldens, #1745)
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/scenes/terrain_grass.scene.toml");
    let binding = flint_render::SceneBinding::for_scene(&fixtures);
    let mut bound = renderer.bind_scene(gpu.device, gpu.queue, &world, &binding);
    let terrain = flint_terrain::scene::bind_terrain(
        &mut renderer,
        gpu.device,
        gpu.queue,
        &mut world,
        &mut bound,
        None,
    );
    assert_eq!(terrain.first().map(|t| t.entity), Some(ground));
    let plain = gpu.frame(&mut renderer, &world);

    set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        ground,
        "ascii",
    )
    .unwrap();
    let styled = gpu.frame(&mut renderer, &world);
    // The bottom rows are all ground: glyphs there
    let bottom = (SIZE as usize - 8) * SIZE as usize * 4;
    assert_ne!(
        styled[bottom..],
        plain[bottom..],
        "the terrain took no style"
    );
    // The unstyled cube in the middle cuts its own hole in the mask
    for (x, y) in [(31, 30), (32, 30), (31, 31), (32, 31)] {
        assert_eq!(
            pixel(&styled, x, y),
            pixel(&plain, x, y),
            "the unstyled cube at ({x},{y}) was styled"
        );
    }
    // Its style off again, the frame is the plain one
    assert!(flint_render::entity_style::clear_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        ground,
    ));
    assert_eq!(gpu.frame(&mut renderer, &world), plain);
}

#[test]
fn a_styled_transparent_styles_what_is_seen_through_it() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    use flint_render::entity_style::{clear_entity_style, set_entity_style};
    let mut world = FlintWorld::new();
    boxed(&mut world, "floor", 30.0, -30.0, None);
    boxed(&mut world, "glass", 2.5, 2.5, Some(0.4));
    let glass = world.get_id("glass").unwrap();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let plain = gpu.frame(&mut renderer, &world);
    set_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        glass,
        "ascii",
    )
    .unwrap();
    let styled = gpu.frame(&mut renderer, &world);
    let changed = plain
        .chunks(4)
        .zip(styled.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    eprintln!("the styled glass changed {changed} pixels");
    assert!(changed > 50, "a styled transparent took no style");
    // The glass is the lens, not the floor: the corners stay as they were
    for (x, y) in [(1, 62), (62, 62)] {
        assert_eq!(
            pixel(&styled, x, y),
            pixel(&plain, x, y),
            "the floor at ({x},{y}) was styled"
        );
    }
    clear_entity_style(
        &mut world,
        &flint_render::stylize::StyleRegistry::new(),
        glass,
    );
    assert_eq!(gpu.frame(&mut renderer, &world), plain);
}

#[test]
fn the_mask_buffer_fits_the_scene_and_masks_every_styled_draw() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let probe = |on: bool| {
        let mut t = toml::Table::new();
        t.insert("style".into(), "probe".into());
        t.insert("enabled".into(), on.into());
        toml::Value::Table(t)
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_debug_mode(flint_render::DebugMode::StyleMask);

    // One styled box: the buffer stays at its 4 KB start (#311; it was 1 MB)
    let mut one = FlintWorld::new();
    let e = one.spawn("box").unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-1.0; 3]));
    bounds.insert("max".into(), vec3([1.0; 3]));
    one.set_component(e, "bounds", bounds.into()).unwrap();
    one.set_component(e, "style_mask", probe(true)).unwrap();
    gpu.frame(&mut renderer, &one);
    let (bytes, draws) = renderer.style_mask_draws().expect("no mask pass");
    eprintln!("one styled box: {bytes} bytes for {draws} draws");
    assert_eq!(draws, 1);
    assert!(bytes <= 4096, "{bytes} bytes for one draw");

    // A wall of small boxes facing the default camera at (10, 10, 10),
    // more than the old fixed 4096 slots held, few hiding another
    let side = 70;
    let (s, t) = (std::f64::consts::FRAC_1_SQRT_2, 6f64.sqrt().recip());
    let (u, v) = ([s, -s, 0.0], [t, t, -2.0 * t]);
    let mut world = FlintWorld::new();
    let mut boxes = Vec::new();
    for i in 0..side * side {
        let e = world.spawn(format!("box{i}")).unwrap();
        let (a, b) = (
            (i % side) as f64 - side as f64 / 2.0,
            (i / side) as f64 - side as f64 / 2.0,
        );
        let at: [f64; 3] = std::array::from_fn(|k| (a * u[k] + b * v[k]) * 0.19);
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3(at));
        world
            .set_component(e, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-0.07; 3]));
        bounds.insert("max".into(), vec3([0.07; 3]));
        world.set_component(e, "bounds", bounds.into()).unwrap();
        boxes.push(e);
    }
    let set_style = |world: &mut FlintWorld, on: bool| {
        for &e in &boxes {
            world.set_component(e, "style_mask", probe(on)).unwrap();
        }
    };
    set_style(&mut world, false);
    let unstyled = gpu.frame(&mut renderer, &world);
    set_style(&mut world, true);
    let styled = gpu.frame(&mut renderer, &world);
    let (bytes, draws) = renderer.style_mask_draws().unwrap();
    eprintln!("{} boxes: {bytes} bytes for {draws} draws", side * side);
    assert!(draws > 4096, "only {draws} styled draws reached the mask");
    assert!(bytes >= draws as u64 * 256);

    // Every box drawn is masked: no pixel the boxes cover stays unstyled
    let empty = gpu.frame(&mut renderer, &FlintWorld::new());
    let px = |f: &[u8], i: usize| [f[i * 4], f[i * 4 + 1], f[i * 4 + 2]];
    let n = (SIZE * SIZE) as usize;
    let covered: Vec<usize> = (0..n)
        .filter(|&i| px(&unstyled, i) != px(&empty, i))
        .collect();
    let missed = covered
        .iter()
        .filter(|&&i| px(&styled, i) == px(&unstyled, i))
        .count();
    eprintln!("{} covered pixels, {missed} left unmasked", covered.len());
    assert!(covered.len() > n / 8, "the boxes cover too little to tell");
    assert_eq!(missed, 0, "{missed} box pixels were not masked");
}

/// #1011: a styled billboard is masked, every pixel its quad covers and
/// no other, single-sample and under MSAA (the mask walked no billboard
/// draw, so its style never drew). An untextured sprite is the white quad,
/// whole; the alpha cut-out is the `style-mask-billboard` golden's.
#[test]
fn a_styled_billboard_is_masked_where_it_draws() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        // The billboard is the sprite package's to read (#1665)
        RendererConfig {
            features: vec![Box::new(flint_sprite::SpriteFeature::new())],
            ..Default::default()
        },
    );
    renderer.set_debug_mode(flint_render::DebugMode::StyleMask);
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut world = FlintWorld::new();
    let e = world.spawn("sprite").unwrap();
    let mut transform = toml::Table::new();
    transform.insert("position".into(), vec3([0.0, 0.0, 0.0]));
    world
        .set_component(e, "transform", transform.into())
        .unwrap();
    let mut sprite = toml::Table::new();
    sprite.insert("width".into(), 9.0.into());
    sprite.insert("height".into(), 7.0.into());
    sprite.insert("anchor_y".into(), 0.5.into());
    world.set_component(e, "sprite", sprite.into()).unwrap();
    let style = |on: bool| {
        let mut t = toml::Table::new();
        t.insert("style".into(), "probe".into());
        t.insert("enabled".into(), on.into());
        toml::Value::Table(t)
    };
    let px = |f: &[u8], i: usize| [f[i * 4], f[i * 4 + 1], f[i * 4 + 2]];
    let n = (SIZE * SIZE) as usize;
    for samples in [1, 4] {
        renderer.set_msaa(gpu.device, samples);
        world.set_component(e, "style_mask", style(false)).unwrap();
        let unstyled = gpu.frame(&mut renderer, &world);
        world.set_component(e, "style_mask", style(true)).unwrap();
        let styled = gpu.frame(&mut renderer, &world);
        let (_, draws) = renderer.style_mask_draws().expect("no mask pass");
        assert_eq!(draws, 1, "{samples}x: the billboard is the mask's one draw");
        let empty = gpu.frame(&mut renderer, &FlintWorld::new());
        // The sprite's pixels: the white quad, far from the background.
        // The faint glow its depth gives the frame around it (a level or
        // two) is no part of it, and no mask touches it
        let diff = |a: [u8; 3], b: [u8; 3]| (0..3).map(|k| a[k].abs_diff(b[k]) as u32).sum::<u32>();
        let covered: Vec<usize> = (0..n)
            .filter(|&i| diff(px(&unstyled, i), px(&empty, i)) > 24)
            .collect();
        let missed = covered
            .iter()
            .filter(|&&i| px(&styled, i) == px(&unstyled, i))
            .count();
        // Off it: a pixel the sprite leaves exactly as it was, painted in
        // a mask id's colour (blue, id 1). Under MSAA an edge pixel the quad
        // covers in part is masked when any sample is, and is neither
        let id_blue = |p: [u8; 3]| p[2] > p[0].saturating_add(60);
        let spilled = (0..n)
            .filter(|&i| px(&unstyled, i) == px(&empty, i) && id_blue(px(&styled, i)))
            .count();
        eprintln!(
            "{samples}x: {} sprite pixels, {missed} unmasked, {spilled} masked off it",
            covered.len()
        );
        assert!(
            covered.len() > n / 8,
            "{samples}x: the sprite covers too little"
        );
        assert_eq!(
            missed, 0,
            "{samples}x: {missed} sprite pixels were not masked"
        );
        assert_eq!(
            spilled, 0,
            "{samples}x: {spilled} pixels masked off the sprite"
        );
    }
}

/// #324: the palette style draws every pixel in its table's colours, the
/// colour `Palette::quantize` gives for what was there (flat, and with
/// chroma and dither), and `pixel` makes blocks of one colour. Its nearest
/// pick is `pal_pick`, the matcher ASCII draws with, which
/// `the_palette_matcher_agrees_with_its_cpu_reference` holds to
/// `Palette::pick`; the style's ladder is its own and is checked here.
#[test]
fn the_palette_style_quantizes_the_frame_to_its_table() {
    use flint_render::palette::Palette;
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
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
            if palette.matching() == flint_render::palette::PaletteMatch::Nearest {
                let ([_, _], [d1, d2]) =
                    flint_render::palette::nearest_two_in(&palette.table(), colour, chroma);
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

/// #336: a wall of 506 props, each in ASCII on a grid of its own
/// (`grid = "object"`, so every styled root is a variant of its own, with
/// mask ids far past 256). The variant table used to hold 63 variants among
/// ids below 256, and the rest drew like the whole frame, which here (only
/// entities asked) passes the picture through: most of the wall stayed
/// plain. Now every prop is a row of the table and every pixel a prop
/// covers is drawn in glyphs; a frame later the table's buffers hold still.
#[test]
fn five_hundred_anchored_props_each_draw_on_their_own_grid() {
    let Some(gpu) = gpu_alone() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let anchored = || {
        let mut t = toml::Table::new();
        t.insert("grid".into(), "object".into());
        t.insert("cell".into(), 3.0.into());
        toml::Value::Table(t)
    };
    // Facing the default camera at (10, 10, 10), as the mask buffer test's
    let (cols, rows) = (23, 22);
    let (s, t) = (std::f64::consts::FRAC_1_SQRT_2, 6f64.sqrt().recip());
    let (u, v) = ([s, -s, 0.0], [t, t, -2.0 * t]);
    let mut world = FlintWorld::new();
    let mut props = Vec::new();
    for i in 0..cols * rows {
        let e = world.spawn(format!("prop{i:03}")).unwrap();
        let (a, b) = (
            (i % cols) as f64 - cols as f64 / 2.0,
            (i / cols) as f64 - rows as f64 / 2.0,
        );
        let at: [f64; 3] = std::array::from_fn(|k| (a * u[k] + b * v[k]) * 0.6);
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3(at));
        transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
        world
            .set_component(e, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-0.24; 3]));
        bounds.insert("max".into(), vec3([0.24; 3]));
        world.set_component(e, "bounds", bounds.into()).unwrap();
        props.push(e);
    }
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let empty = gpu.frame(&mut renderer, &FlintWorld::new());
    let plain = gpu.frame(&mut renderer, &world);
    for &e in &props {
        world.set_component(e, "ascii_style", anchored()).unwrap();
    }
    let styled = gpu.frame(&mut renderer, &world);
    // One variant a prop, and ids well past the old 256
    let ids = renderer.style_ids();
    let variants = ids.variants_of("ascii").count();
    let top = ids
        .variants_of("ascii")
        .map(|(id, _)| id)
        .max()
        .unwrap_or(0);
    eprintln!("{variants} ascii variants, highest id {top}");
    assert_eq!(variants, props.len(), "a prop shares another's variant");
    assert!(top > 256);

    let px = |f: &[u8], i: usize| [f[i * 4], f[i * 4 + 1], f[i * 4 + 2]];
    let n = (SIZE * SIZE) as usize;
    // A prop's own pixels, not the ground its ambient occlusion darkens by
    // a level or two
    let covered: Vec<usize> = (0..n)
        .filter(|&i| {
            let (a, b) = (px(&plain, i), px(&empty, i));
            (0..3).any(|k| a[k].abs_diff(b[k]) > 16)
        })
        .collect();
    let untouched = covered
        .iter()
        .filter(|&&i| px(&styled, i) == px(&plain, i))
        .count();
    eprintln!("{} covered pixels, {untouched} drawn plain", covered.len());
    assert!(covered.len() > n / 4, "the props cover too little to tell");
    // A glyph cell can land on the very colour of the shading here and
    // there; a prop left out of the table leaves all its pixels plain
    assert!(
        untouched * 50 < covered.len(),
        "{untouched} of {} prop pixels drew plain",
        covered.len()
    );

    // Warmed up, the table holds: no buffer or bind group a frame
    gpu.frame(&mut renderer, &world);
    let (binds, objects) = (renderer.kept_post_binds(), held(&gpu));
    assert_eq!(gpu.frame(&mut renderer, &world), styled);
    assert_eq!(renderer.kept_post_binds(), binds);
    assert_eq!(held(&gpu), objects, "the variant table allocated a frame");
}

/// #740: 300 props, each a variant of its own, under each per-entity style
/// (pencil and ASCII on object grids, watercolor and a user style with a
/// setting a prop): every prop is drawn in its style, and a whole-frame
/// style running beside it leaves every prop to it (#384's ownership).
/// Before the shared table, pencil drew 63 of them, watercolor and user
/// styles 15, and ownership stopped at mask id 255, all without a word.
#[test]
fn three_hundred_props_each_keep_their_variant_and_their_owner() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let hologram = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/scenes/styles/hologram.shader.toml");
    let mut messages = Vec::new();
    let mut registry = flint_render::stylize::StyleRegistry::new();
    registry.load_file(&hologram, &mut messages).unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let (cols, rows) = (20, 15);
    let (s, t) = (std::f64::consts::FRAC_1_SQRT_2, 6f64.sqrt().recip());
    let (u, v) = ([s, -s, 0.0], [t, t, -2.0 * t]);
    // (style, component, what makes each prop's variant its own)
    let styles: [(&str, &str, fn(usize) -> (&'static str, toml::Value)); 4] = [
        ("pencil", "pencil_style", |_| ("grid", "object".into())),
        ("ascii", "ascii_style", |_| ("grid", "object".into())),
        ("watercolor", "watercolor_style", |i| {
            ("grain", (0.2 + i as f64 * 0.002).into())
        }),
        ("hologram", "hologram_style", |i| {
            ("glow", (0.3 + i as f64 * 0.004).into())
        }),
    ];
    let mut failures = Vec::new();
    for (style, component, own) in styles {
        let mut world = FlintWorld::new();
        let mut props = Vec::new();
        for i in 0..cols * rows {
            let e = world.spawn(format!("prop{i:03}")).unwrap();
            let (a, b) = (
                (i % cols) as f64 - cols as f64 / 2.0,
                (i / cols) as f64 - rows as f64 / 2.0,
            );
            let at: [f64; 3] = std::array::from_fn(|k| (a * u[k] + b * v[k]) * 0.7);
            let mut transform = toml::Table::new();
            transform.insert("position".into(), vec3(at));
            transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
            world
                .set_component(e, "transform", transform.into())
                .unwrap();
            let mut bounds = toml::Table::new();
            bounds.insert("min".into(), vec3([-0.28; 3]));
            bounds.insert("max".into(), vec3([0.28; 3]));
            world.set_component(e, "bounds", bounds.into()).unwrap();
            props.push(e);
        }
        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        renderer.set_styles(registry.clone());
        let empty = gpu.frame(&mut renderer, &FlintWorld::new());
        let plain = gpu.frame(&mut renderer, &world);
        for (i, &e) in props.iter().enumerate() {
            let (key, value) = own(i);
            let mut table = toml::Table::new();
            table.insert(key.into(), value);
            world.set_component(e, component, table.into()).unwrap();
        }
        let styled = gpu.frame(&mut renderer, &world);
        let ids = renderer.style_ids();
        let variants = ids.variants_of(style).count();
        let top = ids.variants_of(style).map(|(id, _)| id).max().unwrap_or(0);
        assert_eq!(variants, props.len(), "{style}: a prop shares a variant");
        assert!(top > 256, "{style}: ids stop at {top}");
        // The same props under a whole-frame style too: invert, which
        // yields to the props' style whichever runs first
        let mut config = renderer.post_process_config().clone();
        config.styles.set_enabled("invert", true);
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
        let owned = gpu.frame(&mut renderer, &world);

        let px = |f: &[u8], i: usize| [f[i * 4], f[i * 4 + 1], f[i * 4 + 2]];
        let near = |a: [u8; 3], b: [u8; 3], by: u8| (0..3).all(|k| a[k].abs_diff(b[k]) <= by);
        let n = (SIZE * SIZE) as usize;
        let covered: Vec<usize> = (0..n)
            .filter(|&i| !near(px(&plain, i), px(&empty, i), 16))
            .collect();
        assert!(covered.len() > n / 4, "{style}: the props cover too little");
        let drawn_plain = covered
            .iter()
            .filter(|&&i| px(&styled, i) == px(&plain, i))
            .count();
        let inverted = covered
            .iter()
            .filter(|&&i| !near(px(&owned, i), px(&styled, i), 24))
            .count();
        eprintln!(
            "{style}: {variants} variants up to id {top}; of {} prop pixels {drawn_plain} \
             drew plain, {inverted} were inverted",
            covered.len()
        );
        // A pixel can land on its shading's colour here and there; a prop
        // left out of the table, or out of the owner table, loses them all
        if drawn_plain * 25 >= covered.len() {
            failures.push(format!(
                "{style}: {drawn_plain} of {} prop pixels drew plain",
                covered.len()
            ));
        }
        if inverted * 25 >= covered.len() {
            failures.push(format!(
                "{style}: the whole-frame style drew over {inverted} of {} prop pixels",
                covered.len()
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// #534: under whole-frame ASCII with `silhouette = "cell"`, the edge of a
/// pencil prop is whole cells: every glyph cell is all ASCII's or all
/// pencil's (its sketch and the plain scene beside it), in either chain
/// order. Under `silhouette = "pixel"` the cut follows the prop's outline
/// through the cells, which is what makes this a test of something.
#[test]
fn a_cell_silhouette_snaps_another_styles_edge_to_whole_glyphs() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut world = FlintWorld::new();
    let e = world.spawn("crate").unwrap();
    let mut transform = toml::Table::new();
    transform.insert("rotation".into(), vec3([25.0, 40.0, 10.0]));
    world
        .set_component(e, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-2.6; 3]));
    bounds.insert("max".into(), vec3([2.6; 3]));
    world.set_component(e, "bounds", bounds.into()).unwrap();
    let mut mask = toml::Table::new();
    mask.insert("style".into(), "pencil".into());
    world.set_component(e, "style_mask", mask.into()).unwrap();

    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let base = renderer.post_process_config().clone();
    let mut draw = |edit: &dyn Fn(&mut flint_render::postprocess::PostProcessConfig)| {
        let mut config = base.clone();
        edit(&mut config);
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(gpu.device);
        gpu.frame(&mut renderer, &world)
    };
    let ascii = |silhouette: &'static str, order: Option<f32>| {
        move |c: &mut flint_render::postprocess::PostProcessConfig| {
            c.styles.set_enabled("ascii", true);
            c.styles.set_option("ascii", "silhouette", silhouette);
            if let Some(order) = order {
                c.styles.set_order("ascii", Some(order));
            }
        }
    };
    // ASCII alone (the prop plain to it) and pencil alone
    let glyphs = draw(&|c| {
        ascii("cell", None)(c);
        c.styles.set_off_everywhere("pencil");
    });
    let sketch = draw(&|_| {});
    // Builtin 8x8 font at 8 points and 1 pixel a point: 8 px cells from 0
    const CELL: usize = 8;
    let px = |f: &[u8], i: usize| [f[i * 4], f[i * 4 + 1], f[i * 4 + 2]];
    let near = |a: [u8; 3], b: [u8; 3]| (0..3).all(|k| a[k].abs_diff(b[k]) <= 3);
    // Cells holding at least 4 pixels drawn as ASCII and 4 as pencil
    let part_cells = |frame: &[u8]| {
        let side = SIZE as usize;
        let mut part = Vec::new();
        for cy in (0..side).step_by(CELL) {
            for cx in (0..side).step_by(CELL) {
                let (mut glyph, mut other) = (0, 0);
                for y in cy..cy + CELL {
                    for x in cx..cx + CELL {
                        let i = y * side + x;
                        let (g, s) = (
                            near(px(frame, i), px(&glyphs, i)),
                            near(px(frame, i), px(&sketch, i)),
                        );
                        glyph += usize::from(g && !s);
                        other += usize::from(s && !g);
                    }
                }
                if glyph >= 4 && other >= 4 {
                    part.push((cx / CELL, cy / CELL, glyph, other));
                }
            }
        }
        part
    };
    let prop = (0..(SIZE * SIZE) as usize)
        .filter(|&i| !near(px(&sketch, i), px(&glyphs, i)))
        .count();
    assert!(
        prop > (SIZE * SIZE) as usize / 8,
        "the prop covers too little: {prop} px"
    );
    let by_pixel = part_cells(&draw(&ascii("pixel", None)));
    assert!(
        by_pixel.len() >= 3,
        "a pixel cut should split cells along the prop's outline: {by_pixel:?}"
    );
    for (label, order) in [("ascii first", None), ("pencil first", Some(20.0))] {
        let part = part_cells(&draw(&ascii("cell", order)));
        assert!(
            part.is_empty(),
            "{label}: {} cells mix glyph and pencil pixels (pixel cut: {}): {part:?}",
            part.len(),
            by_pixel.len()
        );
    }
}

/// #740: a cap that remains says what it leaves out, once, naming the
/// first entity past it. Ten ASCII props each dissolve and snap to whole
/// cells of a grid of their own; a frame ranks eight dissolves and snaps
/// to eight grids, so `prop008` is the first each leaves out.
#[test]
fn a_cap_names_the_first_entity_it_leaves_out() {
    // Alone: the drop list is the process's, and a scene binding clears it
    let Some(gpu) = gpu_alone() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::stylize::variant_table::{dropped, forget_dropped};
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut world = FlintWorld::new();
    for i in 0..10 {
        let e = world.spawn(format!("prop{i:03}")).unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3([i as f64 * 0.5 - 2.5, 0.5, 0.0]));
        world
            .set_component(e, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-0.2; 3]));
        bounds.insert("max".into(), vec3([0.2; 3]));
        world.set_component(e, "bounds", bounds.into()).unwrap();
        let ascii: toml::Table = toml::from_str(
            "grid = \"object\"\ntransition = \"dissolve\"\nsilhouette = \"cell\"\nblend = 0.5",
        )
        .unwrap();
        world.set_component(e, "ascii_style", ascii.into()).unwrap();
    }
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    forget_dropped();
    gpu.frame(&mut renderer, &world);
    gpu.frame(&mut renderer, &world);
    let ascii: Vec<_> = dropped()
        .into_iter()
        .filter(|d| d.style == "ascii")
        .collect();
    for d in &ascii {
        eprintln!("{}", d.message());
    }
    let cap = |name: &str| ascii.iter().find(|d| d.cap == name);
    let bands = cap("dissolve bands").expect("the ninth dissolve is said");
    assert_eq!((bands.limit, bands.entity.as_str()), (8, "prop008"));
    let grids = cap("snap grids").expect("the ninth grid is said");
    assert_eq!((grids.limit, grids.entity.as_str()), (8, "prop008"));
    assert_eq!(
        ascii.len(),
        2,
        "once a cap, a second frame adds nothing: {ascii:#?}"
    );
}

/// #342: ASCII's `smoothing` is per 60 Hz frame, so a step in the cells'
/// colour settles in the same game time at 30 Hz and at 120 Hz (four
/// times as many frames), within a 30 Hz frame. Under the old per-frame
/// weight the 120 Hz run settled in a quarter of the 30 Hz run's time.
#[test]
fn ascii_smoothing_settles_in_the_same_time_at_any_frame_rate() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let world = FlintWorld::new();
    // The sky, a little brighter after the step: a change under the
    // snap threshold, so the cells average it in rather than take it
    const STEP: f32 = 0.3;
    let config = |renderer: &SceneRenderer, exposure: f32, temporal: &str| {
        let mut config = renderer.post_process_config().clone();
        config.styles.set_enabled("ascii", true);
        config.styles.set_option("ascii", "temporal", temporal);
        config.styles.set_param("ascii", "smoothing", 0.9);
        config.styles.set_param("ascii", "hysteresis", 0.0);
        config.styles.set_param("ascii", "exposure", exposure);
        // Ink and ground both in the cell's own colour, so the frame
        // follows the cells' colour smoothly whatever glyph a cell draws
        config.styles.set_option("ascii", "color", "raw");
        config.styles.set_param("ascii", "background", 1.0);
        config
    };
    let mean = |pixels: &[u8]| -> f64 {
        let rgb = pixels.chunks(4).flat_map(|p| &p[..3]);
        rgb.map(|&b| b as f64).sum::<f64>() / (pixels.len() / 4 * 3) as f64
    };
    let renderer = || {
        let mut r = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        r.ensure_style_resources(gpu.device);
        r
    };
    // Where each run starts and ends, drawn without history
    let still = |exposure: f32| {
        let mut r = renderer();
        r.set_post_process_config(config(&r, exposure, "off"));
        mean(&gpu.frame(&mut r, &world))
    };
    let (from, to) = (still(0.0), still(STEP));
    eprintln!("mean byte {from:.2} -> {to:.2}");
    assert!(
        (to - from).abs() > 2.0,
        "the step moved the frame by {:.2} of a byte; the bench tests nothing",
        to - from
    );
    // The game time at which a run of frames `hz` a second is nine tenths
    // of the way there; the style is told each frame is `style_dt` long
    let run = |hz: f32, style_dt: f32| -> f32 {
        let dt = 1.0 / hz;
        let mut r = renderer();
        let inputs = flint_render::FrameInputs {
            dt: style_dt,
            ..Default::default()
        };
        r.set_post_process_config(config(&r, 0.0, "on"));
        gpu.frame_with(&mut r, &world, &inputs);
        r.set_post_process_config(config(&r, STEP, "on"));
        let mut trace = Vec::new();
        for i in 1..=(2.0 * hz) as usize {
            let gone = (mean(&gpu.frame_with(&mut r, &world, &inputs)) - from) / (to - from);
            trace.push(format!("{:.3}", gone));
            if gone >= 0.9 {
                eprintln!("{hz} Hz: {}", trace.join(" "));
                return i as f32 * dt;
            }
        }
        panic!("{hz} Hz never settled: {}", trace.join(" "));
    };
    let settle = |hz: f32| run(hz, 1.0 / hz);
    let (slow, fast) = (settle(30.0), settle(120.0));
    eprintln!("settled at 30 Hz in {slow:.3} s, at 120 Hz in {fast:.3} s");
    assert!(
        (slow - fast).abs() <= 1.0 / 30.0 + 1e-4,
        "30 Hz settled in {slow:.3} s, 120 Hz in {fast:.3} s"
    );
    // The control: told nothing of the rate (every frame a 60 Hz one, the
    // old per-frame weight), the two runs are far apart, so the bench can
    // tell. 120 Hz settles in a quarter of 30 Hz's time
    let (slow, fast) = (run(30.0, 1.0 / 60.0), run(120.0, 1.0 / 60.0));
    eprintln!("per frame: 30 Hz in {slow:.3} s, 120 Hz in {fast:.3} s");
    assert!(
        slow - fast > 3.0 / 30.0,
        "per frame, 30 Hz settled in {slow:.3} s, 120 Hz in {fast:.3} s"
    );
}

#[test]
fn a_script_cross_fades_whole_frame_styles_without_allocating_and_clears_exactly() {
    // What set_post_style / set_post_style_param do (#369): edit the
    // renderer's [post_process.styles] table, here a lit cube under
    // Kuwahara (HDR) and invert (display), each faded by its `blend`
    let Some(gpu) = gpu_alone() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::post_style::{reset_post_style, set_post_style, set_post_style_param};
    let mut world = FlintWorld::new();
    let cube = world.spawn("cube").unwrap();
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut transform = toml::Table::new();
    transform.insert("rotation".into(), vec3([20.0, 35.0, 0.0]));
    world
        .set_component(cube, "transform", transform.into())
        .unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-1.0, -1.0, -1.0]));
    bounds.insert("max".into(), vec3([1.0, 1.0, 1.0]));
    world.set_component(cube, "bounds", bounds.into()).unwrap();

    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let authored = renderer.post_process_config().clone();
    let plain = gpu.frame(&mut renderer, &world);
    let edit = |renderer: &mut SceneRenderer, f: &dyn Fn(&mut flint_render::PostProcessConfig)| {
        let mut config = renderer.post_process_config().clone();
        f(&mut config);
        renderer.set_post_process_config(config);
    };

    // Invert on at blend 0 shows none of it (#399: it leaves the chain, so
    // the frame is the plain one byte for byte), at 1 all of it
    edit(&mut renderer, &|c| {
        set_post_style(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "invert",
            true,
        )
        .unwrap();
        set_post_style_param(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "invert",
            "blend",
            0.0.into(),
        )
        .unwrap();
    });
    let none = gpu.frame(&mut renderer, &world);
    assert!(
        none == plain,
        "blend 0 should be the plain frame, byte for byte"
    );
    // and so is Kuwahara (the HDR stage) at blend 0 beside it
    edit(&mut renderer, &|c| {
        set_post_style(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "kuwahara",
            true,
        )
        .unwrap();
        set_post_style_param(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "kuwahara",
            "blend",
            0.0.into(),
        )
        .unwrap();
    });
    let none = gpu.frame(&mut renderer, &world);
    assert!(
        none == plain,
        "two styles at blend 0 should draw the plain frame"
    );
    edit(&mut renderer, &|c| {
        set_post_style(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "kuwahara",
            false,
        )
        .unwrap()
    });
    edit(&mut renderer, &|c| {
        set_post_style_param(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "invert",
            "blend",
            1.0.into(),
        )
        .unwrap();
    });
    let full = gpu.frame(&mut renderer, &world);
    for (i, (a, b)) in plain.iter().zip(&full).enumerate() {
        if i % 4 != 3 {
            assert!(
                (255 - *a).abs_diff(*b) <= 1,
                "byte {i}: plain {a}, inverted {b}"
            );
        }
    }

    // A cross-fade: Kuwahara and invert ramp in together every frame, as a
    // script tweening them would. Warm up (Kuwahara's first build, the
    // blend pipelines and binds), then count what is held.
    let fade = |renderer: &mut SceneRenderer, i: usize| {
        let t = i as f64 / 24.0;
        edit(renderer, &|c| {
            set_post_style(
                c,
                &flint_render::stylize::StyleRegistry::new(),
                "kuwahara",
                true,
            )
            .unwrap();
            set_post_style_param(
                c,
                &flint_render::stylize::StyleRegistry::new(),
                "kuwahara",
                "blend",
                t.into(),
            )
            .unwrap();
            set_post_style_param(
                c,
                &flint_render::stylize::StyleRegistry::new(),
                "kuwahara",
                "radius",
                (2.0 + 4.0 * t).into(),
            )
            .unwrap();
            set_post_style_param(
                c,
                &flint_render::stylize::StyleRegistry::new(),
                "invert",
                "blend",
                (0.5 * t).into(),
            )
            .unwrap();
        });
        gpu.frame(renderer, &world)
    };
    fade(&mut renderer, 0);
    fade(&mut renderer, 1);
    let (binds, objects) = (renderer.kept_post_binds(), held(&gpu));
    let mut seen = std::collections::BTreeSet::new();
    for i in 1..=24 {
        seen.insert(fade(&mut renderer, i));
    }
    eprintln!(
        "24 faded frames: {} distinct, post binds {binds} -> {}, held {objects:?} -> {:?}",
        seen.len(),
        renderer.kept_post_binds(),
        held(&gpu)
    );
    assert!(seen.len() > 12, "the fade changed little on screen");
    assert!(!seen.contains(&plain), "a faded frame was the plain one");
    assert_eq!(
        renderer.kept_post_binds(),
        binds,
        "a fade step kept a new bind group"
    );
    assert_eq!(held(&gpu), objects, "a fade step left GPU objects behind");

    // Clear: both off gives back the plain frame byte for byte, and so
    // does putting the scene's own settings back
    edit(&mut renderer, &|c| {
        set_post_style(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "kuwahara",
            false,
        )
        .unwrap();
        set_post_style(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "invert",
            false,
        )
        .unwrap();
    });
    assert_eq!(gpu.frame(&mut renderer, &world), plain);
    edit(&mut renderer, &|c| {
        set_post_style(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            "kuwahara",
            true,
        )
        .unwrap();
        reset_post_style(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            &authored,
            "kuwahara",
        )
        .unwrap();
        reset_post_style(
            c,
            &flint_render::stylize::StyleRegistry::new(),
            &authored,
            "invert",
        )
        .unwrap();
    });
    assert_eq!(gpu.frame(&mut renderer, &world), plain);
}

/// User styles `names`, each drawing `wgsl`, in a fresh folder of their own.
fn user_styles(tag: &str, names: &[&str], wgsl: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("flint-{tag}-{}", std::process::id()));
    let styles = dir.join("styles");
    std::fs::create_dir_all(&styles).unwrap();
    for name in names {
        std::fs::write(
            styles.join(format!("{name}.shader.toml")),
            format!("version = 1\nname = \"{name}\"\nshader = \"{name}.wgsl\"\n"),
        )
        .unwrap();
        std::fs::write(styles.join(format!("{name}.wgsl")), wgsl).unwrap();
    }
    dir
}

/// Draw `world` with only the user styles in `on` switched on (of `all`).
fn with_styles(
    gpu: &Gpu,
    renderer: &mut SceneRenderer,
    world: &FlintWorld,
    all: &[&str],
    on: &[&str],
) -> Vec<u8> {
    let mut config = renderer.post_process_config().clone();
    for name in all {
        config.styles.set_enabled(name, on.contains(name));
    }
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(gpu.device);
    gpu.frame(renderer, world)
}

/// #411: a user style whose loop never ends draws a frame (each pixel what
/// the guard let it reach) instead of hanging the device.
#[test]
fn a_loop_that_never_ends_draws_a_frame() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::stylize::custom;
    // Counts forever; guarded, it stops at LOOP_LIMIT, so n / LIMIT is white
    let wgsl = "fn style(p: StylePixel) -> vec4<f32> {\n    \
                var n = 0u;\n    \
                loop {\n        n = n + 1u;\n    }\n    \
                return vec4<f32>(vec3<f32>(f32(n) / 4096.0), 1.0);\n}\n";
    let dir = user_styles("loop-411", &["utest_forever"], wgsl);
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&dir);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(custom::LOOP_LIMIT, 4096);

    let world = box_world();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry.clone());
    let all = ["utest_forever"];
    with_styles(&gpu, &mut renderer, &world, &all, &[]);
    // The first frame builds the style's pipeline as well, which side by
    // side competes for the CPU with every other test building theirs
    // (1.07 s once, #560); what the guard bounds is the draw, so the
    // limit is on a frame after it. An unguarded loop never returns from
    // either frame, and the GPU wait or the harness's watchdog names it.
    let start = std::time::Instant::now();
    with_styles(&gpu, &mut renderer, &world, &all, &all);
    let built = start.elapsed();
    let start = std::time::Instant::now();
    let pixels = with_styles(&gpu, &mut renderer, &world, &all, &all);
    let took = start.elapsed();
    eprintln!("a never-ending loop's frame: built and drawn {built:?}, drawn {took:?}");
    assert!(
        registry.errors().iter().all(|(n, _)| n != "utest_forever"),
        "{:?}",
        registry.errors()
    );
    assert!(took.as_secs_f32() < 1.0, "the frame took {took:?}");
    assert!(
        pixels
            .chunks(4)
            .all(|p| p[0] == 255 && p[1] == 255 && p[2] == 255),
        "not every pixel reached the limit; the first is {:?}",
        &pixels[..4]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// #411: a loop that ends on its own (a 9x9 blur) draws byte for byte the
/// same guarded as not, though the guarded module is naga's rewrite of the
/// composed text. Its radius is read from a uniform (always 4), since a
/// constant one is proven to end and isn't guarded at all (#424).
#[test]
fn a_bounded_loop_draws_the_same_guarded() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_render::stylize::custom;
    let wgsl = "fn style(p: StylePixel) -> vec4<f32> {\n    \
                var acc = vec4<f32>(0.0);\n    \
                let r = 4 + i32(flint.texel.x * 0.0);\n    \
                for (var y = -r; y <= r; y++) {\n        \
                for (var x = -r; x <= r; x++) {\n            \
                acc += flint_sample(p.uv + vec2<f32>(f32(x), f32(y)) * flint.texel * 2.0);\n        \
                }\n    }\n    \
                return vec4<f32>(acc.rgb / 81.0, 1.0);\n}\n";
    let all = ["utest_blur_raw", "utest_blur_guarded"];
    let raw_dir = user_styles("blur-raw-411", &all[..1], wgsl);
    let guarded_dir = user_styles("blur-guarded-411", &all[1..], wgsl);
    // The raw one is checked and built with the guard off (on this thread)
    custom::set_loop_guard(false);
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&raw_dir);
    assert!(
        messages.len() == 1 && messages[0].contains("loop guard is off"),
        "{messages:?}"
    );
    let world = box_world();
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(registry.clone());
    let plain = with_styles(&gpu, &mut renderer, &world, &all[..1], &[]);
    let raw = with_styles(&gpu, &mut renderer, &world, &all[..1], &all[..1]);
    custom::set_loop_guard(true);
    let messages = registry.load_dir(&guarded_dir);
    renderer.set_styles(registry.clone());
    assert!(messages.is_empty(), "{messages:?}");
    let guarded = with_styles(&gpu, &mut renderer, &world, &all, &all[1..]);
    assert_ne!(
        plain, raw,
        "the blur changed nothing: the test proves nothing"
    );
    let differ = raw.iter().zip(&guarded).filter(|(a, b)| a != b).count();
    eprintln!("9x9 blur: {differ} bytes differ guarded");
    assert_eq!(differ, 0, "{differ} bytes differ guarded");
    let _ = std::fs::remove_dir_all(&raw_dir);
    let _ = std::fs::remove_dir_all(&guarded_dir);
}

/// Write a user style's files into a fresh folder and load it.
fn user_style(
    tag: &str,
    files: &[(&str, &str)],
) -> (std::path::PathBuf, flint_render::stylize::StyleRegistry) {
    let dir = std::env::temp_dir().join(format!("flint-{tag}-{}", std::process::id()));
    let styles = dir.join("styles");
    std::fs::create_dir_all(&styles).unwrap();
    for (name, text) in files {
        std::fs::write(styles.join(name), text).unwrap();
    }
    let mut registry = flint_render::stylize::StyleRegistry::new();
    let messages = registry.load_dir(&dir);
    assert!(messages.is_empty(), "{messages:?}");
    (dir, registry)
}

fn style_on(gpu: &Gpu, styles: &flint_render::stylize::StyleRegistry, name: &str) -> SceneRenderer {
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_styles(styles.clone());
    let mut config = renderer.post_process_config().clone();
    config.styles.set_enabled(name, true);
    renderer.set_post_process_config(config);
    renderer.ensure_style_resources(gpu.device);
    renderer
}

/// #412: a user style of three passes, each into a target of its own at
/// its own size and format, the last reading both; every target is
/// listed with its size and bytes.
#[test]
fn a_user_style_of_passes_draws_through_targets_of_its_own() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let (dir, registry) = user_style(
        "passes-412",
        &[
            (
                "utest_passes.shader.toml",
                r#"version = 1
name = "utest_passes"

[[passes]]
name = "fill"
shader = "fill.wgsl"
target = "small"
format = "rgba8"
scale = 0.5

[[passes]]
name = "mono"
shader = "mono.wgsl"
target = "mono"
format = "r32f"
scale = 0.25
reads = ["small"]

[[passes]]
shader = "out.wgsl"
reads = ["small", "mono"]
"#,
            ),
            (
                "fill.wgsl",
                "fn style(p: StylePixel) -> vec4<f32> {\n    \
                 return vec4<f32>(0.5, flint.pass_size.x / 64.0, 0.75, 1.0);\n}\n",
            ),
            (
                "mono.wgsl",
                "fn style(p: StylePixel) -> vec4<f32> {\n    \
                 return vec4<f32>(flint_target_small(p.uv).g * flint.pass_size.x / 16.0, 0.0, 0.0, 1.0);\n}\n",
            ),
            (
                "out.wgsl",
                "fn style(p: StylePixel) -> vec4<f32> {\n    \
                 let s = flint_target_small(p.uv);\n    \
                 let m = flint_target_mono(p.uv).r;\n    \
                 return vec4<f32>(s.r, m, flint_target_small_size().x / flint.resolution.x * s.b / 0.75, 1.0);\n}\n",
            ),
        ],
    );
    assert!(registry.errors().iter().all(|(n, _)| n != "utest_passes"));
    let mut renderer = style_on(&gpu, &registry, "utest_passes");
    let pixels = gpu.frame(&mut renderer, &box_world());
    // fill: r 0.5, g = its own size (32) / 64 = 0.5; mono: 0.5 * 16 / 16;
    // out: the small target's size (32) over 64 times b/0.75 = 0.5. Display
    // 0.5 is 128 (rounding either way), every pixel
    let off = pixels
        .chunks(4)
        .filter(|p| p[..3].iter().any(|&c| (c as i32 - 128).abs() > 2))
        .count();
    assert_eq!(off, 0, "first pixel {:?}", &pixels[..4]);

    let targets = renderer.style_target_entries();
    let find = |name: &str| targets.iter().find(|t| t.name == name).cloned();
    let small = find("utest_passes.small").expect("listed");
    assert_eq!((small.width, small.height), (SIZE / 2, SIZE / 2));
    assert_eq!(small.format, wgpu::TextureFormat::Rgba8Unorm);
    assert_eq!(small.bytes, 32 * 32 * 4);
    let mono = find("utest_passes.mono").expect("listed");
    assert_eq!(
        (mono.width, mono.format),
        (SIZE / 4, wgpu::TextureFormat::R32Float)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// #412: a history target reads last frame's while it's this picture's
/// past (`flint.history` says so) and starts over, cleared, after a reset.
#[test]
fn a_history_target_accumulates_and_starts_over_after_a_reset() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let (dir, registry) = user_style(
        "history-412",
        &[
            (
                "utest_history.shader.toml",
                r#"version = 1
name = "utest_history"

[[passes]]
name = "acc"
shader = "acc.wgsl"
target = "acc"
history = true
reads = ["acc"]

[[passes]]
name = "show"
shader = "show.wgsl"
reads = ["acc"]
"#,
            ),
            (
                "acc.wgsl",
                "fn style(p: StylePixel) -> vec4<f32> {\n    \
                 return vec4<f32>(flint_target_acc(p.uv).r + 0.125, flint.history, 0.0, 1.0);\n}\n",
            ),
            (
                "show.wgsl",
                "fn style(p: StylePixel) -> vec4<f32> {\n    \
                 let a = flint_target_acc(p.uv);\n    \
                 return vec4<f32>(a.r, a.g, 0.0, 1.0);\n}\n",
            ),
        ],
    );
    let mut renderer = style_on(&gpu, &registry, "utest_history");
    let world = box_world();
    // A display-stage style returns display values: the byte is value * 255
    let first = |renderer: &mut SceneRenderer| {
        let p = gpu.frame(renderer, &world);
        (p[0] as f32 / 255.0, p[1] as f32 / 255.0)
    };
    let close = |a: f32, b: f32| (a - b).abs() < 0.02;
    let (r, h) = first(&mut renderer);
    assert!(close(r, 0.125) && close(h, 0.0), "frame 1: {r} {h}");
    let (r, h) = first(&mut renderer);
    assert!(close(r, 0.25) && close(h, 1.0), "frame 2: {r} {h}");
    let (r, _) = first(&mut renderer);
    assert!(close(r, 0.375), "frame 3: {r}");
    renderer.reset_style_history();
    let (r, h) = first(&mut renderer);
    assert!(close(r, 0.125) && close(h, 0.0), "after a reset: {r} {h}");
    let names: Vec<&str> = renderer
        .style_target_entries()
        .iter()
        .map(|t| t.name)
        .filter(|n| n.starts_with("utest_history"))
        .collect();
    assert_eq!(names, ["utest_history.acc.a", "utest_history.acc.b"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1136: a user style's history target handed out after a frame and taken
/// back into a fresh renderer draws that frame again, and the frames after
/// it as the first renderer does. A history whose key is another frame's
/// (another size) is no past: that frame draws fresh and says why.
#[test]
fn a_history_target_handed_to_a_fresh_renderer_draws_the_captured_frame_again() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let (dir, registry) = user_style(
        "history-1136",
        &[
            (
                "utest_carry.shader.toml",
                r#"version = 1
name = "utest_carry"

[[passes]]
name = "acc"
shader = "acc.wgsl"
target = "acc"
history = true
reads = ["acc"]

[[passes]]
name = "show"
shader = "show.wgsl"
reads = ["acc"]
"#,
            ),
            (
                "acc.wgsl",
                "fn style(p: StylePixel) -> vec4<f32> {\n    \
                 return vec4<f32>(flint_target_acc(p.uv).r + 0.125, flint.history, 0.0, 1.0);\n}\n",
            ),
            (
                "show.wgsl",
                "fn style(p: StylePixel) -> vec4<f32> {\n    \
                 let a = flint_target_acc(p.uv);\n    \
                 return vec4<f32>(a.r, a.g, 0.0, 1.0);\n}\n",
            ),
        ],
    );
    let world = box_world();
    let value = |p: Vec<u8>| (p[0] as f32 / 255.0, p[1] as f32 / 255.0);
    let close = |a: f32, b: f32| (a - b).abs() < 0.02;

    // Two frames, then the second's history (the first frame's target, which
    // the second read), as a capture of the second takes it
    let mut first = style_on(&gpu, &registry, "utest_carry");
    gpu.frame(&mut first, &world);
    let (r2, h2) = value(gpu.frame(&mut first, &world));
    assert!(close(r2, 0.25) && close(h2, 1.0), "frame 2: {r2} {h2}");
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    let mut state = first.capture_replay_state(gpu.device, &mut encoder, &world);
    gpu.queue.submit(Some(encoder.finish()));
    state.wait(gpu.device);
    let (renderer_state, read) = state.read().unwrap();
    let history = &renderer_state.style_history;
    assert_eq!(history.len(), 1, "{history:?}");
    let part = &history[0].parts[0];
    assert_eq!(
        (history[0].style.as_str(), part.name.as_str()),
        ("utest_carry", "targets")
    );
    assert!(part.used, "the second frame read the first's");
    assert_eq!(part.textures.len(), 1);
    assert_eq!(read.history.len(), 1);
    let imported = |state: &flint_render::stylize::history::StyleHistoryState| {
        flint_render::stylize::history::ImportedHistory::new(
            state.clone(),
            read.history
                .iter()
                .map(|(f, b)| (f.clone(), std::sync::Arc::new(b.clone())))
                .collect(),
        )
    };
    // A fresh renderer given the history draws the captured frame again
    let mut fresh = style_on(&gpu, &registry, "utest_carry");
    fresh.import_style_history(vec![imported(&history[0])]);
    let (r, h) = value(gpu.frame(&mut fresh, &world));
    assert!(close(r, r2) && close(h, h2), "taken back: {r} {h}");
    assert_eq!(
        fresh.take_style_history_notes(),
        ["utest_carry: history taken from the capture"]
    );
    // And goes on from it as the first renderer does
    let (r3, _) = value(gpu.frame(&mut first, &world));
    let (r, _) = value(gpu.frame(&mut fresh, &world));
    assert!(
        close(r3, 0.375) && close(r, r3),
        "the frame after: {r} vs {r3}"
    );

    // Without it, a fresh renderer's frame is a first frame
    let mut bare = style_on(&gpu, &registry, "utest_carry");
    let (r, h) = value(gpu.frame(&mut bare, &world));
    assert!(close(r, 0.125) && close(h, 0.0), "no history: {r} {h}");

    // A key that isn't this frame's is no past
    let mut other = history[0].clone();
    other.parts[0].key["targets"][0]["size"] = serde_json::json!([3, 3]);
    let mut keyed = style_on(&gpu, &registry, "utest_carry");
    keyed.import_style_history(vec![imported(&other)]);
    let (r, h) = value(gpu.frame(&mut keyed, &world));
    assert!(close(r, 0.125) && close(h, 0.0), "another frame's: {r} {h}");
    let notes = keyed.take_style_history_notes();
    assert!(
        notes.len() == 1 && notes[0].contains("another frame's") && notes[0].contains("size"),
        "{notes:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// #544: `grid = "local"` lays pencil's strokes in the styled root's own
/// space. Move a cube and the camera together, by a turn and a step, and
/// the camera sees the same cube: its local strokes draw the same picture,
/// while `grid = "world"` strokes, which belong to the world, change. The
/// cube is unlit, so moving it under the lights changes no tone.
#[test]
fn local_strokes_ride_on_the_prop_and_world_strokes_stay_behind() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    // A point turned `yaw` degrees about +Y, then stepped by `step`
    let moved = |p: [f64; 3], yaw: f64, step: [f64; 3]| {
        let (s, c) = yaw.to_radians().sin_cos();
        [
            c * p[0] + s * p[2] + step[0],
            p[1] + step[1],
            -s * p[0] + c * p[2] + step[2],
        ]
    };
    let draw = |grid: &str, yaw: f64, step: [f64; 3]| {
        let mut world = FlintWorld::new();
        let cube = world.spawn("cube").unwrap();
        let mut transform = toml::Table::new();
        transform.insert("position".into(), vec3(moved([0.4, 0.0, -0.3], yaw, step)));
        // Euler ZYX with no roll: a turn about Y adds to the yaw
        transform.insert("rotation".into(), vec3([20.0, 35.0 + yaw, 0.0]));
        world
            .set_component(cube, "transform", transform.into())
            .unwrap();
        let mut bounds = toml::Table::new();
        bounds.insert("min".into(), vec3([-2.5, -2.5, -2.5]));
        bounds.insert("max".into(), vec3([2.5, 2.5, 2.5]));
        world.set_component(cube, "bounds", bounds.into()).unwrap();
        let mut material = toml::Table::new();
        material.insert("color".into(), vec3([0.35, 0.35, 0.35]));
        material.insert("unlit".into(), true.into());
        world
            .set_component(cube, "material", material.into())
            .unwrap();
        let mut pencil = toml::Table::new();
        pencil.insert("grid".into(), grid.into());
        world
            .set_component(cube, "pencil_style", pencil.into())
            .unwrap();

        let mut renderer = SceneRenderer::new_headless(
            gpu.device,
            gpu.queue,
            FORMAT,
            SIZE,
            SIZE,
            RendererConfig::default(),
        );
        let at = |p: [f64; 3]| {
            let p = moved(p, yaw, step);
            flint_core::Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
        };
        let camera = Camera {
            position: at([7.0, 6.0, 9.0]),
            target: at([0.4, 0.0, -0.3]),
            aspect: 1.0,
            ..Camera::default()
        };
        renderer.prepare(
            gpu.device,
            gpu.queue,
            &world,
            &flint_render::FrameInputs::default(),
        );
        renderer.render_to(
            gpu.device,
            gpu.queue,
            &gpu.depth_view,
            &camera,
            &gpu.color_view,
        );
        let _ = flint_render::wait_for_gpu(gpu.device);
        gpu.pixels()
    };
    // Pixels whose colour moved by more than float noise
    let differ = |a: &[u8], b: &[u8]| {
        a.chunks(4)
            .zip(b.chunks(4))
            .filter(|(p, q)| (0..3).any(|c| p[c].abs_diff(q[c]) > 8))
            .count()
    };
    let (yaw, step) = (50.0, [0.37, 0.21, -0.61]);
    let local = draw("local", 0.0, [0.0; 3]);
    let local_moved = draw("local", yaw, step);
    let world = draw("world", 0.0, [0.0; 3]);
    let world_moved = draw("world", yaw, step);
    let (local_d, world_d) = (differ(&local, &local_moved), differ(&world, &world_moved));
    eprintln!(
        "moved with the camera: local strokes changed {local_d} pixels, world strokes {world_d} \
         (of {})",
        SIZE * SIZE
    );
    assert_ne!(local, world, "the two grids drew the same strokes");
    assert!(
        world_d > 150,
        "world strokes should stay with the world as the cube moves: only {world_d} changed"
    );
    assert!(
        local_d * 10 < world_d,
        "local strokes should ride on the cube: {local_d} pixels changed against world's {world_d}"
    );
}

/// #859: a styled box whose blend follows the screen field is drawn into
/// the mask at its blend times the field at each pixel, as
/// `FieldShape::value_at` works it out on the CPU: a disc, a ring and a
/// cone, each with a hard edge, are the style where the field is 1 and
/// the box at blend 0 where it is 0, pixel for pixel. Pixels within a
/// pixel of an edge are left out (the rasteriser and the CPU may round
/// them either way).
#[test]
fn a_box_following_the_field_is_styled_exactly_where_the_field_is() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return;
    };
    use flint_core::style_field::{FieldShape, StyleField};
    let vec3 = |v: [f64; 3]| toml::Value::Array(v.iter().map(|&x| x.into()).collect());
    let mut world = FlintWorld::new();
    let e = world.spawn("wall").unwrap();
    let mut bounds = toml::Table::new();
    bounds.insert("min".into(), vec3([-6.0; 3]));
    bounds.insert("max".into(), vec3([6.0; 3]));
    world.set_component(e, "bounds", bounds.into()).unwrap();
    let set_mask = |world: &mut FlintWorld, source: &str| {
        let mut t = toml::Table::new();
        t.insert("style".into(), "ascii".into());
        t.insert("blend_source".into(), source.into());
        world.set_component(e, "style_mask", t.into()).unwrap();
    };
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    renderer.set_debug_mode(flint_render::DebugMode::StyleMask);
    let with_field = |renderer: &mut SceneRenderer, world: &FlintWorld, shapes: &[FieldShape]| {
        gpu.frame_with(
            renderer,
            world,
            &flint_render::FrameInputs {
                style_field: shapes,
                ..Default::default()
            },
        )
    };

    // The box at its own blend: the style everywhere it is
    set_mask(&mut world, "own");
    let full = gpu.frame(&mut renderer, &world);
    // Following the field, under a field that misses it: blend 0 everywhere
    set_mask(&mut world, "field");
    let elsewhere = [FieldShape::Disc {
        center: [-5.0, -5.0],
        radius: 0.1,
        soft: 0.0,
        strength: 1.0,
    }];
    let none = with_field(&mut renderer, &world, &elsewhere);
    let covered = (0..SIZE as usize * SIZE as usize)
        .filter(|&i| full[i * 4..][..4] != none[i * 4..][..4])
        .count();
    assert!(
        covered > (SIZE * SIZE) as usize / 2,
        "the box should fill most of the frame: {covered} pixels"
    );

    let shapes = [
        FieldShape::Disc {
            center: [0.3, 0.3],
            radius: 0.12,
            soft: 0.0,
            strength: 1.0,
        },
        FieldShape::Ring {
            center: [0.5, 0.5],
            radius: 0.38,
            width: 0.08,
            soft: 0.0,
            strength: 1.0,
        },
        FieldShape::Cone {
            apex: [0.7, 1.0],
            direction: -0.2,
            spread: 0.18,
            length: 0.6,
            soft: 0.0,
            strength: 1.0,
        },
    ];
    let mut field = StyleField::default();
    field.set(&shapes);
    let drawn = with_field(&mut renderer, &world, &shapes);
    let px = 1.0 / SIZE as f32;
    let (mut on, mut off) = (0, 0);
    for y in 0..SIZE as usize {
        for x in 0..SIZE as usize {
            let uv = [(x as f32 + 0.5) * px, (y as f32 + 0.5) * px];
            let value = field.value_at(uv, 1.0);
            let near_edge = [[-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0]]
                .iter()
                .any(|d| field.value_at([uv[0] + d[0] * px, uv[1] + d[1] * px], 1.0) != value);
            if near_edge {
                continue;
            }
            let got = pixel(&drawn, x, y);
            if value == 1.0 {
                assert_eq!(got, pixel(&full, x, y), "({x}, {y}) is in the field");
                on += 1;
            } else {
                assert_eq!(value, 0.0);
                assert_eq!(got, pixel(&none, x, y), "({x}, {y}) is out of it");
                off += 1;
            }
        }
    }
    eprintln!("{on} pixels in the field, {off} out");
    assert!(on > 200 && off > 200, "{on} in, {off} out");

    // No field at all: the box is at blend 0 there too, and its style off
    let empty = gpu.frame(&mut renderer, &world);
    assert_eq!(empty, none, "no field draws as a field that misses it");
}
